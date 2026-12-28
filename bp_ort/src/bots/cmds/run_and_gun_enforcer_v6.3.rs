// bp-ort v6.3 — 边走边打硬性底线执行器（挂在 v6.0 混合器之前）
// 目标：彻底消灭“开火就站桩/减速发呆”，确保对枪全程保持高速横移/滑铲/墙跑压迫感。

#[derive(Debug, Clone, Copy)]
pub struct RunAndGunCtx {
    pub now: f32,
    pub is_titan: bool,
    pub is_firing_or_tracking: bool,
    pub explicit_stop_allowed: bool, // 仅限：蹲下接电池/蹲射矮门/留烟反骑乘/嘲讽
    pub target_pos: [f32; 3],
    pub self_pos: [f32; 3],
    pub cur_world_move_xy: [f32; 2],
    pub cur_move_scale: f32,
    pub bot_seed: u64,
    pub on_ground: bool,
    pub is_scoped_sniper: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RunAndGunOutput {
    pub enforced_world_move_xy: [f32; 2],
    pub enforced_move_scale: f32,
    pub trigger_jump_evade: bool,
    pub trigger_slide_duck: bool,
}

pub fn enforce_run_and_gun_momentum(ctx: RunAndGunCtx) -> RunAndGunOutput {
    if ctx.explicit_stop_allowed || !ctx.is_firing_or_tracking {
        return RunAndGunOutput {
            enforced_world_move_xy: ctx.cur_world_move_xy,
            enforced_move_scale: ctx.cur_move_scale,
            ..Default::default()
        };
    }

    let len = (ctx.cur_world_move_xy[0].powi(2) + ctx.cur_world_move_xy[1].powi(2)).sqrt();
    let dx = ctx.target_pos[0] - ctx.self_pos[0];
    let dy = ctx.target_pos[1] - ctx.self_pos[1];
    let tlen = (dx * dx + dy * dy).sqrt().max(1.0);
    let nx = dx / tlen;
    let ny = dy / tlen;

    // 拟人战斗横移换向（约每 0.42s~0.58s 切一次左右，带 bot_seed 错峰）
    let phase = ((ctx.now * 2.15) + ((ctx.bot_seed % 7) as f32 * 0.9)).sin();
    let strafe_sign = if phase >= 0.0 { 1.0 } else { -1.0 };
    let perp_x = -ny * strafe_sign;
    let perp_y = nx * strafe_sign;

    // 若上层移动方向几乎为空（说明某个旧分支把 move 清零了），强制注入战斗横移！
    let (mx, my) = if len < 0.15 {
        (perp_x, perp_y)
    } else {
        // 混合原跑图方向与战斗横移，保证既不丢节奏又让对面很难一梭子融化
        let bx = (ctx.cur_world_move_xy[0] / len) * 0.58 + perp_x * 0.42;
        let by = (ctx.cur_world_move_xy[1] / len) * 0.58 + perp_y * 0.42;
        let blen = (bx * bx + by * by).sqrt().max(1.0);
        (bx / blen, by / blen)
    };

    let min_scale = if ctx.is_titan {
        0.90
    } else if ctx.is_scoped_sniper {
        0.65
    } else {
        1.0
    };

    // 铁驭近中距交火时周期性滑铲/跳跃变向，保持高强度压迫
    let trigger_jump_evade = !ctx.is_titan && !ctx.is_scoped_sniper && ctx.on_ground && (phase.abs() < 0.18);
    let trigger_slide_duck = !ctx.is_titan && !ctx.is_scoped_sniper && !ctx.on_ground;

    RunAndGunOutput {
        enforced_world_move_xy: [mx, my],
        enforced_move_scale: ctx.cur_move_scale.max(min_scale),
        trigger_jump_evade,
        trigger_slide_duck,
    }
}
