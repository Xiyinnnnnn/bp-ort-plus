// bp-ort v6.2 — 铁驭“爱飞不爱走平地” + 防中路扎堆斥力 + 抬头防空响应

#[derive(Debug, Clone, Copy)]
pub struct AirWallBiasInput<'a> {
    pub is_titan: bool,
    pub is_scoped_long_gun: bool,
    pub on_ground: bool,
    pub is_wallrunning: bool,
    pub in_low_ceiling_or_deadend: bool,
    pub speed_xy: f32,
    pub self_pos: [f32; 3],
    pub goal_dir_xy: [f32; 2],
    /// 左右 145u 内是否有可蹭的垂直墙（Some(指向墙的单位向量, 距离)）
    pub nearest_runnable_wall: Option<([f32; 2], f32)>,
    /// 周围友军铁驭坐标列表（用于横向分散防扎堆送双杀）
    pub nearby_allies_xy: &'a [[f32; 2]],
    /// 近期高空威胁（抓钩/喷气背包/上方掉血，dz > 75u）
    pub overhead_threat_pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AirWallBiasOutput {
    /// 修正后的世界移动方向（偏向找墙起跳 + 远离扎堆队友）
    pub biased_world_move_xy: [f32; 2],
    /// 主动起跳蹭墙或开阔地滑铲跳
    pub trigger_jump: bool,
    pub trigger_slide_duck: bool,
    /// 若检测到头顶抓钩/空中扫射威胁，强制把抬头搜索角度放开
    pub overhead_look_target: Option<[f32; 3]>,
}

pub fn evaluate_air_bias_and_anti_clump(ctx: AirWallBiasInput<'_>) -> AirWallBiasOutput {
    if ctx.is_titan {
        return AirWallBiasOutput {
            biased_world_move_xy: ctx.goal_dir_xy,
            ..Default::default()
        };
    }

    let mut mx = ctx.goal_dir_xy[0];
    let mut my = ctx.goal_dir_xy[1];
    let mut trigger_jump = false;
    let mut trigger_slide_duck = false;

    // 1. 友军防扎堆斥力（距离 < 260u 时主动横向散开，避免中路送双杀）
    for ally in ctx.nearby_allies_xy {
        let dx = ctx.self_pos[0] - ally[0];
        let dy = ctx.self_pos[1] - ally[1];
        let dist = (dx * dx + dy * dy).sqrt();
        if dist > 1.0 && dist < 260.0 {
            let strength = (1.0 - dist / 260.0) * 0.85;
            mx += (dx / dist) * strength;
            my += (dy / dist) * strength;
        }
    }

    // 2. 主动“爱飞不爱走平地”：
    //    持长枪架点时不强行起跳乱飞；其他铁驭（尤其 SMG/霰弹）积极贴墙起跳或平地链滑铲跳
    if !ctx.is_scoped_long_gun && !ctx.in_low_ceiling_or_deadend {
        if let Some((to_wall_xy, wall_dist)) = ctx.nearest_runnable_wall {
            if !ctx.is_wallrunning && wall_dist <= 145.0 {
                // 略微斜切向墙面并起跳，上墙跑出高低差
                mx += to_wall_xy[0] * 0.42;
                my += to_wall_xy[1] * 0.42;
                if ctx.on_ground && wall_dist <= 82.0 && ctx.speed_xy >= 175.0 {
                    trigger_jump = true;
                }
            }
        } else if ctx.on_ground && ctx.speed_xy >= 195.0 {
            // 没有可蹭的墙 -> 平地滑铲跳变向保速，不再直线慢跑
            trigger_slide_duck = true;
            trigger_jump = true;
        }
    }

    let len = (mx * mx + my * my).sqrt().max(1.0);
    let biased_world_move_xy = [mx / len, my / len];

    // 3. 高空/头顶威胁（抓钩飞过/空中开火，dz > 75u）
    let overhead_look_target = ctx.overhead_threat_pos.filter(|p| p[2] - ctx.self_pos[2] > 75.0);

    AirWallBiasOutput {
        biased_world_move_xy,
        trigger_jump,
        trigger_slide_duck,
        overhead_look_target,
    }
}
