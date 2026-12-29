// bp-ort v5.5 — 铁驭抓钩抓泰坦（甩弧）+ 飞天偷电池 + 偷完脱战/送电池模块

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrappleRodeoPhase {
    Idle,
    /// 对准泰坦上身/肩背发射抓钩
    AimAndFireGrapple,
    /// 抓钩拉升阶段：外侧甩弧越过泰坦肩部，避开正脸拳击
    SlingshotArc,
    /// 飞在空中俯冲落到泰坦背部准备触发 Rodeo
    AerialDropRodeo,
    /// 刚偷完电池：立刻拉开距离或送往残血友方泰坦
    EscapeWithBattery,
}

#[derive(Debug, Clone, Copy)]
pub struct GrappleRodeoCtx {
    pub now: f32,
    pub is_titan: bool,
    pub has_grapple_loadout: bool,
    pub grapple_ready: bool,
    pub is_rodeoing: bool,
    pub has_battery: bool,
    pub self_pos: [f32; 3],
    pub target_titan_pos: Option<[f32; 3]>,
    pub target_titan_aim_angle_deg: f32, // 泰坦正脸朝向与我的夹角（>50° 才安全，说明背对/侧对）
    pub target_titan_has_los: bool,
    pub friendly_low_titan_pos: Option<[f32; 3]>,
    pub safe_escape_pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GrappleRodeoOutput {
    pub active: bool,
    pub fire_tactical_grapple: bool,
    pub trigger_jump: bool,
    pub move_xy: Option<[f32; 2]>,
    pub aim_pos: Option<[f32; 3]>,
    pub air_strafe_side: i8, // -1 左甩弧, +1 右甩弧
}

#[derive(Debug, Clone)]
pub struct GrappleRodeoState {
    pub phase: GrappleRodeoPhase,
    pub phase_start: f32,
    pub cooldown_until: f32,
    pub arc_side: i8,
}

impl Default for GrappleRodeoState {
    fn default() -> Self {
        Self {
            phase: GrappleRodeoPhase::Idle,
            phase_start: 0.0,
            cooldown_until: 0.0,
            arc_side: 1,
        }
    }
}

impl GrappleRodeoState {
    pub fn cancel(&mut self) {
        self.phase = GrappleRodeoPhase::Idle;
    }

    pub fn tick(&mut self, ctx: GrappleRodeoCtx) -> GrappleRodeoOutput {
        if ctx.is_titan {
            self.phase = GrappleRodeoPhase::Idle;
            return GrappleRodeoOutput::default();
        }

        // 刚偷到电池：优先脱离敌方泰坦或送给附近残血友方泰坦
        if ctx.has_battery && !ctx.is_rodeoing {
            self.phase = GrappleRodeoPhase::EscapeWithBattery;
            let dest = ctx.friendly_low_titan_pos.or(ctx.safe_escape_pos);
            if let Some(d) = dest {
                let dx = d[0] - ctx.self_pos[0];
                let dy = d[1] - ctx.self_pos[1];
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                return GrappleRodeoOutput {
                    active: true,
                    fire_tactical_grapple: ctx.grapple_ready && len > 260.0 && len < 980.0, // v6.32: 420→260 (近锚也能甩)
                    trigger_jump: true,
                    move_xy: Some([dx / len, dy / len]),
                    aim_pos: Some([d[0], d[1], d[2] + 95.0]),
                    air_strafe_side: 0,
                };
            }
            return GrappleRodeoOutput::default();
        }

        // 正在骑乘时交给 Rodeo/电烟跳车模块接管
        if ctx.is_rodeoing {
            self.phase = GrappleRodeoPhase::Idle;
            return GrappleRodeoOutput::default();
        }

        let Some(tpos) = ctx.target_titan_pos else {
            self.phase = GrappleRodeoPhase::Idle;
            return GrappleRodeoOutput::default();
        };

        let dx = tpos[0] - ctx.self_pos[0];
        let dy = tpos[1] - ctx.self_pos[1];
        let dist = (dx * dx + dy * dy).sqrt();
        let dz = ctx.self_pos[2] - tpos[2];

        match self.phase {
            GrappleRodeoPhase::Idle => {
                // 1. 已经在泰坦上方且较近 -> 直接飞天落背偷电池
                if dz > 95.0 && dist <= 460.0 {
                    self.phase = GrappleRodeoPhase::AerialDropRodeo;
                    self.phase_start = ctx.now;
                    return self.tick_aerial_drop(ctx, tpos, dx, dy, dist);
                }

                // 2. 抓钩就绪 + 距离在 TF2 抓钩甜点区 + 敌方泰坦没死盯我正脸
                let angle_safe = ctx.target_titan_aim_angle_deg >= 52.0;
                if ctx.has_grapple_loadout
                    && ctx.grapple_ready
                    && ctx.target_titan_has_los
                    && ctx.now >= self.cooldown_until
                    && (260.0..=920.0).contains(&dist)
                    && angle_safe
                {
                    self.phase = GrappleRodeoPhase::AimAndFireGrapple;
                    self.phase_start = ctx.now;
                    // 随机选择从左肩还是右肩甩弧绕背
                    self.arc_side = if (ctx.now as i32) % 2 == 0 { 1 } else { -1 };
                    return GrappleRodeoOutput {
                        active: true,
                        fire_tactical_grapple: true,
                        trigger_jump: true,
                        move_xy: Some([dx / dist.max(1.0), dy / dist.max(1.0)]),
                        // 瞄向泰坦肩背上方（比中心偏高，方便拉到顶背触发 Rodeo）
                        aim_pos: Some([tpos[0], tpos[1], tpos[2] + 135.0]),
                        air_strafe_side: self.arc_side,
                    };
                }
                GrappleRodeoOutput::default()
            }
            GrappleRodeoPhase::AimAndFireGrapple => {
                self.phase = GrappleRodeoPhase::SlingshotArc;
                self.phase_start = ctx.now;
                self.tick_slingshot(ctx, tpos, dx, dy, dist)
            }
            GrappleRodeoPhase::SlingshotArc => {
                if ctx.now - self.phase_start > 1.15 || dist < 110.0 {
                    self.phase = GrappleRodeoPhase::AerialDropRodeo;
                    self.phase_start = ctx.now;
                    self.cooldown_until = ctx.now + 7.5;
                }
                self.tick_slingshot(ctx, tpos, dx, dy, dist)
            }
            GrappleRodeoPhase::AerialDropRodeo => {
                if ctx.now - self.phase_start > 1.0 || dist > 620.0 {
                    self.phase = GrappleRodeoPhase::Idle;
                    self.cooldown_until = ctx.now + 6.0;
                    return GrappleRodeoOutput::default();
                }
                self.tick_aerial_drop(ctx, tpos, dx, dy, dist)
            }
            GrappleRodeoPhase::EscapeWithBattery => {
                self.phase = GrappleRodeoPhase::Idle;
                GrappleRodeoOutput::default()
            }
        }
    }

    fn tick_slingshot(
        &self,
        _ctx: GrappleRodeoCtx,
        tpos: [f32; 3],
        dx: f32,
        dy: f32,
        dist: f32,
    ) -> GrappleRodeoOutput {
        // 垂直于连线的横向甩弧向量（arc_side = ±1），避免直线撞进泰坦正脸拳头
        let len = dist.max(1.0);
        let nx = dx / len;
        let ny = dy / len;
        let side_x = -ny * (self.arc_side as f32);
        let side_y = nx * (self.arc_side as f32);

        let mx = nx * 0.55 + side_x * 0.83;
        let my = ny * 0.55 + side_y * 0.83;
        let mlen = (mx * mx + my * my).sqrt().max(1.0);

        GrappleRodeoOutput {
            active: true,
            fire_tactical_grapple: false,
            trigger_jump: true,
            move_xy: Some([mx / mlen, my / mlen]),
            aim_pos: Some([tpos[0], tpos[1], tpos[2] + 150.0]),
            air_strafe_side: self.arc_side,
        }
    }

    fn tick_aerial_drop(
        &self,
        _ctx: GrappleRodeoCtx,
        tpos: [f32; 3],
        dx: f32,
        dy: f32,
        dist: f32,
    ) -> GrappleRodeoOutput {
        let len = dist.max(1.0);
        GrappleRodeoOutput {
            active: true,
            fire_tactical_grapple: false,
            trigger_jump: false,
            move_xy: Some([dx / len, dy / len]),
            aim_pos: Some([tpos[0], tpos[1], tpos[2] + 125.0]),
            air_strafe_side: 0,
        }
    }
}
