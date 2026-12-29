// bp-ort v5.8 — 全局仇恨评分（威胁优先 + 制裁 + 复仇 + 助攻集火）& 换线学习器

use super::killfeed_v58::{EntityId, KillfeedTracker, LaneId};

#[derive(Debug, Clone, Copy)]
pub struct CandidateTarget {
    pub id: EntityId,
    pub is_titan: bool,
    pub is_pilot: bool,
    pub is_grunt: bool,
    pub dist: f32,
    pub has_los: bool,
    /// 该敌人此刻是否正在对我造成伤害/准星指着我
    pub actively_attacking_me: bool,
    /// 距离 <= 950u 内是否有友军正在交战该目标（用于合作/助攻集火）
    pub ally_engaging_target: bool,
    /// 敌人当前血量比例（0.0..=1.0），残血收割加分
    pub hp_ratio: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct AggroDecision {
    pub target_id: EntityId,
    pub score: f32,
    pub is_bounty_hunt: bool,
    pub is_revenge: bool,
    pub is_coop_assist: bool,
}

/// 选择综合优先级最高的目标：
/// - 生存第一（贴脸打我的高威胁永远压过远处复仇）
/// - 对可见且危险的“捞薯条/制裁对象”与“复仇对象”给明显倾斜
/// - 对队友正在集火的目标给助攻加分，形成真正的 2v1 合作
pub fn pick_best_aggro_target(
    now: f32,
    bot_id: EntityId,
    bot_is_titan: bool,
    tracker: &KillfeedTracker,
    candidates: &[CandidateTarget],
) -> Option<AggroDecision> {
    let bounty = tracker.current_bounty_target().map(|(id, _)| id);
    let revenge = tracker.revenge_target_for(bot_id, now);

    let mut best: Option<AggroDecision> = None;

    for c in candidates {
        // 基础即时威胁分
        let mut score = if c.is_titan {
            if bot_is_titan { 55.0 } else { 42.0 }
        } else if c.is_pilot {
            if bot_is_titan { 46.0 } else { 52.0 }
        } else {
            // 小兵基础权重极低：绝不能抢走铁驭/泰坦仇恨
            8.0
        };

        // 距离衰减（近身优先）
        let dist_bonus = (1.0 - (c.dist / 2200.0).clamp(0.0, 1.0)) * 32.0;
        score += dist_bonus;

        // 可见性与直接受击（防止隔墙盯仇人忽略眼前杀手）
        if c.has_los {
            score += 24.0;
        } else {
            score -= 22.0;
        }
        if c.actively_attacking_me {
            score += 48.0;
        }

        // 残血收割加成（合作收人头/不放跑残血泰坦）
        if !c.is_grunt && c.hp_ratio < 0.35 {
            score += 18.0;
        }

        // 1. 制裁“捞薯条/连杀王”
        // v7.14: 放开小兵 (消耗战刷分王也吃 bounty 倾斜)
        let is_bounty_hunt = bounty == Some(c.id);
        if is_bounty_hunt {
            score += 26.0;
        }

        // 2. 个人复仇加成
        let is_revenge = revenge == Some(c.id);
        if is_revenge {
            score += 20.0;
        }

        // 3. 合作 / 助攻集火（队友正在打的同一个高威胁目标）
        let is_coop_assist = !c.is_grunt && c.ally_engaging_target;
        if is_coop_assist {
            score += 16.0;
        }

        if best.map_or(true, |b| score > b.score) {
            best = Some(AggroDecision {
                target_id: c.id,
                score,
                is_bounty_hunt,
                is_revenge,
                is_coop_assist,
            });
        }
    }

    best
}

/// 学习切换进攻路线：
/// 若当前路线最近阵亡热度太高（比如被狙击/捞薯条王架死），主动切换到热度最低的侧翼/替代路线
pub fn choose_adaptive_attack_lane(
    bot_id: EntityId,
    current_lane: LaneId,
    tracker: &KillfeedTracker,
    bounty_last_lane: Option<LaneId>,
    wants_to_flank_bounty: bool,
) -> LaneId {
    let lanes = [LaneId::Left, LaneId::Mid, LaneId::Right, LaneId::Flank];

    // 当前路线还没怎么吃亏，继续稳推避免无意义反复横跳
    let cur_risk = tracker.lane_risk(bot_id, current_lane);
    if cur_risk < 1.65 && !wants_to_flank_bounty {
        return current_lane;
    }

    // 挑选综合风险最低的路线；若想绕后制裁捞薯条王，避开他正面架枪的那条线，偏好 Flank
    let mut best_lane = current_lane;
    let mut best_cost = f32::MAX;

    for &lane in &lanes {
        let mut cost = tracker.lane_risk(bot_id, lane);
        if lane == current_lane {
            cost += 0.35; // 轻度防黏着，促使真正换线
        }
        if wants_to_flank_bounty && bounty_last_lane == Some(lane) {
            cost += 1.5; // 不正面撞进连杀王刚刷屏的死门
        }
        if wants_to_flank_bounty && lane == LaneId::Flank {
            cost -= 0.75;
        }
        if cost < best_cost {
            best_cost = cost;
            best_lane = lane;
        }
    }

    best_lane
}
