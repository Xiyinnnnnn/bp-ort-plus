// bp-ort v7.7 — 准度上调两档 + 往胸口/头打 + 受击临时爆发
//
// 主人 12-29 反馈: ①准度还不够压力, 提两档 ②尽量往胸口和头打 ③被真人打的时候开火与准度临时提升
//
// 口径 (铁驭; 泰坦瞄准不动):
//   常驻: 噪声 ×0.62 / 开火锥角 ×0.72 / 跟枪增益 ×1.18 / 索敌-受击反应 ×0.80
//   打点: 默认胸口 +36u；头 +56u；头窗占比 48%（20% 稳定头 + 28% 略抖头），马枪窗 26%→10%
//   受击爆发 (被打后 1.4s): 噪声 ×0.50 / 跟枪 ×1.15 / 反应 ×0.55 / 开火锥角 ×1.35 (更快扣扳机)
//                           / 强制满速节拍 / 打点整段锁头 56u
#![deny(clippy::unwrap_used, clippy::expect_used)]
use crate::bots::BotData;

use super::v73_apply::AimMood;

// ---------------- 常驻准度系数 (两档) ----------------
pub(super) fn noise_mult() -> f32 {
    0.62
}
pub(super) fn cone_mult() -> f32 {
    0.72
}
pub(super) fn track_mult() -> f32 {
    1.18
}
pub(super) fn react_mult() -> f32 {
    0.80
}

// ---------------- 受击临时爆发 ----------------
pub(super) fn hit_noise_mult() -> f32 {
    0.50
}
pub(super) fn hit_cone_mult() -> f32 {
    1.35 // 反方向: 开火更积极 (更早扣扳机)
}
pub(super) fn hit_track_mult() -> f32 {
    1.15
}
pub(super) fn hit_react_mult() -> f32 {
    0.55
}
pub(super) fn hit_boost_s() -> f32 {
    1.4
}

fn rand01(now: f32, salt: u32) -> f32 {
    let x = (now * 137.31 + salt as f32 * 9.77).sin() * 43758.5453;
    x - x.floor()
}

/// 受击爆发是否生效 (铁驭): 被打后 hit_boost_s 内
pub(super) fn hit_boost_active(local_data: &BotData, now: f32) -> bool {
    now < local_data.v77_boost_until
}

/// 瞄准情绪/打点窗 (v7.7 版): 默认胸口 36u, 头 56u
///  - 受击爆发: 全程锁头 + 噪声 ×0.50
///  - 普通窗: 10% 马枪 (1.9 / 1.35), 20% 稳头 (0.50 / 0.78 / 56u), 28% 略抖头 (0.80 / 0.90 / 56u), 其余胸口 36u
pub(super) fn aim_mood_v77(now: f32, seed: u32, hit_boost: bool) -> AimMood {
    if hit_boost {
        return AimMood { amp_scale: 0.50, cone_scale: 1.0, head_u: 56.0 };
    }
    let block = (now / 0.9).floor();
    if now / 0.9 - block > 0.5 {
        return AimMood { amp_scale: 1.0, cone_scale: 1.0, head_u: 36.0 };
    }
    let r = rand01(block, seed);
    if r < 0.10 {
        AimMood { amp_scale: 1.90, cone_scale: 1.35, head_u: 36.0 }
    } else if r < 0.30 {
        AimMood { amp_scale: 0.50, cone_scale: 0.78, head_u: 56.0 }
    } else if r > 0.72 {
        AimMood { amp_scale: 0.80, cone_scale: 0.90, head_u: 56.0 }
    } else {
        AimMood { amp_scale: 1.0, cone_scale: 1.0, head_u: 36.0 }
    }
}
