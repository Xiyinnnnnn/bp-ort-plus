// ================= 泰坦仿真 v2: 只用真值 + DLL 真实策略, 不虚构 =================
// 【数值来源 A: VPK 解包 (表: ~/work/tf2-maps/titans/titan_real.csv)】
//   - 泰坦底盘: titan_atlas/ogre/stryder.set + 6 台专用 set (hp/doom/shield/speed/accel/sprint/dodgeSpeed/dodgeDuration/
//                dodgePowerDrain/powerregenrate/dodgePowerDelay/dodgeInterval), titan_base.set (regen 8s, 2.5%/s)
//   - 泰坦主武器: mp_titanweapon_*.txt 的 damage_*_value_titanarmor / damage_*_value / fire_rate / ammo_clip_size /
//                reload_time / spread_stand_ads / explosion_damage[_heavy_armor] / explosionradius / charge_time
//   - 铁驭反泰坦: mp_weapon_defender / rocket_launcher / arc_launcher / mgl / smr 的 damage_*_titanarmor + 射速/弹夹/换弹
//   - 铁驭: pilot_mp.set stand.sprintspeed 260, health 100
// 【数值来源 B: DLL 源码 bp_ort (真实策略, 不虚构)】
//   titan_v53.rs::decide_purposeful_titan_move   → 泰坦走位 (brawler 压脸/掩体拉扯/开阔前压 0.90|0.30, 近战 <320)
//   titan_combat.rs::kite_cover_flags            → 左右 120u 侧向探测断线 (PROBE_DIST 120)
//   titan_combat.rs: titan_recent_dmg > 0.14 = 正在挨打; last_dodge >= 4.0s 冲刺间隔
//   titan_v53.rs::enforce_northstar_railgun_charge → Northstar 蓄力 0.55s(<480u) / 1.65s
//   basic_combat.rs::pilot_cover_tick            → 铁驭掩体机: need_escape hp<0.45||d<850; 换掩体 0.35s; 掩体 1.4s;
//                                                  hp>=0.60 探头拉扯 2.4s; 探头(phase0) 0.38+0.27r; 蹲(phase1) 0.65+0.40r
//   sweaty_human_preset_v6.1.rs                  → preset: fire_cone_scale 1.18/0.85/0.72, acq 0.24~0.36/0.14~0.21/0.09~0.14
// 【口径 C: 命中率测量模型】沿用本仓库 v7.x 对局口径 phit = ang/(sigma*1.6), 不是游戏常量:
//   ang = atan(命中半径/d); sigma = 武器 ADS 散布(真值) × preset.fire_cone_scale + 目标速度项
use super::{Geom, cell, los, DT, CELL};

fn rf(rng: &mut impl FnMut() -> u64) -> f32 { (rng() % 1_000_000) as f32 / 1_000_000.0 }

#[derive(Clone, Copy)]
pub struct TW {
    pub name: &'static str,
    pub dmg_tn: f32, pub dmg_tf: f32, pub near_d: f32, pub far_d: f32,     // 对泰坦甲 (near/far)
    pub dmg_pn: f32, pub dmg_pf: f32,                                       // 对铁驭
    pub splash_t: f32, pub splash_p: f32,                                   // explosion_damage_heavy_armor / explosion_damage
    pub rof: f32, pub clip: f32, pub reload: f32, pub spread: f32, pub charge: f32,
    pub bolts: f32, pub aps: f32,
}

#[derive(Clone, Copy)]
pub struct TitanCls {
    pub name: &'static str, pub chassis: &'static str, pub brawler: bool,
    pub hp: f32, pub shield: f32, pub doom: f32,
    pub sprint: f32, pub accel: f32,
    pub dodge_v: f32, pub dodge_t: f32, pub dodge_drain: f32, pub dodge_delay: f32, pub dodge_interval: f32,
    pub regen: f32, pub melee_dmg: f32, pub melee_r: f32, pub melee_cd: f32,
    pub w: TW,
}

const TITAN_REGEN_DELAY: f32 = 8.0;   // titan_base.set titan_regen_delay
const TITAN_REGEN_PCT: f32 = 2.5;     // titan_base.set titan_regen_percent
const PILOT_HP: f32 = 100.0;
const PILOT_SPRINT: f32 = 260.0;      // pilot_mp.set stand.sprintspeed
const PILOT_EVADE: f32 = 282.0;       // 实测: 16 人满配局 (默认 Policy, 23 图) 铁驭均速 282 u/s (match16_real_tiers.txt)
const TITAN_BODY_R: f32 = 60.0;       // 测量模型: 泰坦躯干半径
const PILOT_BODY_R: f32 = 25.0;       // 测量模型: 铁驭半径
const DODGE_GAP: f32 = 4.0;           // titan_combat.rs last_dodge >= 4.0
const RECENT_DMG: f32 = 0.14;         // titan_combat.rs titan_recent_dmg > 0.14
const KITE_PROBE: f32 = 120.0;        // TITAN_COVER_PROBE_DIST
const MELEE_DIST: f32 = 320.0;        // decide_purposeful_titan_move want_melee < 320
const FWD_FAR: f32 = 0.90;            // target_dist > 820 → fwd 0.90 else 0.30
const FWD_NEAR: f32 = 0.30;
const HP_ESC: f32 = 0.48;             // hp_ratio < 0.48 也要找掩体
const BRAWLER_SIDE_HP: f32 = 0.30;    // brawler 残血才微侧
const COVER_DIST: f32 = 120.0;        // 铁驭掩体探测距
const P_ESC_HP: f32 = 0.45;           // pilot_cover_tick need_escape hp_ratio < 0.45
const P_ESC_DIST: f32 = 850.0;        // ... || (enemy_is_titan && engage_dist < 850)
const P_COVER_REEVAL: f32 = 0.35;
const P_COVER_HOLD: f32 = 1.4;
const P_PEEK_MODE_HOLD: f32 = 2.4;
const P_PEEK_FIRST: f32 = 0.48;
const P_PEEK_HP: f32 = 0.60;
const P_NEAR_ORBIT: f32 = 520.0;      // engage_dist < 520 → mode 2 绕柱


// ---- 泰坦核心 (真值): mp_titancore_*.txt ----
// Ion Laser Core: damage 325 / sustained_discharge_pulse_frequency 0.1 / core_duration 3.5 → dps 3250 × 3.5s
// Scorch Flame Core: damage_near_value_titanarmor 4500 (charge_wave_max_count 15, step 120) → 一次性 4500
// Tone Salvo Core: ammo_clip_size 30 × damage 120 / core_duration 2.0 → dps 1800 × 2.0s
// Legion Smart Core(siege_mode): fire_rate 30 × predator 基础块 100 / core_duration 12.0 → dps 3000 × 12s
// Northstar Flight Core: mp_titancore_flight_core.txt core_duration 6.0 × mp_titanweapon_flightcore_rockets.txt
//   MP_BASE fire_rate 12.0/s × damage_near_value_titanarmor 300 → dps 3600 × 6.0s
// Ronin Sword Core(shift_core): core_duration 12.0, fire_rate 0(无射击伤害);
//   melee_titan_sword.txt Mods.super_charged melee_damage ++1400 → 核心期间剑 +1400
// Monarch Upgrade Core: 纯升级无直接伤害 → 如实 0(不是缺口)
pub struct Core { pub dur: f32, pub dps: f32, pub burst: f32, pub melee_add: f32 }
pub const CORES: [Core; 7] = [
    Core { dur: 3.5, dps: 3250.0, burst: 0.0, melee_add: 0.0 },   // Ion Laser Core
    Core { dur: 0.5, dps: 0.0, burst: 4500.0, melee_add: 0.0 },   // Scorch Flame Core
    Core { dur: 6.0, dps: 3600.0, burst: 0.0, melee_add: 0.0 },   // Northstar Flight Core (12/s × 300)
    Core { dur: 12.0, dps: 0.0, burst: 0.0, melee_add: 1400.0 },  // Ronin Sword Core (剑 800+1400)
    Core { dur: 2.0, dps: 1800.0, burst: 0.0, melee_add: 0.0 },   // Tone Salvo Core
    Core { dur: 12.0, dps: 3000.0, burst: 0.0, melee_add: 0.0 },  // Legion Smart Core
    Core { dur: 0.0, dps: 0.0, burst: 0.0, melee_add: 0.0 },      // Monarch (Upgrade, 无直接伤害)
];
fn core_dist_gate() -> f32 {
    static G: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *G.get_or_init(|| std::env::var("MVSIM_CORE_DIST").ok().and_then(|v| v.parse().ok()).unwrap_or(1e9))
}
fn core_hp_gate() -> f32 {
    static G: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *G.get_or_init(|| std::env::var("MVSIM_CORE_HP").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0))
}
fn core_on() -> bool { std::env::var("MVSIM_NOCORE").is_err() }   // 默认开核心: 实战没人不开核心

// ---- 7 台泰坦: 底盘真值 + 主武器真值 ----
pub const TITANS: [TitanCls; 7] = [
    // Ion — Atlas (titan_atlas_stickybomb.set: drain 100, regen 16.66); Splitter Rifle(particle_accelerator.txt)
    TitanCls { name: "Ion", chassis: "Atlas", brawler: false, hp: 10000.0, shield: 2500.0, doom: 2500.0,
        sprint: 380.0, accel: 900.0, dodge_v: 700.0, dodge_t: 0.2, dodge_drain: 100.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 16.66, melee_dmg: 500.0, melee_r: 280.0, melee_cd: 0.8,
        w: TW { name: "SplitterRifle", dmg_tn: 80.0, dmg_tf: 60.0, near_d: 1000.0, far_d: 1700.0,
                dmg_pn: 25.0, dmg_pf: 20.0, splash_t: 0.0, splash_p: 0.0,
                rof: 9.0, clip: 40.0, reload: 4.0, spread: 0.75, charge: 0.0, bolts: 3.0, aps: 3.0 } },
    // Scorch — Ogre (drain 100, regen 10); 主武器脚本 mp_titanweapon_xo16_shorty.txt 是 #base xo16 的 stub → 只能用继承值
    TitanCls { name: "Scorch", chassis: "Ogre", brawler: true, hp: 12500.0, shield: 2500.0, doom: 2500.0,
        sprint: 310.0, accel: 380.0, dodge_v: 600.0, dodge_t: 0.2, dodge_drain: 100.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 10.0, melee_dmg: 500.0, melee_r: 280.0, melee_cd: 0.8,
        w: TW { name: "ThermiteLauncher(stub→xo16)", dmg_tn: 120.0, dmg_tf: 100.0, near_d: 1200.0, far_d: 2000.0,
                dmg_pn: 100.0, dmg_pf: 50.0, splash_t: 0.0, splash_p: 50.0,
                rof: 12.0, clip: 30.0, reload: 2.6, spread: 0.4, charge: 0.0, bolts: 1.0, aps: 1.0 } },
    // Northstar — Stryder (drain 50, regen 10); sniper.txt
    TitanCls { name: "Northstar", chassis: "Stryder", brawler: false, hp: 7500.0, shield: 2500.0, doom: 2500.0,
        sprint: 400.0, accel: 1000.0, dodge_v: 800.0, dodge_t: 0.1, dodge_drain: 50.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 10.0, melee_dmg: 500.0, melee_r: 280.0, melee_cd: 0.8,
        w: TW { name: "PlasmaRailgun", dmg_tn: 250.0, dmg_tf: 250.0, near_d: 800.0, far_d: 3000.0,
                dmg_pn: 250.0, dmg_pf: 250.0, splash_t: 0.0, splash_p: 0.0,
                rof: 0.9, clip: 6.0, reload: 2.0, spread: 0.0, charge: 1.65, bolts: 1.0, aps: 1.0 } },
    // Ronin — Stryder (drain 50, regen 10); leadwall.txt; 剑 MP 800(SP 625 无效)
    TitanCls { name: "Ronin", chassis: "Stryder", brawler: true, hp: 7500.0, shield: 2500.0, doom: 2500.0,
        sprint: 400.0, accel: 1000.0, dodge_v: 800.0, dodge_t: 0.1, dodge_drain: 50.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 10.0, melee_dmg: 800.0, melee_r: 325.0, melee_cd: 0.9,
        w: TW { name: "Leadwall", dmg_tn: 100.0, dmg_tf: 75.0, near_d: 600.0, far_d: 1000.0,
                dmg_pn: 60.0, dmg_pf: 25.0, splash_t: 0.0, splash_p: 0.0,
                rof: 2.5, clip: 4.0, reload: 2.25, spread: 0.0, charge: 0.0, bolts: 1.0, aps: 1.0 } },
    // Tone — Atlas (drain 100, regen 16.66); sticky_40mm.txt
    TitanCls { name: "Tone", chassis: "Atlas", brawler: false, hp: 10000.0, shield: 2500.0, doom: 2500.0,
        sprint: 380.0, accel: 900.0, dodge_v: 700.0, dodge_t: 0.2, dodge_drain: 100.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 16.66, melee_dmg: 500.0, melee_r: 280.0, melee_cd: 0.8,
        w: TW { name: "40mmTracker", dmg_tn: 330.0, dmg_tf: 330.0, near_d: 1500.0, far_d: 3000.0,
                dmg_pn: 200.0, dmg_pf: 200.0, splash_t: 200.0, splash_p: 75.0,
                rof: 1.75, clip: 12.0, reload: 3.0, spread: 0.1, charge: 0.0, bolts: 1.0, aps: 1.0 } },
    // Legion — Ogre (drain 100, regen 10); predator_cannon.txt
    TitanCls { name: "Legion", chassis: "Ogre", brawler: false, hp: 12500.0, shield: 2500.0, doom: 2500.0,
        sprint: 310.0, accel: 380.0, dodge_v: 600.0, dodge_t: 0.2, dodge_drain: 100.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 10.0, melee_dmg: 500.0, melee_r: 280.0, melee_cd: 0.8,
        w: TW { name: "PredatorCannon", dmg_tn: 100.0, dmg_tf: 72.0, near_d: 1200.0, far_d: 1800.0,
                dmg_pn: 35.0, dmg_pf: 25.0, splash_t: 0.0, splash_p: 0.0,
                rof: 15.0, clip: 100.0, reload: 4.6, spread: 3.4, charge: 0.0, bolts: 1.0, aps: 1.0 } },
    // Monarch — Atlas (pas_mobility_dash_capacity: drain 50, regen 8.33); xo16.txt
    TitanCls { name: "Monarch", chassis: "Atlas", brawler: false, hp: 10000.0, shield: 2500.0, doom: 2500.0,
        sprint: 380.0, accel: 900.0, dodge_v: 700.0, dodge_t: 0.2, dodge_drain: 50.0, dodge_delay: 0.2,
        dodge_interval: 0.3, regen: 8.33, melee_dmg: 500.0, melee_r: 280.0, melee_cd: 0.8,
        w: TW { name: "XO16", dmg_tn: 120.0, dmg_tf: 100.0, near_d: 1200.0, far_d: 2000.0,
                dmg_pn: 100.0, dmg_pf: 50.0, splash_t: 0.0, splash_p: 50.0,
                rof: 12.0, clip: 30.0, reload: 2.6, spread: 0.4, charge: 0.0, bolts: 1.0, aps: 1.0 } },
];

#[derive(Clone, Copy)]
pub struct ATW {
    pub name: &'static str,
    pub dmg_tn: f32, pub dmg_tf: f32, pub near_d: f32, pub far_d: f32,
    pub rof: f32, pub clip: f32, pub reload: f32, pub charge: f32, pub spread: f32,
}

pub const AT_WEAPONS: [ATW; 5] = [
    ATW { name: "ChargeRifle", dmg_tn: 1025.0, dmg_tf: 725.0, near_d: 4800.0, far_d: 5300.0,
          rof: 1.0, clip: 999.0, reload: 3.5, charge: 1.3, spread: 0.3 },
    ATW { name: "Archer", dmg_tn: 2250.0, dmg_tf: 2250.0, near_d: 1200.0, far_d: 15000.0,
          rof: 1.0, clip: 1.0, reload: 3.0, charge: 0.0, spread: 1.2 },
    ATW { name: "Thunderbolt", dmg_tn: 1000.0, dmg_tf: 800.0, near_d: 1200.0, far_d: 15000.0,
          rof: 2.0, clip: 1.0, reload: 3.35, charge: 0.0, spread: 1.5 },
    ATW { name: "MagLauncher", dmg_tn: 330.0, dmg_tf: 150.0, near_d: 70.0, far_d: 1500.0,
          rof: 6.0, clip: 6.0, reload: 3.75, charge: 0.0, spread: 1.5 },
    ATW { name: "SMR", dmg_tn: 115.0, dmg_tf: 115.0, near_d: 1800.0, far_d: 15000.0,
          rof: 9.0, clip: 20.0, reload: 3.0, charge: 0.0, spread: 1.0 },
];

// ---- 测量模型: 命中率 (沿用 v7.x 口径) ----
pub fn phit_big(d: f32, spread: f32, tgt_sp: f32, sk: f32) -> f32 {
    let ang = (TITAN_BODY_R / d.max(120.0)).atan().to_degrees();
    let sigma = spread * sk + (tgt_sp / 400.0);
    (ang / (sigma.max(0.05) * 1.6)).clamp(0.02, 0.95)
}
pub fn phit_small(d: f32, spread: f32, tgt_sp: f32, sk: f32) -> f32 {
    let ang = (PILOT_BODY_R / d.max(120.0)).atan().to_degrees();
    let sigma = spread * sk + (tgt_sp / PILOT_SPRINT) * 1.6 + 0.8;
    (ang / (sigma.max(0.05) * 1.6)).clamp(0.004, 0.92)
}

fn pick_pair(g: &Geom, keys: &[(i32, i32)], rng: &mut impl FnMut() -> u64, dmin: f32, dmax: f32) -> Option<((f32, f32), (f32, f32))> {
    for _ in 0..300 {
        let a = keys[(rng() as usize) % keys.len()];
        let b = keys[(rng() as usize) % keys.len()];
        let (za, zb) = (g.floor[&a], g.floor[&b]);
        if (za - zb).abs() > 120.0 { continue; }
        let ax = a.0 as f32 * CELL + 15.0; let ay = a.1 as f32 * CELL + 15.0;
        let bx = b.0 as f32 * CELL + 15.0; let by = b.1 as f32 * CELL + 15.0;
        let d = ((ax - bx).powi(2) + (ay - by).powi(2)).sqrt();
        if d < dmin || d > dmax { continue; }
        if !los(g, ax, ay, bx, by) { continue; }
        return Some(((ax, ay), (bx, by)));
    }
    None
}

fn walkable(g: &Geom, fx: f32, fy: f32, tx: f32, ty: f32) -> bool {
    let c0 = cell(fx, fy); let c1 = cell(tx, ty);
    if c1 == c0 { return !g.walls.contains(&c1); }
    match (g.floor.get(&c0), g.floor.get(&c1)) {
        (Some(z0), Some(z1)) => !g.walls.contains(&c1) && (z0 - z1).abs() <= 60.0,
        _ => false,
    }
}

// ---- DLL 真实策略移植 ----
fn kite_cover_flags(g: &Geom, x: f32, y: f32, tx: f32, ty: f32) -> (bool, bool) {
    let dx = tx - x; let dy = ty - y;
    let l = (dx * dx + dy * dy).sqrt();
    if l < 1.0 { return (false, false); }
    let (ux, uy) = (dx / l, dy / l);
    let lx = -uy * KITE_PROBE; let ly = ux * KITE_PROBE;
    let lb = !los(g, x + lx, y + ly, tx, ty);
    let rb = !los(g, x - lx, y - ly, tx, ty);
    (lb, rb)
}

fn titan_move_vec(brawler: bool, dist: f32, hp_ratio: f32, taking_fire: bool,
                  rld_or_charge: bool, has_los: bool, lb: bool, rb: bool) -> (f32, f32, bool) {
    if brawler {
        let side = if hp_ratio < BRAWLER_SIDE_HP && taking_fire {
            if lb { -0.45 } else if rb { 0.45 } else { 0.0 }
        } else { 0.0 };
        return (1.0, side, false);
    }
    let need = taking_fire || rld_or_charge || hp_ratio < HP_ESC;
    if need && has_los {
        if lb { return (-0.20, -0.85, true); }
        if rb { return (-0.20, 0.85, true); }
    }
    let fwd = if dist > 820.0 { FWD_FAR } else { FWD_NEAR };
    (fwd, 0.0, false)
}

#[derive(Clone, Copy)]
struct Tel {
    x: f32, y: f32, vx: f32, vy: f32,
    hp: f32, hp0: f32, last_dmg: f32,
    ammo: f32, reload_t: f32, last_shot: f32, charge_start: f32,
    energy: f32, dash_cd: f32, dash_end: f32, dash_x: f32, dash_y: f32,
    shots: f32, hits: f32, dmg: f32, dashes: f32, doomed: bool,
    core_ready: bool, core_t: f32, melee_cd: f32,
}

impl Tel {
    fn new(x: f32, y: f32, c: &TitanCls) -> Tel {
        Tel { x, y, vx: 0.0, vy: 0.0, hp: c.hp + c.shield, hp0: c.hp + c.shield, last_dmg: -999.0,
              ammo: c.w.clip, reload_t: 0.0, last_shot: -9.0, charge_start: -1.0,
              energy: 100.0, dash_cd: 0.0, dash_end: 0.0, dash_x: 0.0, dash_y: 0.0,
              shots: 0.0, hits: 0.0, dmg: 0.0, dashes: 0.0, doomed: false,
              core_ready: core_on(), core_t: 0.0, melee_cd: 0.0 }
    }
    fn speed(&self) -> f32 { (self.vx * self.vx + self.vy * self.vy).sqrt() }
}

fn tstep(g: &Geom, u: &mut Tel, c: &TitanCls, tx: f32, ty: f32, t: f32, dt: f32,
         has_los: bool, rng: &mut impl FnMut() -> u64) -> (f32, f32) {
    let d = ((tx - u.x).powi(2) + (ty - u.y).powi(2)).sqrt().max(1.0);
    let ux = (tx - u.x) / d; let uy = (ty - u.y) / d;
    let hp_ratio = u.hp / c.hp;
    let taking_fire = t - u.last_dmg < 1.0;
    let rld = u.reload_t > 0.0 || (c.w.charge > 0.0 && u.charge_start > 0.0);
    let (lb, rb) = if d < 3000.0 { kite_cover_flags(g, u.x, u.y, tx, ty) } else { (false, false) };
    let (fwd, side, dodge_cover) = titan_move_vec(c.brawler, d, hp_ratio, taking_fire, rld, has_los, lb, rb);
    // 冲刺: 卡视野拉扯 (DLL: last_dodge >= 4.0) + 能量真值
    if dodge_cover && t >= u.dash_cd && t >= u.dash_end && u.energy >= c.dodge_drain {
        let sgn = if side < 0.0 { -1.0 } else { 1.0 };
        let ddx = -uy * sgn; let ddy = ux * sgn;
        let l = (ddx * ddx + ddy * ddy).sqrt().max(1e-3);
        u.dash_x = ddx / l; u.dash_y = ddy / l;
        u.dash_end = t + c.dodge_t;
        u.energy -= c.dodge_drain;
        u.dash_cd = t + DODGE_GAP.max(c.dodge_interval);
        u.dashes += 1.0;
    }
    if t < u.dash_end {
        u.vx = u.dash_x * c.dodge_v; u.vy = u.dash_y * c.dodge_v;
    } else {
        // 世界向量 = fwd*前 + side*右(perp: (-uy, ux) 为左 → 右是 (uy, -ux))
        let wx = fwd * ux + side * uy;
        let wy = fwd * uy - side * ux;
        let wl = (wx * wx + wy * wy).sqrt();
        if wl > 1e-3 {
            let (nx, ny) = (wx / wl, wy / wl);
            let wishspeed = c.sprint * wl.min(1.0);
            let cur = u.vx * nx + u.vy * ny;
            let add = wishspeed - cur;
            if add > 0.0 {
                let a = (c.accel * dt).min(add);
                u.vx += nx * a; u.vy += ny * a;
            } else { // 需要减速 (fwd=0.30 时 wishspeed < 当前速度)
                let dec = (-add).min(c.accel * dt);
                u.vx += nx * dec; u.vy += ny * dec;
            }
        }
    }
    let nx = u.x + u.vx * dt; let ny = u.y + u.vy * dt;
    if walkable(g, u.x, u.y, nx, ny) { u.x = nx; u.y = ny; }
    else if walkable(g, u.x, u.y, nx, u.y) { u.x = nx; u.vy = 0.0; }
    else if walkable(g, u.x, u.y, u.x, ny) { u.y = ny; u.vx = 0.0; }
    else { u.vx = 0.0; u.vy = 0.0; }
    if t >= u.dash_end + c.dodge_delay { u.energy = (u.energy + c.regen * dt).min(100.0); }
    // 近战冷却: 拳 melee_attack_animtime 0.8 / 剑 0.9 (原实现每帧可打 → 500*60 dps 失真)
    let want_melee = d < MELEE_DIST && t >= u.melee_cd;
    if want_melee { u.melee_cd = t + c.melee_cd; }
    let _ = rng;
    (d, if want_melee { 1.0 } else { 0.0 })
}

fn tfire_titan(u: &mut Tel, c: &TitanCls, d: f32, tgt_speed: f32, sk: f32, t: f32,
               has_los: bool, rng: &mut impl FnMut() -> u64) -> f32 {
    let w = &c.w;
    if w.charge > 0.0 {
        if !has_los { u.charge_start = -1.0; return 0.0; }
        if u.charge_start < 0.0 { u.charge_start = t; return 0.0; }
        let mc = if d < 480.0 { 0.55 } else { 1.65 };   // enforce_northstar_railgun_charge
        if t - u.charge_start < mc { return 0.0; }
    }
    if u.reload_t > 0.0 { if t >= u.reload_t { u.reload_t = 0.0; u.ammo = w.clip; } return 0.0; }
    if u.ammo <= 0.0 { u.reload_t = t + w.reload; return 0.0; }
    if t - u.last_shot < 1.0 / w.rof { return 0.0; }
    u.last_shot = t; u.ammo -= w.aps; u.shots += 1.0;
    if w.charge > 0.0 { u.charge_start = t; }
    let ph = phit_big(d, w.spread, tgt_speed, sk);
    if rf(rng) < ph {
        u.hits += 1.0;
        let dmg = w.bolts * (if d <= w.near_d { w.dmg_tn + w.splash_t } else { w.dmg_tf + w.splash_t });
        u.dmg += dmg;
        return dmg;
    }
    0.0
}

fn tfire_pilot(u: &mut Tel, c: &TitanCls, d: f32, tgt_speed: f32, sk: f32, t: f32,
               has_los: bool, rng: &mut impl FnMut() -> u64) -> f32 {
    let w = &c.w;
    if w.charge > 0.0 {
        if !has_los { u.charge_start = -1.0; return 0.0; }
        if u.charge_start < 0.0 { u.charge_start = t; return 0.0; }
        let mc = if d < 480.0 { 0.55 } else { 1.65 };
        if t - u.charge_start < mc { return 0.0; }
    }
    if u.reload_t > 0.0 { if t >= u.reload_t { u.reload_t = 0.0; u.ammo = w.clip; } return 0.0; }
    if u.ammo <= 0.0 { u.reload_t = t + w.reload; return 0.0; }
    if t - u.last_shot < 1.0 / w.rof { return 0.0; }
    u.last_shot = t; u.ammo -= w.aps; u.shots += 1.0;
    if w.charge > 0.0 { u.charge_start = t; }
    let ph = phit_small(d, w.spread, tgt_speed, sk);
    if rf(rng) < ph {
        u.hits += 1.0;
        let dmg = w.bolts * (if d <= w.near_d { w.dmg_pn + w.splash_p } else { w.dmg_pf + w.splash_p });
        u.dmg += dmg;
        return dmg;
    }
    0.0
}

pub fn tid_of(c: &TitanCls) -> usize {
    for i in 0..7 { if TITANS[i].name == c.name { return i; } }
    0
}

fn local_cover(g: &Geom, x: f32, y: f32) -> f32 {
    // pick_best_cover 的可行性代理: 8 向 × 120u 是否有断线点
    let mut n = 0.0; let mut tot = 0.0;
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::FRAC_PI_4;
        let (sy, cy) = a.sin_cos();
        for dist in [COVER_DIST, 240.0] {
            tot += 1.0;
            if !los(g, x, y, x + cy * dist, y + sy * dist) { n += 1.0; }
        }
    }
    n / tot
}

#[derive(Clone, Copy, Default)]
pub struct TDRes {
    pub win: u8, pub ttk: f32, pub d0: f32,
    pub ha: f32, pub sa: f32, pub hb: f32, pub sb: f32, pub da: f32,
    pub dsha: f32, pub dshb: f32, pub dooma: f32, pub doomb: f32,
}

pub fn titan_duel(g: &Geom, keys: &[(i32, i32)], ca: &TitanCls, cb: &TitanCls,
                  ska: f32, skb: f32, rng: &mut impl FnMut() -> u64) -> Option<TDRes> {
    let (pa, pb) = pick_pair(g, keys, rng, 600.0, 2600.0)?;
    let mut a = Tel::new(pa.0, pa.1, ca);
    let mut b = Tel::new(pb.0, pb.1, cb);
    let d0 = ((pa.0 - pb.0).powi(2) + (pa.1 - pb.1).powi(2)).sqrt();
    let cgate = core_dist_gate(); let hgate = core_hp_gate();
    let mut t = 0.0f32;
    let mut vis = true; let mut next_vis = 0.0f32;
    let mut win = 2u8; let mut t_ttk = 0.0f32;
    while t < 60.0 {
        t += DT;
        if t >= next_vis { next_vis = t + 0.10; vis = los(g, a.x, a.y, b.x, b.y); }
        let (d, melee_a) = tstep(g, &mut a, ca, b.x, b.y, t, DT, vis, rng);
        let (_, melee_b) = tstep(g, &mut b, cb, a.x, a.y, t, DT, vis, rng);
        if vis {
            // 核心: 有视线即放 (Core 表真值)
            for (u, c) in [(&mut a, 0usize), (&mut b, 1usize)] {
                let _ = (u, c);
            }
            if a.core_ready && d < cgate && a.hp <= hgate * a.hp0 && CORES[crate::titan::tid_of(ca)].dur + CORES[tid_of(ca)].burst > 0.0 {
                a.core_ready = false; a.core_t = CORES[tid_of(ca)].dur;
                b.hp -= CORES[tid_of(ca)].burst; b.last_dmg = t;
            }
            if b.core_ready && d < cgate && b.hp <= hgate * b.hp0 && CORES[tid_of(cb)].dur + CORES[tid_of(cb)].burst > 0.0 {
                b.core_ready = false; b.core_t = CORES[tid_of(cb)].dur;
                a.hp -= CORES[tid_of(cb)].burst; a.last_dmg = t;
            }
            if a.core_t > 0.0 {
                let dm = CORES[tid_of(ca)].dps * DT * phit_big(d, 0.0, 0.0, ska);
                b.hp -= dm; b.last_dmg = t; a.core_t -= DT;
            }
            if b.core_t > 0.0 {
                let dm = CORES[tid_of(cb)].dps * DT * phit_big(d, 0.0, 0.0, skb);
                a.hp -= dm; a.last_dmg = t; b.core_t -= DT;
            }
            let (sa_, sb_) = (a.speed(), b.speed());
            let da = tfire_titan(&mut a, ca, d, sb_, ska, t, vis, rng);
            if da > 0.0 { b.hp -= da; b.last_dmg = t; }
            let db = tfire_titan(&mut b, cb, d, sa_, skb, t, vis, rng);
            if db > 0.0 { a.hp -= db; a.last_dmg = t; }
            if melee_a > 0.5 {
                let add = if a.core_t > 0.0 { CORES[tid_of(ca)].melee_add } else { 0.0 };
                b.hp -= ca.melee_dmg + add; b.last_dmg = t;
            }
            if melee_b > 0.5 {
                let add = if b.core_t > 0.0 { CORES[tid_of(cb)].melee_add } else { 0.0 };
                a.hp -= cb.melee_dmg + add; a.last_dmg = t;
            }
        }
        for (u, c) in [(&mut a, ca), (&mut b, cb)] {
            if u.hp > 0.0 && t - u.last_dmg > TITAN_REGEN_DELAY && u.hp < u.hp0 {
                u.hp = (u.hp + c.hp * TITAN_REGEN_PCT / 100.0 * DT).min(u.hp0);
            }
            if !u.doomed && u.hp > 0.0 && u.hp <= c.doom { u.doomed = true; }
        }
        let (da_, db_) = (a.hp <= 0.0, b.hp <= 0.0);
        if da_ && db_ { win = if rf(rng) < 0.5 { 0 } else { 1 }; t_ttk = t; break; }   // 同帧双亡 → 掷硬币, 消除先手偏置
        if da_ { win = 1; t_ttk = t; break; }
        if db_ { win = 0; t_ttk = t; break; }
    }
    Some(TDRes { win, ttk: t_ttk, d0, ha: a.hits, sa: a.shots, hb: b.hits, sb: b.shots, da: a.dmg,
        dsha: a.dashes, dshb: b.dashes,
        dooma: if a.doomed { 1.0 } else { 0.0 }, doomb: if b.doomed { 1.0 } else { 0.0 } })
}

#[derive(Clone, Copy, Default)]
pub struct TpRes {
    pub win: u8, pub ttk: f32, pub d0: f32,
    pub shots_p: f32, pub hits_p: f32, pub dmg_p: f32,
    pub shots_t: f32, pub hits_t: f32, pub dmg_t: f32,
    pub doomed: f32, pub eject: f32,
    pub kill_gun: f32, pub kill_melee: f32,
    pub far_hit: f32, pub titan_dmg_frac: f32, pub dash_t: f32, pub exposed_frac: f32,
}

fn tp_hp0() -> f32 {
    use std::sync::OnceLock;
    static V: OnceLock<f32> = OnceLock::new();
    *V.get_or_init(|| std::env::var("MVSIM_TP_HP0").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0))
}

pub fn tp_duel(g: &Geom, keys: &[(i32, i32)], ct: &TitanCls, aw: &ATW, pilot_sk: f32, titan_sk: f32,
               acq: (f32, f32), rng: &mut impl FnMut() -> u64) -> Option<TpRes> {
    let (pt, pp) = pick_pair(g, keys, rng, 700.0, 2200.0)?;
    let mut tt = Tel::new(pt.0, pt.1, ct);
    tt.hp *= tp_hp0(); tt.hp0 = tt.hp;
    let mut px = pp.0; let mut py = pp.1;
    let d0 = ((pt.0 - pp.0).powi(2) + (pt.1 - pp.1).powi(2)).sqrt();
    let mut php = PILOT_HP;
    let mut ammo = aw.clip; let mut reload_until = 0.0f32; let mut plast = -9.0f32;
    let mut psh = 0.0; let mut phi = 0.0; let mut pdmg = 0.0;
    let mut kill_gun = 0.0; let mut kill_melee = 0.0; let mut far_hit = 0.0;
    let mut cmode = if local_cover(g, px, py) > 0.0 { 1u8 } else { 0u8 };
    let mut cover_until = 0.0f32; let mut cover_next = 0.0f32;
    let mut cx = px; let mut cy = py;
    let mut peek_next = 0.0f32; let mut peek_phase = 0u8;
    let mut pstrafe = 1.0f32; let mut pnext = 0.0f32;
    let mut exp_frames = 0.0f32; let mut frames = 0.0f32;
    let mut prev_exposed = true; let mut titan_ready = 0.0f32;
    let mut t = 0.0f32; let mut vis = true; let mut next_vis = 0.0f32;
    let mut win = 2u8; let mut ttk = 0.0f32;
    while t < 60.0 {
        t += DT; frames += 1.0;
        let d = ((tt.x - px).powi(2) + (tt.y - py).powi(2)).sqrt();
        if t >= next_vis { next_vis = t + 0.10; vis = los(g, tt.x, tt.y, px, py); }
        let (_, melee_t) = tstep(g, &mut tt, ct, px, py, t, DT, vis, rng);
        // ===== 铁驭: pilot_cover_tick 真实状态机 =====
        let hp_ratio = php / PILOT_HP;
        let need_escape = hp_ratio < P_ESC_HP || d < P_ESC_DIST;
        if need_escape {
            let target_open = los(g, cx, cy, tt.x, tt.y) || ((cx - tt.x).powi(2) + (cy - tt.y).powi(2)).sqrt() < 300.0;
            if t >= cover_next && (cmode == 0 || target_open) {
                cover_next = t + P_COVER_REEVAL;
                // pick_best_cover: 以"远离泰坦"为基准 8 向 × 260u, 选最远且能断线的点
                let away = (py - tt.y).atan2(px - tt.x);
                let mut best: Option<(f32, f32)> = None; let mut bests = f32::MIN;
                for k in 0..8 {
                    let a = away + (k as f32 - 3.5) * 0.45;
                    let nx = px + a.cos() * 260.0; let ny = py + a.sin() * 260.0;
                    if !walkable(g, px, py, nx, ny) { continue; }
                    if los(g, nx, ny, tt.x, tt.y) { continue; }
                    let sc = ((nx - tt.x).powi(2) + (ny - tt.y).powi(2)).sqrt();
                    if sc > bests { bests = sc; best = Some((nx, ny)); }
                }
                match best {
                    Some((nx, ny)) => { cx = nx; cy = ny; cmode = if d < P_NEAR_ORBIT { 2 } else { 1 }; }
                    None => { cmode = 0; }
                }
                cover_until = t + P_COVER_HOLD;
            }
        } else if cmode != 0 {
            if hp_ratio >= P_PEEK_HP && cmode == 1 && t >= cover_until {
                cmode = 3; cover_until = t + P_PEEK_MODE_HOLD;
                peek_next = t + P_PEEK_FIRST; peek_phase = 0;
            } else if t >= cover_until { cmode = 0; }
        }
        if cmode == 3 && t >= peek_next {
            peek_phase = if peek_phase == 0 { 1 } else { 0 };
            peek_next = t + if peek_phase == 0 { 0.38 + rf(rng) * 0.27 } else { 0.65 + rf(rng) * 0.40 };
        }
        let in_cover = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() < 60.0;
        let exposed = match cmode { 1 | 2 => !in_cover, 3 => peek_phase == 0, _ => true };
        if exposed { exp_frames += 1.0; }
        if exposed && !prev_exposed {
            titan_ready = t + acq.0 + rf(rng) * (acq.1 - acq.0);   // 真实 preset 反应时间
        }
        prev_exposed = exposed;
        // 铁驭位移: 掩体模式跑向掩体点(60u 到位), 否则露头抖步
        if (cmode == 1 || cmode == 2) {
            let dx = cx - px; let dy = cy - py;
            let l = (dx * dx + dy * dy).sqrt();
            if l > 1.0 {
                let nx = px + dx / l * PILOT_EVADE * DT; let ny = py + dy / l * PILOT_EVADE * DT;
                if walkable(g, px, py, nx, ny) { px = nx; py = ny; }
            }
        }
        // 铁驭位移: 露头时横向抖步 (sprint 260, DLL mv policy 的 strafe)
        if exposed {
            if t >= pnext { pstrafe = -pstrafe; pnext = t + 0.28 + rf(rng) * 0.35; }
            let ang = (py - tt.y).atan2(px - tt.x) + 1.5708 * pstrafe;
            let (sy, cy) = ang.sin_cos();
            let nx = px + cy * PILOT_EVADE * DT; let ny = py + sy * PILOT_EVADE * DT;
            if walkable(g, px, py, nx, ny) { px = nx; py = ny; }
            else if walkable(g, px, py, nx, py) { px = nx; }
            else if walkable(g, px, py, px, ny) { py = ny; }
        }
        // 露头时铁驭按真值武器开火
        if exposed && vis {
            if t >= reload_until && ammo <= 0.0 { reload_until = t + aw.reload; ammo = aw.clip; }
            if t >= reload_until && ammo > 0.0 && t - plast >= 1.0 / aw.rof && t - plast >= aw.charge {
                plast = t; ammo -= 1.0; psh += 1.0;
                let ph = phit_big(d, aw.spread, tt.speed(), pilot_sk);
                if rf(rng) < ph {
                    phi += 1.0;
                    let dmg = if d <= aw.near_d { aw.dmg_tn } else if d <= aw.far_d { aw.dmg_tf } else { aw.dmg_tf * 0.5 };
                    if d > 4000.0 { far_hit = 1.0; }
                    pdmg += dmg; tt.hp -= dmg; tt.last_dmg = t;
                }
            }
        }
        // 泰坦只在"铁驭露头 + 有视线 + 反应时间已过"时才可能打中
        if exposed && vis && php > 0.0 && t >= titan_ready {
            let (dm, _) = (tfire_pilot(&mut tt, ct, d, PILOT_SPRINT, titan_sk, t, vis, rng), 0.0);
            if dm > 0.0 { php -= dm; if php <= 0.0 { kill_gun = 1.0; } }
        }
        if exposed && melee_t > 0.5 && php > 0.0 { php -= ct.melee_dmg; if php <= 0.0 { kill_melee = 1.0; } }
        if tt.hp > 0.0 && t - tt.last_dmg > TITAN_REGEN_DELAY && tt.hp < tt.hp0 {
            tt.hp = (tt.hp + ct.hp * TITAN_REGEN_PCT / 100.0 * DT).min(tt.hp0);
        }
        if !tt.doomed && tt.hp > 0.0 && tt.hp <= ct.doom { tt.doomed = true; }
        if tt.hp <= 0.0 { win = 0; ttk = t; break; }
        if php <= 0.0 { win = 1; ttk = t; break; }
        let _ = (&mut pstrafe, &mut pnext);
    }
    Some(TpRes { win, ttk, d0, shots_p: psh, hits_p: phi, dmg_p: pdmg,
        shots_t: tt.shots, hits_t: tt.hits, dmg_t: tt.dmg,
        doomed: if tt.doomed { 1.0 } else { 0.0 },
        eject: if tt.doomed && win == 0 { 1.0 } else { 0.0 },
        kill_gun, kill_melee, far_hit,
        titan_dmg_frac: (1.0 - tt.hp.max(0.0) / tt.hp0).clamp(0.0, 1.0),
        dash_t: tt.dashes, exposed_frac: exp_frames / frames.max(1.0) })
}

const PRESET_SK: [f32; 3] = [1.18, 0.85, 0.72];   // sweaty_human_preset_v6.1.rs fire_cone_scale (SweatyAce/Veteran/Casual)
const PRESET_ACQ: [(f32, f32); 3] = [(0.24, 0.36), (0.14, 0.21), (0.09, 0.14)];

pub fn titan_tt_batch(dir: &str, maps: &[String], reps: usize, sk_tier: usize) {
    let sk = PRESET_SK[sk_tier.min(2)];
    let t0 = std::time::Instant::now();
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        std::thread::spawn(move || -> (String, Vec<[f32; 12]>) {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
            let mut seed: u64 = 0x7171 ^ (m.len() as u64) * 7919 + m.bytes().fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let mut out = vec![[0.0f32; 12]; 49];
            for i in 0..7 { for j in 0..7 {
                for _ in 0..reps {
                    let mut got = None;
                    for _ in 0..50 { if let Some(x) = titan_duel(&g, &keys, &TITANS[i], &TITANS[j], sk, sk, &mut rng) { got = Some(x); break; } }
                    let Some(r) = got else { continue };
                    let o = &mut out[i * 7 + j];
                    o[0] += 1.0;
                    match r.win { 0 => { o[1] += 1.0; }, 1 => { o[2] += 1.0; }, _ => { o[3] += 1.0; } }
                    o[4] += r.ttk; o[5] += r.d0; o[6] += r.ha / r.sa.max(1.0); o[7] += r.hb / r.sb.max(1.0);
                    o[8] += r.da; o[9] += r.dshb; o[10] += r.dsha; o[11] += r.dooma;
                }
            }}
            (m, out)
        })
    }).collect();
    let mut tot = vec![[0.0f32; 12]; 49];
    for h in handles { if let Ok((_, v)) = h.join() { for k in 0..49 { for c in 0..12 { tot[k][c] += v[k][c]; } } } }
    let n: f32 = tot.iter().map(|o| o[0]).sum();
    println!("=== 泰坦 vs 泰坦 (真值+DLL策略): {} 图 × 49 对 × {} 轮 = {:.0} 场单挑 (真实几何, 60s 上限) 用时 {:.1}s ===",
        maps.len(), reps, n, t0.elapsed().as_secs_f32());
    println!("对泰坦甲命中率均值: A {:.1}%  B {:.1}%",
        100.0 * tot.iter().map(|o| o[6]).sum::<f32>() / n.max(1.0),
        100.0 * tot.iter().map(|o| o[7]).sum::<f32>() / n.max(1.0));
    println!("{:<10} {:<10} {:>6} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7}", "A", "B", "A胜%", "平", "TTK", "A命中%", "B命中%", "A伤害", "A冲刺", "A doom%");
    for i in 0..7 { for j in 0..7 {
        let o = tot[i * 7 + j];
        if o[0] <= 0.0 { continue; }
        let dec = o[1] + o[2];
        println!("{:<10} {:<10} {:>6.1}% {:>7.0} {:>7.2}s {:>7.1}% {:>7.1}% {:>7.0} {:>7.2} {:>7.1}%",
            TITANS[i].name, TITANS[j].name,
            if dec > 0.0 { 100.0 * o[1] / dec } else { 0.0 }, o[3],
            if dec > 0.0 { o[4] / dec } else { 0.0 },
            100.0 * o[6] / o[0], 100.0 * o[7] / o[0], o[8] / o[0], o[10] / o[0], 100.0 * o[11] / o[0]);
    }}
}

pub fn titan_tp_batch(dir: &str, maps: &[String], reps: usize) {
    let t0 = std::time::Instant::now();
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        std::thread::spawn(move || -> Vec<[f32; 20]> {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
            let mut seed: u64 = 0x9E37 ^ (m.len() as u64) * 104729 + m.bytes().fold(0u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let mut out = vec![[0.0f32; 20]; 105];
            for ti in 0..7 { for ai in 0..5 { for si in 0..3 {
                for _ in 0..reps {
                    let mut got = None;
                    for _ in 0..50 { if let Some(x) = tp_duel(&g, &keys, &TITANS[ti], &AT_WEAPONS[ai], PRESET_SK[si], PRESET_SK[si], PRESET_ACQ[si], &mut rng) { got = Some(x); break; } }
                    let Some(r) = got else { continue };
                    let o = &mut out[(ti * 5 + ai) * 3 + si];
                    o[0] += 1.0;
                    match r.win { 0 => o[1] += 1.0, 1 => o[2] += 1.0, _ => o[3] += 1.0 }
                    o[4] += r.ttk; o[5] += r.d0;
                    o[6] += r.hits_p / r.shots_p.max(1.0); o[7] += r.dmg_p;
                    o[8] += r.hits_t / r.shots_t.max(1.0); o[9] += r.dmg_t;
                    o[10] += r.doomed; o[11] += r.eject;
                    o[12] += r.kill_gun; o[13] += r.kill_melee;
                    o[15] += r.far_hit; o[16] += r.titan_dmg_frac; o[17] += r.dash_t; o[18] += r.exposed_frac;
                }
            }}}
            out
        })
    }).collect();
    let mut tot = vec![[0.0f32; 20]; 105];
    for h in handles { if let Ok(v) = h.join() { for k in 0..105 { for c in 0..20 { tot[k][c] += v[k][c]; } } } }
    let n: f32 = tot.iter().map(|o| o[0]).sum();
    println!("=== 泰坦 vs 铁驭 (真值+DLL策略): {} 图 × 7 泰坦 × 5 反泰坦武器 × 3 档 × {} 轮 = {:.0} 场 用时 {:.1}s ===",
        maps.len(), reps, n, t0.elapsed().as_secs_f32());
    println!("{:<10} {:<13} {:>3} {:>7} {:>7} {:>7} {:>9} {:>9} {:>8} {:>8} {:>7} {:>7} {:>7} {:>7}",
        "泰坦", "铁驭武器", "档", "反泰坦%", "僵局", "TTK", "铁驭命中%", "泰坦命中%", "铁驭伤害", "泰坦伤害", "doom%", "弹射%", "近战杀%", "露头%");
    for ti in 0..7 { for ai in 0..5 { for si in 0..3 {
        let o = tot[(ti * 5 + ai) * 3 + si];
        if o[0] <= 0.0 { continue; }
        let dec = o[1] + o[2];
        println!("{:<10} {:<13} {:>3} {:>6.1}% {:>7.0} {:>7.2}s {:>8.1}% {:>8.1}% {:>8.0} {:>8.0} {:>6.1}% {:>6.1}% {:>6.1}% {:>6.1}%",
            TITANS[ti].name, AT_WEAPONS[ai].name, si,
            if dec > 0.0 { 100.0 * o[1] / dec } else { 0.0 }, o[3],
            if dec > 0.0 { o[4] / dec } else { 0.0 },
            100.0 * o[6] / o[0], 100.0 * o[8] / o[0], o[7] / o[0], o[9] / o[0],
            100.0 * o[10] / o[0], 100.0 * o[11] / o[0], 100.0 * o[13] / o[0], 100.0 * o[18] / o[0]);
    }}}
}

pub fn titan_rare(dir: &str, maps: &[String], n_total: u64) {
    let t0 = std::time::Instant::now();
    let threads = 16usize;
    let per = (n_total / threads as u64).max(1);
    let maps: Vec<String> = maps.to_vec();
    let dir2 = dir.to_string();
    let handles: Vec<_> = (0..threads).map(|th| {
        let maps = maps.clone(); let dir = dir2.clone();
        std::thread::spawn(move || -> Vec<f64> {
            let mut geoms: Vec<(Geom, Vec<(i32, i32)>)> = vec![];
            for m in maps.iter() {
                let g = Geom::load(&format!("{}/{}.geom.txt", &dir, m));
                let keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
                geoms.push((g, keys));
            }
            let mut seed: u64 = 0x5EED ^ ((th as u64) + 1).wrapping_mul(0x9E3779B97F4A7C15);
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let mut c = vec![0f64; 24];
            for _ in 0..per {
                let gi = (rng() as usize) % geoms.len();
                let (g, keys) = &geoms[gi];
                let ti = (rng() as usize) % 7;
                let ai = (rng() as usize) % 5;
                let si = (rng() as usize) % 3;
                let mut got = None;
                for _ in 0..50 { if let Some(x) = tp_duel(g, keys, &TITANS[ti], &AT_WEAPONS[ai], PRESET_SK[si], PRESET_SK[si], PRESET_ACQ[si], &mut rng) { got = Some(x); break; } }
                let Some(r) = got else { continue };
                c[0] += 1.0;
                match r.win { 0 => c[1] += 1.0, 1 => c[2] += 1.0, _ => c[3] += 1.0 }
                if r.doomed > 0.5 { c[4] += 1.0; }
                if r.eject > 0.5 { c[5] += 1.0; }
                if r.kill_melee > 0.5 { c[6] += 1.0; }
                if r.kill_gun > 0.5 { c[7] += 1.0; }
                if r.far_hit > 0.5 { c[8] += 1.0; }
                if r.win == 1 && r.dmg_p <= 0.0 { c[9] += 1.0; }
                if r.win == 1 && r.hits_p < 0.5 { c[10] += 1.0; }
                if r.doomed > 0.5 && r.win == 0 { c[11] += 1.0; }
                if r.shots_p > 0.0 && r.hits_p / r.shots_p < 0.2 { c[12] += 1.0; }
                if r.shots_t > 0.0 && r.hits_t / r.shots_t < 0.1 { c[13] += 1.0; }
                if r.win == 0 && r.ttk < 2.0 { c[14] += 1.0; }
                if r.win == 1 && r.ttk < 3.0 { c[15] += 1.0; }
                if r.ttk > 0.0 { c[17] += r.ttk as f64; }
                if r.win == 0 && r.doomed > 0.5 { c[18] += 1.0; }
                if r.win == 1 && r.kill_melee > 0.5 && r.ttk < 5.0 { c[19] += 1.0; }
                c[20] += r.exposed_frac as f64;
            }
            c
        })
    }).collect();
    let mut c = vec![0f64; 24];
    for h in handles { if let Ok(v) = h.join() { for i in 0..24 { c[i] += v[i]; } } }
    let n = c[0].max(1.0);
    println!("=== 泰坦 vs 铁驭 极小概率事件专项: {:.0} 场 (23 图随机, 7 泰坦 × 5 反泰坦武器 × 3 档 preset) 用时 {:.1}s ===", n, t0.elapsed().as_secs_f32());
    let names = [
        (1, "铁驭杀泰坦(反泰坦成功)"), (2, "泰坦杀铁驭"), (3, "僵局(60s)"), (4, "泰坦进 doom"), (5, "doom 后弹射存活"),
        (6, "泰坦近战杀铁驭"), (7, "泰坦枪杀铁驭"), (8, "铁驭 >4000u 命中"), (9, "泰坦 0 伤杀铁驭"),
        (10, "泰坦完胜(铁驭 0 命中)"), (11, "doom 后被杀死"), (12, "铁驭命中 <20% 场次"), (13, "泰坦命中 <10% 场次"),
        (14, "铁驭 2s 内反杀"), (15, "泰坦 3s 内杀铁驭"), (19, "泰坦 5s 内近战杀铁驭"),
    ];
    for (i, nm) in names.iter() {
        println!("  {:<24} {:>10.0} 次  概率 {:>10.5}%  1/{:.0}", nm, c[*i], 100.0 * c[*i] / n, if c[*i] > 0.0 { n / c[*i] } else { f64::INFINITY });
    }
    if c[4] > 0.0 { println!("  doom 后被杀死占 doom 场次 {:.1}%", 100.0 * c[18] / c[4]); }
    println!("  平均 TTK (有胜负): {:.2}s   平均露头占比: {:.1}%", c[17] / (c[1] + c[2]).max(1.0), 100.0 * c[20] / n);
}
