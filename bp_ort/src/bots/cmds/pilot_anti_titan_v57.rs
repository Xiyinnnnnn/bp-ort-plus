// bp-ort v5.7 — 铁驭反泰坦节奏（露头-开炮-缩回换弹）+ 火焰星糊泰坦脸模块

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntiTitanPhase {
    Idle,
    /// 露头瞄准并开一发反泰坦武器（或先丢火焰星）
    PeekAndFire,
    /// 立刻缩回掩体后换弹/等泰坦转移准星
    HideAndReload,
}

#[derive(Debug, Clone, Copy)]
pub struct AntiTitanCtx {
    pub now: f32,
    pub is_titan: bool,
    pub has_firestar_ready: bool,
    pub has_at_weapon_ready: bool,
    pub at_weapon_needs_reload: bool,
    pub target_titan_pos: Option<[f32; 3]>,
    pub target_titan_has_los: bool,
    pub self_pos: [f32; 3],
    pub nearest_cover_retreat_dir: Option<[f32; 2]>,
    pub peek_dir: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AntiTitanOutput {
    pub active: bool,
    pub throw_firestar_cockpit: bool,
    pub fire_at_weapon: bool,
    pub trigger_reload: bool,
    pub aim_pos: Option<[f32; 3]>,
    pub move_xy: Option<[f32; 2]>,
    pub trigger_crouch: bool,
}

#[derive(Debug, Clone)]
pub struct AntiTitanState {
    pub phase: AntiTitanPhase,
    pub phase_start: f32,
    pub last_firestar_time: f32,
}

impl Default for AntiTitanState {
    fn default() -> Self {
        Self {
            phase: AntiTitanPhase::Idle,
            phase_start: 0.0,
            last_firestar_time: -999.0,
        }
    }
}

impl AntiTitanState {
    pub fn tick(&mut self, ctx: AntiTitanCtx) -> AntiTitanOutput {
        if ctx.is_titan {
            self.phase = AntiTitanPhase::Idle;
            return AntiTitanOutput::default();
        }
        let Some(tpos) = ctx.target_titan_pos else {
            self.phase = AntiTitanPhase::Idle;
            return AntiTitanOutput::default();
        };

        let dx = tpos[0] - ctx.self_pos[0];
        let dy = tpos[1] - ctx.self_pos[1];
        let dist = (dx * dx + dy * dy).sqrt();
        // 驾驶舱弱点高度（用来糊火焰星遮挡泰坦视野）
        let cockpit_pos = [tpos[0], tpos[1], tpos[2] + 108.0];

        // 1. 优先：距离在 180~680u 且有 LOS 时，火焰星直接糊泰坦驾驶舱挡视野
        if ctx.has_firestar_ready
            && ctx.target_titan_has_los
            && (180.0..=680.0).contains(&dist)
            && ctx.now - self.last_firestar_time > 2.0
        {
            self.last_firestar_time = ctx.now;
            self.phase = AntiTitanPhase::HideAndReload;
            self.phase_start = ctx.now;
            return AntiTitanOutput {
                active: true,
                throw_firestar_cockpit: true,
                fire_at_weapon: false,
                trigger_reload: false,
                aim_pos: Some(cockpit_pos),
                move_xy: ctx.nearest_cover_retreat_dir,
                trigger_crouch: false,
            };
        }

        // 2. 反泰坦露头-开炮-缩回换弹节奏
        match self.phase {
            AntiTitanPhase::Idle => {
                if ctx.at_weapon_needs_reload {
                    self.phase = AntiTitanPhase::HideAndReload;
                    self.phase_start = ctx.now;
                } else if ctx.has_at_weapon_ready && dist <= 1350.0 {
                    self.phase = AntiTitanPhase::PeekAndFire;
                    self.phase_start = ctx.now;
                }
                AntiTitanOutput::default()
            }
            AntiTitanPhase::PeekAndFire => {
                if ctx.at_weapon_needs_reload || ctx.now - self.phase_start > 1.15 {
                    self.phase = AntiTitanPhase::HideAndReload;
                    self.phase_start = ctx.now;
                    return AntiTitanOutput {
                        active: true,
                        trigger_reload: ctx.at_weapon_needs_reload,
                        move_xy: ctx.nearest_cover_retreat_dir,
                        ..Default::default()
                    };
                }
                AntiTitanOutput {
                    active: true,
                    fire_at_weapon: ctx.target_titan_has_los,
                    aim_pos: Some([tpos[0], tpos[1], tpos[2] + 95.0]),
                    move_xy: if !ctx.target_titan_has_los { ctx.peek_dir } else { None },
                    ..Default::default()
                }
            }
            AntiTitanPhase::HideAndReload => {
                let hide_dur = ctx.now - self.phase_start;
                if hide_dur > 1.35 && !ctx.at_weapon_needs_reload {
                    self.phase = AntiTitanPhase::PeekAndFire;
                    self.phase_start = ctx.now;
                }
                AntiTitanOutput {
                    active: true,
                    trigger_reload: ctx.at_weapon_needs_reload,
                    move_xy: ctx.nearest_cover_retreat_dir,
                    trigger_crouch: hide_dur > 0.25 && ctx.target_titan_has_los,
                    ..Default::default()
                }
            }
        }
    }
}
