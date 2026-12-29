// bp-ort v7.14 全局仇恨表: KD 连杀王 / 消耗战刷分王 (本局累计, 不衰减)
//
// 数据来源 (gnut token `px:idx:kills:deaths:score:team;`):
//   kills/deaths = tf2botKdKills/Deaths (引擎原生本局累计) → 天然「全局持续」, 不做时间衰减
//   score        = gnut GetPlayerGameStat(PGS_ASSAULT_SCORE) 引擎记分板真值 → 抓「刷分王」
//                  (消耗战 vpk sh_consts.gnut: grunt 10 / spectre 15 / stalker 20 /
//                   pilot 10(PILOT_MIN) / titan 50(TITAN_MIN) / super_spectre 50 /
//                   mega turret 50 / sentry 10 / boss 100 → 小兵也算分)
// 输出: threat_mult(idx) 1.0~1.9 乘数, 铁驭/泰坦目标打分统一乘 → KD 越高越挨集火
#![deny(clippy::unwrap_used, clippy::expect_used)]
use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::Mutex;

use super::basic_combat::script_aggro_hints;

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct PxHint {
    pub idx: usize,
    pub kills: i32,
    pub deaths: i32,
    pub score: i32,
    pub team: i32,
}

#[derive(Clone, Copy, Default, Debug)]
pub(super) struct ThreatRep {
    pub mult: f32,
    pub kd: f32,
    pub kills: i32,
    pub deaths: i32,
    pub score: i32,
    pub tag: u8, // bit0 = 连杀王 (高 KD) / bit1 = 刷分王 (高分)
}

struct G {
    t: f32,
    table: HashMap<usize, ThreatRep>,
    log_t: f32,
}

static GLOBAL: OnceLock<Mutex<G>> = OnceLock::new();

fn global() -> &'static Mutex<G> {
    GLOBAL.get_or_init(|| {
        Mutex::new(G {
            t: -999.0,
            table: HashMap::new(),
            log_t: -999.0,
        })
    })
}

pub(super) fn reset() {
    let mut g = global().lock();
    g.t = -999.0;
    g.table.clear();
    g.log_t = -999.0;
}

fn compute(hints: &[PxHint]) -> HashMap<usize, ThreatRep> {
    // 各队平均分 (刷分王 = 显著高于同队平均)
    let mut team_sum: HashMap<i32, (f32, f32)> = HashMap::new();
    for p in hints {
        let e = team_sum.entry(p.team).or_insert((0.0, 0.0));
        e.0 += p.score.max(0) as f32;
        e.1 += 1.0;
    }
    let mut out = HashMap::new();
    for p in hints {
        let kills = p.kills.max(0);
        let deaths = p.deaths.max(1);
        let kd = (kills as f32 / deaths as f32).clamp(0.0, 6.0);
        let mut mult = 1.0f32;
        let mut tag = 0u8;
        // 连杀王分档 (要有底数, 避免 1/0 就封王)
        if kills >= 8 && kd >= 3.0 {
            mult = 1.9;
            tag |= 1;
        } else if kills >= 6 && kd >= 2.2 {
            mult = 1.55;
            tag |= 1;
        } else if kills >= 4 && kd >= 1.5 {
            mult = 1.25;
            tag |= 1;
        }
        // 刷分王 (消耗战小兵也算分): 分数显著高于同队平均
        let (s, n) = team_sum.get(&p.team).copied().unwrap_or((0.0, 1.0));
        let avg = if n > 0.0 { s / n } else { 0.0 };
        // 门槛 100 = 10 个 grunt 或 2 个 titan (真值分值) + 高于同队平均 35%
        if p.score > 0 && p.score as f32 >= 100.0 && p.score as f32 >= avg * 1.35 {
            mult = mult.max(1.45);
            tag |= 2;
        }
        out.insert(
            p.idx,
            ThreatRep {
                mult,
                kd,
                kills,
                deaths: p.deaths.max(0),
                score: p.score,
                tag,
            },
        );
    }
    out
}

/// 0.35s 限频刷新全局仇恨表 + 判活串 `TF2BOT v7.14 bounty:`
pub(super) fn refresh(now: f32) {
    let mut g = global().lock();
    if now - g.t < 0.35 && g.t > 0.0 {
        return;
    }
    g.t = now;
    let hints = script_aggro_hints(now);
    g.table = compute(&hints.px);
    if now - g.log_t >= 2.0 {
        g.log_t = now;
        let top = g
            .table
            .iter()
            .max_by(|a, b| a.1.mult.total_cmp(&b.1.mult))
            .map(|(id, r)| {
                format!(
                    "{}:mult={:.2}:kd={:.2}:k={}:d={}:score={}:tag={}",
                    id, r.mult, r.kd, r.kills, r.deaths, r.score, r.tag
                )
            })
            .unwrap_or_else(|| "-".to_string());
        let hot = g.table.values().filter(|r| r.tag != 0).count();
        log::info!("TF2BOT v7.14 bounty: n={} hot={} top={}", g.table.len(), hot, top);
    }
}

/// 该敌人当前的仇恨乘数 (1.0 = 普通人; 1.25~1.9 = 连杀王/刷分王)
pub(super) fn threat_mult(idx: usize, now: f32) -> f32 {
    refresh(now);
    let g = global().lock();
    g.table.get(&idx).map(|r| r.mult).unwrap_or(1.0)
}

/// 该敌人的 (mult, tag) —— 给判活/日志用
pub(super) fn threat_info(idx: usize, now: f32) -> (f32, u8) {
    refresh(now);
    let g = global().lock();
    g.table.get(&idx).map(|r| (r.mult, r.tag)).unwrap_or((1.0, 0))
}
