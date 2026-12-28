// bp-ort v5.9.1 — 泰坦专属听声辨位（防偷背/架通道）与受击反击（开盾/横冲/反打黑枪）

use crate::audio_awareness_v5_9::{AudioAwareness, SoundKind};

#[derive(Debug, Clone, Copy)]
pub struct TitanDefenseAndReactCtx {
    pub now: f32,
    pub self_pos: [f32; 3],
    pub self_yaw: f32,
    pub self_hp_ratio: f32,
    pub has_visual_target: bool,
    pub dash_ready: bool,
    pub defensive_skill_ready: bool, // 涡流盾/剑挡/粒子墙/枪盾/热能盾
    pub smoke_ready: bool,
    pub is_rodeod: bool,
    /// 最近 0.8s 内累计受到的伤害
    pub recent_burst_dmg: f32,
    pub last_hit_time: f32,
    pub last_attacker_pos: Option<[f32; 3]>,
    pub attacker_is_behind: bool,
    pub nearest_cover_dir: Option<[f32; 2]>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TitanDefenseAndReactOutput {
    pub active: bool,
    pub move_xy: Option<[f32; 2]>,
    pub trigger_dash: bool,
    pub trigger_defensive_skill: bool,
    pub trigger_smoke_if_rodeod: bool,
    pub pre_melee_check_rear: bool,
    pub desired_yaw: Option<f32>,
    pub max_turn_deg_per_sec: f32,
}

/// 泰坦专属听声防偷背 + 受击开盾横冲反击
pub fn evaluate_titan_audio_and_hit_react(
    ctx: TitanDefenseAndReactCtx,
    audio: &mut AudioAwareness,
) -> TitanDefenseAndReactOutput {
    let mut out = TitanDefenseAndReactOutput::default();

    // 1. 被骑乘：直接优先交烟
    if ctx.is_rodeod && ctx.smoke_ready {
        out.active = true;
        out.trigger_smoke_if_rodeod = true;
    }

    // 2. 刚刚挨打（<= 0.9s）：高爆发先开防御技能 + 横向冲刺脱离射线，背后黑枪边退边转身
    let hit_age = ctx.now - ctx.last_hit_time;
    if (0.0..=0.9).contains(&hit_age) {
        if let Some(apos) = ctx.last_attacker_pos {
            let dx = apos[0] - ctx.self_pos[0];
            let dy = apos[1] - ctx.self_pos[1];
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            let dir_x = dx / dist;
            let dir_y = dy / dist;

            // 高爆发伤害（蓄力磁轨/火箭齐射/连击）-> 果断开盾/剑挡
            if ctx.defensive_skill_ready && (ctx.recent_burst_dmg >= 850.0 || ctx.self_hp_ratio < 0.40) {
                out.trigger_defensive_skill = true;
            }

            // 垂直侧移或退回最近掩体
            let move_xy = if let Some(c) = ctx.nearest_cover_dir {
                c
            } else {
                [-dir_y, dir_x]
            };
            out.move_xy = Some(move_xy);
            out.trigger_dash = ctx.dash_ready
                && (ctx.attacker_is_behind || ctx.recent_burst_dmg >= 900.0 || ctx.self_hp_ratio < 0.42);

            out.desired_yaw = Some(dy.atan2(dx).to_degrees());
            out.max_turn_deg_per_sec = 265.0; // 平滑高速转身，不做 1 帧自瞄
            out.active = true;
            return out;
        }
    }

    // 3. 无视野目标时：听声防偷背（抓钩/喷气/拔电池）& 提前架住重步/冲刺通道口
    let preaim = audio.query_preaim(ctx.now, ctx.self_pos, ctx.has_visual_target);
    if preaim.active {
        out.active = true;
        out.desired_yaw = Some(preaim.target_yaw);
        out.max_turn_deg_per_sec = if preaim.high_alert { 240.0 } else { 185.0 };

        if matches!(
            preaim.cue_kind,
            Some(SoundKind::PilotGrapple | SoundKind::RodeoOrBatteryPull | SoundKind::PilotJumpJet)
        ) {
            out.pre_melee_check_rear = true;
            if ctx.is_rodeod && ctx.smoke_ready {
                out.trigger_smoke_if_rodeod = true;
            }
        }
    }

    out
}
