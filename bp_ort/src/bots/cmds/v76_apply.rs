// bp-ort v7.6 — 雷/烟/炸蛛 强化闪避 + 距离-反应/开火曲线 + 近身一拳秒杀
//
// 真值 (vpk 解包 2026-12-29):
//   mp_weapon_frag_grenade.txt        : grenade_fuse_time=3.25  explosionradius=320  explosion_damage=200
//   _weapon_utility.nut               : const GRAVITY = 750
//   mp_weapon_grenade_electric_smoke  : fuse=0(落地即起烟) explosionradius=210 dmg=150 重甲 800 ignition=5.0
//   aisettings/npc_frag_drone.txt     : Health 110(MP) FOV 360 magneticRange 125
//   aisettings/npc_frag_drone_throwable: Health 60 suicideExplosionDelay 1.25 suicideExplosionDistance 100
// 四件事:
//   1. gnut TF2BOT_FastThreats() ~8Hz 快照: 雷 (含电烟投掷弹) / 电烟体积 / 炸蛛 (npc + 飞行物)
//   2. 逃生: 真值弹道推落点 + 16 方向 trace 打分 + 方向滞回 (旧版只有"远离心向量", 会撞墙/穿雷)
//   3. 距离-反应/开火曲线: 越近 反应×0.40 / 开火锥角×1.90(抢先手) / 噪声×0.68 / 跟枪×1.35 / 压枪×1.0(远 0.82)
//   4. 近身一拳秒杀: 敌铁驭 ≤185u (泰坦 ≤300u) → 清开火/技能键 + 视角贴胸 + Melee, 冷却 0.45/0.55s
#![deny(clippy::unwrap_used, clippy::expect_used)]
use high::squirrel::call_sq_function;
use mid::squirrel::SQVM_SERVER;
use parking_lot::Mutex;
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::utils::nudge_type;
use std::sync::OnceLock;

use crate::bindings::{Action, CUserCmd};
use crate::bots::{cmds_helper::CUserCmdHelper, cmds_utils::*, BotData};

use super::titan_own_smoke_guard_v572::is_enemy_electric_smoke;

// ---------------- 真值常量 ----------------
const FRAG_FUSE: f32 = 3.25;
const GRAV: f32 = 750.0;
const SMOKE_R: f32 = 210.0; // 电烟 explosionradius
const TICK_DELAY: f32 = 1.25;

// ---------------- 距离曲线 (越近越极端, 远回落基线) ----------------

/// 反应延迟缩放: 220u 以内 ×0.40, 1200u 以上 ×1.00
pub(super) fn react_scale_by_dist(dist: f32) -> f32 {
    let t = ((dist - 220.0) / 980.0).clamp(0.0, 1.0);
    0.40 + 0.60 * t
}

/// 受击反打转向速率 (°/s): 越近越快 (300 → 396)
pub(super) fn react_turn_rate(dist: f32) -> f32 {
    300.0 + 160.0 * (1.0 - react_scale_by_dist(dist).min(1.0))
}

/// 开火锥角缩放: 越近越敢提前扣扳机 (泼水抢先手) — 250u 内 ×1.90
pub(super) fn fire_cone_scale_by_dist(dist: f32) -> f32 {
    let t = ((dist - 250.0) / 950.0).clamp(0.0, 1.0);
    1.90 - 0.90 * t
}

/// 瞄准噪声缩放: 越近越稳 (靠跟枪命中, 而不是靠开火门) — 250u 内 ×0.68
pub(super) fn noise_scale_by_dist(dist: f32) -> f32 {
    let t = ((dist - 250.0) / 950.0).clamp(0.0, 1.0);
    0.68 + 0.32 * t
}

/// 跟枪增益缩放: 越近跟得越紧 — 250u 内 ×1.35
pub(super) fn track_gain_scale_by_dist(dist: f32) -> f32 {
    let t = ((dist - 250.0) / 950.0).clamp(0.0, 1.0);
    1.35 - 0.35 * t
}

/// 压枪补偿增益: 近战距离 1.00 全补, 远处 0.82 (拟人)
pub(super) fn punch_gain_by_dist(dist: f32) -> f32 {
    let t = ((dist - 300.0) / 900.0).clamp(0.0, 1.0);
    1.0 - 0.18 * t
}

/// 近距离泼水带: ≤520u 半自动点射贴满速, 不追求节奏拟人
pub(super) fn is_spray_dist(dist: f32) -> bool {
    dist <= 520.0
}

/// 预判位移前推时间缩放: 越近越能预判对手横移 (250u ×1.35 → 1200u+ ×1.0)
/// 注: 近距飞行时间短, 前推量本身小; 这里是「预判更敢给」而不是「给过头」
pub(super) fn lead_scale_by_dist(dist: f32) -> f32 {
    let t = ((dist - 250.0) / 950.0).clamp(0.0, 1.0);
    1.35 - 0.35 * t
}

// ---------------- 高频威胁快照 (TF2BOT_FastThreats) ----------------

#[derive(Clone, Copy, Default)]
struct Threat {
    kind: u8, // 1 frag 2 emp 3 gravity 4 thermite 5 electric-smoke(弹/体积) 6 tick
    pos: [f32; 3],
    vel: [f32; 3],
    team: i32,
    volume: bool, // true = sm: 已落地电烟体积
}

struct FastCache {
    t: f32,
    threats: Vec<Threat>,
}

static FAST: OnceLock<Mutex<FastCache>> = OnceLock::new();
static SEEN: OnceLock<Mutex<Vec<([f32; 3], f32)>>> = OnceLock::new();

fn fast_threats(now: f32) -> Vec<Threat> {
    let c = FAST.get_or_init(|| Mutex::new(FastCache { t: -1.0, threats: Vec::new() }));
    let mut c = c.lock();
    if c.t < 0.0 || now - c.t >= 0.12 || now < c.t {
        c.t = now;
        let mut v: Vec<Threat> = Vec::new();
        let sqvm = SQVM_SERVER
            .get(unsafe { EngineToken::new_unchecked() })
            .borrow();
        if let Some(sqvm) = sqvm.as_ref() {
            if let Ok(s) = call_sq_function::<String, _>(
                *sqvm,
                SQFUNCTIONS.server.wait(),
                "TF2BOT_FastThreats",
                (),
            ) {
                for tok in s.split(';') {
                    let parts: Vec<&str> = tok.split(':').collect();
                    if parts.len() >= 9 && parts[0] == "hz" {
                        v.push(Threat {
                            kind: parts[1].parse::<u8>().unwrap_or(0),
                            pos: [
                                parts[2].parse::<f32>().unwrap_or(0.0),
                                parts[3].parse::<f32>().unwrap_or(0.0),
                                parts[4].parse::<f32>().unwrap_or(0.0),
                            ],
                            vel: [
                                parts[5].parse::<f32>().unwrap_or(0.0),
                                parts[6].parse::<f32>().unwrap_or(0.0),
                                parts[7].parse::<f32>().unwrap_or(0.0),
                            ],
                            team: parts[8].parse::<i32>().unwrap_or(0),
                            volume: false,
                        });
                    } else if parts.len() >= 4 && parts[0] == "sm" {
                        v.push(Threat {
                            kind: 5,
                            pos: [
                                parts[1].parse::<f32>().unwrap_or(0.0),
                                parts[2].parse::<f32>().unwrap_or(0.0),
                                parts[3].parse::<f32>().unwrap_or(0.0),
                            ],
                            vel: [0.0; 3],
                            team: parts.get(4).and_then(|x| x.parse::<i32>().ok()).unwrap_or(0),
                            volume: true,
                        });
                    }
                }
            }
        }
        c.threats = v;
    }
    c.threats.clone()
}

/// 位置匹配的「首次看见」记忆 → 估算雷已飞了多久 (fuse 真值 3.25s)
fn hazard_age(now: f32, pos: [f32; 3]) -> f32 {
    let m = SEEN.get_or_init(|| Mutex::new(Vec::new()));
    let mut v = m.lock();
    v.retain(|(_, t0)| now - *t0 < 6.5 && *t0 <= now + 0.001);
    let mut best: Option<(f32, usize)> = None;
    for (i, (p, _)) in v.iter().enumerate() {
        let d = ((p[0] - pos[0]).powi(2) + (p[1] - pos[1]).powi(2) + (p[2] - pos[2]).powi(2))
            .sqrt();
        if d < 280.0 && best.map(|(bd, _)| d < bd).unwrap_or(true) {
            best = Some((d, i));
        }
    }
    if let Some((_, i)) = best {
        v[i].0 = pos;
        now - v[i].1
    } else {
        v.push((pos, now));
        0.0
    }
}

fn ground_z(helper: &CUserCmdHelper, player: &CPlayer, x: f32, y: f32, z_top: f32) -> f32 {
    let from = Vector3::new(x, y, z_top + 20.0);
    let to = Vector3::new(x, y, z_top - 400.0);
    let f = trace_fraction_at_height(helper, player, from, to, 0.0).clamp(0.0, 1.0);
    from.z + (to.z - from.z) * f
}

/// 真值弹道落点 (g=750, 30Hz Euler 到地面或 t_max; 不建模反弹)
fn predict_blast(
    helper: &CUserCmdHelper,
    player: &CPlayer,
    pos: [f32; 3],
    vel: [f32; 3],
    t_max: f32,
) -> [f32; 3] {
    let mut x = pos[0];
    let mut y = pos[1];
    let mut z = pos[2];
    let vx = vel[0];
    let vy = vel[1];
    let mut vz = vel[2];
    let gz = ground_z(helper, player, x, y, z);
    let dt = 1.0 / 30.0;
    let mut t = 0.0;
    while t < t_max {
        vz -= GRAV * dt;
        x += vx * dt;
        y += vy * dt;
        z += vz * dt;
        t += dt;
        if z <= gz + 6.0 {
            z = gz + 6.0;
            break;
        }
    }
    [x, y, z]
}

struct Danger {
    pos: [f32; 3],
    radius: f32,
    t_rem: f32,
    kind: u8,
    volume: bool,
}

// ---------------- v7.6 主入口 ----------------

/// 返回 true = 本 tick 已接管 (逃生 / 打炸蛛 / 近身秒拳)
pub(super) fn v76_tick_and_apply(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper<'_>,
    local_data: &mut BotData,
) -> bool {
    let now = helper.globals.curTime;
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let team = player.m_iTeamNum;
    let dt = if local_data.v76_last_t <= 0.0 {
        1.0 / 60.0
    } else {
        (now - local_data.v76_last_t).clamp(0.004, 0.05)
    };
    local_data.v76_last_t = now;

    let threats = fast_threats(now);

    // ===== 1. 雷 / 烟 / 炸蛛 逃生 (最高优先级) =====
    if hazard_tick_v76(cmd, player, helper, local_data, now, origin, team, is_titan, &threats) {
        return true;
    }

    // ===== 2. 炸蛛优先击杀 (打掉就不炸了) =====
    if tick_shoot_v76(cmd, player, helper, local_data, now, origin, team, is_titan, dt, &threats) {
        return true;
    }

    // ===== 3. 近身一拳秒杀 =====
    if melee_kill_v76(cmd, player, helper, local_data, now, origin, team, is_titan) {
        return true;
    }

    false
}

/// 跟枪角速度缩放: 越近跟枪越快 (250u 内 ×1.55) — 这才是"越近越准"的来源 (在泼水状态下)
pub(super) fn track_speed_scale_by_dist(dist: f32) -> f32 {
    let t = ((dist - 250.0) / 950.0).clamp(0.0, 1.0);
    1.55 - 0.55 * t
}

/// 出口视角限速 (v7.4 的 300/330°/s 兜底) 按距离放宽: 近身跟枪要快, 但不给瞬锁
pub(super) fn view_clamp_rate_by_dist(dist: f32, is_titan: bool) -> f32 {
    let t = ((dist - 250.0) / 950.0).clamp(0.0, 1.0);
    if is_titan {
        400.0 - 70.0 * t
    } else {
        420.0 - 120.0 * t
    }
}

fn log_v76(tag: &str, now: f32, f: impl FnOnce()) {
    use std::sync::atomic::{AtomicI32, Ordering};
    let _ = tag;
    static LAST: AtomicI32 = AtomicI32::new(-100000);
    let ms = (now * 1000.0) as i32;
    if ms - LAST.load(Ordering::Relaxed) > 900 {
        LAST.store(ms, Ordering::Relaxed);
        f();
    }
}

#[allow(clippy::too_many_arguments)]
fn hazard_tick_v76(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    now: f32,
    origin: Vector3,
    team: i32,
    is_titan: bool,
    threats: &[Threat],
) -> bool {
    if threats.is_empty() {
        return false;
    }
    let mut dangers: Vec<Danger> = Vec::new();
    for th in threats.iter() {
        if th.kind == 0 || th.kind > 6 {
            continue;
        }
        if th.kind == 5 {
            // 电烟: 阵营校验 (自己的烟不算)
            let dxy = ((origin.x - th.pos[0]).powi(2) + (origin.y - th.pos[1]).powi(2)).sqrt();
            let st = if th.team == 0 { None } else { Some(th.team) };
            if !is_enemy_electric_smoke(team, st, dxy, now, local_data.v57_own_smoke_t) {
                continue;
            }
        } else if th.team == team && th.team != 0 {
            continue;
        }
        let d = match th.kind {
            1 => {
                // 破片雷: 真值引信 + 真值弹道落点
                let age = hazard_age(now, th.pos);
                let t_rem = (FRAG_FUSE - age).clamp(0.05, FRAG_FUSE);
                let pred = predict_blast(helper, player, th.pos, th.vel, t_rem);
                Danger {
                    pos: pred,
                    radius: if is_titan { 360.0 } else { 390.0 },
                    t_rem,
                    kind: 1,
                    volume: false,
                }
            }
            2 => {
                let pred = predict_blast(helper, player, th.pos, th.vel, 2.0);
                Danger {
                    pos: pred,
                    radius: if is_titan { 230.0 } else { 250.0 },
                    t_rem: 1.2,
                    kind: 2,
                    volume: false,
                }
            }
            3 => {
                let pred = predict_blast(helper, player, th.pos, th.vel, 2.0);
                Danger {
                    pos: pred,
                    radius: if is_titan { 130.0 } else { 230.0 },
                    t_rem: 1.2,
                    kind: 3,
                    volume: false,
                }
            }
            4 => {
                let pred = predict_blast(helper, player, th.pos, th.vel, 2.0);
                Danger {
                    pos: pred,
                    radius: if is_titan { 240.0 } else { 220.0 },
                    t_rem: 1.2,
                    kind: 4,
                    volume: false,
                }
            }
            5 => {
                if th.volume {
                    Danger {
                        pos: th.pos,
                        radius: if is_titan { 300.0 } else { 260.0 },
                        t_rem: 0.0,
                        kind: 5,
                        volume: true,
                    }
                } else {
                    // 飞行中的电烟投掷弹: fuse=0 → 落地即起烟
                    let pred = predict_blast(helper, player, th.pos, th.vel, 1.6);
                    Danger {
                        pos: pred,
                        radius: if is_titan { 290.0 } else { 250.0 },
                        t_rem: 1.0,
                        kind: 5,
                        volume: false,
                    }
                }
            }
            6 => {
                // 炸蛛: 会追人 → 0.45s 前推; 隔着墙的炸蛛不躲 (会一直贴墙罚站)
                let los6 = trace_fraction_at_height(
                    helper,
                    player,
                    origin,
                    Vector3::new(th.pos[0], th.pos[1], th.pos[2]),
                    40.0,
                );
                if los6 < 0.75 {
                    continue;
                }
                Danger {
                    pos: [
                        th.pos[0] + th.vel[0] * 0.45,
                        th.pos[1] + th.vel[1] * 0.45,
                        th.pos[2] + th.vel[2] * 0.45,
                    ],
                    radius: if is_titan { 210.0 } else { 230.0 },
                    t_rem: TICK_DELAY,
                    kind: 6,
                    volume: false,
                }
            }
            _ => continue,
        };
        dangers.push(d);
    }
    if dangers.is_empty() {
        return false;
    }

    // ---- 是否需要躲 ----
    let mut need = false;
    let mut jump_now = false;
    for d in dangers.iter() {
        let dd = ((origin.x - d.pos[0]).powi(2) + (origin.y - d.pos[1]).powi(2)).sqrt();
        let dz = (origin.z - d.pos[2]).abs();
        if dz > 320.0 {
            continue;
        }
        if d.volume {
            if dd < d.radius + 30.0 {
                need = true;
            }
        } else if d.kind == 6 {
            if dd < d.radius + 40.0 {
                need = true;
            }
        } else if dd < d.radius + 90.0 && d.t_rem < 2.0 {
            need = true;
            if d.kind <= 4 && d.t_rem < 0.8 && dd < d.radius {
                jump_now = true;
            }
        }
    }
    if !need {
        return false;
    }

    // ---- 16 方向 trace 打分 ----
    let esc_len = if is_titan { 300.0 } else { 240.0 };
    let mut best: Option<(f32, [f32; 2])> = None;
    for i in 0..16 {
        let ang = i as f32 * std::f32::consts::TAU / 16.0;
        let dir = [ang.cos(), ang.sin()];
        let lx = origin.x + dir[0] * esc_len;
        let ly = origin.y + dir[1] * esc_len;
        let f = trace_fraction_at_height(
            helper,
            player,
            origin,
            Vector3::new(lx, ly, origin.z),
            40.0,
        );
        if f < 0.86 {
            continue;
        }
        let mut s = 9999.0f32;
        for d in dangers.iter() {
            let dd = ((lx - d.pos[0]).powi(2) + (ly - d.pos[1]).powi(2)).sqrt();
            let dzz = (origin.z - d.pos[2]).abs();
            let m = if dzz > 260.0 { dd } else { dd - d.radius };
            s = s.min(m);
        }
        if dir[0] * local_data.v76_escape_dir[0] + dir[1] * local_data.v76_escape_dir[1] > 0.7 {
            s += 25.0; // 方向滞回
        }
        if best.map(|(bs, _)| s > bs).unwrap_or(true) {
            best = Some((s, dir));
        }
    }
    let (best_margin, dir) = match best {
        Some(b) => b,
        None => {
            let mut wx = 0.0;
            let mut wy = 0.0;
            for d in dangers.iter() {
                wx += origin.x - d.pos[0];
                wy += origin.y - d.pos[1];
            }
            let l = (wx * wx + wy * wy).sqrt().max(1.0);
            (0.0, [wx / l, wy / l])
        }
    };
    local_data.v76_escape_dir = dir;

    // ---- 应用 (保持视角, 用相对移动向量) ----
    let yaw = cmd.world_view_angles.y.to_radians();
    let (sy, cy) = yaw.sin_cos();
    let mf = dir[0] * cy + dir[1] * sy;
    let mr = dir[0] * sy - dir[1] * cy;
    cmd.buttons &= !(Action::Attack as u32
        | Action::Melee as u32
        | Action::OffHand0 as u32
        | Action::OffHand1 as u32
        | Action::OffHand2 as u32
        | Action::OffHand3 as u32
        | Action::OffHand4 as u32
        | Action::Duck as u32
        | Action::Forward as u32
        | Action::Back as u32
        | Action::Moveleft as u32
        | Action::Moveright as u32
        | Action::Walk as u32);
    cmd.move_ = Vector3::new(mf, mr, 0.0);
    cmd.buttons |= Action::Speed as u32;
    if mf > 0.25 {
        cmd.buttons |= Action::Forward as u32;
    } else if mf < -0.25 {
        cmd.buttons |= Action::Back as u32;
    }
    if jump_now && !is_titan {
        cmd.buttons |= Action::Jump as u32;
        cmd.move_.z = 1.0;
    }
    let mut dashed = false;
    if is_titan && (best_margin < 0.0 || jump_now) && now - local_data.last_dodge >= 2.6 {
        cmd.buttons |= Action::Dodge as u32;
        local_data.last_dodge = now;
        dashed = true;
    }

    if now >= local_data.v76_log_next {
        local_data.v76_log_next = now + 0.9;
        let (k, dd, tr) = match dangers.first() {
            Some(d) => {
                let dd = ((origin.x - d.pos[0]).powi(2) + (origin.y - d.pos[1]).powi(2)).sqrt();
                (d.kind, dd, d.t_rem)
            }
            None => (0, 0.0, 0.0),
        };
        log_v76("hazard", now, || {
            log::info!(
                "TF2BOT v7.6 hazard: n={} kind={} dist={:.0} t_rem={:.2} dir=({:.2},{:.2}) margin={:.0} jump={} dash={} titan={}",
                dangers.len(), k, dd, tr, dir[0], dir[1], best_margin, jump_now, dashed, is_titan
            );
        });
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn tick_shoot_v76(
    cmd: &mut CUserCmd,
    _player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    now: f32,
    origin: Vector3,
    team: i32,
    is_titan: bool,
    dt: f32,
    threats: &[Threat],
) -> bool {
    // 最近敌方炸蛛
    let mut best: Option<(f32, [f32; 3], [f32; 3])> = None;
    for th in threats.iter() {
        if th.kind != 6 || th.volume || th.team == team {
            continue;
        }
        let d = ((origin.x - th.pos[0]).powi(2)
            + (origin.y - th.pos[1]).powi(2)
            + (origin.z - th.pos[2]).powi(2))
        .sqrt();
        if d < 950.0 && best.map(|(bd, _, _)| d < bd).unwrap_or(true) {
            best = Some((d, th.pos, th.vel));
        }
    }
    let Some((tick_d, tpos, tvel)) = best else {
        return false;
    };
    // 没视线不瞄 (隔着墙不打)
    let los_t = trace_fraction_at_height(
        helper,
        _player,
        origin,
        Vector3::new(tpos[0], tpos[1], tpos[2]),
        40.0,
    );
    if los_t < 0.85 {
        return false;
    }

    // 近处有活人铁驭 → 优先打人 (除非炸蛛贴脸)
    let mut near_enemy = 99999.0f32;
    for e in enemy_player_iterator(team, helper) {
        let mut ev = Vector3::ZERO;
        let ep = unsafe { *e.get_origin(&mut ev) };
        if (ep.z - origin.z).abs() > 220.0 {
            continue;
        }
        near_enemy = near_enemy.min(distance3(origin, ep));
    }
    if near_enemy < 420.0 && tick_d > 260.0 {
        return false;
    }

    let tgt = Vector3::new(
        tpos[0] + tvel[0] * 0.05,
        tpos[1] + tvel[1] * 0.05,
        tpos[2] + 8.0,
    );
    let dz = (origin.z - tpos[2]).abs();
    let eye = origin + Vector3::new(0.0, 0.0, if is_titan { 120.0 } else { 50.0 });
    let a = look_at(eye, tgt);

    // 限速转视角 (跟墙内出口限速同档)
    let step = super::v76_apply::view_clamp_rate_by_dist(tick_d, is_titan) * dt;
    let mut dy = a.y - cmd.world_view_angles.y;
    while dy > 180.0 {
        dy -= 360.0;
    }
    while dy < -180.0 {
        dy += 360.0;
    }
    let ny = cmd.world_view_angles.y + dy.clamp(-step, step);
    let nx = (cmd.world_view_angles.x + (a.x - cmd.world_view_angles.x).clamp(-step, step))
        .clamp(-89.0, 89.0);
    cmd.world_view_angles.x = nx;
    cmd.world_view_angles.y = ny;
    cmd.world_view_angles.z = 0.0;
    cmd.camera_angles = cmd.world_view_angles;
    local_data.aim_cur.x = nx;
    local_data.aim_cur.y = ny;

    // 太近直接拍爆 (炸蛛血 60/110, 近战可拍)
    let melee_r = if is_titan { 230.0 } else { 165.0 };
    if tick_d <= melee_r && dz <= 120.0 && now >= local_data.v76_melee_next {
        cmd.buttons &= !(Action::Attack as u32 | Action::OffHand0 as u32 | Action::Duck as u32);
        cmd.buttons |= Action::Melee as u32;
        local_data.v76_melee_next = now + 0.42;
        log_v76("tick_melee", now, || {
            log::info!("TF2BOT v7.6 tick_melee: dist={:.0} dz={:.0}", tick_d, dz);
        });
    } else {
        cmd.buttons &= !(Action::Melee as u32);
        cmd.buttons |= Action::Attack as u32;
        log_v76("tick_shoot", now, || {
            log::info!(
                "TF2BOT v7.6 tick_shoot: dist={:.0} near_enemy={:.0}",
                tick_d,
                near_enemy
            );
        });
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn melee_kill_v76(
    cmd: &mut CUserCmd,
    _player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
    now: f32,
    origin: Vector3,
    team: i32,
    is_titan: bool,
) -> bool {
    let range = if is_titan { 300.0 } else { 185.0 };
    let vz = if is_titan { 200.0 } else { 85.0 };
    let mut best: Option<(f32, Vector3)> = None;
    for e in enemy_player_iterator(team, helper) {
        let e_is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) };
        if e_is_titan {
            continue; // 泰坦对泰坦走原逻辑; 铁驭打泰坦不靠近战
        }
        let mut ev = Vector3::ZERO;
        let ep = unsafe { *e.get_origin(&mut ev) };
        let d = distance3(origin, ep);
        if d <= range && (ep.z - origin.z).abs() <= vz {
            if best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, ep));
            }
        }
    }
    let Some((dist, ep)) = best else {
        return false;
    };
    if now < local_data.v76_melee_next {
        return false;
    }
    let eye = origin + Vector3::new(0.0, 0.0, if is_titan { 120.0 } else { 50.0 });
    let a = look_at(eye, ep + Vector3::new(0.0, 0.0, 36.0));
    cmd.world_view_angles.x = a.x;
    cmd.world_view_angles.y = a.y;
    cmd.world_view_angles.z = 0.0;
    cmd.camera_angles = cmd.world_view_angles;
    local_data.aim_cur.x = a.x;
    local_data.aim_cur.y = a.y;
    cmd.buttons &= !(Action::Attack as u32
        | Action::OffHand0 as u32
        | Action::OffHand1 as u32
        | Action::OffHand2 as u32
        | Action::OffHand3 as u32
        | Action::OffHand4 as u32
        | Action::Duck as u32);
    cmd.buttons |= Action::Melee as u32 | Action::Forward as u32 | Action::Speed as u32;
    cmd.move_ = Vector3::new(1.0, 0.0, 0.0);
    local_data.v76_melee_next = now + if is_titan { 0.55 } else { 0.45 };
    log_v76("melee_kill", now, || {
        log::info!(
            "TF2BOT v7.6 melee_kill: dist={:.0} dz={:.0} titan={} one_punch=1",
            dist,
            (ep.z - origin.z).abs(),
            is_titan
        );
    });
    true
}
