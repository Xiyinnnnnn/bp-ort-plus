// bp-ort v6.2 接线层：去挂感瞄准 + 赶路胸口水平预瞄 + 长枪掩体纪律 + 飞天防空防扎堆
// 参考包 bp_ort_v6.2_human_aim_movement_discipline_2026-12-28 (桌面)
//
// 参考模块本体 0 改动 (lib.rs 用 #[path] 声明成合法模块名):
//   aim_de_robot_and_preaim_v6.2.rs           HumanVeteranAimProfile / PreaimCtx / compute_traverse_preaim
//   scoped_cover_discipline_v6.2.rs           ScopedCoverCtx / evaluate_scoped_cover_discipline
//   pilot_air_bias_and_anti_clump_v6.2.rs     AirWallBiasInput / evaluate_air_bias_and_anti_clump
//
// 本层做的事:
//   1. 预设覆盖: SweatyAce 的铁驭瞄准参数被 HumanVeteranAimProfile 顶掉 (跟枪 275 / 甩枪 395 /
//      索敌 0.15~0.23s / 锥角 ×0.94 / 空中惩罚 ×0.88) → human_aim 改从 pilot_preset() 取
//   2. 赶路预瞄: 无视野目标时把枪口稳在胸口水平线 (-1.5°), 有声音线索或前方 300u 有转角/门框
//      时提前架过去; 写回 aim_cur (真·预瞄, 不是纯镜头)
//   3. 长枪掩体纪律: 敌 <560u 回撤掩体, <390u 切副武器, 换弹/血 <65% 缩墙角, 偏离掩体拉回,
//      全程禁止朝空地前压 (去掉走向敌方的速度分量)
//   4. 飞天 + 防扎堆 + 防空: 侧向 ≤145u 有墙就起跳, 平地 ≥195u 起滑铲跳, 友军 <260u 横向斥力,
//      头顶 dz>75u 威胁 (听声线索 / 打我的人) 抬头搜索
//   5. 判活串: TF2BOT v6.2 pilot: / TF2BOT v6.2 sidearm_switch: / TF2BOT v6.2 titan_preaim:
//
// 近似口径见 taskbook/TF2Bot-v6.2去挂感预瞄与飞天身法v1.0.md
#![deny(clippy::unwrap_used, clippy::expect_used)]
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::OnceLock;

use parking_lot::Mutex;
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::{get_player_index, get_weaponx_name, lookup_ent, nudge_type};

use crate::aim_de_robot_and_preaim_v6_2::{compute_traverse_preaim, HumanVeteranAimProfile, PreaimCtx};
use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};
use crate::pilot_air_bias_and_anti_clump_v6_2::{evaluate_air_bias_and_anti_clump, AirWallBiasInput};
use crate::scoped_cover_discipline_v6_2::{evaluate_scoped_cover_discipline, ScopedCoverCtx};
use crate::sweaty_human_preset_v6_1::{BotDifficultyTier, BotTuningPreset};

use super::basic_combat::{dmg_attacker_list, head_blocked, pick_best_cover};

/// 判活串限频 (ms)
const LOG_MS: i32 = 1000;
/// 掩体/近墙重算周期 (s)
const COVER_RECALC_S: f32 = 0.40;
/// 头顶威胁高度差 (u)
const OVERHEAD_DZ: f32 = 75.0;
/// 转角探测距离 (u) 与阻挡阈值
const CORNER_PROBE_U: f32 = 300.0;
const CORNER_BLOCKED: f32 = 0.90;
/// 起跳最小间隔 (s)
const JUMP_MIN_INTERVAL_S: f32 = 0.35;

// ---------------------------------------------------------------- 预设覆盖

/// v6.2 拟人瞄准参数 (参考包 HumanVeteranAimProfile::default)
pub(super) fn aim_profile() -> HumanVeteranAimProfile {
    HumanVeteranAimProfile::default()
}

/// human_aim 的预设源: SweatyAce 的铁驭瞄准数值被 v6.2 profile 顶掉 (其余字段/档位不动)
pub(super) fn pilot_preset() -> BotTuningPreset {
    let tier = super::v60_apply::tier();
    let mut p = tier.preset();
    if tier == BotDifficultyTier::SweatyAce {
        let prof = aim_profile();
        p.pilot_acquire_delay_min_s = prof.acquire_delay_min_s;
        p.pilot_acquire_delay_max_s = prof.acquire_delay_max_s;
        p.pilot_track_deg_per_sec = prof.track_deg_per_sec;
        p.pilot_flick_deg_per_sec = prof.flick_deg_per_sec;
        p.pilot_fire_cone_scale = prof.fire_cone_scale;
        p.pilot_air_spread_penalty_scale = prof.air_spread_penalty_scale;
    }
    p
}

// ---------------------------------------------------------------- 每 bot 状态 (全局表, 不动 BotData)

#[derive(Default)]
struct V62Bot {
    last_t: f32,
    /// 回到最近掩体/墙角的方向 (单位向量 XY)
    cover_dir: Option<[f32; 2]>,
    /// 8 方向 190u 内有阻挡 = 站在掩体/墙角边
    near_cover: bool,
    cover_next: f32,
}

static G: OnceLock<Mutex<HashMap<usize, V62Bot>>> = OnceLock::new();

fn global() -> &'static Mutex<HashMap<usize, V62Bot>> {
    G.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 换局/换图: 清空缓存
pub(super) fn reset() {
    global().lock().clear();
}

// ---------------------------------------------------------------- 数学工具

fn wrap_yaw_d(mut d: f32) -> f32 {
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

/// 本地 (前, 右) → 世界 XY (与 v60_apply::local_to_world 同一套)
fn local_to_world(local: [f32; 2], yaw_deg: f32) -> [f32; 2] {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    [local[0] * cy + local[1] * sy, local[0] * sy - local[1] * cy]
}

/// 世界 XY → 本地 (前, 右): local_to_world 的逆
fn world_to_local(world: [f32; 2], yaw_deg: f32) -> [f32; 2] {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    [world[0] * cy + world[1] * sy, world[0] * sy - world[1] * cy]
}

fn unit_xy(x: f32, y: f32) -> [f32; 2] {
    let l = (x * x + y * y).sqrt();
    if l > 1e-4 {
        [x / l, y / l]
    } else {
        [0.0, 0.0]
    }
}

// ---------------------------------------------------------------- 武器 / 探针

/// 带瞄具长枪 / DMR / 狙击 (主武器或当前武器任一命中即算)
fn is_scoped_long_gun(name: &str) -> bool {
    matches!(
        name,
        "mp_weapon_sniper"
            | "mp_weapon_dmr"
            | "mp_weapon_doubletake"
            | "mp_weapon_g2"
            | "mp_weapon_hemlok"
            | "mp_weapon_defender"
            | "mp_weapon_charge_rifle"
    )
}

fn weapon_name(slot: i32, helper: &CUserCmdHelper<'_>) -> String {
    lookup_ent(slot, helper.sv_funcs)
        .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        .unwrap_or_default()
        .to_string()
}

/// 8 方向 190u 内是否有墙/掩体 (胸高): 与 pick_best_cover 同一套候选半径
fn probe_near_cover(helper: &CUserCmdHelper<'_>, player: &mut CPlayer, origin: Vector3) -> bool {
    let p = player as *mut CPlayer;
    let chest = origin + Vector3::new(0.0, 0.0, 110.0);
    for i in 0..8 {
        let ang = i as f32 * std::f32::consts::FRAC_PI_4;
        let end = chest + Vector3::new(ang.cos() * 190.0, ang.sin() * 190.0, 0.0);
        let (frac, _) = view_rate(helper, chest, end, p, true);
        if frac < 0.90 {
            return true;
        }
    }
    false
}

/// 前方 300u 胸高被挡 = 转角/门框/障碍在前 (拿被挡点当预瞄点)
fn corner_ahead_pos(
    helper: &CUserCmdHelper<'_>,
    player: &mut CPlayer,
    origin: Vector3,
    dir_xy: [f32; 2],
    speed_xy: f32,
) -> Option<[f32; 3]> {
    if speed_xy < 90.0 || (dir_xy[0] == 0.0 && dir_xy[1] == 0.0) {
        return None;
    }
    let chest = origin + Vector3::new(0.0, 0.0, 110.0);
    let end = Vector3::new(
        chest.x + dir_xy[0] * CORNER_PROBE_U,
        chest.y + dir_xy[1] * CORNER_PROBE_U,
        chest.z,
    );
    let (frac, _) = view_rate(helper, chest, end, player as *mut CPlayer, true);
    if frac < CORNER_BLOCKED {
        Some([
            chest.x + dir_xy[0] * CORNER_PROBE_U * frac,
            chest.y + dir_xy[1] * CORNER_PROBE_U * frac,
            chest.z,
        ])
    } else {
        None
    }
}

/// 头顶威胁: 1.6s 内听声线索 z 高于自身 75u+，或 2s 内打过我的人在上面
fn detect_overhead(
    helper: &CUserCmdHelper<'_>,
    my_idx: usize,
    now: f32,
    origin: Vector3,
) -> Option<[f32; 3]> {
    if let Some(p) = super::v59_apply::latest_cue_pos(my_idx, now) {
        if p[2] - origin.z > OVERHEAD_DZ {
            return Some(p);
        }
    }
    for idx in dmg_attacker_list(my_idx, now) {
        if let Some(pl) = unsafe { (helper.sv_funcs.get_player_by_index)(idx as i32 + 1).as_mut() } {
            let mut vv = Vector3::ZERO;
            let o = unsafe { *pl.get_origin(&mut vv) };
            if o.z - origin.z > OVERHEAD_DZ {
                return Some([o.x, o.y, o.z]);
            }
        }
    }
    None
}

/// 同队友军坐标 (XY), 400u 内最多 4 个, 不含自己
fn nearby_allies(helper: &CUserCmdHelper<'_>, team: i32, my_idx: usize, origin: Vector3) -> Vec<[f32; 2]> {
    let mut out: Vec<[f32; 2]> = Vec::new();
    let pred = |p: &CPlayer| p.m_iTeamNum == team;
    let it = player_iterator(&pred, helper);
    let mut vv = Vector3::ZERO;
    for p in it {
        if get_player_index(p) == my_idx {
            continue;
        }
        let o = unsafe { *p.get_origin(&mut vv) };
        let dx = o.x - origin.x;
        let dy = o.y - origin.y;
        if (dx * dx + dy * dy).sqrt() > 400.0 {
            continue;
        }
        out.push([o.x, o.y]);
        if out.len() >= 4 {
            break;
        }
    }
    out
}

fn log_rate(slot: &AtomicI32, now: f32, f: impl FnOnce()) {
    let ms = (now * 1000.0) as i32;
    if ms - slot.load(Ordering::Relaxed) >= LOG_MS {
        slot.store(ms, Ordering::Relaxed);
        f();
    }
}

/// 按限速把视角转向目标角, 同时写回 aim_cur (真·预瞄, 不是纯镜头)
fn apply_preaim_limited(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    target_yaw: f32,
    target_pitch: f32,
    max_turn_deg_per_sec: f32,
    dt: f32,
) {
    let cur_yaw = cmd.world_view_angles.y;
    let cur_pitch = cmd.world_view_angles.x;
    let step = max_turn_deg_per_sec * dt;
    let ny = wrap_yaw_d(cur_yaw + wrap_yaw_d(target_yaw - cur_yaw).clamp(-step, step));
    let np = (cur_pitch + (target_pitch - cur_pitch).clamp(-step, step)).clamp(-89.0, 89.0);
    cmd.world_view_angles.x = np;
    cmd.world_view_angles.y = ny;
    cmd.world_view_angles.z = 0.0;
    cmd.camera_angles = cmd.world_view_angles;
    local_data.aim_cur = Vector3::new(np, ny, 0.0);
}

// ---------------------------------------------------------------- 铁驭

/// 返回 true = 本 tick v6.2 层改过视角/走位
pub(super) fn iron_tick_and_apply_v62(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
    v59_active: bool,
) -> bool {
    if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) } {
        return false;
    }
    if v59_active {
        // 听声瞥枪接管镜头的一瞬 → 本层让位 (不抢镜头, 不叠走位)
        return false;
    }

    let now = helper.globals.curTime;
    let my_idx = get_player_index(player);
    let team = player.m_iTeamNum;
    let mut vv = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut vv) };
    let self_pos = [origin.x, origin.y, origin.z];
    let cur_yaw = cmd.world_view_angles.y;
    let hp_ratio = (player.m_iHealth as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    let mut vv2 = Vector3::ZERO;
    let vel = get_velocity_vector(helper, player, &mut vv2);
    let speed_xy = (vel.x * vel.x + vel.y * vel.y).sqrt();

    let primary = weapon_name(player.m_inventory.weapons[0], helper);
    let active = weapon_name(player.m_inventory.activeWeapon, helper);
    let long_gun = is_scoped_long_gun(&primary) || is_scoped_long_gun(&active);

    let has_visual = local_data.v57_tgt_valid && local_data.v57_tgt_visible;
    let target_dist = if local_data.v57_tgt_valid {
        distance(origin, local_data.v57_tgt)
    } else {
        9999.0
    };

    // 当前走位 (basic_combat 出口口径: cmd.move_ 相对「当时的 yaw」本地下达)
    let w0 = local_to_world([cmd.move_.x, cmd.move_.y], cur_yaw);
    let (mut wx, mut wy) = (w0[0], w0[1]);
    let wlen0 = (wx * wx + wy * wy).sqrt();
    let goal_dir = unit_xy(wx, wy);
    let mut moved = false;
    let mut jumped = false;
    let mut ducked = false;
    let mut preaimed = false;
    let mut overhead_look = false;
    let mut cover_retreat = false;
    let mut sidearm = false;
    let mut clump_n = 0usize;

    let mut g = global().lock();
    let st = g.entry(my_idx).or_default();
    let dt = if st.last_t <= 0.0 {
        1.0 / 60.0
    } else {
        (now - st.last_t).clamp(0.001, 0.05)
    };
    st.last_t = now;

    // ---------------- 1. 长枪掩体纪律 (v7.8: 只在残血 <50% 才找掩体/回缩; 满血硬刚不接管) ----------------
    if long_gun && local_data.v57_tgt_valid && hp_ratio < super::v78_apply::cover_hp_threshold() {
        if now >= st.cover_next {
            st.cover_next = now + COVER_RECALC_S;
            let enemy_is_titan = local_data.v57_tgt_is_titan;
            st.cover_dir =
                pick_best_cover(helper, player, origin, local_data.v57_tgt, enemy_is_titan)
                    .map(|c| unit_xy(c.x - origin.x, c.y - origin.y));
            st.near_cover = probe_near_cover(helper, player, origin);
        }
        let out = evaluate_scoped_cover_discipline(ScopedCoverCtx {
            is_titan: false,
            is_scoped_long_gun: long_gun,
            target_dist,
            has_los: local_data.v57_tgt_visible,
            near_cover_anchor: st.near_cover,
            back_to_cover_dir: st.cover_dir,
            self_pos,
            target_pos: [
                local_data.v57_tgt.x,
                local_data.v57_tgt.y,
                local_data.v57_tgt.z,
            ],
            self_hp_ratio: hp_ratio,
            is_reloading: cmd.buttons & Action::Reload as u32 != 0,
        });
        if out.active {
            sidearm = out.prefer_switch_sidearm;
            if let Some(m) = out.world_move_xy {
                // 明确要撤/回掩体: 直接覆盖方向, 至少 0.85 移速
                let sc = wlen0.max(0.85);
                wx = m[0] * sc;
                wy = m[1] * sc;
                moved = true;
                cover_retreat = true;
            } else if out.forbid_push_open_ground && wlen0 > 0.05 {
                // 只禁前压: 去掉朝敌分量留横向; 全被削掉就横拉
                let to_e = unit_xy(
                    local_data.v57_tgt.x - origin.x,
                    local_data.v57_tgt.y - origin.y,
                );
                let dot = goal_dir[0] * to_e[0] + goal_dir[1] * to_e[1];
                if dot > 0.35 {
                    let px = goal_dir[0] - to_e[0] * dot;
                    let py = goal_dir[1] - to_e[1] * dot;
                    let pl = (px * px + py * py).sqrt();
                    if pl > 0.15 {
                        let s = wlen0 / pl;
                        wx = px * s;
                        wy = py * s;
                    } else {
                        let side = if local_data.strafe_dir >= 0.0 { 1.0 } else { -1.0 };
                        wx = -to_e[1] * side * wlen0;
                        wy = to_e[0] * side * wlen0;
                    }
                    moved = true;
                }
            }
            if sidearm {
                // basic_combat 每 tick 会写 weaponselect=0 → 这里持续下发 1 才稳得住副武器
                cmd.weaponselect = 1;
                static SA_LOG: AtomicI32 = AtomicI32::new(-100000);
                log_rate(&SA_LOG, now, || {
                    log::info!(
                        "TF2BOT v6.2 sidearm_switch: w={} dist={:.0} hp={:.2}",
                        if active.is_empty() { "?" } else { &active },
                        target_dist,
                        hp_ratio
                    );
                });
            }
        }
    }

    // ---------------- 2. 头顶威胁 + 飞天/防扎堆 (世界 XY) ----------------
    let overhead_pos = if has_visual {
        None
    } else {
        detect_overhead(helper, my_idx, now, origin)
    };
    // 头顶威胁与是否在移动无关 (站着也要抬头)
    let mut overhead_look_target: Option<[f32; 3]> = overhead_pos;
    if wlen0 >= 0.15 {
        let wlen = (wx * wx + wy * wy).sqrt();
        let wdir = unit_xy(wx, wy);
        let perp = [-wdir[1], wdir[0]];
        let chest = origin + Vector3::new(0.0, 0.0, 110.0);
        // 侧向 145u 内可蹭墙 (胸高): 左右各一条 trace
        let mut wall: Option<([f32; 2], f32)> = None;
        if !long_gun && (wdir[0] != 0.0 || wdir[1] != 0.0) {
            for s in [1.0f32, -1.0] {
                let dx = perp[0] * s;
                let dy = perp[1] * s;
                let end = Vector3::new(chest.x + dx * 145.0, chest.y + dy * 145.0, chest.z);
                let (frac, _) = view_rate(helper, chest, end, player as *mut CPlayer, true);
                if frac < 0.90 {
                    let d = frac * 145.0;
                    if wall.map_or(true, |(_, bd): ([f32; 2], f32)| d < bd) {
                        wall = Some(([dx, dy], d));
                    }
                }
            }
        }
        let fwd_blocked = {
            let end = Vector3::new(
                chest.x + wdir[0] * 140.0,
                chest.y + wdir[1] * 140.0,
                chest.z,
            );
            let (frac, _) = view_rate(helper, chest, end, player as *mut CPlayer, true);
            frac < 0.85
        };
        let deadend = head_blocked(helper, player, origin) || fwd_blocked;
        let allies = nearby_allies(helper, team, my_idx, origin);
        let air = evaluate_air_bias_and_anti_clump(AirWallBiasInput {
            is_titan: false,
            is_scoped_long_gun: long_gun,
            on_ground,
            is_wallrunning: local_data.v55_parkour.wall_contact_start.is_some(),
            in_low_ceiling_or_deadend: deadend,
            speed_xy,
            self_pos,
            goal_dir_xy: wdir,
            nearest_runnable_wall: wall,
            nearby_allies_xy: &allies,
            overhead_threat_pos: overhead_pos,
        });
        let biased = air.biased_world_move_xy;
        let (bx, by) = (biased[0], biased[1]);
        if (bx * bx + by * by) > 1e-6 {
            let bw_dir = unit_xy(bx, by);
            let turned = (bw_dir[0] - wdir[0]).abs() + (bw_dir[1] - wdir[1]).abs();
            if turned > 0.05 {
                wx = bw_dir[0] * wlen;
                wy = bw_dir[1] * wlen;
                moved = true;
                // 只有真的被友军斥力推歪时才算扎堆
                if !allies.is_empty()
                    && (bw_dir[0] - wdir[0]).abs() + (bw_dir[1] - wdir[1]).abs() > 0.05
                {
                    clump_n = allies.len();
                }
            }
        }
        if air.trigger_jump && now >= local_data.last_jump_time + JUMP_MIN_INTERVAL_S {
            cmd.buttons |= Action::Jump as u32;
            cmd.move_.z = 1.0;
            local_data.last_jump_time = now;
            local_data.double_jumped = false;
            jumped = true;
        }
        if air.trigger_slide_duck
            && (jumped || now - local_data.last_jump_time <= 0.15)
        {
            // 滑铲只跟起跳配对: 起跳在冷却中时只蹲不跳 = 白白掉速
            cmd.buttons |= Action::Duck as u32;
            ducked = true;
        }
        if air.overhead_look_target.is_some() {
            overhead_look_target = air.overhead_look_target;
        }
    }

    // ---------------- 3. 赶路胸口水平预瞄 ----------------
    let explicit_look_down = local_data.taunt.active.is_some()
        || local_data.awall_until > now
        // 抓钩/滑索在架视角: 抬头看着锚点 (pitch < -12°) 或正按 Use 挂索 → 不抢镜头
        || local_data.grapple_release_at > now
        || cmd.world_view_angles.x < -12.0
        || cmd.buttons & Action::Use as u32 != 0;
    if !has_visual && !explicit_look_down {
        // 声音线索优先, 没有就看前方 300u 有没有转角/门框
        let upcoming = match super::v59_apply::latest_cue_pos(my_idx, now) {
            Some(p) => Some(p),
            None => super::v711_apply::last_seen_preaim(
                local_data.v711_last_seen_pos,
                local_data.v711_last_seen_vel,
                local_data.v711_last_seen_t,
                now,
            )
            .map(|v| [v.x, v.y, v.z]) // v7.11 预瞄增强: 3s 内见过的敌人 → 提前把准星摆到他将露头的位置 (胸口高)
            .or_else(|| corner_ahead_pos(helper, player, origin, goal_dir, speed_xy)),
        };
        let ang = compute_traverse_preaim(PreaimCtx {
            is_titan: false,
            has_visual_target: has_visual,
            explicit_look_down,
            self_pos,
            // 无线索时传当前 yaw (只校正俯仰, 不与寻路/抖步抢镜头)
            move_yaw_deg: cur_yaw,
            upcoming_corner_or_audio_pos: upcoming,
        });
        if ang.active {
            apply_preaim_limited(
                cmd,
                local_data,
                ang.target_yaw_deg,
                ang.target_pitch_deg,
                ang.max_turn_deg_per_sec,
                dt,
            );
            preaimed = true;
        }
        // 头顶威胁优先级更高: 大仰角抬头搜索 (参考模块 overhead_look_target)
        if let Some(p) = overhead_look_target {
            let eye = origin + Vector3::new(0.0, 0.0, 64.0);
            let want = look_at(eye, Vector3::new(p[0], p[1], p[2]));
            apply_preaim_limited(cmd, local_data, want.y, want.x, 200.0, dt);
            overhead_look = true;
            preaimed = false;
        }
    }

    // ---------------- 4. 世界 → 最终视角 回写本地下达 ----------------
    if moved {
        let final_yaw = cmd.world_view_angles.y;
        let loc = world_to_local([wx, wy], final_yaw);
        cmd.move_ = Vector3::new(
            loc[0].clamp(-1.0, 1.0),
            loc[1].clamp(-1.0, 1.0),
            cmd.move_.z,
        );
    }

    let active_any = preaimed || overhead_look || moved || jumped || ducked;

    static SLOT: AtomicI32 = AtomicI32::new(-1000000);
    log_rate(&SLOT, now, || {
        log::info!(
            "TF2BOT v6.2 pilot: w={} preaim={} pitch={:.0} longgun={} back={} sidearm={} clump={} air_jump={} slide={} overhead={} vis={} dist={:.0} speed={:.0}",
            if active.is_empty() { "?" } else { &active },
            preaimed,
            cmd.world_view_angles.x,
            long_gun,
            cover_retreat,
            sidearm,
            clump_n,
            jumped,
            ducked,
            overhead_look,
            has_visual,
            target_dist,
            speed_xy
        );
    });
    active_any
}

// ---------------------------------------------------------------- 泰坦 (只做赶路预瞄)

/// 返回 true = 改过视角
pub(super) fn titan_tick_and_apply_v62(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
) -> bool {
    if !unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) } {
        return false;
    }
    let now = helper.globals.curTime;
    let my_idx = get_player_index(player);
    let mut vv = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut vv) };
    let has_visual = local_data.v57_tgt_valid && local_data.v57_tgt_visible;
    let cur_yaw = cmd.world_view_angles.y;

    let mut g = global().lock();
    let st = g.entry(my_idx).or_default();
    let dt = if st.last_t <= 0.0 {
        1.0 / 60.0
    } else {
        (now - st.last_t).clamp(0.001, 0.05)
    };
    st.last_t = now;

    let explicit_look_down = local_data.taunt.active.is_some();
    let cue = super::v59_apply::latest_cue_pos(my_idx, now);
    let ang = compute_traverse_preaim(PreaimCtx {
        is_titan: true,
        has_visual_target: has_visual,
        explicit_look_down,
        self_pos: [origin.x, origin.y, origin.z],
        move_yaw_deg: cur_yaw,
        upcoming_corner_or_audio_pos: cue,
    });
    if !ang.active {
        return false;
    }
    apply_preaim_limited(
        cmd,
        local_data,
        ang.target_yaw_deg,
        ang.target_pitch_deg,
        ang.max_turn_deg_per_sec,
        dt,
    );

    static SLOT_T: AtomicI32 = AtomicI32::new(-1000000);
    log_rate(&SLOT_T, now, || {
        log::info!(
            "TF2BOT v6.2 titan_preaim: pitch={:.0} yaw={:.0} cue={} vis={}",
            cmd.world_view_angles.x,
            cmd.world_view_angles.y,
            cue.is_some(),
            has_visual
        );
    });
    true
}
