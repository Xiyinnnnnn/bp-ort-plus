// bp-ort v7.10 — 上压力 + 真人感 (不许开挂): 见人就扣扳机、贴脸黏枪、被打就回身打死你
//
// 反馈: ①近距 bot 打不准(真人近距离全中) ②开火要激进, 看到人就射 ③被打就该反打死我
//       —— 但"不要太开挂": 保留人类下限 (反应/转速/抖动/失误窗)
//
// 口径 (铁驭, 泰坦不动):
//   开火: 锥角 ×1.25(近) → 1.00(远); 新增 "见人就射" 角窗 18°(近) → 10°(远)
//         (只要人已在正面视野的角窗内就先扣扳机, 靠跟枪收口打中 → 人类泼水感)
//   跟枪: 增益 ×1.28(近) → 1.05(远) (贴脸黏枪; 只放大跟枪, 不动转速上限 → 不会瞬锁)
//   噪声: ×0.85(近) → 1.00(远) (微调, 保留散布)
//   人类下限: 索敌反应 ≥0.10s; 受击反应 0.06~0.12s; 近距马枪窗 amp 上限 1.15 (不许近距摆烂)
//   受击爆发 (1.8s): 噪声 ×0.65 / 跟枪 ×1.25 / 锥角 ×1.40 / 强制锁攻击者 (≤1500u, 仍走限速转向)
#![deny(clippy::unwrap_used, clippy::expect_used)]

fn t(dist: f32) -> f32 {
    ((dist - 250.0) / 950.0).clamp(0.0, 1.0)
}

/// 开火锥角缩放: 越近越敢扣扳机
pub(super) fn cone_boost(dist: f32) -> f32 {
    1.25 - 0.25 * t(dist)
}

/// "见人就射" 角窗 (°): 目标在正面视野内该角窗内即可先开火
/// v7.12 收窄: 日志显示 39% 的开火瞬间 off>12° (18° 窗口太宽 = 枪线明显偏) → 9°/6°
pub(super) fn snap_fire_deg(dist: f32) -> f32 {
    9.0 - 3.0 * t(dist)
}

/// 跟枪增益缩放: 贴脸黏枪
pub(super) fn track_stick(dist: f32) -> f32 {
    1.28 - 0.23 * t(dist)
}

/// 瞄准噪声缩放: 近距微收, 远距不动
pub(super) fn noise_scale(dist: f32) -> f32 {
    0.85 + 0.15 * t(dist)
}

/// 人类反应下限 (s): 索敌
pub(super) const REACT_FLOOR: f32 = 0.10;
/// 人类反应下限 (s): 受击回身
pub(super) const HIT_REACT_FLOOR: f32 = 0.06;

/// 近距马枪窗的 amp 上限 (不许近距摆烂, 远距照旧 2.5 封顶)
pub(super) fn mood_amp_cap(dist: f32) -> f32 {
    if dist <= 700.0 { 1.15 } else { 2.5 }
}

// ---------------- 受击爆发 (1.8s) ----------------
pub(super) const HIT_BOOST_S: f32 = 1.8;
pub(super) fn hit_noise_mult() -> f32 {
    0.65
}
pub(super) fn hit_cone_mult() -> f32 {
    1.40
}
pub(super) fn hit_track_mult() -> f32 {
    1.25
}
/// 被打后强制把目标锁成攻击者 (人类被打一定先回头找人)
pub(super) fn force_switch(dist: f32) -> bool {
    dist <= 1500.0
}
