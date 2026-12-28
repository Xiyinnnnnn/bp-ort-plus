// bp-ort v5.8.1 — 泰坦轻量化接入 v5.8 战报系统适配器
// 目标：不重写泰坦底层仇恨，只过滤掉“追远处铁驭丢战线”的误判，保留集火连杀泰坦/防排队送泰坦/复仇助攻。

// 本工程 glue (v5.8.1): 原包 `use crate::...` → 本仓落点 (模块体 0 改动)
use super::aggro_lane_v58::{
    choose_adaptive_attack_lane, pick_best_aggro_target, AggroDecision, CandidateTarget,
};
use super::killfeed_v58::{EntityId, KillfeedTracker, LaneId};

#[derive(Debug, Clone, Copy)]
pub struct TitanCandidateExtra {
    pub base: CandidateTarget,
    /// 该铁驭是否拿着反泰坦武器或正在骑乘/偷电池
    pub is_at_or_rodeo_pilot: bool,
}

/// 泰坦专用的战报仇恨选择器：
/// - 敌方泰坦：完整保留制裁/复仇/集火助攻加分
/// - 近距离 (<= 950u) 反泰坦/骑乘铁驭：完整保留
/// - 远处 (> 1100u) 普通铁驭：压低战报权重，防止泰坦追人丢掉正面战线
pub fn pick_titan_aggro_with_killfeed(
    now: f32,
    titan_id: EntityId,
    tracker: &KillfeedTracker,
    candidates: &[TitanCandidateExtra],
) -> Option<AggroDecision> {
    let mut filtered: Vec<CandidateTarget> = Vec::with_capacity(candidates.len());

    for item in candidates {
        let mut c = item.base;

        let is_distant_non_at_pilot =
            c.is_pilot && !item.is_at_or_rodeo_pilot && c.dist > 1100.0;

        if is_distant_non_at_pilot {
            // 若该目标没在打我，禁止它抢走正面泰坦的集火/战报仇恨
            if !c.actively_attacking_me {
                c.ally_engaging_target = false;
                c.has_los = false;
            }
        }

        // 泰坦在面对高威胁骑乘/反泰坦铁驭时，视同高优先级近战威胁
        if c.is_pilot && item.is_at_or_rodeo_pilot && c.dist <= 950.0 {
            c.hp_ratio = c.hp_ratio.min(0.30); // 借用残血收割倾斜，鼓励果断清掉偷电池威胁
        }

        filtered.push(c);
    }

    pick_best_aggro_target(now, titan_id, true, tracker, &filtered)
}

/// 泰坦落地 / 转点时的防送肉换线：
/// 如果当前路线友军泰坦连死，直接切换侧翼或更低风险的推进路线
pub fn pick_titan_safe_lane(
    titan_id: EntityId,
    current_lane: LaneId,
    tracker: &KillfeedTracker,
) -> LaneId {
    let bounty_last_lane = tracker
        .current_bounty_target()
        .and_then(|(id, _)| tracker.enemies.get(&id))
        .and_then(|rep| rep.last_seen_lane);

    // 只有当前路线风险较高时才尝试绕开连杀王所在的主路
    let risk = tracker.lane_risk(titan_id, current_lane);
    let wants_flank = risk >= 1.9;

    choose_adaptive_attack_lane(titan_id, current_lane, tracker, bounty_last_lane, wants_flank)
}
