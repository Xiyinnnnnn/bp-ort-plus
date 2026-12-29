// bp-ort v7.11 — 散弹枪线修正 + 预瞄增强 (预判/提前瞄胸头) + 去击杀回放挂感
//
// 主人实测反馈 (v7.10 装后):
//   ①散弹枪(EVA-8 / mastiff) 枪线往头顶马枪 —— 两把都是
//   ②击杀回放里的高速转头还像挂 → 要"增强预瞄"这个动作: 预判敌人, 提前瞄准胸口/头部
//
// 散弹马枪根因 (两条, 都只对散弹放大):
//   a) 打点: mood.head_u 给 36u/56u (胸/头), 但散弹弹丸是"环/横线"铺开
//      → 瞄头 = 弹丸环整体飞到头顶上空 → 打点一律压到胸腹 28u
//   b) 压枪截断: v7.3 punch_compensation 把补偿角 clamp 在 ±7°/±4°
//      散弹单发后坐最大 (mastiff 一枪 kick 明显) → 超过 clamp 的残余抬枪就留在枪线上 → 放宽到 ±14°/±8°
//   c) 垂直预判 (tv.z*lt*0.6) 对散弹没意义, 只会把瞄点再往上抬 → 散弹 ×0.25
//
// 预瞄增强 (扫掉"呆住→猛甩"的挂感):
//   - 水平预判时间整体 ×1.35 (散弹 ×1.15): 准星走在人前面, 提前压在胸/头
//   - 反应窗内不再"完全不动": 线性预热转头 0 → 14° (人先动眼再甩枪)
//   - 受击急转上限 420 → 330°/s (单帧钳位 380 → 300): 180° 回身 0.55s, 才是人转头
//   - 丢视野后 ≤3s 内: 用最后见过的敌人位置 + 速度前推当预瞄目标 (提前摆准星到胸/头)
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::prelude::*;

/// 散弹类 (EVA-8 / mastiff): classify_weapon 的第 4 类
pub(super) fn is_scatter(wc: u8) -> bool {
    wc == 4
}

/// 散弹打点高度 (u, 相对敌人 origin 脚底): 胸腹之间。mood 抬多高都夹在这
pub(super) const SCATTER_BODY_U: f32 = 28.0;

/// 打点高度: 散弹一律 ≤28u (胸口下沿), 其它照 mood (36/56)
pub(super) fn aim_height_u(mood_head_u: f32, scatter: bool) -> f32 {
    if scatter {
        mood_head_u.min(SCATTER_BODY_U)
    } else {
        mood_head_u
    }
}

/// 垂直预判缩放: 散弹 0.25 (抬 z = 飞过顶), 其他 0.60
pub(super) fn lead_z_scale(scatter: bool) -> f32 {
    if scatter { 0.25 } else { 0.60 }
}

/// 水平预判时间缩放: 预判敌人 → 准星提前压在胸口/头上
pub(super) fn lead_time_mult(scatter: bool) -> f32 {
    if scatter { 1.15 } else { 1.35 }
}

/// 反应窗内"预热转头"预算 (度): 0 → 14 线性 (reaction 用尽时正好 14°)
pub(super) const PRETURN_MAX_DEG: f32 = 14.0;
pub(super) fn preturn_budget(reaction: f32, elapsed: f32) -> f32 {
    PRETURN_MAX_DEG * (elapsed / reaction.max(0.001)).clamp(0.0, 1.0)
}

/// 受击急转上限 (度/秒): 420 → 330
pub(super) const REACT_MAX_W: f32 = 330.0;
/// 单帧角速度硬钳位 (度/秒): 380 → 300
pub(super) const REACT_MAX_STEP: f32 = 300.0;

/// 丢视野后 ≤3.0s: 用最后见过的位置 + 速度前推当预瞄点 (None = 没有记忆)
/// 位置存的是敌人 origin + 36u (胸口), 速度前推最多 0.55s
pub(super) const LAST_SEEN_TTL_S: f32 = 3.0;
pub(super) const LAST_SEEN_LEAD_MAX_S: f32 = 0.55;
pub(super) fn last_seen_preaim(
    pos: Vector3,
    vel: Vector3,
    t_last: f32,
    now: f32,
) -> Option<Vector3> {
    if t_last <= 0.0 {
        return None;
    }
    let age = now - t_last;
    if !(0.0 ..= LAST_SEEN_TTL_S).contains(&age) {
        return None;
    }
    let lead = age.clamp(0.0, LAST_SEEN_LEAD_MAX_S);
    Some(Vector3::new(
        pos.x + vel.x * lead,
        pos.y + vel.y * lead,
        pos.z,
    ))
}
