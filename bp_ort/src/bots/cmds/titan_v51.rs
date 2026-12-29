//! v5.3 (参考包 `bp_ort_v5.1_v5.2_merged_2026-12-27`):
//!  - `titan_threat_aggro_v5.1.rs`: 威胁驱动 AggroTable (1.0s 黏性锁)
//!  - `legion_aim_and_no_standoff_v5.1.rs`: 军团开火锥角收紧 / 各机有效射程 / 反站桩绕后
//! 与参考片段差异:
//!  - `titan_class` 仍吃 `&str` (由 `titan_class_str(TC)` 提供), 便于与包内表逐行对照
//!  - 状态结构进 BotData (需 Debug + Default), 包内自造 `ACTION_*` 位值 → 用引擎 `Action` 位
//!  - `dmg_dealt_to_me_2s`: 引擎无逐敌伤害量化 API → 用 dmg: 提示的攻击者表近似 (最近攻击者 0.5 / 其他 0.3)
//!  - `enemy_core_active`: 无「敌已开核心」API → 恒 false
use shared::classes::TitanClass as TC;

/// 机体枚举 → 参考包里的字符串 id (包内全部按 &str 分派)
pub fn titan_class_str(c: TC) -> &'static str {
    match c {
        TC::Ion => "ion",
        TC::Northstar => "northstar",
        TC::Scorch => "scorch",
        TC::Ronin => "ronin",
        TC::Tone => "tone",
        TC::Legion => "legion",
        TC::Monarch => "monarch",
    }
}

// ===================== titan_threat_aggro_v5.1 =====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreatEntityKind {
    EnemyTitan,
    RodeoPilotOnAlly,
    EnemyPilot,
    EnemyReaperOrTurret,
    EnemyGruntOrSpectre,
    /// v7.14: 哨戒炮塔 (npc_turret_sentry / npc_turret_mega) — 静止高 DPS, 泰坦优先拆
    EnemySentryTurret,
}

#[derive(Clone, Copy, Debug)]
pub struct ThreatCandidate {
    pub idx: usize,
    pub kind: ThreatEntityKind,
    pub dist: f32,
    pub has_los: bool,
    pub dmg_dealt_to_me_2s: f32, // 过去 2s 对我造成的实际伤害 (按血量百分比 0.0~1.0 或绝对值缩放)
    pub enemy_core_active: bool,
    pub enemy_is_doomed: bool,
    pub enemy_is_brawler_close: bool, // 浪人/烈焰 < 580u 贴脸
}

#[derive(Debug)]
pub struct TitanAggroState {
    pub locked_idx: Option<usize>,
    pub lock_until: f32,
}

impl Default for TitanAggroState {
    fn default() -> Self {
        Self {
            locked_idx: None,
            lock_until: 0.0,
        }
    }
}

pub fn score_titan_threat(c: &ThreatCandidate, own_titan_class: &str) -> f32 {
    let base = match c.kind {
        ThreatEntityKind::EnemyTitan => 110.0,
        ThreatEntityKind::RodeoPilotOnAlly => 105.0,
        ThreatEntityKind::EnemyPilot => 78.0,
        ThreatEntityKind::EnemyReaperOrTurret => 48.0,
        ThreatEntityKind::EnemySentryTurret => 62.0, // v7.14: 哨戒炮塔≥泰坦一半(55), 泰坦要优先拆
        ThreatEntityKind::EnemyGruntOrSpectre => 18.0, // 小兵永远垫底
    };

    // 真实威胁加成
    let dmg_threat = (c.dmg_dealt_to_me_2s * 240.0).min(140.0);
    let core_bonus = if c.enemy_core_active { 65.0 } else { 0.0 };
    let brawler_bonus = if c.enemy_is_brawler_close { 55.0 } else { 0.0 };
    let los_bonus = if c.has_los { 30.0 } else { -20.0 };

    // 帝王见到黄条泰坦，额外拉满处决偷电池优先级
    let doomed_bonus = if c.enemy_is_doomed {
        if own_titan_class == "monarch" { 95.0 } else { 35.0 }
    } else {
        0.0
    };

    // 距离紧迫度（避免隔着半张图盯一个打不到的敌人）
    let dist_pen = (c.dist / 110.0).min(55.0);

    base + dmg_threat + core_bonus + brawler_bonus + los_bonus + doomed_bonus - dist_pen
}

/// 选出威胁最高的目标，并附带 1.0s 黏性锁（防止多敌围攻时来回切人抽搐）
pub fn pick_highest_threat_target(
    st: &mut TitanAggroState,
    now: f32,
    own_titan_class: &str,
    cands: &[ThreatCandidate],
) -> Option<ThreatCandidate> {
    pick_highest_threat_target_ex(st, now, own_titan_class, cands, None, 0.0)
}

/// 本工程 glue: 参考包原逻辑 + `focus_idx` (主 T 附近的敌人) 额外 `focus_bonus` 分 (集火主 T 目标)
pub fn pick_highest_threat_target_ex(
    st: &mut TitanAggroState,
    now: f32,
    own_titan_class: &str,
    cands: &[ThreatCandidate],
    focus_idx: Option<usize>,
    focus_bonus: f32,
) -> Option<ThreatCandidate> {
    pick_highest_threat_target_ex_v58(st, now, own_titan_class, cands, focus_idx, focus_bonus, None)
}

/// v5.8: 再加一层公开战报倾斜分 `v58 = Some((idx, bonus))` (制裁捞薯条 26 / 复仇 20 / 集火助攻 16)
/// 只调优先级: 即时威胁分 (dmg_threat 最高 140 / 贴脸 +55) 远大于 26 分, 不会隔墙盯仇人
pub fn pick_highest_threat_target_ex_v58(
    st: &mut TitanAggroState,
    now: f32,
    own_titan_class: &str,
    cands: &[ThreatCandidate],
    focus_idx: Option<usize>,
    focus_bonus: f32,
    v58: Option<(usize, f32)>,
) -> Option<ThreatCandidate> {
    pick_highest_threat_target_ex_v714(
        st,
        now,
        own_titan_class,
        cands,
        focus_idx,
        focus_bonus,
        v58,
        |_| 1.0,
    )
}

/// v7.14: 在 v58 倾斜上再叠「全局仇恨乘数」`aggro_mult(idx)` (KD 连杀王 1.25~1.9 / 刷分王 1.45)
/// 乘在基础威胁分上 → 连杀王的 110 分变成 209 分, 全队自然集火
pub fn pick_highest_threat_target_ex_v714(
    st: &mut TitanAggroState,
    now: f32,
    own_titan_class: &str,
    cands: &[ThreatCandidate],
    focus_idx: Option<usize>,
    focus_bonus: f32,
    v58: Option<(usize, f32)>,
    aggro_mult: impl Fn(usize) -> f32,
) -> Option<ThreatCandidate> {
    if cands.is_empty() {
        st.locked_idx = None;
        return None;
    }

    let score_of = |c: &ThreatCandidate| -> f32 {
        // v7.14: 全局仇恨乘数 (1.0 = 常人, 1.25~1.9 = 连杀王/刷分王)
        let mut base = score_titan_threat(c, own_titan_class) * aggro_mult(c.idx).clamp(1.0, 2.0);
        if Some(c.idx) == focus_idx && focus_bonus != 0.0 {
            base += focus_bonus;
        }
        if let Some((vi, vb)) = v58 {
            if c.idx == vi {
                base += vb;
            }
        }
        base
    };

    let mut best: Option<ThreatCandidate> = None;
    let mut best_score = -9999.0f32;
    let mut locked_score = -9999.0f32;
    let mut locked_cand: Option<ThreatCandidate> = None;

    for c in cands.iter().copied() {
        let s = score_of(&c);
        if Some(c.idx) == st.locked_idx {
            locked_score = s;
            locked_cand = Some(c);
        }
        if s > best_score {
            best_score = s;
            best = Some(c);
        }
    }

    // 只要旧目标仍存在且分数没被新威胁甩开 > 55 分，在 1.0s 内稳稳锁住它!
    if now < st.lock_until {
        if let Some(lc) = locked_cand {
            if best_score - locked_score < 55.0 {
                return Some(lc);
            }
        }
    }

    if let Some(b) = best {
        st.locked_idx = Some(b.idx);
        st.lock_until = now + 1.0;
    }
    best
}

// ===================== legion_aim_and_no_standoff_v5.1 =====================

#[derive(Clone, Copy, Debug)]
pub struct LegionAimTuning {
    pub fire_cone_deg: f32,
    pub track_kp: f32,
    pub use_long_range_mode: bool,
    pub want_power_shot: bool,
}

/// 1. 军团精准度修正: 收紧开火锥角 (4.2° 替代过松的 8.5°)，区分远/近模式
pub fn get_legion_aim_tuning(
    enemy_dist: f32,
    enemy_is_pilot: bool,
    power_shot_ready: bool,
) -> LegionAimTuning {
    let long_mode = enemy_dist > 950.0;
    let cone = if enemy_is_pilot {
        3.6 // 打铁驭必须更准，不再乱泼空气
    } else if long_mode {
        4.0
    } else {
        4.6
    };
    let kp = if enemy_is_pilot { 9.2 } else { 8.4 };
    let ps_range = if enemy_is_pilot { 680.0 } else { 620.0 };

    LegionAimTuning {
        fire_cone_deg: cone,
        track_kp: kp,
        use_long_range_mode: long_mode,
        want_power_shot: power_shot_ready && enemy_dist < ps_range,
    }
}

/// 2. 各机体有效交战射程上限: 超过此距离禁止隔空对射刮痧，强制逼近或绕后!
pub fn max_effective_fire_range(titan_class: &str) -> f32 {
    match titan_class {
        "ronin" => 680.0,
        "scorch" => 780.0,
        "northstar" => 2200.0,
        "legion" => 1550.0,
        _ => 1250.0, // ion / tone / monarch
    }
}

#[derive(Debug)]
pub struct AntiStaticState {
    pub anchor_pos: [f32; 3],
    pub anchor_t: f32,
    pub force_flank_until: f32,
    pub flank_side: f32,
}

impl Default for AntiStaticState {
    fn default() -> Self {
        Self {
            anchor_pos: [0.0; 3],
            anchor_t: 0.0,
            force_flank_until: 0.0,
            flank_side: 1.0,
        }
    }
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

#[derive(Clone, Copy, Debug)]
pub struct MobilityRuleOut {
    pub allow_primary_fire: bool,
    pub move_vec: Option<[f32; 3]>, // Some(...) 表示强接管移动去逼近/绕后，不再站桩
    pub want_dash: bool,
}

/// 3. 反站桩 + 反隔空对射统一裁决
pub fn step_no_standoff_and_anti_static(
    st: &mut AntiStaticState,
    now: f32,
    my_pos: [f32; 3],
    titan_class: &str,
    enemy_dist: f32,
    seed_u32: u32,
) -> MobilityRuleOut {
    // 规则 A: 超过有效射程 -> 禁止隔空刮痧，侧翼高速推进绕后切入!
    let max_range = max_effective_fire_range(titan_class);
    if enemy_dist > max_range {
        let side = if (seed_u32 & 1) == 0 { 1.0 } else { -1.0 };
        return MobilityRuleOut {
            allow_primary_fire: false,
            move_vec: Some([0.95, side * 0.45, 0.0]), // 斜插绕后逼近
            want_dash: enemy_dist > max_range + 300.0,
        };
    }

    // 规则 B: 位置位移看门狗（2.8s 内位移 < 140u -> 判定站桩，强制侧移绕后 1.6s）
    if st.anchor_t <= 0.0 {
        st.anchor_pos = my_pos;
        st.anchor_t = now;
    }
    if now < st.force_flank_until {
        return MobilityRuleOut {
            allow_primary_fire: true,
            move_vec: Some([0.60, st.flank_side * 0.90, 0.0]),
            want_dash: false,
        };
    }
    if now - st.anchor_t >= 2.8 {
        let moved = dist2(my_pos, st.anchor_pos);
        st.anchor_pos = my_pos;
        st.anchor_t = now;
        if moved < 140.0 {
            st.flank_side = if (seed_u32 & 1) == 0 { 1.0 } else { -1.0 };
            st.force_flank_until = now + 1.6;
            return MobilityRuleOut {
                allow_primary_fire: true,
                move_vec: Some([0.65, st.flank_side * 0.90, 0.0]),
                want_dash: true,
            };
        }
    }

    MobilityRuleOut {
        allow_primary_fire: true,
        move_vec: None,
        want_dash: false,
    }
}
