// bp-ort v6.2 — 带瞄具长枪/狙击手掩体纪律（禁止开火后傻乎乎走进空地打近战）

#[derive(Debug, Clone, Copy)]
pub struct ScopedCoverCtx {
    pub is_titan: bool,
    /// 是否手持带瞄具长枪 / DMR / Kraber / Double Take / G2 / Hemlok 等中远距武器
    pub is_scoped_long_gun: bool,
    pub target_dist: f32,
    pub has_los: bool,
    /// 当前是否站在墙角/掩体边缘（距离最近掩体 <= 190u）
    pub near_cover_anchor: bool,
    /// 回到最近掩体墙角的方向（单位向量 XY）
    pub back_to_cover_dir: Option<[f32; 2]>,
    pub self_pos: [f32; 3],
    pub target_pos: [f32; 3],
    pub self_hp_ratio: f32,
    pub is_reloading: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScopedCoverOutput {
    pub active: bool,
    /// 禁止向空地前压，保持在掩体/远距线
    pub forbid_push_open_ground: bool,
    /// 世界空间建议移动方向（回缩掩体或沿墙横拉）
    pub world_move_xy: Option<[f32; 2]>,
    /// 敌人贴得太近时提示切副武器（手枪/SMG）
    pub prefer_switch_sidearm: bool,
}

pub fn evaluate_scoped_cover_discipline(ctx: ScopedCoverCtx) -> ScopedCoverOutput {
    if ctx.is_titan || !ctx.is_scoped_long_gun {
        return ScopedCoverOutput::default();
    }

    let dx = ctx.self_pos[0] - ctx.target_pos[0];
    let dy = ctx.self_pos[1] - ctx.target_pos[1];
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let away_x = dx / len;
    let away_y = dy / len;

    // 1. 敌人已经压进近战圈 (< 560u)：果断边退边拉掩体，必要时切副武器
    if ctx.target_dist < 560.0 {
        let move_xy = ctx.back_to_cover_dir.unwrap_or([away_x, away_y]);
        return ScopedCoverOutput {
            active: true,
            forbid_push_open_ground: true,
            world_move_xy: Some(move_xy),
            prefer_switch_sidearm: ctx.target_dist < 390.0,
        };
    }

    // 2. 换弹或血量偏低时：立刻缩回墙角，不要露在空地对射
    if (ctx.is_reloading || ctx.self_hp_ratio < 0.65) && ctx.back_to_cover_dir.is_some() {
        return ScopedCoverOutput {
            active: true,
            forbid_push_open_ground: true,
            world_move_xy: ctx.back_to_cover_dir,
            prefer_switch_sidearm: false,
        };
    }

    // 3. 刚在墙角开过火且已经偏离掩体：拉回掩体附近保持距离优势
    if !ctx.near_cover_anchor && ctx.has_los && ctx.target_dist <= 1550.0 {
        return ScopedCoverOutput {
            active: true,
            forbid_push_open_ground: true,
            world_move_xy: ctx.back_to_cover_dir.or(Some([away_x, away_y])),
            prefer_switch_sidearm: false,
        };
    }

    // 正常站在掩体附近架枪时：只禁止往前冲进空地
    ScopedCoverOutput {
        active: true,
        forbid_push_open_ground: true,
        world_move_xy: None,
        prefer_switch_sidearm: false,
    }
}
