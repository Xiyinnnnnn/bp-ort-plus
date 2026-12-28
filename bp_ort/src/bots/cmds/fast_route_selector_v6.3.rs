// bp-ort v6.3 — 全程高速最优机动路线选择器（自己选最快的墙跑/滑铲/掩体线，不走平地中路）

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteSurfaceKind {
    OpenFlatJog,
    SlideHopLane,
    WallRunLane,
    CoverEdgePeek,
    HighGroundRoute,
}

#[derive(Debug, Clone, Copy)]
pub struct CandidateMoveLine {
    pub kind: RouteSurfaceKind,
    pub world_dir_xy: [f32; 2],
    /// 该方向的预期平均移动速度（u/s：平地~260，滑铲~420，墙跑~520+）
    pub expected_speed_ups: f32,
    /// 该方向沿途是否带掩体遮挡（0.0..=1.0）
    pub cover_score: f32,
    /// 该方向与目标进攻/撤退方向的一致度（-1.0..=1.0）
    pub goal_alignment: f32,
    /// 是否正暴露在敌方开阔交叉火力线上（0.0..=1.0）
    pub open_exposure_risk: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct FastRoutePick {
    pub kind: RouteSurfaceKind,
    pub world_dir_xy: [f32; 2],
    pub score: f32,
    pub want_jump_to_wall_or_hop: bool,
}

/// 从多条候选机动线里选出“速度最快 + 掩体最好 + 不走死平地”的路线
pub fn pick_fastest_tactical_line(
    is_damaged_or_reloading: bool,
    prefers_long_range_cover: bool,
    candidates: &[CandidateMoveLine],
) -> Option<FastRoutePick> {
    let mut best: Option<FastRoutePick> = None;

    for c in candidates {
        // 丢掉背离目标太多的无效回头路
        if c.goal_alignment < -0.15 {
            continue;
        }

        // 1. 速度评分（鼓励选墙跑 > 滑铲跳 > 平地慢跑）
        let speed_norm = (c.expected_speed_ups / 550.0).clamp(0.0, 1.35);
        let surface_bonus = match c.kind {
            RouteSurfaceKind::WallRunLane => 0.42,
            RouteSurfaceKind::HighGroundRoute => 0.36,
            RouteSurfaceKind::SlideHopLane => 0.25,
            RouteSurfaceKind::CoverEdgePeek => 0.22,
            RouteSurfaceKind::OpenFlatJog => -0.20, // 显式惩罚平地直线慢跑
        };

        // 2. 掩体与暴露风险权重：受伤/换弹/长枪架点时大幅偏好掩体边缘
        let cover_w = if is_damaged_or_reloading || prefers_long_range_cover {
            0.95
        } else {
            0.48
        };
        let expose_penalty = c.open_exposure_risk
            * if is_damaged_or_reloading || prefers_long_range_cover {
                0.85
            } else {
                0.42
            };

        let score = speed_norm * 0.72
            + surface_bonus
            + c.goal_alignment * 0.55
            + c.cover_score * cover_w
            - expose_penalty;

        if best.map_or(true, |b| score > b.score) {
            best = Some(FastRoutePick {
                kind: c.kind,
                world_dir_xy: c.world_dir_xy,
                score,
                want_jump_to_wall_or_hop: matches!(
                    c.kind,
                    RouteSurfaceKind::WallRunLane
                        | RouteSurfaceKind::SlideHopLane
                        | RouteSurfaceKind::HighGroundRoute
                ),
            });
        }
    }

    best
}
