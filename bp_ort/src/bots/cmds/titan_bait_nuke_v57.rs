// bp-ort v5.7 — 泰坦骗盾/骗技能 + Doomed 核爆贴脸 + 躲核爆模块

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnemyShieldState {
    None,
    IonVortexActive,
    RoninSwordBlock,
    ToneParticleWall,
    LegionGunShield,
    ScorchThermalShield,
}

#[derive(Debug, Clone, Copy)]
pub struct BaitAndNukeCtx {
    pub now: f32,
    pub is_titan: bool,
    pub is_doomed: bool,
    pub has_nuke_eject_kit: bool,
    pub self_hp_ratio: f32,
    pub dash_ready: bool,
    pub self_pos: [f32; 3],
    pub target_pos: Option<[f32; 3]>,
    pub target_is_titan: bool,
    pub enemy_shield: EnemyShieldState,
    pub enemy_shield_up_sec: f32,
    pub near_scorch_firewall: bool,
    /// 附近是否检测到敌方泰坦触发核爆弹射（白光/音效/EntityFlag）
    pub enemy_nuke_pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BaitAndNukeOutput {
    pub force_escape_nuke: bool,
    pub trigger_nuke_eject: bool,
    pub hold_fire_for_bait: bool,     // 停火不喂离子盾/剑挡
    pub hold_high_value_skill: bool,  // 暂停火箭/满蓄力/大招，等对方盾收起来
    pub aim_splash_feet: bool,        // 打离子脚边溅射（仅爆炸类/烈焰/巨妖）
    pub flank_around_shield: bool,    // 面对巨妖盾/军团枪盾绕侧角
    pub move_xy: Option<[f32; 2]>,
    pub trigger_dash: bool,
}

pub fn evaluate_bait_and_nuke(ctx: BaitAndNukeCtx) -> BaitAndNukeOutput {
    let mut out = BaitAndNukeOutput::default();

    // 1. 最高优先级：躲避敌方核爆弹射（反方向冲刺脱离）
    if let Some(nuke_pos) = ctx.enemy_nuke_pos {
        let dx = ctx.self_pos[0] - nuke_pos[0];
        let dy = ctx.self_pos[1] - nuke_pos[1];
        let dist = (dx * dx + dy * dy).sqrt();
        let safe_radius = if ctx.is_titan { 760.0 } else { 680.0 };
        if dist <= safe_radius {
            let len = dist.max(1.0);
            return BaitAndNukeOutput {
                force_escape_nuke: true,
                move_xy: Some([dx / len, dy / len]),
                trigger_dash: ctx.is_titan && ctx.dash_ready,
                hold_fire_for_bait: true,
                ..Default::default()
            };
        }
    }

    if !ctx.is_titan {
        return out;
    }

    // 2. 自己进入 Doomed 且带核爆套件：贴近敌方泰坦引爆换命/逼退
    if ctx.is_doomed && ctx.has_nuke_eject_kit {
        if let Some(tpos) = ctx.target_pos {
            if ctx.target_is_titan {
                let dx = tpos[0] - ctx.self_pos[0];
                let dy = tpos[1] - ctx.self_pos[1];
                let dist = (dx * dx + dy * dy).sqrt();
                if dist <= 320.0 && ctx.self_hp_ratio <= 0.12 {
                    out.trigger_nuke_eject = true;
                    return out;
                } else if dist <= 620.0 && ctx.self_hp_ratio <= 0.22 {
                    let len = dist.max(1.0);
                    out.move_xy = Some([dx / len, dy / len]);
                    out.trigger_dash = ctx.dash_ready && dist > 260.0;
                    return out;
                }
            }
        }
    }

    // 3. 避开烈焰火墙：不要傻踩着烧
    if ctx.near_scorch_firewall {
        if let Some(tpos) = ctx.target_pos {
            let dx = ctx.self_pos[0] - tpos[0];
            let dy = ctx.self_pos[1] - tpos[1];
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            // 侧后方拉开
            out.move_xy = Some([-dy / len * 0.75 + dx / len * 0.65, dx / len * 0.75 + dy / len * 0.65]);
            out.trigger_dash = ctx.dash_ready;
        }
    }

    // 4. 骗盾 / 骗技能
    match ctx.enemy_shield {
        EnemyShieldState::None => {}
        EnemyShieldState::IonVortexActive => {
            // 离子举盾前 1.6s 内坚决停火不喂子弹；超过 1.6s 允许打脚边溅射骗蓝
            if ctx.enemy_shield_up_sec < 1.6 {
                out.hold_fire_for_bait = true;
            } else {
                out.hold_fire_for_bait = false;
                out.aim_splash_feet = true;
            }
            out.hold_high_value_skill = true;
        }
        EnemyShieldState::RoninSwordBlock => {
            // 浪人剑挡减伤极高：留着高伤技能/满蓄力，等他放下剑挡打后摇
            out.hold_high_value_skill = true;
        }
        EnemyShieldState::ToneParticleWall | EnemyShieldState::LegionGunShield => {
            // 巨妖盾 / 军团盾：不要原地硬灌子弹，尝试侧拉绕角度
            out.flank_around_shield = true;
            out.hold_high_value_skill = ctx.enemy_shield_up_sec < 2.2;
        }
        EnemyShieldState::ScorchThermalShield => {
            // 烈焰开热能盾贴脸：立刻后撤冲刺拉开距离
            if let Some(tpos) = ctx.target_pos {
                let dx = ctx.self_pos[0] - tpos[0];
                let dy = ctx.self_pos[1] - tpos[1];
                let dist = (dx * dx + dy * dy).sqrt();
                if dist < 440.0 {
                    let len = dist.max(1.0);
                    out.move_xy = Some([dx / len, dy / len]);
                    out.trigger_dash = ctx.dash_ready;
                }
            }
        }
    }

    out
}
