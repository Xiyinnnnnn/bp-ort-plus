// bp-ort v5.9 + v5.9.1 听声辨位与受击反击接线层
// 参考包 bp_ort_v5.9_audio_hit_react_complete_2026-12-28.zip
//
// 参考模块本体 0 改动 (lib.rs 用 #[path] 声明成合法模块名):
//   audio_awareness_v5.9.rs            AudioAwareness / SoundKind / SoundEvent / query_preaim
//   hit_react_evade_v5.9.rs            HitReactState / HitReactCtx / HitReactOutput
//   titan_audio_and_hit_react_v5.9.1.rs evaluate_titan_audio_and_hit_react / TitanDefenseAndReactCtx
//
// 本层做的事:
//   1. 声音事件近似喂入 (引擎无音频事件 API): 敌开火 m_lastFiredTime / 铁驭喷气(离地+上升) /
//      泰坦重步·冲刺(速度代理) / 敌方电烟新出现(sm token) / 骑乘·拔电池(rd token)
//   2. 受击事件喂入: dmg: token (victim=我) + 掉血兜底 → HitReactState::on_damaged
//   3. 铁驭: hit_react.tick → 受击扭身横移 / 跳 / 蹲抖动 / 残血撤掩体 / 战术技能
//      **不碰瞄准** (desired_yaw 丢弃): 铁驭瞄准已由 v4.6 受击急转 + v5.1.1 听声回头 + human_aim 负责
//   4. 泰坦: evaluate_titan_audio_and_hit_react → 听声预瞄(无视野) / 骑乘交烟 / 高爆发开盾(OffHand1) /
//      横冲(Dodge) / 背后拍击 / 限速转身
//   5. 判活串 (每 bot ≤1 条/s): TF2BOT v5.9 iron_hit: / TF2BOT v5.9 titan_react:
//
// 近似口径逐条见 taskbook/TF2Bot-v5.9听声辨位与受击反击v1.0.md
#![deny(clippy::unwrap_used, clippy::expect_used)]
use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::Mutex;
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::{
    classes::{get_player_titan_class, TitanClass as TC},
    utils::{get_player_index, nudge_type},
};

use crate::audio_awareness_v5_9::{AudioAwareness, SoundEvent, SoundKind};
use crate::bindings::{Action, CUserCmd};
use crate::bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*};
use crate::hit_react_evade_v5_9::{HitReactCtx, HitReactState};
use crate::titan_audio_and_hit_react_v5_9_1::{
    evaluate_titan_audio_and_hit_react, TitanDefenseAndReactCtx,
};

use super::basic_combat::{dmg_attacker_list, rodeo_riders_of, script_aggro_hints};

/// 骑乘判定半径: 「贴在我身上」的铁驭
const RODEO_RANGE: f32 = 170.0;
/// 兜底骑乘判定: 任意敌方铁驭贴到这么近
const RODEO_FALLBACK_RANGE: f32 = 140.0;
/// 开火事件窗口: m_lastFiredTime 距今多久以内算「这一枪刚响」
const SHOT_FEED_WINDOW: f32 = 0.60;
/// 受击归因有效期
const ATTACKER_FRESH: f32 = 1.20;
/// 判活串限频
const LOG_INTERVAL: f32 = 1.0;

fn wrap_yaw_d(mut d: f32) -> f32 {
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

/// 单个 bot 的 v5.9 状态 (放全局表, 不动 BotData)
struct V59Bot {
    audio: AudioAwareness,
    hit: HitReactState,
    is_titan: bool,
    /// 每个敌人上次已喂过的 m_lastFiredTime (同一次开火不重复喂)
    seen_fire: HashMap<usize, f32>,
    seen_jet: HashMap<usize, f32>,
    seen_step: HashMap<usize, f32>,
    /// 上一 tick 见到的烟 (用来判「新炸开的烟」)
    seen_smoke: Vec<(i32, i32, i32)>,
    seen_rodeo: HashMap<usize, f32>,
    hp_prev: i32,
    last_t: f32,
    last_dmg_t: f32,
    last_att_pos: Option<[f32; 3]>,
    last_attacker: usize,
    last_log_t: f32,
    // ---- 铁驭听声预瞄 (无视野时朝声源架枪) 的一次性「瞥一眼」状态 ----
    glance_armed: bool,
    glance_now: f32,
    glance_dur: f32,
    glance_until: f32,
    glance_yaw0: f32,
    glance_pitch0: f32,
    glance_span_yaw: f32,
    glance_span_pitch: f32,
    glance_target_yaw: f32,
}

impl V59Bot {
    fn new(seed: u64) -> Self {
        Self {
            audio: AudioAwareness::new(seed),
            hit: HitReactState::new(seed ^ 0x9E37_79B9_7F4A_7C15),
            is_titan: false,
            seen_fire: HashMap::new(),
            seen_jet: HashMap::new(),
            seen_step: HashMap::new(),
            seen_smoke: Vec::new(),
            seen_rodeo: HashMap::new(),
            hp_prev: -1,
            last_t: 0.0,
            last_dmg_t: -999.0,
            last_att_pos: None,
            last_attacker: 0,
            last_log_t: -999.0,
            glance_armed: true,
            glance_now: 0.0,
            glance_dur: 0.0,
            glance_until: -999.0,
            glance_yaw0: 0.0,
            glance_pitch0: 0.0,
            glance_span_yaw: 0.0,
            glance_span_pitch: 0.0,
            glance_target_yaw: 999.0,
        }
    }
}

#[derive(Default)]
struct V59Global {
    bots: HashMap<usize, V59Bot>,
}

static G: OnceLock<Mutex<V59Global>> = OnceLock::new();

fn global() -> &'static Mutex<V59Global> {
    G.get_or_init(|| Mutex::new(V59Global::default()))
}

/// 换局/换图: 清空全部 v5.9 状态 (音频记忆/受击反应/去重表)
pub(super) fn reset() {
    global().lock().bots.clear();
}

/// 世界 (x, y) 方向 → `cmd.move_` (视角本地 前/右). 与 v5.6/v5.7 同一套换算:
///   fwd = (cos, sin), right = (sin, -cos)
/// `full_override` true = 全量覆写 (残血撤掩体 / 泰坦横移); false = 只覆写横向, 保留原前进节奏
fn apply_evade_local(cmd: &mut CUserCmd, xy: [f32; 2], full_override: bool) {
    if xy[0].abs() + xy[1].abs() < 1e-3 {
        return;
    }
    let yaw = cmd.world_view_angles.y.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let mf = xy[0] * cy + xy[1] * sy;
    let mr = xy[0] * sy - xy[1] * cy;
    if full_override {
        cmd.move_ = Vector3::new(mf, mr, 0.0);
    } else {
        // 扭身: 原有前后进给 (寻路/推进) 不动, 只覆写横向
        let keep_x = if cmd.move_.x.abs() > 0.25 {
            cmd.move_.x
        } else {
            mf * 0.85
        };
        cmd.move_.x = keep_x;
        cmd.move_.y = mr.clamp(-1.0, 1.0);
    }
    cmd.buttons &= !(Action::Forward as u32
        | Action::Back as u32
        | Action::Walk as u32
        | Action::Speed as u32);
    if cmd.move_.x > 0.2 {
        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
    } else if cmd.move_.x < -0.2 {
        cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
    }
}

/// 声音事件近似喂入 (引擎无音频事件 API → 全用可观测物理代理)
fn feed_sounds(
    b: &mut V59Bot,
    now: f32,
    my_pos: [f32; 3],
    team: i32,
    helper: &CUserCmdHelper<'_>,
    smokes: &[(f32, f32, f32, i32)],
) {
    let self_is_titan = b.is_titan;
    for e in enemy_player_iterator(team, helper) {
        let idx = get_player_index(e);
        let mut ev = Vector3::ZERO;
        let ep = unsafe { *e.get_origin(&mut ev) };
        let pos = [ep.x, ep.y, ep.z];
        let e_is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) };

        // 1a. 敌方开火 (CBaseCombatCharacter.m_lastFiredTime, 0x1220)
        //     引擎没有「泰坦开火」音种类 → 泰坦开火也走 PilotGunshot (1450u 最大可听半径)
        let fired = e.base.m_lastFiredTime;
        if fired > 0.0 && now - fired >= 0.0 && now - fired <= SHOT_FEED_WINDOW {
            let prev = b.seen_fire.get(&idx).copied().unwrap_or(-1.0);
            if fired > prev + 0.02 {
                b.seen_fire.insert(idx, fired);
                b.audio.push_event(
                    my_pos,
                    self_is_titan,
                    SoundEvent {
                        now,
                        kind: SoundKind::PilotGunshot,
                        pos,
                        is_enemy: true,
                        suppressed: false, // 消音器状态不可观测 → 按未消音
                    },
                );
            }
        }

        let vel = e.m_vecVelocity;
        let on_ground =
            unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(e)) } != 0;

        // 1b. 铁驭喷气背包: 离地 + 上升 (引擎无喷气事件)
        if !e_is_titan && !on_ground && vel.z > 140.0 {
            let last = b.seen_jet.get(&idx).copied().unwrap_or(-999.0);
            if now - last > 0.8 {
                b.seen_jet.insert(idx, now);
                b.audio.push_event(
                    my_pos,
                    self_is_titan,
                    SoundEvent {
                        now,
                        kind: SoundKind::PilotJumpJet,
                        pos,
                        is_enemy: true,
                        suppressed: false,
                    },
                );
            }
        }

        // 1c. 泰坦重步 / 冲刺: 水平速度代理 (引擎无脚步/冲刺事件)
        if e_is_titan {
            let hspd = (vel.x * vel.x + vel.y * vel.y).sqrt();
            if hspd > 320.0 || (!on_ground && vel.z.abs() > 200.0) {
                let last = b.seen_step.get(&idx).copied().unwrap_or(-999.0);
                if now - last > 0.6 {
                    b.seen_step.insert(idx, now);
                    b.audio.push_event(
                        my_pos,
                        self_is_titan,
                        SoundEvent {
                            now,
                            kind: SoundKind::TitanFootstepOrDash,
                            pos,
                            is_enemy: true,
                            suppressed: false,
                        },
                    );
                }
            }
        }
        // 抓钩 (PilotGrapple) / 换弹 (PilotReload): 引擎无可观测源 → 不喂, 由参考模块自行过期
    }

    // 2. 敌方电烟炸开: sm token 里新出现的位置 (阵营 0 = 读不到 → 不喂, 免得拿自己的烟当敌情)
    let mut cur: Vec<(i32, i32, i32)> = Vec::with_capacity(smokes.len());
    for (x, y, z, t) in smokes {
        let key = (*x as i32, *y as i32, *z as i32);
        cur.push(key);
        if *t != 0 && *t != team && !b.seen_smoke.contains(&key) {
            b.audio.push_event(
                my_pos,
                self_is_titan,
                SoundEvent {
                    now,
                    kind: SoundKind::ElectricSmokePop,
                    pos: [*x, *y, *z],
                    is_enemy: true,
                    suppressed: false,
                },
            );
        }
    }
    b.seen_smoke = cur;

    // 3. 骑乘 / 拔电池: rd token (骑在我队泰坦背上的铁驭)
    for r in rodeo_riders_of(team, now) {
        let last = b.seen_rodeo.get(&r).copied().unwrap_or(-999.0);
        if now - last > 3.0 {
            b.seen_rodeo.insert(r, now);
            if let Some(rp) =
                unsafe { (helper.sv_funcs.get_player_by_index)(r as i32 + 1).as_mut() }
            {
                let mut rv = Vector3::ZERO;
                let rpos = unsafe { *rp.get_origin(&mut rv) };
                b.audio.push_event(
                    my_pos,
                    self_is_titan,
                    SoundEvent {
                        now,
                        kind: SoundKind::RodeoOrBatteryPull,
                        pos: [rpos.x, rpos.y, rpos.z],
                        is_enemy: true,
                        suppressed: false,
                    },
                );
            }
        }
    }
}

/// 受击事件喂入: dmg: token (victim = 我) 优先, 掉血兜底
fn feed_hits(b: &mut V59Bot, now: f32, my_idx: usize, hp: i32, helper: &CUserCmdHelper<'_>) {
    let dmg = if b.hp_prev >= 0 {
        (b.hp_prev - hp).max(0)
    } else {
        0
    };
    b.hp_prev = hp;

    let attackers = dmg_attacker_list(my_idx, now);
    if let Some(&a) = attackers.last() {
        let mut apos: Option<[f32; 3]> = None;
        if let Some(pa) = unsafe { (helper.sv_funcs.get_player_by_index)(a as i32 + 1).as_mut() } {
            let mut av = Vector3::ZERO;
            let p = unsafe { *pa.get_origin(&mut av) };
            apos = Some([p.x, p.y, p.z]);
        }
        if apos.is_some() {
            b.last_att_pos = apos;
        }
        b.last_attacker = a;
        b.hit.on_damaged(now, apos, dmg as f32, b.is_titan);
        b.last_dmg_t = now;
    } else if dmg > 3 {
        // 无归因兜底: 只知道掉血 (方向未知 → 保留旧攻击者坐标, 没有就只推进受击窗口)
        b.hit.on_damaged(now, None, dmg as f32, b.is_titan);
        b.last_dmg_t = now;
    }
}

/// 被骑乘判定: rd token 的骑乘者贴我 170u 内, 或任意敌方铁驭 140u 内
fn is_rodeod_now(origin: Vector3, team: i32, now: f32, helper: &CUserCmdHelper<'_>) -> bool {
    for r in rodeo_riders_of(team, now) {
        if let Some(rp) = unsafe { (helper.sv_funcs.get_player_by_index)(r as i32 + 1).as_mut() } {
            let mut rv = Vector3::ZERO;
            let rpos = unsafe { *rp.get_origin(&mut rv) };
            if distance(origin, rpos) < RODEO_RANGE {
                return true;
            }
        }
    }
    for e in enemy_player_iterator(team, helper) {
        let is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) };
        if is_t {
            continue;
        }
        let mut ev = Vector3::ZERO;
        let ep = unsafe { *e.get_origin(&mut ev) };
        if distance(origin, ep) < RODEO_FALLBACK_RANGE {
            return true;
        }
    }
    false
}

fn log_v59(b: &mut V59Bot, now: f32, f: impl FnOnce()) {
    if now - b.last_log_t > LOG_INTERVAL {
        b.last_log_t = now;
        f();
    }
}

// ===================== 铁驭侧 =====================
/// v5.9 铁驭听声预瞄 (无视野时朝声源提前架枪)
///
/// 为什么接管既有 v5.1.1 听声回头: 那版太钝 —— 延迟 0.50~1.15s + 掷概率(30~70%)不理 +
/// 冷却 1.2~2.6s + 转向 90~200°/s。本层参数全来自参考模块:
///   可听半径 420~1450 (消音 ×0.45) / 延迟 0.16~0.30s / 方向误差 ±7°~±16° / 按 priority 衰减排序
/// 拟人化照旧保留: 缓入缓出转头 + 只朝「大概那边」+ 一次声音只瞥一眼 (方向变 >22° 才重新瞥)
fn iron_preaim_tick(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    b: &mut V59Bot,
    now: f32,
    self_pos: [f32; 3],
    has_visual: bool,
) -> bool {
    let preaim = b.audio.query_preaim(now, self_pos, has_visual);
    let cur_yaw = cmd.world_view_angles.y;
    let cur_pitch = cmd.world_view_angles.x;

    if !preaim.active {
        // 声音记忆过期 → 允许下一次再来一眼
        b.glance_armed = true;
        return false;
    }

    let new_dir = wrap_yaw_d(preaim.target_yaw - b.glance_target_yaw).abs() > 22.0;
    if b.glance_armed && new_dir && now >= b.glance_now {
        let rate = if preaim.high_alert { 280.0 } else { 200.0 };
        let span_yaw = wrap_yaw_d(preaim.target_yaw - cur_yaw);
        let span_pitch = (preaim.target_pitch - cur_pitch).clamp(-40.0, 40.0);
        let dist_deg = span_yaw.abs().max(span_pitch.abs() * 1.4);
        let dur = (dist_deg / rate).clamp(0.16, 0.55);
        b.glance_armed = false;
        b.glance_now = now;
        b.glance_dur = dur;
        b.glance_until = now + dur + 0.28; // 瞥完停 0.28s
        b.glance_yaw0 = cur_yaw;
        b.glance_pitch0 = cur_pitch;
        b.glance_span_yaw = span_yaw;
        b.glance_span_pitch = span_pitch;
        b.glance_target_yaw = preaim.target_yaw;
    }
    if now >= b.glance_until {
        return false;
    }

    // 参考模块的 ready_at 已含 0.16~0.30s 反应延迟 → 这里直接缓入缓出转过去
    let u = ((now - b.glance_now) / b.glance_dur.max(0.05)).clamp(0.0, 1.0);
    let e = u * u * (3.0 - 2.0 * u);
    let yaw = wrap_yaw_d(b.glance_yaw0 + b.glance_span_yaw * e);
    let pitch = (b.glance_pitch0 + b.glance_span_pitch * e).clamp(-45.0, 45.0);
    cmd.world_view_angles.y = yaw;
    cmd.world_view_angles.x = pitch;
    cmd.world_view_angles.z = 0.0;
    cmd.camera_angles = cmd.world_view_angles;
    // 写回 aim_cur: 瞥完由 human_aim 从「瞥到的那边」缓速转回, 不 1 帧弹回 (v5.1.1 的抽帧坑)
    local_data.aim_cur = Vector3::new(pitch, yaw, 0.0);
    // 压住既有 v5.1.1 听声回头 (它慢), 免得两层抢镜头
    local_data.sound_until = local_data.sound_until.min(now);
    local_data.sound_cool_until = now + 0.35;
    // 听到很近的枪声/换弹 → 短时静音慢摸过去 (参考模块 walk_quietly)
    if preaim.walk_quietly && cmd.move_.x > 0.2 {
        cmd.buttons &= !(Action::Speed as u32);
        cmd.buttons |= Action::Walk as u32;
    }
    true
}

/// v6.2: 最近仍然新鲜的听声线索位置 (1.6s 内权重最高一条) —— 给赶路预瞄 / 抬头防空用
pub(super) fn latest_cue_pos(my_idx: usize, now: f32) -> Option<[f32; 3]> {
    let g = global().lock();
    let b = g.bots.get(&my_idx)?;
    let mut best: Option<([f32; 3], f32)> = None;
    for c in b.audio.cues.iter() {
        let age = now - c.heard_at;
        if age < 0.0 || age > 1.6 {
            continue;
        }
        let w = c.priority * (1.0 - age / 3.4).max(0.0);
        if best.map_or(true, |(_, bw)| w > bw) {
            best = Some((c.est_pos, w));
        }
    }
    best.map(|(p, _)| p)
}

/// 返回 true = 本 tick v5.9 铁驭层激活 (受击反应 或 听声预瞄 任一)
pub(super) fn iron_tick_and_apply_v59(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
) -> bool {
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    if is_titan {
        return false;
    }
    let now = helper.globals.curTime;
    let mut vv = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut vv) };
    let team = player.m_iTeamNum;
    let my_idx = get_player_index(player);
    let hp = player.m_iHealth;
    let hp_ratio = (hp as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
    let cur_yaw = cmd.world_view_angles.y;
    let self_pos = [origin.x, origin.y, origin.z];
    let smokes = script_aggro_hints(now).smokes;

    let mut g = global().lock();
    let b = g
        .bots
        .entry(my_idx)
        .or_insert_with(|| V59Bot::new(my_idx as u64 * 7919 + 13));
    b.is_titan = false;

    // 1. 喂事件: 听声 (铁驭也听) + 受击
    feed_sounds(b, now, self_pos, team, helper, &smokes);
    feed_hits(b, now, my_idx, hp, helper);

    // 2. 受击反应 (0.85s 窗口): 扭身横移 / 跳 / 蹲抖 / 残血撤掩体 / 战术技能
    let att_pos = if now - b.last_dmg_t <= ATTACKER_FRESH {
        b.last_att_pos
    } else {
        None
    };
    let has_los = att_pos
        .map(|ap| {
            let av = Vector3::new(ap[0], ap[1], ap[2]);
            trace_fraction_at_height(helper, player, origin, av, 36.0) > 0.9
        })
        .unwrap_or(false);

    let out = b.hit.tick(HitReactCtx {
        now,
        is_titan: false,
        self_pos,
        self_hp_ratio: hp_ratio,
        current_yaw: cur_yaw,
        dash_ready: false, // 铁驭没有 Dash
        has_los_to_attacker: has_los,
        // 引擎没有掩体求解器 → 参考模块自己走「斜后拉脱战」兜底
        nearest_cover_dir: None,
    });

    let mut hit_active = false;
    let mut jumped = false;
    let mut crouched = false;
    let mut tact = false;
    if out.active {
        hit_active = true;
        if let Some(m) = out.move_xy {
            apply_evade_local(cmd, m, out.prefer_evade_over_duel);
        }
        if out.trigger_jump {
            cmd.buttons |= Action::Jump as u32;
            cmd.move_.z = 1.0;
            jumped = true;
        }
        if out.trigger_crouch_dip {
            // 蹲一下破对面跟枪 (参考模块自带 0.18~0.42s 窗口, 出窗即不再给 Duck)
            cmd.buttons |= Action::Duck as u32;
            crouched = true;
        }
        if out.request_escape_tactical && now >= local_data.ability_next {
            // 战术技能槽 (兴奋剂/相位) — 与 v5.7 同一键位, ability_next 避免连按
            cmd.buttons |= Action::OffHand1 as u32;
            local_data.ability_next = now + 6.0;
            tact = true;
        }
    }
    // 铁驭瞄准一律交给 v4.6 受击急转 / human_aim (desired_yaw 丢弃)

    // 3. 听声预瞄 (只在没有视野目标时; 受击急转接管时 v57_tgt_visible 为真, 天然让位)
    let has_visual = local_data.v57_tgt_valid && local_data.v57_tgt_visible;
    let pre = iron_preaim_tick(cmd, local_data, b, now, self_pos, has_visual);

    if hit_active || pre {
        local_data.taunt.cancel();
        let att_idx = b.last_attacker;
        let dmg_seen = b.hit.recent_damage_sum;
        let evading = out.active && out.move_xy.is_some();
        let retreat = out.prefer_evade_over_duel;
        log_v59(b, now, || {
            log::info!(
                "TF2BOT v5.9 iron_hit: evade={} retreat={} jump={} crouch={} tact={} preaim={} vis={} att={} dmg={:.0} hp={:.2} yaw={:.0}",
                evading,
                retreat,
                jumped,
                crouched,
                tact,
                pre,
                has_visual,
                att_idx,
                dmg_seen,
                hp_ratio,
                cmd.world_view_angles.y
            );
        });
    }
    hit_active || pre
}

// ===================== 泰坦侧 =====================
/// 返回 true = 本 tick v5.9.1 泰坦层激活
/// 调用点 = titan_combat 末尾 (v58 泰坦换线之后, `cmd.camera_angles = ...` 之前)
pub(super) fn titan_tick_and_apply_v59(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
    target_pos: Option<Vector3>,
    has_los: bool,
) -> bool {
    let now = helper.globals.curTime;
    let mut vv = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut vv) };
    let team = player.m_iTeamNum;
    let my_idx = get_player_index(player);
    let hp = player.m_iHealth;
    let max_hp = player.m_iMaxHealth.max(1);
    let hp_ratio = (hp as f32 / max_hp as f32).clamp(0.0, 1.0);
    let own_class = get_player_titan_class(player).unwrap_or_default();
    let dash_cd = if matches!(own_class, TC::Ronin) { 1.8 } else { 2.6 };
    let dash_ready = now - local_data.last_dodge >= dash_cd;
    let cur_yaw = cmd.world_view_angles.y;
    let smokes = script_aggro_hints(now).smokes;

    let mut g = global().lock();
    let b = g
        .bots
        .entry(my_idx)
        .or_insert_with(|| V59Bot::new(my_idx as u64 * 7919 + 29));
    b.is_titan = true;
    let dt = if b.last_t > 0.0 {
        (now - b.last_t).clamp(0.004, 0.05)
    } else {
        0.016
    };
    b.last_t = now;

    // 1. 喂事件 (听声 + 受击)
    feed_sounds(
        b,
        now,
        [origin.x, origin.y, origin.z],
        team,
        helper,
        &smokes,
    );
    feed_hits(b, now, my_idx, hp, helper);

    let att_pos = if now - b.last_dmg_t <= ATTACKER_FRESH {
        b.last_att_pos
    } else {
        None
    };
    let attacker_is_behind = att_pos
        .map(|ap| {
            let dir = (ap[1] - origin.y).atan2(ap[0] - origin.x).to_degrees();
            wrap_yaw_d(dir - cur_yaw).abs() > 110.0
        })
        .unwrap_or(false);

    let ctx = TitanDefenseAndReactCtx {
        now,
        self_pos: [origin.x, origin.y, origin.z],
        self_yaw: cur_yaw,
        self_hp_ratio: hp_ratio,
        has_visual_target: target_pos.is_some() && has_los,
        dash_ready,
        // 防御技能门控 = 既有 titan_shield_next (v4.15 起同一冷却游标)
        defensive_skill_ready: now >= local_data.titan_shield_next,
        smoke_ready: now >= local_data.titan_smoke_next,
        is_rodeod: is_rodeod_now(origin, team, now, helper),
        // titan_recent_dmg 是 0..1 血比 → 换回绝对伤害 (参考模块阈值 850/900)
        // v6.1: 按预设 titan_defensive_react_dmg 折算 —— 参考模块本体 0 改动, 只缩放喂进去的伤害
        //       (阈值 850 对齐到预设值; 第二个 900 阈值同比例跟随, 近似口径)
        recent_burst_dmg: local_data.titan_recent_dmg
            * max_hp as f32
            * (850.0 / super::v60_apply::preset().titan_defensive_react_dmg.max(1.0)),
        last_hit_time: b.last_dmg_t,
        last_attacker_pos: att_pos,
        attacker_is_behind,
        nearest_cover_dir: None, // 引擎没有掩体求解器 → 参考模块走垂直侧移兜底
    };
    let out = evaluate_titan_audio_and_hit_react(ctx, &mut b.audio);
    if !out.active {
        return false;
    }

    if let Some(mv) = out.move_xy {
        apply_evade_local(cmd, mv, true);
    }
    let mut dashed = false;
    if out.trigger_dash && dash_ready {
        cmd.buttons |= Action::Dodge as u32;
        local_data.last_dodge = now;
        dashed = true;
    }
    let mut shield = false;
    if out.trigger_defensive_skill && now >= local_data.titan_shield_next {
        // 防御位: 涡流盾 / 剑挡 / 粒子墙 / 枪盾 / 热能盾 同一键
        cmd.buttons |= Action::OffHand1 as u32;
        local_data.titan_shield_next = now + 2.4;
        shield = true;
    }
    let mut smoked = false;
    if out.trigger_smoke_if_rodeod && now >= local_data.titan_smoke_next {
        // Ordnance 槽 = 电子烟 (与 v4.6 反铁驭 / v5.7.2 留烟反骑乘同一键)
        cmd.buttons |= Action::OffHand0 as u32;
        local_data.titan_smoke_next = now + 6.0;
        local_data.v57_own_smoke_t = now;
        smoked = true;
    }
    // 背后拍击: 听声 (抓钩/喷气/拔电池) 报背后有人 → 240u 内且确实在背后才拍
    let mut melee = false;
    if out.pre_melee_check_rear {
        for e in enemy_player_iterator(team, helper) {
            let mut ev = Vector3::ZERO;
            let ep = unsafe { *e.get_origin(&mut ev) };
            if distance(origin, ep) > 240.0 {
                continue;
            }
            let dir = (ep.y - origin.y).atan2(ep.x - origin.x).to_degrees();
            if wrap_yaw_d(dir - cur_yaw).abs() > 120.0 {
                cmd.buttons |= Action::Melee as u32;
                melee = true;
                break;
            }
        }
    }
    // 限速转身: 每 tick 最多转 max_turn_deg_per_sec * dt (185~265°/s, 不做 1 帧自瞄)
    if let Some(des) = out.desired_yaw {
        let max_step = out.max_turn_deg_per_sec * dt;
        let step = wrap_yaw_d(des - cur_yaw).clamp(-max_step, max_step);
        cmd.world_view_angles.y = cur_yaw + step;
    }
    local_data.taunt.cancel();

    let burst = local_data.titan_recent_dmg * max_hp as f32;
    let preaim = out.desired_yaw.is_some();
    let rear = out.pre_melee_check_rear;
    let new_yaw = cmd.world_view_angles.y;
    log_v59(b, now, || {
        log::info!(
            "TF2BOT v5.9 titan_react: preaim={} shield={} dash={} smoke={} melee={} rear={} behind={} dmg={:.0} hp={:.2} yaw={:.0}",
            preaim,
            shield,
            dashed,
            smoked,
            melee,
            rear,
            attacker_is_behind,
            burst,
            hp_ratio,
            new_yaw
        );
    });
    true
}
