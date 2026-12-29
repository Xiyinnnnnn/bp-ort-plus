// bp-ort v5.7 完整合并包接线层 (参考包 bp_ort_v5.7_complete_2026-12-27, 含 v5.7.1 泰坦蹲射)
// 每帧接入顺序 (README, 从高到低):
//   1 核爆逃生(bait_and_nuke) / 雷烟规避(v5.5, 已在前面跑)  → 2 泰坦团队配合(teamplay)
//   → 3 泰坦读盾骗技能(bait_and_nuke) → 4 泰坦蹲射矮门(crouch_peek)
//   → 5 铁驭反泰坦节奏(anti_titan) + 捏雷空爆(frag_cook)
//   → 6 铁驭滑铲跳/空中变向/战术技能(move_tact) → 7 任一激活 → taunt.cancel()
// 近似口径见 taskbook/TF2Bot-v5.7完整合并包合入v1.0.md（引擎没 API 的全用可观测代理，逐条写注释）
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::{
    classes::{get_player_titan_class, TitanClass as TC},
    utils::{get_player_index, nudge_type},
};

use crate::{
    bindings::{Action, CUserCmd},
    bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*},
    utils::{get_net_var, get_weaponx_name, lookup_ent},
};

use super::basic_combat::pick_best_cover;
use super::hazard_v55::evaluate_hazard_evasion;
use super::v55_v56_apply::collect_enemy_hazards;
use super::pilot_anti_titan_v57::{AntiTitanCtx, AntiTitanState};
use super::pilot_frag_cook_v57::{FragCookCtx, FragCookState};
use super::pilot_move_tact_v57::{MovementTacticalCtx, PilotTactical, SlideHopState};
use super::titan_bait_nuke_v57::{
    evaluate_bait_and_nuke, BaitAndNukeCtx, EnemyShieldState,
};
use super::titan_crouch_peek_v571::{evaluate_titan_crouch_peek, TitanCrouchPeekCtx};
use super::titan_own_smoke_guard_v572::{
    evaluate_own_smoke_rodeo_hold, OwnSmokeHoldCtx,
};
use super::titan_teamplay_v57::{
    evaluate_titan_teamplay, FriendlyBatteryCarrierInfo, FriendlyTitanRodeoInfo, TitanTeamplayCtx,
};

fn log_v57(tag: &str, now: f32, f: impl FnOnce()) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static LAST: AtomicI32 = AtomicI32::new(-100000);
    let ms = (now * 1000.0) as i32;
    if ms - LAST.load(Ordering::Relaxed) > 900 {
        LAST.store(ms, Ordering::Relaxed);
        let _ = tag;
        f();
    }
}

/// 世界 (x, y) 方向 → `cmd.move_` (视角本地 前/右). 与 v5.6 northstar_repo 同一套换算:
///   fwd = (cos, sin), right = (sin, -cos)
fn apply_move_local(cmd: &mut CUserCmd, xy: [f32; 2]) {
    if xy[0].abs() + xy[1].abs() < 1e-3 {
        return;
    }
    let yaw = cmd.world_view_angles.y.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let mf = xy[0] * cy + xy[1] * sy;
    let mr = xy[0] * sy - xy[1] * cy;
    cmd.move_ = Vector3::new(mf, mr, 0.0);
    cmd.buttons &= !(Action::Forward as u32
        | Action::Back as u32
        | Action::Walk as u32
        | Action::Speed as u32);
    if mf > 0.2 {
        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
    } else if mf < -0.2 {
        cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
    }
}

fn stop_move(cmd: &mut CUserCmd) {
    cmd.move_ = Vector3::ZERO;
    cmd.buttons &= !(Action::Forward as u32
        | Action::Back as u32
        | Action::Walk as u32
        | Action::Speed as u32);
}

fn weapon_name_of(handle: i32, helper: &CUserCmdHelper<'_>) -> String {
    lookup_ent(handle, helper.sv_funcs)
        .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        .unwrap_or_default()
        .to_string()
}

fn is_at_weapon(name: &str) -> bool {
    matches!(
        name,
        "mp_weapon_arc_launcher"
            | "mp_weapon_charge_rifle"
            | "mp_weapon_rocket_launcher"
            | "mp_weapon_defender"
    )
}

/// 敌方泰坦核爆威胁近似: 血比 < 0.12 且 900u 内 → 当核爆源提前跑
/// (引擎没有「核爆弹射」事件/实体标志; 本仓 doom 阈值 0.28, 取 0.12 更贴近真要炸的时候)
fn nearest_nuke_threat(
    origin: Vector3,
    team: i32,
    helper: &CUserCmdHelper<'_>,
) -> Option<([f32; 3], f32)> {
    let mut best: Option<([f32; 3], f32)> = None;
    for t in enemy_titan_iterator(helper, team) {
        let mut tv = Vector3::ZERO;
        let tp = unsafe { *t.get_origin(&mut tv) };
        let thr = (t.m_iHealth as f32 / t.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
        let d = distance3(origin, tp);
        if thr < 0.12 && d < 900.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
            best = Some(([tp.x, tp.y, tp.z], d));
        }
    }
    best
}

/// 有敌方铁驭贴在某点附近 (骑乘判定 170u)
fn enemy_pilot_near(point: Vector3, team: i32, helper: &CUserCmdHelper<'_>) -> bool {
    for e in enemy_player_iterator(team, helper) {
        if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) } {
            continue;
        }
        let mut ev = Vector3::ZERO;
        let ep = unsafe { *e.get_origin(&mut ev) };
        if distance3(ep, point) < 170.0 {
            return true;
        }
    }
    false
}

// ===================== 铁驭侧 =====================
/// 返回 true = 本 tick 有 v5.7 铁驭模块激活 (调用方据此取消 taunt)
/// `v55_active`: v5.5 雷烟规避/抓钩/蹭墙跳本 tick 已接管 → 让位 (README: 规避最高优先)
pub(super) fn iron_tick_and_apply_v57(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    v55_active: bool,
) -> bool {
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    if is_titan || v55_active {
        return false;
    }

    let now = helper.globals.curTime;
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let team = player.m_iTeamNum;
    let hp_ratio = (player.m_iHealth as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
    let dt = if local_data.v57_last_t > 0.0 {
        (now - local_data.v57_last_t).clamp(0.004, 0.05)
    } else {
        0.016
    };
    local_data.v57_last_t = now;
    let mut any_active = false;

    // 最近敌方泰坦: (dist, pos, hp_ratio, 我能看见它)
    let mut near_titan: Option<(f32, Vector3, f32, bool, Option<TC>)> = None;
    for t in enemy_titan_iterator(helper, team) {
        let mut tv = Vector3::ZERO;
        let tp = unsafe { *t.get_origin(&mut tv) };
        let d = distance3(origin, tp);
        if near_titan.map(|(bd, ..)| d < bd).unwrap_or(true) {
            let thr = (t.m_iHealth as f32 / t.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
            let los = trace_fraction_at_height(helper, player, origin, tp, 36.0) > 0.9;
            near_titan = Some((d, tp, thr, los, get_player_titan_class(t)));
        }
    }
    let nuke = nearest_nuke_threat(origin, team, helper);

    // ---- 1. 敌方核爆弹射逃生 (最高优先级, 打断一切) ----
    if let Some((np, _)) = nuke {
        let out = evaluate_bait_and_nuke(BaitAndNukeCtx {
            now,
            is_titan: false,
            is_doomed: false,
            has_nuke_eject_kit: false,
            self_hp_ratio: hp_ratio,
            dash_ready: false,
            self_pos: [origin.x, origin.y, origin.z],
            target_pos: near_titan.map(|(_, p, _, _, _)| [p.x, p.y, p.z]),
            target_is_titan: true,
            enemy_shield: EnemyShieldState::None,
            enemy_shield_up_sec: 0.0,
            near_scorch_firewall: false,
            enemy_nuke_pos: Some(np),
        });
        if out.force_escape_nuke {
            cmd.buttons &=
                !(Action::Attack as u32 | Action::Melee as u32 | Action::OffHand0 as u32);
            if let Some(mv) = out.move_xy {
                apply_move_local(cmd, mv);
            }
            cmd.buttons |= Action::Jump as u32;
            cmd.move_.z = 1.0;
            local_data.taunt.cancel();
            log_v57("nuke-escape", now, || {
                log::info!(
                    "TF2BOT v5.7 nuke_escape(pilot): nuke=({:.0},{:.0}) self=({:.0},{:.0}) jump=1",
                    np[0],
                    np[1],
                    origin.x,
                    origin.y
                );
            });
            return true;
        }
    }

    // ---- 5a. 铁驭反泰坦节奏 (露头-开炮-缩回换弹) + 火焰星糊驾驶舱 ----
    let ordnance_name = weapon_name_of(player.m_inventory.offhandWeapons[0], helper);
    let secondary_name = weapon_name_of(player.m_inventory.weapons[1], helper);
    let has_at = is_at_weapon(&secondary_name);
    let has_firestar = ordnance_name == "mp_weapon_thermite_grenade";

    if let Some((td, tp, _, tlos, enemy_cls)) = near_titan {
        // v7.2 反泰坦门控 (big/tp_v7core.log, 193.2 万场 23图×7泰坦×5武器×3档×800轮):
        //   铁驭反杀率: Ronin 6.59% > Northstar 2.35% >> 其余五机 <=0.03% (Scorch/Monarch 0.00%)
        //   武器: ChargeRifle 3.12% ≈ Archer 2.95% >> SMR 0.38% >> Thunderbolt 0.01% / MagLauncher 0.00%
        //   → 只对 Ronin/Northstar 且手里是 ChargeRifle/Archer 才走反泰坦节奏, 其余场合不做(省得 0.5s 内被秒)
        let at_worth = matches!(enemy_cls, Some(TC::Ronin) | Some(TC::Northstar));
        let at_weapon_worth = matches!(
            secondary_name.as_str(),
            "mp_weapon_charge_rifle" | "mp_weapon_rocket_launcher"
        );
        if at_worth && at_weapon_worth {
        let dx = tp.x - origin.x;
        let dy = tp.y - origin.y;
        let hl = (dx * dx + dy * dy).sqrt().max(1.0);
        let (ux, uy) = (dx / hl, dy / hl); // 朝敌泰坦
        let (px, py) = (-uy, ux); // 侧向
        let side = if local_data.strafe_dir >= 0.0 { 1.0 } else { -1.0 };
        // 未接: 真正的掩体点 (`pick_best_cover` 是 private) → 用「背离敌泰坦」当缩回方向
        // v7.2 掩体: 用 pick_best_cover 找真掩体点 (rare10m: 铁驭平均露头 89.5% → 直线后退等于露头)
        let retreat: [f32; 2] = match pick_best_cover(helper, player, origin, tp, true) {
            Some(c) => {
                let (cx, cy) = (c.x - origin.x, c.y - origin.y);
                let l = (cx * cx + cy * cy).sqrt().max(1.0);
                [cx / l, cy / l]
            }
            None => [-ux, -uy],
        };
        let out = local_data.v57_anti_titan.tick(AntiTitanCtx {
            now,
            is_titan: false,
            has_firestar_ready: has_firestar && now >= local_data.ordnance_next,
            has_at_weapon_ready: has_at,
            at_weapon_needs_reload: false, // 未接: 引擎无弹匣/换弹状态源
            target_titan_pos: Some([tp.x, tp.y, tp.z]),
            target_titan_has_los: tlos,
            self_pos: [origin.x, origin.y, origin.z],
            nearest_cover_retreat_dir: Some(retreat),
            peek_dir: Some([px * side, py * side]),
        });
        if out.active {
            any_active = true;
            if let Some(aim) = out.aim_pos {
                let a = look_at(origin, Vector3::new(aim[0], aim[1], aim[2]));
                cmd.world_view_angles = a;
                cmd.camera_angles = a;
            }
            if out.throw_firestar_cockpit {
                cmd.buttons |= Action::OffHand0 as u32;
                local_data.ordnance_next = now + 2.6;
                local_data.grenade_hold_until = 0.0;
            }
            if out.fire_at_weapon {
                if has_at {
                    cmd.buttons |= Action::Attack as u32;
                }
            } else {
                cmd.buttons &= !(Action::Attack as u32);
            }
            if out.trigger_reload {
                cmd.buttons |= Action::Reload as u32;
            }
            if out.trigger_crouch {
                cmd.buttons |= Action::Duck as u32;
            }
            if let Some(mv) = out.move_xy {
                apply_move_local(cmd, mv);
            }
            log_v57("anti-titan", now, || {
                log::info!(
                    "TF2BOT v5.7 anti_titan: dist={:.0} los={} at={} firestar={} fire={} retreat=1",
                    td,
                    tlos,
                    has_at,
                    has_firestar,
                    out.fire_at_weapon
                );
            });
        }
        }
    }

    // ---- 5b. 捏雷空爆 (Cook Frag) + 交战前喂雷 ----
    {
        let has_frag = ordnance_name == "mp_weapon_frag_grenade";
        let tgt_valid = local_data.v57_tgt_valid;
        let tpos = local_data.v57_tgt;
        let last_seen_age = if local_data.seen_time > 0.0 {
            (now - local_data.seen_time).max(0.0)
        } else {
            99.0
        };
        let fout = local_data.v57_frag.tick(FragCookCtx {
            now,
            is_titan: false,
            has_frag_ready: has_frag && now >= local_data.ordnance_next,
            self_hp_ratio: hp_ratio,
            self_pos: [origin.x, origin.y, origin.z],
            target_pos: if tgt_valid {
                Some([tpos.x, tpos.y, tpos.z])
            } else {
                None
            },
            target_is_pilot: tgt_valid && !local_data.v57_tgt_is_titan,
            target_has_los: local_data.v57_tgt_visible,
            last_seen_age_sec: last_seen_age,
        });
        if fout.active {
            any_active = true;
            // 让位 basic_combat 自带榴弹弹道块 (否则两边抢 OffHand0)
            local_data.grenade_hold_until = 0.0;
            local_data.ordnance_next = now + 0.25;
            // v6.3 真抛物线弹道 (参考包 frag_ballistics_airburst_v6.3):
            //   Source 约定 pitch 负值 = 抬头抛射; 含 0.72 移动提前量 + >=240u 安全距离 + 空爆捏雷时长
            //   解不出 (头顶没净空 / 距离越界 / 无解) 才回退 v5.7 的朴素抬升
            let mut v63_applied = false;
            if tgt_valid {
                let tv = local_data.v63_tgt_vel;
                if let Some(sol) = crate::bots::cmds::v63_apply::frag_solution(
                    helper,
                    player,
                    origin,
                    [tpos.x, tpos.y, tpos.z],
                    [tv.x, tv.y, tv.z],
                ) {
                    cmd.world_view_angles =
                        Vector3::new(sol.launch_pitch_deg, sol.launch_yaw_deg, 0.);
                    cmd.camera_angles = cmd.world_view_angles;
                    local_data.v57_frag.planned_cook_sec = sol.cook_sec;
                    v63_applied = true;
                    if now - local_data.v63_frag_log_t >= 1.0 {
                        local_data.v63_frag_log_t = now;
                        log::info!(
                            "TF2BOT v6.3 frag: pitch={:.1} yaw={:.1} cook={:.2} fly={:.2} dist={:.0}",
                            sol.launch_pitch_deg,
                            sol.launch_yaw_deg,
                            sol.cook_sec,
                            sol.flight_time_sec,
                            distance3(origin, tpos)
                        );
                    }
                }
            }
            if !v63_applied {
                if let Some(aim) = fout.aim_pos {
                    let a = look_at(origin, Vector3::new(aim[0], aim[1], aim[2]));
                    cmd.world_view_angles = a;
                    cmd.camera_angles = a;
                }
            }
            if fout.hold_cook_button {
                cmd.buttons |= Action::OffHand0 as u32;
            }
            if fout.release_throw {
                cmd.buttons &= !(Action::OffHand0 as u32);
                local_data.ordnance_next = now + 3.0;
            }
            log_v57("frag", now, || {
                log::info!(
                    "TF2BOT v5.7 frag: hold={} throw={} cook={:.2} dist={:.0}",
                    fout.hold_cook_button,
                    fout.release_throw,
                    local_data.v57_frag.planned_cook_sec,
                    distance3(origin, tpos)
                );
            });
        }
    }

    // ---- 6. 滑铲跳保速 / 空中变向 / 战术技能真时机 ----
    {
        let on_ground =
            unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
        let mut vv = Vector3::ZERO;
        let speed_xy = get_velocity_length(helper, player, &mut vv);
        let ab_name = weapon_name_of(player.m_inventory.offhandWeapons[1], helper);
        let tactical = match ab_name.as_str() {
            "mp_ability_grapple" => PilotTactical::Grapple,
            "mp_ability_heal" => PilotTactical::Stim,
            "mp_ability_cloak" => PilotTactical::Cloak,
            "mp_ability_shifter" => PilotTactical::PhaseShift,
            "mp_weapon_hard_cover" => PilotTactical::AWall,
            "mp_weapon_grenade_sonar" => PilotTactical::PulseBlade,
            "mp_ability_holopilot" => PilotTactical::HoloPilot,
            _ => PilotTactical::None,
        };
        // 低矮/死路近似: 头顶 90→220u 单射线不净空 → 别滑铲跳 (会撞头)
        let ceil_blocked = trace_fraction_at_height(
            helper,
            player,
            origin,
            Vector3::new(origin.x, origin.y, origin.z + 130.0),
            90.0,
        ) < 0.95;
        let has_battery =
            get_net_var(player, c"batteryCount", 191, helper.sv_funcs).unwrap_or(0) > 0;
        let rodeoing = near_titan
            .map(|(d, tp, ..)| d < 200.0 && origin.z > tp.z + 60.0)
            .unwrap_or(false);
        let facing_titan = near_titan
            .map(|(d, tp, ..)| {
                let yr = helper.angles.y.to_radians();
                let (fx, fy) = (yr.cos(), yr.sin());
                let dx = tp.x - origin.x;
                let dy = tp.y - origin.y;
                let l = (dx * dx + dy * dy).sqrt().max(1.0);
                (dx / l * fx + dy / l * fy) > 0.72 && d < 1400.0
            })
            .unwrap_or(false);
        let recent_unseen = !local_data.v57_tgt_visible
            && local_data.seen_time > 0.0
            && now - local_data.seen_time <= 2.5;
        let danger = nuke.is_some()
            || near_titan.map(|(d, ..)| d < 240.0).unwrap_or(false)
            || (cmd.buttons & Action::Dodge as u32) != 0;
        let turn_sign = if cmd.move_.y > 0.15 {
            1.0
        } else if cmd.move_.y < -0.15 {
            -1.0
        } else {
            0.0
        };

        // v6.32 破循环(同 v55): 原来 is_wallrunning = 空中 && speed>380, 380 只有墙跑才给得起
        // 改真实判据: 空中 + 侧壁贴住 64u 内
        let vyaw = cmd.world_view_angles.y.to_radians();
        let vf = [vyaw.cos(), vyaw.sin()];
        let mut near_wall = false;
        if !on_ground {
            for d in [[-vf[1], vf[0]], [vf[1], -vf[0]]] {
                let to = Vector3::new(origin.x + d[0] * 70.0, origin.y + d[1] * 70.0, origin.z);
                if trace_fraction_at_height(helper, player, origin, to, 40.0) < 0.92 {
                    near_wall = true;
                }
            }
        }

        let mout = local_data.v57_slidehop.tick(MovementTacticalCtx {
            now,
            is_titan: false,
            on_ground,
            is_wallrunning: near_wall,
            in_low_ceiling_or_deadend: ceil_blocked,
            speed_xy,
            self_hp_ratio: hp_ratio,
            tactical,
            tactical_ready: now >= local_data.ability_next,
            wants_fast_traverse: !local_data.v57_tgt_visible,
            has_battery,
            approaching_enemy_titan_rodeo: rodeoing,
            danger_nuke_or_smoke_or_titan_punch: danger,
            facing_enemy_titan: facing_titan,
            recent_unseen_door_or_red_dot: recent_unseen,
            turn_dir_sign: turn_sign,
        });

        if mout.hold_duck_slide {
            any_active = true;
            cmd.buttons |= Action::Duck as u32;
        }
        if mout.trigger_jump {
            any_active = true;
            cmd.buttons |= Action::Jump as u32;
            cmd.move_.z = 1.0;
        }
        if mout.air_strafe_right.abs() > 0.01 {
            any_active = true;
            cmd.move_.y = mout.air_strafe_right;
            // 只在没瞄人时才转视角 (有目标时视角归 human_aim 管)
            if !local_data.v57_tgt_visible && mout.air_strafe_yaw_rate.abs() > 0.1 {
                cmd.world_view_angles.y += mout.air_strafe_yaw_rate * dt;
                cmd.camera_angles = cmd.world_view_angles;
            }
        }
        if mout.fire_tactical {
            any_active = true;
            cmd.buttons |= Action::OffHand1 as u32; // 战术技能槽 (与基本技能同键)
            local_data.ability_next = now + 1.5;
            log_v57("tactical", now, || {
                log::info!(
                    "TF2BOT v5.7 tactical: ab={} hp={:.2} bat={}",
                    ab_name,
                    hp_ratio,
                    has_battery
                );
            });
        }
        if mout.hold_duck_slide || mout.trigger_jump {
            log_v57("slidehop", now, || {
                log::info!(
                    "TF2BOT v5.7 slidehop: duck={} jump={} ground={} spd={:.0} strafe={:.1}",
                    mout.hold_duck_slide,
                    mout.trigger_jump,
                    on_ground,
                    speed_xy,
                    mout.air_strafe_right
                );
            });
        }
    }

    if any_active {
        local_data.taunt.cancel();
        let _ = get_player_index(player);
    }
    any_active
}

// ===================== 泰坦侧 =====================
/// titan_combat 带出的本 tick 上下文 (titan_combat 里目标分支赋值, 无目标保持 Default)
#[derive(Clone, Copy, Default)]
pub(super) struct TitanV57Ctx {
    pub target_pos: Option<Vector3>,
    pub target_is_titan: bool,
    pub enemy_titan_class: Option<TC>,
    pub enemy_hp_ratio: f32,
    pub target_dist: f32,
    pub has_los: bool,
    /// 本 tick 打中了 (敌泰坦血比下降) → 用来判「有没有护盾在挡」
    pub landed: bool,
}

/// 泰坦侧: 读盾/骗技能 + 团队配合 + 核爆贴脸/逃生 + 蹲射矮门.
/// 调用点 = titan_combat 末尾 (anti_facewall / engage_watchdog 之后, 否则走位会被它们覆写)
pub(super) fn titan_tick_and_apply(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
    ctx: TitanV57Ctx,
) -> bool {
    let now = helper.globals.curTime;
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let team = player.m_iTeamNum;
    let own_class = get_player_titan_class(player).unwrap_or_default();
    let hp_ratio = (player.m_iHealth as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
    let is_doomed = hp_ratio < 0.28;
    let dash_cd = if matches!(own_class, TC::Ronin) { 1.8 } else { 2.6 };
    let dash_ready = now - local_data.last_dodge >= dash_cd;
    let mut any_active = false;

    let nuke = nearest_nuke_threat(origin, team, helper);
    let rodeoed_now = enemy_pilot_near(origin, team, helper);
    // v5.7.3: 泰坦侧也吃 v5.5 雷烟规避 (README: 雷烟与核爆逃生同为最高优先级)
    // 构造与铁驭共用 collect_enemy_hazards (hz 按 team 过滤 / sm 走阵营校验, 自己的烟不算)
    let (hazards, smoke_near, inside_enemy_smoke) =
        collect_enemy_hazards(now, team, origin, local_data);

    // ---- 3. 敌盾近似: 「在开火但打不掉血」持续 >=0.45s → 按敌机型号映射成盾 (引擎无护盾 API) ----
    let firing = ctx.has_los && (cmd.buttons & Action::Attack as u32) != 0;
    if firing {
        local_data.v57_last_fire_t = now;
        if ctx.landed {
            local_data.v57_block_since = 0.0;
        } else if ctx.target_is_titan && local_data.v57_block_since <= 0.0 {
            local_data.v57_block_since = now;
        }
    }
    // 2s 没开火 / 不是泰坦目标 / 没视线 → 清掉读盾计时
    if !ctx.target_is_titan || !ctx.has_los || now - local_data.v57_last_fire_t > 2.0 {
        local_data.v57_block_since = 0.0;
    }
    let block_sec = if local_data.v57_block_since > 0.0 {
        (now - local_data.v57_block_since).max(0.0)
    } else {
        0.0
    };
    let enemy_shield = if block_sec >= 0.45 {
        match ctx.enemy_titan_class {
            Some(TC::Ion) => EnemyShieldState::IonVortexActive,
            Some(TC::Ronin) => EnemyShieldState::RoninSwordBlock,
            Some(TC::Tone) => EnemyShieldState::ToneParticleWall,
            Some(TC::Legion) => EnemyShieldState::LegionGunShield,
            Some(TC::Scorch) => EnemyShieldState::ScorchThermalShield,
            _ => EnemyShieldState::None,
        }
    } else {
        EnemyShieldState::None
    };

    // ---- 1a. v5.5 雷烟规避 (泰坦侧, v5.7.3 补): 与核爆逃生同优先级, 无条件打断 ----
    if !hazards.is_empty() {
        let out = evaluate_hazard_evasion(
            [origin.x, origin.y, origin.z],
            true,  // is_titan → 危险半径/权重按泰坦表
            false, // is_rodeoing_enemy_titan: 泰坦本身不骑泰坦
            smoke_near,
            &hazards,
        );
        if out.active {
            cmd.buttons &= !(Action::Attack as u32
                | Action::Melee as u32
                | Action::OffHand0 as u32
                | Action::OffHand2 as u32
                | Action::OffHand3 as u32
                | Action::OffHand4 as u32
                | Action::Duck as u32);
            apply_move_local(cmd, out.move_xy);
            let dashed = out.trigger_dodge && dash_ready;
            if dashed {
                cmd.buttons |= Action::Dodge as u32;
                local_data.last_dodge = now;
            }
            local_data.taunt.cancel();
            log_v57("hazard", now, || {
                log::info!(
                    "TF2BOT v5.7.3 titan_hazard: n={} urgency={:.2} dodge={} smoke_near={} class={:?} self=({:.0},{:.0})",
                    hazards.len(),
                    out.urgency,
                    dashed,
                    smoke_near,
                    own_class,
                    origin.x,
                    origin.y
                );
            });
            return true;
        }
    }

    // ---- 1b. v5.7.2 留烟反骑乘: 自己刚放烟 + 正被骑乘 → 原地短蹲 (逼背上铁驭吃满电烟) ----
    {
        let mut enemy_titan_near = 0u32;
        for t in enemy_titan_iterator(helper, team) {
            let mut tv = Vector3::ZERO;
            let tp = unsafe { *t.get_origin(&mut tv) };
            if distance3(origin, tp) < 800.0 {
                enemy_titan_near += 1;
            }
        }
        let hold = evaluate_own_smoke_rodeo_hold(OwnSmokeHoldCtx {
            now,
            is_titan: true,
            is_rodeod: rodeoed_now,
            last_own_smoke_pop_time: local_data.v57_own_smoke_t,
            enemy_nuke_nearby: nuke.is_some(),
            heavy_external_titan_threat: local_data.titan_recent_dmg > 0.30
                || enemy_titan_near >= 2,
            inside_enemy_smoke,
        });
        if hold.active {
            if hold.hold_position {
                stop_move(cmd);
            }
            if hold.hold_duck_in_smoke {
                cmd.buttons |= Action::Duck as u32;
            }
            local_data.taunt.cancel();
            log_v57("smoke-hold", now, || {
                log::info!(
                    "TF2BOT v5.7.2 own_smoke_hold: age={:.2}s pos_hold={} duck={} enemy_titan_near={}",
                    now - local_data.v57_own_smoke_t,
                    hold.hold_position,
                    hold.hold_duck_in_smoke,
                    enemy_titan_near
                );
            });
            return true;
        }
    }

    // ---- 2. 团队配合: 帮队友拍背 / 蹲下配合友军铁驭插电池 ----
    let mut rodeod_ally: Option<FriendlyTitanRodeoInfo> = None;
    let mut carrier: Option<FriendlyBatteryCarrierInfo> = None;
    for i in 0..32i32 {
        if let Some(fp) = unsafe { (helper.sv_funcs.get_player_by_index)(i + 1).as_mut() } {
            if fp.m_iTeamNum != team || std::ptr::eq(fp as *const CPlayer, player as *const CPlayer)
            {
                continue;
            }
            let mut fv = Vector3::ZERO;
            let fpos = unsafe { *fp.get_origin(&mut fv) };
            let d = distance3(origin, fpos);
            let ally_is_titan =
                unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(fp)) };
            if ally_is_titan {
                if d <= 680.0 && enemy_pilot_near(fpos, team, helper) {
                    if rodeod_ally.map(|r| d < r.dist).unwrap_or(true) {
                        rodeod_ally = Some(FriendlyTitanRodeoInfo {
                            pos: [fpos.x, fpos.y, fpos.z],
                            dist: d,
                        });
                    }
                }
            } else if d <= 420.0
                && get_net_var(fp, c"batteryCount", 191, helper.sv_funcs).unwrap_or(0) > 0
                && carrier.map(|c| d < c.dist).unwrap_or(true)
            {
                carrier = Some(FriendlyBatteryCarrierInfo {
                    pos: [fpos.x, fpos.y, fpos.z],
                    dist: d,
                });
            }
        }
    }
    let tp_out = evaluate_titan_teamplay(TitanTeamplayCtx {
        is_titan: true,
        self_pos: [origin.x, origin.y, origin.z],
        self_hp_ratio: hp_ratio,
        immediate_lethal_threat: hp_ratio < 0.35 || local_data.titan_recent_dmg > 0.35,
        dash_ready,
        rodeod_friendly: rodeod_ally,
        battery_carrier: carrier,
    });
    if tp_out.active {
        any_active = true;
        if tp_out.override_move_zero {
            stop_move(cmd);
        } else if let Some(mv) = tp_out.move_xy {
            apply_move_local(cmd, mv);
        }
        if tp_out.trigger_dash {
            cmd.buttons |= Action::Dodge as u32;
            local_data.last_dodge = now;
        }
        if tp_out.trigger_melee {
            cmd.buttons |= Action::Melee as u32;
        }
        if tp_out.crouch_for_battery {
            cmd.buttons |= Action::Duck as u32;
        }
        if let Some(aim) = tp_out.aim_pos {
            cmd.world_view_angles = look_at(origin, Vector3::new(aim[0], aim[1], aim[2]));
        }
        log_v57("teamplay", now, || {
            log::info!(
                "TF2BOT v5.7 teamplay: ally_rodeo={} battery_carrier={} melee={} crouch_bat={} dash={}",
                rodeod_ally.map(|r| r.dist as i32).unwrap_or(-1),
                carrier.map(|c| c.dist as i32).unwrap_or(-1),
                tp_out.trigger_melee,
                tp_out.crouch_for_battery,
                tp_out.trigger_dash
            );
        });
    }

    // ---- 1+3. 核爆逃生(最高) / 核爆贴脸 / 骗盾骗技能 ----
    let bout = evaluate_bait_and_nuke(BaitAndNukeCtx {
        now,
        is_titan: true,
        is_doomed,
        has_nuke_eject_kit: is_doomed, // 近似: 无套件数据源, 沿用本仓 has_nuke_eject: hp<0.28 口径
        self_hp_ratio: hp_ratio,
        dash_ready,
        self_pos: [origin.x, origin.y, origin.z],
        target_pos: ctx.target_pos.map(|p| [p.x, p.y, p.z]),
        target_is_titan: ctx.target_is_titan,
        enemy_shield,
        enemy_shield_up_sec: block_sec,
        near_scorch_firewall: matches!(ctx.enemy_titan_class, Some(TC::Scorch))
            && ctx.has_los
            && ctx.target_dist < 520.0,
        enemy_nuke_pos: nuke.map(|(p, _)| p),
    });
    if bout.force_escape_nuke {
        // 逃生最高优先级: 停火 + 反方向跑 + 冲刺, 直接收工
        cmd.buttons &= !(Action::Attack as u32
            | Action::Melee as u32
            | Action::OffHand0 as u32
            | Action::OffHand2 as u32
            | Action::OffHand3 as u32
            | Action::OffHand4 as u32
            | Action::Duck as u32);
        if let Some(mv) = bout.move_xy {
            apply_move_local(cmd, mv);
        }
        if bout.trigger_dash {
            cmd.buttons |= Action::Dodge as u32;
            local_data.last_dodge = now;
        }
        local_data.taunt.cancel();
        log_v57("nuke-escape", now, || {
            log::info!(
                "TF2BOT v5.7 nuke_escape(titan): nuke=({:.0},{:.0}) self=({:.0},{:.0}) dash={}",
                nuke.map(|(p, _)| p[0]).unwrap_or(0.0),
                nuke.map(|(p, _)| p[1]).unwrap_or(0.0),
                origin.x,
                origin.y,
                bout.trigger_dash
            );
        });
        return true;
    }

    if bout.trigger_nuke_eject {
        any_active = true;
        cmd.buttons |= Action::Use as u32; // 核爆弹射
        log_v57("nuke-eject", now, || {
            log::info!(
                "TF2BOT v5.7 nuke_eject: hp={:.2} dist={:.0} (Doomed 贴脸引爆)",
                hp_ratio,
                ctx.target_dist
            );
        });
    }
    if bout.hold_fire_for_bait {
        any_active = true;
        cmd.buttons &= !(Action::Attack as u32);
    }
    if bout.hold_high_value_skill {
        any_active = true;
        // 暂停「高价值技能」: 军械库(OffHand0) + 大招(OffHand4); 相位/护盾等保命键不动
        cmd.buttons &= !(Action::OffHand0 as u32 | Action::OffHand4 as u32);
    }
    if bout.aim_splash_feet {
        any_active = true;
        // 打脚边溅射: 俯角再压 4° (本项目 pitch 正 = 朝下, 见 look_at 的 -anglex)
        cmd.world_view_angles.x = (cmd.world_view_angles.x + 4.0).clamp(-89.0, 89.0);
    }
    if bout.flank_around_shield {
        any_active = true;
        // 绕侧角: 侧向分量拉满, 前后只保一点推进
        let side = if local_data.titan_base.strafe_dir >= 0.0 {
            1.0
        } else {
            -1.0
        };
        let fwd = cmd.move_.x.clamp(-0.2, 0.45);
        cmd.move_ = Vector3::new(fwd, side * 0.85, 0.0);
        cmd.buttons &= !(Action::Forward as u32
            | Action::Back as u32
            | Action::Walk as u32
            | Action::Speed as u32);
        if fwd > 0.2 {
            cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
        } else if fwd < -0.2 {
            cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
        }
    }
    if let Some(mv) = bout.move_xy {
        any_active = true;
        apply_move_local(cmd, mv);
    }
    if bout.trigger_dash {
        any_active = true;
        cmd.buttons |= Action::Dodge as u32;
        local_data.last_dodge = now;
    }
    if enemy_shield != EnemyShieldState::None
        || bout.hold_fire_for_bait
        || bout.hold_high_value_skill
    {
        log_v57("bait", now, || {
            log::info!(
                "TF2BOT v5.7 bait: shield={:?} up={:.2}s hold_fire={} hold_skill={} flank={} splash={} class={:?} dist={:.0} landed={}",
                enemy_shield,
                block_sec,
                bout.hold_fire_for_bait,
                bout.hold_high_value_skill,
                bout.flank_around_shield,
                bout.aim_splash_feet,
                ctx.enemy_titan_class,
                ctx.target_dist,
                ctx.landed
            );
        });
    }

    // ---- 4. 泰坦蹲射矮门 / 卡矮掩体 ----
    {
        let (stand_ok, crouch_ok) = match ctx.target_pos {
            Some(p) => (
                trace_fraction_at_height(helper, player, origin, p, 120.0) >= 0.95,
                trace_fraction_at_height(helper, player, origin, p, 82.0) >= 0.95,
            ),
            None => (true, true),
        };
        let hazard_now = nuke.is_some()
            || rodeoed_now
            || !hazards.is_empty()
            || (cmd.buttons & Action::Dodge as u32) != 0;
        let cout = evaluate_titan_crouch_peek(TitanCrouchPeekCtx {
            is_titan: true,
            is_ronin: matches!(own_class, TC::Ronin),
            is_scorch_pushing: matches!(own_class, TC::Scorch) && ctx.target_dist < 600.0,
            target_is_pilot_or_titan: ctx.target_pos.is_some(),
            target_dist: ctx.target_dist,
            standing_los_ok: stand_ok,
            crouched_los_ok: crouch_ok,
            hazard_or_rodeo_or_dash: hazard_now,
            reloading_behind_low_cover: false, // 未接: 无换弹/蓄力状态源
        });
        if cout.hold_duck {
            any_active = true;
            cmd.buttons |= Action::Duck as u32;
            if cout.stabilize_move_zero {
                stop_move(cmd);
            }
            log_v57("crouch", now, || {
                log::info!(
                    "TF2BOT v5.7 crouch: class={:?} dist={:.0} stand_los={} crouch_los={} stabilize={}",
                    own_class,
                    ctx.target_dist,
                    stand_ok,
                    crouch_ok,
                    cout.stabilize_move_zero
                );
            });
        }
    }

    if any_active {
        local_data.taunt.cancel();
    }
    any_active
}

// 状态类型只在 BotData 里用, 这里引一下免得 dead_code 警告误报
#[allow(dead_code)]
fn _state_types_used(_a: &AntiTitanState, _b: &FragCookState, _c: &SlideHopState) {}
