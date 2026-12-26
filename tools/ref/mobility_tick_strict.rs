// 强制全局 3D 机动控制器 (赶路、冲战线、绕后、抢旗全部必须调用!)
// 禁止只挂在 human_combat_move 内部!

pub fn mobility_tick(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    goal_pos: Vector3,
    is_titan: bool,
) {
    if is_titan {
        return;
    }
    let now = helper.globals.curTime;
    let mut ov = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut ov) };
    let dist_to_goal = distance3(origin, goal_pos);

    // 只有距目标很近 (< 300u) 或处于 A-Wall 架盾期才允许落地站稳
    if dist_to_goal < 300.0 || now < local_data.a_wall_hold_until {
        return;
    }

    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    let mut vv = Vector3::ZERO;
    let vel = get_velocity_vector(helper, player, &mut vv);
    let speed_xy = (vel.x * vel.x + vel.y * vel.y).sqrt();

    // 统计防偷懒指标: air_ratio 与 peak_spd
    local_data.mob_samples += 1;
    if !on_ground {
        local_data.mob_air_samples += 1;
    }
    if speed_xy > local_data.mob_peak_spd {
        local_data.mob_peak_spd = speed_xy;
    }

    // 1. 抬头寻找高空勾爪锚点 (22°~40° 仰角 trace_ray)
    if dist_to_goal > 650.0 && now >= local_data.ability_next {
        if let Some(name) = lookup_ent(player.m_inventory.offhandWeapons[1], helper.sv_funcs)
            .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        {
            if name == "mp_ability_grapple" {
                let to_goal = normalize_xy(goal_pos - origin);
                let probe_end = origin + to_goal * 900.0 + Vector3::new(0., 0., 460.0); // 约 27° 仰角
                let (frac, hit) = view_rate_hit(helper, origin, probe_end, player, false);
                if frac > 0.35 && frac < 0.96 && hit.z > origin.z + 120.0 {
                    // 对准高点起钩并启动 0.56s 甩勾爪窗口
                    cmd.world_view_angles = look_angles(origin, hit);
                    cmd.buttons |= Action::OffHand1 as u32;
                    local_data.grapple_release_at = now + 0.56;
                    local_data.ability_next = now + 3.2;
                }
            }
        }
    }

    // 2. 强制 SlideHop + 联动 yaw 的 AirStrafe (严禁空中按 W!)
    if on_ground {
        if speed_xy > 260.0 {
            if local_data.ground_ticks == 0 {
                cmd.buttons |= Action::Duck as u32;
            } else {
                cmd.buttons |= Action::Jump as u32;
                cmd.move_.z = 1.0;
            }
            local_data.ground_ticks += 1;
        } else {
            local_data.ground_ticks = 0;
            cmd.buttons |= Action::Forward as u32;
            cmd.move_.x = 1.0;
        }
    } else {
        local_data.ground_ticks = 0;
        let desired_yaw = (goal_pos.y - origin.y).atan2(goal_pos.x - origin.x).to_degrees();
        let dyaw = wrap_yaw_delta(desired_yaw - cmd.world_view_angles.y);
        let side = if dyaw >= 0.0 { -1.0 } else { 1.0 };
        // 必须同步偏转视角才能吃到 Source 引擎 AirStrafe 加速度!
        cmd.world_view_angles.y = wrap_yaw_delta(cmd.world_view_angles.y + dyaw.clamp(-3.0, 3.0));
        cmd.move_.x = 0.0; // 空中禁按 W
        cmd.move_.y = side;
        cmd.buttons &= !(Action::Forward as u32);
    }
}
