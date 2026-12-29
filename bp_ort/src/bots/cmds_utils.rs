use itertools::Itertools;
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    high::vector::Vector3,
};
use shared::utils::{get_player_index, nudge_type};
use std::mem::MaybeUninit;

use crate::{
    bindings::{Action, CGameTrace, CTraceFilterSimple, CUserCmd, Ray, VectorAligned},
    interfaces::ENGINE_INTERFACES,
    navmesh::{RECAST_DETOUR, metrics as nav_metrics, navigation::NavigationError},
};

use super::{BotData, cmds_helper::CUserCmdHelper};

pub(super) const GROUND_OFFSET: Vector3 = Vector3::new(0., 0., 20.);
pub(super) const BOT_VISON_RANGE: f32 = 4800.; // v7.8 3000→4800 (中远距离交战)
pub(super) const BOT_PATH_NODE_RANGE: f32 = 45.;
pub(super) const BOT_PATH_RECAL_RANGE: f32 = 600.;

const OPENING_SPREAD_SECONDS: f32 = 30.;
const OPENING_SPREAD_MIN_DISTANCE: f32 = 350.;
const OPENING_SPREAD_LANES: i32 = 9;
const OPENING_SPREAD_SPACING: f32 = 55.;
const OPENING_SPREAD_SNAP_EXTENTS: Vector3 = Vector3::new(120., 120., 180.);

const BOT_PATH_LOOKAHEAD_RANGE: f32 = 280.;
const BOT_JUMP_START_DISTANCE: f32 = 90.;
const BOT_STUCK_PROGRESS_SECONDS: f32 = 2.;
const BOT_WAYPOINT_IMPROVE: f32 = 18.;
const BOT_AVOID_SECONDS: f32 = 0.6;
const BOT_AVOID_PROBE: f32 = 120.;
const BOT_TRACE_CLEAR_FRACTION: f32 = 0.97;
const BOT_TRACE_BLOCKED_FRACTION: f32 = 0.4;
const BOT_LOW_JUMP_TRACE_HEIGHT: f32 = 12.;
const BOT_TITAN_MAX_END_SNAP: f32 = 160.;
const BOT_TITAN_UNREACHABLE_BLOCK_SECONDS: f32 = 10.;

fn opening_spread_target(
    origin: Vector3,
    target: Vector3,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
) -> Vector3 {
    let now = time(helper);
    let started = local_data.opening_spread_since.is_none();
    let start = *local_data.opening_spread_since.get_or_insert(now);
    let fade = (1. - (now - start) / OPENING_SPREAD_SECONDS).clamp(0., 1.);
    let lane = (local_data.edict as i32).rem_euclid(OPENING_SPREAD_LANES)
        - OPENING_SPREAD_LANES / 2;

    if started {
        log::info!(
            "opening lane spread started for bot edict {} lane {lane}",
            local_data.edict
        );
    }

    if fade <= 0. {
        return target;
    }

    let dx = target.x - origin.x;
    let dy = target.y - origin.y;
    let distance = (dx * dx + dy * dy).sqrt();
    if distance < OPENING_SPREAD_MIN_DISTANCE {
        return target;
    }

    let side = lane as f32 * OPENING_SPREAD_SPACING * fade;
    Vector3::new(
        target.x - (dy / distance) * side,
        target.y + (dx / distance) * side,
        target.z,
    )
}

pub fn look_at(origin: Vector3, target: Vector3) -> Vector3 {
    let diff = target - origin;
    let angley = diff.y.atan2(diff.x).to_degrees();
    let anglex = diff
        .z
        .atan2((diff.x.powi(2) + diff.y.powi(2)).sqrt())
        .to_degrees();

    Vector3::new(-anglex, angley, 0.)
}

pub(super) fn trace_fraction_at_height(
    helper: &CUserCmdHelper,
    player: &CPlayer,
    from: Vector3,
    to: Vector3,
    height: f32,
) -> f32 {
    let start = Vector3::new(from.x, from.y, from.z + height);
    let end = Vector3::new(to.x, to.y, to.z + height);
    let player_ptr = player as *const CPlayer as *mut CPlayer;
    view_rate(helper, start, end, player_ptr, true).0
}

fn trace_fraction(
    helper: &CUserCmdHelper,
    player: &CPlayer,
    from: Vector3,
    to: Vector3,
) -> f32 {
    // Trace at chest height so small ground bumps do not look like walls.
    trace_fraction_at_height(helper, player, from, to, 36.)
}

fn trace_clear(helper: &CUserCmdHelper, player: &CPlayer, from: Vector3, to: Vector3) -> bool {
    trace_fraction(helper, player, from, to) >= BOT_TRACE_CLEAR_FRACTION
}

fn choose_avoid_side(
    helper: &CUserCmdHelper,
    player: &CPlayer,
    origin: Vector3,
    target: Vector3,
) -> f32 {
    let dx = target.x - origin.x;
    let dy = target.y - origin.y;
    let length = (dx * dx + dy * dy).sqrt();
    let (side_x, side_y) = if length > 1.0 {
        (-dy / length, dx / length)
    } else {
        (0., 1.)
    };

    let left = trace_fraction(
        helper,
        player,
        origin,
        Vector3::new(
            origin.x + side_x * BOT_AVOID_PROBE,
            origin.y + side_y * BOT_AVOID_PROBE,
            origin.z,
        ),
    );
    let right = trace_fraction(
        helper,
        player,
        origin,
        Vector3::new(
            origin.x - side_x * BOT_AVOID_PROBE,
            origin.y - side_y * BOT_AVOID_PROBE,
            origin.z,
        ),
    );

    // CUserCmd move.y is right; the computed side vector is left.
    if left >= right {
        -1.0
    } else {
        1.0
    }
}

fn begin_avoid(
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &CPlayer,
    origin: Vector3,
    target: Vector3,
) {
    local_data.avoid_side = choose_avoid_side(helper, player, origin, target);
    local_data.avoid_start = time(helper);
    local_data.avoid_until = local_data.avoid_start + BOT_AVOID_SECONDS;
    local_data.next_obstacle_check = time(helper) + 0.15;
    nav_metrics::bump(&nav_metrics::NAV_AVOID_START);
    nav_metrics::log_nav_event(
        1,
        "avoid",
        local_data.edict,
        origin,
        target,
        None,
        local_data.avoid_side,
        0,
    );
}

pub fn is_target_blocked(local_data: &BotData, target: Vector3, now: f32) -> bool {
    (0..local_data.blocked_target_until.len()).any(|index| {
        now < local_data.blocked_target_until[index]
            && distance(target, local_data.blocked_target_pos[index]) < 180.
    })
}

fn block_target(local_data: &mut BotData, target: Vector3, now: f32, seconds: f32) {
    let slot = local_data.blocked_target_slot % local_data.blocked_target_pos.len();
    local_data.blocked_target_pos[slot] = target;
    local_data.blocked_target_until[slot] = now + seconds;
    local_data.blocked_target_slot = (slot + 1) % local_data.blocked_target_pos.len();
    nav_metrics::bump(&nav_metrics::NAV_TARGET_BLOCKED);
    nav_metrics::log_nav_event(
        1,
        "target_blocked",
        local_data.edict,
        target,
        target,
        None,
        0.,
        0,
    );
}

pub fn path_to_target(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    player: &CPlayer,
    origin: Vector3,
    target_pos: Vector3,
    should_recalcute_path: bool,
    helper: &CUserCmdHelper,
) -> bool {
    if local_data.nav_query.is_none() {
        nav_metrics::bump(&nav_metrics::NAV_NULL_QUERY);
        return false;
    }
    if origin.x == 0.0 && origin.y == 0.0 && origin.z == 0.0 {
        nav_metrics::bump(&nav_metrics::NAV_INVALID_ORIGIN);
        return false;
    }

    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    let now = helper.globals.curTime;
    if local_data.last_path_tick > now {
        // Game time restarted on a new map. Drop cooldowns and blocked-target
        // memory from the previous map before following any new route.
        local_data.last_bad_path = 0.0;
        local_data.blocked_target_until = [0.0; 4];
        local_data.avoid_until = 0.0;
        local_data.next_obstacle_check = 0.0;
        local_data.next_lookahead_time = 0.0;
        local_data.jump_delay = 0.0;
        local_data.jump_delay_obstacle = 0.0;
        local_data.last_move_time = now;
        local_data.last_move_origin = origin;
        local_data.path_progress_time = now;
        local_data.waypoint_best_distance = f32::MAX;
        local_data.next_titan_target_check = 0.0;
        local_data.titan_target_ok = true;
        nav_metrics::log_nav_event(
            1,
            "map_reset",
            local_data.edict,
            origin,
            target_pos,
            None,
            0.,
            0,
        );
    }
    if local_data.last_path_tick > 0.0 && now - local_data.last_path_tick > 0.5 {
        // The bot was fighting, dead, or otherwise not following a path.
        // Give the resumed route a fresh progress window.
        local_data.path_progress_time = now;
        local_data.waypoint_best_distance = f32::MAX;
        local_data.last_move_time = now;
        local_data.last_move_origin = origin;
    }
    local_data.last_path_tick = now;

    let raw_target = target_pos;
    let spread_target = opening_spread_target(origin, raw_target, local_data, helper);
    let mut target_pos = spread_target;

    // Opening lane spread is a gameplay offset, not a map coordinate. Make
    // sure lane offsets do not point into a wall or off the navmesh.
    {
        let Some(nav) = local_data.nav_query.as_mut() else {
            return false;
        };
        if distance3(spread_target, raw_target) > 1.0 {
            target_pos = nav
                .nearest_point(spread_target, &OPENING_SPREAD_SNAP_EXTENTS)
                .filter(|point| distance3(*point, spread_target) <= 180.)
                .unwrap_or(raw_target);
        }
    }

    let dt_funcs = RECAST_DETOUR.wait();
    let debug = ENGINE_INTERFACES.wait().debug_overlay;
    let Some(nav) = local_data.nav_query.as_mut() else {
        return false;
    };

    // ---- v4.6 屋子角落防蹭: 地面几乎不动 0.35s -> 左/右/后/前 110u trace 选最空旷方向侧移+跳脱出;
    //     撑满 0.85s -> 拉黑当前路点 6s + 清路径重算 (角落来回蹭 = 一直往墙角里压)
    {
        let on_ground = unsafe {
            (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player))
        } != 0;
        let mut cvv = Vector3::ZERO;
        let cvel = unsafe { *(helper.sv_funcs.get_smoothed_velocity)(player, &mut cvv) };
        let cspd = (cvel.x * cvel.x + cvel.y * cvel.y).sqrt();
        if on_ground && cspd < 45. {
            if local_data.stuck_since <= 0. {
                local_data.stuck_since = now;
            } else if now - local_data.stuck_since >= 0.35 {
                let dx = target_pos.x - origin.x;
                let dy = target_pos.y - origin.y;
                let len = (dx * dx + dy * dy).sqrt();
                let (fx, fy) = if len > 1.0 { (dx / len, dy / len) } else { (1., 0.) };
                let (rx, ry) = (-fy, fx);
                let dirs = [
                    Vector3::new(rx, ry, 0.),
                    Vector3::new(-rx, -ry, 0.),
                    Vector3::new(-fx, -fy, 0.),
                    Vector3::new(fx, fy, 0.),
                ];
                let mut best_i = 0usize;
                let mut best_f = -1.;
                for (i, d) in dirs.iter().enumerate() {
                    let probe = Vector3::new(origin.x + d.x * 110., origin.y + d.y * 110., origin.z);
                    let fr = trace_fraction(helper, player, origin, probe);
                    if fr > best_f {
                        best_f = fr;
                        best_i = i;
                    }
                }
                let d = dirs[best_i];
                // cmd.move_: x=前进(朝目标), y=右
                cmd.move_ = Vector3::new(d.x * fx + d.y * fy, d.x * rx + d.y * ry, 0.);
                cmd.buttons &= !(Action::Back as u32);
                cmd.buttons |= Action::Forward as u32;
                let (head_f, _) = view_rate(
                    helper,
                    origin,
                    origin + Vector3::new(0., 0., 72.),
                    player as *const CPlayer as *mut CPlayer,
                    false,
                );
                if head_f >= 0.90 {
                    cmd.buttons |= Action::Jump as u32;
                    cmd.move_.z = 1.0;
                }
                cmd.world_view_angles.y = look_at(origin, target_pos).y;
                if now - local_data.stuck_since >= 0.85 {
                    // (不能用 block_target(local_data,..) 整个 &mut 借用, 此时 nav 正持有 nav_query 借用)
                    let bslot = local_data.blocked_target_slot % local_data.blocked_target_pos.len();
                    local_data.blocked_target_pos[bslot] = local_data.next_target_pos;
                    local_data.blocked_target_until[bslot] = now + 6.0;
                    local_data.blocked_target_slot = (bslot + 1) % 4;
                    nav.clear_path();
                    local_data.next_target_pos = origin;
                    local_data.waypoint_best_distance = f32::MAX;
                    local_data.path_progress_time = now;
                    local_data.stuck_since = now - 0.30;
                    nav_metrics::bump(&nav_metrics::NAV_PROGRESS_STUCK);
                }
                return true;
            }
        } else {
            local_data.stuck_since = 0.;
        }
    }

    if distance3(target_pos, origin)
        <= BOT_PATH_NODE_RANGE + local_data.approach_range.unwrap_or(20.)
    {
        local_data.path_progress_time = now;
        local_data.waypoint_best_distance = f32::MAX;
        local_data.last_move_time = now;
        local_data.last_move_origin = origin;
        return false;
    }

    _ = nav
        .path_points
        .last()
        .map(|point| unsafe { debug.AddLineOverlay(&origin, point, 0, 255, 0, true, 0.1) });
    nav.path_points
        .iter()
        .cloned()
        .tuple_windows()
        .for_each(|(p1, p2)| unsafe { debug.AddLineOverlay(&p1, &p2, 0, 255, 0, true, 0.5) });
    _ = nav
        .path_points
        .last()
        .map(|point| unsafe { debug.AddLineOverlay(point, &target_pos, 0, 255, 0, true, 0.1) });

    if nav
        .end_point
        .map(|point| distance(point, target_pos) > BOT_PATH_RECAL_RANGE)
        .map(|should_recalculate| should_recalculate || should_recalcute_path)
        .unwrap_or(true)
        || nav.path_points.is_empty()
    {
        local_data.next_target_pos = origin;
        local_data.next_path_jump = None;

        // this might be the reason of the sudden aim shift or not really idk
        if local_data.last_bad_path > 0.0 && local_data.last_bad_path + 1. >= now {
            if now >= local_data.avoid_until {
                begin_avoid(local_data, helper, player, origin, target_pos);
            }
            try_avoid_obstacle(cmd, local_data, player, helper);
            return false;
        }

        let had_path = !nav.path_points.is_empty() || nav.end_point.is_some();
        if let Err(err) = nav.new_path(origin, target_pos, dt_funcs) {
            log::debug!("navigation pathing failed: {err}");
            let titan_partial = is_titan && matches!(err, NavigationError::PathPartial(_, _));
            nav_metrics::log_nav_event(
                2,
                "path_fail",
                local_data.edict,
                origin,
                target_pos,
                None,
                0.,
                nav.path_points.len(),
            );
            if titan_partial {
                nav_metrics::bump(&nav_metrics::NAV_TITAN_UNREACHABLE);
                nav_metrics::log_nav_event(
                    1,
                    "titan_unreachable",
                    local_data.edict,
                    origin,
                    target_pos,
                    None,
                    0.,
                    0,
                );
            }
            block_target(
                local_data,
                target_pos,
                now,
                if titan_partial {
                    BOT_TITAN_UNREACHABLE_BLOCK_SECONDS
                } else {
                    4.
                },
            );
            if now >= local_data.avoid_until {
                begin_avoid(local_data, helper, player, origin, target_pos);
            }
            try_avoid_obstacle(cmd, local_data, player, helper);

            local_data.last_bad_path = time(helper);

            return false;
        }

        if is_titan {
            let end_snap = nav
                .end_point
                .map(|point| distance(point, target_pos))
                .unwrap_or(f32::MAX);
            if end_snap > BOT_TITAN_MAX_END_SNAP {
                nav.clear_path();
                nav_metrics::bump(&nav_metrics::NAV_TITAN_UNREACHABLE);
                nav_metrics::log_nav_event(
                    1,
                    "titan_unreachable",
                    local_data.edict,
                    origin,
                    target_pos,
                    None,
                    end_snap,
                    0,
                );
                block_target(
                    local_data,
                    target_pos,
                    now,
                    BOT_TITAN_UNREACHABLE_BLOCK_SECONDS,
                );
                if now >= local_data.avoid_until {
                    begin_avoid(local_data, helper, player, origin, target_pos);
                }
                try_avoid_obstacle(cmd, local_data, player, helper);
                local_data.last_bad_path = time(helper);
                return false;
            }
        }

        if !had_path || now < local_data.path_progress_time {
            local_data.path_progress_time = now;
        }
        local_data.waypoint_best_distance = f32::MAX;
    }

    if nav
        .end_point
        .map(|point| distance(point, target_pos) > BOT_PATH_RECAL_RANGE)
        .unwrap_or(true)
        || nav.path_points.is_empty()
    {
        if now >= local_data.avoid_until {
            begin_avoid(local_data, helper, player, origin, target_pos);
        }
        try_avoid_obstacle(cmd, local_data, player, helper);
        cmd.world_view_angles.y = look_at(origin, target_pos).y;

        return true;
    }

    // Consume every node in range, not just one. This matters for short
    // funnel segments and for duplicate nodes emitted by the straight-path
    // fallback.
    while distance(local_data.next_target_pos, origin) <= BOT_PATH_NODE_RANGE {
        let Some((point, jump)) = nav.next_point_with_jump() else {
            break;
        };
        local_data.next_target_pos = point;
        local_data.next_path_jump = jump;
        local_data.waypoint_best_distance = f32::MAX;
        if jump.is_some() {
            nav_metrics::bump(&nav_metrics::NAV_JUMP_TAGGED);
            if now - local_data.last_jump_log_time >= 0.25 {
                local_data.last_jump_log_time = now;
                nav_metrics::log_nav_event(
                    2,
                    "jump_node",
                    local_data.edict,
                    origin,
                    point,
                    jump,
                    0.,
                    nav.path_points.len(),
                );
            }
        }
        if distance(point, origin) > BOT_PATH_NODE_RANGE {
            break;
        }
    }

    // Navmesh-aware lookahead. If the next funnel node is reachable by a
    // straight walkable segment, the current corner can be skipped. Both a
    // navmesh sample check and an engine trace protect against cutting
    // through walls; jump waypoints are never skipped.
    if now >= local_data.next_lookahead_time && local_data.next_path_jump.is_none() {
        local_data.next_lookahead_time = now + 0.12;
        for _ in 0..2 {
            let Some((candidate, _candidate_jump)) = nav.peek_next_with_jump() else {
                break;
            };
            if distance(origin, local_data.next_target_pos) > BOT_PATH_LOOKAHEAD_RANGE {
                break;
            }
            let candidate_distance = distance(origin, candidate);
            if candidate_distance > BOT_PATH_LOOKAHEAD_RANGE
                || candidate_distance < BOT_PATH_NODE_RANGE
                || (candidate.z - origin.z).abs() > 90.0
            {
                break;
            }

            nav_metrics::bump(&nav_metrics::NAV_SEGMENT_CHECKS);
            if !nav.segment_walkable(origin, candidate, 7) {
                nav_metrics::bump(&nav_metrics::NAV_SEGMENT_REJECT);
                break;
            }
            if !trace_clear(helper, player, origin, candidate) {
                nav_metrics::bump(&nav_metrics::NAV_TRACE_BLOCKED);
                break;
            }

            let Some((point, jump)) = nav.next_point_with_jump() else {
                break;
            };
            local_data.next_target_pos = point;
            local_data.next_path_jump = jump;
            local_data.waypoint_best_distance = f32::MAX;
            local_data.path_progress_time = now;
            nav_metrics::bump(&nav_metrics::NAV_LOOKAHEAD_SKIP);
            nav_metrics::log_nav_event(
                2,
                "lookahead",
                local_data.edict,
                origin,
                point,
                jump,
                0.,
                nav.path_points.len(),
            );
            if jump.is_some() {
                break;
            }
        }
    }

    if now < local_data.path_progress_time || local_data.path_progress_time <= 0.0 {
        local_data.path_progress_time = now;
    }

    let waypoint_distance = distance(origin, local_data.next_target_pos);
    if local_data.waypoint_best_distance <= 0.0
        || local_data.waypoint_best_distance == f32::MAX
    {
        // A new path / waypoint. Do not reset the stuck timer here: repeated
        // path recalculation must not hide a bot that is sliding on a wall.
        local_data.waypoint_best_distance = waypoint_distance;
    } else if waypoint_distance + BOT_WAYPOINT_IMPROVE < local_data.waypoint_best_distance {
        local_data.waypoint_best_distance = waypoint_distance;
        local_data.path_progress_time = now;
    }

    // A moving target can prevent the distance-to-waypoint from shrinking even
    // while the bot is running normally. Treat fast movement toward the
    // waypoint as progress; a bot sliding sideways along a wall has a low
    // directional component and still reaches the stuck check below.
    if local_data.last_move_time <= 0.0 {
        local_data.last_move_origin = origin;
        local_data.last_move_time = now;
    } else if now - local_data.last_move_time >= 0.25 {
        let elapsed = now - local_data.last_move_time;
        let moved = distance(origin, local_data.last_move_origin);
        if elapsed > 0.01 && moved / elapsed > 100.0 {
            let to_x = local_data.next_target_pos.x - origin.x;
            let to_y = local_data.next_target_pos.y - origin.y;
            let to_length = (to_x * to_x + to_y * to_y).sqrt();
            if to_length > 0.1 {
                let dx = origin.x - local_data.last_move_origin.x;
                let dy = origin.y - local_data.last_move_origin.y;
                let cosine = (dx * to_x + dy * to_y) / (moved * to_length);
                if cosine > 0.2 {
                    local_data.path_progress_time = now;
                }
            }
        }
        local_data.last_move_origin = origin;
        local_data.last_move_time = now;
    }

    // Real position/progress based stuck detection. This is faster and much
    // more reliable than a fixed node-reach timeout when a bot slides along
    // a wall without making progress.
    if now - local_data.path_progress_time >= BOT_STUCK_PROGRESS_SECONDS {
        nav_metrics::bump(&nav_metrics::NAV_PROGRESS_STUCK);
        nav_metrics::bump(&nav_metrics::NAV_STUCK_RESET);
        nav_metrics::log_nav_event(
            1,
            "progress_stuck",
            local_data.edict,
            origin,
            local_data.next_target_pos,
            local_data.next_path_jump,
            local_data.avoid_side,
            nav.path_points.len(),
        );
        nav.clear_path();
        nav_metrics::log_nav_event(
            1,
            "repath",
            local_data.edict,
            origin,
            target_pos,
            None,
            local_data.avoid_side,
            0,
        );
        // v4.2 贴墙卡死升级: 6s 内第二次卡住 -> 拉黑目标 5s + 左右探空选边 + 强制侧移/跳离开墙
        if now - local_data.stuck_last_time < 6.0 {
            local_data.stuck_count = local_data.stuck_count.saturating_add(1);
        } else {
            local_data.stuck_count = 1;
        }
        local_data.stuck_last_time = now;
        if local_data.stuck_count >= 2 {
            local_data.stuck_count = 0;
            block_target(local_data, target_pos, now, 5.0);
            let dx = target_pos.x - origin.x;
            let dy = target_pos.y - origin.y;
            let len = (dx * dx + dy * dy).sqrt();
            let (sx, sy) = if len > 1.0 {
                (-dy / len, dx / len)
            } else {
                (0., 1.)
            };
            let probe = 90.;
            let fr = trace_fraction(
                helper,
                player,
                origin,
                origin + Vector3::new(sx * probe, sy * probe, 0.),
            );
            let fl = trace_fraction(
                helper,
                player,
                origin,
                origin - Vector3::new(sx * probe, sy * probe, 0.),
            );
            local_data.stuck_escape_side = if fl > fr { -1.0 } else { 1.0 };
            local_data.stuck_escape_until = now + 1.0;
        }
        local_data.next_target_pos = origin;
        local_data.next_path_jump = None;
        local_data.waypoint_best_distance = f32::MAX;
        local_data.path_progress_time = now;
        local_data.last_move_time = now;
        local_data.last_move_origin = origin;
        begin_avoid(local_data, helper, player, origin, target_pos);
        if local_data.avoid_until < local_data.stuck_escape_until {
            local_data.avoid_until = local_data.stuck_escape_until;
        }
        try_avoid_obstacle(cmd, local_data, player, helper);
        if now < local_data.stuck_escape_until {
            let side = if local_data.stuck_escape_side < 0.0 { -1.0 } else { 1.0 };
            cmd.move_ = Vector3::new(0.2, side, 0.);
            cmd.buttons |= Action::Forward as u32;
            let (hb, _) = view_rate(helper, origin, origin + Vector3::new(0., 0., 72.), player as *const CPlayer as *mut CPlayer, false);
            if hb >= 0.90 {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
            }
        }
        cmd.world_view_angles.y = look_at(origin, target_pos).y;
        return true;
    }

    let nav_node_count = nav.path_points.len();

    // Proactively sidestep when the current waypoint is close but a wall is
    // in the way. This avoids waiting for the full stuck timeout.
    if now >= local_data.next_obstacle_check {
        local_data.next_obstacle_check = now + 0.15;
        if now >= local_data.avoid_until
            && local_data.next_path_jump.is_none()
            && waypoint_distance > BOT_PATH_NODE_RANGE
            && waypoint_distance < 150.
            && trace_fraction(helper, player, origin, local_data.next_target_pos)
                < BOT_TRACE_BLOCKED_FRACTION
        {
            nav_metrics::bump(&nav_metrics::NAV_TRACE_BLOCKED);
            begin_avoid(local_data, helper, player, origin, local_data.next_target_pos);
        }
    }

    if now < local_data.avoid_until {
        try_avoid_obstacle(cmd, local_data, player, helper);
        cmd.world_view_angles.y = look_at(origin, local_data.next_target_pos).y;
        return true;
    }

    // Jump only for real traversal links, near the node, with a low obstacle
    // or a clear height gain. Jumping whenever any flagged node exists, or on
    // every small Z change, produces the constant hopping seen in P0 logs.
    let jump_type = local_data.next_path_jump;
    let height_up = local_data.next_target_pos.z - origin.z;
    let low_trace = trace_fraction_at_height(
        helper,
        player,
        origin,
        local_data.next_target_pos,
        BOT_LOW_JUMP_TRACE_HEIGHT,
    );
    let (jump_waypoint, jump_cooldown) = match jump_type {
        Some(1) | Some(2) => (
            waypoint_distance <= 80. && (low_trace < 0.8 || height_up > 15.),
            0.8,
        ),
        Some(8) => (
            waypoint_distance <= 95. && (low_trace < 0.9 || height_up > 15.),
            0.8,
        ),
        Some(16) => (
            waypoint_distance <= 60.
                && (low_trace < 0.75 || height_up.abs() > 20. || waypoint_distance <= 50.),
            1.4,
        ),
        Some(_) => (
            waypoint_distance <= 85. && (low_trace < 0.8 || height_up > 15.),
            0.8,
        ),
        None => (
            waypoint_distance <= 80. && height_up > 35. && low_trace < 0.8,
            0.8,
        ),
    };
    let on_ground = unsafe {
        (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player))
    } != 0;
    let jump_flag_near = jump_type.is_some() && waypoint_distance <= BOT_JUMP_START_DISTANCE;
    let start_jump = jump_waypoint
        && on_ground
        && is_timedout(local_data.jump_delay, helper, jump_cooldown)
        && {
            local_data.jump_hold = 4;
            local_data.jump_delay = time(helper);
            nav_metrics::bump(&nav_metrics::NAV_JUMP_START);
            nav_metrics::log_nav_event(
                2,
                "jump_start",
                local_data.edict,
                origin,
                local_data.next_target_pos,
                jump_type,
                waypoint_distance,
                nav_node_count,
            );
            true
        };
    if jump_flag_near && !start_jump {
        nav_metrics::bump(&nav_metrics::NAV_JUMP_SKIPPED);
    }

    if local_data.jump_hold != 0 || start_jump {
        cmd.buttons |= Action::Jump as u32;
        cmd.move_.z = 1.0;
        local_data.jump_hold = local_data.jump_hold.saturating_sub(1);
    }

    cmd.world_view_angles.y = look_at(origin, local_data.next_target_pos).y;
    cmd.move_.x = 1.0;
    cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;

    true
}

pub fn is_timedout(last_time: f32, helper: &CUserCmdHelper<'_>, time_elasped: f32) -> bool {
    last_time + time_elasped <= time(helper)
}

// same here
#[allow(clippy::mut_from_ref)]
pub unsafe fn find_player_in_view<'a>(
    pos: Vector3,
    view: Option<Vector3>,
    team: i32,
    helper: &'a CUserCmdHelper,
    player_index: Option<u32>,
    targets_locks: Option<&[(f32, u32)]>,
    prefer_titans: bool,
    titan_mode: bool,
) -> Option<(&'a mut CPlayer, bool)> {
    // v4.7.1 (参考包) 视觉死角门控: 只有正面 ±55°(水平总 FOV 110°) 且 ±42°(垂直) 内才算"看见"
    // (旧的 dot(normalize(target-pos), view_angles) 把角度当方向向量用 ≈ 没有门控;
    //  受击 / 声音触发走 update_damage_react 的强制目标通道, 不受此门控)
    // v7.9 玩家投诉"我站着不动没人开枪": 55°/42° 视锥太窄 → 目标获取阶段看不到侧前方的静止目标
    const BOT_HFOV: f32 = 80_f32;
    const BOT_VFOV: f32 = 55_f32;
    // v4.22 (参考包 v4.9.2): 泰坦专属视锥 80/55, 与铁驭 55/42 解耦
    let (hfov, vfov) = if titan_mode {
        (80_f32, 55_f32)
    } else {
        (BOT_HFOV, BOT_VFOV)
    };
    let wrapd = |mut d: f32| -> f32 {
        while d > 180. {
            d -= 360.;
        }
        while d < -180. {
            d += 360.;
        }
        d
    };
    let mut v = Vector3::ZERO;

    if let Some(target) = unsafe {
        let mut possible_targets = enemy_player_iterator(team, helper)
            .chain(enemy_titan_iterator(helper, team))
            .map(|player| (*player.get_origin(&mut v), player))
            .filter(|(origin, _)| {
                view.map(|view| {
                    let dx = origin.x - pos.x;
                    let dy = origin.y - pos.y;
                    let horiz = (dx * dx + dy * dy).sqrt().max(1.);
                    let dyaw = wrapd(dy.atan2(dx).to_degrees() - view.y);
                    let dpitch = (origin.z - pos.z).atan2(horiz).to_degrees() - view.x;
                    dyaw.abs() <= hfov && dpitch.abs() <= vfov
                })
                .unwrap_or(true)
            })
            .map(|(target, player)| (target, player, distance(target, pos)))
            .filter(|(_, _, dis)| *dis <= BOT_VISON_RANGE)
            .collect::<Vec<(Vector3, &mut CPlayer, f32)>>();
        possible_targets.sort_by(|(_, target1, dis1), (_, target2, dis2)| {
            let titan1 = prefer_titans
                && (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(*target1));
            let titan2 = prefer_titans
                && (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(*target2));
            (!titan1).cmp(&(!titan2)).then(dis1.total_cmp(dis2))
        });

        possible_targets
            .into_iter()
            .filter(|(_, target, _)| {
                (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(target))
                    || targets_locks
                        .and_then(|l| l.get(get_player_index(target)))
                        .copied()
                        .map(|(last_shot, by)| {
                            is_timedout(last_shot, helper, 0.5) || Some(by) == player_index
                        })
                        .unwrap_or(true)
            })
            .find_map(|(target, player, _)| {
                // v4.22 (参考包 v4.9.3): 泰坦模式瞄准点抬高(泰坦+120/铁驭+48), LOS 门槛放宽
                let target_is_titan =
                    (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player));
                let zoff = if titan_mode {
                    super::cmds::titan_v493::target_aim_height_offset(target_is_titan)
                } else {
                    0.0
                };
                let player_ptr: *mut CPlayer = player;
                let accept = |fraction: f32, ent: *const CBaseEntity| -> bool {
                    if std::ptr::addr_eq(ent, player_ptr) {
                        return true;
                    }
                    if !titan_mode {
                        return fraction >= 0.98;
                    }
                    // 打到目标自己的泰坦壳(玩家在泰坦里时命中实体会是队友/宠物泰坦)也算看见
                    let pt = (helper.sv_funcs.get_pet_titan)(player_ptr as *const CPlayer);
                    if !pt.is_null() && std::ptr::addr_eq(ent, pt) {
                        return true;
                    }
                    fraction >= super::cmds::titan_v493::titan_los_threshold(target_is_titan)
                };
                // v7.12 窗口/护栏: 只 trace 脚底一个点 → 隔着开放窗口(窗台挡脚)永远判"看不见"
                //   改成多高度尝试: 脚 → 胸(48) → 头(64) → 25, 任一通畅就算看见
                let mut seen = false;
                for hz in [zoff, 48.0, 64.0, 25.0, 12.0] {
                    let aim = Vector3::new(target.x, target.y, target.z + hz);
                    let (fraction, ent) = view_rate(helper, pos, aim, player_ptr, false);
                    if accept(fraction, ent) {
                        let (f2, e2) = view_rate(helper, pos, aim, player_ptr, true);
                        if accept(f2, e2) {
                            seen = true;
                            break;
                        }
                    }
                }
                seen.then_some(player)
            })
    } {
        return Some((target, true));
    }

    None
}

pub fn farthest_player<'a>(
    pos: Vector3,
    team: i32,
    helper: &'a CUserCmdHelper,
) -> Option<&'a mut CPlayer> {
    distance_iterator(&pos, enemy_player_iterator(team, helper))
        .reduce(|closer, other| if closer.0 < other.0 { other } else { closer })
        .map(|(_, player)| player)
}

pub fn closest_player<'a>(
    pos: Vector3,
    team: i32,
    helper: &'a CUserCmdHelper,
) -> Option<&'a mut CPlayer> {
    distance_iterator(&pos, enemy_player_iterator(team, helper))
        .reduce(|closer, other| if closer.0 <= other.0 { closer } else { other })
        .map(|(_, player)| player)
}

pub fn enemy_player_iterator<'b, 'a: 'b>(
    team: i32,
    helper: &'a CUserCmdHelper,
) -> impl Iterator<Item = &'a mut CPlayer> + 'b {
    (0..32)
        .filter_map(|i| unsafe { (helper.sv_funcs.get_player_by_index)(i + 1).as_mut() })
        .filter(move |player| player.m_iTeamNum != team && player.m_iTeamNum != 0)
        .filter(|player| unsafe {
            (helper.sv_funcs.is_alive)(nudge_type::<&CBaseEntity>(player)) != 0
        })
}

pub fn enemy_titan_iterator<'b, 'a: 'b>(
    helper: &'b CUserCmdHelper<'_>,
    team: i32,
) -> impl Iterator<Item = &'a mut CPlayer> + 'b {
    (0..32)
        .filter_map(|i| unsafe { (helper.sv_funcs.get_player_by_index)(i + 1).as_mut() })
        .filter(move |player| player.m_iTeamNum != team && player.m_iTeamNum != 0)
        .filter_map(|player| {
            unsafe {
                (helper.sv_funcs.get_pet_titan)(player)
                    .cast::<CPlayer>()
                    .cast_mut()
                    .as_mut()
                    .and_then(|titan| {
                        (helper.sv_funcs.is_alive)(nudge_type::<&CBaseEntity>(titan))
                            .eq(&1)
                            .then_some(titan)
                    })
            } // probably safe since the functions should be the same in the vtale, right?
        })
}

pub fn player_iterator<'b, 'a: 'b>(
    predicate: &'b impl Fn(&CPlayer) -> bool,
    helper: &'a CUserCmdHelper,
) -> impl Iterator<Item = &'a mut CPlayer> + 'b {
    (0..32)
        .filter_map(|i| unsafe { (helper.sv_funcs.get_player_by_index)(i + 1).as_mut() })
        .filter(|player| predicate(player))
        .filter(|player| unsafe {
            (helper.sv_funcs.is_alive)(nudge_type::<&CBaseEntity>(player)) != 0
        })
}

pub fn titan_iterator<'b, 'a: 'b>(
    predicate: &'b impl Fn(&CPlayer) -> bool,
    helper: &'a CUserCmdHelper,
) -> impl Iterator<Item = &'a mut CPlayer> + 'b {
    player_iterator(predicate, helper).filter_map(|player| {
        unsafe {
            (helper.sv_funcs.get_pet_titan)(player)
                .cast::<CPlayer>()
                .cast_mut()
                .as_mut()
        } // probably safe since the functions should be the same in the vtale, right?
    })
}

pub fn distance_iterator<'b, 'a: 'b>(
    pos: &'b Vector3,
    players: impl Iterator<Item = &'a mut CPlayer> + 'b,
) -> impl Iterator<Item = (i64, &'a mut CPlayer)> + 'b {
    static mut V: Vector3 = Vector3::ZERO;
    players
        .map(|player| {
            (
                unsafe { *player.get_origin(std::ptr::addr_of_mut!(V)) },
                player,
            )
        })
        .map(|(target, player)| (distance(*pos, target) as i64, player))
}

#[allow(unused)]
pub fn view_rate(
    helper: &CUserCmdHelper,
    v1: Vector3,
    v2: Vector3,
    player: *mut CPlayer,
    corretness: bool,
) -> (f32, *const CBaseEntity) {
    const TRACE_MASK_SHOT: i32 = 1178615859;
    const TRACE_MASK_SOLID_BRUSHONLY: i32 = 16907;
    const TRACE_COLLISION_GROUP_BLOCK_WEAPONS: i32 = 0x12; // 18

    // should maybe revist the consturction of ray
    let mut result: MaybeUninit<CGameTrace> = MaybeUninit::zeroed();
    let mut ray = Ray {
        start: VectorAligned { vec: v1, w: 0. },
        delta: VectorAligned {
            vec: v2 - v1 + GROUND_OFFSET,
            w: 0.,
        },
        offset: VectorAligned {
            vec: Vector3::new(0., 0., 0.),
            w: 0.,
        },
        unk3: 0.,
        unk4: 0,
        unk5: 0.,
        unk6: 1103806595072,
        unk7: 0.,
        is_ray: true,
        is_swept: false,
        is_smth: false,
        flags: 0,
        unk8: 0,
    };

    if corretness {
        let filter: *const CTraceFilterSimple = &CTraceFilterSimple {
            vtable: helper.sv_funcs.simple_filter_vtable,
            unk: 0,
            pass_ent: player.cast(),
            should_hit_func: std::ptr::null(),
            collision_group: TRACE_COLLISION_GROUP_BLOCK_WEAPONS,
        };

        // could use this to get 100% result and trace ray for a aproximation of failure
        unsafe {
            (helper.engine_funcs.trace_ray_filter)(
                (*helper.sv_funcs.ctraceengine) as *const libc::c_void,
                &mut ray,
                TRACE_MASK_SHOT as u32,
                filter.cast(),
                result.as_mut_ptr(),
            )
        };
    } else {
        unsafe {
            (helper.engine_funcs.trace_ray)(
                (*helper.sv_funcs.ctraceengine) as *const libc::c_void,
                &mut ray,
                TRACE_MASK_SHOT as u32,
                result.as_mut_ptr(),
            )
        };
    }
    let result = unsafe { result.assume_init() };

    if !result.start_solid && result.fraction_left_solid == 0.0 {
        (result.fraction, result.hit_ent)
    } else {
        (0.0, result.hit_ent)
    }
}

pub fn try_avoid_obstacle(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    player: &CPlayer,
    helper: &CUserCmdHelper,
) {
    let side = if local_data.avoid_side < 0.0 {
        -1.0
    } else if local_data.avoid_side > 0.0 {
        1.0
    } else if helper.globals.frameCount / 100 % 2 == 0 {
        -1.0
    } else {
        1.0
    };

    cmd.move_ = Vector3::new(1., side, 0.);
    cmd.buttons |= Action::Forward as u32;

    let on_ground = unsafe {
        (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player))
    } != 0;
    let now = time(helper);
    // Obstacle avoidance lasts only 0.6s. Waiting until it has been active for
    // a moment and widening the cooldown keeps bots from hopping every time
    // they sidestep a wall; real traversal jumps still use their own gates.
    if on_ground
        && now - local_data.avoid_start >= 0.25
        && is_timedout(local_data.jump_delay_obstacle, helper, 1.8)
    {
        local_data.jump_delay_obstacle = now;
        local_data.jump_hold = 4;
        nav_metrics::bump(&nav_metrics::NAV_JUMP_START);
    }

    if local_data.jump_hold != 0 {
        cmd.buttons |= Action::Jump as u32;
        local_data.jump_hold = local_data.jump_hold.saturating_sub(1);
    }
}

pub fn time(helper: &CUserCmdHelper<'_>) -> f32 {
    helper.globals.curTime
}

pub fn distance(pos: Vector3, target: Vector3) -> f32 {
    ((pos.x - target.x).powi(2) + (pos.y - target.y).powi(2)).sqrt()
}

pub fn distance3(pos: Vector3, target: Vector3) -> f32 {
    ((pos.x - target.x).powi(2) + (pos.y - target.y).powi(2) + (pos.z - target.z).powi(2)).sqrt()
}

pub fn dot(vec: Vector3, other_vec: Vector3) -> f32 {
    (vec.x * other_vec.x) + (vec.y * other_vec.y) + (vec.z * other_vec.z)
}

pub fn normalize(vec: Vector3) -> Vector3 {
    let length_recip = dot(vec, vec).sqrt().recip();
    Vector3::new(
        vec.x * length_recip,
        vec.y * length_recip,
        vec.z * length_recip,
    )
}

pub fn get_velocity_length(helper: &CUserCmdHelper, player: &mut CPlayer, v: &mut Vector3) -> f32 {
    let velocity = get_velocity_vector(helper, player, v);
    (velocity.x.powi(2) + velocity.y.powi(2)).sqrt()
}

pub fn get_velocity_vector(
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    v: &mut Vector3,
) -> Vector3 {
    unsafe { *(helper.sv_funcs.get_smoothed_velocity)(player, v) }
}
