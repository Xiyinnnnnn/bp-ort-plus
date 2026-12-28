// bp-ort v5.8 — 团队共享公开战报追踪器（无透视，只读真人也能看到的 Kill Feed）
// 功能：识别捞薯条/连杀王（制裁对象）、记录个人复仇目标、统计各进攻路线阵亡热度。

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntityId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaneId {
    Left,
    Mid,
    Right,
    Flank,
}

#[derive(Debug, Clone, Copy)]
pub struct KillFeedEvent {
    pub now: f32,
    pub killer: EntityId,
    pub killer_team: i32,
    pub victim: EntityId,
    pub victim_team: i32,
    pub victim_is_pilot: bool,
    pub victim_is_titan: bool,
    pub victim_is_grunt: bool,
    /// 阵亡发生的大致路线（按地图区域映射即可）
    pub lane: LaneId,
    /// 公开战报里偶尔可见的大致交战位置（用于路线学习/绕后，不作透视锁头）
    pub event_pos: [f32; 3],
}

#[derive(Debug, Clone, Default)]
pub struct EnemyReputation {
    pub recent_pilot_titan_kills: f32, // 随时间衰减
    pub recent_grunt_kills: f32,
    pub last_kill_time: f32,
    pub last_seen_lane: Option<LaneId>,
    pub last_known_pos: Option<[f32; 3]>,
}

#[derive(Debug, Clone, Default)]
pub struct KillfeedTracker {
    pub team_id: i32,
    pub enemies: HashMap<EntityId, EnemyReputation>,
    /// victim_id -> (killer_id, expire_time) 个人复仇记忆
    pub revenge_map: HashMap<EntityId, (EntityId, f32)>,
    /// 各路线的友军阵亡热度（越高越说明这条线在被对面架枪/捞薯条）
    pub lane_death_heat: HashMap<LaneId, f32>,
    /// 个人在各路线的最近阵亡次数（(bot, lane) -> decaying heat）
    pub personal_lane_deaths: HashMap<(EntityId, LaneId), f32>,
    pub last_decay_time: f32,
}

impl KillfeedTracker {
    pub fn new(team_id: i32) -> Self {
        Self {
            team_id,
            last_decay_time: 0.0,
            ..Default::default()
        }
    }

    /// 每秒调用一次或每次查询前调用：衰减过期战报热度
    pub fn decay(&mut self, now: f32) {
        let dt = (now - self.last_decay_time).max(0.0);
        if dt < 0.25 {
            return;
        }
        self.last_decay_time = now;

        // 半衰期约 45s：足够记住这一波连杀王，也不会全场死咬不放
        let k_kill = (-dt / 45.0).exp();
        let k_lane = (-dt / 38.0).exp();

        for rep in self.enemies.values_mut() {
            rep.recent_pilot_titan_kills *= k_kill;
            rep.recent_grunt_kills *= k_kill;
        }
        for heat in self.lane_death_heat.values_mut() {
            *heat *= k_lane;
        }
        for heat in self.personal_lane_deaths.values_mut() {
            *heat *= k_lane;
        }
        self.revenge_map.retain(|_, (_, exp)| *exp > now);
    }

    /// 每次击杀播报发生时调用
    pub fn on_kill(&mut self, ev: KillFeedEvent) {
        self.decay(ev.now);

        if ev.killer_team != self.team_id {
            // 敌方击杀：记入其战报威胁/捞薯条评分
            let rep = self.enemies.entry(ev.killer).or_default();
            if ev.victim_is_titan {
                rep.recent_pilot_titan_kills += 1.8;
            } else if ev.victim_is_pilot {
                rep.recent_pilot_titan_kills += 1.0;
            } else if ev.victim_is_grunt {
                rep.recent_grunt_kills = (rep.recent_grunt_kills + 0.25).min(4.0);
            }
            rep.last_kill_time = ev.now;
            rep.last_seen_lane = Some(ev.lane);
            rep.last_known_pos = Some(ev.event_pos);

            // 若死的是己方铁驭/泰坦：增加路线阵亡热度 + 记录复仇目标（保留 90s）
            if ev.victim_team == self.team_id && (ev.victim_is_pilot || ev.victim_is_titan) {
                let w = if ev.victim_is_titan { 1.6 } else { 1.0 };
                *self.lane_death_heat.entry(ev.lane).or_insert(0.0) += w;
                *self
                    .personal_lane_deaths
                    .entry((ev.victim, ev.lane))
                    .or_insert(0.0) += w;
                self.revenge_map.insert(ev.victim, (ev.killer, ev.now + 90.0));
            }
        } else {
            // 己方成功击杀敌方某人：轻微清退对方在路线上的威慑热度，鼓励士气推进
            if ev.victim_is_pilot || ev.victim_is_titan {
                if let Some(h) = self.lane_death_heat.get_mut(&ev.lane) {
                    *h = (*h - 0.6).max(0.0);
                }
                if let Some(rep) = self.enemies.get_mut(&ev.victim) {
                    rep.recent_pilot_titan_kills *= 0.55; // 断连杀后适度降温
                }
            }
        }
    }

    /// 返回当前最值得全队制裁的“捞薯条/连杀王”（若无人明显超模则返回 None）
    pub fn current_bounty_target(&self) -> Option<(EntityId, f32)> {
        let mut best: Option<(EntityId, f32)> = None;
        for (&id, rep) in &self.enemies {
            let score = rep.recent_pilot_titan_kills + rep.recent_grunt_kills * 0.2;
            // 至少相当于近期 2.5 个铁驭击杀分才挂上“制裁”标记
            if score >= 2.5 {
                if best.map_or(true, |(_, bs)| score > bs) {
                    best = Some((id, score));
                }
            }
        }
        best
    }

    /// 返回某个 Bot 当前的个人复仇目标
    pub fn revenge_target_for(&self, bot_id: EntityId, now: f32) -> Option<EntityId> {
        self.revenge_map.get(&bot_id).and_then(|&(killer, exp)| {
            if exp > now { Some(killer) } else { None }
        })
    }

    /// 某条路线对某个 Bot 来说是否已经“太送了”，应该换线
    pub fn lane_risk(&self, bot_id: EntityId, lane: LaneId) -> f32 {
        let team_heat = self.lane_death_heat.get(&lane).copied().unwrap_or(0.0);
        let self_heat = self
            .personal_lane_deaths
            .get(&(bot_id, lane))
            .copied()
            .unwrap_or(0.0);
        team_heat * 0.65 + self_heat * 1.15
    }
}
