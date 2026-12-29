// bp-ort v5.7 — 铁驭真正滑铲跳保速（Slide-hop）+ 空中变向（Air-strafe）+ 战术技能真时机

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PilotTactical {
    None,
    Grapple,
    Stim,
    Cloak,
    PhaseShift,
    AWall,
    PulseBlade,
    HoloPilot,
}

#[derive(Debug, Clone, Copy)]
pub struct MovementTacticalCtx {
    pub now: f32,
    pub is_titan: bool,
    pub on_ground: bool,
    pub is_wallrunning: bool,
    pub in_low_ceiling_or_deadend: bool,
    pub speed_xy: f32,
    pub self_hp_ratio: f32,
    pub tactical: PilotTactical,
    pub tactical_ready: bool,
    pub wants_fast_traverse: bool,
    pub has_battery: bool,
    pub approaching_enemy_titan_rodeo: bool,
    pub danger_nuke_or_smoke_or_titan_punch: bool,
    pub facing_enemy_titan: bool,
    pub recent_unseen_door_or_red_dot: bool,
    pub turn_dir_sign: f32, // -1.0 左拐, +1.0 右拐, 0.0 直线
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MovementTacticalOutput {
    pub hold_duck_slide: bool,
    pub trigger_jump: bool,
    pub air_strafe_right: f32,   // -1.0..=1.0
    pub air_strafe_yaw_rate: f32,// deg/s
    pub fire_tactical: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SlideHopState {
    pub last_jump_time: f32,
    pub landing_slide_until: f32,
    pub was_on_ground: bool,
}

impl SlideHopState {
    pub fn tick(&mut self, ctx: MovementTacticalCtx) -> MovementTacticalOutput {
        if ctx.is_titan {
            return MovementTacticalOutput::default();
        }
        let mut out = MovementTacticalOutput::default();

        // 1. 真正的滑铲跳保速（Slide-hop）：高速落地瞬间按蹲滑铲 -> 立刻起跳
        let allow_hop = !ctx.in_low_ceiling_or_deadend
            && !ctx.is_wallrunning
            && ctx.wants_fast_traverse
            && ctx.speed_xy >= 320.0; // v6.32: 235→320, 和 basic_combat 的滑铲跳门一致(冲刺 260 不跳)

        if allow_hop {
            // 刚落地瞬间进入短滑铲窗口
            if ctx.on_ground && !self.was_on_ground {
                self.landing_slide_until = ctx.now + 0.11;
            }

            if !ctx.on_ground {
                // 空中提前按住蹲（准备落地滑铲衔接），配合空中变向
                out.hold_duck_slide = true;
                if ctx.turn_dir_sign.abs() > 0.1 {
                    let s = ctx.turn_dir_sign.signum();
                    out.air_strafe_right = s;
                    out.air_strafe_yaw_rate = s * 58.0; // 平滑画弧
                }
            } else if ctx.now < self.landing_slide_until {
                // 落地瞬间先滑一下再弹出跳起
                out.hold_duck_slide = true;
                if ctx.now - self.last_jump_time >= 0.20 {
                    out.trigger_jump = true;
                    self.last_jump_time = ctx.now;
                }
            } else if ctx.now - self.last_jump_time >= 0.24 {
                out.hold_duck_slide = true;
                out.trigger_jump = true;
                self.last_jump_time = ctx.now;
            }
        }
        self.was_on_ground = ctx.on_ground;

        // 2. 战术技能的“真玩家时机”（拒绝冷却好就乱按）
        if ctx.tactical_ready {
            out.fire_tactical = match ctx.tactical {
                PilotTactical::Cloak => {
                    // 隐身留给面向泰坦/偷电池，绝不在普通铁驭面前白交
                    ctx.approaching_enemy_titan_rodeo || ctx.facing_enemy_titan
                }
                PilotTactical::PhaseShift => {
                    // 相位转移留给躲核爆/电烟/泰坦挥拳或极残血保命
                    ctx.danger_nuke_or_smoke_or_titan_punch || ctx.self_hp_ratio < 0.35
                }
                PilotTactical::Stim => {
                    // 兴奋剂用于残血脱战、抢电池冲刺、或开阔地高速转点
                    ctx.self_hp_ratio < 0.45
                        || ctx.has_battery
                        || (ctx.wants_fast_traverse && ctx.speed_xy > 210.0)
                }
                PilotTactical::AWall => {
                    // A-Wall 用于打泰坦反制或架住已知门框
                    ctx.facing_enemy_titan && ctx.on_ground
                }
                PilotTactical::PulseBlade => {
                    // 脉冲刀扔向刚丢视野的门口/红点区
                    ctx.recent_unseen_door_or_red_dot
                }
                PilotTactical::HoloPilot => {
                    // 全息幻象在探头转角前放出骗枪
                    ctx.recent_unseen_door_or_red_dot && ctx.on_ground
                }
                PilotTactical::Grapple | PilotTactical::None => false, // 抓钩由 v5.5 专用模块接管
            };
        }

        out
    }
}
