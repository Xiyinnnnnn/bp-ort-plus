// bp-ort v5.7.1 — 泰坦蹲射矮门 / 卡矮掩体模块（双射线判断 + 安全自动起身）
// Source 约定：站姿泰坦枪口/眼高约 +120u，蹲姿约 +82u。

#[derive(Debug, Clone, Copy)]
pub struct TitanCrouchPeekCtx {
    pub is_titan: bool,
    pub is_ronin: bool,
    pub is_scorch_pushing: bool,
    pub target_is_pilot_or_titan: bool,
    pub target_dist: f32,
    /// 从站姿高度 (+120u) 射线到目标是否通畅
    pub standing_los_ok: bool,
    /// 从蹲姿高度 (+82u) 射线到目标是否通畅
    pub crouched_los_ok: bool,
    /// 危险打断信号：电烟/手雷/核爆/被骑乘/需要冲刺位移
    pub hazard_or_rodeo_or_dash: bool,
    /// 是否正在装弹/蓄力且背靠矮掩体（可选：卡半高掩体压低弱点）
    pub reloading_behind_low_cover: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TitanCrouchPeekOutput {
    pub hold_duck: bool,
    /// 蹲射时原地稳住枪口，避免一边龟速蹲走一边乱晃
    pub stabilize_move_zero: bool,
}

pub fn evaluate_titan_crouch_peek(ctx: TitanCrouchPeekCtx) -> TitanCrouchPeekOutput {
    // 非泰坦、高机动/突脸导向泰坦、有危险/需冲刺 -> 立刻起身
    if !ctx.is_titan
        || ctx.is_ronin
        || ctx.is_scorch_pushing
        || ctx.hazard_or_rodeo_or_dash
    {
        return TitanCrouchPeekOutput::default();
    }

    // 敌方贴脸 (< 360u) 时绝不蹲着慢走当活靶子
    if ctx.target_dist < 360.0 {
        return TitanCrouchPeekOutput::default();
    }

    // 1. 典型矮门/低横梁射击：站着打门框上沿，蹲下刚好打通
    let low_doorway_shot = ctx.target_is_pilot_or_titan
        && !ctx.standing_los_ok
        && ctx.crouched_los_ok
        && ctx.target_dist <= 1650.0;

    // 2. 卡矮掩体换弹/蓄力压低驾驶舱弱点
    let cover_duck = ctx.reloading_behind_low_cover && ctx.target_dist >= 520.0;

    if low_doorway_shot || cover_duck {
        return TitanCrouchPeekOutput {
            hold_duck: true,
            stabilize_move_zero: low_doorway_shot,
        };
    }

    TitanCrouchPeekOutput::default()
}
