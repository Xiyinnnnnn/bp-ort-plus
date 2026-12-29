//! v3.9.3 泰坦专属战斗 (与铁驭 basic_combat 分开)
//! 泰坦和铁驭完全不是一个打法: 有射程保持(远距退/近距退)、无跳跃/滑铲/抖步、武器/技能轮转、慢而稳的瞄准。
use rand::{Rng, thread_rng};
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
    navmesh::metrics as nav_metrics,
    utils::{get_ents_by_class_name, get_net_var, get_weaponx_name, lookup_ent},
};

use super::titan_playbooks::{PbIn, step_playbook};
use super::titan_v493::{
    target_aim_height_offset, titan_los_threshold, titan_target_score, TitanTargetKind,
};
use super::titan_v501::{
    monarch_wants_disembark, pick_sticky_target, step_titan_base, BaseDecision, BaseIn,
    EnemyShieldKind,
};
use super::titan_v502::{step_trio_boost, TrioBoostIn};
use super::titan_v51::{
    get_legion_aim_tuning, pick_highest_threat_target_ex_v714, step_no_standoff_and_anti_static,
    titan_class_str, ThreatCandidate, ThreatEntityKind,
};
use super::titan_v52::{
    assign_titan_squad_role, attacker_eye_pos, compute_titan_role_move_goal,
    safe_rocket_arc_pitch, target_center_pos, TitanSquadRole,
};
use super::titan_v53::{
    decide_purposeful_titan_move, enforce_northstar_railgun_charge, on_titan_battery_stolen,
    step_reclaim_stolen_battery, KiteReason, ReclaimBatteryPhase,
};
use super::v57_apply::TitanV57Ctx;
use super::basic_combat::{
    dmg_attacker_list, dmg_attackers_of, engage_watchdog, find_closest_battery,
    find_closest_hardpoint, human_aim, rodeo_riders_of, titan_engagement_range,
    update_damage_react,
};
use crate::bots::{BotData, BotShared, cmds_helper::CUserCmdHelper, cmds_utils::*};

const TITAN_TARGET_SNAP_EXTENTS: Vector3 = Vector3::new(260., 260., 560.);
const TITAN_TARGET_MAX_SNAP: f32 = 320.;
const TITAN_TARGET_CHECK_SECONDS: f32 = 0.25;

pub(super) fn titan_combat(
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    _sim_type: i32,
    local_data: &mut BotData,
    _shared_data: &mut BotShared,
) -> CUserCmd {
    let mut v = Vector3::ZERO;
    let v = &mut v;
    let origin = unsafe { *player.get_origin(v) };
    let team = player.m_iTeamNum;
    let own_titan_class = get_player_titan_class(player).unwrap_or_default();
    local_data.titan = own_titan_class; // v4.22: human_aim 靠它取泰坦专属感知参数

    // v5.3 (参考包 titan_roles_and_push_combat v5.2): 六团队角色 (按机体 + 槽位稳定分配, 换机才重算)
    if local_data.titan_role.is_none() || local_data.titan_role_class != Some(own_titan_class) {
        let slot = get_player_index(player) % 6;
        let r = assign_titan_squad_role(titan_class_str(own_titan_class), slot);
        local_data.titan_role = Some(r);
        local_data.titan_role_class = Some(own_titan_class);
        log::info!(
            "TF2BOT titan role: class={} slot={} role={:?}",
            titan_class_str(own_titan_class),
            slot,
            r
        );
    }
    let my_role = local_data.titan_role.unwrap_or(TitanSquadRole::SquadPair);

    // v4.15: 每 tick 血量比例 / 衰减承伤 (事件驱动技能与回缩的输入)
    let now_t = helper.globals.curTime;
    // v4.18b: 下机捡电池窗口过期就清掉 (已回机 / 超时)
    if local_data.battery_run_until > 0.0 && now_t > local_data.battery_run_until {
        local_data.battery_run_until = 0.0;
    }
    let hp_ratio = (player.m_iHealth as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
    if local_data.titan_hp_prev <= 0.0 {
        local_data.titan_hp_prev = hp_ratio;
    }
    let hp_drop = (local_data.titan_hp_prev - hp_ratio).max(0.0);
    local_data.titan_hp_prev = hp_ratio;
    local_data.titan_recent_dmg = (local_data.titan_recent_dmg * 0.97 + hp_drop * 4.0).min(1.0);

    // v4.18 (参考包 v4.7) 泰坦积极反击: 受击归因 (dmg:victim:attacker + 掉血兜底)
    // → 0.16~0.28s 拟人反应延迟后开出 CounterAttack 窗口 (强制转身反打)
    let my_idx_t = get_player_index(player);
    if let Some(aidx) = update_damage_react(
        local_data,
        helper,
        my_idx_t,
        player.m_iHealth,
        now_t,
        origin,
        player,
    ) {
        local_data.titan_counter_idx = aidx;
        if now_t >= local_data.titan_counter_cd {
            // 反击 burst 0.95s, 之后至少 0.55s 回落到探头换血 → 反击 / 换血 有节奏地交替
            local_data.titan_counter_until = now_t + 0.95;
            local_data.titan_counter_cd = now_t + 1.5;
            local_data.titan_duel_phase = 4; // CounterAttack
            local_data.titan_phase_until = now_t; // 立刻换摆步方向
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
            true,
            true, // v4.22: titan_mode (泰坦视锥 80/55 + LOS 放宽)
        )
        .map(|(player, should_shoot)| ((*player.get_origin(v), player), should_shoot))
        .or_else(|| {
            // v4.22 (参考包 v4.9.1): 泰坦全目标回退池 — 敌泰坦 / 铁驭 / NPC 按分数挑, 不再只会「打最近的」
            titan_fallback_target(
                origin,
                team,
                get_player_index(player),
                helper,
                helper.globals.curTime,
                local_data,
            )
            .map(|(pos, pl, shoot)| ((pos, pl), shoot))
        })
    };

    // v5.0.1 (参考包 titan_base_instinct v5.0 Layer 0): 目标黏性锁 1.25s —— 多泰坦围攻不切人不晃动
    {
        let best_idx = target.as_ref().map(|((_, pl), _)| get_player_index(*pl));
        let locked_alive = local_data
            .titan_base
            .locked_target_idx
            .map(|i| {
                unsafe { (helper.sv_funcs.get_player_by_index)(i as i32 + 1).as_ref() }
                    .map(|p| p.m_iHealth > 0 && p.m_iTeamNum != team)
                    .unwrap_or(false)
            })
            .unwrap_or(false);
        if let Some(si) =
            pick_sticky_target(&mut local_data.titan_base, now_t, best_idx, locked_alive)
        {
            if Some(si) != best_idx {
                if let Some(p) =
                    unsafe { (helper.sv_funcs.get_player_by_index)(si as i32 + 1).as_mut() }
                {
                    if p.m_iHealth > 0 && p.m_iTeamNum != team {
                        let mut pv = Vector3::ZERO;
                        let pos = unsafe { *p.get_origin(&mut pv) };
                        let is_t =
                            unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(p)) };
                        let aim =
                            Vector3::new(pos.x, pos.y, pos.z + target_aim_height_offset(is_t));
                        let eye = attacker_eye_pos([origin.x, origin.y, origin.z], true);
                        let (frac, _) =
                            view_rate(helper, Vector3::new(eye[0], eye[1], eye[2]), aim, p, false);
                        let los = frac >= titan_los_threshold(is_t);
                        target = Some(((pos, p), los));
                    }
                }
            }
        }
    }

    // v4.18: 反击窗口内强制把"刚打我的人"设为目标 (看不见也转身打回去)
    if now_t < local_data.titan_counter_until {
        let aidx = local_data.titan_counter_idx;
        if let Some(pa) = unsafe { (helper.sv_funcs.get_player_by_index)(aidx as i32 + 1).as_mut() } {
            if pa.m_iTeamNum != team && pa.m_iHealth > 0 {
                let mut av = Vector3::ZERO;
                let ap = unsafe { *pa.get_origin(&mut av) };
                if distance(origin, ap) < 2400. {
                    target = Some(((ap, pa), true));
                }
            }
        }
    }

    let mut cmd = CUserCmd::new_basic_move(Vector3::ZERO, 0, helper);
    // v4.19: 七泰坦剧本本次 tick 是否接管 / 停火门控 / 抬头角
    let mut pb_active = false;
    let mut pb_suppress = false;
    let mut pb_arc_pitch = 0.0f32;
    let mut boost_active = false; // v5.0.2: 三机 (离子/烈焰/浪人) 由 TrioBoost 接管
    // v5.3.5: 北极星蓄力覆写要最后一步跑 → 把「有没有视线 / 多远」带出目标分支
    let mut ns_has_los = false;
    let mut ns_target_dist = f32::MAX;
    let mut ns_target_pos: Option<Vector3> = None; // v5.6: 北极星找枪线要目标点
    // v5.7 完整合并包: 泰坦侧上下文 (读盾/团队配合/核爆/蹲射), 末尾交给 v57_apply 统一结算
    let mut v57_ctx = TitanV57Ctx::default();

    if let Some(((target, target_player), should_shoot)) = target {
        let enemy_is_titan =
            unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&mut CBaseEntity>(target_player)) };
        // v5.3 (参考包 titan_ray_and_aim_audit v5.2): 目标质心 — 泰坦躯干 +95u / 铁驭胸口 +36u
        let tgt_center = target_center_pos([target.x, target.y, target.z], enemy_is_titan, false);
        let mut aim_target = Vector3::new(tgt_center[0], tgt_center[1], tgt_center[2]);

        if should_shoot {
            local_data.seen_time = helper.globals.curTime;
            local_data.seen_pos = aim_target;
        }

        // 目标可达性: 泰坦车体进不了小房间 → 只在外面对着打不往里开
        if helper.globals.curTime >= local_data.next_titan_target_check {
            local_data.next_titan_target_check = helper.globals.curTime + TITAN_TARGET_CHECK_SECONDS;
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
            }
        }

        // ---- v4.15 (包 v4.5/.1/.2/.3): 泰坦主动战斗 —— 废除 ZERO 罚站 / 门口灌火力 / 事件驱动 ----
        let target_distance = distance(origin, target);
        ns_has_los = should_shoot;
        ns_target_dist = target_distance;
        ns_target_pos = Some(aim_target);
        // v5.7: 上下文快照 (下面各层只读不改)
        v57_ctx = TitanV57Ctx {
            target_pos: Some(aim_target),
            target_is_titan: enemy_is_titan,
            enemy_titan_class: if enemy_is_titan {
                Some(get_player_titan_class(target_player).unwrap_or_default())
            } else {
                None
            },
            enemy_hp_ratio: (target_player.m_iHealth as f32
                / target_player.m_iMaxHealth.max(1) as f32)
                .clamp(0.0, 1.0),
            target_dist: target_distance,
            has_los: should_shoot,
            landed: false,
        };
        // v5.3 (参考包 legion_aim_and_no_standoff v5.1): 军团开火锥角 8.5° → 3.6~4.6° 动态 (远/近 + 打铁驭)
        local_data.titan_aim_cone = if own_titan_class == TC::Legion {
            get_legion_aim_tuning(
                target_distance,
                !enemy_is_titan,
                now_t >= local_data.titan_powershot_next,
            )
            .fire_cone_deg
        } else {
            0.0
        };
        let desired_range = titan_engagement_range(own_titan_class, enemy_is_titan);

        if !local_data.titan_target_ok {
            // v4.5.2 门口灌火力: 绝不硬钻小房间/窄门, 门外 380~650u 横移 + 朝门口压制
            if local_data.titan_unreach_since <= 0.0 {
                local_data.titan_unreach_since = now_t;
            }
            if now_t >= local_data.titan_phase_until {
                local_data.titan_move_dir = if local_data.titan_move_dir >= 0.0 { -1.0 } else { 1.0 };
                local_data.titan_phase_until = now_t + 1.05;
            }
            let side = local_data.titan_move_dir * 0.85;
            let fwd = if target_distance < 380.0 {
                -0.70
            } else if target_distance > 650.0 {
                0.55
            } else {
                0.0
            };
            cmd.move_ = Vector3::new(fwd, side, 0.0);
            if fwd < -0.2 {
                cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
                cmd.buttons &= !(Action::Forward as u32 | Action::Walk as u32);
            } else if fwd > 0.2 {
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                cmd.buttons &= !(Action::Back as u32 | Action::Walk as u32);
            } else {
                cmd.buttons &= !(Action::Forward as u32 | Action::Back as u32 | Action::Walk as u32);
            }
            cmd.buttons |= Action::Attack as u32;
            let ord_cd = match own_titan_class {
                TC::Scorch => 2.0,
                TC::Northstar => 3.5,
                TC::Ronin => 3.0,
                TC::Tone => 2.5,
                TC::Ion => 2.8,
                _ => 3.2,
            };
            if now_t >= local_data.titan_ord2_next {
                cmd.buttons |= Action::OffHand0 as u32;
                local_data.titan_ord2_next = now_t + ord_cd;
            }
            if now_t - local_data.titan_unreach_since >= 2.2 {
                // 灌了 2.2s 还没逼出来: 重置窗口, 继续横移压制 (不站死)
                nav_metrics::bump(&nav_metrics::NAV_TITAN_UNREACHABLE);
                local_data.titan_unreach_since = now_t;
            }
        } else {
            local_data.titan_unreach_since = 0.0;

            // ===== v4.19 (参考包 v4.9 七大泰坦社区连招): 每机一体「起手 -> 连招 -> 收手」剧本 =====
            let tnow = now_t;
            let enemy_class = get_player_titan_class(target_player).unwrap_or_default();
            let enemy_hp_ratio =
                (target_player.m_iHealth as f32 / target_player.m_iMaxHealth.max(1) as f32)
                    .clamp(0.0, 1.0);
            let countering = tnow < local_data.titan_counter_until;
            let enemy_doomed = enemy_is_titan && enemy_hp_ratio < 0.28;

            // v4.18b 保留 (参考包 v4.7): 安全窗口人机分离下机捡电池
            // 电池贴脸(<220u) + 敌泰坦 >820u(或没有) + 450u 内无敌方铁驭 + 血 25~78% + 不在反击窗口
            // v5.0.1 (参考包 monarch_split_battery): 帝王放宽触发 —— 血<75% + 电池<750u + 敌泰坦>680u, CD 25s
            let is_monarch_here = matches!(own_titan_class, TC::Monarch);
            let bat_max = if is_monarch_here { 750.0 } else { 220.0 };
            let hp_need = if is_monarch_here { 0.75 } else { 0.78 };
            if hp_ratio < hp_need && !countering && tnow >= local_data.titan_disembark_cd {
                let bat_near = find_closest_battery(origin, helper, local_data)
                    .map(|bp| distance(origin, bp))
                    .filter(|d| *d < bat_max);
                if bat_near.is_some() && hp_ratio > 0.25 {
                    let enemy_titan_d = if enemy_is_titan {
                        target_distance
                    } else {
                        let mut m = f32::MAX;
                        for t in enemy_titan_iterator(helper, team) {
                            let mut tv = Vector3::ZERO;
                            let tp = unsafe { *t.get_origin(&mut tv) };
                            m = m.min(distance(origin, tp));
                        }
                        m
                    };
                    let mut enemy_pilot_d = f32::MAX;
                    for e in enemy_player_iterator(team, helper) {
                        if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) } {
                            continue;
                        }
                        let mut ev = Vector3::ZERO;
                        let ep = unsafe { *e.get_origin(&mut ev) };
                        enemy_pilot_d = enemy_pilot_d.min(distance(origin, ep));
                    }
                    let go = if is_monarch_here {
                        monarch_wants_disembark(hp_ratio, bat_near, None, enemy_titan_d)
                            && enemy_pilot_d > 450.0
                    } else {
                        enemy_titan_d > 820.0 && enemy_pilot_d > 450.0
                    };
                    if go {
                        cmd.buttons |= Action::Use as u32; // 下机 (铁驭跑腿由 battery_run_pilot 接管)
                        local_data.titan_disembark_cd = if is_monarch_here { tnow + 25.0 } else { tnow + 12.0 };
                        local_data.battery_run_until = tnow + 9.0;
                    }
                }
            }

            // Tone 叠锁 / 浪人铅弹: 目标血量比上一 tick 下降 = 这一 tick 打中了
            let landed = local_data.titan_enemy_hp_prev > 0.0
                && enemy_hp_ratio < local_data.titan_enemy_hp_prev - 0.0005;
            v57_ctx.landed = landed; // v5.7 读盾近似要用
            local_data.titan_enemy_hp_prev = enemy_hp_ratio;

            // 剧本输入近似: 敌方高爆发开火 = 高爆发机体 + 正在朝我们开火 (引擎没暴露漩涡盾状态)
            let enemy_high_burst = enemy_is_titan
                && matches!(enemy_class, TC::Legion | TC::Tone | TC::Northstar | TC::Ion)
                && should_shoot;
            let pb_dt = if local_data.titan_pb_t > 0.0 {
                (tnow - local_data.titan_pb_t).clamp(0.004, 0.033)
            } else {
                0.016
            };
            local_data.titan_pb_t = tnow;
            let core_ready = tnow >= local_data.titan_core_next;
            // v5.0.2 (参考包 ion/scorch/ronin boost): 三机走专项增强层, 其余四机保持 v4.19 七泰坦剧本
            let trio_boost_on = matches!(own_titan_class, TC::Ion | TC::Scorch | TC::Ronin);
            let enemy_burst_incoming = enemy_is_titan
                && matches!(enemy_class, TC::Legion | TC::Tone | TC::Northstar)
                && should_shoot;
            let mut boost_aim_behind = false;
            let (mut pb_buttons, pb_hold_zoom, pb_want_nuke, pb_move): (u32, bool, bool, [f32; 2]) =
                if trio_boost_on {
                    let b = step_trio_boost(
                        &mut local_data.titan_boost,
                        &TrioBoostIn {
                            class: own_titan_class,
                            now: tnow,
                            dt: pb_dt,
                            enemy_dist: target_distance,
                            enemy_hp_ratio,
                            enemy_is_pilot: !enemy_is_titan,
                            enemy_burst_incoming,
                            enemy_shield_down: true, // 引擎无护盾 API → 恒真 (非漩涡盾)
                            enemy_using_wall: enemy_is_titan && enemy_class == TC::Tone,
                            is_doomed: hp_ratio < 0.28,
                            has_nuke_eject: hp_ratio < 0.28,
                            core_ready,
                            recent_damage: local_data.titan_recent_dmg,
                            landed_shot_this_tick: landed,
                        },
                    );
                    pb_suppress = b.suppress_primary_fire;
                    boost_aim_behind = b.aim_slightly_behind_target;
                    boost_active = true;
                    (b.buttons, false, b.want_nuke_eject, b.move_vec)
                } else {
                    let pb = step_playbook(
                        &mut local_data.titan_pb,
                        &PbIn {
                            class: own_titan_class,
                            now: tnow,
                            dt: pb_dt,
                            hp_ratio,
                            is_doomed: hp_ratio < 0.28,
                            has_nuke_eject: hp_ratio < 0.28,
                            core_ready,
                            enemy_dist: target_distance,
                            enemy_is_doomed: enemy_doomed,
                            enemy_is_ion_vortex: false,
                            enemy_high_burst_fire: enemy_high_burst,
                            recent_damage: local_data.titan_recent_dmg,
                            landed_primary_hit: landed,
                            seed: thread_rng().gen_range(0u32..u32::MAX),
                        },
                    );
                    pb_suppress = pb.suppress_primary_fire;
                    pb_arc_pitch = pb.arc_pitch_deg;
                    (pb.buttons, pb.hold_zoom, pb.want_nuke_eject, pb.move_vec)
                };
            pb_active = true;
            if pb_buttons & (Action::OffHand4 as u32) != 0 && core_ready {
                local_data.titan_core_next = tnow + 8.0; // 大招节奏, 防每 tick 连按
            }
            if pb_buttons & (Action::Dodge as u32) != 0 {
                local_data.last_dodge = tnow;
            }
            if boost_aim_behind {
                // v5.0.2 烈焰「毒气罐封退路」: 水平方向把瞄准点沿 origin→target 外推 220u
                let mut dx = target.x - origin.x;
                let mut dy = target.y - origin.y;
                let l = (dx * dx + dy * dy).sqrt();
                if l > 1.0 {
                    dx /= l;
                    dy /= l;
                }
                aim_target = Vector3::new(target.x + dx * 220.0, target.y + dy * 220.0, aim_target.z);
            }

            // ===== v5.0.1 Layer 0: 全泰坦基础性格 (护盾反制矩阵 / 开火承诺 / 稳定横移) =====
            // 引擎无护盾状态 API → 按敌机型号 + 距离近似: Tone 粒子墙 / 军团枪盾 / 烈焰热能盾
            let shield_kind = if enemy_is_titan
                && matches!(enemy_class, TC::Tone | TC::Legion)
                && target_distance < 1000.0
            {
                EnemyShieldKind::DeployableWall
            } else if enemy_is_titan && enemy_class == TC::Scorch && target_distance < 520.0 {
                EnemyShieldKind::FlameShield
            } else {
                EnemyShieldKind::None
            };
            let atk_cnt_now = dmg_attackers_of(get_player_index(player), now_t).0;
            let base_out = step_titan_base(
                &mut local_data.titan_base,
                &BaseIn {
                    class: own_titan_class,
                    now: tnow,
                    hp_ratio,
                    enemy_dist: target_distance,
                    enemy_shield: shield_kind,
                    attackers_count: atk_cnt_now as usize,
                    has_los: should_shoot,
                },
            );
            let final_move = if base_out.decision == BaseDecision::CommitFirePrimary {
                // v5.3.5 (参考包 titan_los_break_kite): 横移不再吃定时器, 由「有没有掩体能断线」决定
                let amp = pb_move[1].abs().clamp(0.35, 0.95);
                if base_out.allow_primary_fire && should_shoot {
                    pb_suppress = false; // 开火承诺: 有视线就绝不被多敌/拉扯清掉 Attack
                }
                let (lb, rb) = kite_cover_flags(helper, player, origin, target);
                let kite = decide_purposeful_titan_move(
                    titan_class_str(own_titan_class),
                    should_shoot,
                    !enemy_is_titan,
                    enemy_is_titan,
                    target_distance,
                    hp_ratio,
                    pb_suppress || matches!(own_titan_class, TC::Northstar),
                    local_data.titan_recent_dmg > 0.14,
                    lb,
                    rb,
                );
                if kite.reason != KiteReason::PeekOutFire
                    || kite.move_vec[1].abs() > 0.01
                    || kite.move_vec[0] < 0.2
                {
                    [pb_move[0], kite.move_vec[1]]
                } else {
                    [pb_move[0], local_data.titan_base.strafe_dir * amp]
                }
            } else {
                // 保命 / 破盾: Layer 0 决定走位, Layer 1 的技能键保留, Attack 由本层门控
                pb_buttons = (pb_buttons & !(Action::Attack as u32))
                    | (base_out.buttons
                        & !(Action::Forward as u32 | Action::Back as u32 | Action::Speed as u32));
                pb_suppress = !base_out.allow_primary_fire;
                if own_titan_class == TC::Tone {
                    // v5.1.1 Tone: 破盾/侧绕时仍按剧本「站后面慢慢打」的站位走, 不吃 Layer0 的前压 0.25
                    [
                        pb_move[0],
                        local_data.titan_base.strafe_dir * pb_move[1].abs().clamp(0.35, 0.95),
                    ]
                } else {
                    base_out.move_vec
                }
            };

            // 剧本/增强层走位 + 按键
            cmd.move_ = Vector3::new(final_move[0], final_move[1], 0.0);
            cmd.buttons |= pb_buttons;
            if pb_hold_zoom {
                cmd.buttons |= Action::Zoom as u32;
            }
            if pb_want_nuke && target_distance < 240.0 {
                cmd.buttons |= Action::Use as u32; // 核爆浪人: 贴脸弹射
            }
            if cmd.move_.x > 0.2 {
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                cmd.buttons &= !(Action::Back as u32 | Action::Walk as u32);
            } else if cmd.move_.x < -0.2 {
                cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
                cmd.buttons &= !(Action::Forward as u32 | Action::Walk as u32);
            } else {
                cmd.buttons &= !(Action::Walk as u32);
            }

            // ===== v5.3 (参考包 titan_roles_and_push_combat v5.2): 边推战线边战斗 =====
            // move_goal(往哪走) 与 shoot_target(打谁) 解耦: 剧本没给明确进退意图时, 用角色推进方向补位
            // Tone/北极星 的站位剧本 (墙后慢慢打 / 1150u 狙击) 保留原样, 不吃角色前压
            if !matches!(own_titan_class, TC::Tone | TC::Northstar) {
                let front = nearest_enemy_titan_pos(origin, team, helper).unwrap_or(target);
                let ally_p = nearest_ally_titan_pos(origin, team, get_player_index(player), helper);
                let iso_p = nearest_enemy_pilot_pos(origin, team, helper);
                let sd_n = if local_data.titan_base.strafe_dir >= 0.0 { 1.0 } else { -1.0 };
                let role_out = compute_titan_role_move_goal(
                    my_role,
                    [front.x, front.y, front.z],
                    ally_p.map(|v| [v.x, v.y, v.z]),
                    None, // 无烘焙绕后路点 → 回落 frontline_pos
                    iso_p.map(|v| [v.x, v.y, v.z]),
                    None, // 无长射界路点 API → 回落 frontline_pos
                    sd_n,
                );
                if base_out.decision == BaseDecision::CommitFirePrimary && cmd.move_.x.abs() < 0.35 {
                    cmd.move_.x = role_out.move_vec[0] * 0.80;
                    cmd.move_.y = (cmd.move_.y * 0.5 + role_out.move_vec[1] * 0.6).clamp(-1.0, 1.0);
                    cmd.buttons &=
                        !(Action::Forward as u32 | Action::Back as u32 | Action::Walk as u32);
                    if cmd.move_.x > 0.2 {
                        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                    }
                }
            }

            // ===== v5.3 (参考包 legion_aim_and_no_standoff v5.1): 反站桩 + 禁止隔空对射 =====
            {
                let out = step_no_standoff_and_anti_static(
                    &mut local_data.titan_antistatic,
                    now_t,
                    [origin.x, origin.y, origin.z],
                    titan_class_str(own_titan_class),
                    target_distance,
                    (now_t * 1000.0) as u32,
                );
                let now_lt = helper.globals.curTime;
                if !out.allow_primary_fire {
                    pb_suppress = true; // 超有效射程 → 停火, 改成冲进去再打
                    log_rate_limited("no-standoff", now_lt, || {
                        log::info!(
                            "TF2BOT no-standoff: class={} dist={:.0} > max_range, 停火逼近",
                            titan_class_str(own_titan_class),
                            target_distance
                        )
                    });
                }
                // Tone(墙后叠锁剧本) / 北极星(1150u 狙击剧本) 不吃「反站桩绕后」改走位 —— 只在超射程(规则 A)时才让位
                let honor_flank = !matches!(own_titan_class, TC::Tone | TC::Northstar)
                    || !out.allow_primary_fire;
                if let Some(mv) = out.move_vec.filter(|_| honor_flank) {
                    cmd.move_ = Vector3::new(mv[0], mv[1], 0.0);
                    cmd.buttons &=
                        !(Action::Forward as u32 | Action::Back as u32 | Action::Walk as u32);
                    if mv[0] > 0.2 {
                        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                    } else if mv[0] < -0.2 {
                        cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
                    }
                }
                if out.want_dash && honor_flank {
                    let dcd = if matches!(own_titan_class, TC::Ronin) { 1.8 } else { 2.6 };
                    if now_lt - local_data.last_dodge >= dcd {
                        cmd.buttons |= Action::Dodge as u32;
                        local_data.last_dodge = now_lt;
                        log_rate_limited("anti-static", now_lt, || {
                            log::info!(
                                "TF2BOT anti-static: class={} 站桩看门狗触发 → 侧移绕后+dash",
                                titan_class_str(own_titan_class)
                            )
                        });
                    }
                }
            }
        }

        if should_shoot {
            let mut sv = Vector3::ZERO;
            let t_spd = get_velocity_length(helper, target_player, &mut sv);
            let t_air = unsafe {
                (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(target_player)) == 0
            };
            // v5.3 (参考包 titan_ray_and_aim_audit v5.2): 射线起点 = 泰坦眼位 (原点 +120u), 不再从脚底起算
            let eye = attacker_eye_pos([origin.x, origin.y, origin.z], true);
            let eye_v = Vector3::new(eye[0], eye[1], eye[2]);
            let (aim_angles, can_fire) = human_aim(
                local_data,
                helper,
                eye_v,
                aim_target,
                get_player_index(target_player),
                t_spd,
                true,
                t_air,
            );
            cmd.world_view_angles.x = aim_angles.x;
            cmd.world_view_angles.y = aim_angles.y;
            cmd.world_view_angles.z = 0.;
            if !can_fire {
                cmd.buttons &= !(Action::Attack as u32);
            }
            // v4.19: Tone 甩弧线导弹的抬头 (只在本 tick 有瞄准角时叠, 免得把视角拍到天上)
            if pb_arc_pitch != 0.0 {
                // v5.3 (参考包 titan_ray_and_aim_audit v5.2): 只有 Tone 发射追踪飞弹那一瞬间才允许 -22° 抬头
                let arc = safe_rocket_arc_pitch(titan_class_str(own_titan_class), true);
                if arc != 0.0 {
                    cmd.world_view_angles.x =
                        (cmd.world_view_angles.x + arc).clamp(-89.0, 89.0);
                }
            }
        } else {
            local_data.aim_target_idx = usize::MAX;
            local_data.titan_aim_cone = 0.0;
        }

        // v4.19: 剧本停火门控 (北极星蓄力 / 浪人相位换弹 / 离子漩涡盾)
        if pb_suppress {
            cmd.buttons &= !(Action::Attack as u32);
        }

        // v4.22 (参考包 v4.9.1): 重火力压制层 — 军团预旋泼水 / Power Shot / 枪盾 / 丢视线后扫门口
        // 只给中/重火力机体 (Legion/Tone/Monarch/Ion); 北极星/浪人/烈焰保持剧本原样
        if !pb_suppress
            && !boost_active
            && matches!(
                own_titan_class,
                TC::Legion | TC::Tone | TC::Monarch | TC::Ion
            )
        {
            let (suppress_btns, widen) = titan_heavy_suppression(
                local_data,
                now_t,
                own_titan_class,
                should_shoot,
                target_distance,
                !enemy_is_titan,
                local_data.titan_recent_dmg,
            );
            cmd.buttons |= suppress_btns;
            local_data.titan_widen_cone = widen;
        } else {
            local_data.titan_widen_cone = false;
        }

        // 近战 / 冲撞 (v4.19: 剧本接管时由剧本自己决定近战, 不再无条件补刀)
        if !pb_active && distance(origin, target) < 300. && (origin.z - target.z).abs() < 200. {
            cmd.buttons |= Action::Melee as u32;
        }

        // ---- v4.15: 事件驱动 Dash (有方向有动机, 不再 1.2s 机械连按) ----
        let dash_cd = if matches!(own_titan_class, TC::Ronin) { 1.8 } else { 2.6 };
        let want_dash = !pb_active && (local_data.titan_duel_phase == 4 // 反击: 侧滑
            || local_data.titan_duel_phase == 1          // 拉开: 反向 Dash 缩墙
            || !local_data.titan_target_ok
            || ((should_shoot || target_distance > 500.0)
                && (local_data.titan_recent_dmg > 0.22
                    || (matches!(own_titan_class, TC::Ronin) && target_distance > 360.0)
                    || (local_data.titan_hp_prev < 0.38 && target_distance < 650.0))));
        if want_dash && now_t - local_data.last_dodge >= dash_cd {
            cmd.buttons |= Action::Dodge as u32;
            local_data.last_dodge = now_t;
        }

        match (enemy_is_titan, true) {
            (true, _) => cmd.weaponselect = 0,
            (false, _) => cmd.weaponselect = 0,
        }

        // ---- v4.18 (参考包 v4.7): 泰坦技能积极化 —— 统一调度器, 按机体 + 情境压 CD ----
        // v4.19: 剧本接管时技能交由剧本 (OffHand0/1/2/4 + 停火门控), 这里整块让位
        if !pb_active {
            local_data.titan = own_titan_class;
            let tnow = helper.globals.curTime;
            let td = target_distance;
            let mut rng = thread_rng();
            let countering = tnow < local_data.titan_counter_until;

            // v5.3.5: 原 v4.1 北极星「frameCount % 8 抖 Attack」脉冲已删
            // (它把蓄力清零 → 打出去全是 0 蓄力水枪); 现在统一由 tick 末尾 enforce_northstar_railgun_charge 接管

            // A) 防御位 OffHand1: 受击 / 反击 / 残血 / 贴脸 → 开
            let threat = local_data.titan_recent_dmg > 0.14
                || countering
                || hp_ratio < 0.45
                || (td < 420.0 && matches!(own_titan_class, TC::Scorch));
            if threat && tnow >= local_data.titan_shield_next {
                cmd.buttons |= Action::OffHand1 as u32;
                local_data.titan_shield_next = tnow + 2.4 + rng.gen_range(0. .. 0.8);
            }

            // B) 进攻位 OffHand0: 目标在射程带就压 CD 用 (不再要求 should_shoot)
            let off_cd = match own_titan_class {
                TC::Scorch => 3.2,
                TC::Ronin => 3.4,
                TC::Northstar => 4.2,
                TC::Tone => 3.6,
                TC::Ion => 3.6,
                TC::Legion => 4.0,
                _ => 4.0,
            };
            if tnow >= local_data.titan_ord2_next && td < desired_range + 520.0 {
                cmd.buttons |= Action::OffHand0 as u32;
                local_data.titan_ord2_next = tnow + off_cd + rng.gen_range(0. .. 1.6);
            }

            // C) 战术位 OffHand2: 浪人相位脱身 (残血 / 挨重击 / 反击窗口)
            if matches!(own_titan_class, TC::Ronin)
                && (hp_ratio < 0.45 || local_data.titan_recent_dmg > 0.30 || countering)
                && tnow >= local_data.titan_ord_next
            {
                cmd.buttons |= Action::OffHand2 as u32;
                local_data.titan_ord_next = tnow + 3.6;
            }

            // D) 北极星: 720u 内放束缚雷防切脸
            if matches!(own_titan_class, TC::Northstar)
                && td < 720.0
                && tnow >= local_data.titan_ord_next
            {
                cmd.buttons |= Action::OffHand1 as u32;
                local_data.titan_ord_next = tnow + 8.0;
            }

            // E) Core: 对泰坦有就砸 (不再等残血条件)
            if tnow >= local_data.titan_core_next && enemy_is_titan && td < desired_range + 520.0 {
                cmd.buttons |= Action::OffHand4 as u32;
                local_data.titan_core_next = tnow + 8.0;
            }

            // 核爆浪人: 残血且贴近 -> 连续 Use 弹射引爆
            if let TC::Ronin = own_titan_class {
                if player.m_iHealth < 2200 && td < 480. {
                    cmd.move_ = Vector3::new(1., 0., 0.);
                    cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                    if td < 210. {
                        cmd.buttons |= Action::Use as u32;
                    }
                }
            }
        }

        // ---- v4.6 泰坦反铁驭 (拟人化, 最后覆盖: 防骑乘电子烟 / 拍苍蝇 / 交叉火力短退) ----
        if !enemy_is_titan {
            let my_idx = get_player_index(player);
            let (atk_cnt, _) = dmg_attackers_of(my_idx, now_t);
            let mut rodeoed = false;
            for r in rodeo_riders_of(team, now_t) {
                if let Some(rp) =
                    unsafe { (helper.sv_funcs.get_player_by_index)(r as i32 + 1).as_mut() }
                {
                    let mut rv = Vector3::ZERO;
                    let rpos = unsafe { *rp.get_origin(&mut rv) };
                    if rp.m_iTeamNum != team && distance(origin, rpos) < 160. {
                        rodeoed = true;
                        break;
                    }
                }
            }
            let strafe = if local_data.titan_move_dir >= 0. { 1. } else { -1. };
            let pd = distance(origin, target);
            if rodeoed {
                // 1) 被骑乘: 秒放电子烟 + 蹲烟 + 小幅摆 (烟后转身拍)
                cmd.buttons |= Action::Duck as u32;
                if now_t >= local_data.titan_smoke_next {
                    cmd.buttons |= Action::OffHand0 as u32; // 电子烟 (Ordnance 槽)
                    local_data.titan_smoke_next = now_t + 6.0;
                    local_data.v57_own_smoke_t = now_t; // v5.7.2: 自己放烟时刻 (留烟反骑乘用)
                }
                cmd.move_ = Vector3::new(-0.25, strafe * 0.45, 0.);
            } else if atk_cnt >= 2 && local_data.titan_recent_dmg > 0.28 {
                // 2) 被 2+ 铁驭交叉偷炮: 短退保血 + 开盾
                cmd.move_ = Vector3::new(-0.85, strafe * 0.70, 0.);
                cmd.buttons &= !(Action::Forward as u32 | Action::Walk as u32);
                cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
                if now_t >= local_data.titan_shield_next {
                    cmd.buttons |= Action::OffHand1 as u32;
                    local_data.titan_shield_next = now_t + 3.0;
                }
            } else if pd < 350. {
                // 3) 近身露头: 拍苍蝇 (北极星/离子先退半步再打)
                cmd.buttons |= Action::Melee as u32;
                let fwd = if matches!(own_titan_class, TC::Northstar | TC::Ion) {
                    -0.45
                } else {
                    0.65
                };
                cmd.move_ = Vector3::new(fwd, strafe * 0.55, 0.);
                cmd.buttons &= !(Action::Forward as u32 | Action::Back as u32 | Action::Walk as u32);
                if fwd > 0. {
                    cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                } else {
                    cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
                }
            }
        }
    } else {
        // ---- v4.5.3: 无直视敌人时泰坦主动推战线 (敌泰坦 > 最近敌铁驭 > 模式目标点) ----
        let mut goal: Option<Vector3> = None;
        let mut d_goal = f32::MAX;
        let mut goal_is_titan = false;
        if let Some(t) = enemy_titan_iterator(helper, team).next() {
            let mut tv = Vector3::ZERO;
            let tp = unsafe { *t.get_origin(&mut tv) };
            d_goal = distance(origin, tp);
            goal = Some(tp);
            goal_is_titan = true;
        }
        if goal.is_none() {
            for e in enemy_player_iterator(team, helper) {
                let mut ev = Vector3::ZERO;
                let ep = unsafe { *e.get_origin(&mut ev) };
                let d = distance(origin, ep);
                if d < d_goal {
                    d_goal = d;
                    goal = Some(ep);
                }
            }
        }
        if goal.is_none() {
            let p = find_closest_hardpoint(origin, helper, local_data);
            if p != Vector3::ZERO {
                d_goal = distance(origin, p);
                goal = Some(p);
            }
        }
        // v5.3 (参考包 titan_roles_and_push_combat v5.2): 推战线目标按团队角色解耦 (边推边打)
        {
            let front = goal.unwrap_or(Vector3::ZERO);
            let ally_p = nearest_ally_titan_pos(origin, team, get_player_index(player), helper);
            let iso_p = nearest_enemy_pilot_pos(origin, team, helper);
            let sd_r = if local_data.titan_move_dir >= 0.0 { 1.0 } else { -1.0 };
            let ro = compute_titan_role_move_goal(
                my_role,
                [front.x, front.y, front.z],
                ally_p.map(|v| [v.x, v.y, v.z]),
                None,
                iso_p.map(|v| [v.x, v.y, v.z]),
                None,
                sd_r,
            );
            let g = ro.move_goal;
            if g[0] != 0.0 || g[1] != 0.0 || g[2] != 0.0 {
                goal = Some(Vector3::new(g[0], g[1], g[2]));
            }
        }
        let hold = titan_frontline_hold(own_titan_class);
        if let Some(g) = goal {
            if now_t >= local_data.titan_push_next {
                local_data.titan_push_next = now_t + 1.2;
                local_data.titan_push_recalc = true;
            }
            if local_data.titan_hp_prev < 0.32 && local_data.titan_recent_dmg > 0.25 {
                // 呼吸感: 刚吃大量伤害 → 短退 1.3s 等护盾, 不站死
                cmd.move_ = Vector3::new(-0.75, local_data.titan_move_dir * 0.70, 0.0);
                cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
            } else if d_goal > hold + 180.0 {
                _ = path_to_target(
                    &mut cmd,
                    local_data,
                    player,
                    origin,
                    g,
                    local_data.titan_push_recalc,
                    helper,
                );
                local_data.titan_push_recalc = false;
                cmd.buttons |= Action::Speed as u32;
                if d_goal > hold + 450.0 && now_t - local_data.last_dodge >= 4.0 {
                    cmd.buttons |= Action::Dodge as u32;
                    local_data.last_dodge = now_t;
                }
            } else {
                // v5.3.5 (参考包 titan_los_break_kite): 到交战带后按「有目的的拉扯」走, 不再定时器左右摇
                let (lb, rb) = kite_cover_flags(helper, player, origin, g);
                let kite = decide_purposeful_titan_move(
                    titan_class_str(own_titan_class),
                    false, // 本分支 = 无直视敌人
                    false,
                    goal_is_titan,
                    d_goal,
                    hp_ratio,
                    false,
                    local_data.titan_recent_dmg > 0.14,
                    lb,
                    rb,
                );
                cmd.move_ =
                    Vector3::new(kite.move_vec[0].max(0.25), kite.move_vec[1], 0.0);
                cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
                if kite.want_melee {
                    cmd.buttons |= Action::Melee as u32;
                }
                local_data.titan_push_recalc = false;
            }
        } else {
            // 连目标点都没有: 小横移 + 定时重算 (绝不 ZERO 罚站)
            if now_t >= local_data.titan_phase_until {
                local_data.titan_move_dir = if local_data.titan_move_dir >= 0.0 { -1.0 } else { 1.0 };
                local_data.titan_phase_until = now_t + 1.4;
            }
            cmd.move_ = Vector3::new(0.35, local_data.titan_move_dir * 0.8, 0.0);
            cmd.buttons |= Action::Forward as u32;
        }
    }

    // 落泰坦 (目标提示 goalState==2) — 保留在基本段, 由 pilot 路径也会触发
    if is_timedout(local_data.next_check, helper, 10f32)
        && get_net_var(player, c"goalState", 124, helper.sv_funcs) == Some(2)
    {
        local_data.next_check = helper.globals.curTime;
    }

    // ===== v5.6 (参考包 northstar_reposition): 北极星视野被挡 → 横移探头/换枪线 (保蓄力) =====
    // 放在蓄力覆写之前 (README): 找点位期间 clear_attack + keep Zoom, 露出视野即由下面蓄力块接管
    if matches!(own_titan_class, TC::Northstar) {
        crate::bots::cmds::v55_v56_apply::northstar_repo_apply(
            &mut cmd, player, helper, local_data, origin, ns_target_pos, ns_has_los, hp_ratio,
        );
    }

    // ===== v5.3.5 (参考包 northstar_railgun_charge_fix v5.3): 北极星满蓄力硬覆写 =====
    // 必须排在所有泰坦分支 / Layer0 / 剧本 / 压制层之后 —— 否则 Attack 被别处偷按, 一发打成功耗 0
    if matches!(own_titan_class, TC::Northstar) {
        let now_c = helper.globals.curTime;
        if ns_has_los || now_c < local_data.seen_time + 1.5 {
            let (charging, fired) = enforce_northstar_railgun_charge(
                &mut local_data.titan_northstar_charge,
                now_c,
                ns_has_los,
                ns_target_dist,
                &mut cmd.buttons,
                Action::Zoom as u32,
                Action::Attack as u32,
            );
            if fired {
                log_rate_limited("ns-charge", now_c, || {
                    log::info!(
                        "TF2BOT northstar charge: 满蓄力放出 dist={:.0} charging={}",
                        ns_target_dist,
                        charging
                    )
                });
            }
        } else {
            // 没视线又超过 1.5s 没目标 → 松手归零, 免得一路开着镜走路 (疑似也没必要)
            local_data.titan_northstar_charge.charge_start_t = 0.0;
        }
    }

    // ===== v5.3.5 (参考包 titan_reclaim_battery v5.3): 被偷电池后下机捡回 =====
    {
        let now_r = helper.globals.curTime;
        // 引擎没有「电池被拔」事件 → 用骑乘态近似: 敌铁驭贴在 160u 内 = 正在被骑乘, 由真变假即被拔完
        let mut rodeoed_now = false;
        for r in rodeo_riders_of(team, now_r) {
            if let Some(rp) = unsafe { (helper.sv_funcs.get_player_by_index)(r as i32 + 1).as_mut() }
            {
                let mut rv = Vector3::ZERO;
                let rpos = unsafe { *rp.get_origin(&mut rv) };
                if rp.m_iTeamNum != team && distance(origin, rpos) < 160. {
                    rodeoed_now = true;
                    break;
                }
            }
        }
        if local_data.titan_rodeoed_prev && !rodeoed_now {
            on_titan_battery_stolen(&mut local_data.titan_reclaim, now_r);
            log_rate_limited("reclaim-steal", now_r, || {
                log::info!("TF2BOT reclaim battery: 骑乘结束 → 疑似电池被拔");
            });
        }
        local_data.titan_rodeoed_prev = rodeoed_now;

        let phase_active = local_data.titan_reclaim.phase != ReclaimBatteryPhase::Idle;
        if phase_active || rodeoed_now {
            let bat = find_closest_battery(origin, helper, local_data)
                .map(|p| ([p.x, p.y, p.z], distance(origin, p)));
            let mut enemy_pilot_d = f32::MAX;
            for e in enemy_player_iterator(team, helper) {
                if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) } {
                    continue;
                }
                let mut ev = Vector3::ZERO;
                let ep = unsafe { *e.get_origin(&mut ev) };
                enemy_pilot_d = enemy_pilot_d.min(distance(origin, ep));
            }
            let mut enemy_titan_d = f32::MAX;
            for t in enemy_titan_iterator(helper, team) {
                let mut tv = Vector3::ZERO;
                let tp = unsafe { *t.get_origin(&mut tv) };
                enemy_titan_d = enemy_titan_d.min(distance(origin, tp));
            }
            let out = step_reclaim_stolen_battery(
                &mut local_data.titan_reclaim,
                now_r,
                true,                 // 本函数只在泰坦内跑
                hp_ratio < 0.28,      // is_doomed
                1.0,                  // 铁驭血量: 还没下机, 拿不到 → 当安全
                false,                // 下机前手里没电池
                bat,
                enemy_pilot_d,
                enemy_titan_d,
                [origin.x, origin.y, origin.z],
            );
            if out.want_disembark {
                cmd.buttons |= Action::Use as u32; // 下机 (铁驭跑腿由 battery_run_pilot 接管)
                local_data.battery_run_until = now_r + 6.0;
                log_rate_limited("reclaim-go", now_r, || {
                    log::info!(
                        "TF2BOT reclaim battery: 下机捡回 phase={:?} guard={} (引擎无 Guard Mode API, 只记意图)",
                        out.phase,
                        out.set_titan_guard_mode
                    )
                });
            }
            if let Some(g) = out.pilot_goal {
                local_data.target_pos = Vector3::new(g[0], g[1], g[2]);
            }
            let _ = out.want_embark_back;
        }
    }

    // v4.18 (参考包 v4.7): 泰坦防卡墙角面壁 (3 射线净空 + 低速受阻 → 倒半步 + 朝开阔侧脱离)
    titan_anti_facewall(&mut cmd, local_data, helper, player, origin);

    // v4.15: 泰坦反发呆看门狗 (速度 <95u/s 持续 0.9s → 强推 + 起跳破僵局)
    engage_watchdog(&mut cmd, local_data, helper, player, 0);

    // v6.0 双通道: 主走位决策已定 → 把身体方向反解成世界 XY (v57/v58/v59 之后还要改视角)
    crate::bots::cmds::v60_apply::titan_capture_body(&cmd, player);

    // ===== v5.7 完整合并包 (参考包 bp_ort_v5.7_complete + v5.7.2): 泰坦侧统一结算 =====
    // 必须排在 anti_facewall / engage_watchdog 之后 —— 核爆逃生与留烟反骑乘的走位不许被它们覆写
    let v57_t_active = crate::bots::cmds::v57_apply::titan_tick_and_apply(
        &mut cmd, player, helper, local_data, v57_ctx,
    );

    // ===== v5.8.1 泰坦换线偏航 (参考包 pick_titan_safe_lane) =====
    // v5.7 任一层接管 (核爆逃生/雷烟/留烟/团队配合) 时让位, 不稀释它们的走位
    if !v57_t_active {
        crate::bots::cmds::v58_apply::titan_lane_steer(
            &mut cmd,
            origin,
            team,
            get_player_index(player),
            helper.globals.curTime,
        );
    }

    // ===== v5.9 + v5.9.1 泰坦听声辨位与受击反击 (参考包 audio_hit_react_complete) =====
    // 听声防偷背(抓钩/喷气/拔电池) / 骑乘交烟 / 高爆发开盾(OffHand1) / 横冲(Dodge) / 限速转身
    // v5.7 任一层接管 (核爆逃生/雷烟/团队配合/读盾/蹲射) 时让位, 不抢它们的走位
    if !v57_t_active {
        crate::bots::cmds::v59_apply::titan_tick_and_apply_v59(
            &mut cmd,
            player,
            helper,
            local_data,
            v57_ctx.target_pos,
            v57_ctx.has_los,
        );
    }

    // ===== v6.2 泰坦赶路预瞄: 无视野目标时把枪口稳在胸口水平线 / 听声架枪 (不碰走位) =====
    if !v57_t_active {
        crate::bots::cmds::v62_apply::titan_tick_and_apply_v62(&mut cmd, player, helper, local_data);
    }

    // ===== v6.0 双通道混合器: 泰坦开火不锁脚 + 末尾统一世界→视角投影 (v5.7 接管则让位) =====
    crate::bots::cmds::v60_apply::titan_tick_and_apply_v60(
        &mut cmd,
        player,
        helper,
        local_data,
        v57_t_active,
    );

    cmd.camera_angles = cmd.world_view_angles;
    cmd
}

/// v5.3 (参考包 titan_threat_aggro v5.1): 泰坦全目标回退池 → 威胁驱动 AggroTable
/// 评分: score_titan_threat (敌泰坦110 / 骑友军铁驭105 / 铁驭78 / 重NPC48 / 小兵18
///       + 挨打我 / 有视线 / 贴脸浪人烈焰 / 黄条 加分 - 距离惩罚) + 1.0s 黏性锁
/// 角色叠加: Support 先拍骑友军泰坦的铁驭; SquadPair/Support 对「主 T 附近目标」+25 集火分
fn titan_fallback_target<'a>(
    origin: Vector3,
    team: i32,
    my_idx: usize,
    helper: &'a CUserCmdHelper<'_>,
    now: f32,
    local_data: &mut BotData,
) -> Option<(Vector3, &'a mut CPlayer, bool)> {
    let own_str = titan_class_str(local_data.titan);
    let role = local_data.titan_role.unwrap_or(TitanSquadRole::SquadPair);
    let prefer_assist_rodeo = matches!(role, TitanSquadRole::Support);
    let prefer_focus = matches!(
        role,
        TitanSquadRole::SquadPair | TitanSquadRole::Support
    );

    let (_, last_att) = dmg_attackers_of(my_idx, now);
    let attackers = dmg_attacker_list(my_idx, now);
    let eye = attacker_eye_pos([origin.x, origin.y, origin.z], true);
    let eye_v = Vector3::new(eye[0], eye[1], eye[2]);
    let riders = rodeo_riders_of(team, now);
    let ally_tank_pos = nearest_ally_titan_pos(origin, team, my_idx, helper);

    // v5.8.1: 持反泰坦武器 / 正在骑乘的铁驭 player_index 集合
    let mut at_or_rodeo: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut cands: Vec<ThreatCandidate> = Vec::new();
    let mut ents: Vec<(*mut CPlayer, Vector3, bool)> = Vec::new();

    // 敌泰坦 / 敌铁驭
    for p in enemy_player_iterator(team, helper).chain(enemy_titan_iterator(helper, team)) {
        let is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(p)) };
        let mut pv = Vector3::ZERO;
        let pos = unsafe { *p.get_origin(&mut pv) };
        let d = distance(origin, pos);
        if d > 3600.0 {
            continue;
        }
        let c = target_center_pos([pos.x, pos.y, pos.z], is_t, false);
        let aim = Vector3::new(c[0], c[1], c[2]);
        let (frac, _) = view_rate(helper, eye_v, aim, p, false);
        let has_los = frac >= titan_los_threshold(is_t);
        let idx = get_player_index(p);
        let kind = if riders.contains(&idx) {
            ThreatEntityKind::RodeoPilotOnAlly
        } else if is_t {
            ThreatEntityKind::EnemyTitan
        } else {
            ThreatEntityKind::EnemyPilot
        };
        // v5.8.1 泰坦护栏: 骑乘 / 持反泰坦武器 的铁驭才算「近距离真威胁」
        if riders.contains(&idx) {
            at_or_rodeo.insert(idx);
        } else if !is_t && d <= 1400.0 {
            if let Some(we) = lookup_ent(p.m_inventory.activeWeapon, helper.sv_funcs)
                && let Some(wn) = get_weaponx_name(we, helper.sv_funcs)
                && matches!(
                    wn,
                    "mp_weapon_arc_launcher"
                        | "mp_weapon_charge_rifle"
                        | "mp_weapon_rocket_launcher"
                        | "mp_weapon_defender"
                )
            {
                at_or_rodeo.insert(idx);
            }
        }
        let hp_ratio = (p.m_iHealth as f32 / p.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0);
        let eclass = get_player_titan_class(p).unwrap_or_default();
        // 近似: 无逐敌伤害量化 API → 2s 内攻击者表 (最近攻击者 0.5 / 其他 0.3)
        let dmg2s = if attackers.contains(&idx) {
            if last_att == Some(idx) {
                0.5
            } else {
                0.3
            }
        } else {
            0.0
        };
        cands.push(ThreatCandidate {
            idx,
            kind,
            dist: d,
            has_los,
            dmg_dealt_to_me_2s: dmg2s,
            enemy_core_active: false, // 无「敌已开核心」API → 恒 false
            enemy_is_doomed: is_t && hp_ratio < 0.28,
            enemy_is_brawler_close: is_t && matches!(eclass, TC::Ronin | TC::Scorch) && d < 580.0,
        });
        ents.push((p as *mut CPlayer, pos, has_los));
    }

    // NPC (PvE 清杂兵)
    let classes: [(&std::ffi::CStr, ThreatEntityKind); 9] = [
        (c"npc_titan", ThreatEntityKind::EnemyReaperOrTurret),
        (c"npc_super_spectre", ThreatEntityKind::EnemyReaperOrTurret),
        (c"npc_spectre", ThreatEntityKind::EnemyGruntOrSpectre),
        (c"npc_soldier", ThreatEntityKind::EnemyGruntOrSpectre),
        (c"npc_stalker", ThreatEntityKind::EnemyGruntOrSpectre),
        (c"npc_drone", ThreatEntityKind::EnemyGruntOrSpectre),
        // v7.14: 哨戒炮塔单独成类 (base 62 ≥ 泰坦一半 55) → 泰坦优先拆炮塔
        (c"npc_turret_sentry", ThreatEntityKind::EnemySentryTurret),
        (c"npc_turret_mega", ThreatEntityKind::EnemySentryTurret),
        (c"npc_prowler", ThreatEntityKind::EnemyGruntOrSpectre),
    ];
    let mut npc_n: usize = 0;
    for (cls, kind) in classes {
        for ent in get_ents_by_class_name(cls, helper.sv_funcs) {
            let Some(e) = (unsafe { ent.cast::<CPlayer>().as_mut() }) else {
                continue;
            };
            if e.m_iHealth <= 0 || e.m_iTeamNum == team || e.m_iTeamNum == 0 {
                continue;
            }
            let mut pv = Vector3::ZERO;
            let pos = unsafe { *e.get_origin(&mut pv) };
            let d = distance(origin, pos);
            if d > 3200.0 {
                continue;
            }
            let (frac, _) = view_rate(helper, eye_v, pos, e, false);
            let has_los = frac >= 0.95;
            npc_n += 1;
            cands.push(ThreatCandidate {
                idx: 0x10000 + npc_n,
                kind,
                dist: d,
                has_los,
                dmg_dealt_to_me_2s: 0.0,
                enemy_core_active: false,
                enemy_is_doomed: false,
                enemy_is_brawler_close: false,
            });
            ents.push((e as *mut CPlayer, pos, has_los));
        }
    }

    if cands.is_empty() {
        local_data.titan_aggro.locked_idx = None;
        return None;
    }

    // Support: 先拍掉骑在友军泰坦背上的铁驭 (参考包 prefer_assist_rodeo)
    if prefer_assist_rodeo {
        if let Some(i) = cands
            .iter()
            .position(|c| c.kind == ThreatEntityKind::RodeoPilotOnAlly)
        {
            let ci = cands[i].idx;
            let (pp, pos, los) = ents[i];
            local_data.titan_aggro.locked_idx = Some(ci);
            local_data.titan_aggro.lock_until = now + 1.0;
            return unsafe { pp.as_mut() }.map(|pl| (pos, pl, los));
        }
    }

    // 集火主 T 目标: 无「主 T 当前目标」API → 取离主 T 最近的敌人 +25 分
    let mut focus_idx: Option<usize> = None;
    if prefer_focus {
        if let Some(at) = ally_tank_pos {
            let mut best_d = 800.0f32;
            for (i, c) in cands.iter().enumerate() {
                if !matches!(
                    c.kind,
                    ThreatEntityKind::EnemyTitan | ThreatEntityKind::EnemyPilot
                ) {
                    continue;
                }
                let dd = distance3(at, ents[i].1);
                if dd < best_d {
                    best_d = dd;
                    focus_idx = Some(c.idx);
                }
            }
        }
    }

    // v5.8 战报仇恨倾斜: 制裁捞薯条 / 个人复仇 / 集火助攻 (只调优先级, 不抢眼前贴脸威胁)
    let v58_items: Vec<super::v58_apply::V58Cand> = cands
        .iter()
        .filter(|c| c.idx < 0x10000)
        .map(|c| super::v58_apply::V58Cand {
            idx: c.idx,
            is_titan: matches!(c.kind, ThreatEntityKind::EnemyTitan),
            is_pilot: matches!(
                c.kind,
                ThreatEntityKind::EnemyPilot | ThreatEntityKind::RodeoPilotOnAlly
            ),
            is_grunt: matches!(
                c.kind,
                ThreatEntityKind::EnemyGruntOrSpectre
                    | ThreatEntityKind::EnemyReaperOrTurret
                    | ThreatEntityKind::EnemySentryTurret
            ),
            dist: c.dist,
            has_los: c.has_los,
            attacking_me: c.dmg_dealt_to_me_2s > 0.0,
            // 近似: 主 T 附近 focus 目标 = 队友正在打的 (引擎无「队友是否在攻击」API)
            ally_engaging: focus_idx == Some(c.idx),
            hp_ratio: 1.0,
            is_at_or_rodeo: at_or_rodeo.contains(&c.idx),
        })
        .collect();
    let v58_bonus = super::v58_apply::titan_planner_bonus(team, my_idx, now, &v58_items);

    // v7.14: 全局仇恨乘数 (KD 连杀王 / 消耗战刷分王) 乘在基础威胁分上 → 全队集火
    let picked = pick_highest_threat_target_ex_v714(
        &mut local_data.titan_aggro,
        now,
        own_str,
        &cands,
        focus_idx,
        25.0,
        v58_bonus,
        |i| super::v714_aggro::threat_mult(i, now),
    )?;
    let i = cands.iter().position(|c| c.idx == picked.idx)?;
    let (pp, pos, los) = ents[i];
    log_rate_limited("aggro", now, || {
        log::info!(
            "TF2BOT aggro: class={} role={:?} pick kind={:?} idx={} d={:.0} los={} n={}",
            own_str,
            role,
            picked.kind,
            picked.idx,
            picked.dist,
            los,
            cands.len()
        )
    });
    unsafe { pp.as_mut() }.map(|pl| (pos, pl, los))
}

/// v5.3 (参考包 titan_roles_and_push_combat v5.2 所需场景量): 最近友军泰坦站位 (不含自己)
fn nearest_ally_titan_pos(
    origin: Vector3,
    team: i32,
    my_idx: usize,
    helper: &CUserCmdHelper,
) -> Option<Vector3> {
    let mut best: Option<(f32, Vector3)> = None;
    for p in player_iterator(
        &|p: &CPlayer| p.m_iTeamNum == team && get_player_index(p) != my_idx,
        helper,
    ) {
        if !unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(p)) } {
            continue;
        }
        let mut pv = Vector3::ZERO;
        let pos = unsafe { *p.get_origin(&mut pv) };
        let d = distance(origin, pos);
        if best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, pos));
        }
    }
    best.map(|(_, p)| p)
}

/// v5.3: 最近敌方泰坦 (战线前沿 = FrontlineTank 的 move_goal)
fn nearest_enemy_titan_pos(origin: Vector3, team: i32, helper: &CUserCmdHelper) -> Option<Vector3> {
    let mut best: Option<(f32, Vector3)> = None;
    for p in enemy_titan_iterator(helper, team) {
        let mut pv = Vector3::ZERO;
        let pos = unsafe { *p.get_origin(&mut pv) };
        let d = distance(origin, pos);
        if best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, pos));
        }
    }
    best.map(|(_, p)| p)
}

/// v5.3: 最近敌方铁驭 (SoloRoamer 抓落单铁驭的 move_goal)
fn nearest_enemy_pilot_pos(origin: Vector3, team: i32, helper: &CUserCmdHelper) -> Option<Vector3> {
    let mut best: Option<(f32, Vector3)> = None;
    for p in enemy_player_iterator(team, helper) {
        if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(p)) } {
            continue;
        }
        let mut pv = Vector3::ZERO;
        let pos = unsafe { *p.get_origin(&mut pv) };
        let d = distance(origin, pos);
        if best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, pos));
        }
    }
    best.map(|(_, p)| p)
}

/// v5.3: 限频日志探针 (同 tag ≤1 条 / 2s)
fn log_rate_limited(tag: &str, now: f32, f: impl FnOnce()) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static NS_MS: AtomicI32 = AtomicI32::new(-100000);
    static AS_MS: AtomicI32 = AtomicI32::new(-100000);
    static AG_MS: AtomicI32 = AtomicI32::new(-100000);
    static CE_MS: AtomicI32 = AtomicI32::new(-100000);
    let slot = match tag {
        "no-standoff" => &NS_MS,
        "anti-static" => &AS_MS,
        "corner-escape" => &CE_MS,
        _ => &AG_MS,
    };
    let ms = (now * 1000.0) as i32;
    if ms - slot.load(Ordering::Relaxed) > 2000 {
        slot.store(ms, Ordering::Relaxed);
        f();
    }
}

/// v4.22 (参考包 v4.9.1): 重火力压制 — 丢视线后仍扫门口, 军团预旋/枪盾/Power Shot
fn titan_heavy_suppression(
    local_data: &mut BotData,
    now: f32,
    class: TC,
    has_los: bool,
    target_dist: f32,
    enemy_is_pilot: bool,
    recent_damage: f32,
) -> (u32, bool) {
    if has_los {
        local_data.titan_los_last = now;
    }
    let hold = if matches!(class, TC::Legion) { 1.1 } else { 0.7 };
    let should_spray = has_los || (now - local_data.titan_los_last <= hold);
    let mut btns: u32 = 0;
    if should_spray {
        btns |= Action::Attack as u32;
        if matches!(class, TC::Legion) {
            btns |= Action::Zoom as u32; // 转管预旋
        }
    }
    if matches!(class, TC::Legion) {
        if has_los
            && target_dist < if enemy_is_pilot { 680.0 } else { 480.0 }
            && now >= local_data.titan_powershot_next
        {
            btns |= Action::OffHand0 as u32; // Power Shot
            local_data.titan_powershot_next = now + 3.2;
        }
        if ((has_los && enemy_is_pilot && target_dist < 1100.0) || recent_damage > 0.14)
            && now >= local_data.titan_gunshield_next
        {
            btns |= Action::OffHand1 as u32; // 枪盾
            local_data.titan_gunshield_next = now + 4.5;
        }
    } else if has_los && enemy_is_pilot && matches!(class, TC::Tone | TC::Monarch | TC::Ion) {
        btns |= Action::Attack as u32;
    }
    let widen = should_spray && (matches!(class, TC::Legion) || enemy_is_pilot);
    (btns, widen)
}

/// v4.5.3: 各泰坦机体在战线上的期望架枪距离
fn titan_frontline_hold(class: TC) -> f32 {
    match class {
        TC::Ronin => 360.,
        TC::Scorch => 440.,
        TC::Northstar => 1150.,
        _ => 720.,
    }
}

/// v4.18 (参考包 v4.7 `titan_anti_facewall_v4.7.rs`) + v5.3.2 (参考包 v5.2.1 墙角脱困/门口拉扯)
/// 泰坦防卡墙角 / 防面壁
/// v5.2.1 改法: 不再只探正前方 —— 前/后/左/右 4 条 280u 水平射线 (胸口高度 +110u)。
///  1) V 型墙角口袋: 任意两个相邻方向 < 155u → 立刻输出朝最开阔方向的脱困向量 (0.95s 优先, 外层不覆盖)
///  2) 侧移方向撞墙 (<150u 且另一侧开阔 40u 以上) → 立刻翻转横移方向, 不把自己往墙里挤
///  3) 后退将撞背墙 (<145u) → 改纯横向拉扯, 不顶死在背墙上
///  4) 原有路径保留: 前推意图 + (低速受阻 / 正前被挡) → 倒半步再朝开阔侧脱离
fn titan_anti_facewall(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    origin: Vector3,
) {
    let now = helper.globals.curTime;

    const PROBE_LEN: f32 = 280.0; // v5.2.1 建议 280u (老版 135u 只看贴脸)
    const CORNER_TIGHT: f32 = 155.0; // 墙角口袋判据
    const STRAFE_WALL: f32 = 150.0; // 侧墙判据
    const BACK_WALL: f32 = 145.0; // 背墙判据
    const CHEST_Z: f32 = 110.0; // 泰坦胸口高度

    let eye = origin + Vector3::new(0.0, 0.0, CHEST_Z);
    let yaw = cmd.world_view_angles.y.to_radians();
    let pptr: *mut CPlayer = player;
    // view_rate 返回 0..1 的净空比例 → 乘射线长即得墙距
    let probe = |deg: f32| -> f32 {
        let a = yaw + deg.to_radians();
        let end = eye + Vector3::new(a.cos() * PROBE_LEN, a.sin() * PROBE_LEN, 0.0);
        view_rate(helper, eye, end, pptr, false).0 * PROBE_LEN
    };
    let front_d = probe(0.0);
    let left_d = probe(-90.0);
    let right_d = probe(90.0);
    let back_d = probe(180.0);

    // 1) 正在执行脱困向量 (参考包 `now < g.escape_until` 分支)
    if now < local_data.titan_corner_escape_until {
        let m = local_data.titan_corner_escape_move;
        cmd.move_ = Vector3::new(m[0], m[1], 0.0);
        cmd.buttons &= !(Action::Walk as u32);
        if m[0] >= 0.0 {
            cmd.buttons &= !(Action::Back as u32);
            cmd.buttons |= Action::Forward as u32;
        } else {
            cmd.buttons &= !(Action::Forward as u32);
            cmd.buttons |= Action::Back as u32;
        }
        cmd.buttons |= Action::Speed as u32;
        return;
    }

    // 2) V 型墙角口袋: 相邻两方向同时 < 155u → 朝最开阔的对角推出去 (门口/大道)
    let in_fl = front_d < CORNER_TIGHT && left_d < CORNER_TIGHT;
    let in_fr = front_d < CORNER_TIGHT && right_d < CORNER_TIGHT;
    let in_bl = back_d < CORNER_TIGHT && left_d < CORNER_TIGHT;
    let in_br = back_d < CORNER_TIGHT && right_d < CORNER_TIGHT;
    if in_fl || in_fr || in_bl || in_br {
        let push_fwd = if front_d >= back_d { 0.85 } else { -0.85 };
        let push_side = if right_d >= left_d { 0.90 } else { -0.90 };
        local_data.titan_corner_strafe_dir = if right_d >= left_d { 1.0 } else { -1.0 };
        local_data.titan_corner_escape_move = [push_fwd, push_side];
        local_data.titan_corner_escape_until = now + 0.95;
        local_data.titan_facewall_side = local_data.titan_corner_strafe_dir;
        local_data.titan_facewall_until = 0.0; // 口袋脱困优先, 别跟老的倒半步状态打架
        local_data.titan_stuck_since = 0.0;
        local_data.should_recalculate_path = true;
        cmd.move_ = Vector3::new(push_fwd, push_side, 0.0);
        cmd.buttons &= !(Action::Walk as u32);
        if push_fwd >= 0.0 {
            cmd.buttons &= !(Action::Back as u32);
            cmd.buttons |= Action::Forward as u32;
        } else {
            cmd.buttons &= !(Action::Forward as u32);
            cmd.buttons |= Action::Back as u32;
        }
        cmd.buttons |= Action::Speed as u32;
        log_rate_limited("corner-escape", now, || {
            log::info!(
                "TF2BOT corner escape: f={:.0} b={:.0} l={:.0} r={:.0} push=({:.2},{:.2})",
                front_d,
                back_d,
                left_d,
                right_d,
                push_fwd,
                push_side
            );
        });
        return;
    }

    // 3) 侧移撞墙 → 立刻翻到开阔侧 (干净的门口左右拉扯)
    if local_data.titan_corner_strafe_dir == 0.0 {
        local_data.titan_corner_strafe_dir = 1.0;
    }
    if cmd.move_.y < -0.2 && left_d < STRAFE_WALL && right_d > left_d + 40.0 {
        local_data.titan_corner_strafe_dir = 1.0;
        cmd.move_.y = cmd.move_.y.abs().max(0.75);
    } else if cmd.move_.y > 0.2 && right_d < STRAFE_WALL && left_d > right_d + 40.0 {
        local_data.titan_corner_strafe_dir = -1.0;
        cmd.move_.y = -(cmd.move_.y.abs().max(0.75));
    }

    // 4) 后退即将撞墙 → 改纯横向拉扯
    if cmd.move_.x < -0.2 && back_d < BACK_WALL {
        cmd.move_.x = 0.10;
        cmd.move_.y = if right_d >= left_d { 0.92 } else { -0.92 };
    }

    // 5) 老路径 (v4.18): 正在倒半步脱离
    if now < local_data.titan_facewall_until {
        if local_data.titan_facewall_until - now > 0.70 {
            cmd.move_ = Vector3::new(-0.85, local_data.titan_facewall_side * 0.45, 0.0);
            cmd.buttons &= !(Action::Forward as u32 | Action::Walk as u32);
            cmd.buttons |= Action::Back as u32 | Action::Speed as u32;
        } else {
            cmd.move_ = Vector3::new(0.45, local_data.titan_facewall_side * 0.95, 0.0);
            cmd.buttons &= !(Action::Back as u32 | Action::Walk as u32);
            cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
        }
        return;
    }

    if cmd.move_.x <= 0.25 {
        local_data.titan_stuck_since = 0.0;
        return;
    }

    let mut vv = Vector3::ZERO;
    let vel = get_velocity_vector(helper, player, &mut vv);
    let spd = (vel.x * vel.x + vel.y * vel.y).sqrt();

    let stalled = spd < 45.0;
    let face_blocked = front_d < 121.5; // 等价老版 135u 射线 fraction < 0.90
    if stalled || face_blocked {
        if local_data.titan_stuck_since <= 0.0 {
            local_data.titan_stuck_since = now;
        }
        if now - local_data.titan_stuck_since >= 0.55 {
            local_data.titan_facewall_side = if left_d >= right_d { -1.0 } else { 1.0 };
            local_data.titan_facewall_until = now + 1.25;
            local_data.titan_stuck_since = 0.0;
            local_data.should_recalculate_path = true;
        }
    } else {
        local_data.titan_stuck_since = 0.0;
    }
}

/// v5.3.5 (参考包 titan_los_break_kite): 左右各横移 120u 后, 敌人射线还打不打得到 (false=能断线)
/// 高度取泰坦躯干 95u; trace 小于 0.95 = 被墙/柱/门框挡掉
const TITAN_COVER_PROBE_DIST: f32 = 120.0;
const TITAN_COVER_PROBE_H: f32 = 95.0;
fn kite_cover_flags(
    helper: &CUserCmdHelper,
    player: &CPlayer,
    origin: Vector3,
    target: Vector3,
) -> (bool, bool) {
    let mut dx = target.x - origin.x;
    let mut dy = target.y - origin.y;
    let l = (dx * dx + dy * dy).sqrt();
    if l < 1.0 {
        return (false, false);
    }
    dx /= l;
    dy /= l;
    // CUserCmd 的 move_.y 正 = 右; 世界侧向量 (-dy, dx) 是左
    let lx = -dy * TITAN_COVER_PROBE_DIST;
    let ly = dx * TITAN_COVER_PROBE_DIST;
    let probe_l = Vector3::new(origin.x + lx, origin.y + ly, origin.z);
    let probe_r = Vector3::new(origin.x - lx, origin.y - ly, origin.z);
    let f_l = trace_fraction_at_height(helper, player, target, probe_l, TITAN_COVER_PROBE_H);
    let f_r = trace_fraction_at_height(helper, player, target, probe_r, TITAN_COVER_PROBE_H);
    (f_l < 0.95, f_r < 0.95)
}
