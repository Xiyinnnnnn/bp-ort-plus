//! v4.22 (参考包 bp_ort_v4.9.3/gemini): 泰坦感知解耦 / LOS / 目标回退池 / 重火力压制
//! 与参考片段差异: 不吃 &str 吃 TitanClass; buttons 直接用引擎 Action 位; 状态存 BotData。
use shared::classes::TitanClass as TC;

#[derive(Clone, Copy, Debug)]
pub struct TitanOptics {
    pub half_hfov_deg: f32,
    pub half_vfov_deg: f32,
    pub acquire_delay_s: f32,
    pub max_turn_deg_per_sec: f32,
    pub fire_cone_deg: f32,
    pub ignore_blindspot_on_fire_dist: f32,
}

/// 参考包 v4.9.2: 泰坦专属感知 (与铁驭 55/42 + 0.30s 反应彻底解耦)
pub fn titan_optics(class: TC) -> TitanOptics {
    let heavy = matches!(class, TC::Legion | TC::Tone | TC::Monarch | TC::Ion);
    // v6.1 三档拟人预设 (参考包 sweaty_human_preset_v6.1; 默认 SweatyAce)
    // 反应延迟 / 转枪角速度 / 开火锥角缩放 直接吃预设 (Veteran 时接近旧值)
    let p = crate::bots::cmds::v60_apply::preset();
    let base_cone: f32 = if class == TC::Legion { 8.5 } else { 6.5 };
    let _ = heavy; // 旧 heavy 分支已被预设取代 (保留变量防误读)
    TitanOptics {
        half_hfov_deg: 80.0,
        half_vfov_deg: 55.0,
        acquire_delay_s: p.titan_acquire_delay_s,
        max_turn_deg_per_sec: p.titan_turn_deg_per_sec,
        fire_cone_deg: base_cone * p.titan_fire_cone_scale,
        ignore_blindspot_on_fire_dist: 900.0,
    }
}

/// 参考包 v4.9.3: 瞄准点抬高 (泰坦驾驶舱 / 铁驭胸口) — 防 trace 打到脚底判 LOS 失败
pub fn target_aim_height_offset(target_is_titan: bool) -> f32 {
    // v5.3 (参考包 titan_ray_and_aim_audit v5.2): 泰坦质心 120→95 (不再飘驾驶舱顶) / 铁驭 48→36 (胸口)
    crate::bots::cmds::titan_v52::target_center_pos([0.0; 3], target_is_titan, false)[2]
}

/// 参考包 v4.9.3: 泰坦射手 LOS 门槛 (大目标放宽; 铁驭仍走旧严判)
pub fn titan_los_threshold(target_is_titan: bool) -> f32 {
    if target_is_titan {
        0.88
    } else {
        0.95
    }
}

/// 参考包 v4.9.1: 泰坦目标回退池优先级
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitanTargetKind {
    RodeoPilotOnAlly,
    EnemyTitan,
    EnemyPilot,
    EnemyNpcHeavy,
    EnemyNpcLight,
}

fn titan_target_base(kind: TitanTargetKind) -> f32 {
    match kind {
        TitanTargetKind::RodeoPilotOnAlly => 160.0,
        TitanTargetKind::EnemyTitan => 140.0,
        TitanTargetKind::EnemyPilot => 125.0,
        TitanTargetKind::EnemyNpcHeavy => 85.0,
        TitanTargetKind::EnemyNpcLight => 55.0,
    }
}

pub fn titan_target_score(
    kind: TitanTargetKind,
    dist: f32,
    has_los: bool,
    is_attacking_me: bool,
) -> f32 {
    let los_bonus = if has_los { 35.0 } else { 0.0 };
    let atk_bonus = if is_attacking_me { 40.0 } else { 0.0 };
    let dist_pen = (dist / 120.0).min(55.0);
    titan_target_base(kind) + los_bonus + atk_bonus - dist_pen
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HeavySuppressState {
    pub last_los_t: f32,
    pub last_powershot_t: f32,
    pub last_gunshield_t: f32,
}
