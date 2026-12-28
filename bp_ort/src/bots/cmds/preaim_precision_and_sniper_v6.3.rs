// bp-ort v6.3 — 预瞄高精准收口 & 狙击弹道提前量（撞进预瞄线该狠就狠，被偷背仍保留拟人反应）

#[derive(Debug, Clone, Copy)]
pub struct PreaimPrecisionCtx {
    pub is_sniper_or_dmr: bool,
    /// 当前目标与我“预瞄准星”之间的夹角误差（度）
    pub angle_to_crosshair_deg: f32,
    pub target_dist: f32,
    pub projectile_speed_ups: Option<f32>, // None = 即时命中，Some(v) = 弹道枪如 Kraber/Wingman Elite
    pub target_pos: [f32; 3],
    pub target_vel: [f32; 3],
}

#[derive(Debug, Clone, Copy)]
pub struct PreaimPrecisionOutput {
    /// 最终使用的开火锥角缩放（越小越准）
    pub fire_cone_scale: f32,
    /// 狙击/精确射手武器允许开枪的最大误差角（度）
    pub sniper_fire_gate_deg: f32,
    /// 是否已经处于“预瞄架死”窗口
    pub is_preaim_punish: bool,
    /// 弹道提前量修正后的瞄准点（对 Kraber/北极星等大幅提升命中）
    pub lead_aim_pos: [f32; 3],
}

pub fn evaluate_preaim_precision(ctx: PreaimPrecisionCtx) -> PreaimPrecisionOutput {
    let is_preaim_punish = ctx.angle_to_crosshair_deg <= 16.0;

    // 1. 预瞄到人时收紧精度（惩罚直线撞枪口）；大角度被偷袭时保留适度拟人散射
    let fire_cone_scale = if ctx.is_sniper_or_dmr {
        if is_preaim_punish { 0.50 } else { 0.78 }
    } else if is_preaim_punish {
        0.64
    } else if ctx.angle_to_crosshair_deg <= 32.0 {
        0.84
    } else {
        1.0
    };

    // 2. 狙击枪严格等准星套稳再开枪（绝不 5°~8° 乱放空枪）
    let sniper_fire_gate_deg = if is_preaim_punish { 1.8 } else { 2.6 };

    // 3. 弹道武器速度提前量（例如 Kraber / Northstar 远距狙击）
    let lead_aim_pos = if let Some(speed) = ctx.projectile_speed_ups {
        let t_fly = (ctx.target_dist / speed.max(400.0)).clamp(0.0, 0.85);
        [
            ctx.target_pos[0] + ctx.target_vel[0] * t_fly * 0.88,
            ctx.target_pos[1] + ctx.target_vel[1] * t_fly * 0.88,
            ctx.target_pos[2] + ctx.target_vel[2] * t_fly * 0.75,
        ]
    } else {
        ctx.target_pos
    };

    PreaimPrecisionOutput {
        fire_cone_scale,
        sniper_fire_gate_deg,
        is_preaim_punish,
        lead_aim_pos,
    }
}
