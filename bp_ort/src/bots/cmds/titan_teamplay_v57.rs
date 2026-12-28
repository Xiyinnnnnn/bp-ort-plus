// bp-ort v5.7 — 泰坦团队拟人配合模块（帮队友拍背 + 蹲下配合友军铁驭插电池）

#[derive(Debug, Clone, Copy)]
pub struct FriendlyTitanRodeoInfo {
    pub pos: [f32; 3],
    pub dist: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct FriendlyBatteryCarrierInfo {
    pub pos: [f32; 3],
    pub dist: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct TitanTeamplayCtx {
    pub is_titan: bool,
    pub self_pos: [f32; 3],
    pub self_hp_ratio: f32,
    pub immediate_lethal_threat: bool,
    pub dash_ready: bool,
    /// 附近正在被敌方铁驭骑乘的友方泰坦
    pub rodeod_friendly: Option<FriendlyTitanRodeoInfo>,
    /// 附近正拿着电池朝我跑来的友方铁驭
    pub battery_carrier: Option<FriendlyBatteryCarrierInfo>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TitanTeamplayOutput {
    pub active: bool,
    pub move_xy: Option<[f32; 2]>,
    pub trigger_dash: bool,
    pub trigger_melee: bool,
    pub crouch_for_battery: bool,
    pub override_move_zero: bool,
    pub aim_pos: Option<[f32; 3]>,
}

pub fn evaluate_titan_teamplay(ctx: TitanTeamplayCtx) -> TitanTeamplayOutput {
    if !ctx.is_titan {
        return TitanTeamplayOutput::default();
    }

    // 1. 帮队友拍背（Punch-off assist）：友方泰坦被骑乘且距离 <= 680u
    if let Some(ally) = ctx.rodeod_friendly {
        if ally.dist <= 680.0 && !ctx.immediate_lethal_threat {
            let dx = ally.pos[0] - ctx.self_pos[0];
            let dy = ally.pos[1] - ctx.self_pos[1];
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            // 瞄向友方泰坦背部上方一点，方便拳头判定拍中背上的敌方铁驭
            let back_aim = [ally.pos[0], ally.pos[1], ally.pos[2] + 130.0];

            if ally.dist <= 270.0 {
                return TitanTeamplayOutput {
                    active: true,
                    move_xy: Some([dx / len * 0.4, dy / len * 0.4]),
                    trigger_dash: false,
                    trigger_melee: true,
                    crouch_for_battery: false,
                    override_move_zero: false,
                    aim_pos: Some(back_aim),
                };
            } else {
                return TitanTeamplayOutput {
                    active: true,
                    move_xy: Some([dx / len, dy / len]),
                    trigger_dash: ctx.dash_ready && ally.dist > 380.0,
                    trigger_melee: false,
                    crouch_for_battery: false,
                    override_move_zero: false,
                    aim_pos: Some(back_aim),
                };
            }
        }
    }

    // 2. 蹲下配合友军铁驭插电池（仅在我确实缺血、无贴脸致命威胁时）
    if let Some(carrier) = ctx.battery_carrier {
        if carrier.dist <= 420.0 && ctx.self_hp_ratio < 0.90 && !ctx.immediate_lethal_threat {
            return TitanTeamplayOutput {
                active: true,
                move_xy: None,
                trigger_dash: false,
                trigger_melee: false,
                crouch_for_battery: true,
                override_move_zero: true,
                aim_pos: None,
            };
        }
    }

    TitanTeamplayOutput::default()
}
