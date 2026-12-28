// bp-ort v5.7 — 铁驭捏雷空爆（Cook Frag）+ 交战前喂雷（Pre-fight nade）模块

#[derive(Debug, Clone, Copy)]
pub struct FragCookCtx {
    pub now: f32,
    pub is_titan: bool,
    pub has_frag_ready: bool,
    pub self_hp_ratio: f32,
    pub self_pos: [f32; 3],
    /// 目标位置（可为刚丢失视野 <= 2.5s 的门框/转角/红点锚点）
    pub target_pos: Option<[f32; 3]>,
    pub target_is_pilot: bool,
    pub target_has_los: bool,
    pub last_seen_age_sec: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FragCookOutput {
    pub active: bool,
    /// 按住投掷物键（OffHand0）继续捏雷
    pub hold_cook_button: bool,
    /// 松开投掷物键扔出雷
    pub release_throw: bool,
    /// 略微抬高的抛射目标点（空爆点位）
    pub aim_pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Default)]
pub struct FragCookState {
    pub cooking_since: Option<f32>,
    pub planned_cook_sec: f32,
    pub last_throw_time: f32,
    pub cached_aim_pos: Option<[f32; 3]>,
}

impl FragCookState {
    /// TF2 手雷默认引信约 3.5s，飞行速度约 1100 u/s
    const FRAG_FUSE_SEC: f32 = 3.5;
    const FRAG_SPEED_UPS: f32 = 1100.0;
    const MAX_SAFE_COOK_SEC: f32 = 2.4;

    pub fn tick(&mut self, ctx: FragCookCtx) -> FragCookOutput {
        if ctx.is_titan {
            self.cooking_since = None;
            return FragCookOutput::default();
        }

        // 正在捏雷中：检查是否到空爆时机或必须紧急松手保命
        if let Some(start) = self.cooking_since {
            let held = ctx.now - start;
            let panic_release = ctx.self_hp_ratio < 0.25 || held >= Self::MAX_SAFE_COOK_SEC;
            if held >= self.planned_cook_sec || panic_release {
                self.cooking_since = None;
                self.last_throw_time = ctx.now;
                return FragCookOutput {
                    active: true,
                    hold_cook_button: false,
                    release_throw: true,
                    aim_pos: self.cached_aim_pos,
                };
            }
            return FragCookOutput {
                active: true,
                hold_cook_button: true,
                release_throw: false,
                aim_pos: self.cached_aim_pos,
            };
        }

        // 开始捏雷条件：冷却结束、有雷、目标是铁驭且在合理距离（280~960u）
        if !ctx.has_frag_ready || !ctx.target_is_pilot || ctx.now - self.last_throw_time < 6.0 {
            return FragCookOutput::default();
        }
        let Some(tpos) = ctx.target_pos else {
            return FragCookOutput::default();
        };

        // 交战前喂雷：无 LOS 但刚看到/刚冒红点（<= 2.5s），或者高点/掩体后
        let valid_prefight = !ctx.target_has_los && ctx.last_seen_age_sec <= 2.5;
        let valid_airburst = ctx.target_has_los && ctx.self_hp_ratio >= 0.50;
        if !valid_prefight && !valid_airburst {
            return FragCookOutput::default();
        }

        let dx = tpos[0] - ctx.self_pos[0];
        let dy = tpos[1] - ctx.self_pos[1];
        let dz = tpos[2] - ctx.self_pos[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        if !(280.0..=960.0).contains(&dist) {
            return FragCookOutput::default();
        }

        // 计算空爆捏雷时长：fuse - 飞行时间 - 安全余量 0.18s
        let t_fly = dist / Self::FRAG_SPEED_UPS;
        let cook = (Self::FRAG_FUSE_SEC - t_fly - 0.18).clamp(0.55, Self::MAX_SAFE_COOK_SEC);

        // 简单弹道抬高补偿（Source Z-up）
        let arc_lift = (dist * 0.16).clamp(24.0, 145.0);
        let aim = [tpos[0], tpos[1], tpos[2] + arc_lift];

        self.cooking_since = Some(ctx.now);
        self.planned_cook_sec = cook;
        self.cached_aim_pos = Some(aim);

        FragCookOutput {
            active: true,
            hold_cook_button: true,
            release_throw: false,
            aim_pos: Some(aim),
        }
    }
}
