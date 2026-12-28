// bp-ort v6.2 — 去挂感拟人瞄准参数 + 赶路胸口水平预瞄（Crosshair Placement）

/// 替代过于像挂的 SweatyAce 极端参数：靠预瞄和身法打强度，不靠 1 帧锁头
#[derive(Debug, Clone, Copy)]
pub struct HumanVeteranAimProfile {
    pub acquire_delay_min_s: f32,
    pub acquire_delay_max_s: f32,
    /// 若已经在预瞄角附近（<= 22°）发现敌人，允许更自然的快速反应
    pub preaimed_acquire_delay_s: f32,
    pub track_deg_per_sec: f32,
    pub flick_deg_per_sec: f32,
    pub fire_cone_scale: f32,
    pub air_spread_penalty_scale: f32,
    /// 首次甩枪微小的过冲/回稳抖动（deg）
    pub initial_overshoot_deg: f32,
}

impl Default for HumanVeteranAimProfile {
    fn default() -> Self {
        Self {
            acquire_delay_min_s: 0.15,
            acquire_delay_max_s: 0.23,
            preaimed_acquire_delay_s: 0.085,
            track_deg_per_sec: 275.0,
            flick_deg_per_sec: 395.0,
            fire_cone_scale: 0.94,
            air_spread_penalty_scale: 0.88,
            initial_overshoot_deg: 2.2,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PreaimCtx {
    pub is_titan: bool,
    pub has_visual_target: bool,
    /// 是否正在进行明确的低头动作（例如低头看包蹲起嘲讽、跳下高台看落点）
    pub explicit_look_down: bool,
    pub self_pos: [f32; 3],
    pub move_yaw_deg: f32,
    /// 即将经过的转角/门框出口或最近听到的声音方向
    pub upcoming_corner_or_audio_pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy)]
pub struct PreaimAngles {
    pub active: bool,
    pub target_yaw_deg: f32,
    pub target_pitch_deg: f32,
    pub max_turn_deg_per_sec: f32,
}

/// 赶路预瞄：平时枪口稳在胸口水平线（-4° ~ +4°），接近转角/门框时提前架过去
pub fn compute_traverse_preaim(ctx: PreaimCtx) -> PreaimAngles {
    if ctx.has_visual_target || ctx.explicit_look_down {
        return PreaimAngles {
            active: false,
            target_yaw_deg: ctx.move_yaw_deg,
            target_pitch_deg: 0.0,
            max_turn_deg_per_sec: 0.0,
        };
    }

    if let Some(p) = ctx.upcoming_corner_or_audio_pos {
        let dx = p[0] - ctx.self_pos[0];
        let dy = p[1] - ctx.self_pos[1];
        let dz = p[2] - ctx.self_pos[2];
        let horiz = (dx * dx + dy * dy).sqrt().max(1.0);
        let yaw = dy.atan2(dx).to_degrees();
        // Source 约定：正 pitch 向下；尽量钳制在水平胸口高度，不无故低头看脚
        let raw_pitch = (-dz).atan2(horiz).to_degrees();
        let pitch = if dz > 80.0 {
            raw_pitch.clamp(-42.0, -5.0) // 高处有声音时真抬头
        } else {
            raw_pitch.clamp(-6.0, 5.0)
        };
        return PreaimAngles {
            active: true,
            target_yaw_deg: yaw,
            target_pitch_deg: pitch,
            max_turn_deg_per_sec: if ctx.is_titan { 165.0 } else { 220.0 },
        };
    }

    // 平时无线索赶路：准星保持在略微平视偏上的胸口线（-1.5°），告别“低头扫地跑”
    PreaimAngles {
        active: true,
        target_yaw_deg: ctx.move_yaw_deg,
        target_pitch_deg: if ctx.is_titan { -0.5 } else { -1.5 },
        max_turn_deg_per_sec: if ctx.is_titan { 140.0 } else { 195.0 },
    }
}
