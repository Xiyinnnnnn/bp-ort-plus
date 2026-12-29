use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::{get_player_index, nudge_type};

use crate::{
    bindings::{Action, CUserCmd},
    navmesh::Hull,
};

use super::{BotData, BotShared, cmds_helper::CUserCmdHelper, cmds_utils::*};

mod basic_combat;
mod battery_yoinker;
mod hardpoint;
mod slide_hopper;
mod titan_combat;
pub(super) mod titan_playbooks;
pub(super) mod titan_v493;
pub(super) mod titan_v501;
pub(super) mod titan_v502;
pub(super) mod titan_v51;
pub(super) mod titan_v52;
pub(super) mod taunt_v54;
pub(super) mod titan_v53;
// v5.5+v5.6 合并包 (2026-12-28 参考包 bp_ort_v5.5_v5.6_merged_2026-12-27)
pub(super) mod hazard_v55;
pub(super) mod grapple_rodeo_v55;
pub(super) mod wall_parkour_v55;
pub(super) mod northstar_repo_v56;
pub(super) mod v55_v56_apply;
// v5.7 完整合并包 (参考包 bp_ort_v5.7_complete_2026-12-27, 含 v5.7.1 泰坦蹲射)
pub(super) mod titan_bait_nuke_v57;
pub(super) mod titan_teamplay_v57;
pub(super) mod titan_crouch_peek_v571;
pub(super) mod pilot_anti_titan_v57;
pub(super) mod pilot_frag_cook_v57;
pub(super) mod pilot_move_tact_v57;
pub(super) mod titan_own_smoke_guard_v572; // v5.7.2: 电子烟阵营校验 + 留烟反骑乘
pub(super) mod v57_apply;
// v5.8 战报感知与全局仇恨脑 (参考包 bp_ort_v5.8_killfeed_aggro_brain_2026-12-28)
pub(super) mod aggro_lane_v58;
pub(super) mod killfeed_v58;
pub(super) mod v58_apply;
pub(super) mod titan_killfeed_adapter_v581; // v5.8.1: 泰坦轻量化接入战报系统
// v5.9 + v5.9.1 听声辨位与受击反击 (参考包 bp_ort_v5.9_audio_hit_react_complete_2026-12-28)
// 三个参考模块本体 0 改动, 在 lib.rs 用 #[path] 声明为 crate 级模块
pub(super) mod v59_apply;
// v6.0 + v6.1 双通道跑打投影 + 三档拟人 (参考包 bp_ort_v6.0_v6.1_merged_2026-12-28)
// 三个参考模块本体 0 改动, 在 lib.rs 用 #[path] 声明为 crate 级模块
pub(super) mod v60_apply;
pub(super) mod v62_apply;
pub(super) mod v63_apply;
pub(super) mod mobility_v7; // v7.0 铁驭机动单一权威
pub(super) mod v73_apply;
pub(super) mod v75_apply; // v7.5 距离精度 / 真值破片雷空爆 / 被狙复仇雷 // v7.3 射速上限/半自动点射/压枪/预瞄区满火力/远距受击/扎堆禁蹲
pub(super) mod v76_apply; // v7.6 雷/烟/炸蛛强化闪避 + 距离反应/开火曲线 + 近身一拳秒杀
pub(super) mod v77_apply; // v7.7 准度两档 + 胸/头打点 + 受击临时爆发
pub(super) mod v78_apply; // v7.8 开火频率两档 + 视距 4800 + 残血才找掩体
pub(super) mod v79_apply; // v7.9 半自动扣成全自动 + 刚枪左右机动(蹭墙跑/bhop)
pub(super) mod v710_apply; // v7.10 上压力+真人感: 见人就射/贴脸黏枪/被打必反打 (保留人类反应下限)
pub(super) mod v711_apply; // v7.11 散弹枪线修正(打点28u/压枪不截断/垂判降) + 预瞄增强(预判×1.35/预热转头/丢视野记忆)
pub(super) mod v712_apply; // v7.12 真值命中盒打点 (trace 实测顶/底/头部 group, 不再猜 36u/56u)
pub(super) mod v713_apply; // v7.13 压枪用武器脚本真值 (viewkick + springs 稳态后坐)
pub(super) mod v714_aggro; // v7.14 全局仇恨: KD 连杀王 / 消耗战刷分王 (本局累计不衰减)
pub(super) mod v714_turret; // v7.14 反哨戒炮塔 (混战优先拆炮塔)

pub fn reset_on_new_game() {
    hardpoint::reset_hardpoint(None, None);
    v58_apply::reset(); // v5.8: 清空战报追踪器 (换局/换图)
    v59_apply::reset(); // v5.9: 清空听声记忆/受击反应状态
    v60_apply::reset(); // v6.0: 清空身体方向 capture 缓存
    v62_apply::reset(); // v6.2: 清空掩体缓存
    v714_aggro::reset(); // v7.14: 清空全局仇恨表 (换局换图)
}

pub(super) fn get_cmd(
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    sim_type: i32,
    local_data: &mut BotData,
    shared: &mut BotShared,
) -> Option<CUserCmd> {
    let mut v = Vector3::default();
    let player_by_index = helper.sv_funcs.get_player_by_index;
    let helper = unsafe {
        CUserCmdHelper {
            angles: *(helper.sv_funcs.eye_angles)(player, &mut v),
            cmd_num: player.m_rank as u32,
            ..CUserCmdHelper::construct_from_global(helper)
        }
    };

    // v5.0.3: 开局运输机(载入/冻结阶段) `m_frozen` —— 这期间不下移动与攻击指令,
    // 否则 bot 会往舱壁/彼此身上挤, 表现就是「开场在运输机里穿模」
    if player.m_frozen {
        {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            if N.fetch_add(1, Ordering::Relaxed) % 600 == 0 {
                log::info!("bot frozen gate: skip cmd (m_frozen=true)");
            }
        }
        return Some(CUserCmd::new_basic_move(Vector3::ZERO, 0, &helper));
    }

    {
        let desired_hull =
            if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) } {
                Hull::Titan
            } else {
                Hull::Human
            };
        if Some(desired_hull) != local_data.nav_query.as_ref().map(|q| q.hull)
            && helper.globals.curTime >= local_data.next_nav_retry
        {
            if local_data.nav_query.is_none() {
                local_data.nav_query = crate::navmesh::navigation::Navigation::new(desired_hull);
            } else if let Some(query) = local_data.nav_query.as_mut() {
                _ = query.switch_query(desired_hull);
            }
            local_data.next_nav_retry = helper.globals.curTime + 1.0;
        }
    }

    let command_number = {
        player.m_rank += 1; // using this for command number
        player.m_rank as u32
    };

    let mut cmd = Some(match sim_type {
        sim_type
            if let Some(cmd_func) = crate::PLUGIN
                .wait()
                .bots
                .external_simulations
                .simulations
                .read()
                .values()
                .find_map(move |sim_info| {
                    sim_info
                        .simulation_maps
                        .get(&(sim_type.max(0).unsigned_abs() as usize))
                }) =>
        {
            cmd_func(&helper, player)
        }

        _ if unsafe { (helper.sv_funcs.is_alive)(nudge_type::<&CBaseEntity>(player)) == 0 } => {
            if let Some(query) = local_data.nav_query.as_mut() {
                query.clear_path()
            }
            local_data.next_path_jump = None;
            hardpoint::reset_hardpoint(Some(player), Some(local_data));

            CUserCmd::new_empty(&helper)
        }
        1 | 12 => {
            local_data.counter += 1;
            if unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0
                && local_data.counter.div_euclid(10).is_multiple_of(4)
            {
                CUserCmd::new_basic_move(Vector3::new(0., 0., 1.), Action::Jump as u32, &helper)
            } else {
                CUserCmd::new_basic_move(
                    Vector3::new(0., 0., 0.),
                    if sim_type == 12 {
                        Action::Attack
                    } else {
                        Action::Duck
                    } as u32,
                    &helper,
                )
            }
        }
        2 => {
            let origin = player.m_vecAbsOrigin;

            let target = match local_data.counter {
                0 => Vector3::new(-528., 13., 2.),
                1 => Vector3::new(-592., -1401., 2.),
                2 => Vector3::new(-500., -1000., 2.),
                3 => Vector3::new(-400., -0., 2.),
                _ => {
                    local_data.counter = 0;
                    Vector3::new(-528., 13., 2.)
                }
            };

            let mut cmd = CUserCmd::new_basic_move(
                Vector3::new(1., 0., 0.),
                Action::Forward as u32 | Action::Walk as u32 | Action::Duck as u32,
                &helper,
            );

            if ((origin.x - target.x).powi(2) + (origin.y - target.y).powi(2)).sqrt() < 100. {
                local_data.counter += 1;
            }

            cmd.world_view_angles.y = look_at(origin, target).y;

            cmd
        }
        3 => unsafe {
            let origin = *player.get_origin(&mut v);
            let counter = &mut local_data.counter;
            let target = match player_by_index(1).as_mut() {
                Some(player)
                    if helper
                        .engine_funcs
                        .client_array
                        .as_mut()
                        .map(|client| client.m_bFakePlayer)
                        .unwrap_or_default() =>
                {
                    *player.get_origin(&mut v)
                }
                _ => Vector3::ZERO,
            };

            let mut cmd = CUserCmd::new_basic_move(
                Vector3::new(1., 0., 0.),
                Action::Forward as u32 | Action::Speed as u32,
                &helper,
            );

            let distance =
                (origin.x - target.x).powi(2) as f64 + (origin.y - target.y).powi(2) as f64;

            if distance < 810000. {
                cmd.buttons = Action::Melee as u32;
                cmd.move_.x = 0.;
                *counter = 0;
            } else if distance > 625000000. {
                if *counter < 50 {
                    *counter += 1;
                } else {
                    *counter += 1;

                    if *counter > 200 {
                        *counter = 0;
                    }

                    let can_jump = (*counter).is_multiple_of(5);

                    if (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) != 0
                        && can_jump
                    {
                        cmd.buttons |= Action::Jump as u32;
                    }
                    cmd.buttons |= Action::Duck as u32;
                }
            } else {
                cmd.buttons |= Action::Duck as u32;
            }

            let diff = target - origin;
            cmd.world_view_angles.y = diff.y.atan2(diff.x) * 180. / std::f32::consts::PI;

            player.m_localAngles = cmd.world_view_angles;

            cmd
        },
        4..=10 => {
            let mut cmd = basic_combat::basic_combat(player, &helper, sim_type, local_data, shared);
            // v6.0 双通道: basic_combat 出口立刻把「身体方向」反解成世界 XY 存下来
            // (后面 v55/v57/v58/v59 会改视角 —— 抓钩/捏雷/滑铲跳/听声瞥枪/蹲射)
            v60_apply::pilot_capture_body(&cmd, player);
            // v5.5+v5.6 合并包: 雷烟规避 > 抓钩骑泰坦 > 蹭墙跳 (激活时已把 taunt.cancel())
            let v55_active = v55_v56_apply::iron_tick_and_apply(&mut cmd, player, &helper, local_data);
            // v5.7 完整合并包: 铁驭反泰坦节奏 / 捏雷空爆 / 滑铲跳 (v5.5 已接管本 tick 则让位)
            let v57_active =
                v57_apply::iron_tick_and_apply_v57(&mut cmd, player, &helper, local_data, v55_active);
            // v5.8 战报感知: 连死换线 —— 前进中往风险最低的路线偏航 (只叠横向推力, 不改寻路)
            if !v55_active && !v57_active {
                let mut v58v = Vector3::ZERO;
                let origin58 = unsafe { *player.get_origin(&mut v58v) };
                v58_apply::pilot_lane_steer(
                    &mut cmd,
                    origin58,
                    player.m_iTeamNum,
                    get_player_index(player),
                    helper.globals.curTime,
                );
            }
            // v5.9 听声辨位与受击反击: 铁驭受击扭身/跳蹲/残血撤掩体 + 战术技能
            // (铁驭瞄准不动: 仍由 v4.6 受击急转 / v5.1.1 听声回头 / human_aim 负责)
            let v59_active = if !v55_active && !v57_active {
                v59_apply::iron_tick_and_apply_v59(&mut cmd, player, &helper, local_data)
            } else {
                false
            };
            // v6.2 去挂感 + 赶路胸口水平预瞄 + 长枪掩体纪律 + 飞天防空防扎堆
            // (v5.9 听声瞥枪接管镜头的那一 tick 让位; v6.0 之前跑, 好让双通道按最终视角投影)
            if !v55_active && !v57_active {
                v62_apply::iron_tick_and_apply_v62(
                    &mut cmd,
                    player,
                    &helper,
                    local_data,
                    v59_active,
                );
            }
            // v6.0 + v6.1 双通道混合器: tick 末尾统一「世界→最终视角」投影 + 武器腰射策略 + 开火不锁脚
            // 排在 taunt 之前 (嘲讽是显式停脚, 必须由它最后覆写)
            if !v55_active && !v57_active {
                v60_apply::pilot_tick_and_apply_v60(&mut cmd, player, &helper, local_data);
            }
            // v7.3 远距受击转向 + 扎堆(>=3)禁蹲散开 (在混合器之后: 直接改最终视角/move_)
            if !v55_active && !v57_active {
                v73_apply::pilot_tick_and_apply_v73(&mut cmd, player, &helper, local_data);
            }
            // v7.5 被狙复仇: 记仇 → 贴近 → 空爆破片雷 (持久: 复活不丢)
            if !v55_active && !v57_active {
                v75_apply::sniper_grudge_tick(&mut cmd, player, &helper, local_data);
            }
            // v7.6: 雷/烟/炸蛛强化闪避 (最高优先) + 炸蛛优先击杀 + 近身一拳秒杀 (铁驭 & 泰坦通用)
            let v76_acted = v76_apply::v76_tick_and_apply(&mut cmd, player, &helper, local_data);
            // v7.9: 刚枪左右机动 (A-D 抖步 + bhop + 侧墙蹭墙跑) + 主动靠近 (v76 接管时让位)
            if !v76_acted {
                v79_apply::duel_mobility_tick(&mut cmd, player, &helper, local_data);
            }
            // v5.4 (参考包 community_taunts): 击杀后社区嘲讽 —— 必须排在所有机动/战斗/Layer0/蓄力之后覆写
            if !v55_active && !v57_active {
                taunt_v54::tick_and_apply(&mut cmd, player, &helper, local_data);
            }
            // v6.30 全局兜底闸: 用户要求「没有加速技巧就不许蹲」——
            // 真冲刺只有 260, 所以门设 340: 激素 338 / 墙跑 420 / 钩爪 420 / 捏雷爆发 之后才准 Duck;
            // 头顶有矮障碍(钻洞)例外。v55/v57/v59/v62/v63 任何漏出来的蹲都在这被削掉
            {
                let mut vv = Vector3::ZERO;
                let vel = get_velocity_vector(&helper, player, &mut vv);
                let sp = (vel.x * vel.x + vel.y * vel.y).sqrt();
                let gor = unsafe { *player.get_origin(&mut vv) };
                let head = basic_combat::head_blocked(&helper, player, gor);
                // v7.5 蹲着走: 只有「头顶真被挡」或「起跳/滑铲跳后 0.12s 内」才准蹲
                //   (原来只按速度门 340 → 高速蹭地的模块(57/62/63)一蹲就一路蹲着走)
                let recent_jump = helper.globals.curTime - local_data.last_jump_time <= 0.12;
                // v7.11 低顶禁跳: 头顶 72u 内被挡(柱子/矮顶/架子) → 一律不许 Jump, 削掉"硬跳硬蹭"
                //   (v55/v57/v62/v63/basic_combat 都会往 cmd 里按 Jump, 逐个改门不现实 → 出口兜)
                if head && cmd.buttons & (Action::Jump as u32) != 0 {
                    cmd.buttons &= !(Action::Jump as u32);
                    local_data.mob_jump_killed = local_data.mob_jump_killed.saturating_add(1);
                    if helper.globals.curTime >= local_data.mob_jump_log_next {
                        local_data.mob_jump_log_next = helper.globals.curTime + 1.0;
                        log::info!(
                            "TF2BOT v7.11 jumpgate: 低顶禁跳 killed={}",
                            local_data.mob_jump_killed
                        );
                    }
                }
                let duck_latch = helper.globals.curTime < local_data.duck_latch_until;
                if cmd.buttons & (Action::Duck as u32) != 0 && sp < 340. && !head && !recent_jump && !duck_latch {
                    cmd.buttons &= !(Action::Duck as u32);
                    local_data.mob_duck_killed = local_data.mob_duck_killed.saturating_add(1);
                    if helper.globals.curTime >= local_data.mob_duck_log_next {
                        local_data.mob_duck_log_next = helper.globals.curTime + 1.0;
                        log::info!(
                            "TF2BOT v6.30 duckgate: spd={:.0} killed={} (低速蹲已被削掉)",
                            sp,
                            local_data.mob_duck_killed
                        );
                    }
                }
            }
            // v7.4 出口视角限速兜底 (治击杀回放里的超高速跳变):
            //   任何层瞬时写死的角度 (受击急转 / 听声瞥枪 / 反泰坦 look_at / 嘲讽 / 隔烟盲打)
            //   在出口统一按 300°/s 限速, 并同步 aim_cur (否则下一帧 human_aim 又从更远角度起算)
            {
                let now_v = helper.globals.curTime;
                let is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
                let first = local_data.v74_prev_t <= 0.0;
                let dt_v = if first {
                    1.0 / 60.0
                } else {
                    (now_v - local_data.v74_prev_t).clamp(0.004, 0.05)
                };
                local_data.v74_prev_t = now_v;
                if !first {
                    // v7.6: 出口限速按交战距离放宽 (近身跟枪要快: 铁驭 300→420, 泰坦 330→400), 远处不变
                    let d76 = if local_data.v73_dist > 0.0 { local_data.v73_dist } else { 1200.0 };
                    let max_step =
                        v76_apply::view_clamp_rate_by_dist(d76, is_t) * dt_v;
                    let pv = local_data.v74_prev_view;
                    let mut dy = cmd.world_view_angles.y - pv.y;
                    while dy > 180.0 {
                        dy -= 360.0;
                    }
                    while dy < -180.0 {
                        dy += 360.0;
                    }
                    let dx = cmd.world_view_angles.x - pv.x;
                    let cy = dy.clamp(-max_step, max_step);
                    let cx = dx.clamp(-max_step, max_step);
                    if (cy - dy).abs() > 0.001 || (cx - dx).abs() > 0.001 {
                        let mut ny = pv.y + cy;
                        while ny > 180.0 {
                            ny -= 360.0;
                        }
                        while ny < -180.0 {
                            ny += 360.0;
                        }
                        cmd.world_view_angles.y = ny;
                        cmd.world_view_angles.x = (pv.x + cx).clamp(-89.0, 89.0);
                        local_data.aim_cur.x = cmd.world_view_angles.x;
                        local_data.aim_cur.y = cmd.world_view_angles.y;
                        local_data.v74_clamp_n = local_data.v74_clamp_n.saturating_add(1);
                        if now_v >= local_data.v74_clamp_log_next {
                            local_data.v74_clamp_log_next = now_v + 2.0;
                            log::info!(
                                "TF2BOT v7.4 view_clamp: n={} dt={:.3} raw=({:.1},{:.1})",
                                local_data.v74_clamp_n,
                                dt_v,
                                dx,
                                dy
                            );
                        }
                    }
                }
                local_data.v74_prev_view = cmd.world_view_angles;
            }
            cmd
        }
        13..=15 => 'end: {
            let mut cmd = CUserCmd::new_empty(&helper);

            let origin = unsafe { *player.get_origin(&mut v) };
            let team = player.m_iTeamNum;
            let mut v = Vector3::ZERO;

            let maybe_target = if sim_type == 13 {
                farthest_player(origin, team, &helper)
                    .map(|target| unsafe { (*target.get_origin(&mut v), get_player_index(target)) })
            } else if sim_type == 14 {
                closest_player(origin, team, &helper)
                    .map(|target| unsafe { (*target.get_origin(&mut v), get_player_index(target)) })
            } else {
                Some((
                    local_data.target_pos,
                    local_data.target_pos.x.abs() as usize,
                ))
            };

            let Some((target, last_index)) = maybe_target else {
                break 'end cmd;
            };

            if path_to_target(
                &mut cmd,
                local_data,
                player,
                origin,
                target,
                local_data.last_target_index != last_index,
                &helper,
            ) {
                local_data.last_target_index = last_index
            }
            // v3.9: 绕后/冲战线赶路也要 3D 机动
            let is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
            basic_combat::mobility_tick(&mut cmd, local_data, &helper, player, target, is_t, false);
            cmd
        }
        16 => {
            let mut cmd = CUserCmd::new_basic_move(
                Vector3::new(1.0, 0., 0.),
                Action::Forward as u32,
                &helper,
            );
            cmd.world_view_angles = helper.angles + Vector3::new(0., 10., 0.);

            cmd
        }
        17 => {
            let origin = player.m_vecAbsOrigin;
            let team = player.m_iTeamNum;

            let target = unsafe {
                find_player_in_view(
                    origin,
                    Some(*(helper.sv_funcs.view_angles)(player, &mut v)),
                    team,
                    &helper,
                    None,
                    None,
                    false,
                    false,
                )
                .map(|(player, should_shoot)| ((*player.get_origin(&mut v), player), should_shoot))
            };

            log::info!(
                "can see target {} at {:?}",
                target
                    .as_ref()
                    .map(|(_, can_see)| *can_see)
                    .unwrap_or(false),
                target.map(|((pos, _), _)| pos)
            );

            CUserCmd::new_empty(&helper)
        }
        18 => battery_yoinker::battery_yoinker(&helper, player, local_data),
        19 => {
            // titan mounter
            let mut cmd = CUserCmd::new_empty(&helper);
            let origin = unsafe { *player.get_origin(&mut v) };

            if let Some(titan_pos) = unsafe { (helper.sv_funcs.get_pet_titan)(player).as_ref() }
                .map(|titan| unsafe { *titan.get_origin(&mut v) })
            {
                path_to_target(
                    &mut cmd,
                    local_data,
                    player,
                    origin,
                    titan_pos,
                    local_data.should_recalculate_path,
                    &helper,
                );

                if (origin.x - titan_pos.x).powi(2) + (origin.y - titan_pos.y).powi(2) < 81000.
                    && (helper.globals.frameCount / 2 % 4 != 0)
                {
                    cmd.world_view_angles = look_at(origin, titan_pos);
                    cmd.buttons |= Action::Use as u32;
                }
            } else {
                cmd.world_view_angles.x = -90.;
                cmd.buttons |= Action::Duck as u32;
            }

            cmd
        }
        20 => slide_hopper::slide_hopper(&helper, player, local_data),
        21 => {
            let mut cmd = CUserCmd::new_empty(&helper);
            let origin = unsafe { *player.get_origin(&mut v) };

            local_data.approach_range = Some(1.);
            _ = path_to_target(
                &mut cmd,
                local_data,
                player,
                origin,
                local_data.target_pos,
                local_data.should_recalculate_path,
                &helper,
            );

            local_data.should_recalculate_path = false;

            cmd
        }
        22 => {
            local_data.approach_range = None;
            local_data.target_pos = Vector3::new(10000., 10000., 10000.);

            CUserCmd::new_empty(&helper)
        }

        23 => {
            let mut cmd = CUserCmd::new_empty(&helper);
            let origin = unsafe { *player.get_origin(&mut v) };

            cmd.world_view_angles = look_at(origin, local_data.target_pos);

            cmd
        }
        30 => CUserCmd::new_basic_move(Vector3::ZERO, Action::OffHand0 as u32, &helper),
        31 => CUserCmd::new_basic_move(Vector3::ZERO, Action::OffHand1 as u32, &helper),
        32 => CUserCmd::new_basic_move(Vector3::ZERO, Action::OffHand2 as u32, &helper),
        33 => CUserCmd::new_basic_move(Vector3::ZERO, Action::OffHand3 as u32, &helper),
        34 => CUserCmd::new_basic_move(Vector3::ZERO, Action::OffHand4 as u32, &helper),

        _ => CUserCmd::new_empty(&helper),
    })?;

    cmd.command_number = command_number;

    Some(cmd)
}
