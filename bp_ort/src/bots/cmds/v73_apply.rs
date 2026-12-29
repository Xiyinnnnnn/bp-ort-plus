// bp-ort v7.3 — 射速按武器上限 / 半自动点射节奏 / 预瞄区满火力 / 压枪 / 远距受击反应 / 三人扎堆不蹲
//
// 修的四件事 (主人 2026-12-29 实测反馈):
//   1. 射速: 原来 `frameCount/2%4 != 0` 只给 3/4 占空比 + `is_timedout(last_shot,0.8)` 目标一断视线就锁火 0.8s
//      → 连射武器 100% 按住 (引擎按武器上限出弹); 半自动按 1/武器射速 的节拍点射 (真"点", 不扣成连射)
//   2. 泼水 + 压枪: 读 CPlayer.m_currentFrameLocalPlayer.m_vecPunch{Base,Weapon}_Angle 反向抵消 (真实后坐力)
//      连射中收紧瞄准噪声 (边泼边往人身上压)
//   3. 反应: 铁驭索敌延迟 0.15~0.23 → 0.115~0.18 (预瞄到位 0.065); 被远距离打到 → 0.10~0.20s 后者转向攻击者 + 侧向机动
//   4. 预瞄区 (准星已对在 ±16° 且距离在武器有效射程内): 满射速 (半自动不抖)、锥角 ×0.80、噪声 ×0.55
//   5. 扎堆: 240u 内同队 >= 2 个 → 禁蹲 (清 Duck + 断蹲闩锁) + 横向散开
#![deny(clippy::unwrap_used, clippy::expect_used)]
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::{get_player_index, nudge_type};

use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};

/// 射速/初速表来源: tools/mvsim/src/main.rs 武器表 (项目内唯一真值) + TF2 武器口径
pub(super) const FM_AUTO: u8 = 0;
pub(super) const FM_SEMI: u8 = 1;
pub(super) const FM_CHARGE: u8 = 3;

/// (模式, 最大射速 发/s) —— 未知武器按 auto 10 兜底
pub(super) fn fire_spec(name: &str) -> (u8, f32) {
    match name {
        // ---- 全自动 ----
        "mp_weapon_r97" => (FM_AUTO, 18.0),
        "mp_weapon_car" => (FM_AUTO, 14.0),
        "mp_weapon_rspn101" | "mp_weapon_rspn101_og" => (FM_AUTO, 14.0),
        "mp_weapon_lstar" => (FM_AUTO, 12.0),
        "mp_weapon_pulse_lmg" => (FM_AUTO, 12.0),
        "mp_weapon_autopistol" => (FM_AUTO, 12.0),
        "mp_weapon_hemlok_smg" => (FM_AUTO, 11.0),
        "mp_weapon_alternator_smg" => (FM_AUTO, 10.0),
        "mp_weapon_vinson" => (FM_AUTO, 10.0),
        "mp_weapon_lmg" => (FM_AUTO, 9.0),
        "mp_weapon_smr" => (FM_AUTO, 9.0),
        "mp_weapon_esaw" => (FM_AUTO, 5.0),
        // ---- 半自动 (必须节拍点射) ----
        "mp_weapon_hemlok" => (FM_SEMI, 16.0),
        "mp_weapon_g2" => (FM_SEMI, 5.5),
        "mp_weapon_semipistol" => (FM_SEMI, 5.0),
        "mp_weapon_dmr" => (FM_SEMI, 3.0),
        "mp_weapon_wingman" => (FM_SEMI, 3.0),
        "mp_weapon_shotgun_pistol" => (FM_SEMI, 3.0),
        "mp_weapon_shotgun" => (FM_SEMI, 2.8),
        "mp_weapon_wingman_n" => (FM_SEMI, 2.0),
        "mp_weapon_doubletake" => (FM_SEMI, 2.0),
        "mp_weapon_sniper" => (FM_SEMI, 1.4),
        "mp_weapon_mastiff" => (FM_SEMI, 1.3),
        "mp_weapon_softball" => (FM_SEMI, 2.0),
        "mp_weapon_epg" => (FM_SEMI, 1.0),
        "mp_weapon_rocket_launcher" => (FM_SEMI, 1.5),
        // ---- 蓄力: 交回 basic_combat 原 should_charge 逻辑 ----
        "mp_weapon_charge_rifle" => (FM_CHARGE, 1.0),
        _ => (FM_AUTO, 10.0),
    }
}

/// 没 rand 依赖的廉价伪随机 (0..1), 同一个 now 稳定
fn rand01(now: f32, salt: u32) -> f32 {
    let x = (now * 137.31 + salt as f32 * 9.77).sin() * 43758.5453;
    x - x.floor()
}


// ---------------------------------------------------------------- v7.4 拟人化 (马枪 / 爆头运 / 限速)

#[derive(Debug, Clone, Copy)]
pub(super) struct AimMood {
    pub amp_scale: f32,
    pub cone_scale: f32,
    pub head_u: f32,
}

impl Default for AimMood {
    fn default() -> Self {
        Self { amp_scale: 1.0, cone_scale: 1.0, head_u: 0.0 }
    }
}

/// 瞄准情绪窗: 0.9s 一块, 块内前 0.45s 生效 (确定性, 不打乱轨迹)
/// 26% 块 = 马枪窗 (噪声 ×2.1 / 锥角 ×1.45)   8% 块 = 运气好窗 (噪声 ×0.42 / 抬 56u 打头)
pub(super) fn aim_mood(now: f32, seed: u32) -> AimMood {
    let block = (now / 0.9).floor();
    if now / 0.9 - block > 0.5 {
        return AimMood::default();
    }
    let r = rand01(block, seed);
    if r < 0.26 {
        AimMood { amp_scale: 2.10, cone_scale: 1.45, head_u: 0.0 }
    } else if r < 0.34 {
        AimMood { amp_scale: 0.42, cone_scale: 0.72, head_u: 56.0 }
    } else {
        AimMood::default()
    }
}

// ---------------------------------------------------------------- 预设覆盖 (反应提速)

/// v7.3 铁驭瞄准预设: 在 v6.2 Veteran 上再提一档 (仍非开挂: 索敌 0.115~0.18s)
pub(super) fn pilot_preset() -> crate::sweaty_human_preset_v6_1::BotTuningPreset {
    let mut p = super::v62_apply::pilot_preset();
    p.pilot_acquire_delay_min_s = 0.115;
    p.pilot_acquire_delay_max_s = 0.18;
    p.pilot_track_deg_per_sec = 252.0; // v7.4 限速: 290→252 (锁头太明显)
    p.pilot_flick_deg_per_sec = 345.0; // v7.4 限速: 420→345
    p.pilot_fire_cone_scale = 0.90;
    p
}

// ---------------------------------------------------------------- 压枪 (真实后坐力抵消)

/// 读武器后坐力 (punch) 并返回要减掉的 (pitch, yaw) 角度; 异常值 (|x|>15°) 直接丢弃
/// v7.13: 钳位改成外部传进来的**武器脚本真值** (v713_apply::punch_clamp), 不再用拍脑袋的常数
pub(super) fn punch_compensation(player: &CPlayer, clamp_x: f32, clamp_y: f32) -> (f32, f32) {
    let lp = &player.m_currentFrameLocalPlayer;
    let px = lp.m_vecPunchWeapon_Angle.x + lp.m_vecPunchBase_Angle.x;
    let py = lp.m_vecPunchWeapon_Angle.y + lp.m_vecPunchBase_Angle.y;
    if !px.is_finite() || !py.is_finite() || px.abs() > 20.0 || py.abs() > 20.0 {
        return (0.0, 0.0);
    }
    // v7.13 真值钳位: 稳态后坐×1.8 (脚本算出来的), 0 则退回 1.5° 兜底
    let (cx, cy) = (if clamp_x > 0.0 { clamp_x } else { 1.5 }, if clamp_y > 0.0 { clamp_y } else { 1.5 });
    (px.clamp(-cx, cx), py.clamp(-cy, cy))
}

// ---------------------------------------------------------------- 开火节拍

/// 本 tick 是否允许按住 Attack。
/// 连射: 一直 true (引擎按武器上限截断)
/// 半自动: 只在节拍点 true 一 tick (预瞄区节奏拉满且几乎无抖)
pub(super) fn fire_gate(local_data: &mut BotData, now: f32, zone: bool) -> bool {
    if local_data.v73_fire_mode != FM_SEMI {
        return true; // 全自动/蓄力不吃节拍门
    }
    // v7.9b 修正: 引擎半自动「按住只响 1 枪」→ 必须松键再按。
    // 每 tick 交替 1/0 (60Hz 下 = 30 click/s 上限), 像人疯狂连按; 引擎按武器自身射速截断
    let _ = (now, zone);
    local_data.v79_click_on = !local_data.v79_click_on;
    local_data.v79_click_on
}

/// 预瞄区判定: 准星已在目标 ±16° 内 且 在武器有效射程内
pub(super) fn in_preaim_zone(angle_off_deg: f32, dist: f32, wc: u8) -> bool {
    let range = match wc {
        1 => 4200.0, // 狙击/DMR  (v7.8 3000→4200)
        4 => 480.0,  // 散弹
        5 => 2400.0, // 能量/榴弹  (v7.8 1600→2400)
        _ => 2200.0, // SMG/步枪/机枪 (v7.8 1400→2200)
    };
    angle_off_deg <= 16.0 && dist <= range
}

// ---------------------------------------------------------------- 铁驭风控层

/// 返回 true = 本 tick 改过视角/走位
pub(super) fn pilot_tick_and_apply_v73(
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
    let team = player.m_iTeamNum;
    let mut vv = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut vv) };
    let mut dirty = false;

    // ---- 1. 三人扎堆 / 蹲角落 ----
    let mut allies_near = 0u32;
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    {
        let pred = |p: &CPlayer| p.m_iTeamNum == team;
        let it = player_iterator(&pred, helper);
        let mut vp = Vector3::ZERO;
        for p in it {
            if get_player_index(p) == my_idx || p.m_iHealth <= 0 {
                continue;
            }
            let o = unsafe { *p.get_origin(&mut vp) };
            let dx = o.x - origin.x;
            let dy = o.y - origin.y;
            if (dx * dx + dy * dy).sqrt() < 240.0 {
                allies_near += 1;
                cx += dx;
                cy += dy;
            }
        }
    }
    local_data.v73_clump_n = allies_near;
    if allies_near >= 2 {
        // 三人挤一起: 禁蹲 + 断蹲闩锁
        if cmd.buttons & (Action::Duck as u32) != 0 {
            cmd.buttons &= !(Action::Duck as u32);
            dirty = true;
        }
        local_data.duck_latch_until = 0.0;
        // 横向散开 (朝远离队友质心的方向推一点)
        let l = (cx * cx + cy * cy).sqrt();
        if l > 1.0 {
            let (wx, wy) = (-cx / l, cy / l * -1.0);
            let yaw = cmd.world_view_angles.y.to_radians();
            let (sy, cyw) = yaw.sin_cos();
            let fx = wx * cyw + wy * sy;
            let fy = -wx * sy + wy * cyw;
            cmd.move_.x = (cmd.move_.x * 0.5 + fx * 0.7 * l.min(240.0) / 240.0 + 0.15).clamp(-1.0, 1.0);
            cmd.move_.y = (cmd.move_.y * 0.5 + fy * 0.7).clamp(-1.0, 1.0);
            dirty = true;
        }
        if now >= local_data.v73_clump_log_next {
            local_data.v73_clump_log_next = now + 1.0;
            log::info!("TF2BOT v7.3 clump: allies={} duck_killed=1", allies_near);
        }
    }

    // ---- 2. 远距受击反应 (被狙击: 转向攻击者 + 侧向机动) ----
    let hints = super::basic_combat::script_aggro_hints(now);
    let mut att: Option<u32> = None;
    for (hk, hidx, hval) in hints.tokens.iter() {
        if *hk == 5 && *hidx == my_idx && *hval >= 0 {
            att = Some(*hval as u32);
        }
    }
    if let Some(a) = att {
        if local_data.v73_hit_att != a || now - local_data.v73_hit_t > 1.2 {
            local_data.v73_hit_att = a;
            local_data.v73_hit_t = now;
            // v7.6 受击反应也按距离: 越近越快 (×0.40 @220u → ×1.0 @1200u)
            let att_dist = unsafe { (helper.sv_funcs.get_player_by_index)(a as i32 + 1).as_mut() }
                .map(|pa| {
                    let mut av = Vector3::ZERO;
                    distance3(origin, unsafe { *pa.get_origin(&mut av) })
                })
                .unwrap_or(1200.0);
            local_data.v73_react_at =
                now + (0.10 + rand01(now, 3) * 0.10) * super::v76_apply::react_scale_by_dist(att_dist);
        }
    }
    let reacting = att.is_some() && now - local_data.v73_hit_t < 2.2 && now >= local_data.v73_react_at;
    if reacting {
        if let Some(pa) =
            unsafe { (helper.sv_funcs.get_player_by_index)(local_data.v73_hit_att as i32 + 1).as_mut() }
        {
            let mut av = Vector3::ZERO;
            let ap = unsafe { *pa.get_origin(&mut av) };
            let dist = distance3(origin, ap);
            let firing = cmd.buttons & (Action::Attack as u32) != 0;
            // 只在没在开火时抢镜头 (已在交火说明目标已锁定, 不打断 human_aim)
            if !firing && dist > 200.0 {
                let a_ang = look_at(origin + Vector3::new(0., 0., 45.), ap + Vector3::new(0., 0., 45.));
                let dt = 1.0 / 60.0;
                let step = super::v76_apply::react_turn_rate(dist) * dt; // v7.6 越近转得越快 (300→396°/s), 非瞬锁
                let cy0 = cmd.world_view_angles.y;
                let cp0 = cmd.world_view_angles.x;
                let ny = cy0 + wrap_yaw_delta_v73(a_ang.y - cy0).clamp(-step, step);
                let np = (cp0 + (a_ang.x - cp0).clamp(-step, step)).clamp(-89.0, 89.0);
                cmd.world_view_angles.x = np;
                cmd.world_view_angles.y = ny;
                cmd.camera_angles = cmd.world_view_angles;
                local_data.aim_cur = Vector3::new(np, ny, 0.0);
                dirty = true;
            }
            // 机动: 侧向 + 跳/滑铲 (0.55s 一次冷)
            if now >= local_data.v73_evade_until {
                local_data.v73_evade_until = now + 0.55;
                local_data.strafe_dir = if local_data.strafe_dir >= 0.0 { -1.0 } else { 1.0 };
                cmd.move_.y = local_data.strafe_dir * 0.9;
                cmd.buttons |= Action::Jump as u32;
                cmd.buttons |= Action::Speed as u32;
                dirty = true;
            }
            if now >= local_data.v73_log_next {
                local_data.v73_log_next = now + 1.0;
                log::info!(
                    "TF2BOT v7.3 sniper_react: att={} dist={:.0} preaim=1 evade=1",
                    local_data.v73_hit_att,
                    dist
                );
            }
        }
    }
    dirty
}

fn wrap_yaw_delta_v73(mut d: f32) -> f32 {
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}
