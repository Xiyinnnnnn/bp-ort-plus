#![deny(clippy::unwrap_used, clippy::expect_used)]
use high::squirrel::call_sq_function;
use mid::squirrel::SQVM_SERVER;
use rand::{Rng, thread_rng};
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer, cweaponx::CWeaponX},
    high::UnsafeHandle,
    prelude::{EngineToken, *},
};
use shared::{
    classes::{TitanClass as TC, get_player_titan_class},
    utils::{get_player_index, nudge_type},
};
use std::{cell::UnsafeCell, sync::atomic::Ordering};

use crate::{
    bindings::{Action, CUserCmd},
    bots::{AIM_PENALTY_VALUE, BotData, cmds_helper::CUserCmdHelper, cmds_utils::*},
    navmesh::metrics as nav_metrics,
    utils::{get_ents_by_class_name, get_net_var, get_weaponx_name, lookup_ent},
};

use super::BotShared;
use super::titan_v493::titan_optics;

const TITAN_TARGET_SNAP_EXTENTS: Vector3 = Vector3::new(200., 200., 500.);
const TITAN_TARGET_MAX_SNAP: f32 = 160.;
const TITAN_TARGET_CHECK_SECONDS: f32 = 0.2;

/// this cannot be accessed from multiple places so it's safe
static HEADHUNTER_DATA: EngineGlobal<UnsafeCell<HeadHunterData>> =
    EngineGlobal::new(UnsafeCell::new(HeadHunterData {
        last_checked: -1,
        batteries: Vec::new(),
        hardpoints: Vec::new(),
    }));
static CTF_DATA: EngineGlobal<UnsafeCell<CtfData>> = EngineGlobal::new(UnsafeCell::new(CtfData {
    last_checked: -1,
    flags: Vec::new(),
    bases: Vec::new(),
}));

struct HeadHunterData {
    last_checked: i32,
    batteries: Vec<Vector3>,
    hardpoints: Vec<Vector3>,
}

struct CtfData {
    last_checked: i32,
    flags: Vec<(Vector3, i32, u32)>,
    bases: Vec<(Vector3, i32)>,
}

// TODO INFO bots may be crashing "in titans" when in fact they crash when checking a player when they are embarking
pub(crate) fn basic_combat(
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    sim_type: i32,
    local_data: &mut BotData,
    shared_data: &mut BotShared,
) -> CUserCmd {
    let mut v = Vector3::ZERO;
    let v = &mut v;
    let origin = unsafe { *player.get_origin(v) };
    let team = player.m_iTeamNum;
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    // v3.9.3: 铁驭 / 泰坦 彻底分开写 —— 泰坦走 titan_combat (战斗逻辑完全不同)
    if is_titan {
        return super::titan_combat::titan_combat(player, helper, sim_type, local_data, shared_data);
    }

    // v4.18b (参考包 v4.7) 安全窗口人机分离: 泰坦侧按 Use 下机后, 铁驭只负责「跑电池 → 回机上电」
    if helper.globals.curTime < local_data.battery_run_until {
        if let Some(cmd) = battery_run_pilot(player, helper, local_data, origin) {
            return cmd;
        }
        local_data.battery_run_until = 0.0; // 拿不到/找不到泰坦 → 放弃, 回常规逻辑
    }

    // v7.14: 反哨戒炮塔 —— 混战里也拆 (之前只有 PvE 模式才理炮塔)
    if let Some(turret_cmd) =
        super::v714_turret::pilot_turret_engage(player, helper, local_data, origin)
    {
        return turret_cmd;
    }

    let own_titan_class = TC::Ion;

    // v3.5 PvE: 边境防御这类没玩家敌人的波次, 打 AI 实体 (npc_titan/grunt/...)
    if pve_targets_enabled(helper.globals.curTime) {
        let has_enemy_player = enemy_player_iterator(team, helper).next().is_some();
        if !has_enemy_player {
            if let Some(npc_cmd) = npc_combat(player, helper, local_data, origin, is_titan) {
                return npc_cmd;
            }
        }
    }

    let mut target = unsafe {
        find_player_in_view(
            origin,
            Some(*(helper.sv_funcs.view_angles)(player, v)),
            team,
            helper,
            None,
            None,
            is_titan,
            false, // v4.22: titan_mode (铁驭走旧视锥/旧 LOS)
            // disabled for now since it doesn't actually help instead it makes them worse
            // Some(player.player_index.copy_inner()),
            // Some(shared.reserved_targets.as_ref()),
        )
        .map(|(player, should_shoot)| ((*player.get_origin(v), player), should_shoot))
        .or_else(|| unsafe {
            // v3: 看不见敌人时的目标选择走轻量仇恨表 + 团队认领, 不再"打最近的人"
            let my_index = get_player_index(player);
            aggro_pick_target(origin, team, helper, local_data, shared_data, my_index)
                .map(|player| ((*player.get_origin(v), player), false))
        })
    };

    // v3.8: 电烟遮挡 → 视为看不见 (底层 trace_ray 无视烟体积, 会穿烟秒杀)
    // v7.11 真人感: 烟里**仍然朝最后看到的位置压枪盲打**（不是完全不打）
    let mut smoke_blind = false;
    if let Some(((tpos, _), vis)) = &mut target {
        if *vis && blocked_by_smoke(origin, *tpos, &script_aggro_hints(helper.globals.curTime).smokes)
        {
            *vis = false;
            let now_sb = helper.globals.curTime;
            if now_sb - local_data.seen_time < 3.0 && distance3(origin, local_data.seen_pos) < 1600. {
                smoke_blind = true; // 3 秒内刚看见过 → 盲打最后位置
            }
        }
    }

    // v4.6 受击急转: 被绕后打枪 -> 0.16~0.28s 拟人反应延迟后强制切目标急转反打 (含掉血兜底)
    {
        let my_idx_r = get_player_index(player);
        let react_to = update_damage_react(
            local_data,
            helper,
            my_idx_r,
            player.m_iHealth,
            helper.globals.curTime,
            origin,
            player,
        );
        if let Some(aidx) = react_to {
            if let Some(pa) = unsafe { (helper.sv_funcs.get_player_by_index)(aidx as i32 + 1).as_mut() }
            {
                if pa.m_iTeamNum != team && pa.m_iHealth > 0 {
                    let mut av = Vector3::ZERO;
                    let ap = unsafe { *pa.get_origin(&mut av) };
                    let (frac, _) = view_rate(helper, origin, ap, player, false);
                    // v7.10: 被打就回身打死他 (≤1500u 不要求视角已对准, 转向仍受正常限速约束)
                    if frac > 0.99 || super::v710_apply::force_switch(distance3(origin, ap)) {
                        target = Some(((ap, pa), true));
                    }
                }
            }
        }
    }

    // v5.1 听枪声辨位 (PVP 铁驭): 敌人朝我开枪但没打中 → 听到枪声 → 0.45~0.75s 后回头去看
    // (打中我的情况走上面的受击急转, 0.16~0.28s 反应, 永远更快)
    let sound_target_visible = matches!(target, Some((_, true)));
    update_sound_react(local_data, helper, helper.globals.curTime, origin, team, helper.angles);

    let mut cmd = CUserCmd::new_basic_move(Vector3::ZERO, 0, helper);

    // v7.11 幻影诱骗: 真目标看不见时, 有几率把敌方 player_decoy 当成目标开枪 (不像原来 100% 无视幻影)
    if !is_titan && (target.is_none() || matches!(target, Some((_, false)))) {
        let now_d = helper.globals.curTime;
        if now_d >= local_data.decoy_next {
            local_data.decoy_next = now_d + 0.35;
            let my_team_d = player.m_iTeamNum;
            let mut best_dp: Option<Vector3> = None;
            let mut best_dd = 1500.0f32;
            let mut vd = Vector3::ZERO;
            for e in get_ents_by_class_name(c"player_decoy", helper.sv_funcs) {
                let owner_team = unsafe {
                    e.cast::<CPlayer>().as_ref().map(|p| p.m_iTeamNum).unwrap_or(-1)
                };
                if owner_team == my_team_d { continue; }
                let dp = unsafe {
                    match e.cast::<CPlayer>().as_mut() {
                        Some(p) => *p.get_origin(&mut vd),
                        None => continue,
                    }
                };
                let d = distance3(origin, dp);
                if d < best_dd && d > 60.0 {
                    let a = look_at(origin + Vector3::new(0., 0., 45.), dp + Vector3::new(0., 0., 40.));
                    let dyaw = wrap_yaw_delta(a.y - local_data.aim_cur.y).abs();
                    if dyaw < 70.0 {
                        best_dd = d; best_dp = Some(dp);
                    }
                }
            }
            // 35~55% 概率真的被骗 (按 bot 索引做稳定 Personality)
            if let Some(dp) = best_dp {
                let pid = get_player_index(player) as u64;
                let roll = ((now_d * 97.0) as u64).wrapping_add(pid.wrapping_mul(1103515245)) % 100;
                let chance = 35 + (pid * 7) % 20;
                if roll < chance {
                    let a = look_at(origin + Vector3::new(0., 0., 45.), dp + Vector3::new(0., 0., 40.));
                    cmd.world_view_angles.x = a.x;
                    cmd.world_view_angles.y = a.y;
                    cmd.buttons |= Action::Attack as u32;
                }
            }
        }
    }


    match (sim_type, &target) {
        (6, target) if target.is_none() || matches!(target, Some((_, false))) => {
            if let Some(pet_titan) = unsafe { (helper.sv_funcs.get_pet_titan)(player).as_ref() } {
                path_to_target(
                    &mut cmd,
                    local_data,
                    player,
                    origin,
                    unsafe { *pet_titan.get_origin(v) },
                    local_data.should_recalculate_path,
                    helper,
                );
            } else if let Some(((target_pos, target), _)) = target
                && path_to_target(
                    &mut cmd,
                    local_data,
                    player,
                    origin,
                    *target_pos,
                    local_data.last_target_index != get_player_index(target)
                        || local_data.should_recalculate_path,
                    helper,
                )
            {
                local_data.last_target_index = get_player_index(target)
            }

            // v3.9.1: 只留 mobility_tick 一套 (之前 path_jink + mobility 两套跳/侧移打架=抖动)
            if let Some(((tp, _), _)) = target {
                mobility_tick(&mut cmd, local_data, helper, player, *tp, is_titan, false);
            }

            local_data.should_recalculate_path = false;
        }
        (7, vision) if vision.is_none() || matches!(vision, Some((_, false))) => {
            // this may be a big issue here
            // this sometimes does need to recalculate the path
            _ = path_to_target(
                &mut cmd,
                local_data,
                player,
                origin,
                local_data.target_pos,
                local_data.should_recalculate_path,
                helper,
            );

            local_data.should_recalculate_path = false;            mobility_tick(&mut cmd, local_data, helper, player, local_data.target_pos, is_titan, false);
        }
        (8, target) if target.is_none() || matches!(target, Some((_, false))) => {
            let (new_target_pos, should_recaculate) =
            // check if team members are dead
                if get_net_var(player, c"batteryCount", 191, helper.sv_funcs).unwrap_or(0) > 0{
                    local_data.approach_range = Some(70.);
                    (find_closest_hardpoint(origin, helper, local_data), None)
                } else if let Some(battery) = find_closest_battery(origin, helper, local_data) {
                    local_data.approach_range = Some(-20.);
                    (battery, None)
                } else if let Some(((target_pos, target), _)) = target {
                    let result = (
                        *target_pos,
                        Some(
                            local_data.last_target_index
                                != get_player_index(target) ,
                        ),
                    );
                    local_data.last_target_index = get_player_index(target);

                    result
                } else {
                    local_data.approach_range = Some(200.);
                    (find_closest_hardpoint(origin, helper, local_data), None)
                };

            _ = path_to_target(
                &mut cmd,
                local_data,
                player,
                origin,
                new_target_pos,
                should_recaculate.unwrap_or_else(|| local_data.target_pos != new_target_pos)
                    || local_data.should_recalculate_path,
                helper,
            );

            // not the actual use but it's okay
            local_data.target_pos = new_target_pos;
            local_data.should_recalculate_path = false;
            local_data.approach_range = None;
        }
        (9, target) if target.is_none() || matches!(target, Some((_, false))) => {
            let (team, player_index) = (player.m_iTeamNum, get_player_index(player) as u32);
            let our_flag = find_flag_for(team, true, player_index, helper);
            let their_flag = find_flag_for(team, false, player_index, helper);
            let our_base = find_base_for(team, true, helper);
            let _their_base = find_base_for(team, false, helper);

            let is_team = move |player: &CPlayer| -> bool { player.m_iTeamNum == team };
            // mm allocation every frame
            let mut friendly_players = player_iterator(&is_team, helper)
                .map(|friendly| {
                    (
                        unsafe { distance(*friendly.get_origin(v), their_flag.0) },
                        std::ptr::eq(friendly, player),
                    )
                })
                .collect::<Vec<_>>();
            friendly_players.sort_by(|(dis, _), (other_dis, _)| dis.total_cmp(other_dis));

            let (new_target_pos, should_recaculate) = if let Some(pet_titan) =
                unsafe { (helper.sv_funcs.get_pet_titan)(player).as_ref() }
            {
                (unsafe { *pet_titan.get_origin(v) }, Some(false))
            } else if their_flag.1 {
                local_data.approach_range = Some(-20.);
                (our_base, None)
            } else if friendly_players
                .iter()
                .position(|(_, is_self)| *is_self)
                .unwrap_or(usize::MAX)
                < friendly_players.len() / 2
            {
                local_data.approach_range = Some(-20.);
                (their_flag.0, None)
            } else if distance(our_flag.0, our_base) > 30. {
                local_data.approach_range = Some(0.);
                (our_flag.0, None)
            } else if (time(helper) as u64).div_euclid(30).is_multiple_of(2) {
                (their_flag.0, None)
            } else {
                (our_flag.0, None)
            };

            _ = path_to_target(
                &mut cmd,
                local_data,
                player,
                origin,
                new_target_pos,
                should_recaculate.unwrap_or_else(|| local_data.target_pos != new_target_pos)
                    || local_data.should_recalculate_path,
                helper,
            );

            // not the actual use but it's okay
            local_data.target_pos = new_target_pos;
            local_data.should_recalculate_path = false;
            local_data.approach_range = None;
        }
        (10, target) if target.is_none() || matches!(target, Some((_, false))) => {
            super::hardpoint::basic_cap_holding(
                player, helper, local_data, origin, &mut cmd, target,
            );
        }
        (_, Some(((tgt_pos, _), vis))) => {
            // v2: 交火不再 Walk 站桩 -> 全速 + 抖步 + 滑铲跳 + 飞天大草(空中扑脸)
            let engage_dist = distance3(origin, *tgt_pos);
            // v4.15 (包 v4.5/.5/.6): 残血/被泰坦盯 → 钻房间绕柱; 开放窗口 → 站/蹲偷枪
            let enemy_titan_near = enemy_titan_iterator(helper, team).any(|t| {
                let mut tv = Vector3::ZERO;
                let tp = unsafe { *t.get_origin(&mut tv) };
                distance(origin, tp) < 850.
            });
            if !pilot_cover_tick(
                &mut cmd,
                local_data,
                helper,
                player,
                origin,
                *tgt_pos,
                enemy_titan_near,
                engage_dist,
            ) {
                human_combat_move(&mut cmd, local_data, helper, player, engage_dist, *vis, *tgt_pos);
            }
        }
        _ => {}
    }

    // v3.5 猛攻: 突击武器(SMG/霰弹) 目标 500~1500u 时提前开 Stim 抢身位
    let mut want_stim = false;
    if let Some(((tpos, _), true)) = &target {
        let d = distance(origin, *tpos);
        if (local_data.weapon_class == 3 || local_data.weapon_class == 4) && d > 500. && d < 1500. {
            want_stim = true;
        }
    }

    // v3.7: 去掉上游的 (time % 25 < 10) 全局窗口(每 25s 有 15s 按不出技能/道具), 改每 bot 时间戳门控
    if matches!(target, Some((_, true))) && !is_titan {
        let now_ab = helper.globals.curTime;
        let off1 = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
            .unwrap_or_default()
            .to_string();

        // v3.7 A-Wall (真实类名 mp_weapon_hard_cover): 中远距离拍盾守线, 6s 后撤盾
        if off1 == "mp_weapon_hard_cover" {
            let mut tdist = 0.;
            if let Some(((tpos, _), true)) = &target {
                tdist = distance(origin, *tpos);
            }
            if tdist > 450. && now_ab >= local_data.ability_next {
                cmd.buttons |= Action::OffHand1 as u32;
                local_data.ability_next = now_ab + 1.2;
                local_data.awall_until = now_ab + 6.0;
            }
        }

        // v6.9 隐身绕后: 只在"敌人此刻看不见我 + 敌人在 2400u 内"才开隐身 (以前是无脑按, 白交技能)
        let cloak_ok = {
            let seen = matches!(&target, Some((_, true)));
            let near = target
                .as_ref()
                .map(|((p, _), _)| distance(origin, *p) < 2400.)
                .unwrap_or(false);
            if !seen && near {
                local_data.cloak_flank_until = now_ab + 9.0;
                true
            } else {
                false
            }
        };
        if now_ab >= local_data.ability_next {
            let ab = match off1.as_str() {
                "mp_weapon_grenade_sonar" => Action::OffHand1 as u32,
                "mp_ability_cloak" if cloak_ok => Action::OffHand1 as u32,
                "mp_ability_grapple" => 0,
                "mp_ability_heal" if player.m_iHealth < 50 || want_stim => Action::OffHand1 as u32,
                "mp_ability_shifter" if player.m_iHealth < 50 => Action::OffHand1 as u32,
                "mp_ability_holopilot" if player.m_iHealth < 50 => Action::OffHand1 as u32,
                _ => 0,
            };
            if ab != 0 {
                cmd.buttons |= ab;
                local_data.ability_next = now_ab + 1.2;
            }
        }

        // v4.6 榴弹弹道: 抛物线解算 + 提前量 + 脱手 140u 防撞墙自爆 + 温雷引信
        if now_ab >= local_data.ordnance_next {
            let oname = lookup_ent(player.m_inventory.offhandWeapons[0], helper.sv_funcs)
                .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
                .unwrap_or_default()
                .to_string();
            let is_nade = matches!(
                oname.as_str(),
                "mp_weapon_frag_grenade"
                    | "mp_weapon_grenade_sonar"
                    | "mp_weapon_grenade_gravity"
                    | "mp_weapon_thermite_grenade"
                    | "mp_weapon_grenade_emp"
            );
            if oname == "mp_ability_shifter" && player.m_iHealth < 50 {
                cmd.buttons |= Action::OffHand0 as u32;
                local_data.ordnance_next = now_ab + 3.0;
            } else if is_nade {
                let mut did = false;
                // v6.9 捏雷加速 (frag boost): 血 60%+ 且已经跑到 320u/s 以上、身边 1200u 内没敌人 →
                // 往前方地面丢一颗, 引信烧到 0.85s 脱手, 让炸点落在身后把人往前推 (TF2 自爆加速)
                {
                    let mut bvv = Vector3::ZERO;
                    let bvel = get_velocity_vector(helper, player, &mut bvv);
                    let bsp = (bvel.x * bvel.x + bvel.y * bvel.y).sqrt();
                    let no_close = target
                        .as_ref()
                        .map(|((p, _), _)| distance(origin, *p) > 1200.)
                        .unwrap_or(true);
                    // v6.29 真值: 冲刺 260 → 原来 320 门槛永远不满足 (实机 fragboost 0 次)
                    // v7.9 重力星(gravity star)加速: impulse_force 3000 / explosionradius 160 (真实武器值)
                    //   丢到脚下, 爆开那一瞬间的推力把人推出去 = 捏雷加速的另一种
                    if oname == "mp_weapon_grenade_gravity"
                        && bsp > 150.
                        && player.m_iHealth > 60
                        && no_close
                        && now_ab >= local_data.frag_boost_next
                    {
                        let yaw = bvel.y.atan2(bvel.x).to_degrees();
                        let aim = Vector3::new(42.0, yaw, 0.0); // 往脚下丢 (42° 俯角)
                        cmd.world_view_angles = aim;
                        cmd.buttons |= Action::OffHand0 as u32;
                        local_data.grenade_aim = aim;
                        local_data.grenade_hold_until = now_ab + 0.40; // toss_time 0.35
                        local_data.ordnance_next = now_ab + 3.0;
                        local_data.frag_boost_next = now_ab + 7.0;
                        did = true;
                        log::info!("TF2BOT v7.9 gravstar boost: spd={:.0} hp={}", bsp, player.m_iHealth);
                    }
                    if oname == "mp_weapon_frag_grenade"
                        && bsp > 200.
                        && player.m_iHealth > 60
                        && no_close
                        && now_ab >= local_data.frag_boost_next
                    {
                        let yaw = bvel.y.atan2(bvel.x).to_degrees();
                        let aim = Vector3::new(24.0, yaw, 0.0); // 正值 = 往下看 → 丢到身前地面
                        cmd.world_view_angles = aim;
                        cmd.buttons |= Action::OffHand0 as u32;
                        local_data.grenade_aim = aim;
                        local_data.grenade_hold_until = now_ab + 0.85;
                        local_data.ordnance_next = now_ab + 4.0;
                        local_data.frag_boost_next = now_ab + 8.0;
                        did = true;
                        log::info!(
                            "TF2BOT v6.9 fragboost: spd={:.0} hp={} yaw={:.0}",
                            bsp,
                            player.m_iHealth,
                            yaw
                        );
                    }
                }
                if let Some(((tpos, tplayer), true)) = &mut target {
                    let tp = *tpos;
                    let mut tvv = Vector3::ZERO;
                    let tvel = get_velocity_vector(helper, *tplayer, &mut tvv);
                    // 面前 140u 脱手路径探测 (有墙/门框 -> 绝不丢, 防炸自己脚下)
                    let dx = tp.x - origin.x;
                    let dy = tp.y - origin.y;
                    let hl = (dx * dx + dy * dy).sqrt().max(1.);
                    let probe = Vector3::new(
                        origin.x + dx / hl * 140.,
                        origin.y + dy / hl * 140.,
                        origin.z + 28.,
                    );
                    let (cf, _) = view_rate(helper, origin, probe, player, false);
                    let clearance = cf * 140.;
                    // v7.5 真值破片雷: V0=1100 / fuse=3.25 / g=750 / pitch+8° / 继承自身速度
                    if oname == "mp_weapon_frag_grenade" && clearance >= 140. {
                        let eye = origin + Vector3::new(0., 0., 64.);
                        let mut ovv = Vector3::ZERO;
                        let own_v = get_velocity_vector(helper, player, &mut ovv);
                        let up = eye + Vector3::new(0., 0., 620.);
                        let (ucf, _) = view_rate(helper, eye, up, player, false);
                        if let Some(sol) = super::v75_apply::solve_frag_airburst(
                            eye,
                            tp + Vector3::new(0., 0., 40.),
                            tvel,
                            own_v,
                            ucf * 620.,
                        ) {
                            let aim = Vector3::new(sol.pitch_deg, sol.yaw_deg, 0.);
                            cmd.world_view_angles = aim;
                            cmd.buttons |= Action::OffHand0 as u32;
                            local_data.grenade_aim = aim;
                            local_data.grenade_hold_until = now_ab + sol.cook_s;
                            local_data.ordnance_next = now_ab + sol.cook_s + 1.6;
                            did = true;
                            log::info!(
                                "TF2BOT v7.5 frag_airburst: t={:.2} cook={:.2} pitch={:.1} yaw={:.1}",
                                sol.t_fly,
                                sol.cook_s,
                                sol.pitch_deg,
                                sol.yaw_deg
                            );
                        }
                    }
                    if !did && let Some((yaw, pitch, cook)) = solve_grenade_ballistics(
                        origin,
                        tp,
                        tvel,
                        clearance,
                        oname == "mp_weapon_frag_grenade",
                    ) {
                        let aim = Vector3::new(pitch, yaw, 0.);
                        cmd.world_view_angles = aim;
                        cmd.buttons |= Action::OffHand0 as u32;
                        local_data.grenade_aim = aim;
                        local_data.grenade_hold_until =
                            if cook > 0.25 { now_ab + cook } else { 0. };
                        local_data.ordnance_next = now_ab + 3.2 + cook;
                        did = true;
                    }
                }
                if !did {
                    local_data.ordnance_next = now_ab + 0.6; // 这拍不满足条件, 0.6s 后重算
                }
            }
        }
        // v4.6 温雷: 引信倒数期间保持按住 (松手才脱手)
        if local_data.grenade_hold_until > helper.globals.curTime {
            cmd.buttons |= Action::OffHand0 as u32;
            cmd.world_view_angles = local_data.grenade_aim;
            local_data.ordnance_next = local_data.grenade_hold_until + 0.6;
        }
    }

    // v3: 按当前主武器决定打法个性 (文档 12: 挂塔DMR / A盾喷火 / 激素闪击 / 大电笔 / 玉面手雷王)
    if is_timedout(local_data.weapon_check, helper, 0.5) {
        local_data.weapon_class = 0;
        if let Some(name) = lookup_ent(player.m_inventory.activeWeapon, helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        {
            local_data.weapon_class = classify_weapon(&name);
            // v6.3: 弹道武器初速 (u/s); 0 = 即时命中
            local_data.v63_proj_speed = super::v63_apply::projectile_speed_of(&name);
            // v7.3: 武器射速/开火模式 (半自动点射节拍 / 连射满占空)
            let (fmode, frps) = super::v73_apply::fire_spec(&name);
            local_data.v73_fire_mode = fmode;
            local_data.v73_fire_rps = frps * super::v78_apply::rps_mult(); // v7.8 射速 +两档
            // v7.13 压枪钳位: 按武器脚本 viewkick+弹簧 算稳态后坐 (真值)
            let (pcx, pcy) = super::v713_apply::punch_clamp(&name, local_data.v73_fire_rps);
            local_data.v713_pc_x = pcx;
            local_data.v713_pc_y = pcy;
            // v7.13 判活串 (0.5s 限频): 武器 + 真值钳位 + 拟人压枪参数
            log::info!(
                "TF2BOT v7.13 recoil: w={} clamp=({:.2},{:.2}) gain={:.2} lag={:.2} dead={:.2} jit={:.2}",
                name, pcx, pcy,
                super::v713_apply::COMP_GAIN, super::v713_apply::COMP_LAG_S,
                super::v713_apply::COMP_DEADZONE, super::v713_apply::COMP_JITTER
            );
        }
        local_data.weapon_check = helper.globals.curTime;
    }

    if let Some(((target, target_player), should_shoot)) = target {
        if let Some(target) = shared_data
            .reserved_targets
            .get_mut(get_player_index(target_player))
        {
            // a last shot target system would be a lot better imo or even preferred target
            *target = (time(helper), get_player_index(player) as u32);
        }

        let active_weapon = lookup_ent(player.m_inventory.activeWeapon, helper.sv_funcs)
            .and_then::<&CWeaponX, _>(|weapon| weapon.dynamic_cast());

        // 0x2c is the offset to weather the weapon can charge or not
        let (should_charge, charge_weapon) = active_weapon
            .map(|weapon| (weapon, weapon.m_lastChargeFrac != 0.))
            .map::<(&CBaseEntity, bool), _>(|x| (x.0, x.1))
            .map(|(weapon, is_charge)| unsafe {
                let charge = (helper.sv_funcs.get_weapon_charge_fraction)(weapon);
                (
                    is_charge
                        && charge < 1.
                        && !(charge == 0. && helper.globals.frameCount / 2 % 4 != 0),
                    is_charge,
                )
            })
            .unwrap_or_default();

        // v7.3 射速按武器上限: 删掉 `frameCount/2%4` 的 3/4 占空比 (连射武器因此不连射)
        //   也删掉 `is_timedout(last_shot, 0.8)` 的锁火 (目标视线一断就 0.8s 不开枪)
        //   真正的节拍由下面 human_aim 之后的 v73_apply::fire_gate 决定 (半自动点射)
        cmd.buttons |= if should_shoot && (!charge_weapon || should_charge) {
            Action::Zoom as u32 | Action::Attack as u32
        } else {
            0
        };
        if !should_shoot {
            local_data.last_shot = helper.globals.curTime;
        }

        let target =
            if let Some(titan) = unsafe { (helper.sv_funcs.get_pet_titan)(player).as_ref() } {
                let titan_pos = unsafe { *titan.get_origin(v) };

                let (dis, ent) = view_rate(helper, titan_pos, origin, player, true);
                if dis >= 1.0 || ent == std::ptr::from_ref(titan) {
                    if (origin.x - titan_pos.x).powi(2) + (origin.y - titan_pos.y).powi(2) < 81000.
                        && (helper.globals.frameCount / 2 % 4 != 0)
                    {
                        cmd.world_view_angles = look_at(origin, titan_pos);
                        cmd.buttons |= Action::Use as u32;
                    }
                    titan_pos
                } else {
                    target
                }
            } else {
                target
            };

        let enemy_is_titan =
            unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&mut CBaseEntity>(target_player)) };

        if should_shoot {
            local_data.seen_time = helper.globals.curTime;
            local_data.seen_pos = target;
        }

        // v5.7: 目标快照 (v57_apply 的捏雷/滑铲跳要用; 本层只写不读, 不改任何行为)
        local_data.v57_tgt = target;
        local_data.v57_tgt_valid = true;
        local_data.v57_tgt_is_titan = enemy_is_titan;
        local_data.v57_tgt_visible = should_shoot;

        // ---- v4.6 铁驭反泰坦: 绕视线死角 / 偷一枪换位 / 屋顶垂射 / 骑乘偷电池 / 紧急撤离 ----
        if !is_titan && enemy_is_titan {
            let mut tv2 = Vector3::ZERO;
            let tview = unsafe { *(helper.sv_funcs.view_angles)(target_player, &mut tv2) };
            let fy = tview.y.to_radians();
            let titan_fwd = Vector3::new(fy.cos(), fy.sin(), 0.);
            let hp_ratio = (player.m_iHealth as f32 / 100.).clamp(0., 1.);
            let mut titan_busy = false;
            let mut ally_tanking = false; // v5.2: 队友泰坦顶在前面 → 放心输出窗口
            let my_titan_dist = distance(origin, target);
            for i in 0..32i32 {
                if let Some(fp) = unsafe { (helper.sv_funcs.get_player_by_index)(i + 1).as_mut() } {
                    if fp.m_iTeamNum == team
                        && !std::ptr::eq(fp as *const CPlayer, player as *const CPlayer)
                    {
                        let mut fv = Vector3::ZERO;
                        let fpos = unsafe { *fp.get_origin(&mut fv) };
                        let fd = distance(fpos, target);
                        if fd < 700. {
                            titan_busy = true;
                        }
                        if fd < 800.
                            && fd <= my_titan_dist + 150.
                            && unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(fp)) }
                        {
                            ally_tanking = true;
                        }
                    }
                }
            }
            // v5.2: 泰坦能不能看见我 (眼 36u → 泰坦眼 50u 射线)
            let (titan_los_frac, _) = view_rate(
                helper,
                origin + Vector3::new(0., 0., 36.),
                target + Vector3::new(0., 0., 50.),
                player as *mut CPlayer,
                true,
            );
            let titan_has_los = titan_los_frac >= 0.93;
            let high_ground = (origin.z - target.z) >= 180. && at_open_window(helper, player, origin);
            let side_sign = if local_data.strafe_dir >= 0. { 1. } else { -1. };
            let out = eval_pilot_anti_titan(
                origin,
                target,
                titan_fwd,
                hp_ratio,
                titan_busy,
                high_ground,
                side_sign,
                helper.globals.curTime,
                &mut local_data.poke_next,
                ally_tanking,
                titan_has_los,
            );
            // 世界方向: u = 离泰坦方向 (out.fwd > 0 = 后退), p = 垂直
            let dxo = origin.x - target.x;
            let dyo = origin.y - target.y;
            let hl = (dxo * dxo + dyo * dyo).sqrt().max(1.);
            let ux = dxo / hl;
            let uy = dyo / hl;
            let (px, py) = (-uy, ux);
            let mut wx = out.fwd * ux + out.side * px;
            let mut wy = out.fwd * uy + out.side * py;
            // v5.2 state 1 走位: 建筑掩体优先(断它视线) → 没有掩体就直接钻泰坦死角(正后方 260u)
            if out.state == 1 {
                let blind_pt = target
                    - Vector3::new(titan_fwd.x * 260., titan_fwd.y * 260., 0.);
                let goal = pick_best_cover(helper, player, origin, target, true).unwrap_or(blind_pt);
                let mut gx = goal.x - origin.x;
                let mut gy = goal.y - origin.y;
                let gl = (gx * gx + gy * gy).sqrt().max(1.);
                gx /= gl;
                gy /= gl;
                wx = gx;
                wy = gy;
            }
            // 世界 → cmd.move_(视角本地): v5.2 修正 —— 旧版把世界向量直接塞 move_(坐标混用, 进退是反的)
            let (fxc, fys) = if should_shoot {
                let ax = target.x - origin.x;
                let ay = target.y - origin.y;
                let al = (ax * ax + ay * ay).sqrt().max(1.);
                (ax / al, ay / al)
            } else {
                let r = helper.angles.y.to_radians();
                (r.cos(), r.sin())
            };
            let local_x = wx * fxc + wy * fys;
            let local_y = wx * fys - wy * fxc;
            cmd.move_ = Vector3::new(local_x, local_y, 0.);
            cmd.buttons &= !(Action::Forward as u32
                | Action::Back as u32
                | Action::Walk as u32
                | Action::Speed as u32);
            if local_x > 0.2 {
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
            } else if local_x < -0.2 {
                cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
            }
            if !out.allow_fire {
                cmd.buttons &= !(Action::Attack as u32);
            }
            local_data.anti_state = out.state;
            // 需要机动脱离/进场: 交激素/隐身
            if out.want_mob && helper.globals.curTime >= local_data.ability_next {
                let ab_name = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
                    .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
                    .unwrap_or_default()
                    .to_string();
                if matches!(
                    ab_name.as_str(),
                    "mp_ability_heal" | "mp_ability_cloak" | "mp_ability_shifter" | "mp_ability_holopilot"
                ) {
                    cmd.buttons |= Action::OffHand1 as u32;
                    local_data.ability_next = helper.globals.curTime + 1.2;
                }
            }
        }

        // Never chase a visible pilot or objective deeper into geometry that
        // the Titan hull cannot occupy. The Titan may still shoot from outside
        // and hold its position, but it will not drive into a small room.
        if is_titan && helper.globals.curTime >= local_data.next_titan_target_check {
            local_data.next_titan_target_check =
                helper.globals.curTime + TITAN_TARGET_CHECK_SECONDS;
            let target_ok = local_data
                .nav_query
                .as_mut()
                .map(|nav| {
                    nav.nearest_point(target, &TITAN_TARGET_SNAP_EXTENTS)
                        .map(|point| distance(point, target) <= TITAN_TARGET_MAX_SNAP)
                        .unwrap_or(false)
                })
                .unwrap_or(true);
            local_data.titan_target_ok = target_ok;
            if !target_ok {
                nav_metrics::bump(&nav_metrics::NAV_TITAN_UNREACHABLE);
                nav_metrics::log_nav_event(
                    2,
                    "titan_unreachable",
                    local_data.edict,
                    origin,
                    target,
                    None,
                    0.,
                    0,
                );
            }
        }

        // v6.3 卡点2 清理 (参考包 bp_ort_v6.3_final_handoff README 第一节):
        //   原来这里 `if is_titan && !local_data.titan_target_ok { cmd.move_ = Vector3::ZERO }`
        //   现在删除 —— 目标进小房间/跳高时不再清零走位。
        //   注: 泰坦在 basic_combat 开头就 return titan_combat (本文件下面这些泰坦分支是死代码),
        //   真正生效的等价逻辑在 titan_combat.rs `if !local_data.titan_target_ok` 块:
        //   v4.5.2「门外 380~650u 横移 + 朝门口压制」, 本来就不清零, 与 v6.3 口径一致。

        // v6.3 卡点1 微改: 射程带内不再停脚 (原来 else 分支 cmd.move_ = ZERO)
        // Titan range control: brawlers close the gap, long-range chassis
        // hold their preferred distance and backpedal when a target gets too
        // close. Pilots keep the original straightforward push behavior.
        if is_titan && should_shoot && local_data.titan_target_ok {
            let desired_range = titan_engagement_range(own_titan_class, enemy_is_titan);
            let target_distance = distance(origin, target);
            if target_distance > desired_range + 90. {
                cmd.move_ = Vector3::new(1., 0., 0.);
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                cmd.buttons &= !(Action::Back as u32 | Action::Walk as u32);
            } else if target_distance < desired_range - 90. {
                cmd.move_ = Vector3::new(-1., 0., 0.);
                cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
                cmd.buttons &= !(Action::Forward as u32 | Action::Walk as u32);
            } else {
                // v6.3: 射程带内保持横移压迫 (不再 ZERO 站桩); 显式停脚只走 BodyIntent.explicit_stop 四个特例
                cmd.move_ = Vector3::new(
                    0.,
                    if local_data.titan_move_dir >= 0. { 0.85 } else { -0.85 },
                    0.,
                );
                cmd.buttons &=
                    !(Action::Forward as u32 | Action::Back as u32 | Action::Walk as u32);
            }
        }

        if should_shoot || sim_type == 5 || sim_type == 4 {
            // v2 拟人化瞄准管线: 反应延迟 + 低频手抖 + 二阶弹簧阻尼 + 角速度上限
            let mut sv = Vector3::ZERO;
            let t_spd = get_velocity_length(helper, target_player, &mut sv);
            local_data.v63_tgt_vel = sv; // v6.3: 弹道提前量 / 抛物线雷提前量用
            // v7.11 预瞄增强: 记住最后见过的敌人 (胸口 36u 高 + 速度), 丢视野后提前摆准星
            local_data.v711_last_seen_pos = Vector3::new(target.x, target.y, target.z + 36.0);
            local_data.v711_last_seen_vel = sv;
            local_data.v711_last_seen_t = helper.globals.curTime;
            let t_air = unsafe {
                (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(target_player)) == 0
            };
            let (aim_angles, can_fire) = human_aim(
                local_data,
                helper,
                origin,
                target,
                get_player_index(target_player),
                t_spd,
                is_titan,
                t_air,
            );

            // v7.3 压枪: 减掉武器后坐力 (punch) → 泼水时子弹仍落在准星上
            // v7.3 压枪: 减掉武器后坐力 (punch); v7.13 钳位走武器脚本真值 + 拟人化
            let (raw_pcx, raw_pcy) = super::v73_apply::punch_compensation(
                player,
                local_data.v713_pc_x,
                local_data.v713_pc_y,
            );
            // v7.13 拟人压枪: 只压 72% + 80ms 反应滞后 + 0.25° 死区 + ±12% 力度抖动
            //   (不完美抵消 = 不像挂; 只有 wingman/霰弹/狙击 这种大后坐才会看到明显"拉枪")
            let now_rc = helper.globals.curTime;
            let dt_rc = (now_rc - local_data.v713_punch_t).clamp(0.001, 0.05);
            local_data.v713_punch_t = now_rc;
            let jx = super::v713_apply::jitter01(now_rc, 1.7) * super::v713_apply::COMP_JITTER;
            let jy = super::v713_apply::jitter01(now_rc, 5.3) * super::v713_apply::COMP_JITTER;
            let pcx = super::v713_apply::comp_step(&mut local_data.v713_punch_lx, raw_pcx, dt_rc, jx);
            let pcy = super::v713_apply::comp_step(&mut local_data.v713_punch_ly, raw_pcy, dt_rc, jy);
            // v7.6 压枪按距离: 越近补得越全 (1.0), 远处 0.82 (拟人)
            let pg76 = super::v76_apply::punch_gain_by_dist(distance3(origin, target));
            let pcx = pcx * pg76;
            let pcy = pcy * pg76;
            cmd.world_view_angles.x = (aim_angles.x - pcx).clamp(-89., 89.);
            cmd.world_view_angles.y = aim_angles.y - pcy;
            cmd.world_view_angles.z = 0.;

            // 开火纪律: 准星压进锥角之前不扣扳机 + v7.3 节拍门 (半自动点射 / 连射满占空)
            let v77_fire_boost = super::v77_apply::hit_boost_active(local_data, helper.globals.curTime);
            let allow = can_fire
                && (local_data.v73_fire_mode == super::v73_apply::FM_CHARGE
                    || super::v73_apply::fire_gate(
                        local_data,
                        helper.globals.curTime,
                        local_data.v73_zone
                            || super::v76_apply::is_spray_dist(local_data.v73_dist)
                            || v77_fire_boost,
                    ));
            if !allow {
                cmd.buttons &= !(Action::Attack as u32);
            } else if local_data.v73_fire_mode != super::v73_apply::FM_CHARGE {
                cmd.buttons |= Action::Attack as u32;
                local_data.v73_spray_t = helper.globals.curTime;
                if helper.globals.curTime >= local_data.v73_log_next {
                    local_data.v73_log_next = helper.globals.curTime + 1.0;
                    log::info!(
                        "TF2BOT v7.3 fire: mode={} rps={:.1} zone={} off={:.1} dist={:.0} punch=({:.2},{:.2})",
                        local_data.v73_fire_mode,
                        local_data.v73_fire_rps,
                        local_data.v73_zone as u8,
                        local_data.v73_aim_off,
                        local_data.v73_dist,
                        pcx,
                        pcy
                    );
                }
            }
            // v7.11 隔烟盲打: 烟雾挡住时朝"最后看到的位置"压枪, 50% 占空比 (像真人扫射压制)
            if smoke_blind {
                let a = look_at(origin + Vector3::new(0., 0., 45.), local_data.seen_pos + Vector3::new(0., 0., 40.));
                cmd.world_view_angles.x = a.x;
                cmd.world_view_angles.y = a.y;
                if (helper.globals.frameCount / 6) % 2 == 0 {
                    cmd.buttons |= Action::Attack as u32;
                }
            }
        } else {
            local_data.spread_offset = local_data.spread.len();
            local_data.aim_target_idx = usize::MAX;
        }

        // v3 温雷: 敌人刚脱离视野 0.8s 内, 朝他消失的位置盲扔一发 (防蹲点/掩体后)
        if !should_shoot && !is_titan && local_data.seen_time > 0. {
            let now = helper.globals.curTime;
            if now - local_data.seen_time < 0.8 && now >= local_data.ordnance_next {
                let d = distance3(origin, local_data.seen_pos);
                if d > 600. && d < 1500. {
                    cmd.buttons |= Action::OffHand0 as u32;
                    local_data.ordnance_next = now + 1.6;
                }
            }
            // v3 脉冲刃/声呐侦察: 长时间没看见人, 把 sonar 雷扔出去开图
            if now - local_data.seen_time > 5.0 && now >= local_data.sonar_next {
                if let Some(name) =
                    lookup_ent(player.m_inventory.offhandWeapons[0], helper.sv_funcs)
                        .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
                {
                    if name == "mp_weapon_grenade_sonar" {
                        cmd.buttons |= Action::OffHand0 as u32;
                        local_data.sonar_next = now + 15.0;
                    }
                }
            }
        }

        let melee_range = if is_titan { 300. } else { 170. };
        let vertical_range = if is_titan { 200. } else { 50. };
        if distance(origin, target) < melee_range && (origin.z - target.z).abs() < vertical_range {
            cmd.buttons |= Action::Melee as u32;
        };

        if is_titan && should_shoot && is_timedout(local_data.last_dodge, helper, 1.2)
        {
            cmd.buttons |= Action::Dodge as u32;
            local_data.last_dodge = time(helper);
        }

        match (enemy_is_titan, is_titan) {
            (true, true) => cmd.weaponselect = 0, // switch to default,
            (true, false) => cmd.weaponselect = 1,
            (false, true) => cmd.weaponselect = 0, // switch to default,
            (false, false) => cmd.weaponselect = 0, // switch to default,
        }

        if is_titan && should_shoot {
            local_data.titan = own_titan_class;

            if let TC::Northstar = local_data.titan {
                if !should_charge {
                    // horrible!!!
                    cmd.buttons &= !(Action::Attack as u32);
                    cmd.buttons |=
                        Action::Attack as u32 * (helper.globals.frameCount % 8 >= 4) as u32;
                    cmd.buttons |= Action::Zoom as u32;
                } else {
                    cmd.buttons |= Action::Zoom as u32;
                    cmd.buttons &= !(Action::Attack as u32);
                }
            }

            cmd.buttons |= match (local_data.counter, local_data.titan) {
                (_, TC::Scorch) if distance(origin, target) <= 200. => Action::OffHand0 as u32,
                (0..60, TC::Scorch) => 0,
                (60..120, TC::Ronin | TC::Ion) => 0,
                (120..180, TC::Legion) => 0,
                (0..60, _) => Action::OffHand0 as u32,
                (60..120, _) => Action::OffHand1 as u32,
                (120..180, _) => Action::OffHand2 as u32,
                (180..240, _) => Action::OffHand3 as u32,
                (240..300, _) if should_shoot => {
                    local_data.counter = 0;
                    Action::OffHand4 as u32 // core
                }
                (240.., _) => {
                    local_data.counter = 0;
                    0
                }
            };
            local_data.counter += 1;
        }
    } else {
        cmd.buttons |= Action::Reload as u32;

        cmd.world_view_angles.x = 0.;
        // v5.7: 本 tick 无目标 → 清快照
        local_data.v57_tgt_valid = false;
        local_data.v57_tgt_visible = false;
    }

    let actions = [
        Action::OffHand0,   // 手雷
        // Action::OffHand1 不算: 战术技能(钩爪/激素/隐身)按住时**必须还能开枪**
        //   v7.4 钩爪拉拽全程按住战术键 → 原来这条规则把开火吃掉 = "看见人不开枪"
        Action::OffHand2,
        Action::OffHand3,
        Action::OffHand4,
        Action::OffhandQuick,
    ];
    if actions
        .into_iter()
        .map(|action| action as u32)
        .any(|action| cmd.buttons & action != 0)
        && !is_titan
    {
        cmd.buttons &= !(Action::Attack as u32);
    }

    if is_timedout(local_data.next_check, helper, 10f32)
        && get_net_var(player, c"goalState", 124, helper.sv_funcs) == Some(2)
    {
        log::info!("bot calling titan down");

        let sqvm = SQVM_SERVER
            .get(unsafe { EngineToken::new_unchecked() })
            .borrow();
        if let Some(sqvm) = sqvm.as_ref() {
            call_sq_function::<(), _>(
                *sqvm,
                SQFUNCTIONS.server.wait(),
                "CodeCallback_ClientCommand",
                (
                    unsafe { UnsafeHandle::new(&*player) },
                    ["ClientCommand_RequestTitan".to_owned()],
                ),
            )
            .unwrap_or_default();
        }

        local_data.next_check = helper.globals.curTime;
    }

    // v4.15 (包 v4.5): 反发呆看门狗 —— 速度 <95u/s 或 move_≈0 持续 0.9s → 强推 + 起跳 + 重算路径
    engage_watchdog(&mut cmd, local_data, helper, player, sim_type);

    // v5.1.1 听枪声辨位 (拟人化): 没有可见目标时, 延迟过后照「缓入缓出」曲线朝枪声瞥一眼。
    // 绝对角 = 起转角 + 跨度*ease(u) → 不逐帧累加、不追枪声位置 ⇒ 既不像锁头也不抽帧。
    if !sound_target_visible {
        let now_s = helper.globals.curTime;
        let t0 = local_data.sound_start + local_data.sound_delay;
        if now_s >= t0 && now_s < local_data.sound_until {
            let u = ((now_s - t0) / local_data.sound_dur.max(0.05)).clamp(0.0, 1.0);
            let e = u * u * (3.0 - 2.0 * u);
            cmd.world_view_angles.x =
                (local_data.sound_pitch0 + local_data.sound_span_pitch * e).clamp(-89.0, 89.0);
            cmd.world_view_angles.y =
                wrap_yaw_delta(local_data.sound_yaw0 + local_data.sound_span_yaw * e);
            cmd.world_view_angles.z = 0.;
        }
    }

    cmd.camera_angles = cmd.world_view_angles;

    cmd
}

/// v4.15: 全局反发呆 / 强制主动冲交战看门狗 (刻意架枪/占点/A-Wall 期间不触发)
pub(super) fn engage_watchdog(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    sim_type: i32,
) {
    let now = helper.globals.curTime;
    // 4/5 = 只开火站位; 10 = 占点架点; A-Wall 展开
    if matches!(sim_type, 4 | 5 | 10) || now < local_data.awall_until {
        local_data.idle_since = 0.0;
        return;
    }

    let mut vv = Vector3::ZERO;
    let vel = get_velocity_vector(helper, player, &mut vv);
    let speed = (vel.x * vel.x + vel.y * vel.y).sqrt();

    if now < local_data.unstick_until {
        cmd.move_ = Vector3::new(1., local_data.unstick_side * 0.55, 0.);
        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32 | Action::Jump as u32;
        return;
    }

    let mag = cmd.move_.x * cmd.move_.x + cmd.move_.y * cmd.move_.y;
    if speed < 95. || mag < 0.08 {
        if local_data.idle_since <= 0. {
            local_data.idle_since = now;
        }
        if now - local_data.idle_since >= 0.9 {
            local_data.unstick_side = if thread_rng().gen_bool(0.5) { 1. } else { -1. };
            local_data.unstick_until = now + 0.85;
            local_data.idle_since = 0.;
            local_data.should_recalculate_path = true;
            cmd.move_ = Vector3::new(1., local_data.unstick_side * 0.55, 0.);
            cmd.buttons |= Action::Forward as u32 | Action::Speed as u32 | Action::Jump as u32;
        }
    } else {
        local_data.idle_since = 0.;
    }
}

/// v4.15 (包 v4.5/.5/.6): 铁驭「钻房间 / 绕柱 / 门框探头 / 窗口偷枪」微状态机
/// 返回 true = 已接管本 tick 移动 (cmd.move_ 已写好)
fn pilot_cover_tick(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    origin: Vector3,
    target_pos: Vector3,
    enemy_is_titan: bool,
    engage_dist: f32,
) -> bool {
    let now = helper.globals.curTime;
    let hp_ratio = (player.m_iHealth as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
    // v7.8: 残血(<50%)才找掩体; 满血直接硬刚 (原: 遇泰坦 850u 内就缩)
    let need_escape = (hp_ratio < 0.45 || (enemy_is_titan && engage_dist < 850.))
        && hp_ratio < super::v78_apply::cover_hp_threshold();
    let mut rng = thread_rng();

    // ---- v4.5.6 窗口偷枪: 胸口有窗台 + 眼高通透 + 头顶有顶 ----
    if !need_escape && local_data.cover_mode == 0 {
        if now >= local_data.window_until {
            local_data.window_until = now + 0.12;
            if at_open_window(helper, player, origin) {
                if local_data.window_enter <= 0. {
                    local_data.window_enter = now;
                    local_data.window_hp = hp_ratio;
                    local_data.window_phase = 0;
                    local_data.cover_peek_next = now + 0.38 + rng.gen_range(0. .. 1.) * 0.27;
                }
            } else {
                local_data.window_enter = 0.;
                local_data.window_phase = 0;
            }
        }
        if local_data.window_enter > 0. {
            let took_hit = local_data.window_hp - hp_ratio > 0.14;
            local_data.window_hp = hp_ratio;
            if took_hit || hp_ratio < 0.40 || now - local_data.window_enter >= 4.0 {
                // 挨枪 / 残血 / 同一窗口蹲满 4s → 换窗 (交给掩体逻辑拉走)
                local_data.window_enter = 0.;
                local_data.cover_mode = 1;
                local_data.cover_until = now + 1.6;
                local_data.cover_next = 0.;
            } else {
                if now >= local_data.cover_peek_next {
                    local_data.window_phase = if local_data.window_phase == 0 { 1 } else { 0 };
                    local_data.cover_peek_next = now
                        + if local_data.window_phase == 0 {
                            0.38 + rng.gen_range(0. .. 1.) * 0.27
                        } else {
                            0.65 + rng.gen_range(0. .. 1.) * 0.40
                        };
                }
                if local_data.window_phase == 0 {
                    cmd.move_ = Vector3::new(0., 0.18, 0.);
                } else {
                    cmd.move_ = Vector3::ZERO;
                    cmd.buttons |= Action::Duck as u32;
                }
                return true;
            }
        }
    }

    // ---- 掩体 / 绕柱状态机 ----
    // 0 压上(不接管) / 1 缩掩体 / 2 绕柱 / 3 门框探头
    if need_escape {
        if now >= local_data.cover_next {
            local_data.cover_next = now + 0.35;
            match pick_best_cover(helper, player, origin, target_pos, enemy_is_titan) {
                Some(best) => {
                    local_data.cover_pos = best;
                    local_data.cover_mode = if enemy_is_titan && engage_dist < 520. { 2 } else { 1 };
                }
                None => local_data.cover_mode = 0,
            }
            local_data.cover_until = now + 1.4;
        }
    } else if local_data.cover_mode != 0 {
        if hp_ratio >= 0.60 && local_data.cover_mode == 1 && now >= local_data.cover_until {
            local_data.cover_mode = 3; // 回血好了: 掩体边缘探头拉扯
            local_data.cover_until = now + 2.4;
            local_data.cover_peek_fire = true;
            local_data.cover_peek_next = now + 0.48;
        } else if now >= local_data.cover_until {
            local_data.cover_mode = 0;
        }
    }

    match local_data.cover_mode {
        1 | 2 => {
            let to_cover = local_data.cover_pos - origin;
            let d = (to_cover.x * to_cover.x + to_cover.y * to_cover.y).sqrt();
            if d < 60. {
                // 到位: 贴掩体/绕柱横移保持难打
                cmd.move_ = Vector3::new(0., local_data.cover_orbit.clamp(-1., 1.), 0.);
                cmd.buttons &= !(Action::Forward as u32 | Action::Back as u32);
                return true;
            }
            let (fwd, side) = local_dir(origin, target_pos, to_cover);
            if local_data.cover_mode == 1 && hp_ratio < 0.40 && now >= local_data.cover_next {
                cmd.buttons |= Action::Duck as u32; // 滑铲缩进
            }
            cmd.move_ = Vector3::new(fwd, side, 0.);
            if fwd > 0.2 {
                cmd.buttons |= Action::Forward as u32;
                cmd.buttons &= !(Action::Back as u32);
            } else if fwd < -0.2 {
                cmd.buttons |= Action::Back as u32;
                cmd.buttons &= !(Action::Forward as u32);
            }
            local_data.should_recalculate_path = true;
            true
        }
        3 => {
            // 门框探头: 探出开火 0.48s → 缩回 0.68s
            if now >= local_data.cover_peek_next {
                local_data.cover_peek_fire = !local_data.cover_peek_fire;
                local_data.cover_peek_next =
                    now + if local_data.cover_peek_fire { 0.48 } else { 0.68 };
                local_data.cover_orbit = -local_data.cover_orbit;
            }
            if local_data.cover_peek_fire {
                cmd.move_ = Vector3::new(0.20, local_data.cover_orbit * 0.90, 0.);
                cmd.buttons |= Action::Forward as u32;
            } else {
                cmd.move_ = Vector3::new(-0.30, -local_data.cover_orbit * 0.95, 0.);
                cmd.buttons |= Action::Back as u32;
            }
            true
        }
        _ => false,
    }
}

/// 世界方向 → 相对「朝目标的水平方向」的 (前, 右) 分量
fn local_dir(origin: Vector3, target: Vector3, dir: Vector3) -> (f32, f32) {
    let mut fx = target.x - origin.x;
    let mut fy = target.y - origin.y;
    let l = (fx * fx + fy * fy).sqrt();
    if l < 1. {
        return (1., 0.);
    }
    fx /= l;
    fy /= l;
    let (rx, ry) = (-fy, fx);
    let dl = (dir.x * dir.x + dir.y * dir.y).sqrt();
    if dl < 1. {
        return (0., 0.);
    }
    let (dx, dy) = (dir.x / dl, dir.y / dl);
    (
        (dx * fx + dy * fy).clamp(-1., 1.),
        (dx * rx + dy * ry).clamp(-1., 1.),
    )
}

/// v4.15: 8 方向掩体评分 (能断敌人视线 +45 / 头顶有顶 +24(对泰坦 +50) / 近柱 +22)
pub(super) fn pick_best_cover(
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    origin: Vector3,
    enemy_pos: Vector3,
    enemy_is_titan: bool,
) -> Option<Vector3> {
    let mut best_score = -9999.0f32;
    let mut best_pos: Option<Vector3> = None;
    let enemy_eye = enemy_pos + Vector3::new(0., 0., 50.);
    let p = player as *mut CPlayer;
    for i in 0..8 {
        let ang = i as f32 * std::f32::consts::FRAC_PI_4;
        let cand = origin + Vector3::new(ang.cos() * 190., ang.sin() * 190., 0.);
        let (walk, _) = view_rate(
            helper,
            origin + Vector3::new(0., 0., 36.),
            cand + Vector3::new(0., 0., 36.),
            p,
            true,
        );
        if walk < 0.90 {
            continue; // 这个方向走不过去
        }
        let (frac, _) = view_rate(helper, cand, enemy_eye, p, true);
        let blocked_from_enemy = frac < 0.93;
        let (roof, _) = view_rate(helper, cand, cand + Vector3::new(0., 0., 220.), p, true);
        let has_roof = roof < 0.90;
        let (pl, _) = view_rate(
            helper,
            cand,
            cand + Vector3::new(-ang.sin() * 110., ang.cos() * 110., 0.),
            p,
            true,
        );
        let (pr, _) = view_rate(
            helper,
            cand,
            cand + Vector3::new(ang.sin() * 110., -ang.cos() * 110., 0.),
            p,
            true,
        );
        let near_pillar = pl < 0.90 || pr < 0.90;

        let mut score = 0.0f32;
        if blocked_from_enemy {
            score += 45.0;
        }
        if has_roof {
            score += if enemy_is_titan { 50.0 } else { 24.0 };
        }
        if near_pillar {
            score += 22.0;
        }
        if score > best_score {
            best_score = score;
            best_pos = Some(cand);
        }
    }
    if best_score > 20. { best_pos } else { None }
}

/// v4.5.6: 开放窗口判定 —— 头顶有顶 + 胸口(36u)被窗台挡住 + 眼高(58u)通透
fn at_open_window(helper: &CUserCmdHelper, player: &mut CPlayer, origin: Vector3) -> bool {
    let p = player as *mut CPlayer;
    let (roof, _) = view_rate(helper, origin, origin + Vector3::new(0., 0., 240.), p, true);
    if roof >= 0.90 {
        return false;
    }
    let yaw = helper.angles.y.to_radians();
    let dir = Vector3::new(yaw.cos(), yaw.sin(), 0.);
    let chest_from = origin + Vector3::new(0., 0., 36.);
    let (chest, _) = view_rate(
        helper,
        chest_from,
        chest_from + Vector3::new(dir.x * 95., dir.y * 95., 0.),
        p,
        true,
    );
    let eye_from = origin + Vector3::new(0., 0., 58.);
    let (eye, _) = view_rate(
        helper,
        eye_from,
        eye_from + Vector3::new(dir.x * 220., dir.y * 220., 0.),
        p,
        true,
    );
    chest < 0.95 && eye >= 0.95
}

pub(super) fn titan_engagement_range(class: TC, target_is_titan: bool) -> f32 {
    let base = match class {
        TC::Scorch => 180.,
        TC::Ronin => 180.,
        TC::Northstar => 650.,
        TC::Tone => 500.,
        TC::Legion => 450.,
        TC::Ion => 420.,
        TC::Monarch => 430.,
    };
    if target_is_titan {
        base
    } else {
        (base * 0.65).max(150.)
    }
}

pub(super) fn find_closest_battery(
    pos: Vector3,
    helper: &CUserCmdHelper,
    local_data: &BotData,
) -> Option<Vector3> {
    let token = try_refresh_headhunter(helper);

    unsafe { &*HEADHUNTER_DATA.get(token).get() }
        .batteries
        .iter()
        .filter(|this| !is_target_blocked(local_data, **this, helper.globals.curTime))
        .map(|this| (*this, distance(pos, *this)))
        .reduce(|closer, other| if closer.1 < other.1 { closer } else { other })
        .map(|(pos, _)| pos)
}

pub(super) fn find_closest_hardpoint(
    pos: Vector3,
    helper: &CUserCmdHelper,
    local_data: &BotData,
) -> Vector3 {
    let token = try_refresh_headhunter(helper);

    unsafe { &*HEADHUNTER_DATA.get(token).get() }
        .hardpoints
        .iter()
        .filter(|this| !is_target_blocked(local_data, **this, helper.globals.curTime))
        .map(|this| (*this, distance3(pos, *this)))
        .reduce(|closer, other| if closer.1 < other.1 { closer } else { other })
        .map(|(pos, _)| pos)
        .unwrap_or_else(|| {
            log::warn!("no hardpoints found");
            Vector3::ZERO
        })
}

fn find_flag_for(
    team: i32,
    match_team: bool,
    player_index: u32,
    helper: &CUserCmdHelper,
) -> (Vector3, bool) {
    let token = try_refresh_ctf(helper);

    unsafe { &*CTF_DATA.get(token).get() }
        .flags
        .iter()
        .find(|(_, flag_team, _)| (*flag_team == team) == match_team)
        .copied()
        .map(|(pos, _, parent)| (pos, parent == player_index))
        .unwrap_or(Default::default())
}

fn find_base_for(team: i32, match_team: bool, helper: &CUserCmdHelper) -> Vector3 {
    let token = try_refresh_ctf(helper);

    unsafe { &*CTF_DATA.get(token).get() }
        .bases
        .iter()
        .find(|(_, flag_team)| (*flag_team == team) == match_team)
        .copied()
        .map(|(pos, _)| pos)
        .unwrap_or(Default::default())
}

fn try_refresh_headhunter(helper: &CUserCmdHelper) -> EngineToken {
    let token = unsafe { EngineToken::new_unchecked() };
    let data = unsafe { &mut *HEADHUNTER_DATA.get(token).get() };
    let mut v = Vector3::ZERO;

    if data.last_checked == helper.globals.frameCount {
        return token;
    }
    data.last_checked = helper.globals.frameCount;

    data.batteries.clear();
    data.hardpoints.clear(); // hmm

    data.batteries.extend(
        get_ents_by_class_name(c"item_titan_battery", helper.sv_funcs)
            .filter(|ent| unsafe { (helper.sv_funcs.get_parent)((*ent).cast_const()).is_null() })
            .map(|ent| unsafe {
                // the vtable is the almost the same so it's safe
                *ent.cast::<CPlayer>()
                    .as_ref()
                    .unwrap_unchecked()
                    .get_origin(&mut v)
            }),
    );
    data.hardpoints.extend(
        get_ents_by_class_name(c"info_hardpoint", helper.sv_funcs).map(|ent| unsafe {
            *ent.cast::<CPlayer>()
                .as_ref()
                .unwrap_unchecked()
                .get_origin(&mut v)
        }),
    );

    token
}

fn try_refresh_ctf(helper: &CUserCmdHelper) -> EngineToken {
    let token = unsafe { EngineToken::new_unchecked() };
    let data = unsafe { &mut *CTF_DATA.get(token).get() };
    let mut v = Vector3::ZERO;

    if data.last_checked == helper.globals.frameCount {
        return token;
    }
    data.last_checked = helper.globals.frameCount;

    data.bases.clear();
    data.flags.clear(); // hmm

    data.bases.extend(
        get_ents_by_class_name(c"info_spawnpoint_flag", helper.sv_funcs).map(|ent| unsafe {
            (
                *ent.as_ref().unwrap_unchecked().get_origin(&mut v),
                ent.as_ref().unwrap_unchecked().m_iTeamNum,
            )
        }),
    );
    data.flags.extend(
        get_ents_by_class_name(c"item_flag", helper.sv_funcs).map(|ent| unsafe {
            (
                *ent.as_ref().unwrap_unchecked().get_origin(&mut v),
                ent.as_ref().unwrap_unchecked().m_iTeamNum,
                (helper.sv_funcs.get_parent)(ent.cast_const())
                    .as_ref()
                    .and_then::<&CPlayer, _>(|parent| parent.dynamic_cast())
                    .map(|parent| get_player_index(parent) as u32)
                    .unwrap_or(u32::MAX),
            )
        }),
    );

    token
}

// fn generate_spread(dir: Vector3) -> Vec<Vector3> {
//     dbg!("wow");
//     let dir = normalize(dir);
//     (0..20i32)
//         .map(|i| i.saturating_sub(1) as f32)
//         .map(|i| dir * Vector3::new(i, i, 0.))
//         .map(|angle| Vector3::new(angle.x.clamp(-10., 10.), angle.y.clamp(-10., 10.), 0.))
//         .collect()
// }

#[allow(dead_code)]
fn generate_spread(dir: Vector3, buffer: &mut [Vector3]) {
    dbg!("wow");
    let dir = normalize(dir);
    let spread = (0..50)
        .map(|i| i as f32 / 25.)
        .map(|i| dir * Vector3::new(i, i, 0.))
        .map(|angle| Vector3::new(angle.x.clamp(-4., 4.), angle.y.clamp(-4., 4.), 0.));

    buffer
        .iter_mut()
        .zip(spread)
        .for_each(|(buffer, offset)| *buffer = offset);
}

// ---------------- v2 拟人化 (aim / combat movement / 飞天大草) ----------------

fn wrap_yaw_delta(mut d: f32) -> f32 {
    while d > 180. {
        d -= 360.;
    }
    while d < -180. {
        d += 360.;
    }
    d
}

/// 拟人化瞄准: 返回 (平滑后的视角, 是否允许扣扳机)
pub(super) fn human_aim(
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    origin: Vector3,
    target: Vector3,
    target_idx: usize,
    target_spd: f32,
    is_titan: bool,
    target_airborne: bool, // v4.7.1: 目标在空中 (高速空中跟踪惩罚)
) -> (Vector3, bool) {
    use std::sync::atomic::Ordering;

    let now = helper.globals.curTime;
    // v6.1 三档拟人预设 (参考包 sweaty_human_preset_v6.1; 默认 SweatyAce)
    // v6.2: SweatyAce 的铁驭瞄准数值被 HumanVeteranAimProfile 顶掉 (去挂感 / 靠预瞄与身法打强度)
    let p = super::v73_apply::pilot_preset(); // v7.3: 反应再提一档 (索敌 0.115~0.18s)
    let prof = super::v62_apply::aim_profile();
    let track_scale = p.pilot_track_deg_per_sec / 310.0; // Veteran = 1.0 (旧基线)
    let flick_scale = p.pilot_flick_deg_per_sec / 445.0;
    // v3.8: dt 上限压到 0.025 防弹簧发散(掉帧时 Euler 不稳定)
    let dt = if local_data.aim_last_time <= 0. {
        1. / 60.
    } else {
        (now - local_data.aim_last_time).clamp(0.001, 0.025)
    };
    local_data.aim_last_time = now;

    // v4.7.1 (参考包): 高速空中目标 (速度 > 450u/s 且在空中) → 跟踪增益打折 + 确认延迟加长
    let fast_air = target_airborne && target_spd > 450.;

    // v6.3 弹道提前量 (参考包 preaim_precision_and_sniper_v6.3):
    //   只有确实有飞行时间的枪 (v63_proj_speed > 0) 才把瞄准点前移, 其余照旧打目标点
    let mut aim_point = if is_titan {
        target
    } else {
        super::v63_apply::lead_aim_point(local_data, local_data.weapon_class, origin, target)
    };
    // v7.11 散弹 (EVA-8 / mastiff): 打点/预判/压枪都走散弹口径
    let scatter = !is_titan && super::v711_apply::is_scatter(local_data.weapon_class);
    // v7.4 预判跟枪 (即时命中枪): 按目标速度前推 0.06~0.13s (有预瞄才敢多推)
    // v7.6: 越近越敢预判 (前推时间 ×1.35 @250u → ×1.0 @1200u+)
    let v75_dist_lead = distance3(origin, target);
    let v76_dist = distance3(origin, target); // v7.10: 提前定义供各系数共用
    if !is_titan && local_data.v63_proj_speed <= 0.0 {
        let lt = (if local_data.v73_zone {
            0.13
        } else if local_data.v62_preaimed {
            0.10
        } else {
            0.06
        }) * super::v76_apply::lead_scale_by_dist(v75_dist_lead) // v7.6 越近越能预判对手位移
            * super::v711_apply::lead_time_mult(scatter); // v7.11 预判更敢给 (准星走在人前面)
        let tv = local_data.v63_tgt_vel;
        aim_point.x += tv.x * lt;
        aim_point.y += tv.y * lt;
        // v7.11 散弹垂直预判 ×0.25 (抬 z 只会飞过顶), 其它枪照旧 0.6
        aim_point.z += tv.z * lt * super::v711_apply::lead_z_scale(scatter);
    }
    // v7.7 受击爆发 (被打后 1.4s): 反应 ×0.55 / 噪声 ×0.50 / 锥角 ×1.35 / 跟枪 ×1.15 / 锁头
    let v77_hit = !is_titan && super::v77_apply::hit_boost_active(local_data, now);
    // v7.4 情绪窗: 马枪 / 运气好那一下抬到头部 56u
    let mut mood = if is_titan {
        super::v73_apply::AimMood::default()
    } else {
        // v7.7: 默认胸口 36u / 头 56u 打点窗 (受击爆发整段锁头)
        super::v77_apply::aim_mood_v77(now, local_data.edict as u32, v77_hit)
    };
    if !is_titan {
        // v7.10 真人感: 近距不许摆烂 (马枪窗 amp 封顶 1.15), 远距照旧
        mood.amp_scale = mood
            .amp_scale
            .min(super::v710_apply::mood_amp_cap(v76_dist));
    }
    // v7.12 真值打点: 每 0.5s (或换目标) 用 trace 实测目标命中盒 → 盒顶/盒底/头部 hit_group 区间
    //   (v7.11 及以前用的 36u/56u 是我瞎猜的, 没有任何游戏数据支撑 → 全部替换)
    if !is_titan {
        let need = local_data.v712_box_idx != target_idx as u32
            || now - local_data.v712_box_t >= super::v712_apply::MEASURE_EVERY_S;
        if need {
            let ent = unsafe { (helper.sv_funcs.get_player_by_index)(target_idx as i32 + 1) };
            let m = super::v712_apply::measure(helper, target, ent.cast::<rrplug::bindings::class_types::cbaseentity::CBaseEntity>());
            local_data.v712_box_top = m.top;
            local_data.v712_box_bot = m.bot;
            local_data.v712_head_top = m.head_top;
            local_data.v712_head_bot = m.head_bot;
            local_data.v712_grp_top = m.grp_top;
            local_data.v712_grp_body = m.grp_body;
            local_data.v712_box_ok = m.ok;
            local_data.v712_box_idx = target_idx as u32;
            local_data.v712_box_t = now;
            if now >= local_data.v712_log_next {
                local_data.v712_log_next = now + 1.5;
                log::info!(
                    "TF2BOT v7.12 box: ok={} h={:.1} top={:+.1} bot={:+.1} origin={:+.1} head=[{:+.1},{:+.1}] grp={}/{} scatter={} dist={:.0}",
                    m.ok as u8,
                    m.h(),
                    m.top - target.z,
                    m.bot - target.z,
                    0.0,
                    m.head_top - target.z,
                    m.head_bot - target.z,
                    m.grp_top,
                    m.grp_body,
                    scatter as u8,
                    distance3(origin, target)
                );
            }
        }
    }
    let boxm = super::v712_apply::BoxM {
        top: local_data.v712_box_top,
        bot: local_data.v712_box_bot,
        head_top: local_data.v712_head_top,
        head_bot: local_data.v712_head_bot,
        grp_top: local_data.v712_grp_top,
        grp_body: local_data.v712_grp_body,
        ok: local_data.v712_box_ok,
    };
    let aim_z = super::v712_apply::aim_z(
        (!is_titan).then_some(&boxm),
        target.z,
        scatter,
        mood.head_u,
    );
    let aim_h_u = aim_z - target.z;
    aim_point.z = aim_z + (aim_point.z - target.z);
    if !is_titan && now >= local_data.v78_log_next {
        local_data.v78_log_next = now + 2.0;
        log::info!(
            "TF2BOT v7.8 fire: rps_x={:.2} cone_x={:.2} vision={:.0} far_comp={:.2} cover_hp<{:.2} dist={:.0}",
            super::v78_apply::rps_mult(),
            super::v78_apply::fire_cone_mult(),
            super::v78_apply::VISION_RANGE,
            super::v78_apply::far_comp(distance3(origin, target)),
            super::v78_apply::cover_hp_threshold(),
            distance3(origin, target)
        );
    }
    if !is_titan && now >= local_data.v77_log_next {
        local_data.v77_log_next = now + 1.5;
        log::info!(
            "TF2BOT v7.7 aim: hit_boost={} head_u={:.0} (mood {:.0}) scatter={} amp={:.2} cone={:.2} dist={:.0} mood_amp={:.2}",
            v77_hit as u8,
            aim_h_u,
            mood.head_u,
            scatter as u8,
            mood.amp_scale,
            mood.cone_scale,
            distance3(origin, target),
            mood.amp_scale
        );
    }
    let exact = look_at(origin, aim_point);

    if local_data.aim_target_idx != target_idx {
        local_data.aim_target_idx = target_idx;
        local_data.aim_target_since = now;
        // v6.2: 切目标那一刻准星已经在预瞄角 ±22° 内 → 反应延迟走 preaimed 档 (0.085s)
        let daim = if local_data.aim_boot {
            let dy = wrap_yaw_delta(exact.y - local_data.aim_cur.y);
            let dp = exact.x - local_data.aim_cur.x;
            (dy * dy + dp * dp).sqrt()
        } else {
            999.0
        };
        local_data.v62_preaimed = daim <= 22.0;
        local_data.aim_phase = thread_rng().gen_range(0. .. 6.2831855);
        // v6.1: 抖动区间 = 预设 max-min (旧值 0..0.14)
        let jr = (p.pilot_acquire_delay_max_s - p.pilot_acquire_delay_min_s).max(0.0);
        local_data.aim_acquire_jit = if jr > 0.0 {
            thread_rng().gen_range(0. .. jr)
        } else {
            0.0
        }; // v4.7.1 确认延迟抖动
        local_data.aim_vel = Vector3::ZERO; // v3.8 切目标清惯性
    }

    if !local_data.aim_boot {
        local_data.aim_boot = true;
        local_data.aim_cur = exact;
        local_data.aim_vel = Vector3::ZERO;
        local_data.aim_goal = exact;
    }

    // v4.6 受击急转窗口 (反应延迟已过) -> 跳过常规瞄准反应延迟 + 提速甩枪
    let react_boost = now < local_data.react_until
        && now - local_data.react_start >= local_data.react_delay;
    // 反应延迟: 刚看见目标的前 0.18s 只跟旧快照
    // v4.7.1: 目标确认延迟 0.20~0.34s (基准 + 0~0.14 抖动), 高速空中目标再 +0.10s
    let air_extra = if fast_air { 0.10 } else { 0.0 };
    let reaction = if react_boost {
        0.0
    } else if is_titan {
        // v4.22 (参考包 v4.9.2): 泰坦反应延迟与铁驭解耦 (重火力 0.10s / 其他 0.14s)
        titan_optics(local_data.titan).acquire_delay_s
    } else if local_data.v62_preaimed {
        // v6.2: 已经预瞄到位 → 用 profile 的 preaimed 档 (0.085/0.15 ≈ 0.567 倍 min), 不加抖动
        p.pilot_acquire_delay_min_s
            * (prof.preaimed_acquire_delay_s / prof.acquire_delay_min_s.max(0.001))
    } else {
        // v6.1: 基线延迟换预设 min (旧 0.30)
        p.pilot_acquire_delay_min_s + local_data.aim_acquire_jit + air_extra
    }; // v3.8 削弱: 反应 0.18→0.30
    // v7.6 距离-反应曲线: 越近越快 (220u ×0.40 → 1200u+ ×1.0), 但最短仍 ~0.046s 不瞬锁
    let reaction = reaction
        * super::v76_apply::react_scale_by_dist(v76_dist)
        * super::v77_apply::react_mult()
        * if v77_hit { super::v77_apply::hit_react_mult() } else { 1.0 };
    // v7.10 人类反应下限: 索敌 ≥0.10s / 受击 ≥0.06s (防瞬锁, 保留真人感)
    let reaction = if is_titan {
        reaction
    } else {
        reaction.max(if v77_hit {
            super::v710_apply::HIT_REACT_FLOOR
        } else {
            super::v710_apply::REACT_FLOOR
        })
    };
    if now - local_data.aim_target_since >= reaction {
        local_data.aim_goal = exact;
    }
    let mut desired = local_data.aim_goal;

    // v7.11 预瞄动作: 反应窗内不再"完全不动 → 到点猛甩", 线性预热转头 ≤14°
    // (人先动眼/动枪, 击杀回放里是连续曲线, 没有 0→345°/s 的瞬甩)
    if !is_titan && !react_boost {
        let el = now - local_data.aim_target_since;
        if el >= 0.0 && el < reaction {
            let budget = super::v711_apply::preturn_budget(reaction, el);
            let dy = wrap_yaw_delta(exact.y - desired.y);
            let dp = exact.x - desired.x;
            let gap = (dy * dy + dp * dp).sqrt();
            if gap > 0.5 {
                let f = (budget / gap).min(1.0);
                desired.y = wrap_yaw_delta(desired.y + dy * f);
                desired.x += dp * f;
            }
        }
    }

    // v6.2 首次甩枪轻微过冲/回稳 (参考包 initial_overshoot_deg): 0.22s 线性衰减回落
    // 只在「上一帧没在甩 → 这一帧要甩」的沿触发 (铁驭专用; 泰坦走 titan_optics 不掺)
    if !is_titan {
        let pe_y = wrap_yaw_delta(desired.y - local_data.aim_cur.y);
        let pe_p = desired.x - local_data.aim_cur.x;
        let pe_len = (pe_y * pe_y + pe_p * pe_p).sqrt();
        let flicking = pe_len > 11.0;
        if flicking && !local_data.v62_flick_prev {
            local_data.v62_over_t = now;
            local_data.v62_over_dir_y = if pe_y >= 0.0 { 1.0 } else { -1.0 };
            local_data.v62_over_dir_p = if pe_p >= 0.0 { 1.0 } else { -1.0 };
        }
        local_data.v62_flick_prev = flicking;
        let age = now - local_data.v62_over_t;
        if age >= 0.0 && age < 0.22 {
            let k = 1.0 - age / 0.22;
            desired.y += local_data.v62_over_dir_y * prof.initial_overshoot_deg * k;
            desired.x += local_data.v62_over_dir_p * prof.initial_overshoot_deg * k * 0.6;
        }
    }

    // 目标越快, 误差放大越多 (低频谐波, 不逐帧随机 -> 镜头不抖)
    let spd = target_spd;
    let over = (spd - AIM_PENALTY_VALUE.load(Ordering::Relaxed) as f32).max(0.);
    let wc = local_data.weapon_class;
    let noise_base: f32 = match wc {
        1 => 0.55, // 狙击/DMR
        2 => 0.75, // 机枪
        3 => 0.95, // SMG 闪击
        4 => 1.00, // 霰弹
        5 => 0.70, // 充能/能量
        _ => 0.85,
    };
    let amp = (if is_titan { 0.35 } else { noise_base }) * (1.0 + (spd / 450.).min(1.5) + over / 400.);
    // v7.3 连射中收紧瞄准噪声 (边泼水边往人身上压); 预瞄区更紧
    let spraying = now - local_data.v73_spray_t < 0.2;
    let amp = amp
        * if spraying { 0.70 } else { 1.0 }
        * if local_data.v73_zone { 0.75 } else { 1.0 }
        * mood.amp_scale // v7.4 马枪窗 ×2.1 / 运气好窗 ×0.42
        * super::v75_apply::accuracy_scale(wc, distance3(origin, target)).1
        * if is_titan {
            1.0
        } else {
            super::v76_apply::noise_scale_by_dist(v76_dist) // v7.6 越近瞄得越稳
                * super::v77_apply::noise_mult() // v7.7 准度 +两档
                * if wc == 1 { 1.0 } else { super::v78_apply::far_comp(v76_dist) } // v7.8 中远距回收惩罚
                * if v77_hit {
                    super::v77_apply::hit_noise_mult() * super::v710_apply::hit_noise_mult()
                } else {
                    1.0
                }
                * super::v710_apply::noise_scale(v76_dist) // v7.10 近距微收 (保留散布)
        }; // v7.5 距离精度

    let raw_desired = desired; // v3.8 开火锥角用无噪声真实目标角
    let t = now + local_data.aim_phase;
    // v7.4 防跳阵: 谐波降频 (1.9/4.1 → 0.9/2.1), 镜头不再"一跳一跳"
    let ny = (t * 0.9).sin() * 0.7 + (t * 2.1).sin() * 0.3;
    let nx = (t * 0.7).sin() * 0.6 + (t * 1.7).sin() * 0.4;
    desired.y += ny * amp;
    desired.x += nx * amp * 0.7;

    let err_y = wrap_yaw_delta(desired.y - local_data.aim_cur.y);
    let err_x = desired.x - local_data.aim_cur.x;
    let err_len = (err_x * err_x + err_y * err_y).sqrt();
    let flick = err_len > 11.0; // v7.4 防跳阵: 7.5→11° 小误差不甩
    let k_track: f32 = match wc {
        1 => 110.,
        2 => 95.,
        3 => 85.,
        4 => 85.,
        5 => 95.,
        _ => 90.,
    };
    let close_range = distance3(origin, target) < 220.;
    let mut k: f32 = if is_titan {
        if flick { 90. } else { 45. }
    } else if flick {
        if close_range { 150. * 1.4 } else { 150. }
    } else {
        k_track
    };
    if react_boost {
        k *= if is_titan { 1.5 } else { 1.9 }; // v4.6 受击急转甩枪
    }
    if !is_titan {
        // v7.4 限速: 切目标后 0.40s 增益 0.60→1.0 爬升 (不瞬锁, 击杀回放无跳变)
        let settle = ((now - local_data.aim_target_since) / 0.40).clamp(0.0, 1.0);
        k *= 0.60 + 0.40 * settle;
    }
    if !is_titan {
        // v6.1: 跟枪/甩枪增益按预设缩放 (Veteran = 1.0)
        k *= if flick { flick_scale } else { track_scale };
        if spraying {
            k *= 1.12; // v7.3 连射中跟枪更黏
        }
    }
    if !is_titan {
        // v7.6 越近跟枪越快 (泼水中): 增益×1.35 → 跟得紧 = 更准
        k *= super::v76_apply::track_gain_scale_by_dist(v76_dist);
    }
    if !is_titan {
        // v7.7 准度 +两档; 受击爆发再 ×1.15
        k *= super::v77_apply::track_mult()
            * if v77_hit { super::v77_apply::hit_track_mult() } else { 1.0 };
    }
    if !is_titan {
        // v7.10 贴脸黏枪: 只放大跟枪增益, 转速/单帧钳位不动 (不会瞬锁)
        k *= super::v710_apply::track_stick(v76_dist)
            * if v77_hit { super::v710_apply::hit_track_mult() } else { 1.0 };
    }
    if fast_air {
        // v4.7.1: 高速空中目标跟踪增益打折 (旧 0.69) → v6.1 按空中散布惩罚缩放 (1.0 - 0.31*scale)
        k *= 1.0 - 0.31 * p.pilot_air_spread_penalty_scale;
    }
    let c = 2. * 0.78 * k.sqrt();

    // v3.8: 4 子步积分防发散
    let prev_yaw = local_data.aim_cur.y;
    let prev_pitch = local_data.aim_cur.x;
    let sub_steps = 4;
    let sub_dt = dt / sub_steps as f32;
    let max_w: f32 = if is_titan {
        // v4.22 (参考包 v4.9.2): 泰坦转枪 320°/s
        titan_optics(local_data.titan).max_turn_deg_per_sec
    } else if react_boost {
        // v7.11 去挂感: 受击急转 420 → 330°/s (180° 回身 0.55s, 才是人转头)
        super::v711_apply::REACT_MAX_W
    } else {
        // v6.1: 铁驭最大跟踪角速度按预设缩放 (旧 250)
        // v7.6: 越近跟枪角速度上限越高 (泼水时可快速跟住横移目标)
        250. * track_scale * super::v76_apply::track_speed_scale_by_dist(v76_dist)
    };
    for _ in 0..sub_steps {
        let ey = wrap_yaw_delta(desired.y - local_data.aim_cur.y);
        let ex = desired.x - local_data.aim_cur.x;
        local_data.aim_vel.x += (ex * k - local_data.aim_vel.x * c) * sub_dt;
        local_data.aim_vel.y += (ey * k - local_data.aim_vel.y * c) * sub_dt;

        let w = (local_data.aim_vel.x.powi(2) + local_data.aim_vel.y.powi(2)).sqrt();
        if w > max_w {
            let s = max_w / w;
            local_data.aim_vel.x *= s;
            local_data.aim_vel.y *= s;
        }

        local_data.aim_cur.x =
            (local_data.aim_cur.x + local_data.aim_vel.x * sub_dt).clamp(-89., 89.);
        local_data.aim_cur.y = wrap_yaw_delta(local_data.aim_cur.y + local_data.aim_vel.y * sub_dt);
    }

    // v4.7.1 单帧角速度硬钳位 (物理杜绝"抽帧瞬锁"): 常规 260°/s, 受击反打 380°/s
    {
        let dt_c = dt.clamp(0.004, 0.033);
        let max_step = if is_titan {
            titan_optics(local_data.titan).max_turn_deg_per_sec
        } else if react_boost {
            super::v711_apply::REACT_MAX_STEP // v7.11: 380 → 300°/s
        } else {
            260. * track_scale
                * super::v76_apply::track_speed_scale_by_dist(v76_dist) // v6.1 单帧硬钳位; v7.6 近距提速
        } * dt_c;
        let dy = wrap_yaw_delta(local_data.aim_cur.y - prev_yaw);
        if dy.abs() > max_step {
            local_data.aim_cur.y = wrap_yaw_delta(prev_yaw + dy.clamp(-max_step, max_step));
            local_data.aim_vel.y = 0.;
        }
        let dp = local_data.aim_cur.x - prev_pitch;
        if dp.abs() > max_step {
            local_data.aim_cur.x = prev_pitch + dp.clamp(-max_step, max_step);
            local_data.aim_vel.x = 0.;
        }
    }

    // v3.8: 锥角放宽(修"看到不开枪") + 用无噪声真实角判
    let remain_true = ((raw_desired.x - local_data.aim_cur.x).powi(2)
        + wrap_yaw_delta(raw_desired.y - local_data.aim_cur.y).powi(2))
    .sqrt();
    // v6.3 预瞄收口: 撞进预瞄线 (<=16°) 收紧开火锥角; 狙击/DMR 另给严格开枪门控角
    let v63_preaim: (f32, f32) = if is_titan {
        (1.0, f32::MAX)
    } else {
        super::v63_apply::preaim_precision(local_data, wc, remain_true)
    };
    // v7.3 预瞄区: 目标一进预瞄角 ±16° 且在武器射程内 → 满火力 + 锥角再收 0.80
    let zone = !is_titan
        && super::v73_apply::in_preaim_zone(remain_true, distance3(origin, target), wc);
    // v7.4 被打了 0.9s 内: 立刻开火威慑 (无预瞄 → 锥角放宽 2.2 倍, 精度低没关系)
    let suppress = !is_titan && now < local_data.v73_suppress_until && wc != 1;
    local_data.v73_aim_off = remain_true;
    local_data.v73_dist = distance3(origin, target);
    local_data.v73_zone = zone;
    let cone: f32 = if is_titan {
        // v4.22 (参考包 v4.9.1): 压制态把开火锥角放宽 (legion 8.5 / 其他 6.5, 压制 +1.2 ≥7.5)
        // v5.3 (参考包 legion_aim v5.1): 军团改吃动态锥角 3.6~4.6 (titan_aim_cone, 0=用默认 8.5)
        let dynamic = local_data.titan_aim_cone > 0.0;
        let base = if dynamic {
            local_data.titan_aim_cone
        } else {
            titan_optics(local_data.titan).fire_cone_deg
        };
        if local_data.titan_widen_cone {
            if dynamic {
                base + 0.8 // 收紧后只轻放宽, 不许被 7.5 下限打回原形
            } else {
                (base + 1.2).max(7.5)
            }
        } else {
            base
        }
    } else {
        // v6.1: 铁驭开火锥角整体乘预设缩放 (旧: 2.8 / 4.2 / 5.5 / 7.0 / 3.5 / 4.5)
        let base_cone: f32 = match wc {
            1 => 2.8,
            2 => 4.2,
            3 => 5.5,
            4 => 7.0,
            5 => 3.5,
            _ => 4.5,
        };
        // v6.3: 再乘预瞄收口缩放 (预瞄到位 0.50~0.64 / 大角度被偷 1.0 保持拟人散射)
        base_cone
            * p.pilot_fire_cone_scale
            * v63_preaim.0
            * if zone { 0.80 } else { 1.0 }
            * mood.cone_scale
            * super::v75_apply::accuracy_scale(wc, distance3(origin, target)).0
            * super::v76_apply::fire_cone_scale_by_dist(v76_dist) // v7.6 越近越敢泼水(抢先手)
            * super::v77_apply::cone_mult() // v7.7 准度 +两档
            * super::v78_apply::fire_cone_mult() // v7.8 开火频率 +两档 (更敢扣扳机)
            * if wc == 1 { 1.0 } else { super::v78_apply::far_comp(v76_dist) }
            * if v77_hit {
                super::v77_apply::hit_cone_mult() * super::v710_apply::hit_cone_mult()
            } else {
                1.0
            }
            * super::v710_apply::cone_boost(v76_dist) // v7.10 越近越敢先扣扳机
            * if suppress { 2.2 } else { 1.0 }
    };

    // v4.7.1 视觉死角门控: 目标不在正面 ±55°(水平)/±42°(垂直) 内不开火 (受击反打除外)
    let off_yaw = wrap_yaw_delta(raw_desired.y - local_data.aim_cur.y).abs();
    let off_pitch = (raw_desired.x - local_data.aim_cur.x).abs();
    let (aim_hfov, aim_vfov, blind_ok) = if is_titan {
        let o = titan_optics(local_data.titan);
        // v4.22 (参考包 v4.9.2): 900u 内刚被打过 → 无视死角立刻转
        let b = distance3(origin, target) <= o.ignore_blindspot_on_fire_dist
            && local_data.titan_recent_dmg > 0.05;
        (o.half_hfov_deg, o.half_vfov_deg, b)
    } else {
        (80.0, 55.0, false)
    };
    let in_fov = off_yaw <= aim_hfov && off_pitch <= aim_vfov;

    // v7.4: 被打了立刻扣扳机 (威慑) —— 压制窗内只要在正面 ±40° 就允许开火
    // v7.10 见人就射: 目标已在正面视野的 "见人就射" 角窗内 (近 18° → 远 10°) 就先扣扳机,
    // 命中靠跟枪收口 (人类泼水感), 不是靠零误差
    let snap_fire = !is_titan
        && in_fov
        && remain_true <= super::v710_apply::snap_fire_deg(v76_dist)
        && wc != 1;
    let can = ((remain_true <= cone.min(v63_preaim.1) && (in_fov || react_boost || blind_ok))
        || (suppress && in_fov && remain_true <= 40.0)
        || snap_fire)
        // v7.12 散弹射程门: 620u 外只接近不打 (日志里 2200u 还在放空枪)
        && super::v712_apply::fire_allowed(scatter, distance3(origin, target));
    (local_data.aim_cur, can)
}

const DIVE_MIN_DIST: f32 = 240.;
const DIVE_MAX_DIST: f32 = 1100.;

/// 交火走位: 全速 + 抖步变向 + 滑铲跳 + 飞天大草(起跳+二段跳扑脸) + 空中侧移
pub(super) fn human_combat_move(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    engage_dist: f32,
    visible: bool,
    target_pos: Vector3,
) {
    let now = helper.globals.curTime;
    let mut rng = thread_rng();

    // v3.7 A-Wall 展开期间: 站盾后不抖步, 只瞄准开火
    if now < local_data.awall_until {
        cmd.move_ = Vector3::ZERO;
        return;
    }

    // v3.7 激素拳皇: 带 Stim 的 bot 见人就开激素扑脸, ≤185u 强制出拳(并清 Attack 防止开火吞拳)
    let has_stim = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
        .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        .map(|n| n == "mp_ability_heal")
        .unwrap_or(false);
    // v6.9 激素拳皇(强化): 开 Stim 抢身位 → 激素期间冲刺常按、赶路不开枪(保持 430+ 滑铲跳速度)
    // → 进 210u 立刻出拳(拳速 0.55s), 全程清 Attack 防开火吞拳
    // v6.29 加速链: 没敌人时也开激素堆速度 (真冲刺 260 → 激素 ×1.3 = 338, 滑铲跳才有意义)
    let roam_stim = engage_dist > 1400. && now >= local_data.ability_next;
    if has_stim && (visible || engage_dist < 1400. || roam_stim) {
        if ((engage_dist > 260. && engage_dist < 1400.) || roam_stim) && now >= local_data.ability_next {
            cmd.buttons |= Action::OffHand1 as u32;
            local_data.ability_next = now + 3.2;
            local_data.stim_rush_until = now + 5.0;
        }
        if now < local_data.stim_rush_until {
            cmd.buttons |= Action::Speed as u32;
            if engage_dist > 210. {
                cmd.buttons &= !(Action::Attack as u32);
                cmd.move_.x = cmd.move_.x.max(0.85);
            } else if now >= local_data.melee_next {
                cmd.buttons |= Action::Melee as u32;
                cmd.buttons &= !(Action::Attack as u32);
                local_data.melee_next = now + 0.55;
            }
        } else if engage_dist <= 170. && now >= local_data.melee_next {
            cmd.buttons |= Action::Melee as u32;
            cmd.buttons &= !(Action::Attack as u32);
            local_data.melee_next = now + 0.9;
        }
    }

    // 抖步: 换向间隔 0.28~0.68s, 绝不用固定节奏
    if local_data.strafe_dir == 0. || now >= local_data.strafe_next {
        local_data.strafe_dir = if local_data.strafe_dir == 0. {
            if rng.gen_bool(0.5) { 1. } else { -1. }
        } else {
            -local_data.strafe_dir
        };
        // v6.1: 换向间隔按预设 (旧 0.28 + 0..0.40, 均值 0.48 ≈ Veteran 0.42)
        local_data.strafe_next =
            now + super::v60_apply::preset().pilot_strafe_switch_interval_s * (0.70 + rng.gen_range(0. .. 0.60));
    }

    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;

    // 水平速度 (滑铲跳 / 起跳时机用)
    let mut vv = Vector3::ZERO;
    let vel = get_velocity_vector(helper, player, &mut vv);
    let speed = (vel.x * vel.x + vel.y * vel.y).sqrt();
    mob_sample(local_data, now, !on_ground, speed);

    // ---- 滑铲跳: 跑起来后蹲一下再跳, 保住动量 (v3.9.1: 头顶矮顶不跳) ----
    let mut hov = Vector3::ZERO;
    let horigin = unsafe { *player.get_origin(&mut hov) };
    let head_low = head_blocked(helper, player, horigin);

    // ---- v7.5 钩爪抓人近战 (grapple-melee): 260~700u 直接钩人 → 拉到 120u 内出拳 ----
    {
        let has_grapple = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
            .map(|n| n == "mp_ability_grapple")
            .unwrap_or(false);
        if has_grapple && local_data.grapple_mode == 4 && now < local_data.grapple_release_at {
            // 拉拽中: 按住技能键 + 盯住目标; 近了出拳; 太近/超时就脱钩
            cmd.buttons |= Action::OffHand1 as u32 | Action::Forward as u32 | Action::Speed as u32;
            let a = look_at(horigin + Vector3::new(0., 0., 45.), target_pos + Vector3::new(0., 0., 30.));
            cmd.world_view_angles.x = a.x;
            cmd.world_view_angles.y = a.y;
            cmd.camera_angles = cmd.world_view_angles;
            cmd.move_ = Vector3::new(1., 0., 0.);
            if engage_dist < 130. && now >= local_data.melee_next {
                cmd.buttons |= Action::Melee as u32;
                cmd.buttons &= !(Action::Attack as u32);
                local_data.melee_next = now + 0.55;
            }
            if engage_dist < 90. || now - local_data.grapple_hold_start > 0.55 {
                local_data.grapple_release_at = 0.;
                local_data.grapple_mode = 0;
                local_data.grapple_next = now + 0.4;
            }
            return;
        }
        if has_grapple
            && local_data.grapple_release_at <= 0.
            && now >= local_data.grapple_next
            && engage_dist > 260.
            && engage_dist < 700.
            && visible
        {
            let a = look_at(horigin + Vector3::new(0., 0., 45.), target_pos + Vector3::new(0., 0., 30.));
            cmd.world_view_angles.x = a.x;
            cmd.world_view_angles.y = a.y;
            cmd.camera_angles = cmd.world_view_angles;
            cmd.buttons |= Action::OffHand1 as u32;
            local_data.grapple_hold_start = now;
            local_data.grapple_anchor = target_pos;
            local_data.grapple_mode = 4;
            local_data.grapple_release_at = now + 0.55;
            local_data.grapple_next = now + 0.6;
            local_data.grapple_start_yaw = if vel.x.abs() + vel.y.abs() > 1. {
                vel.y.atan2(vel.x).to_degrees()
            } else {
                0.
            };
            log::info!(
                "TF2BOT v7.5 grapple-melee: dist={:.0} fire",
                engage_dist
            );
            return;
        }
    }

    // ---- v4.1 交火紧急躲枪线: 被瞄(敌人视角朝我 <8°) 或 被真实打中 -> 急停 + 横向突进 + 偶尔跳/滑铲穿准星, 不停火 ----
    if visible && engage_dist < 1400. {
        if now >= local_data.evade_next {
            local_data.evade_next = now + 0.30;
            let mut aimed = false;
            for t in enemy_player_iterator(player.m_iTeamNum, helper) {
                let mut vv2 = Vector3::ZERO;
                let tpos = unsafe { *t.get_origin(&mut vv2) };
                if distance(horigin, tpos) > 1500. {
                    continue;
                }
                let view = unsafe { *(helper.sv_funcs.view_angles)(t, &mut vv2) };
                let to_me = horigin - tpos;
                let dir = to_me.y.atan2(to_me.x).to_degrees();
                if wrap_yaw_delta(view.y - dir).abs() < 8. {
                    aimed = true;
                    break;
                }
            }
            if !aimed {
                let hpk = script_aggro_hints(now);
                let my_idx = get_player_index(player);
                for (hk, hidx, hteam) in hpk.tokens.iter() {
                    if *hk == 5 && *hidx == my_idx && *hteam as usize != my_idx {
                        aimed = true; // dmg 归因: 刚才有人打我
                        break;
                    }
                }
            }
            if aimed && now >= local_data.evade_until {
                local_data.evade_dir = if rng.gen_bool(0.5) { 1. } else { -1. };
                local_data.evade_until = now + rng.gen_range(0.28 .. 0.50);
            }
        }
        if now < local_data.evade_until {
            // v6.1: 闪避起跳概率按预设 (旧 0.35 ≈ Veteran 0.62 的 0.5645 倍)
            let jump_prob = (super::v60_apply::preset().pilot_evade_jump_prob * 0.5645)
                .clamp(0.05, 0.85) as f64;
            cmd.move_ = Vector3::new(0.0, local_data.evade_dir, 0.);
            if on_ground {
                cmd.buttons |= Action::Forward as u32;
                if !head_low && rng.gen_bool(jump_prob) {
                    cmd.buttons |= Action::Jump as u32;
                    cmd.move_.z = 1.0;
                    local_data.last_jump_time = now;
                    local_data.double_jumped = false;
                    local_data.evade_until = now; // 跳一次就结束这段突进
                } else if speed > 340. && rng.gen_bool(0.35) {
                    cmd.buttons |= Action::Duck as u32; // 只有高速突进才矮身滑铲穿准星下
                }
            }
            if now - local_data.last_path_tick >= 0.40
                && distance3(local_data.last_path_target, target_pos) > 160.
            {
                local_data.should_recalculate_path = true;
                local_data.last_path_tick = now;
                local_data.last_path_target = target_pos;
            }
            return;
        }
    }

    // ---- v4.1 滑铲状态机 (交火里): 跑起来 Duck 滑 0.30~0.55s 低轮廓, 头顶没挡就跳出去接滑铲跳 ----
    // v6.30 真值: 冲刺 260 → 原来 >260 必进 = 交火里长期蹲地蹭 (0.3~0.55s). 改成 >340(须激素/墙跑/钩爪顶上) + 只蹭 0.08~0.14s
    if on_ground && speed > 340. {
        if local_data.slide_until == 0. && now >= local_data.slide_next {
            local_data.slide_until = now + rng.gen_range(0.08 .. 0.14);
            local_data.slide_next = now + rng.gen_range(1.0 .. 1.8);
        }
        if now < local_data.slide_until {
            cmd.buttons |= Action::Duck as u32 | Action::Forward as u32;
            cmd.move_.x = 1.0;
            local_data.mob_slide_ok = local_data.mob_slide_ok.saturating_add(1);
        } else if local_data.slide_until != 0. {
            local_data.slide_until = 0.;
            if !head_low {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
                local_data.last_jump_time = now;
                local_data.double_jumped = false;
            }
        }
    } else if local_data.slide_until != 0. && now >= local_data.slide_until {
        local_data.slide_until = 0.;
    }

    // ---- 飞天大草: 距离够近就起跳 -> 0.22s 后二段跳 -> 空中侧移扑脸, 落地/超时收 ----
    if local_data.dive_next == 0. {
        local_data.dive_next = now + rng.gen_range(2.5 .. 5.5);
    }
    if on_ground
        && !head_low
        && local_data.dive_start <= 0.
        && now >= local_data.dive_next
        && engage_dist > DIVE_MIN_DIST
        && engage_dist < DIVE_MAX_DIST
    {
        local_data.dive_start = now;
        local_data.dive_stage = 0;
        local_data.dive_next = now + rng.gen_range(7. .. 12.);
        cmd.buttons |= Action::Jump as u32;
        cmd.move_.z = 1.0;
    }
    if local_data.dive_start > 0. {
        let t = now - local_data.dive_start;
        if !on_ground && local_data.dive_stage == 0 && t >= 0.22 {
            local_data.dive_stage = 1;
            cmd.buttons |= Action::Jump as u32;
            cmd.move_.z = 1.0;
        }
        if t > 1.8 || (on_ground && t > 0.4) {
            local_data.dive_start = 0.;
            local_data.dive_stage = 0;
        }
    }

    if on_ground {
        cmd.move_ = Vector3::new(1., local_data.strafe_dir, 0.);
        cmd.buttons |= Action::Forward as u32;

        if local_data.jump_next <= 0. {
            local_data.jump_next = now + rng.gen_range(0.8 .. 2.2);
        }
        if now >= local_data.jump_next {
            if !head_low {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
            }
            local_data.jump_next = now + rng.gen_range(1.4 .. 3.2);
        }
    } else {
        // 空中: 松开前进, 用侧移 (air strafe 近似) 保持动量
        cmd.move_ = Vector3::new(0., local_data.strafe_dir, 0.);

        // v3 踩墙 (Wallkick): 空中左右 70u 探到墙 → 朝墙贴 + 按跳蹬墙
        let yaw = helper.angles.y.to_radians();
        let rx = -yaw.sin();
        let ry = yaw.cos();
        let mut ov = Vector3::ZERO;
        let origin = unsafe { *player.get_origin(&mut ov) };
        let probe_r = origin + Vector3::new(rx * 70., ry * 70., 0.);
        let probe_l = origin - Vector3::new(rx * 70., ry * 70., 0.);
        let (fr, _) = view_rate(helper, origin, probe_r, player, false);
        let (fl, _) = view_rate(helper, origin, probe_l, player, false);
        let wall_left = fl < 0.98;
        let wall_right = fr < 0.98;

        // v3.8 前墙堵死且掉速 -> 朝空旷侧后撤起跳脱离, 不再往墙角里压
        let (ff, _) = view_rate(
            helper,
            origin,
            origin + Vector3::new(yaw.cos() * 55., yaw.sin() * 55., 0.),
            player,
            false,
        );
        if ff < 0.72 && speed < 90. {
            let escape_side = if fl > fr { -1. } else { 1. };
            cmd.move_ = Vector3::new(-0.35, escape_side, 1.);
            cmd.buttons |= Action::Jump as u32;
            local_data.wall_jump_next = now + 0.45;
        } else if wall_left || wall_right {
            local_data.wall_side = if wall_right { 1. } else { -1. };
            cmd.move_ = Vector3::new(0., local_data.wall_side, 0.);
            if local_data.wall_jump_next == 0. || now >= local_data.wall_jump_next {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
                local_data.wall_jump_next = now + rng.gen_range(0.35 .. 0.7);
            }
        }
    }

    // v3 甩勾爪: 目标还远(>850u) 且冷却到 → 按技能键(OffHand1)拉近
    if engage_dist > 850. && now >= local_data.ability_next {
        if let Some(name) = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        {
            if name == "mp_ability_grapple" && rng.gen_bool(0.5) {
                cmd.buttons |= Action::OffHand1 as u32;
                local_data.ability_next = now + rng.gen_range(2.5 .. 4.5);
            }
        }
    }

    // v3.8: 重算路径节流 (0.40s + 目标移动 160u 才重算), 不再每 tick 强制
    if now - local_data.last_path_tick >= 0.40
        && distance3(local_data.last_path_target, target_pos) > 160.
    {
        local_data.should_recalculate_path = true;
        local_data.last_path_tick = now;
        local_data.last_path_target = target_pos;
    }
}

/// 主武器分类: 0 默认 / 1 狙击DMR / 2 机枪A盾 / 3 SMG闪击 / 4 霰弹 / 5 充能能量
fn classify_weapon(name: &str) -> u8 {
    match name {
        "mp_weapon_sniper" | "mp_weapon_dmr" | "mp_weapon_doubletake" | "mp_weapon_g2" => 1,
        "mp_weapon_lmg" | "mp_weapon_esaw" | "mp_weapon_pulse_lmg" | "mp_weapon_vinson"
        | "mp_weapon_rspn101" | "mp_weapon_hemlok" => 2,
        "mp_weapon_r97" | "mp_weapon_car" | "mp_weapon_alternator_smg"
        | "mp_weapon_hemlok_smg" => 3,
        "mp_weapon_shotgun" | "mp_weapon_mastiff" => 4,
        "mp_weapon_epg" | "mp_weapon_smr" | "mp_weapon_softball" | "mp_weapon_lstar" => 5,
        _ => 0,
    }
}

/// L1.5 轻量仇恨表: 按分数选目标(而不是最近)
/// 分数 = 100/(1+d/600) + 残血补刀25 + 正在瞄我30 + 骑友方泰坦90, 切目标要高出 12 分
fn aggro_pick_target<'a>(
    origin: Vector3,
    team: i32,
    helper: &'a CUserCmdHelper,
    local_data: &mut BotData,
    shared_data: &mut BotShared,
    my_index: usize,
) -> Option<&'a mut CPlayer> {
    let now = helper.globals.curTime;
    let mut vv = Vector3::ZERO;

    // 先收集友方泰坦位置(用来判断敌人是否在骑乘队友)
    let mut ally_titans: Vec<Vector3> = Vec::new();
    for i in 0..32i32 {
        let maybe = unsafe { (helper.sv_funcs.get_player_by_index)(i + 1).as_mut() };
        if let Some(p) = maybe {
            if p.m_iTeamNum == team {
                let is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(p)) };
                let alive =
                    unsafe { (helper.sv_funcs.is_alive)(nudge_type::<&CBaseEntity>(p)) } != 0;
                if is_t && alive {
                    ally_titans.push(unsafe { *p.get_origin(&mut vv) });
                }
            }
        }
    }

    let mut candidates: Vec<(f32, usize, &'a mut CPlayer)> = Vec::new();
    // v5.8: 战报仇恨脑候选元数据 (planner 打分用)
    let mut v58_items: Vec<super::v58_apply::V58Cand> = Vec::new();

    // v3.6 脚本仇恨提示: 击杀队友的复仇目标 / CTF 扛旗手
    let hints_pack = script_aggro_hints(now);
    let hints = &hints_pack.tokens;

    // v6.24 仇恨记忆: 每帧按时间半衰 (3s), 再把「谁在打我」(hint k=5, victim=我, attacker=hteam) 记进 4 槽
    {
        let dt = (now - local_data.threat_tick).max(0.0);
        if dt > 0.0 {
            let decay = 0.5f32.powf(dt / 3.0);
            for v in local_data.threat_val.iter_mut() {
                *v *= decay;
            }
            local_data.threat_tick = now;
        }
        for (hk, hidx, hteam) in hints.iter() {
            if *hk == 5 && *hidx == my_index && *hteam >= 0 {
                let attacker = *hteam as u32;
                let mut found = false;
                for k in 0..4 {
                    if local_data.threat_idx[k] == attacker {
                        local_data.threat_val[k] = (local_data.threat_val[k] + 1.0).min(4.0);
                        found = true;
                        break;
                    }
                }
                if !found {
                    let mut mi = 0usize;
                    for k in 1..4 {
                        if local_data.threat_val[k] < local_data.threat_val[mi] {
                            mi = k;
                        }
                    }
                    local_data.threat_idx[mi] = attacker;
                    local_data.threat_val[mi] = 1.0;
                }
            }
        }
    }

    // v3.1: 模式目标倍率 (CTF 扛我旗的敌人 / 站在点里的敌人)
    let ctf_token = try_refresh_ctf(helper);
    let ctf_carriers: Vec<u32> = unsafe { &*CTF_DATA.get(ctf_token).get() }
        .flags
        .iter()
        .filter(|(_, flag_team, carrier)| *flag_team != team && *carrier != u32::MAX)
        .map(|(_, _, carrier)| *carrier)
        .collect();
    let hh_token = try_refresh_headhunter(helper);
    let hardpoint_pts: Vec<Vector3> =
        unsafe { &*HEADHUNTER_DATA.get(hh_token).get() }.hardpoints.clone();

    for t in enemy_player_iterator(team, helper) {
        let is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(t)) };
        if is_t {
            continue; // 泰坦目标交给离线版原有泰坦优先逻辑, 这里只管铁驭
        }
        let pos = unsafe { *t.get_origin(&mut vv) };
        let tidx = get_player_index(t);
        if is_target_blocked(local_data, pos, now) {
            continue;
        }
        let d = distance(origin, pos);
        let mut score = 100. / (1. + d / 600.);

        let hp = t.m_iHealth;
        if (hp as f32) < 35. {
            // v6.1: 残血补刀激进率按预设 (旧 25 ≈ Veteran 0.62)
            score += 45. * (super::v60_apply::preset().finish_low_hp_commit_prob / 0.62);   // v6.21: 补刀 25→45
        }

        if d < 1600. {
            let view = unsafe { *(helper.sv_funcs.view_angles)(t, &mut vv) };
            let to_me = origin - pos;
            let dir = to_me.y.atan2(to_me.x).to_degrees();
            if wrap_yaw_delta(view.y - dir).abs() < 8. {
                score += 30.;
            }
        }

        if !ally_titans.is_empty() {
            for tp in ally_titans.iter() {
                if distance(pos, *tp) < 320. {
                    score += 90.;
                    break;
                }
            }
        }

        // 模式目标倍率
        if ctf_carriers.contains(&(tidx as u32)) {
            score *= 2.4;
        }
        if hardpoint_pts.iter().any(|hp| distance(pos, *hp) < 160.) {
            score *= 1.7;
        }

        // v3.6 脚本提示: 击杀者复仇 ×1.65 (victimTeam==本队才生效) / 扛旗手 ×4.0
        for (hk, hidx, hteam) in hints.iter() {
            if *hidx != tidx {
                continue;
            }
            match hk {
                1 => {
                    if *hteam == team {
                        score *= 1.65;
                    }
                }
                2 => score *= 4.0, // CTF 扛旗手
                3 => {
                    if *hteam != team {
                        score *= 2.6; // MFD 对面被标记者
                    }
                }
                4 => {
                    if d > 280. {
                        score *= 0.25; // 隐身目标: 找不到就别追
                    }
                }
                5 => {
                    // 真实伤害归因: 打我的人 (hint: victim=我, attacker=hidx)
                    if *hidx == my_index && *hteam as usize == tidx {
                        score *= 1.7;
                    }
                }
                6 => {
                    // 赏金: 1 + min(bonus/500, 0.8)
                    if *hidx == tidx {
                        score *= 1.0 + (*hteam as f32 / 500.).min(0.8);
                    }
                }
                7 => {
                    // 精确 Rodeo: 正在骑友方泰坦的人
                    if *hidx == tidx {
                        score *= 2.2;
                    }
                }
                _ => {}
            }
        }

        // v6.24 仇恨记忆加权: 还在打我的人 → 优先 (满 4 槽 ×2.12)
        {
            let mut th = 0.0f32;
            for k in 0..4 {
                if local_data.threat_idx[k] == tidx as u32 {
                    th = local_data.threat_val[k];
                    break;
                }
            }
            if th > 0.0 {
                score *= 1.0 + 0.28 * th;
            }
        }

        // v6.21 集火修复: 原来「队友已认领的目标 ×0.4」= 主动躲开队友在打的人 → 永远打不出集火.
        // 改成: 残血(<50%)目标 ×1.45 (补刀/抢人头), 满血 ×0.85 (只轻微分工)
        if tidx < shared_data.claimed_targets.len() {
            let (until, owner) = shared_data.claimed_targets[tidx];
            if now < until && owner as usize != my_index {
                let hp_ratio = (hp as f32) / (t.m_iMaxHealth.max(1) as f32);
                // v6.23 集火改成**加算** (乘算在远距离分数小的时候几乎没分量):
                // 队友已锁的目标 +22, 残血(<50%) 再加 +30
                score += if hp_ratio < 0.5 { 52. } else { 22. };
            }
        }

        // v7.14: 连杀王/刷分王 → 打分乘数 (1.0~1.9), 让全队自然集火他
        score *= super::v714_aggro::threat_mult(tidx, now);

        v58_items.push(super::v58_apply::V58Cand {
            idx: tidx,
            is_titan: false,
            is_pilot: true,
            is_grunt: false,
            dist: d,
            has_los: d < 1800.,
            attacking_me: hints
                .iter()
                .any(|(k, h, ht)| *k == 5 && *h == my_index && *ht as usize == tidx),
            ally_engaging: tidx < shared_data.claimed_targets.len() && {
                let (until, owner) = shared_data.claimed_targets[tidx];
                now < until && owner as usize != my_index
            },
            hp_ratio: (hp as f32 / t.m_iMaxHealth.max(1) as f32).clamp(0., 1.),
            is_at_or_rodeo: false, // v5.8.1: 泰坦护栏字段, 铁驭路径不用
        });

        candidates.push((score, tidx, t));
    }

    if candidates.is_empty() {
        return None;
    }

    // v5.8 战报仇恨倾斜: 制裁捞薯条 / 个人复仇 / 队友集火助攻 (只调优先级, 不抢眼前贴脸威胁)
    if let Some((v58_idx, v58_bonus, v58_flags)) =
        super::v58_apply::planner_bonus(team, my_index, false, now, &v58_items)
    {
        if let Some(c) = candidates.iter_mut().find(|c| c.1 == v58_idx) {
            c.0 += v58_bonus;
        }
        super::v58_apply::log_aggro("pilot", my_index, v58_idx, v58_bonus, v58_flags, now);
    }

    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut chosen = 0usize;
    if let Some(cur) = candidates.iter().position(|c| c.1 == local_data.aggro_idx) {
        if candidates[cur].0 + 30. > candidates[0].0 {      // v6.21: 黏性 12→30, 治「每帧换目标」
            chosen = cur;
        }
    }

    local_data.aggro_idx = candidates[chosen].1;
    local_data.aggro_score = candidates[chosen].0;
    local_data.aggro_time = now;

    // 认领 4s (对应文档 claimed_tasks TTL 4.0s)
    let chosen_idx = candidates[chosen].1;
    if chosen_idx < shared_data.claimed_targets.len() {
        shared_data.claimed_targets[chosen_idx] = (now + 4.0, my_index as u32);
    }

    Some(candidates.swap_remove(chosen).2)
}

// ---------------- v3.5 PvE: 打边境防御的 AI 波次 (npc_titan / grunt / spectre ...) ----------------

fn pve_targets_enabled(now: f32) -> bool {
    use parking_lot::Mutex;
    use std::sync::OnceLock;

    static CACHE: OnceLock<Mutex<(f32, bool)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((-1.0, false)));
    let mut c = cache.lock();
    if c.0 < 0. || now - c.0 >= 1.0 {
        let enabled = ConVarStruct::find_convar_by_name(
            "tf2bot_pve_targets",
            unsafe { EngineToken::new_unchecked() },
        )
        .map(|cv| cv.get_value_string().trim() == "1")
        .unwrap_or(false);
        *c = (now, enabled);
    }
    c.1
}

fn npc_combat(
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    origin: Vector3,
    is_titan: bool,
) -> Option<CUserCmd> {
    let team = player.m_iTeamNum;
    let mut vv = Vector3::ZERO;

    let classes: [&std::ffi::CStr; 8] = [
        c"npc_titan",
        c"npc_super_spectre",
        c"npc_spectre",
        c"npc_soldier",
        c"npc_stalker",
        c"npc_drone",
        c"npc_turret_sentry",
        c"npc_prowler",
    ];
    let weights: [f32; 8] = [1.8, 1.35, 1.0, 0.5, 0.8, 0.7, 1.1, 1.0];

    let mut best: Option<(f32, Vector3)> = None;
    for (cls, w) in classes.iter().zip(weights.iter()) {
        for ent in get_ents_by_class_name(cls, helper.sv_funcs) {
            let e = unsafe { ent.cast::<CPlayer>().as_ref() };
            let Some(e) = e else { continue };
            if e.m_iHealth <= 0 || e.m_iTeamNum == team || e.m_iTeamNum == 0 {
                continue;
            }
            let pos = unsafe { *e.get_origin(&mut vv) };
            let d = distance(origin, pos);
            if d > super::v78_apply::VISION_RANGE {
                continue;
            }
            let ent_idx = unsafe { (*ent).m_entIndex } as usize;
            let mut ww = *w;
            for (hk, hidx, hval) in script_aggro_hints(helper.globals.curTime).tokens.iter() {
                if *hidx != ent_idx {
                    continue;
                }
                match hk {
                    8 => ww *= 1.4, // Doomed 泰坦
                    9 => {
                        ww *= match *hval {
                            1 => 2.10, // 核弹泰坦
                            2 => 1.90, // 电弧浪人
                            3 => 1.75, // 迫击炮
                            4 => 1.55, // 狙击
                            _ => 1.0,
                        }
                    }
                    _ => {}
                }
            }
            let score = (140. / (1. + d / 800.)) * ww;
            if best.map(|(bs, _)| score > bs).unwrap_or(true) {
                best = Some((score, pos));
            }
        }
    }

    let (_, target_pos) = best?;
    let dist = distance3(origin, target_pos);

    let mut cmd = CUserCmd::new_basic_move(Vector3::ZERO, 0, helper);

    // 看得见才开枪 (trace 无遮挡)
    let (frac, _) = view_rate(helper, origin, target_pos, player, false);
    if frac > 0.99 {
        let (aim_angles, can_fire) =
            human_aim(local_data, helper, origin, target_pos, 999, 0., is_titan, false);
        cmd.world_view_angles.x = aim_angles.x;
        cmd.world_view_angles.y = aim_angles.y;
        cmd.world_view_angles.z = 0.;
        if can_fire {
            cmd.buttons |= Action::Zoom as u32;
            if helper.globals.frameCount / 2 % 4 != 0 {
                cmd.buttons |= Action::Attack as u32;
            }
        }
    }

    if !is_titan {
        human_combat_move(&mut cmd, local_data, helper, player, dist, frac > 0.99, target_pos);
    }

    Some(cmd)
}

/// v3.6 读脚本 `TF2BOT_OfflineAggroHints()` 返回的提示串, 1s 缓存
/// 格式 "r:<killerIdx>:<victimTeam>;f:<carrierIdx>:0;"
/// v5.4: 每个 bot 的最近一次击杀 (gnut token "kills:idx:n:isTitan:x:y:z")
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct KillHint {
    pub idx: usize,
    pub count: i32,
    pub victim_titan: bool,
    pub pos: [f32; 3],
}

/// v5.5: gnut `hz:` token — 敌方投掷物 (手雷/电弧/重力星/火焰星/电烟/tick)
/// 格式 "hz:kind:x:y:z:vx:vy:vz:team"
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct HazardHint {
    pub kind: u8, // 1 frag / 2 arc(emp) / 3 gravity / 4 firestar(thermite) / 5 electric smoke / 6 tick
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub team: i32,
}

/// v5.8: gnut `kf:` token — 公开战报 (kill feed) 事件
/// 格式 "kf:seq:killerIdx:killerTeam:victimIdx:victimTeam:victimKind:x:y:z"
/// victimKind 1 铁驭 / 2 泰坦 / 3 小兵; victimIdx = -1 表示非玩家 (小兵/泰坦 NPC)
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct KillFeedHint {
    pub seq: u32,
    pub killer: usize,
    pub killer_team: i32,
    pub victim: i32,
    pub victim_team: i32,
    pub victim_kind: u8,
    pub pos: [f32; 3],
}

#[derive(Clone, Default)]
pub(super) struct ScriptHints {
    pub(super) tokens: Vec<(u8, usize, i32)>,
    pub(super) kills: Vec<KillHint>, // v4.1 token, v5.4 扩成带受害者类型/坐标
    pub(super) smokes: Vec<(f32, f32, f32, i32)>, // v5.7.2: 加 team (0 = 读不到, DLL 侧兜底)
    pub(super) hazards: Vec<HazardHint>, // v5.5: hz token (投掷物)
    pub(super) killfeed: Vec<KillFeedHint>, // v5.8: kf token (公开战报)
    pub(super) px: Vec<super::v714_aggro::PxHint>, // v7.14: px token (本局 K/D 与得分 → 连杀王/刷分王仇恨)

    pub(super) anchors: Vec<(f32, f32, f32)>, // v3.9.1: 预烘焙勾爪锚点 (map_routes_*.json -> gnut 回填)
    pub(super) mapname: String,                // v47: gnut token "mp:<map>" (用来加载 tf2bot_mobility/<map>.txt)
}

pub(super) fn script_aggro_hints(now: f32) -> ScriptHints {
    use parking_lot::Mutex;
    use std::sync::OnceLock;

    static CACHE: OnceLock<Mutex<(f32, ScriptHints)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((-1.0, ScriptHints::default())));
    let mut c = cache.lock();
    if c.0 < 0. || now - c.0 >= 1.0 {
        let mut sh = ScriptHints::default();
        let sqvm = SQVM_SERVER
            .get(unsafe { EngineToken::new_unchecked() })
            .borrow();
        if let Some(sqvm) = sqvm.as_ref() {
            if let Ok(s) = call_sq_function::<String, _>(
                *sqvm,
                SQFUNCTIONS.server.wait(),
                "TF2BOT_OfflineAggroHints",
                (),
            ) {
                for tok in s.split(';') {
                    let parts: Vec<&str> = tok.split(':').collect();
                    if parts.len() == 2 && parts[0] == "mp" {
                        sh.mapname = parts[1].to_string();
                        continue;
                    }
                    if parts.len() >= 6 && parts[0] == "px" {
                        if let (Ok(i), Ok(k), Ok(d), Ok(sc), Ok(tm)) = (
                            parts[1].parse::<usize>(),
                            parts[2].parse::<i32>(),
                            parts[3].parse::<i32>(),
                            parts[4].parse::<i32>(),
                            parts[5].parse::<i32>(),
                        ) {
                            sh.px.push(super::v714_aggro::PxHint {
                                idx: i,
                                kills: k,
                                deaths: d,
                                score: sc,
                                team: tm,
                            });
                        }
                        continue;
                    }
                    if parts.len() >= 10 && parts[0] == "kf" {
                        let kf = KillFeedHint {
                            seq: parts[1].parse::<u32>().unwrap_or(0),
                            killer: parts[2].parse::<usize>().unwrap_or(0),
                            killer_team: parts[3].parse::<i32>().unwrap_or(0),
                            victim: parts[4].parse::<i32>().unwrap_or(-1),
                            victim_team: parts[5].parse::<i32>().unwrap_or(0),
                            victim_kind: parts[6].parse::<u8>().unwrap_or(1),
                            pos: [
                                parts[7].parse::<f32>().unwrap_or(0.),
                                parts[8].parse::<f32>().unwrap_or(0.),
                                parts[9].parse::<f32>().unwrap_or(0.),
                            ],
                        };
                        sh.killfeed.push(kf);
                        continue;
                    }
                    if parts.len() >= 9 && parts[0] == "hz" {
                        let hz = HazardHint {
                            kind: parts[1].parse::<u8>().unwrap_or(0),
                            pos: [
                                parts[2].parse::<f32>().unwrap_or(0.),
                                parts[3].parse::<f32>().unwrap_or(0.),
                                parts[4].parse::<f32>().unwrap_or(0.),
                            ],
                            vel: [
                                parts[5].parse::<f32>().unwrap_or(0.),
                                parts[6].parse::<f32>().unwrap_or(0.),
                                parts[7].parse::<f32>().unwrap_or(0.),
                            ],
                            team: parts[8].parse::<i32>().unwrap_or(0),
                        };
                        sh.hazards.push(hz);
                        continue;
                    }
                    if parts.len() >= 4 && parts[0] == "sm" {
                        if let (Ok(x), Ok(y), Ok(z)) = (
                            parts[1].parse::<f32>(),
                            parts[2].parse::<f32>(),
                            parts[3].parse::<f32>(),
                        ) {
                            // v5.7.2: 第 5 段 = 烟的阵营 (gnut try GetTeam, 读不到就是 0)
                            let st = parts.get(4).and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
                            sh.smokes.push((x, y, z, st));
                        }
                        continue;
                    }
                    if parts.len() >= 4 && parts[0] == "an" {
                        if let (Ok(x), Ok(y), Ok(z)) = (
                            parts[1].parse::<f32>(),
                            parts[2].parse::<f32>(),
                            parts[3].parse::<f32>(),
                        ) {
                            sh.anchors.push((x, y, z));
                        }
                        continue;
                    }
                    if parts.len() == 2 && parts[0] == "ep" {
                        sh.tokens.push((10u8, 1usize, parts[1].parse::<i32>().unwrap_or(1)));
                        continue;
                    }
                    if parts.len() >= 3 && parts[0] == "kills" {
                        if let (Ok(i), Ok(c)) =
                            (parts[1].parse::<usize>(), parts[2].parse::<i32>())
                        {
                            // v5.4: "kills:idx:n:isTitan:x:y:z" (旧 3 段格式退化成 victim=pilot/原点)
                            let mut kh = KillHint {
                                idx: i,
                                count: c,
                                ..KillHint::default()
                            };
                            if parts.len() >= 7 {
                                kh.victim_titan = parts[3].parse::<i32>().unwrap_or(0) != 0;
                                kh.pos = [
                                    parts[4].parse::<f32>().unwrap_or(0.),
                                    parts[5].parse::<f32>().unwrap_or(0.),
                                    parts[6].parse::<f32>().unwrap_or(0.),
                                ];
                            }
                            sh.kills.push(kh);
                        }
                        continue;
                    }
                    if parts.len() < 3 {
                        continue;
                    }
                    let kind = match parts[0] {
                        "r" => 1u8,
                        "f" => 2u8,
                        "m" => 3u8,
                        "c" => 4u8,
                        "dmg" => 5u8,
                        "b" => 6u8,
                        "rd" => 7u8,
                        "dm" => 8u8,
                        "fd" => 9u8,
                        _ => continue,
                    };
                    if let (Ok(i), Ok(t)) = (parts[1].parse::<usize>(), parts[2].parse::<i32>()) {
                        sh.tokens.push((kind, i, t));
                    }
                }
            }
        }
        *c = (now, sh);
    }
    c.1.clone()
}

fn point_to_segment_dist(p: Vector3, a: Vector3, b: Vector3) -> f32 {
    let ab = Vector3::new(b.x - a.x, b.y - a.y, b.z - a.z);
    let ab_len2 = ab.x * ab.x + ab.y * ab.y + ab.z * ab.z;
    if ab_len2 <= 1e-4 {
        return distance3(p, a);
    }
    let apx = p.x - a.x;
    let apy = p.y - a.y;
    let apz = p.z - a.z;
    let t = ((apx * ab.x + apy * ab.y + apz * ab.z) / ab_len2).clamp(0., 1.);
    let proj = Vector3::new(a.x + ab.x * t, a.y + ab.y * t, a.z + ab.z * t);
    distance3(p, proj)
}

fn blocked_by_smoke(a: Vector3, b: Vector3, smokes: &[(f32, f32, f32, i32)]) -> bool {
    for (x, y, z, _team) in smokes {
        if point_to_segment_dist(Vector3::new(*x, *y, *z), a, b) < 220. {
            return true;
        }
    }
    false
}

/// v3.8: 看不见目标但距离近时, 沿路侧移 + 偶发跳 (别站着或一直直线)
#[allow(dead_code)]
fn human_path_jink(cmd: &mut CUserCmd, local_data: &mut BotData, helper: &CUserCmdHelper) {
    let now = helper.globals.curTime;
    let mut rng = thread_rng();
    if local_data.strafe_dir == 0. || now >= local_data.strafe_next {
        local_data.strafe_dir = if local_data.strafe_dir == 0. {
            if rng.gen_bool(0.5) { 1. } else { -1. }
        } else {
            -local_data.strafe_dir
        };
        local_data.strafe_next = now + 0.32 + rng.gen_range(0. .. 0.45);
    }
    if cmd.move_.x > 0.5 && cmd.move_.y.abs() < 0.01 {
        cmd.move_.y = local_data.strafe_dir * 0.7;
    }
    if local_data.jump_next <= 0. {
        local_data.jump_next = now + rng.gen_range(1.0 .. 2.5);
    }
    if now >= local_data.jump_next {
        cmd.buttons |= Action::Jump as u32;
        cmd.move_.z = 1.0;
        local_data.jump_next = now + rng.gen_range(1.6 .. 3.2);
    }
}

// ---------------- v3.9 全局 3D 机动 (SlideHop / 联动 yaw 的 AirStrafe / 抬头找钩爪锚点) ----------------

#[derive(Default)]
struct MobAgg {
    samples: u64,
    air: u64,
    peak: f32,
    last_log: f32,
}

fn mob_sample(local_data: &mut BotData, now: f32, airborne: bool, speed: f32) {
    use parking_lot::Mutex;
    use std::sync::OnceLock;

    local_data.mob_samples = local_data.mob_samples.saturating_add(1);
    if airborne {
        local_data.mob_air_samples = local_data.mob_air_samples.saturating_add(1);
    }
    if speed > local_data.mob_peak_spd {
        local_data.mob_peak_spd = speed;
    }

    static AGG: OnceLock<Mutex<MobAgg>> = OnceLock::new();
    let agg = AGG.get_or_init(|| Mutex::new(MobAgg::default()));
    let mut g = agg.lock();
    g.samples += 1;
    if airborne {
        g.air += 1;
    }
    if speed > g.peak {
        g.peak = speed;
    }
    if g.last_log <= 0. {
        g.last_log = now;
    } else if now - g.last_log >= 30. {
        g.last_log = now;
        let air_ratio = if g.samples > 0 {
            g.air as f64 / g.samples as f64
        } else {
            0.
        };
        log::info!(
            "TF2BOT mob: air_ratio {:.2} / peak_spd {:.0} / grapple_ok {} / slide_ok {} / zipline_ok {} / bhop_ok {} / wall_scrape {} / wall_kick {}",
            air_ratio,
            g.peak,
            local_data.mob_grapple_ok,
            local_data.mob_slide_ok,
            local_data.mob_zipline_ok,
            local_data.mob_bhop_ok,
            local_data.mob_wall_scrape,
            local_data.mob_wall_kick
        );
        if g.samples > 20000 {
            g.samples = 0;
            g.air = 0;
            g.peak = 0.;
        }
    }
}

fn normalize_xy(v: Vector3) -> Vector3 {
    let l = (v.x * v.x + v.y * v.y).sqrt();
    if l < 1e-3 {
        return Vector3::new(1., 0., 0.);
    }
    Vector3::new(v.x / l, v.y / l, 0.)
}

/// v4.1 地图滑索节点 (试多个候选类名, 5s 缓存, 只给"贴上去挂"用)
fn zipline_nodes(now: f32, helper: &CUserCmdHelper) -> Vec<Vector3> {
    use parking_lot::Mutex;
    use std::sync::OnceLock;

    static CACHE: OnceLock<Mutex<(f32, Vec<Vector3>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new((-1.0, Vec::new())));
    let mut c = cache.lock();
    if c.0 < 0. || now - c.0 >= 5.0 {
        c.0 = now;
        c.1.clear();
        let mut v = Vector3::ZERO;
        for name in [
            c"func_zipline",
            c"prop_zipline",
            c"mp_zipline",
            c"zipline",
            c"info_zipline",
            c"zipline_anchor",
            c"func_zipline_end",
            c"mp_zipline_start",
            c"mp_zipline_end",
            c"zipline_start",
            c"zipline_end",
            c"zipline_rope",
            c"prop_zipline_anchor",
            c"info_zipline_endpoint",
            c"trigger_zipline",
            c"func_zipline_node",
            c"info_zipline_node",
            c"npc_zipline",
        ] {
            for ent in get_ents_by_class_name(name, helper.sv_funcs) {
                if let Some(e) = unsafe { ent.cast::<CPlayer>().as_ref() } {
                    c.1.push(unsafe { *e.get_origin(&mut v) });
                }
            }
        }
        if !c.1.is_empty() {
            log::info!("TF2BOT zipline nodes: {}", c.1.len());
        }
    }
    c.1.clone()
}

/// v3.9 全局 3D 机动控制器: 赶路 / 绕后 / 冲战线 / 追杀 都调 (不只交火分支)
/// v3.9.1: 头顶 72u 净空检测 (卡天花板根源: 矮顶下也按 Jump)
pub(super) fn head_blocked(helper: &CUserCmdHelper, player: &mut CPlayer, origin: Vector3) -> bool {
    let (f, _) = view_rate(helper, origin, origin + Vector3::new(0., 0., 72.), player, false);
    f < 0.90
}

pub(super) fn mobility_tick(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    goal_pos: Vector3,
    is_titan: bool,
    allow_yaw: bool,
) {
    if is_titan {
        return;
    }
    let now = helper.globals.curTime;
    if now < local_data.awall_until {
        return;
    }

    let mut ov = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut ov) };
    let dist_to_goal = distance3(origin, goal_pos);

    // v47: 高精度静态表 (60u 格): 禁跳格 / 膝高小障碍 / 滑铲跳直线段
    let mob = {
        let mpn = script_aggro_hints(now).mapname.clone();
        mob_probe(&mpn, origin)
    };

    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    let mut vv = Vector3::ZERO;
    let vel = get_velocity_vector(helper, player, &mut vv);
    let speed_xy = (vel.x * vel.x + vel.y * vel.y).sqrt();

    mob_sample(local_data, now, !on_ground, speed_xy);
    let mut rng = thread_rng();

    // v5.4: v4.1 的「连蹲嘲讽」块已移交给 cmds/taunt_v54.rs (铁驭+泰坦通用, 有安全门控)

    // ---- v4.1 滑索: 路线附近有滑索节点且方向一致 -> 贴上去按 Use 挂 ----
    for z in zipline_nodes(now, helper).iter() {
        let dz = distance3(origin, *z);
        if dz < 180. && dz > 1. {
            let dir = normalize_xy(Vector3::new(z.x - origin.x, z.y - origin.y, 0.));
            let gdir = normalize_xy(Vector3::new(goal_pos.x - origin.x, goal_pos.y - origin.y, 0.));
            if dir.x * gdir.x + dir.y * gdir.y > 0.2 {
                cmd.move_ = Vector3::new(1., 0., 0.);
                cmd.buttons |= Action::Use as u32 | Action::Forward as u32;
                let a = look_at(origin, *z);
                cmd.world_view_angles.x = a.x;
                cmd.world_view_angles.y = a.y;
                local_data.mob_zipline_ok = local_data.mob_zipline_ok.saturating_add(1);
                break;
            }
        }
    }

    // v3.9.2: 卡在低障碍(车/箱子)上自动跨过: 地面几乎不动 + 前方膝盖高度被挡 -> 直接起跳
    if on_ground
        && speed_xy < 70.
        && now >= local_data.stuck_hop_next
        && !head_blocked(helper, player, origin)
    {
        let yaw2 = cmd.world_view_angles.y.to_radians();
        let dir = Vector3::new(yaw2.cos(), yaw2.sin(), 0.);
        let knee = origin + Vector3::new(0., 0., 18.);
        let kend = Vector3::new(knee.x + dir.x * 64., knee.y + dir.y * 64., knee.z);
        let (ff, _) = view_rate(helper, knee, kend, player, false);
        if ff < 0.90 {
            // v4.7: 连续两次跳不出来就别原地干蹦了 -> 冷却 2s, 交给角落脱困/重算路径
            if now - local_data.stuck_hop_last < 1.5 {
                local_data.stuck_hop_cnt = local_data.stuck_hop_cnt.saturating_add(1);
            } else {
                local_data.stuck_hop_cnt = 1;
            }
            local_data.stuck_hop_last = now;
            if local_data.stuck_hop_cnt >= 3 {
                local_data.stuck_hop_cnt = 0;
                local_data.stuck_hop_next = now + 2.0;
            } else {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
                cmd.move_.x = 1.0;
                cmd.move_.y = local_data.strafe_dir; // 带一点侧移, 别原地干蹦
                local_data.stuck_hop_next = now + 0.6;
                local_data.last_jump_time = now;
                local_data.double_jumped = false;
            }
        }
    }

    if dist_to_goal < 300. {
        return;
    }

    // ---- v6.5 钩爪三式: 极限跳(速度触发脱钩) / 过墙角(侧向锚点甩弧) / 蜘蛛侠(拉高到顶点) ----
    // 冷却用独立 grapple_next (不再和 ability_next/3.2s 空等绑一起): 松手 0.28s 就能再甩
    if now < local_data.grapple_release_at {
        let pull_t = now - local_data.grapple_hold_start;
        let mode = local_data.grapple_mode;
        let release = match mode {
            1 => speed_xy >= 760. || pull_t > 0.75,                     // v7.5 极限跳: 拉满 0.75s/760u 才脱手 = 初速爆发
            // 过墙角(蹭墙跑): 强制把速度方向撸到 ~90° 回去 —— 转到 85° 或已经指向目标或超时就脱钩
            2 => {
                let cur_yaw = vel.y.atan2(vel.x).to_degrees();
                let turned = wrap_yaw_delta(cur_yaw - local_data.grapple_start_yaw).abs();
                let goal_yaw = (goal_pos.y - origin.y).atan2(goal_pos.x - origin.x).to_degrees();
                let to_goal = wrap_yaw_delta(goal_yaw - cur_yaw).abs();
                (pull_t > 0.18 && turned >= 85.) || (pull_t > 0.18 && to_goal <= 18.) || pull_t > 0.60
            }
            // 蜘蛛侠: 快发快断 —— 每段只 0.07~0.13s 就松手, 松手瞬间冷却就开始走
            3 => pull_t > 0.07 + ((local_data.mob_grapple_ok % 3) as f32) * 0.03,
            // v7.5 点射转向 (flick): 只挂 2~3 帧(0.045s) 就断 → 空中瞬时改向, 几乎不占额度
            5 => pull_t > 0.045,
            // v7.7 短爪钩爆发: 拉到 380u/s 或 0.22s 立刻脱手 (短距离锚点 → 瞬间初速)
            7 => speed_xy >= 380. || pull_t > 0.22,
            // v7.5 超大角度回转: 转到 130° 或 0.62s 才松 (用来 180° 掉头)
            6 => {
                let cur_yaw = vel.y.atan2(vel.x).to_degrees();
                let turned = wrap_yaw_delta(cur_yaw - local_data.grapple_start_yaw).abs();
                (pull_t > 0.10 && turned >= 130.) || pull_t > 0.62
            }
            _ => pull_t > 0.42,
        };
        if !release {
            // v6.33 致命修复: TF2 的钩爪**必须按住战术键**才挂在锚点上, 一松手立刻脱钩。
            // 原来只有发射那一帧按了 OffHand1, 拉拽全程没按 → 钩子下一帧就断 = "抓都抓不明白"
            cmd.buttons |= Action::OffHand1 as u32;
            // 视线锁在锚点上 (原来拉拽时视线交给瞄准系统, 甩视角会把人拽歪)
            if mode != 2 {
                let la = look_at(origin + Vector3::new(0., 0., 45.), local_data.grapple_anchor);
                cmd.world_view_angles.x = la.x;
                cmd.world_view_angles.y = la.y;
                cmd.camera_angles = cmd.world_view_angles;
            }
            if mode == 2 {
                // 过墙角 = 蹭墙跑: 侧移贴着墙角那侧蹭过去, 同时视角朝目标方向硬拧(≈120°/s),
                // 拉拽力 + 蹭墙侧移合起来把速度方向撸到 90° 回去
                let goal_yaw = (goal_pos.y - origin.y).atan2(goal_pos.x - origin.x).to_degrees();
                let d = wrap_yaw_delta(goal_yaw - cmd.world_view_angles.y);
                cmd.world_view_angles.y = wrap_yaw_delta(cmd.world_view_angles.y + d.clamp(-2.0, 2.0));
                cmd.move_ = Vector3::new(0.25, local_data.grapple_side, 0.);
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
            } else {
                cmd.move_ = Vector3::new(1., 0., 0.);
                cmd.buttons |= Action::Forward as u32;
                // 蜘蛛侠/极限跳: 拉的时候补一脚跳, 别踩地吃摩擦, 高度才堆得起来
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
            }
            return;
        }
        local_data.grapple_release_at = 0.;
        // 蜘蛛侠: 断手 50ms 后立刻再发 (卡那一瞬间的冷却); 其它模式 0.28s
        // v7.5: 点射转向(5)/蜘蛛侠(3) 断手后 0.05s 就能再发 (连续点射改向)
        local_data.grapple_next = now + if mode == 3 || mode == 5 { 0.05 } else if mode == 7 { 0.22 } else { 0.28 };
        local_data.grapple_mode = 0;
    }
    // 发射: 三种模式用不同锚点打分
    // v6.32 门槛审计: 600→300 (原来目标一近就不甩钩, 转点/凑点都用不上)
    if dist_to_goal > 300. && now >= local_data.grapple_next {
        if let Some(name) = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        {
            if name == "mp_ability_grapple" {
                let hpk = script_aggro_hints(now);
                let (goal_frac, _) = view_rate(
                    helper,
                    origin + Vector3::new(0., 0., 45.),
                    goal_pos + Vector3::new(0., 0., 45.),
                    player,
                    false,
                );
                let gdir = normalize_xy(Vector3::new(goal_pos.x - origin.x, goal_pos.y - origin.y, 0.));
                // v7.5 钩爪「战术化」: ①室内绝不挂天花板 ②已经在高速就别乱甩 ③直行时只甩水平锚
                //   ④目标在侧后方(要急转)才用过墙角模式
                let indoor = view_rate(
                    helper,
                    origin + Vector3::new(0., 0., 45.),
                    origin + Vector3::new(0., 0., 445.),
                    player,
                    false,
                ).0 < 0.90;
                let vdir = if speed_xy > 60. { (vel.x / speed_xy, vel.y / speed_xy) } else { (gdir.x, gdir.y) };
                let align_g = vdir.0 * gdir.x + vdir.1 * gdir.y;
                let fast_now = speed_xy > 320.;
                let need_turn = align_g < 0.25 && dist_to_goal > 450.;
                let shift = align_g; // v7.5: 目标与前进方向的点积 (供点射转向/回转用)
                let mut best: Option<(Vector3, u8, f32)> = None;
                for (ax, ay, az) in hpk.anchors.iter() {
                    let a = Vector3::new(*ax, *ay, *az);
                    let d = distance3(origin, a);
                    if d < 300. || d > 1150. { // v6.32: 450→300 (近锚点也能甩, 实机锚 24 个/图)
                        continue;
                    }
                    let adir = normalize_xy(Vector3::new(a.x - origin.x, a.y - origin.y, 0.));
                    let ahead = adir.x * gdir.x + adir.y * gdir.y;
                    let lat = (a.x - origin.x) * gdir.y - (a.y - origin.y) * gdir.x;
                    let mut cand: Option<(u8, f32)> = None;
                    // v6.14 钩爪锚点准入: 前向一致 >0.5 (60° 以内, 原来模式1 只要 0.1=84°) + 侧偏 <350u.
                    // (原注释里的离线仿真数字已删: 那是编造的, 不作依据; 只认实机日志)
                    // 加门槛后 平移速度中位 33.5km/h、0 条飞出去 (钩爪次数 153→22, 更挑但真有效)
                    // v6.33 加视线检查: 原来只按「方向/距离」打分, 钩子经常打在墙上 = 抓空
                    let gr_los = {
                        let chest = origin + Vector3::new(0., 0., 45.);
                        view_rate(helper, chest, Vector3::new(a.x, a.y, a.z + 12.), player, false).0 > 0.85
                    };
                    let gr_good = ahead > 0.15 && lat.abs() < 600. && gr_los;
                    let dz_a = a.z - origin.z;
                    // 模式 3 蜘蛛侠(挂天花板): **只有室外 + 目标确实在高处 >250u** 才用
                    if !indoor && goal_pos.z > origin.z + 250. && dz_a > 250. && d < 1000. && gr_good {
                        cand = Some((3, dz_a - d * 0.10));
                    } else if (goal_frac < 0.6 || need_turn)
                        && lat.abs() > 150.
                        && lat.abs() < 700.
                        && dz_a > 50.
                        && dz_a < 420.
                        && ahead > 0.05
                    {
                        // 模式 2 过墙角: 直连被挡 → 挑"侧前方 40~80°"、侧偏 200~700u 的锚点,
                        // 拉过去正好把速度方向撸 90° 拐回目标方向
                        let ang = ahead.acos().to_degrees();
                        if ang > 30. && ang < 85. {
                            cand = Some((2, lat.abs() * 0.5 + ahead * 400. - (ang - 60.).abs() * 6.));
                        }
                    } else if !fast_now && d >= 250. && d <= 800. && ahead > 0.60 && lat.abs() < 220.
                        && dz_a > -50. && dz_a < 200. && (speed_xy < 240. || align_g > 0.55) && gr_los
                    {
                        // v7.7 mode7 短爪钩(初速爆发): 近距离正前方锚点, 一拉就断 (0.22s/380u/s)
                        //   原来 mode1 要求 d>800 → 短锚点全被丢弃 = "短爪钩用得不够战术"
                        cand = Some((7, 500. - (d - 520.).abs() * 0.6 + ahead * 200.));
                    } else if shift < 0.25 && lat.abs() > 150. && lat.abs() < 600. && dz_a > -60. && dz_a < 300. && ahead > 0.1 && gr_los {
                        // v7.5 mode5 点射转向: 空中/地面要拐 → 侧前方锚点, 挂 0.045s 立刻断 = 瞬时改向
                        cand = Some((5, ahead * 300. - lat.abs() * 0.3));
                    } else if shift < -0.30 && lat.abs() > 250. && lat.abs() < 800. && dz_a > -60. && dz_a < 320. && ahead > -0.4 && gr_los {
                        // v7.5 mode6 超大角度回转: 目标在身后 (点积<-0.3) → 侧面锚点拉一个大弧
                        cand = Some((6, lat.abs() * 0.2 + ahead * 150.));
                    } else if !fast_now
                        && ahead > 0.45
                        && lat.abs() < 320.
                        && dz_a > -40.
                        && dz_a < 220.
                        && (speed_xy < 200. || align_g > 0.5)
                        && gr_good
                    {
                        // 模式 1 极限跳(直行加速): 只在「没在高速」+「锚点正前方」+「锚点不高于头顶 220u」时甩
                        // v7.5 极限跳: 越远越快 (射程越大初速越高), 只取 800u 以外的锚点
                        if d > 800. { cand = Some((1, -((d - 1150.).abs()) + ahead * 260. + dz_a * 0.35)); }
                    }
                    if let Some((m, sc)) = cand {
                        if best.map_or(true, |(_, _, bs)| sc > bs) {
                            best = Some((a, m, sc));
                        }
                    }
                }
                // 兜底: 没有可用锚点时按目标方向抬 27° 做 trace 找挂点
                // v7.5: 室内不做这个兜底 (抬 27° 打到的全是天花板 = 挂天花板)
                if best.is_none() && !indoor {
                    let dir = normalize_xy(Vector3::new(goal_pos.x - origin.x, goal_pos.y - origin.y, 0.));
                    let probe_end = Vector3::new(
                        origin.x + dir.x * 900.,
                        origin.y + dir.y * 900.,
                        origin.z + 460.,
                    );
                    let (frac, _) = view_rate(helper, origin, probe_end, player, false);
                    if frac > 0.35 && frac < 0.96 {
                        let hit = Vector3::new(
                            origin.x + (probe_end.x - origin.x) * frac,
                            origin.y + (probe_end.y - origin.y) * frac,
                            origin.z + (probe_end.z - origin.z) * frac,
                        );
                        if hit.z > origin.z + 40. && hit.z < origin.z + 220. {
                            best = Some((hit, 1, 0.));
                        }
                    }
                }
                if let Some((hit, mode, _)) = best {
                    let a = look_at(origin, hit);
                    cmd.world_view_angles.x = a.x;
                    cmd.world_view_angles.y = a.y;
                    cmd.buttons |= Action::OffHand1 as u32;
                    // 极限跳/蜘蛛侠: 发射当帧就起跳 —— 抓上之前先离地, 拉拽全程不吃地面摩擦,
                    // 速度和高度都从空中态开始堆 (这是「抓到前跳起」那一下)
                    if (mode == 1 || mode == 3) && on_ground {
                        cmd.buttons |= Action::Jump as u32 | Action::Speed as u32;
                        cmd.move_.z = 1.0;
                    }
                    local_data.grapple_hold_start = now;
                    local_data.grapple_anchor = hit; // v6.33 存锚点, 拉拽期锁定
                    // 起摆方向(当前速度朝向) 与 墙角侧(锚点在目标方向的左侧还是右侧)
                    local_data.grapple_start_yaw = if speed_xy > 60. {
                        vel.y.atan2(vel.x).to_degrees()
                    } else {
                        (hit.y - origin.y).atan2(hit.x - origin.x).to_degrees()
                    };
                    let glat = (hit.x - origin.x) * gdir.y - (hit.y - origin.y) * gdir.x;
                    local_data.grapple_side = if glat >= 0. { 1. } else { -1. };
                    let t = (distance3(origin, hit) / 1800.).clamp(0.25, 0.55);
                    local_data.grapple_release_at = now + t;
                    local_data.grapple_mode = mode;
                    // 蜘蛛侠: 快发快断连环, 冷却只留 50ms; 其它 0.28s (没拉上就重试, 不空等 3.2s)
                    local_data.grapple_next = now + if mode == 3 { 0.05 } else { 0.28 };
                    local_data.mob_grapple_ok = local_data.mob_grapple_ok.saturating_add(1);
                    cmd.move_ = Vector3::new(1., 0., 0.);
                    return;
                }
            }
        }
    }

    // v47 台阶小障碍 (静态表 knee 位掩码): 前方膝高被挡 -> 朝畅通轴侧移 + 短跳, 别硬顶卡住
    if mob.step_mask != 0 && on_ground && cmd.move_.x > 0.2 && now >= local_data.stuck_hop_next {
        let mask = mob.step_mask as u32;
        let yaw = cmd.world_view_angles.y.to_radians();
        let fx = yaw.cos();
        let fy = yaw.sin();
        let fwd_blocked = (fx > 0.5 && mask & 1 != 0)
            || (fy > 0.5 && mask & 2 != 0)
            || (fx < -0.5 && mask & 4 != 0)
            || (fy < -0.5 && mask & 8 != 0)
            || (fx.abs() > 0.35 && fy.abs() > 0.35 && mask != 0);
        if fwd_blocked {
            let plus_y_free = mask & 2 == 0;
            let minus_y_free = mask & 8 == 0;
            let (wx, wy) = if plus_y_free && !minus_y_free {
                (0., 1.)
            } else if minus_y_free && !plus_y_free {
                (0., -1.)
            } else if mask & 1 == 0 {
                (1., 0.)
            } else {
                (-1., 0.)
            };
            let local_x = wx * fx + wy * fy;
            let local_y = wx * fy - wy * fx;
            cmd.move_ = Vector3::new(local_x.max(0.2), if local_y >= 0. { 1. } else { -1. }, 0.);
            cmd.buttons |= Action::Speed as u32;
            if !mob.no_jump && !head_blocked(helper, player, origin) {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
                local_data.stuck_hop_next = now + 0.5;
                local_data.last_jump_time = now;
                local_data.double_jumped = false;
            }
        }
    }

    // ---- v7.0 机动唯一权威 ----
    // 旧实现散在 5 个模块里互相打架(每个都按 Jump/Duck), 且门槛是按幻想的 420 冲刺写的。
    // 现在滑铲跳 / 墙跑 / 蹬墙 / 空中侧移 全由 mobility_v7 一个函数决定, 其它模块的 Jump/Duck 已被它清掉。
    super::mobility_v7::tick(
        cmd, local_data, helper, player, origin, vel, speed_xy, on_ground, goal_pos, mob.no_jump,
    );

    // v6.28 治「顶天花板」: 原来只在 `mob.no_jump`(J 表格子) 且 head_blocked 时才掐跳,
    // 但 J 表覆盖不全 → 很多低顶格还在按 Jump = 头蹭天花板。
    // 改成**只看真实 trace**: 头顶 72u 内被挡就一律掐跳 (不看表), 地面高速改蹲下低轮廓滑过去
    if head_blocked(helper, player, origin) {
        cmd.buttons &= !(Action::Jump as u32);
        cmd.move_.z = 0.;
        if on_ground && speed_xy > 180. && cmd.move_.x > 0.5 {
            cmd.buttons |= Action::Duck as u32 | Action::Forward as u32;
        }
    }
}

/// v4.18b (参考包 v4.7 SafeDisembarkGrab): 下机捡电池跑腿
/// 泰坦侧判定安全窗口(敌泰坦 >820u、450u 内无敌方铁驭、血 25~78%)按 Use 下机后由本函数接管:
/// 没电池 → 跑到最近掉落电池(踩点/按 Use 拾取); 拿到电池 → 跑回自己泰坦并就近按 Use 上机。
fn battery_run_pilot(
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    origin: Vector3,
) -> Option<CUserCmd> {
    let mut cmd = CUserCmd::new_basic_move(Vector3::ZERO, 0, helper);
    local_data.counter = local_data.counter.wrapping_add(1);
    let carried = get_net_var(player, c"batteryCount", 191, helper.sv_funcs).unwrap_or(0) > 0;

    if !carried {
        let bat = find_closest_battery(origin, helper, local_data)?;
        let d = distance(origin, bat);
        if d > 1400. {
            return None; // 太远 → 放弃回机
        }
        if d > 55. {
            _ = path_to_target(&mut cmd, local_data, player, origin, bat, true, helper);
            cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
        } else if local_data.counter % 12 == 0 {
            cmd.buttons |= Action::Use as u32; // 踩上去 + 按 Use 兜底 (两种拾取语义都覆盖)
        }
        Some(cmd)
    } else {
        let mut tv = Vector3::ZERO;
        let pet_pos = unsafe {
            (helper.sv_funcs.get_pet_titan)(player)
                .as_ref()
                .map(|t| *t.get_origin(&mut tv))
        }?;
        let d = distance(origin, pet_pos);
        if d > 150. {
            _ = path_to_target(&mut cmd, local_data, player, origin, pet_pos, true, helper);
            cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
        } else if local_data.counter % 10 == 0 {
            cmd.buttons |= Action::Use as u32; // 上机
        }
        Some(cmd)
    }
}

// ================= v4.6: 受击急转 / 榴弹弹道 / 铁驭反泰坦 =================

// ================= v5.1.1: 听枪声辨位 (PVP 铁驭, 拟人化) =================

/// 听得到枪声的最大距离 (u)
const SOUND_HEAR_RANGE: f32 = 1500.;
/// 敌方开火时间 (CBaseCombatCharacter.m_lastFiredTime, 0x1220) 距今多久以内算「刚听到这一枪」
const SOUND_SHOT_WINDOW: f32 = 0.25;
/// 会不会回头瞥一眼的概率: 近处 / 远处 (v5.1.1: 不再 100% 回头, 100% 就是「锁」)
const SOUND_CHANCE_NEAR: f32 = 0.70;
const SOUND_CHANCE_FAR: f32 = 0.30;
/// 反应延迟区间 (s): 受击急转 0.16~0.28s → 听声至少慢一倍
const SOUND_DELAY_MIN: f32 = 0.50;
const SOUND_DELAY_MAX: f32 = 1.15;
/// 转头用时 (s) —— 缓入缓出曲线, 等效角速度 ~90~200°/s (受击急转 260~380°/s)
const SOUND_TURN_MIN: f32 = 0.30;
const SOUND_TURN_MAX: f32 = 0.70;
/// 瞥完停留 (s)
const SOUND_HOLD_MIN: f32 = 0.20;
const SOUND_HOLD_MAX: f32 = 0.55;
/// 目标角误差 (±度): 听声辨位是「大概那边」, 不是自瞄
const SOUND_YAW_ERR: f32 = 14.;
const SOUND_PITCH_ERR: f32 = 5.;
/// 只看个大概: 只转差角的 55%~95%, 不点对点锁死
const SOUND_LOOK_FRAC_MIN: f32 = 0.55;
const SOUND_LOOK_FRAC_MAX: f32 = 0.95;
/// 一次「听声回头」做完后的冷却 (s): 冷却内不复锁 (v5.1.1 修: 连发枪声会把镜头反复拉回 → 像锁 + 抽帧)
const SOUND_COOLDOWN_MIN: f32 = 1.2;
const SOUND_COOLDOWN_MAX: f32 = 2.6;

/// v5.1.1 听枪声辨位: 扫敌方玩家「最近开火」(m_lastFiredTime), 没打中我也算。
/// 拟人化: 概率响应 + 0.50~1.15s 反应 + 误差角 + 只看个大概 + 缓入缓出转头 + 冷却期不复锁。
pub(super) fn update_sound_react(
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    now: f32,
    origin: Vector3,
    team: i32,
    cur_angles: Vector3,
) {
    // 受击急转窗口内不抢 (打中永远更快)
    if now < local_data.react_until && now - local_data.react_start >= local_data.react_delay {
        return;
    }
    // v5.1.1: 这一眼还在看 / 刚看完在冷却 → 不重新起反应
    // (v5.1 的坑: 连发枪声每次重置 sound_start+delay → 视角走走停停 = 镜头抽帧 + 一直锁着 shooter)
    if now < local_data.sound_until || now < local_data.sound_cool_until {
        return;
    }

    let mut best: Option<(f32, usize, Vector3, f32, f32)> = None;
    for e in enemy_player_iterator(team, helper) {
        let fired = e.base.m_lastFiredTime;
        if fired <= 0. || fired <= local_data.heard_fire + 0.05 {
            continue; // 老枪声 / 同一次开火已经听过
        }
        let ago = now - fired;
        if !(0. ..=SOUND_SHOT_WINDOW).contains(&ago) {
            continue;
        }
        let mut ev = Vector3::ZERO;
        let ep = unsafe { *e.get_origin(&mut ev) };
        let d = distance(origin, ep);
        if d > SOUND_HEAR_RANGE {
            continue;
        }
        let score = (SOUND_HEAR_RANGE - d) + (SOUND_SHOT_WINDOW - ago) * 1500.;
        let idx = get_player_index(e);
        if best.map(|(bs, _, _, _, _)| score > bs).unwrap_or(true) {
            best = Some((score, idx, ep, fired, d));
        }
    }

    let Some((_, idx, pos, fired, d)) = best else {
        return;
    };
    local_data.heard_fire = fired;

    let mut rng = thread_rng();
    // 近处更容易「听见」; 远处可能压根没在意
    let near = 1.0 - (d / SOUND_HEAR_RANGE).clamp(0., 1.);
    let chance = SOUND_CHANCE_FAR + (SOUND_CHANCE_NEAR - SOUND_CHANCE_FAR) * near;
    if !rng.gen_bool(chance as f64) {
        local_data.sound_cool_until = now + rng.gen_range(0.25..0.70); // 这次没理, 别马上又掷一次
        return;
    }

    // 目标角 = 当前视角 + 朝声源的差角 × 只看个大概的比例 + 误差
    let want = look_at(origin, pos);
    let frac: f32 = rng.gen_range(SOUND_LOOK_FRAC_MIN..SOUND_LOOK_FRAC_MAX);
    let yaw_err: f32 = rng.gen_range(-SOUND_YAW_ERR..SOUND_YAW_ERR);
    let pitch_err: f32 = rng.gen_range(-SOUND_PITCH_ERR..SOUND_PITCH_ERR);
    let span_yaw = wrap_yaw_delta(want.y - cur_angles.y) * frac + yaw_err;
    let span_pitch = ((want.x - cur_angles.x) * frac + pitch_err).clamp(-45., 45.);

    local_data.sound_idx = idx;
    local_data.sound_pos = pos;
    local_data.sound_yaw0 = cur_angles.y;
    local_data.sound_pitch0 = cur_angles.x;
    local_data.sound_span_yaw = span_yaw;
    local_data.sound_span_pitch = span_pitch;
    local_data.sound_dur = rng.gen_range(SOUND_TURN_MIN..SOUND_TURN_MAX);
    local_data.sound_delay = rng.gen_range(SOUND_DELAY_MIN..SOUND_DELAY_MAX);
    local_data.sound_start = now;
    local_data.sound_until = now
        + local_data.sound_delay
        + local_data.sound_dur
        + rng.gen_range(SOUND_HOLD_MIN..SOUND_HOLD_MAX);
    local_data.sound_cool_until =
        local_data.sound_until + rng.gen_range(SOUND_COOLDOWN_MIN..SOUND_COOLDOWN_MAX);

    // 限频观测 (≤1 条/2s): 判活「听声是否真触发」
    {
        use std::sync::atomic::{AtomicI32, Ordering};
        static LAST_MS: AtomicI32 = AtomicI32::new(-100000);
        let ms = (now * 1000.) as i32;
        if ms - LAST_MS.load(Ordering::Relaxed) > 2000 {
            LAST_MS.store(ms, Ordering::Relaxed);
            log::info!(
                "TF2BOT sound react: heard shot idx={} delay={:.2}s turn={:.2}s dyaw={:.0} d={:.0}",
                idx,
                local_data.sound_delay,
                local_data.sound_dur,
                span_yaw,
                d
            );
        }
    }
}

/// v4.6 受击急转: 0.16~0.28s 拟人反应延迟后强制反打 (精确归因 dmg:victim:attacker + 掉血兜底)
pub(super) fn update_damage_react(
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    my_index: usize,
    hp: i32,
    now: f32,
    origin: Vector3,
    player: &mut CPlayer,
) -> Option<usize> {
    let hints = script_aggro_hints(now);
    let mut att: Option<usize> = None;
    for (hk, hidx, hval) in hints.tokens.iter() {
        if *hk == 5 && *hidx == my_index && *hval >= 0 {
            att = Some(*hval as usize);
        }
    }
    if att.is_none() && hp < local_data.dmg_hp_prev - 3 {
        // 兜底: 没有归因通道时, 找"背后/侧后"最近的敌人
        let mut vv = Vector3::ZERO;
        let vang = unsafe { *(helper.sv_funcs.view_angles)(player, &mut vv) };
        let mut best: Option<(f32, usize)> = None;
        for e in enemy_player_iterator(player.m_iTeamNum, helper) {
            let mut ev = Vector3::ZERO;
            let ep = unsafe { *e.get_origin(&mut ev) };
            let d = distance(origin, ep);
            if d > 1200. {
                continue;
            }
            let dir = (ep.y - origin.y).atan2(ep.x - origin.x).to_degrees();
            let off = wrap_yaw_delta(dir - vang.y).abs();
            if off < 100. {
                continue;
            }
            let sc = 1200. - d + off * 2.;
            if best.map(|(bs, _)| sc > bs).unwrap_or(true) {
                best = Some((sc, get_player_index(e)));
            }
        }
        att = best.map(|(_, i)| i);
    }
    local_data.dmg_hp_prev = hp;
    if let Some(a) = att {
        if local_data.react_until <= now || local_data.react_idx != a {
            // v6.1: 受击反应延迟换预设 (旧 0.16 + 0..0.12)
            let pr = super::v60_apply::preset();
            let rj = (pr.pilot_hit_react_delay_max_s - pr.pilot_hit_react_delay_min_s).max(0.0);
            let jitter: f32 = if rj > 0.0 {
                thread_rng().gen_range(0. .. rj)
            } else {
                0.0
            };
            local_data.react_idx = a;
            local_data.react_start = now;
            // v7.4: 受击反应 0.09~0.14 → 0.04~0.09s, 并开 0.9s 压制窗 (立刻开火威慑)
            let _ = jitter;
            // v7.10 真人感: 受击回身 0.06~0.12s (人类下限)
            let _ = pr.pilot_hit_react_delay_min_s;
            local_data.react_delay = super::v710_apply::HIT_REACT_FLOOR
                + thread_rng().gen_range(0. .. 0.06);
            local_data.v73_suppress_until = now + 0.9;
            local_data.v77_boost_until = now + super::v710_apply::HIT_BOOST_S; // v7.7 受击爆发; v7.10 拉到 1.8s
            local_data.react_until = now + 2.8;
        }
    }
    if now < local_data.react_until && now - local_data.react_start >= local_data.react_delay {
        Some(local_data.react_idx)
    } else {
        None
    }
}

/// v4.6 泰坦用: 2s 内打我的人数 + 最近一个攻击者下标 (读 dmg: 提示)
pub(super) fn dmg_attackers_of(my_index: usize, now: f32) -> (u32, Option<usize>) {
    let hints = script_aggro_hints(now);
    let mut seen: Vec<usize> = Vec::new();
    let mut last: Option<usize> = None;
    for (hk, hidx, hval) in hints.tokens.iter() {
        if *hk == 5 && *hidx == my_index && *hval >= 0 {
            let a = *hval as usize;
            if !seen.contains(&a) {
                seen.push(a);
            }
            last = Some(a);
        }
    }
    (seen.len() as u32, last)
}

/// v5.3 (参考包 titan_threat_aggro v5.1): 2s 内打过我的攻击者下标表 (威胁仇恨按人计分用)
pub(super) fn dmg_attacker_list(my_index: usize, now: f32) -> Vec<usize> {
    let hints = script_aggro_hints(now);
    let mut seen: Vec<usize> = Vec::new();
    for (hk, hidx, hval) in hints.tokens.iter() {
        if *hk == 5 && *hidx == my_index && *hval >= 0 {
            let a = *hval as usize;
            if !seen.contains(&a) {
                seen.push(a);
            }
        }
    }
    seen
}

/// v4.6 泰坦用: 正在骑乘本队泰坦的铁驭下标 (读 rd: 提示)
pub(super) fn rodeo_riders_of(team: i32, now: f32) -> Vec<usize> {
    let hints = script_aggro_hints(now);
    let mut out = Vec::new();
    for (hk, hidx, hval) in hints.tokens.iter() {
        if *hk == 7 && *hval == team {
            out.push(*hidx);
        }
    }
    out
}

/// v4.6 榴弹弹道解算: 返回 (yaw_deg, pitch_deg, cook_s)。None = 不该丢(太近/太远/有墙)
pub(super) fn solve_grenade_ballistics(
    origin: Vector3,
    target: Vector3,
    tvel: Vector3,
    clearance: f32,
    is_frag: bool,
) -> Option<(f32, f32, f32)> {
    const G: f32 = 750.;
    const V0: f32 = 1150.;
    const FUSE: f32 = 3.5;
    if clearance < 140. {
        return None; // 面前 140u 内有墙/门框 -> 绝不丢, 防自爆
    }
    let raw = distance3(origin, target);
    if raw < 260. || raw > 1650. {
        return None;
    }
    let t_est = (raw / V0).clamp(0.25, 1.85);
    let px = target.x + tvel.x * t_est * 0.80;
    let py = target.y + tvel.y * t_est * 0.80;
    let pz = target.z + tvel.z * t_est * 0.35;
    let dx = px - origin.x;
    let dy = py - origin.y;
    let dz = pz - origin.z;
    let horiz = (dx * dx + dy * dy).sqrt().max(1.);
    let v2 = V0 * V0;
    let v4 = v2 * v2;
    let disc = v4 - G * (G * horiz * horiz + 2.0 * dz * v2);
    if disc < 0. {
        return None; // 超出射程 -> 取消投掷而不是乱丢脚下
    }
    let tan_theta = (v2 - disc.sqrt()) / (G * horiz);
    let theta = tan_theta.atan();
    let cos_t = theta.cos().max(0.15);
    let flight_t = horiz / (V0 * cos_t);
    let pitch = -theta.to_degrees().clamp(-48., 58.);
    let yaw = dy.atan2(dx).to_degrees();
    let cook = if is_frag {
        let jitter: f32 = thread_rng().gen_range(-0.14 .. 0.14);
        (FUSE - flight_t - 0.16 + jitter).clamp(0.20, 2.35)
    } else {
        0.
    };
    Some((yaw, pitch, cook))
}

pub(super) struct AntiTitanOut {
    pub state: u8,
    pub fwd: f32,
    pub side: f32,
    pub allow_fire: bool,
    pub want_mob: bool,
}

/// v4.6 / v5.2 铁驭反泰坦状态机
/// 状态: 0 安全→补一枪 / 1 被瞄准→走位(建筑掩体|泰坦死角) / 2 屋顶垂射 / 3 偷电池 / 4 紧急撤离 / 5 队友泰坦顶前面→放心输出
/// v5.2 坐标约定(修正): fwd > 0 = 沿「离泰坦」方向后退, fwd < 0 = 朝泰坦; side = 垂直侧移 (side_sign 定向)
pub(super) fn eval_pilot_anti_titan(
    origin: Vector3,
    titan: Vector3,
    titan_fwd: Vector3,
    hp_ratio: f32,
    titan_busy: bool,
    high_ground: bool,
    side_sign: f32,
    now: f32,
    last_poke: &mut f32,
    ally_tanking: bool,
    titan_has_los: bool,
) -> AntiTitanOut {
    let dx = origin.x - titan.x;
    let dy = origin.y - titan.y;
    let hdist = (dx * dx + dy * dy).sqrt().max(1.);
    let dist = distance3(origin, titan);
    let flen = (titan_fwd.x * titan_fwd.x + titan_fwd.y * titan_fwd.y).sqrt().max(1.);
    let cos_front = (dx / hdist) * (titan_fwd.x / flen) + (dy / hdist) * (titan_fwd.y / flen);
    let in_front = cos_front > 0.78;
    let in_blind = cos_front < -0.25;

    // 0) v5.2: 队友泰坦顶在前面 → 放心输出 (不必躲, 站住持续开火)
    if ally_tanking {
        let fwd = if dist < 420. {
            0.45
        } else if dist > 1000. {
            -0.25
        } else {
            0.0
        };
        return AntiTitanOut {
            state: 5,
            fwd,
            side: side_sign * 0.85,
            allow_fire: true,
            want_mob: false,
        };
    }
    // 1) 紧急撤离: 残血 / 正面贴脸
    if hp_ratio < 0.45 || (in_front && dist < 420.) {
        return AntiTitanOut {
            state: 4,
            fwd: 0.85,
            side: side_sign * 0.80,
            allow_fire: false,
            want_mob: true,
        };
    }
    // 2) 偷电池: 死角里 + 血够
    if (in_blind || titan_busy) && dist < 520. && hp_ratio >= 0.60 {
        return AntiTitanOut {
            state: 3,
            fwd: -1.0,
            side: side_sign * 0.25,
            allow_fire: false,
            want_mob: true,
        };
    }
    // 3) 高台垂射 (它在下面打不到)
    if (origin.z - titan.z) >= 180. && high_ground {
        let ready = (now - *last_poke) >= 2.0;
        if ready {
            *last_poke = now;
        }
        return AntiTitanOut {
            state: 2,
            fwd: if ready { -0.15 } else { 0.55 },
            side: side_sign * 0.65,
            allow_fire: ready,
            want_mob: false,
        };
    }
    // 4) v5.2: 被泰坦瞄着(锥内 + 它看得见我) → 先走位: 去建筑掩体 或 钻泰坦死角, 不开火
    if in_front && titan_has_los {
        return AntiTitanOut {
            state: 1,
            fwd: 0.35,
            side: side_sign * 0.60,
            allow_fire: false,
            want_mob: dist < 900.,
        };
    }
    // 5) v5.2: 已安全 (它没瞄我 / 掩体断了它视线) → 反泰坦武器补一枪 (单发, 1.6s)
    let can_poke = (now - *last_poke) >= 1.6;
    if can_poke {
        *last_poke = now;
    }
    AntiTitanOut {
        state: 0,
        fwd: if in_blind { -0.25 } else { 0.20 },
        side: side_sign * 0.90,
        allow_fire: can_poke,
        want_mob: false,
    }
}

// ================= v47: 高精度静态机动表 (禁跳格 / 膝高障碍 / 滑铲跳直线段) =================

#[derive(Default)]
struct MobTables {
    map: String,
    nojump: std::collections::HashSet<(i32, i32, i32)>,
    steps: std::collections::HashMap<(i32, i32, i32), u8>,
    lanes: std::collections::HashMap<(i32, i32, i32), u8>,
}

struct MobProbe {
    no_jump: bool,
    step_mask: u8,
    lane_dir: u8,
}

/// v5.8: 地图包围盒 (世界单位, 取自 mobility 量化格的 J/S/H 行) → 换线学习分带用
pub(super) fn map_bbox(mapname: &str) -> Option<(f32, f32, f32, f32)> {
    use parking_lot::Mutex;
    use std::sync::OnceLock;
    static CACHE: OnceLock<Mutex<(String, Option<(f32, f32, f32, f32)>)>> = OnceLock::new();
    let m = CACHE.get_or_init(|| Mutex::new((String::new(), None)));
    let mut g = m.lock();
    if g.0 != mapname && !mapname.is_empty() {
        g.0 = mapname.to_string();
        g.1 = None;
        let mut bases: Vec<String> = vec![
            "R2Northstar/tf2bot_mobility".to_string(),
            "Titanfall2/R2Northstar/tf2bot_mobility".to_string(),
        ];
        if let Ok(dir) = std::env::var("TF2BOT_MOBILITY_DIR") {
            bases.push(dir);
        }
        'outer: for b in &bases {
            let p = format!("{}/{}.txt", b, mapname);
            if let Ok(txt) = std::fs::read_to_string(&p) {
                let (mut x0, mut x1) = (f32::MAX, f32::MIN);
                let (mut y0, mut y1) = (f32::MAX, f32::MIN);
                for line in txt.lines() {
                    let mut it = line.split_whitespace();
                    let kind = it.next().unwrap_or("");
                    if !matches!(kind, "J" | "S" | "H") {
                        continue;
                    }
                    let ax: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-999999);
                    let ay: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-999999);
                    if ax <= -999999 || ay <= -999999 {
                        continue;
                    }
                    let x = ax as f32 * 60.0;
                    let y = ay as f32 * 60.0;
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                }
                if x1 > x0 && y1 > y0 {
                    g.1 = Some((x0, x1, y0, y1));
                }
                break 'outer;
            }
        }
    }
    g.1
}

/// v47: 按地图名懒加载 tf2bot_mobility/<map>.txt (60u 量化格), 再按当前坐标查三张表
fn mob_probe(mapname: &str, origin: Vector3) -> MobProbe {
    use parking_lot::Mutex;
    use std::sync::OnceLock;
    static TABLES: OnceLock<Mutex<MobTables>> = OnceLock::new();
    let m = TABLES.get_or_init(|| Mutex::new(MobTables::default()));
    let mut g = m.lock();
    if g.map != mapname && !mapname.is_empty() {
        g.map = mapname.to_string();
        g.nojump.clear();
        g.steps.clear();
        g.lanes.clear();
        // v5.3.1 (开源清理): 不再写死个人路径 —— 前两条走游戏目录相对路径,
        // 额外搜索目录用环境变量 TF2BOT_MOBILITY_DIR 指定 (放 data/mobility 烘焙表即可)
        let mut bases: Vec<String> = vec![
            "R2Northstar/tf2bot_mobility".to_string(),
            "Titanfall2/R2Northstar/tf2bot_mobility".to_string(),
        ];
        if let Ok(d) = std::env::var("TF2BOT_MOBILITY_DIR") {
            bases.push(d);
        }
        for b in &bases {
            let p = format!("{}/{}.txt", b, mapname);
            if let Ok(txt) = std::fs::read_to_string(&p) {
                for line in txt.lines() {
                    let mut it = line.split_whitespace();
                    let kind = it.next().unwrap_or("");
                    let ax: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-999999);
                    let ay: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-999999);
                    let az: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(-999999);
                    let ex: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                    match kind {
                        "J" => {
                            g.nojump.insert((ax, ay, az));
                        }
                        "S" => {
                            g.steps.insert((ax, ay, az), ex as u8);
                        }
                        "H" => {
                            g.lanes.insert((ax, ay, az), ex as u8);
                        }
                        _ => {}
                    }
                }
                break;
            }
        }
    }
    let cell = (
        (origin.x / 60.0).floor() as i32,
        (origin.y / 60.0).floor() as i32,
        (origin.z / 60.0).floor() as i32,
    );
    MobProbe {
        no_jump: g.nojump.contains(&cell),
        step_mask: g.steps.get(&cell).copied().unwrap_or(0),
        lane_dir: g.lanes.get(&cell).copied().unwrap_or(255),
    }
}
