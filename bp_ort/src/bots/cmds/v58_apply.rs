// bp-ort v5.8 战报感知与全局仇恨脑接线层 (参考包 bp_ort_v5.8_killfeed_aggro_brain_2026-12-28)
//
// 参考包两个模块本体 0 改动:
//   killfeed_v58.rs     团队共享公开战报追踪器 (捞薯条/连杀王 bounty、个人复仇、路线阵亡热度)
//   aggro_lane_v58.rs   综合威胁评分 (当前威胁 + 制裁 + 复仇 + 队友集火) 与连死换线学习器
//
// 本层做的事:
//   1. 把 gnut `kf:` token (AddCallback_OnPlayerKilled 记的公开战报) 喂进 KillfeedTracker, seq 去重
//   2. 目标倾斜: 铁驭 aggro_pick_target / 泰坦 titan_fallback_target 用 planner 选出的目标 +26/20/16 分
//      (硬约束: 只调优先级, 眼前贴脸威胁的即时分远大于 26 分, 绝不会隔墙盯仇人)
//   3. 换线: 当前路线阵亡热度 >= 1.65 时, 前进中给本地移动向量叠一层横向推力 (gain 0.55)
//   4. 判活串: TF2BOT v5.8 kf: / TF2BOT v5.8 lane: / TF2BOT v5.8 aggro:
//
// v5.8.1 (参考包 bp_ort_v5.8.1_titan_killfeed_adapter_2026-12-28):
//   泰坦侧改走 `titan_killfeed_adapter_v581` —— 远处普通铁驭清零战报加分 (不丢正面战线) +
//   泰坦也吃 `pick_titan_safe_lane` 换线偏航 (判活串 TF2BOT v5.8.1 titan_lane:)
//
// 近似口径见 taskbook/TF2Bot-v5.8战报感知与全局仇恨脑v1.0.md
#![deny(clippy::unwrap_used, clippy::expect_used)]
use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::Mutex;
use rrplug::prelude::*;

use crate::bindings::CUserCmd;

use super::aggro_lane_v58::{choose_adaptive_attack_lane, pick_best_aggro_target, CandidateTarget};
use super::basic_combat::{map_bbox, script_aggro_hints};
use super::killfeed_v58::{EntityId, KillFeedEvent, KillfeedTracker, LaneId};
use super::titan_killfeed_adapter_v581::{
    pick_titan_aggro_with_killfeed, pick_titan_safe_lane, TitanCandidateExtra,
};

/// v5.8 目标候选 (caller 填, 引擎能观测到的量)
pub(super) struct V58Cand {
    pub idx: usize,
    pub is_titan: bool,
    pub is_pilot: bool,
    pub is_grunt: bool,
    pub dist: f32,
    pub has_los: bool,
    pub attacking_me: bool,
    pub ally_engaging: bool,
    pub hp_ratio: f32,
    /// v5.8.1 泰坦护栏: 该铁驭是否拿着反泰坦武器 / 正在骑乘偷电池 (铁驭路径恒 false)
    pub is_at_or_rodeo: bool,
}

struct V58Global {
    /// gnut 战报序号 (单调递增) 去重游标
    last_seq: u32,
    /// 每队一个 tracker (队伍视角不同: 谁击杀我队 / 哪条线我队死得多)
    trackers: HashMap<i32, KillfeedTracker>,
    last_sync: f32,
    kf_log_t: f32,
    aggro_log_t: f32,
    lane_log_t: f32,
    kf_total: u32,
}

impl Default for V58Global {
    fn default() -> Self {
        Self {
            last_seq: 0,
            trackers: HashMap::new(),
            last_sync: -999.0,
            kf_log_t: -999.0,
            aggro_log_t: -999.0,
            lane_log_t: -999.0,
            kf_total: 0,
        }
    }
}

static G: OnceLock<Mutex<V58Global>> = OnceLock::new();

fn global() -> &'static Mutex<V58Global> {
    G.get_or_init(|| Mutex::new(V58Global::default()))
}

pub(super) fn reset() {
    let mut g = global().lock();
    g.last_seq = 0;
    g.trackers.clear();
    g.last_sync = -999.0;
    g.kf_log_t = -999.0;
    g.aggro_log_t = -999.0;
    g.lane_log_t = -999.0;
    g.kf_total = 0;
}

/// 横向分带: |u| < 0.33 Mid / 0.33~0.72 Left·Right / >= 0.72 Flank
/// u = 以地图 bbox 长轴为推进轴、短轴为横向的归一化坐标 (-1..1)
/// (数据来自 data/mobility/<map>.txt 的量化格 J/S/H; 取不到地图数据就退回 Mid)
pub(super) fn lane_of_pos(pos: [f32; 3], mapname: &str) -> LaneId {
    let Some((u, _, _)) = lateral_u(pos, mapname) else {
        return LaneId::Mid;
    };
    if u.abs() < 0.33 {
        LaneId::Mid
    } else if u.abs() >= 0.72 {
        LaneId::Flank
    } else if u < 0.0 {
        LaneId::Left
    } else {
        LaneId::Right
    }
}

/// -> (我的横向归一化坐标 u, 横向单位向量 (世界 xy), 横向半宽 (世界单位))
fn lateral_u(pos: [f32; 3], mapname: &str) -> Option<(f32, [f32; 2], f32)> {
    let (x0, x1, y0, y1) = map_bbox(mapname)?;
    let wx = (x1 - x0).max(1.0);
    let wy = (y1 - y0).max(1.0);
    // 主轴 = 更长那条 (地图一般沿两边阵营连线拉长), 另一条当横向
    let (lat_pos, lat_min, lat_span, axis) = if wx >= wy {
        (pos[1], y0, wy, [0.0f32, 1.0f32])
    } else {
        (pos[0], x0, wx, [1.0f32, 0.0f32])
    };
    let half = lat_span * 0.5;
    let u = ((lat_pos - (lat_min + half)) / half).clamp(-1.0, 1.0);
    Some((u, axis, half))
}

fn lane_center_u(lane: LaneId, my_u: f32) -> f32 {
    match lane {
        LaneId::Mid => 0.0,
        LaneId::Left => -0.525,
        LaneId::Right => 0.525,
        // 外圈: 走我当前这一侧的外沿
        LaneId::Flank => {
            if my_u < 0.0 {
                -0.86
            } else {
                0.86
            }
        }
    }
}

fn lane_name(lane: LaneId) -> &'static str {
    match lane {
        LaneId::Left => "Left",
        LaneId::Mid => "Mid",
        LaneId::Right => "Right",
        LaneId::Flank => "Flank",
    }
}

/// 0.2s 限频: 喂 gnut 战报 + 衰减热度 (tracker 查询前必须 decay, 否则阵亡热度永远不降)
fn update(now: f32) {
    {
        let mut g = global().lock();
        if (now - g.last_sync).abs() < 0.2 {
            return;
        }
        g.last_sync = now;
        for tr in g.trackers.values_mut() {
            tr.decay(now);
        }
    }

    let hints = script_aggro_hints(now);
    if hints.killfeed.is_empty() {
        return;
    }
    let mapname = hints.mapname.clone();
    let mut g = global().lock();

    let mut fresh: Vec<_> = hints
        .killfeed
        .iter()
        .copied()
        .filter(|k| k.seq > g.last_seq)
        .collect();
    if fresh.is_empty() {
        return;
    }
    fresh.sort_by_key(|k| k.seq);
    g.last_seq = fresh.last().map(|k| k.seq).unwrap_or(g.last_seq);

    // 先把两队 tracker 建出来 (战报里的队伍), 免得 tracker 晚建丢事件
    for k in &fresh {
        for t in [k.killer_team, k.victim_team] {
            if (0..=8).contains(&t) {
                g.trackers
                    .entry(t)
                    .or_insert_with(|| KillfeedTracker::new(t));
            }
        }
    }

    for k in &fresh {
        let ev = KillFeedEvent {
            now,
            killer: EntityId(k.killer as u32),
            killer_team: k.killer_team,
            victim: if k.victim >= 0 {
                EntityId(k.victim as u32)
            } else {
                EntityId(u32::MAX) // 小兵/NPC: 只记威胁分, 不作为复仇对象
            },
            victim_team: k.victim_team,
            victim_is_pilot: k.victim_kind == 1,
            victim_is_titan: k.victim_kind == 2,
            victim_is_grunt: k.victim_kind == 3,
            lane: lane_of_pos(k.pos, &mapname),
            event_pos: k.pos,
        };
        for tr in g.trackers.values_mut() {
            tr.on_kill(ev);
        }
        g.kf_total += 1;
    }

    if now - g.kf_log_t >= 1.5 {
        g.kf_log_t = now;
        let bounty = g.trackers.values().next().and_then(|tr| tr.current_bounty_target());
        log::info!(
            "TF2BOT v5.8 kf: n={} seq={} teams={} bounty={}",
            g.kf_total,
            g.last_seq,
            g.trackers.len(),
            bounty
                .map(|(id, s)| format!("{}:{:.1}", id.0, s))
                .unwrap_or_else(|| "-".to_string())
        );
    }
}

/// planner 选出的最优目标 → 倾斜分 (制裁 26 / 复仇 20 / 集火助攻 16, 与参考包加分一致)
/// 返回 (目标 player_index, 加分, 标志位 1=bounty 2=revenge 4=coop)
pub(super) fn planner_bonus(
    team: i32,
    my_idx: usize,
    bot_is_titan: bool,
    now: f32,
    cands: &[V58Cand],
) -> Option<(usize, f32, u8)> {
    if cands.is_empty() {
        return None;
    }
    update(now);
    let mut g = global().lock();
    let tr = g
        .trackers
        .entry(team)
        .or_insert_with(|| KillfeedTracker::new(team));
    let targets: Vec<CandidateTarget> = cands
        .iter()
        .map(|c| CandidateTarget {
            id: EntityId(c.idx as u32),
            is_titan: c.is_titan,
            is_pilot: c.is_pilot,
            is_grunt: c.is_grunt,
            dist: c.dist,
            has_los: c.has_los,
            actively_attacking_me: c.attacking_me,
            ally_engaging_target: c.ally_engaging,
            hp_ratio: c.hp_ratio,
        })
        .collect();
    let d = pick_best_aggro_target(now, EntityId(my_idx as u32), bot_is_titan, tr, &targets)?;
    let mut flags = 0u8;
    let mut bonus = 0.0f32;
    if d.is_bounty_hunt {
        flags |= 1;
        bonus += 26.0;
    }
    if d.is_revenge {
        flags |= 2;
        bonus += 20.0;
    }
    if d.is_coop_assist {
        flags |= 4;
        bonus += 16.0;
    }
    if bonus <= 0.0 {
        return None;
    }
    Some((d.target_id.0 as usize, bonus, flags))
}

pub(super) fn log_aggro(
    kind: &str,
    my_idx: usize,
    tgt: usize,
    bonus: f32,
    flags: u8,
    now: f32,
) {
    {
        let mut g = global().lock();
        if (now - g.aggro_log_t).abs() < 1.5 {
            return;
        }
        g.aggro_log_t = now;
    }
    log::info!(
        "TF2BOT v5.8 aggro: {} bot={} tgt={} bonus={:.0} flags={}{}{}",
        kind,
        my_idx,
        tgt,
        bonus,
        if flags & 1 != 0 { "bounty " } else { "" },
        if flags & 2 != 0 { "revenge " } else { "" },
        if flags & 4 != 0 { "coop" } else { "" }
    );
}

/// v5.8.1: 横向推力核心 (铁驭/泰坦共用) —— 往 `best` 带的中心偏 (gain 0.55, 保持模长)
/// 只在推进时由调用方放行; 世界换算 fwd=(cos,sin) right=(sin,-cos) 与 apply_move_local 同源
fn steer_to_lane(cmd: &mut CUserCmd, my_u: f32, axis: [f32; 2], best: LaneId) -> bool {
    let delta = lane_center_u(best, my_u) - my_u;
    let s = if delta >= 0.0 { 1.0f32 } else { -1.0f32 };
    let yaw = cmd.world_view_angles.y.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let wf = axis[0] * cy + axis[1] * sy; // 横向轴 · 前
    let wr = axis[0] * sy - axis[1] * cy; // 横向轴 · 右

    let (f, r) = (cmd.move_.x, cmd.move_.y);
    let mag = (f * f + r * r).sqrt();
    if mag < 1e-3 {
        return false;
    }
    let gain = 0.55f32;
    let nf = f + gain * mag * s * wf;
    let nr = r + gain * mag * s * wr;
    let nmag = (nf * nf + nr * nr).sqrt();
    if nmag < 1e-3 {
        return false;
    }
    cmd.move_.x = nf / nmag * mag;
    cmd.move_.y = nr / nmag * mag;
    true
}

/// 铁驭换线偏航: 当前路线阵亡热度 >= 1.65 → 前进中往风险最低的路线叠横向推力
/// (只在 cmd.move_.x > 0.3 时生效, 保持原移动向量模长, 不碰寻路/视角)
pub(super) fn pilot_lane_steer(
    cmd: &mut CUserCmd,
    origin: Vector3,
    team: i32,
    my_idx: usize,
    now: f32,
) {
    if cmd.move_.x <= 0.3 {
        return;
    }
    update(now);
    let hints = script_aggro_hints(now);
    let mapname = hints.mapname;
    let pos = [origin.x, origin.y, origin.z];
    let Some((my_u, axis, _half)) = lateral_u(pos, &mapname) else {
        return;
    };
    let cur = lane_of_pos(pos, &mapname);

    let mut g = global().lock();
    let Some(tr) = g.trackers.get(&team) else {
        return;
    };
    let me = EntityId(my_idx as u32);
    let risk = tr.lane_risk(me, cur);
    if risk < 1.65 {
        return;
    }
    let bounty = tr.current_bounty_target();
    let bounty_lane = bounty
        .and_then(|(id, _)| tr.enemies.get(&id).and_then(|r| r.last_seen_lane));
    let wants_flank = bounty.is_some();
    let best = choose_adaptive_attack_lane(me, cur, tr, bounty_lane, wants_flank);
    if best == cur {
        return;
    }

    if !steer_to_lane(cmd, my_u, axis, best) {
        return;
    }

    if (now - g.lane_log_t).abs() >= 1.5 {
        g.lane_log_t = now;
        log::info!(
            "TF2BOT v5.8 lane: bot={} cur={} risk={:.2} -> best={} u={:.2} flank={}",
            my_idx,
            lane_name(cur),
            risk,
            lane_name(best),
            my_u,
            wants_flank
        );
    }
}

/// v5.8.1 泰坦换线: 走参考包 `pick_titan_safe_lane` (当前主路友军泰坦连死 risk>=1.9 → 绕开连杀王主路)
/// 与铁驭同一套横向推力核心, 只在推进 (cmd.move_.x > 0.3) 时生效
pub(super) fn titan_lane_steer(
    cmd: &mut CUserCmd,
    origin: Vector3,
    team: i32,
    my_idx: usize,
    now: f32,
) {
    if cmd.move_.x <= 0.3 {
        return;
    }
    update(now);
    let hints = script_aggro_hints(now);
    let mapname = hints.mapname;
    let pos = [origin.x, origin.y, origin.z];
    let Some((my_u, axis, _half)) = lateral_u(pos, &mapname) else {
        return;
    };
    let cur = lane_of_pos(pos, &mapname);

    let mut g = global().lock();
    let Some(tr) = g.trackers.get(&team) else {
        return;
    };
    let me = EntityId(my_idx as u32);
    let risk = tr.lane_risk(me, cur);
    let best = pick_titan_safe_lane(me, cur, tr);
    if best == cur {
        return;
    }
    if !steer_to_lane(cmd, my_u, axis, best) {
        return;
    }
    if (now - g.lane_log_t).abs() >= 1.5 {
        g.lane_log_t = now;
        log::info!(
            "TF2BOT v5.8.1 titan_lane: bot={} cur={} risk={:.2} -> best={} u={:.2}",
            my_idx,
            lane_name(cur),
            risk,
            lane_name(best),
            my_u
        );
    }
}

/// v5.8.1 泰坦侧目标倾斜: 走参考包 `pick_titan_aggro_with_killfeed` 适配器
/// (敌方泰坦/近距离反泰坦·骑乘铁驭才吃满加分; 远处普通铁驭不给战报倾斜 → 不丢正面战线)
pub(super) fn titan_planner_bonus(
    team: i32,
    my_idx: usize,
    now: f32,
    cands: &[V58Cand],
) -> Option<(usize, f32)> {
    if cands.is_empty() {
        return None;
    }
    update(now);
    let tgt;
    let bonus;
    let flags;
    {
        let mut g = global().lock();
        let tr = g
            .trackers
            .entry(team)
            .or_insert_with(|| KillfeedTracker::new(team));
        let extras: Vec<TitanCandidateExtra> = cands
            .iter()
            .map(|c| TitanCandidateExtra {
                base: CandidateTarget {
                    id: EntityId(c.idx as u32),
                    is_titan: c.is_titan,
                    is_pilot: c.is_pilot,
                    is_grunt: c.is_grunt,
                    dist: c.dist,
                    has_los: c.has_los,
                    actively_attacking_me: c.attacking_me,
                    ally_engaging_target: c.ally_engaging,
                    hp_ratio: c.hp_ratio,
                },
                is_at_or_rodeo_pilot: c.is_at_or_rodeo,
            })
            .collect();
        let d = pick_titan_aggro_with_killfeed(now, EntityId(my_idx as u32), tr, &extras)?;
        tgt = d.target_id.0 as usize;
        // README 护栏「远处 (>1100u) 普通捞兵铁驭直接清零制裁/复仇加分」
        if let Some(c) = cands.iter().find(|c| c.idx == tgt) {
            // v7.14: 连杀王/刷分王 (全局仇恨 mult > 1.0) 豁免「>1100u 普通铁驭清零」
            if c.is_pilot
                && !c.is_at_or_rodeo
                && c.dist > 1100.0
                && !c.attacking_me
                && super::v714_aggro::threat_mult(c.idx, now) <= 1.0
            {
                return None;
            }
        }
        let mut f = 0u8;
        let mut b = 0.0f32;
        if d.is_bounty_hunt {
            f |= 1;
            b += 26.0;
        }
        if d.is_revenge {
            f |= 2;
            b += 20.0;
        }
        if d.is_coop_assist {
            f |= 4;
            b += 16.0;
        }
        if b <= 0.0 {
            return None;
        }
        flags = f;
        bonus = b;
    }
    log_aggro("titan", my_idx, tgt, bonus, flags, now);
    Some((tgt, bonus))
}
