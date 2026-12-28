// bp-ort v6.1 — 三档拟人强度参数预设（Casual / Veteran / SweatyAce）
// 设计原则：只调人类极限内的反应、跟枪、锥角、闪避频率与残血追击激进率，绝不加透视或 1 帧瞬移锁头。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BotDifficultyTier {
    Casual,
    Veteran,
    SweatyAce,
}

#[derive(Debug, Clone, Copy)]
pub struct BotTuningPreset {
    // 铁驭索敌与听声反应
    pub pilot_acquire_delay_min_s: f32,
    pub pilot_acquire_delay_max_s: f32,
    pub pilot_audio_delay_scale: f32,
    pub pilot_audio_yaw_jitter_scale: f32,

    // 铁驭瞄准与受击甩枪
    pub pilot_track_deg_per_sec: f32,
    pub pilot_flick_deg_per_sec: f32,
    pub pilot_hit_react_delay_min_s: f32,
    pub pilot_hit_react_delay_max_s: f32,
    /// 对现有武器开火锥角的缩放（越小越准，1.0 = 原版）
    pub pilot_fire_cone_scale: f32,
    /// 空中/墙跑移动射击时的散布惩罚缩放
    pub pilot_air_spread_penalty_scale: f32,

    // 铁驭闪避与残血追击
    pub pilot_strafe_switch_interval_s: f32,
    pub pilot_evade_jump_prob: f32,
    /// 打残对面后（hp < 40%）果断压上补枪的概率
    pub finish_low_hp_commit_prob: f32,

    // 泰坦强度
    pub titan_acquire_delay_s: f32,
    pub titan_turn_deg_per_sec: f32,
    pub titan_fire_cone_scale: f32,
    pub titan_defensive_react_dmg: f32, // 累计多少伤害就果断开盾/剑挡
}

impl BotDifficultyTier {
    pub const fn preset(self) -> BotTuningPreset {
        match self {
            BotDifficultyTier::Casual => BotTuningPreset {
                pilot_acquire_delay_min_s: 0.24,
                pilot_acquire_delay_max_s: 0.36,
                pilot_audio_delay_scale: 1.15,
                pilot_audio_yaw_jitter_scale: 1.25,
                pilot_track_deg_per_sec: 235.0,
                pilot_flick_deg_per_sec: 340.0,
                pilot_hit_react_delay_min_s: 0.14,
                pilot_hit_react_delay_max_s: 0.22,
                pilot_fire_cone_scale: 1.18,
                pilot_air_spread_penalty_scale: 1.15,
                pilot_strafe_switch_interval_s: 0.58,
                pilot_evade_jump_prob: 0.40,
                finish_low_hp_commit_prob: 0.35,
                titan_acquire_delay_s: 0.16,
                titan_turn_deg_per_sec: 225.0,
                titan_fire_cone_scale: 1.12,
                titan_defensive_react_dmg: 1100.0,
            },
            BotDifficultyTier::Veteran => BotTuningPreset {
                pilot_acquire_delay_min_s: 0.14,
                pilot_acquire_delay_max_s: 0.21,
                pilot_audio_delay_scale: 0.88,
                pilot_audio_yaw_jitter_scale: 0.80,
                pilot_track_deg_per_sec: 310.0,
                pilot_flick_deg_per_sec: 445.0,
                pilot_hit_react_delay_min_s: 0.09,
                pilot_hit_react_delay_max_s: 0.14,
                pilot_fire_cone_scale: 0.85,
                pilot_air_spread_penalty_scale: 0.82,
                pilot_strafe_switch_interval_s: 0.42,
                pilot_evade_jump_prob: 0.62,
                finish_low_hp_commit_prob: 0.62,
                titan_acquire_delay_s: 0.11,
                titan_turn_deg_per_sec: 270.0,
                titan_fire_cone_scale: 0.90,
                titan_defensive_react_dmg: 850.0,
            },
            BotDifficultyTier::SweatyAce => BotTuningPreset {
                pilot_acquire_delay_min_s: 0.09,
                pilot_acquire_delay_max_s: 0.14,
                pilot_audio_delay_scale: 0.72,
                pilot_audio_yaw_jitter_scale: 0.60,
                pilot_track_deg_per_sec: 360.0,
                pilot_flick_deg_per_sec: 520.0,
                pilot_hit_react_delay_min_s: 0.06,
                pilot_hit_react_delay_max_s: 0.10,
                pilot_fire_cone_scale: 0.72,
                pilot_air_spread_penalty_scale: 0.68,
                pilot_strafe_switch_interval_s: 0.31,
                pilot_evade_jump_prob: 0.78,
                finish_low_hp_commit_prob: 0.82,
                titan_acquire_delay_s: 0.08,
                titan_turn_deg_per_sec: 310.0,
                titan_fire_cone_scale: 0.80,
                titan_defensive_react_dmg: 680.0,
            },
        }
    }
}
