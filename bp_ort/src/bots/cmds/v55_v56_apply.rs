// bp-ort v5.5+v5.6 合并包接线层 (2026-12-28 合入, 参考包 bp_ort_v5.5_v5.6_merged_2026-12-27)
// 接入顺序 (README): hazard(最高) → northstar_repo(titan_combat 内, 蓄力前) → grapple_rodeo → wall_parkour
// 任一激活 → local_data.taunt.cancel() (一边机动一边蹲起 = 送头)
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::{get_player_index, nudge_type};

use crate::{
    bindings::{Action, CUserCmd},
    bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*},
    utils::{get_net_var, get_weaponx_name, lookup_ent},
};

use super::basic_combat::script_aggro_hints;
use super::grapple_rodeo_v55::{GrappleRodeoCtx, GrappleRodeoPhase};
use super::hazard_v55::{evaluate_hazard_evasion, HazardEntity, HazardKind};
use super::titan_own_smoke_guard_v572::is_enemy_electric_smoke;
use super::wall_parkour_v55::{ParkourContext, WallHit};

fn log_v55(tag: &str, now: f32, f: impl FnOnce()) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static LAST: AtomicI32 = AtomicI32::new(-100000);
    let ms = (now * 1000.0) as i32;
    if ms - LAST.load(Ordering::Relaxed) > 900 {
        LAST.store(ms, Ordering::Relaxed);
        let _ = tag;
        f();
    }
}

/// 世界 (x, y) 方向 → Source yaw (度). 用于把世界规避向量换成 view yaw + Forward
fn yaw_of_world(xy: [f32; 2]) -> Option<f32> {
    if xy[0].abs() + xy[1].abs() < 1e-3 {
        return None;
    }
    Some(xy[1].atan2(xy[0]).to_degrees())
}

fn apply_move_world(cmd: &mut CUserCmd, xy: [f32; 2]) {
    if let Some(yaw) = yaw_of_world(xy) {
        cmd.world_view_angles.y = yaw;
        cmd.camera_angles = cmd.world_view_angles;
    }
    cmd.move_ = Vector3::new(1.0, 0.0, 0.0);
    cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
}

/// 铁驭侧 tick (泰坦直接 return false: 北极星找枪线在 titan_combat 内接)
/// 返回: 是否有任一 v5.5 模块激活 (调用方据此 cancel taunt)
pub(super) fn iron_tick_and_apply(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
) -> bool {
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    if is_titan {
        return false;
    }

    let now = helper.globals.curTime;
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let team = player.m_iTeamNum;
    let mut any_active = false;

    // 最近敌方泰坦 (hazard 骑乘判定 / grapple_rodeo 都要)
    let mut nearest_enemy_titan: Option<(f32, Vector3, Vector3)> = None; // (dist, pos, view angles)
    for t in enemy_titan_iterator(helper, team) {
        let mut tv = Vector3::ZERO;
        let tpos = unsafe { *t.get_origin(&mut tv) };
        let d = distance3(origin, tpos);
        if nearest_enemy_titan.map(|(bd, _, _)| d < bd).unwrap_or(true) {
            let mut av = Vector3::ZERO;
            let ang = unsafe { *(helper.sv_funcs.view_angles)(t, &mut av) };
            nearest_enemy_titan = Some((d, tpos, ang));
        }
    }
    // 骑乘中 = 贴在敌方泰坦 175u 内且比它高 (在背上)
    let is_rodeoing = nearest_enemy_titan
        .map(|(d, tp, _)| d < 175.0 && origin.z > tp.z + 60.0)
        .unwrap_or(false);

    // ================= 1. hazard_evasion_v5.5 (最高优先级) =================
    {
        // v5.7.3: 构造逻辑抽成 collect_enemy_hazards (泰坦侧也要用同一套)
        let (hazards, smoke_near, _inside_enemy_smoke) =
            collect_enemy_hazards(now, team, origin, local_data);

        if !hazards.is_empty() {
            let out = evaluate_hazard_evasion(
                [origin.x, origin.y, origin.z],
                false,
                is_rodeoing,
                smoke_near && is_rodeoing,
                &hazards,
            );
            if out.active {
                any_active = true;
                // 先打断一切输出 (逃生优先)
                cmd.buttons &= !(Action::Attack as u32
                    | Action::Melee as u32
                    | Action::OffHand0 as u32
                    | Action::OffHand2 as u32
                    | Action::OffHand3 as u32
                    | Action::OffHand4 as u32
                    | Action::Duck as u32);
                apply_move_world(cmd, out.move_xy);
                if out.trigger_jump || out.bail_rodeo {
                    cmd.buttons |= Action::Jump as u32;
                    cmd.move_.z = 1.0;
                }
                log_v55("hazard", now, || {
                    log::info!(
                        "TF2BOT v5.5 hazard: bail={} jump={} urgency={:.2} n={} smoke_near={} rodeo={}",
                        out.bail_rodeo,
                        out.trigger_jump,
                        out.urgency,
                        hazards.len(),
                        smoke_near,
                        is_rodeoing
                    );
                });
            }
        }
    }

    // ================= 3. pilot_grapple_rodeo_v5.5 =================
    if !any_active {
        let has_grapple = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
            .map(|n| n == "mp_ability_grapple")
            .unwrap_or(false);
        let grapple_ready = now >= local_data.ability_next; // 近似: 与 v3.9 钩爪共用一个 CD 计时
        let has_battery = get_net_var(player, c"batteryCount", 191, helper.sv_funcs).unwrap_or(0) > 0;

        // 泰坦正脸 vs 我: 夹角 (>=52° 才安全 → 背对/侧对)
        let (angle_deg, los) = match nearest_enemy_titan {
            Some((_, tpos, ang)) => {
                let my_dir_yaw = (origin.y - tpos.y).atan2(origin.x - tpos.x).to_degrees();
                let mut d = (ang.y - my_dir_yaw).abs() % 360.0;
                if d > 180.0 {
                    d = 360.0 - d;
                }
                let f = trace_fraction_at_height(helper, player, origin, tpos, 36.0);
                (d, f > 0.85)
            },
            None => (0.0, false),
        };

        let ctx = GrappleRodeoCtx {
            now,
            is_titan: false,
            has_grapple_loadout: has_grapple,
            grapple_ready,
            is_rodeoing,
            has_battery,
            self_pos: [origin.x, origin.y, origin.z],
            target_titan_pos: nearest_enemy_titan.map(|(_, p, _)| [p.x, p.y, p.z]),
            target_titan_aim_angle_deg: angle_deg,
            target_titan_has_los: los,
            friendly_low_titan_pos: None, // 未接: 友方残血泰坦点名 (待实机看要不要补)
            safe_escape_pos: Some([origin.x, origin.y, origin.z]),
        };
        let out = local_data.v55_grapple.tick(ctx);
        if out.active {
            any_active = true;
            if let Some(aim) = out.aim_pos {
                let a = look_at(origin, Vector3::new(aim[0], aim[1], aim[2]));
                cmd.world_view_angles = a;
                cmd.camera_angles = a;
            }
            if out.fire_tactical_grapple {
                cmd.buttons |= Action::OffHand1 as u32; // 与 v3.9 钩爪同键
                local_data.ability_next = now + 3.2;
                local_data.grapple_release_at = now + 0.42;
            }
            if out.trigger_jump {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
            }
            if out.move_xy.is_some() {
                cmd.move_ = Vector3::new(1.0, 0.0, 0.0);
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
            }
            let ph = local_data.v55_grapple.phase;
            log_v55("grapple", now, || {
                log::info!(
                    "TF2BOT v5.5 grapple_rodeo: phase={:?} fire={} battery={} angle={:.0} los={} dist={:.0}",
                    ph,
                    out.fire_tactical_grapple,
                    has_battery,
                    angle_deg,
                    los,
                    nearest_enemy_titan.map(|(d, _, _)| d).unwrap_or(-1.0)
                );
            });
        }
    }

    // ================= 4. pilot_wall_parkour_v5.5 =================
    if !any_active {
        let on_ground = unsafe {
            (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player))
        } != 0;
        let mut vv = Vector3::ZERO;
        let speed_xy = get_velocity_length(helper, player, &mut vv);

        let yaw_r = cmd.world_view_angles.y.to_radians();
        let fwd = [yaw_r.cos(), yaw_r.sin()];
        let left_dir = [-fwd[1], fwd[0]];
        let right_dir = [fwd[1], -fwd[0]];
        let probe = |d: [f32; 2]| -> Option<WallHit> {
            const PROBE: f32 = 260.0; // v6.32 再放宽: 260u 内探到墙就主动靠过去墙跑 (原来路中间根本没墙可蹭)
            let to = Vector3::new(
                origin.x + d[0] * PROBE,
                origin.y + d[1] * PROBE,
                origin.z,
            );
            let f = trace_fraction_at_height(helper, player, origin, to, 40.0);
            if f < 0.97 {
                let dist = f * PROBE;
                if dist <= 250.0 {
                    return Some(WallHit {
                        dist,
                        normal_xy: [-d[0], -d[1]],
                    });
                }
            }
            None
        };

        // 目标点: bot_set_target_pos (哨兵 10000) → 哨兵就沿当前视角前推 400u
        let goal = if local_data.target_pos.x.abs() > 9000.0 || local_data.target_pos.y.abs() > 9000.0
        {
            Vector3::new(
                origin.x + fwd[0] * 400.0,
                origin.y + fwd[1] * 400.0,
                origin.z,
            )
        } else {
            local_data.target_pos
        };

        // v6.31 破循环: 原来 is_wallrunning = 空中 && speed_xy>380, 而 380 只有墙跑本身给得起
        // → 蹬墙段永远不执行 → 永不墙跑。改成按「空中 + 侧壁贴住」判定(墙跑的真实判据)
        let wl_now = probe(left_dir);
        let wr_now = probe(right_dir);
        let wf_now = probe(fwd);
        let on_wall_air = !on_ground
            && (wl_now.map(|h| h.dist <= 64.0).unwrap_or(false)
                || wr_now.map(|h| h.dist <= 64.0).unwrap_or(false));

        let pctx = ParkourContext {
            now,
            is_titan: false,
            on_ground,
            is_wallrunning: on_wall_air,
            speed_xy,
            self_pos: [origin.x, origin.y, origin.z],
            goal_pos: [goal.x, goal.y, goal.z],
            wall_left: wl_now,
            wall_right: wr_now,
            wall_front: wf_now,
            // v7.5: 接上真实卡住计时 (低速 <60 持续多久) —— 之前写死 0.0
            stuck_time: if speed_xy < 60.0 { now - local_data.stuck_since } else { 0.0 },
            wants_fast_traverse: true,
        };
        let pout = local_data.v55_parkour.tick(pctx);
        if pout.active {
            any_active = true;
            if pout.force_crouch_release {
                cmd.buttons &= !(Action::Duck as u32);
            }
            if let Some(mv) = pout.move_xy {
                apply_move_world(cmd, mv);
            }
            if pout.yaw_bias_deg.abs() > 0.01 {
                cmd.world_view_angles.y += pout.yaw_bias_deg;
                cmd.camera_angles = cmd.world_view_angles;
            }
            if pout.trigger_jump {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
            }
            log_v55("parkour", now, || {
                log::info!(
                    "TF2BOT v5.5 parkour: jump={} ground={} spd={:.0} wallrow={}",
                    pout.trigger_jump,
                    on_ground,
                    speed_xy,
                    pctx.wall_left.is_some() as u8 + pctx.wall_right.is_some() as u8
                );
            });
        }
    }

    if any_active {
        local_data.taunt.cancel(); // README #5: 机动中禁止蹲起嘲讽
        let _ = get_player_index(player);
    }
    any_active
}

#[allow(dead_code)]
fn _phase_unused(p: GrappleRodeoPhase) -> bool {
    p == GrappleRodeoPhase::Idle
}

// ================= v5.6 northstar_reposition (泰坦 / 仅北极星, 在 titan_combat 蓄力块之前调用) =================
use shared::classes::{get_player_titan_class, TitanClass as TC};
use super::northstar_repo_v56::{NorthstarRepoCtx, NorthstarRepoMode};

/// 返回 true = 本 tick 由找枪线接管了走位 (调用方不用其它 move 覆写)
pub(super) fn northstar_repo_apply(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    origin: Vector3,
    target_pos: Option<Vector3>,
    has_los_now: bool,
    hp_ratio: f32,
) -> bool {
    if !matches!(get_player_titan_class(player), Some(TC::Northstar)) {
        return false;
    }
    let now = helper.globals.curTime;

    let Some(tpos) = target_pos else {
        local_data.v56_ns_repo.los_blocked_since = None;
        return false;
    };

    let dx = tpos.x - origin.x;
    let dy = tpos.y - origin.y;
    let dist = (dx * dx + dy * dy).sqrt().max(1.0);
    let fx = dx / dist;
    let fy = dy / dist;
    // 参考包约定: 右 = (fwd_y, -fwd_x), 左 = (-fwd_y, fwd_x)
    let rx = fy;
    let ry = -fx;

    let probe_los = |ox: f32, oy: f32, oz: f32| -> bool {
        let p = Vector3::new(origin.x + ox, origin.y + oy, origin.z + oz);
        trace_fraction_at_height(helper, player, p, tpos, 95.0) > 0.95
    };

    let ctx = NorthstarRepoCtx {
        now,
        is_northstar: true,
        has_los_now,
        los_left_160_ok: probe_los(-rx * 160.0, -ry * 160.0, 0.0),
        los_right_160_ok: probe_los(rx * 160.0, ry * 160.0, 0.0),
        los_left_280_ok: probe_los(-rx * 280.0, -ry * 280.0, 0.0),
        los_right_280_ok: probe_los(rx * 280.0, ry * 280.0, 0.0),
        los_vtol_high_ok: probe_los(0.0, 0.0, 255.0),
        vtol_ready: false, // 未接: VTOL 触发键/可用状态暂无数据源 (实机看要不要补)
        dash_ready: now - local_data.last_dodge >= 2.6,
        self_hp_ratio: hp_ratio,
        visible_enemy_titans: 1, // 未接: 保守当 1 (vtol_ready=false 时不起作用)
        self_pos: [origin.x, origin.y, origin.z],
        target_pos: [tpos.x, tpos.y, tpos.z],
        preferred_flank_sign: if local_data.titan_move_dir >= 0.0 { 1.0 } else { -1.0 },
    };

    let out = local_data.v56_ns_repo.tick(ctx);
    if !out.active {
        return false;
    }

    // 世界方向 → CUserCmd.move_ (前, 右) 视角相对坐标
    let yaw = helper.angles.y.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let mf = out.move_xy[0] * cy + out.move_xy[1] * sy;
    let mr = out.move_xy[0] * sy - out.move_xy[1] * cy;
    cmd.move_ = Vector3::new(mf, mr, 0.0);
    cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
    if out.trigger_dash {
        cmd.buttons |= Action::Dodge as u32;
        local_data.last_dodge = now;
    }
    if out.clear_attack {
        cmd.buttons &= !(Action::Attack as u32);
    }
    if out.keep_railgun_charging {
        cmd.buttons |= Action::Zoom as u32;
    }

    log_v55("ns-repo", now, || {
        log::info!(
            "TF2BOT v5.6 northstar_repo: mode={:?} move=({:.2},{:.2}) dash={} dist={:.0} hp={:.2}",
            out.mode.unwrap_or(NorthstarRepoMode::HasLos),
            out.move_xy[0],
            out.move_xy[1],
            out.trigger_dash,
            dist,
            hp_ratio
        );
    });
    true
}

/// v5.7.3: 敌方投掷物 (hz token) + 敌方电烟 (sm token) → hazard 列表. 铁驭与泰坦共用.
/// - hz: `team` 段直接比对 (`h.team == 自己队` → 跳过)
/// - sm: v5.7.2 起带 team 段; 阵营比对走 `is_enemy_electric_smoke`
///   (team 读不到(0) 且「自己放烟 2.5s 内 + 320u 内」→ 按己方烟, 不躲)
/// 返回 (hazards, 260u 内敌方烟?, 240u 内敌方烟?)
pub(super) fn collect_enemy_hazards(
    now: f32,
    team: i32,
    origin: Vector3,
    local_data: &BotData,
) -> (Vec<HazardEntity>, bool, bool) {
    let hints = script_aggro_hints(now);
    let mut hazards: Vec<HazardEntity> = Vec::new();
    for h in hints.hazards.iter() {
        if h.team == team {
            continue;
        }
        let kind = match h.kind {
            1 => HazardKind::FragGrenade,
            2 => HazardKind::ArcGrenade,
            3 => HazardKind::GravityStar,
            4 => HazardKind::Firestar,
            5 => HazardKind::ElectricSmoke,
            6 => HazardKind::Tick,
            _ => continue,
        };
        hazards.push(HazardEntity {
            kind,
            pos: h.pos,
            vel: h.vel,
            is_enemy: true,
            time_to_detonate: None,
        });
    }
    let mut smoke_near = false;
    let mut smoke_close = false;
    for (x, y, z, st) in hints.smokes.iter() {
        let sp = Vector3::new(*x, *y, *z);
        let dxy = ((origin.x - sp.x).powi(2) + (origin.y - sp.y).powi(2)).sqrt();
        let smoke_team = if *st == 0 { None } else { Some(*st) };
        if !is_enemy_electric_smoke(team, smoke_team, dxy, now, local_data.v57_own_smoke_t) {
            continue; // 己方/自己的烟 → 不当威胁
        }
        let d3 = distance3(origin, sp);
        if d3 < 260.0 {
            smoke_near = true;
        }
        if d3 < 240.0 {
            smoke_close = true;
        }
        hazards.push(HazardEntity {
            kind: HazardKind::ElectricSmoke,
            pos: [*x, *y, *z],
            vel: [0.0; 3],
            is_enemy: true,
            time_to_detonate: None,
        });
    }
    (hazards, smoke_near, smoke_close)
}
