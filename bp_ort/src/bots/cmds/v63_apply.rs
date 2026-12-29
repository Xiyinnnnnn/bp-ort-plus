// bp-ort v6.3 接线层
// 参考包 bp_ort_v6.3_final_handoff_2026-12-28.zip (桌面)
//
// 参考模块本体 0 改动 (lib.rs 用 #[path] 声明成合法模块名):
//   fast_route_selector_v6.3.rs         RouteSurfaceKind / CandidateMoveLine / pick_fastest_tactical_line
//   run_and_gun_enforcer_v6.3.rs        RunAndGunCtx / enforce_run_and_gun_momentum
//   frag_ballistics_airburst_v6.3.rs    solve_frag_airburst / FragSolution
//   preaim_precision_and_sniper_v6.3.rs evaluate_preaim_precision / PreaimPrecisionCtx
// (包内 dual_channel_mixer_v6.0.rs / weapon_mobility_policy_v6.0.rs 与仓库内字节一致, 没动)
//
// 本层做的事:
//   1. 高速路线选择 (赶路): 每 0.5s 用射线给 5 条候选机动线打分 (墙跑 > 高点 > 滑铲跳 > 掩体边缘 > 平地)
//      → 存成「相对导航方向的偏转角」, 中间 tick 复用 (省射线), 选到墙跑/滑铲跳/高点就顺手起跳
//   2. 边跑边打硬性底线 (开火/跟枪期): 交给混合器之前把世界方向 + 移速底线算好
//      (只 4 个特例放行停脚, 由 v60_apply 的 explicit_stop 传进来)
//   3. 真抛物线雷: 铁驭捏雷的抛射角/捏雷时长换成 solve_frag_airburst 的解 (Source: pitch 负值抬头)
//   4. 预瞄收口 + 狙击门控 + 弹道提前量: human_aim 里的开火锥角与开枪门槛
//
// 近似口径 (引擎无 API 的项):
//   - 「墙跑候选」= 候选方向侧向 130u 内探测到墙 (view_rate < 0.45), 不是真的墙跑状态
//   - 「高点」= 候选方向 220u 处竖直探测到的地面高于自身 +30u
//   - 「暴露风险」= 前方 340u 净空 + 两侧 130u 净空的经验值 (不做敌人视线三角)
//   - 「弹道提前量」只给确实有飞行时间的枪 (doubletake); Kraber/DMR/G2 即时命中不提前量
#![deny(clippy::unwrap_used, clippy::expect_used)]
use std::sync::atomic::{AtomicI32, Ordering};

use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::nudge_type;

use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};
use crate::frag_ballistics_airburst_v6_3::{solve_frag_airburst, FragSolution};
use crate::fast_route_selector_v6_3::{
    pick_fastest_tactical_line, CandidateMoveLine, RouteSurfaceKind,
};
use crate::preaim_precision_and_sniper_v6_3::{evaluate_preaim_precision, PreaimPrecisionCtx};
use crate::run_and_gun_enforcer_v6_3::{enforce_run_and_gun_momentum, RunAndGunCtx};

/// 判活串限频 (ms)
const LOG_MS: i32 = 1000;
/// 路线重算间隔 (s) —— 射线成本: 5 候选 × 3 条
const ROUTE_RECOMPUTE_SEC: f32 = 0.5;
/// 路线偏转上限 (度) —— 不许把导航方向掰太远
const ROUTE_MAX_DYAW: f32 = 56.0;
/// 候选偏转角 (度)
const ROUTE_OFFSETS: [f32; 5] = [0.0, 28.0, -28.0, 52.0, -52.0];

fn log_rate(slot: &AtomicI32, now: f32, f: impl FnOnce()) {
    let ms = (now * 1000.0) as i32;
    if ms - slot.load(Ordering::Relaxed) >= LOG_MS {
        slot.store(ms, Ordering::Relaxed);
        f();
    }
}

// ---------------------------------------------------------------- 弹道武器初速

/// v6.3: 弹道武器初速 (u/s); 0 = 即时命中
/// 只填确实有飞行时间的枪; Kraber / DMR / G2 是即时命中, 保持 0
pub(super) fn projectile_speed_of(name: &str) -> f32 {
    match name {
        "mp_weapon_doubletake" => 2500.0,
        _ => 0.0,
    }
}

// ---------------------------------------------------------------- 1. 高速路线选择

fn rot2(dir: [f32; 2], deg: f32) -> [f32; 2] {
    let (s, c) = deg.to_radians().sin_cos();
    [dir[0] * c - dir[1] * s, dir[0] * s + dir[1] * c]
}

fn kind_id(k: RouteSurfaceKind) -> u8 {
    match k {
        RouteSurfaceKind::OpenFlatJog => 0,
        RouteSurfaceKind::SlideHopLane => 1,
        RouteSurfaceKind::WallRunLane => 2,
        RouteSurfaceKind::CoverEdgePeek => 3,
        RouteSurfaceKind::HighGroundRoute => 4,
    }
}

/// 赶路期路线选择 (挂在 v6.0 混合器之前, 只改 Body 世界方向, 不碰准星)
/// 返回 (新世界方向, 是否要起跳); None = 不介入 (战斗中 / 空中 / 没方向)
pub(super) fn pilot_route_select(
    cmd: &CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    world: [f32; 2],
    busy: bool,
) -> Option<([f32; 2], bool)> {
    let now = helper.globals.curTime;
    let len = (world[0] * world[0] + world[1] * world[1]).sqrt();
    if busy || len < 0.05 {
        return None;
    }
    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    // 空中交给 v5.5 蹭墙跳 / v5.7 滑铲跳, 本层只在地面选线
    if !on_ground {
        local_data.v63_route_t = 0.0;
        return None;
    }

    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let base = [world[0] / len, world[1] / len];

    if local_data.v63_route_t <= 0.0 || now - local_data.v63_route_t >= ROUTE_RECOMPUTE_SEC {
        let eye = Vector3::new(origin.x, origin.y, origin.z + 60.0);
        let ptr = player as *const CPlayer as *mut CPlayer;

        // 目标方向 (算一致度用)
        let goal = local_data.target_pos;
        let gdx = goal.x - origin.x;
        let gdy = goal.y - origin.y;
        let glen = (gdx * gdx + gdy * gdy).sqrt();
        let has_goal = glen > 120.0;
        let gdir = if has_goal {
            [gdx / glen, gdy / glen]
        } else {
            base
        };

        let mut cands: Vec<CandidateMoveLine> = Vec::with_capacity(ROUTE_OFFSETS.len());
        let mut dyaws: Vec<f32> = Vec::with_capacity(ROUTE_OFFSETS.len());
        for off in ROUTE_OFFSETS.iter() {
            let d = rot2(base, *off);

            // 前方 340u 净空 (0..1)
            let fwd_to = Vector3::new(origin.x + d[0] * 340.0, origin.y + d[1] * 340.0, eye.z);
            let clear = view_rate(helper, eye, fwd_to, ptr, true).0;

            // 两侧 130u 净空 → 有没有可蹭的墙 + 掩体
            let perp = [-d[1], d[0]];
            let l_to = Vector3::new(origin.x + perp[0] * 130.0, origin.y + perp[1] * 130.0, eye.z);
            let r_to =
                Vector3::new(origin.x - perp[0] * 130.0, origin.y - perp[1] * 130.0, eye.z);
            let l_clear = view_rate(helper, eye, l_to, ptr, true).0;
            let r_clear = view_rate(helper, eye, r_to, ptr, true).0;
            let side_min = l_clear.min(r_clear);

            // 高点判定: 候选方向 220u 处竖直探测 (上 96 / 下 24)
            // 注: view_rate 的 delta 会加 GROUND_OFFSET(0,0,20) → 向下 120u 实际按 100u 算
            let ax = origin.x + d[0] * 220.0;
            let ay = origin.y + d[1] * 220.0;
            let top = Vector3::new(ax, ay, origin.z + 96.0);
            let bot = Vector3::new(ax, ay, origin.z - 24.0);
            let vfrac = view_rate(helper, top, bot, ptr, true).0;
            let high_ground =
                (0.12..0.96).contains(&vfrac) && top.z - vfrac * 100.0 > origin.z + 30.0;
            // v6.26 修: 原来 drop_off = vfrac>=1.0, 但那个探针只到 origin.z-24 (扣 +20 偏移=4u),
            // 平地上一打空就把方向全判成「落差」→ cands=0 → route jump=false (日志 95/110 次不跳).
            // 改用深探针 (向下 180u): 平地必命中, 真断崖才 1.0
            let deep_bot = Vector3::new(ax, ay, origin.z - 160.0);
            let deep_up = Vector3::new(ax, ay, origin.z + 20.0);
            let deep = view_rate(helper, deep_up, deep_bot, ptr, true).0;
            let drop_off = deep >= 1.0;

            // 太堵 / 是落差的方向直接淘汰 (不往墙上顶, 免得靠 unstick 拉回来)
            if clear < 0.60 || drop_off {
                continue;
            }

            let kind = if side_min < 0.45 && clear > 0.85 {
                RouteSurfaceKind::WallRunLane
            } else if side_min < 0.62 {
                RouteSurfaceKind::CoverEdgePeek
            } else if high_ground {
                RouteSurfaceKind::HighGroundRoute
            } else if clear > 0.92 {
                RouteSurfaceKind::SlideHopLane
            } else {
                RouteSurfaceKind::OpenFlatJog
            };

            let speed = match kind {
                RouteSurfaceKind::WallRunLane => 520.0,
                RouteSurfaceKind::SlideHopLane => 420.0,
                RouteSurfaceKind::HighGroundRoute => 330.0,
                RouteSurfaceKind::CoverEdgePeek => 280.0,
                RouteSurfaceKind::OpenFlatJog => 260.0,
            };
            let cover = (1.0 - side_min / 0.90).clamp(0.0, 1.0);
            let align = (d[0] * gdir[0] + d[1] * gdir[1]).clamp(-1.0, 1.0);
            let risk = if clear > 0.88 && side_min > 0.80 {
                0.90
            } else if clear > 0.70 {
                0.55
            } else {
                0.30
            };
            dyaws.push(*off);
            cands.push(CandidateMoveLine {
                kind,
                world_dir_xy: d,
                expected_speed_ups: speed,
                cover_score: cover,
                goal_alignment: align,
                open_exposure_risk: risk,
            });
        }

        let hp_ratio = player.m_iHealth as f32 / player.m_iMaxHealth.max(1) as f32;
        let damaged_or_reloading =
            hp_ratio < 0.55 || cmd.buttons & Action::Reload as u32 != 0;
        let prefers_long_cover = local_data.weapon_class == 1;

        let pick = pick_fastest_tactical_line(damaged_or_reloading, prefers_long_cover, &cands);
        let (dyaw, kind, jump) = match pick {
            Some(p) => {
                // 找回对应候选的偏转角
                let mut dy = 0.0;
                for (i, d) in cands.iter().enumerate() {
                    if (d.world_dir_xy[0] - p.world_dir_xy[0]).abs() < 1e-4
                        && (d.world_dir_xy[1] - p.world_dir_xy[1]).abs() < 1e-4
                    {
                        dy = dyaws[i];
                        break;
                    }
                }
                (dy.clamp(-ROUTE_MAX_DYAW, ROUTE_MAX_DYAW), kind_id(p.kind), p.want_jump_to_wall_or_hop)
            }
            None => (0.0, 0, false),
        };

        // 滞回: 距上次换线不足 1.0s 且新线偏转与旧线差 <= 30° → 不改 (防左右横跳)
        let keep_old = local_data.v63_route_kind != 0
            && now - local_data.v63_route_chg_t < 1.0
            && (dyaw - local_data.v63_route_dyaw).abs() <= 30.0;
        local_data.v63_route_t = now;
        if !keep_old {
            local_data.v63_route_dyaw = dyaw;
            local_data.v63_route_kind = kind;
            local_data.v63_route_jump = jump;
            local_data.v63_route_chg_t = now;
        }

        static SLOT: AtomicI32 = AtomicI32::new(-1000000);
        log_rate(&SLOT, now, || {
            log::info!(
                "TF2BOT v6.3 route: kind={} dyaw={:.0} align_goal={} ground_ok jump={} cands={} keep_old={}",
                local_data.v63_route_kind,
                local_data.v63_route_dyaw,
                has_goal,
                local_data.v63_route_jump,
                cands.len(),
                keep_old
            );
        });
    }

    let out = rot2(base, local_data.v63_route_dyaw);
    let out = [out[0] * len, out[1] * len];

    let mut jump = false;
    if local_data.v63_route_jump && now >= local_data.v63_jump_next {
        jump = true;
        local_data.v63_jump_next = now + 0.85;
    }
    Some((out, jump))
}

// ---------------------------------------------------------------- 2. 边跑边打硬性底线

/// 铁驭: 开火/跟枪期间强制保留最小移速 + 战斗横移 (挂在混合器之前)
/// None = 没在开火 / 显式停脚放行 → 调用方走原来的「开火不锁脚」兜底
pub(super) fn pilot_run_and_gun(
    cmd: &mut CUserCmd,
    player: &CPlayer,
    helper: &CUserCmdHelper,
    local_data: &BotData,
    world: [f32; 2],
    explicit_stop: bool,
    firing: bool,
    zooming: bool,
) -> Option<([f32; 2], f32)> {
    if explicit_stop {
        return None;
    }
    let now = helper.globals.curTime;
    let tracking =
        firing || zooming || (local_data.seen_time > 0.0 && (now - local_data.seen_time) < 0.4);
    if !tracking {
        return None;
    }
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    let tpos = local_data.v57_tgt;
    let ctx = RunAndGunCtx {
        now,
        is_titan: false,
        is_firing_or_tracking: true,
        explicit_stop_allowed: false,
        target_pos: [tpos.x, tpos.y, tpos.z],
        self_pos: [origin.x, origin.y, origin.z],
        cur_world_move_xy: world,
        cur_move_scale: 1.0,
        bot_seed: local_data.edict as u64,
        on_ground,
        is_scoped_sniper: local_data.weapon_class == 1,
    };
    let out = enforce_run_and_gun_momentum(ctx);

    // 交火期跳跃变向 / 空中滑铲蹲 (都带冷却)
    if out.trigger_jump_evade && on_ground && now >= local_data.v63_jump_next {
        cmd.buttons |= Action::Jump as u32;
    }
    // v6.26 修: 原来 !on_ground 时按 Duck → 空中一直蹲着 (日志 78 次 duck=true ground=false) = 滑铲跳黏地板
    if out.trigger_slide_duck && on_ground && now >= local_data.v63_jump_next {
        cmd.buttons |= Action::Duck as u32;
    }

    static SLOT: AtomicI32 = AtomicI32::new(-1000000);
    log_rate(&SLOT, now, || {
        log::info!(
            "TF2BOT v6.3 run_and_gun: iron scale={:.2} w=({:.2},{:.2}) jump={} duck={} ground={} scoped={}",
            out.enforced_move_scale,
            out.enforced_world_move_xy[0],
            out.enforced_world_move_xy[1],
            out.trigger_jump_evade,
            out.trigger_slide_duck,
            on_ground,
            ctx.is_scoped_sniper
        );
    });
    Some((out.enforced_world_move_xy, out.enforced_move_scale))
}

/// 泰坦: 开火期间最小移速 0.90 + 战斗横移
pub(super) fn titan_run_and_gun(
    cmd: &mut CUserCmd,
    player: &CPlayer,
    helper: &CUserCmdHelper,
    local_data: &BotData,
    world: [f32; 2],
    explicit_stop: bool,
    firing: bool,
    zooming: bool,
) -> Option<([f32; 2], f32)> {
    if explicit_stop {
        return None;
    }
    let now = helper.globals.curTime;
    let tracking =
        firing || zooming || (local_data.seen_time > 0.0 && (now - local_data.seen_time) < 0.4);
    if !tracking {
        return None;
    }
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let tpos = local_data.v57_tgt;
    let ctx = RunAndGunCtx {
        now,
        is_titan: true,
        is_firing_or_tracking: true,
        explicit_stop_allowed: false,
        target_pos: [tpos.x, tpos.y, tpos.z],
        self_pos: [origin.x, origin.y, origin.z],
        cur_world_move_xy: world,
        cur_move_scale: 1.0,
        bot_seed: local_data.edict as u64,
        on_ground: true,
        is_scoped_sniper: false,
    };
    let out = enforce_run_and_gun_momentum(ctx);
    let _ = cmd;

    static SLOT_T: AtomicI32 = AtomicI32::new(-1000000);
    log_rate(&SLOT_T, now, || {
        log::info!(
            "TF2BOT v6.3 run_and_gun: titan scale={:.2} w=({:.2},{:.2})",
            out.enforced_move_scale,
            out.enforced_world_move_xy[0],
            out.enforced_world_move_xy[1]
        );
    });
    Some((out.enforced_world_move_xy, out.enforced_move_scale))
}

// ---------------------------------------------------------------- 3. 真抛物线雷

/// 铁驭捏雷的抛射解 (v5.7 捏雷块的瞄准角/捏雷时长来源)
/// 做头顶净空探测 (眼睛往上 220u) —— 室内低顶直接判无效, 回退 v5.7 朴素抬升
pub(super) fn frag_solution(
    helper: &CUserCmdHelper,
    player: &CPlayer,
    origin: Vector3,
    target_pos: [f32; 3],
    target_vel: [f32; 3],
) -> Option<FragSolution> {
    let eye = crate::bots::cmds::titan_v52::attacker_eye_pos([origin.x, origin.y, origin.z], false);
    let eye_v = Vector3::new(eye[0], eye[1], eye[2]);
    let up = Vector3::new(eye[0], eye[1], eye[2] + 220.0);
    let ptr = player as *const CPlayer as *mut CPlayer;
    let ceiling_ok = view_rate(helper, eye_v, up, ptr, true).0 > 0.90;

    let sol = solve_frag_airburst(eye, target_pos, target_vel, ceiling_ok);
    if sol.valid {
        Some(sol)
    } else {
        None
    }
}

// ---------------------------------------------------------------- 4. 预瞄收口 / 狙击门控 / 弹道提前量

/// human_aim 用: 返回 (开火锥角缩放, 狙击开枪门控角)
pub(super) fn preaim_precision(
    local_data: &BotData,
    wc: u8,
    angle_to_crosshair_deg: f32,
) -> (f32, f32) {
    let ctx = PreaimPrecisionCtx {
        is_sniper_or_dmr: wc == 1,
        angle_to_crosshair_deg,
        target_dist: 0.0,
        projectile_speed_ups: None,
        target_pos: [0.0; 3],
        target_vel: [0.0; 3],
    };
    let out = evaluate_preaim_precision(ctx);
    let _ = local_data;
    (out.fire_cone_scale, out.sniper_fire_gate_deg)
}

/// human_aim 用: 弹道武器提前量后的瞄准点 (无弹道速度则原样返回目标点)
pub(super) fn lead_aim_point(
    local_data: &BotData,
    wc: u8,
    origin: Vector3,
    target: Vector3,
) -> Vector3 {
    let spd = local_data.v63_proj_speed;
    if spd <= 0.0 {
        return target;
    }
    let vel = local_data.v63_tgt_vel;
    let dist = distance3(origin, target);
    let ctx = PreaimPrecisionCtx {
        is_sniper_or_dmr: wc == 1,
        angle_to_crosshair_deg: 0.0,
        target_dist: dist,
        projectile_speed_ups: Some(spd),
        target_pos: [target.x, target.y, target.z],
        target_vel: [vel.x, vel.y, vel.z],
    };
    let out = evaluate_preaim_precision(ctx);
    Vector3::new(out.lead_aim_pos[0], out.lead_aim_pos[1], out.lead_aim_pos[2])
}
