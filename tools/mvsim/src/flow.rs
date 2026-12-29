// ============ 16 人全流程对局: 铁驭 + 泰坦 + 小兵, 4 种模式 (真值见注释) ============
use super::{Geom, los, cell, CELL};
use super::titan::{TITANS, AT_WEAPONS, phit_big, phit_small};
use super::WEAPON_DECK;

const PRESET_CONE: f32 = 0.72;   // 已上线默认 preset (SweatyAce) fire_cone_scale
const BASE_SIGMA: f32 = 2.2;     // match_sim 在线上线口径

pub const GRUNT_HP: f32 = 50.0;            // scripts/aisettings/npc_soldier.txt Health [$mp] 50
pub const SCORE_PILOT: f32 = 5.0;          // sh_gamemode_aitdm.nut SetupScoreEventForAITDM("KillPilot", 5)
pub const SCORE_GRUNT: f32 = 1.0;          // ... "KillGrunt", 1
pub const SCORE_SPECTRE: f32 = 1.0;        // ... "KillSpectre", 1
pub const SCORE_STALKER: f32 = 1.0;        // ... "KillStalker", 1
pub const SCORE_TITAN: f32 = 10.0;         // ... "KillTitan", 10
pub const TITAN_BUILD_TIME: f32 = 180.0;   // titan_base.set titan_build_time 180
pub const AT_TIER3_MIN_SIZE: f32 = 8.0;    // 全图尺寸判定(小图不打 8v8)
pub const PILOT_SP: f32 = 260.0;
pub const PILOT_HP: f32 = 100.0;

#[derive(Clone, Copy)]
pub struct Mode {
    pub name: &'static str,
    pub tickets: f32,      // 0 = 无上限(纯计时)
    pub minions: bool,
    pub titans: bool,
    pub start_titan: bool,
    pub respawn: bool,
}

pub const MODES: [Mode; 4] = [
    Mode { name: "attrition", tickets: 500.0, minions: true, titans: true, start_titan: false, respawn: true },
    Mode { name: "pvp", tickets: 0.0, minions: false, titans: false, start_titan: false, respawn: true },
    Mode { name: "titanbrawl", tickets: 0.0, minions: false, titans: true, start_titan: true, respawn: true },
    Mode { name: "lts", tickets: 0.0, minions: false, titans: true, start_titan: true, respawn: false },
];

#[derive(Clone, Copy)]
struct FBot {
    x: f32, y: f32, team: u8, hp: f32, is_titan: bool, ti: usize, ai: usize,
    meter: f32, dead_until: f32, kills: f32, deaths: f32, tkills: f32, tgt: i32, tgt_at: f32, w: usize,
}

fn rf(rng: &mut impl FnMut() -> u64) -> f32 { (rng() % 1_000_000) as f32 / 1_000_000.0 }

pub struct FlowOut { pub a: f32, pub b: f32, pub ka: f32, pub kb: f32, pub tka: f32, pub tkb: f32, pub ga: f32, pub gb: f32, pub tup_a: f32, pub tup_b: f32, pub dur: f32 }

pub fn flow_match(g: &Geom, keys: &[(i32, i32)], md: &Mode, dur: f32, rng: &mut impl FnMut() -> u64) -> FlowOut {
    let mut bots: Vec<FBot> = (0..16).map(|i| {
        let k = keys[(rng() as usize) % keys.len()];
        let ti = (rng() as usize) % 7; let ai = (rng() as usize) % 5;
        let is_titan = md.start_titan;
        FBot { x: k.0 as f32 * CELL + 15.0, y: k.1 as f32 * CELL + 15.0, team: if i < 8 { 0 } else { 1 },
               hp: if is_titan { TITANS[ti].hp + TITANS[ti].shield } else { PILOT_HP }, is_titan, ti, ai,
               meter: 0.0, dead_until: 0.0, kills: 0.0, deaths: 0.0, tkills: 0.0, tgt: -1, tgt_at: 0.0, w: (rng() as usize) % WEAPON_DECK.len() }
    }).collect();
    // 小兵: (x, y, hp, team_of_last_hit)
    let mut minions: Vec<(f32, f32, f32)> = vec![];
    let mut wave = 0usize;
    let (mut a, mut b) = (0.0f32, 0.0f32);
    let (mut ka, mut kb, mut tka, mut tkb, mut ga, mut gb) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let (mut tup_a, mut tup_b) = (0.0f32, 0.0f32);
    let dt = 0.1f32;
    let mut t = 0.0f32;
    while t < dur {
        t += dt;
        // ---- 小兵波次 (sh_gamemode_at.nut: AddATWave(45.0, npc_soldier 32/活 8, ..., 75.0 ...)) ----
        if md.minions {
            if wave == 0 && t >= 45.0 { for _ in 0..8 { let k = keys[(rng() as usize) % keys.len()]; minions.push((k.0 as f32 * CELL + 15.0, k.1 as f32 * CELL + 15.0, GRUNT_HP)); } wave = 1; }
            if wave == 1 && t >= 75.0 { for _ in 0..12 { let k = keys[(rng() as usize) % keys.len()]; minions.push((k.0 as f32 * CELL + 15.0, k.1 as f32 * CELL + 15.0, GRUNT_HP)); } wave = 2; }
        }
        for i in 0..16 {
            if bots[i].hp <= 0.0 {
                if md.respawn && t >= bots[i].dead_until {
                    let k = keys[(rng() as usize) % keys.len()];
                    bots[i].x = k.0 as f32 * CELL + 15.0; bots[i].y = k.1 as f32 * CELL + 15.0;
                    bots[i].hp = if md.start_titan { TITANS[bots[i].ti].hp + TITANS[bots[i].ti].shield } else { PILOT_HP };
                    bots[i].is_titan = md.start_titan;
                    bots[i].meter = 0.0;
                }
                continue;
            }
            if bots[i].is_titan { if bots[i].team == 0 { tup_a += dt; } else { tup_b += dt; } }
            // 泰坦条: titan_build_time 180s 满
            if md.titans && md.minions && !bots[i].is_titan {
                bots[i].meter += dt / TITAN_BUILD_TIME * 100.0;
                if bots[i].meter >= 100.0 {
                    bots[i].is_titan = true;
                    bots[i].hp = TITANS[bots[i].ti].hp + TITANS[bots[i].ti].shield;
                }
            }
            // 目标选择 (0.3s 一次)
            if t >= bots[i].tgt_at {
                bots[i].tgt_at = t + 0.3;
                let mut best = -1i32; let mut bd = f32::MAX;
                for j in 0..16 {
                    if bots[j].team == bots[i].team || bots[j].hp <= 0.0 || j == i { continue; }
                    let d = ((bots[j].x - bots[i].x).powi(2) + (bots[j].y - bots[i].y).powi(2)).sqrt();
                    if d < bd && d < 2600.0 && los(g, bots[i].x, bots[i].y, bots[j].x, bots[j].y) { bd = d; best = j as i32; }
                }
                bots[i].tgt = best;
            }
            // 移动: 朝目标 (无目标则朝中点)
            let (tx, ty) = if bots[i].tgt >= 0 { let j = bots[i].tgt as usize; (bots[j].x, bots[j].y) } else { (bots[i].x, bots[i].y) };
            let sp = if bots[i].is_titan { TITANS[bots[i].ti].sprint } else { PILOT_SP };
            let dx = tx - bots[i].x; let dy = ty - bots[i].y;
            let l = (dx * dx + dy * dy).sqrt();
            if l > 60.0 {
                let nx = bots[i].x + dx / l * sp * dt; let ny = bots[i].y + dy / l * sp * dt;
                if g.floor.contains_key(&cell(nx, ny)) && !g.walls.contains(&cell(nx, ny)) { bots[i].x = nx; bots[i].y = ny; }
            }
        }
        // ---- 交火 (连续 DPS 模型, 口径同上: phit = ang/(sigma*1.6)) ----
        for i in 0..16 {
            if bots[i].hp <= 0.0 || bots[i].tgt < 0 { continue; }
            let j = bots[i].tgt as usize;
            if bots[j].hp <= 0.0 { continue; }
            let d = ((bots[j].x - bots[i].x).powi(2) + (bots[j].y - bots[i].y).powi(2)).sqrt();
            let (dps, is_anti_titan) = if bots[i].is_titan && bots[j].is_titan {
                let w = &TITANS[bots[i].ti].w;
                let dmg = if d <= w.near_d { w.dmg_tn } else { w.dmg_tf };
                (w.rof * w.bolts * dmg * phit_big(d, w.spread, 1.0, PRESET_CONE), false)
            } else if bots[i].is_titan && !bots[j].is_titan {
                let w = &TITANS[bots[i].ti].w;
                let dmg = if d <= w.near_d { w.dmg_pn } else { w.dmg_pf };
                (w.rof * w.bolts * dmg * phit_small(d, w.spread, PILOT_SP, PRESET_CONE), false)
            } else if !bots[i].is_titan && bots[j].is_titan {
                let aw = &AT_WEAPONS[bots[i].ai];
                let dmg = if d <= aw.near_d { aw.dmg_tn } else if d <= aw.far_d { aw.dmg_tf } else { 0.0 };
                let rof = 1.0 / aw.charge.max(1.0 / aw.rof);
                (rof * dmg * phit_big(d, aw.spread, 1.0, PRESET_CONE), true)
            } else {
                // 铁驭 vs 铁驭: 用线上 match_sim 同口径 (WEAPON_DECK 20 把真值武器 + base_sigma 2.2 + preset 0.72)
                let w = &WEAPON_DECK[bots[i].w];
                let dmg = if d <= w.near_d { w.dmg_near } else if d <= w.far_d { w.dmg_far } else { 0.0 };
                if dmg <= 0.0 { (0.0, false) } else {
                    let sigma = BASE_SIGMA * PRESET_CONE + (PILOT_SP / 260.0) * 1.4;
                    let ang = (30.0 / d.max(50.0)).to_degrees();
                    let ph = (ang / (sigma * 1.6)).clamp(0.02, 0.92);
                    (w.fire_rate * dmg * ph, false)
                }
            };
            if dps > 0.0 {
                bots[j].hp -= dps * dt;
                if bots[j].hp <= 0.0 {
                    bots[j].deaths += 1.0; bots[j].dead_until = t + 2.5;
                    bots[i].kills += 1.0;
                    if bots[j].is_titan { bots[i].tkills += 1.0; if bots[i].team == 0 { a += SCORE_TITAN; tka += 1.0; } else { b += SCORE_TITAN; tkb += 1.0; } }
                    else { if bots[i].team == 0 { a += SCORE_PILOT; } else { b += SCORE_PILOT; } }
                    if bots[i].team == 0 { ka += 1.0; } else { kb += 1.0; }
                    if bots[i].is_titan && md.minions && !bots[j].is_titan { /* 泰坦杀铁驭不计额外分 */ }
                }
            }
        }
        // ---- 小兵清理: 附近 700u 内且 LOS 的机器人在 0.5s 内清掉 1 个 (grunt 50 hp) ----
        let mut mi = 0;
        while mi < minions.len() {
            let mut killed_by: i32 = -1;
            for i in 0..16 {
                if bots[i].hp <= 0.0 { continue; }
                let d = ((minions[mi].0 - bots[i].x).powi(2) + (minions[mi].1 - bots[i].y).powi(2)).sqrt();
                if d < 700.0 && los(g, bots[i].x, bots[i].y, minions[mi].0, minions[mi].1) { killed_by = i as i32; break; }
            }
            if killed_by >= 0 {
                // 击杀耗时: 50hp / 铁驭武器 ~200dps ≈ 0.25s → 每 0.5s 处理一个
                if rf(rng) < dt / 0.5 {
                    let i = killed_by as usize;
                    if bots[i].team == 0 { a += SCORE_GRUNT; ga += 1.0; } else { b += SCORE_GRUNT; gb += 1.0; }
                    minions.remove(mi);
                    continue;
                }
            }
            mi += 1;
        }
        if md.tickets > 0.0 && (a >= md.tickets || b >= md.tickets) { break; }
    }
    FlowOut { a, b, ka, kb, tka, tkb, ga, gb, tup_a, tup_b, dur: t }
}

pub fn flow_batch(dir: &str, maps: &[String], reps: usize, mode_idx: usize, dur: f32) {
    let md = MODES[mode_idx.min(3)];
    let t0 = std::time::Instant::now();
    let handles: Vec<_> = maps.iter().map(|m| {
        let m = m.clone(); let dir = dir.to_string();
        std::thread::spawn(move || -> [f32; 14] {
            let g = Geom::load(&format!("{}/{}.geom.txt", dir, &m));
            let keys: Vec<(i32, i32)> = g.floor.keys().copied().collect();
            let mut seed: u64 = 0xF10E ^ (m.len() as u64) * 7919 + m.bytes().fold(0u64, |x, y| x.wrapping_mul(31).wrapping_add(y as u64));
            let mut rng = move || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); seed >> 17 };
            let mut o = [0.0f32; 14];
            for _ in 0..reps {
                let r = flow_match(&g, &keys, &md, dur, &mut rng);
                o[0] += r.a; o[1] += r.b; o[2] += r.ka; o[3] += r.kb; o[4] += r.tka; o[5] += r.tkb;
                o[6] += r.ga; o[7] += r.gb; o[8] += r.tup_a; o[9] += r.tup_b; o[10] += 1.0; o[11] += r.dur;
                if r.a > r.b { o[12] += 1.0; } else if r.b > r.a { o[13] += 1.0; }
            }
            o
        })
    }).collect();
    let mut tot = [0.0f32; 14];
    for h in handles { if let Ok(v) = h.join() { for k in 0..14 { tot[k] += v[k]; } } }
    let n = tot[10].max(1.0);
    println!("=== 全流程对局 [{}]: {} 图 × {} 轮 = {:.0} 场 (8v8, {}s 上限) 用时 {:.1}s ===",
        md.name, maps.len(), reps, n, dur, t0.elapsed().as_secs_f32());
    println!("  每场均值: 比分 {:.1} : {:.1}   铁驭击杀 {:.1} : {:.1}   泰坦击杀 {:.1} : {:.1}   小兵 {:.1} : {:.1}",
        tot[0] / n, tot[1] / n, tot[2] / n, tot[3] / n, tot[4] / n, tot[5] / n, tot[6] / n, tot[7] / n);
    println!("  泰坦在场时长 (bot·s): A {:.0}  B {:.0}    平均对局时长 {:.1}s", tot[8] / n, tot[9] / n, tot[11] / n);
    println!("  按场次 A/B 胜率: {:.1}% / {:.1}%", 100.0 * tot[12] / n, 100.0 * tot[13] / n);
}
