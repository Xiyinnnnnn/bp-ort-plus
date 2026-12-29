// bp-ort v7.9 — 半自动扣成全自动 / 刚枪左右机动(蹭墙跑+bhop) / 主动靠近 / 近身一拳(沿 v7.6)
//
// 主人 12-29 反馈: ①半自动要扣成全自动 ②刚枪的时候要左右机动，也就是蹭墙跑 ③泼水尽可能快杀敌
//                  ④主动靠近，近身的话就直接一拳
//
// 落地:
//   - 半自动: `v73_apply::fire_gate` 直接放行 (Attack 按住, 引擎按武器自身射速截断 → 等同全自动)
//   - 刚枪机动 (铁驭, 目标可见且 ≤2200u): A-D 抖步换向 0.15~0.30s + 地面 bhop 小跳 (0.35~0.65s)
//     + 侧向 65u 探墙: 贴墙+跳 (蹭墙跑入口) ; 前压 1.0 (远) / 0.8 (中) / 0.35 (贴脸)
//   - 近身一拳仍由 v7.6 melee_kill 负责 (185u / 泰坦 300u)
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::nudge_type;

use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};

fn frac01(now: f32, salt: f32) -> f32 {
    let x = (now * salt).sin() * 43758.5453;
    x - x.floor()
}

/// 刚枪机动 tick (铁驭): 返回 true = 本 tick 覆写了 move_/buttons
pub(super) fn duel_mobility_tick(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
) -> bool {
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    if is_titan {
        return false;
    }
    if !(local_data.v57_tgt_valid && local_data.v57_tgt_visible) {
        return false;
    }
    let now = helper.globals.curTime;
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let d = distance3(origin, local_data.v57_tgt);
    if d > 2200.0 {
        return false;
    }

    // ---- A-D 抖步换向 0.15~0.30s ----
    if local_data.v79_strafe_dir == 0.0 || now >= local_data.v79_strafe_next {
        local_data.v79_strafe_dir = if local_data.v79_strafe_dir >= 0.0 { -1.0 } else { 1.0 };
        local_data.v79_strafe_next = now + 0.15 + frac01(now, 91.7) * 0.15;
    }
    let mut dir = local_data.v79_strafe_dir;

    // ---- 前压 (主动靠近) ----
    let fwd = if d > 800.0 {
        1.0
    } else if d > 300.0 {
        0.8
    } else {
        0.35
    };

    // ---- 地面 bhop ----
    let on_ground =
        unsafe { (helper.sv_funcs.is_on_ground)(nudge_type::<&CBaseEntity>(player)) } != 0;
    let mut jump = false;
    if on_ground && now >= local_data.v79_hop_next {
        local_data.v79_hop_next = now + 0.35 + frac01(now, 53.1) * 0.30;
        jump = true;
    }

    // ---- 蹭墙跑: 侧向 65u 探墙 (40 高) ----
    let yaw = cmd.world_view_angles.y.to_radians();
    let rx = -yaw.sin() * 65.0;
    let ry = yaw.cos() * 65.0;
    let fr = trace_fraction_at_height(
        helper,
        player,
        origin,
        origin + Vector3::new(rx, ry, 0.0),
        40.0,
    );
    let fl = trace_fraction_at_height(
        helper,
        player,
        origin,
        origin + Vector3::new(-rx, -ry, 0.0),
        40.0,
    );
    let mut wall = 0.0f32;
    if fr < 0.97 && fr <= fl {
        wall = 1.0;
    } else if fl < 0.97 {
        wall = -1.0;
    }
    if wall != 0.0 && now >= local_data.v79_wall_next {
        // 贴墙 + 起跳 → 墙跑入口 (空中贴墙即墙跑)
        dir = wall;
        jump = true;
        local_data.v79_wall_next = now + 0.45;
    }

    cmd.buttons &= !(Action::Back as u32
        | Action::Walk as u32
        | Action::Duck as u32
        | Action::Moveleft as u32
        | Action::Moveright as u32);
    cmd.move_ = Vector3::new(fwd, dir * 0.95, 0.0);
    cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
    if jump {
        cmd.buttons |= Action::Jump as u32;
        cmd.move_.z = 1.0;
    }

    if now >= local_data.v79_log_next {
        local_data.v79_log_next = now + 1.2;
        log::info!(
            "TF2BOT v7.9 duel: dist={:.0} dir={:+.0} wall={:+.0} jump={} fwd={:.2} ground={}",
            d,
            dir,
            wall,
            jump as u8,
            fwd,
            on_ground as u8
        );
    }
    true
}
