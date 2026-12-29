//! v7.0 铁驭机动: DLL 侧适配层
//! 判定逻辑全在 `crate::bots::mv_core` (零依赖, 离线仿真共用同一份代码)。
//! 这里只做两件事: 用真实 trace 填 `mv_core::In`, 把 `mv_core::Out` 写进 CUserCmd。

use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::nudge_type;

use crate::{
    bindings::{Action, CUserCmd},
    bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*, mv_core},
};

const WALL_SEEK: f32 = mv_core::WALL_SEEK;

pub(super) fn tick(
    cmd: &mut CUserCmd,
    local_data: &mut BotData,
    helper: &CUserCmdHelper,
    player: &mut CPlayer,
    origin: Vector3,
    vel: Vector3,
    speed_xy: f32,
    on_ground: bool,
    goal_pos: Vector3,
    no_jump: bool,
) {
    let now = helper.globals.curTime;

    // 只清「本 tick 前面残留的蹲」, 不动 Jump (钩爪起跳/踩障碍是别的模块的合法业务)
    cmd.buttons &= !(Action::Duck as u32);

    let head = super::basic_combat::head_blocked(helper, player, origin);

    let yaw = cmd.world_view_angles.y;
    let yr = yaw.to_radians();
    let (sy, cy) = yr.sin_cos();
    let left = [-sy, cy];
    let right = [sy, -cy];
    let mut probe = |d: [f32; 2]| -> f32 {
        let to = Vector3::new(origin.x + d[0] * WALL_SEEK, origin.y + d[1] * WALL_SEEK, origin.z);
        let chest = origin + Vector3::new(0., 0., 45.);
        let (f, _) = view_rate(helper, chest, to + Vector3::new(0., 0., 45.), player, false);
        if f < 0.97 { f * WALL_SEEK } else { f32::MAX }
    };
    let wl = probe(left);
    let wr = probe(right);

    // 正前方 110u 有没有障碍 (门框/箱子) —— 有就不许往侧墙压 (治"卡门口进不去")
    let fwd = [yr.cos(), yr.sin()];
    let ahead_blocked = {
        let chest = origin + Vector3::new(0., 0., 45.);
        let to = Vector3::new(origin.x + fwd[0] * 110., origin.y + fwd[1] * 110., origin.z);
        let (f1, _) = view_rate(helper, chest, to + Vector3::new(0., 0., 45.), player, false);
        let knee = origin + Vector3::new(0., 0., 18.);
        let (f2, _) = view_rate(helper, knee, Vector3::new(to.x, to.y, to.z + 18.), player, false);
        f1 < 0.90 || f2 < 0.90
    };

    let inp = mv_core::In {
        now,
        px: origin.x,
        py: origin.y,
        vx: vel.x,
        vy: vel.y,
        on_ground,
        yaw_deg: yaw,
        goal_x: goal_pos.x,
        goal_y: goal_pos.y,
        wall_left: wl,
        wall_right: wr,
        head_blocked: head,
        ahead_blocked,
        no_jump,
        grapple_busy: now < local_data.grapple_release_at,
    };

    let mut st = mv_core::State {
        wall_since: local_data.mv_wall_since,
        kick_next: local_data.mv_kick_next,
        kicks: local_data.mv_kicks,
        hops: local_data.mv_hops,
        state: local_data.mv_state,
        log_next: 0.0,
    };
    let mut out = mv_core::step(&mut st, &inp, &mv_core::Policy::default());
    local_data.mv_wall_since = st.wall_since;
    local_data.mv_kick_next = st.kick_next;
    local_data.mv_kicks = st.kicks;
    local_data.mv_hops = st.hops;

    // v7.5 二段跳: ①空中侧墙 240u 内 → 二段跳去接墙跑 ②失速下落 → 二段跳补高度
    let mut dj = false;
    if !on_ground
        && !local_data.double_jumped
        && now - local_data.last_jump_time > 0.16
        && (wl <= 240. || wr <= 240. || (speed_xy < 140. && vel.z < -60.))
    {
        dj = true;
        local_data.double_jumped = true;
        local_data.last_jump_time = now;
    }

    // v7.11 蹲下闩锁: 头被挡就蹲住 0.35s, 别"蹲起蹲起"抖 (架子/矮顶里最常见)
    if head {
        local_data.duck_latch_until = now + 0.35;
    }
    if now < local_data.duck_latch_until && head {
        out.duck = true;
    }

    // v7.11 蹲着左右走卡住: 低速(<45)持续 >1.2s → 强制往前冲 (不左右摆), 2.4s 还没动就跳+换方向
    if on_ground && speed_xy < 45.0 {
        if local_data.low_speed_since <= 0. {
            local_data.low_speed_since = now;
        }
        let stuck = now - local_data.low_speed_since;
        if stuck > 1.2 {
            out.move_x = 1.0;
            out.move_y = 0.0;
            if stuck > 2.4 {
                out.jump = true;
                out.duck = false;
                local_data.low_speed_since = now - 0.8;
            }
        }
    } else {
        local_data.low_speed_since = 0.;
    }

    if out.jump || dj {
        cmd.buttons |= Action::Jump as u32;
        cmd.move_.z = 1.0;
    }
    if out.duck {
        cmd.buttons |= Action::Duck as u32;
    }
    if out.speed {
        cmd.buttons |= Action::Speed as u32;
    }
    if out.forward {
        cmd.buttons |= Action::Forward as u32;
    }
    cmd.move_.x = out.move_x;
    cmd.move_.y = out.move_y;

    // v7.9 可预判性: 冲刺跑直线太容易被打提前量 → 按 preset 的 strafe_interval 左右抖 (A/D spam)
    if on_ground && out.state == mv_core::ST_SPRINT {
        let iv = super::v60_apply::preset().pilot_strafe_switch_interval_s * (0.7 + 0.6 * ((now * 7.13) % 1.0));
        if local_data.strafe_dir == 0. || now >= local_data.strafe_next {
            local_data.strafe_dir = if local_data.strafe_dir >= 0. { -1. } else { 1. };
            local_data.strafe_next = now + iv.max(0.16);
        }
        cmd.move_.y = local_data.strafe_dir * 0.85;
    }
    if out.yaw_delta.abs() > 0.001 {
        cmd.world_view_angles.y += out.yaw_delta;
        cmd.camera_angles = cmd.world_view_angles;
    }

    if out.state != local_data.mv_state {
        local_data.mv_state = out.state;
        local_data.mv_since = now;
    }
    if now >= local_data.mv_log_next && out.state != mv_core::ST_SPRINT {
        local_data.mv_log_next = now + 1.0;
        log::info!(
            "TF2BOT v7.0 mv: state={} spd={:.0} ground={} wl={} wr={} kicks={} hops={}",
            out.state,
            speed_xy,
            on_ground as u8,
            if wl > 9000. { -1 } else { wl as i32 },
            if wr > 9000. { -1 } else { wr as i32 },
            local_data.mv_kicks,
            local_data.mv_hops
        );
    }
}
