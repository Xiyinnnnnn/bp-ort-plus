// bp-ort v7.5 — 距离-精度曲线 + 狙击枪精度 + 真实破片雷空爆弹道 + 被狙复仇(持久仇恨)
//
// 真实数据来源 (2026-12-29 vpk 解包):
//   scripts/weapons/mp_weapon_frag_grenade.txt:
//     projectile_launch_speed=1100  projectile_launch_pitch_offset=8°
//     projectile_inherit_owner_velocity_scale=1.0  grenade_fuse_time=3.25  max_cook_time=3.25
//     toss_time=0.33  explosionradius=320  explosion_damage=200  bounce_frac_shallow=0.5
//   scripts/vscripts/weapons/_weapon_utility.nut: GetVelocityForDestOverTime  const GRAVITY = 750
//   → 旧代码用的是 V0=1150 / FUSE=3.5 / 无视 8° 偏置 / 无视自身速度继承 = 全错
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::{get_player_index, get_weaponx_name, lookup_ent, nudge_type};

use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};

/// 真值常量 (vpk 解包)
pub(super) const FRAG_V0: f32 = 1100.0;
pub(super) const FRAG_G: f32 = 750.0;
pub(super) const FRAG_FUSE: f32 = 3.25;
pub(super) const FRAG_PITCH_OFF_DEG: f32 = 8.0;
pub(super) const FRAG_TOSS_S: f32 = 0.33;
pub(super) const FRAG_INHERIT: f32 = 1.0;

pub(super) struct FragThrow {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub cook_s: f32,
    pub t_fly: f32,
}

fn wrap_yaw_v75(mut d: f32) -> f32 {
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

/// 空爆解: 让雷在引信到点时正好飞到 target (用脚本原式 GetVelocityForDestOverTime 反解)
/// 返回 (yaw, pitch, cook, 飞行时间); 自身速度按 projectile_inherit_owner_velocity_scale=1.0 计入
pub(super) fn solve_frag_airburst(
    eye: Vector3,
    tgt: Vector3,
    tvel: Vector3,
    own_v: Vector3,
    ceil_clear: f32,
) -> Option<FragThrow> {
    // v7.5b 移动目标提前量: 用上一轮飞行时间迭代 3 次 (仿真: 不迭代 200u/s 横移时误差 200~400u / 击杀 0%)
    let mut tl = 0.8_f32;
    let mut best: Option<FragThrow> = None;
    for _ in 0..4 {
        let lead = Vector3::new(tgt.x + tvel.x * tl, tgt.y + tvel.y * tl, tgt.z + tvel.z * tl * 0.5);
        match solve_frag_airburst_raw(eye, lead, own_v, ceil_clear) {
            Some(sol) => {
                tl = sol.t_fly;
                best = Some(sol);
            }
            None => break,
        }
    }
    best
}

fn solve_frag_airburst_raw(
    eye: Vector3,
    tgt: Vector3,
    own_v: Vector3,
    ceil_clear: f32,
) -> Option<FragThrow> {
    let (t_min, t_max) = (0.30_f32, FRAG_FUSE - 0.05);
    let n = 400;
    let mut roots: Vec<(f32, f32, f32, f32)> = Vec::new(); // (t, vx, vy, vz)
    let mut prev: Option<(f32, f32)> = None;
    for i in 0..=n {
        let t = t_min + (t_max - t_min) * i as f32 / n as f32;
        let vx = (tgt.x - eye.x) / t - own_v.x * FRAG_INHERIT;
        let vy = (tgt.y - eye.y) / t - own_v.y * FRAG_INHERIT;
        let vz = (tgt.z + 0.5 * FRAG_G * t * t - eye.z) / t - own_v.z * FRAG_INHERIT;
        let sp = (vx * vx + vy * vy + vz * vz).sqrt();
        let d = sp - FRAG_V0;
        if let Some((pt, pd)) = prev {
            if (pd > 0.0) != (d > 0.0) {
                let w = pd.abs() / (pd.abs() + d.abs() + 1e-9);
                let t0 = pt + (t - pt) * w;
                let vx = (tgt.x - eye.x) / t0 - own_v.x * FRAG_INHERIT;
                let vy = (tgt.y - eye.y) / t0 - own_v.y * FRAG_INHERIT;
                let vz = (tgt.z + 0.5 * FRAG_G * t0 * t0 - eye.z) / t0 - own_v.z * FRAG_INHERIT;
                roots.push((t0, vx, vy, vz));
            }
        }
        prev = Some((t, d));
    }
    if roots.is_empty() {
        return None;
    }
    // 政策: 优先「小 cook 高弧」(丢完就走), 顶点超天花板就退低弧; cook < 0.30 的根丢弃
    let mut pick: Option<(f32, f32, f32, f32)> = None;
    {
        let mut best_cook = f32::MAX;
        for r in roots.iter() {
            let cook = FRAG_FUSE - r.0 - FRAG_TOSS_S;
            if cook < 0.30 || cook > 2.60 {
                continue;
            }
            let apex = if r.3 > 0.0 {
                r.3 * r.3 / (2.0 * FRAG_G)
            } else {
                0.0
            };
            if apex > ceil_clear {
                continue; // 高弧会顶到天花板 → 跳过
            }
            if cook < best_cook {
                best_cook = cook;
                pick = Some(*r);
            }
        }
    }
    if pick.is_none() {
        // 高弧被天花板挡: 退而用低弧 (cook 大, 但至少能空爆)
        let mut best_t = -1.0_f32;
        for r in roots.iter() {
            let cook = FRAG_FUSE - r.0 - FRAG_TOSS_S;
            if cook >= 0.30 && r.0 > best_t {
                best_t = r.0;
                pick = Some(*r);
            }
        }
        // 上面挑的是 t 最大 = cook 最小
    }
    let (t, vx, vy, vz) = pick?;
    let yaw = vy.atan2(vx).to_degrees();
    let hor = (vx * vx + vy * vy).sqrt().max(1.0);
    let elev = vz.atan2(hor).to_degrees();
    // 引擎在抛射仰角上加 8° → 准星要比目标方向低 8° (Source 正 pitch = 向下)
    let pitch = -(elev - FRAG_PITCH_OFF_DEG);
    Some(FragThrow {
        yaw_deg: yaw,
        pitch_deg: pitch.clamp(-70.0, 55.0),
        cook_s: (FRAG_FUSE - t - FRAG_TOSS_S).clamp(0.30, 2.60),
        t_fly: t,
    })
}

/// 距离-精度曲线 (cone 缩放, 噪声 amp 缩放)
/// 近战越近越准; 狙击/DMR 整体更准且越远越准 (但仍吃 aim_mood 的马枪窗)
pub(super) fn accuracy_scale(wc: u8, dist: f32) -> (f32, f32) {
    if wc == 1 {
        if dist < 400.0 {
            (0.86, 0.90)
        } else if dist < 1000.0 {
            (0.62, 0.70)
        } else if dist < 1800.0 {
            (0.50, 0.55)
        } else {
            (0.42, 0.45)
        }
    } else if dist < 300.0 {
        (0.70, 0.78)
    } else if dist < 700.0 {
        (0.88, 0.90)
    } else if dist < 1300.0 {
        (1.08, 1.08)
    } else {
        (1.25, 1.20)
    }
}

fn weapon_name_of(handle: i32, helper: &CUserCmdHelper<'_>) -> String {
    lookup_ent(handle, helper.sv_funcs)
        .and_then(|ent| get_weaponx_name(ent, helper.sv_funcs))
        .unwrap_or_default()
        .to_string()
}

fn is_sniper_name(name: &str) -> bool {
    matches!(
        name,
        "mp_weapon_sniper" | "mp_weapon_dmr" | "mp_weapon_doubletake"
    )
}

/// 被狙复仇 (持久仇恨): 被狙击手打到但没死 → 记仇 → 贴到投掷距离 → 空爆破片雷炸他
/// 复活不丢仇恨 (BotData 只在新局 reset_on_new_game 清)
pub(super) fn sniper_grudge_tick(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
) -> bool {
    if unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) } {
        return false;
    }
    let now = helper.globals.curTime;
    let my_idx = get_player_index(player);
    let mut vv = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut vv) };

    // 1. 记仇: 打我的人手里是狙击枪 → 60s 仇恨
    {
        let hints = super::basic_combat::script_aggro_hints(now);
        let mut att: Option<usize> = None;
        for (hk, hidx, hval) in hints.tokens.iter() {
            if *hk == 5 && *hidx == my_idx && *hval >= 0 {
                att = Some(*hval as usize);
            }
        }
        if let Some(a) = att {
            if a as u32 != local_data.v75_grudge_idx || now >= local_data.v75_grudge_until {
                if let Some(pa) = unsafe {
                    (helper.sv_funcs.get_player_by_index)(a as i32 + 1).as_mut()
                } {
                    if pa.m_iTeamNum != player.m_iTeamNum && pa.m_iHealth > 0 {
                        let wname = weapon_name_of(pa.m_inventory.activeWeapon, helper);
                        if is_sniper_name(&wname) {
                            let mut av = Vector3::ZERO;
                            let ap = unsafe { *pa.get_origin(&mut av) };
                            local_data.v75_grudge_idx = a as u32;
                            local_data.v75_grudge_pos = ap;
                            local_data.v75_grudge_until = now + 60.0;
                            if now >= local_data.v75_log_next {
                                local_data.v75_log_next = now + 1.0;
                                log::info!(
                                    "TF2BOT v7.5 sniper_grudge: att={} w={} dist={:.0} hp={}",
                                    a,
                                    wname,
                                    distance3(origin, ap),
                                    player.m_iHealth
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. 执行
    if now >= local_data.v75_grudge_until {
        return false;
    }
    let gp = local_data.v75_grudge_pos;
    let dist = distance3(origin, gp);
    if dist < 60.0 {
        local_data.v75_grudge_until = 0.0; // 目标没了/重合 → 结案
        return false;
    }
    let mut dvv = Vector3::ZERO;
    let own_v = get_velocity_vector(helper, player, &mut dvv);
    let want_yaw = (gp.y - origin.y).atan2(gp.x - origin.x).to_degrees();

    // 2a. 远 → 贴过去 (冲刺; 视线朝目标方向)
    if dist > 760.0 {
        let cur = cmd.world_view_angles.y;
        let d = wrap_yaw_v75(want_yaw - cur).clamp(-9.0, 9.0); // ~540°/s 上限? 实测一帧 9° 太大 → 取 5
        let d = d.clamp(-5.0, 5.0);
        cmd.world_view_angles.y = cur + d;
        cmd.world_view_angles.x = (cmd.world_view_angles.x * 0.8).clamp(-25.0, 25.0);
        let yr = cmd.world_view_angles.y.to_radians();
        cmd.move_.x = 1.0;
        cmd.move_.y = 0.0;
        cmd.buttons |= Action::Forward as u32 | Action::Speed as u32;
        cmd.buttons &= !(Action::Back as u32 | Action::Walk as u32);
        let _ = yr;
        return true;
    }

    // 2b. 在投掷距离内 → 空爆雷
    if now >= local_data.v75_throw_next && dist <= 1500.0 && dist >= 240.0 {
        // 手套位是不是破片雷
        let oname = weapon_name_of(player.m_inventory.offhandWeapons[0], helper);
        if oname == "mp_weapon_frag_grenade" {
            let eye = origin + Vector3::new(0.0, 0.0, 64.0);
            // 头顶净空 (高弧判断)
            let up = eye + Vector3::new(0.0, 0.0, 620.0);
            let (cf, _) = view_rate(helper, eye, up, player, false);
            let ceil_clear = cf * 620.0;
            // 爆点: 目标胸口上方 40u (空爆)
            let tgt = gp + Vector3::new(0.0, 0.0, 40.0);
            if let Some(sol) = solve_frag_airburst(eye, tgt, Vector3::ZERO, own_v, ceil_clear) {
                let aim = Vector3::new(sol.pitch_deg, sol.yaw_deg, 0.0);
                cmd.world_view_angles = aim;
                cmd.camera_angles = aim;
                cmd.buttons |= Action::OffHand0 as u32;
                local_data.grenade_aim = aim;
                local_data.grenade_hold_until = now + sol.cook_s;
                local_data.ordnance_next = now + sol.cook_s + FRAG_TOSS_S + 1.2;
                local_data.v75_throw_next = now + 3.6;
                local_data.v75_grudge_until = now + 6.0; // 这一颗炸完再看要不要补
                log::info!(
                    "TF2BOT v7.5 grudge_frag: dist={:.0} dz={:.0} t={:.2} cook={:.2} pitch={:.1} yaw={:.1}",
                    dist,
                    gp.z - origin.z,
                    sol.t_fly,
                    sol.cook_s,
                    sol.pitch_deg,
                    sol.yaw_deg
                );
                return true;
            }
        }
        local_data.v75_throw_next = now + 0.6;
    }
    false
}
