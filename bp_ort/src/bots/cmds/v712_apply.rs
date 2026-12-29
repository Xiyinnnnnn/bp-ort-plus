// bp-ort v7.12 — 真值打点 (解包游戏 MDL 拿到的真实命中盒, 不再拍脑袋)
//
// 游戏文件实测 (解包 vpk → models/humans/pilots/pilot_*.mdl, studiohdr + hitbox set):
//   5 个 pilot 模型 (geist/ged/stalker/roog/jester) 命中盒完全一致:
//     全身   -0.89 .. 71.70   (高 72.6u, origin 在脚底)
//     头 grp1 60.34 .. 71.70  (中心 66.02)   ← 头在 60~71.7 !!
//     颈 grp2 50.40 .. 62.27  (中心 56.33)   ← v7.7 那个"头 56u" 其实打在脖子上
//     胸 grp3 39.37 .. 50.51  (中心 44.94)   ← v7.7 那个"胸 36u" 其实打在腹部以下
//     eyeposition(header) = (0,0,64)
//   引擎给玩家的 origin 在眼高(64)附近: 所以对 origin 的正确偏移是
//     头 +2.0 / 胸 -19.0 / 散弹(全身中心) -28.5
//   v7.7~v7.11 一直用 +36/+56 → 实际比头还高 30~50u → 全部枪线从头顶飞过 (主人实测)
//
// 现在: 每 0.5s 对当前目标打 trace 现场量命中盒 (盒顶/盒底/头部 hit_group 区间), 按实测算打点;
//       trace 失败才退回上面的静态真值常数。
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::prelude::*;
use rrplug::bindings::class_types::cbaseentity::CBaseEntity;
use shared::bindings::{CGameTrace, Contents, TraceCollisionGroup};
use shared::utils::trace_ray;

const MASK_SHOT: u32 = 1178615859;

/// 静态真值 (相对目标 origin, 单位 u; origin 在眼高 64 附近)
pub(super) const HEAD_Z: f32 = 2.0;    // 头盒中心 (60.34..71.70 相对 origin)
pub(super) const CHEST_Z: f32 = -19.0; // 胸盒中心 (39.37..50.51)
pub(super) const BODY_Z: f32 = -28.5;  // 全身中心 (散弹打这里)

/// 实测命中盒 (世界坐标 z)
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct BoxM {
    pub top: f32,
    pub bot: f32,
    pub head_top: f32,
    pub head_bot: f32,
    pub grp_top: i32,
    pub grp_body: i32,
    pub ok: bool,
}

impl BoxM {
    pub fn h(&self) -> f32 {
        self.top - self.bot
    }
    pub fn head_center(&self) -> f32 {
        (self.head_top + self.head_bot) * 0.5
    }
}

fn probe(
    helper: &crate::bots::cmds_helper::CUserCmdHelper,
    start: Vector3,
    end: Vector3,
) -> CGameTrace {
    trace_ray(
        start,
        end,
        None,
        TraceCollisionGroup::BlockWeapons,
        Contents::from_bits_truncate(MASK_SHOT),
        helper.sv_funcs,
        helper.engine_funcs,
    )
}

/// 从 (x,y,z) 垂直向下一条射线, 返回命中该实体的 (命中 z, hit_group)
fn probe_down(
    helper: &crate::bots::cmds_helper::CUserCmdHelper,
    x: f32,
    y: f32,
    z_from: f32,
    z_to: f32,
    tgt: *const CBaseEntity,
) -> Option<(f32, i32)> {
    let tr = probe(helper, Vector3::new(x, y, z_from), Vector3::new(x, y, z_to));
    if tr.hit_ent == tgt && tr.fraction > 0.0 && tr.fraction < 1.0 {
        Some((tr.end_pos.z, tr.hit_group))
    } else {
        None
    }
}

/// 量当前目标的命中盒: 顶 (向下打) / 底 (向上打) / 头部 hit_group 的 z 区间 (扫描+二分)
pub(super) fn measure(
    helper: &crate::bots::cmds_helper::CUserCmdHelper,
    tp: Vector3,
    tgt: *const CBaseEntity,
) -> BoxM {
    let mut out = BoxM::default();
    // 1) 盒顶: 从 origin+200 往下打
    // v7.12: origin 在眼高 → 命中盒在 origin 下方 ~64u, 探测范围放到 ±220
    let Some((top, grp_top)) = probe_down(helper, tp.x, tp.y, tp.z + 220.0, tp.z - 220.0, tgt) else {
        return out;
    };
    // 2) 盒底: 从 origin-60 往上打
    let bot = {
        let tr = probe(helper, Vector3::new(tp.x, tp.y, tp.z - 220.0), Vector3::new(tp.x, tp.y, top + 40.0));
        if tr.hit_ent == tgt && !tr.start_solid && tr.fraction > 0.0 && tr.fraction < 1.0 {
            tr.end_pos.z
        } else {
            tp.z
        }
    };
    if top - bot < 12.0 || top - bot > 200.0 {
        return out;
    }
    // 3) 头部 hit_group 的 z 区间: 从盒顶往下找 group 变化点 (先粗扫 8 档, 再二分 4 次)
    let h = top - bot;
    let mut head_bot = top;
    let mut prev = top;
    let mut found_body = false;
    let mut grp_body = grp_top;
    for i in 1 ..= 8 {
        let z = top - h * (i as f32) / 8.0;
        if let Some((_, g)) = probe_down(helper, tp.x, tp.y, z, bot - 20.0, tgt) {
            if g != grp_top {
                grp_body = g;
                found_body = true;
                // 在 [z, prev] 之间二分找边界
                let (mut lo, mut hi) = (z, prev);
                for _ in 0 .. 4 {
                    let mid = (lo + hi) * 0.5;
                    let g_mid = probe_down(helper, tp.x, tp.y, mid, bot - 20.0, tgt)
                        .map(|(_, gg)| gg)
                        .unwrap_or(grp_top);
                    if g_mid == grp_top {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                head_bot = (lo + hi) * 0.5;
                break;
            }
            prev = z;
        }
    }
    if !found_body {
        // 全盒同 group (没有独立头部盒) → 头区按盒高 88%~100% 算
        head_bot = top - (h * 0.12).max(4.0);
        grp_body = grp_top;
    }
    out = BoxM {
        top,
        bot,
        head_top: top,
        head_bot: head_bot.clamp(bot, top),
        grp_top,
        grp_body,
        ok: true,
    };
    out
}

/// 打点绝对 z:
///   散弹 → 实测盒 47% (胸腹, 弹丸环中心)
///   mood 要头 (head_u >= 45) → 实测头部 hit_group 盒中心
///   其余 → 实测盒 62% (胸), 且不越过头部下沿
/// 没有实测 (trace 失败) → 退回老的相对值, 但那是兜底不是默认
pub(super) fn aim_z(b: Option<&BoxM>, origin_z: f32, scatter: bool, mood_head_u: f32) -> f32 {
    match b {
        Some(b) if b.ok && b.h() > 12.0 => {
            let h = b.h();
            if scatter {
                b.bot + h * 0.47
            } else if mood_head_u >= 45.0 {
                b.head_center().clamp(b.bot, b.top)
            } else {
                (b.bot + h * 0.62).min(b.head_bot - 1.0).max(b.bot + 1.0)
            }
        }
        // 没有 trace 实测 → 用解包拿到静态真值 (相对 origin)
        _ => origin_z + if scatter {
            BODY_Z
        } else if mood_head_u >= 45.0 {
            HEAD_Z
        } else {
            CHEST_Z
        },
    }
}

/// 散弹有效射程门: 解包武器表 EVA-8/mastiff 伤害在 ~500u 外衰减到几乎 0,
/// 日志实测散弹还在 1855/2043/2203/2217u 对着人扣扳机 → 620u 外只接近不开火
pub(super) const SCATTER_MAX_RANGE: f32 = 620.0;
pub(super) fn fire_allowed(scatter: bool, dist: f32) -> bool {
    !(scatter && dist > SCATTER_MAX_RANGE)
}

/// 量盒节流: 0.5s 或换目标就重新量
pub(super) const MEASURE_EVERY_S: f32 = 0.5;
