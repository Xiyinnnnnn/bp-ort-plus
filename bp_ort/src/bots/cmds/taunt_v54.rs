//! v5.4 (主人 2026-12-28 丢的参考包 `bp_ort_v5.4_community_taunts_2026-12-27`):
//! 击杀后社区拟人嘲讽 (铁驭 + 泰坦通用): 上下蹲起 / 低头看包蹲起 / 左右摇头 / 慢点头 / 原地转圈扭动
//! 与参考片段差异 (对齐本仓):
//!  - 参考包的 `TauntKillContext` 用 `[f32;3]` + 外部算好的 `safe_to_taunt` → 本仓用 `Vector3`，
//!    `safe_to_taunt / has_active_threat / is_rodeod / needs_battery_reclaim` 在这里自己算
//!  - 参考包假设有 killer==self 的击杀事件 → 本仓没有击杀回调, 用 gnut `kills:<idx>:<n>:<victimIsTitan>:<x>:<y>:<z>`
//!    token 的增长近似 (gnut 那边 `attacker.IsPlayer()` 门控 ⇒ 天然不会因小兵/幽灵触发)
//!  - 参考包直接写 `ACTION_*` → 这里只用真 `Action` 枚举位
//!  - 调用点: `cmds::get_cmd` 的 `4..=10` 分支**尾部** (基础机动 / 战斗 / Layer0 / 蓄力 全跑完之后覆写)
use rrplug::{
    bindings::class_types::{cbaseentity::CBaseEntity, cplayer::CPlayer},
    prelude::*,
};
use shared::{
    classes::{TitanClass as TC, get_player_titan_class},
    utils::{get_player_index, nudge_type},
};
use std::f32::consts::TAU;

use crate::{
    bindings::{Action, CUserCmd},
    bots::{BotData, cmds_helper::CUserCmdHelper, cmds_utils::*},
};

use super::titan_v53::ReclaimBatteryPhase;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TauntPersona {
    /// 克制型: 几乎不嘲讽, 偶尔单次点头/礼貌蹲一下
    Respectful,
    /// 普通玩家型: 残血反杀 / 复仇 / 拆泰坦时偶尔蹲起
    #[default]
    Normal,
    /// 嘴臭/骚包型: 更频繁蹲起、低头蹲起、摇头否定
    Cocky,
}

impl TauntPersona {
    /// 用 Bot 稳定 ID 分配固定人格, 避免同一局风格乱跳
    pub fn from_bot_seed(seed: u64) -> Self {
        match seed % 10 {
            0..=1 => Self::Respectful, // 20%
            2..=7 => Self::Normal,     // 60%
            _ => Self::Cocky,          // 20%
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TauntStyle {
    /// 经典上下蹲起 (铁驭 & 泰坦最通用)
    Teabag,
    /// 低头看目标位置 + 上下蹲起
    LookDownTeabag,
    /// 左右摇头 ("no no no")
    HeadShakeNo,
    /// 慢速点头 ("gg / respect")
    SlowNod,
    /// 原地扭动 / 快速转身炫技 (主要给铁驭 & 浪人)
    SpinWiggle,
}

#[derive(Clone, Copy, Debug)]
pub struct TauntKillContext {
    pub now: f32,
    pub is_titan: bool,
    pub victim_is_titan: bool,
    pub victim_is_pilot: bool,
    pub is_revenge: bool,
    pub is_execution_or_close_duel: bool,
    pub self_hp_ratio: f32,
    pub self_pos: Vector3,
    pub victim_pos: Vector3,
    pub is_northstar_or_sniper: bool,
    pub is_ronin: bool,
    pub safe_to_taunt: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ActiveTaunt {
    pub style: TauntStyle,
    pub is_titan: bool,
    pub start_time: f32,
    pub end_time: f32,
    pub base_yaw: f32,
    pub base_pitch: f32,
    pub walk_to_corpse_until: f32,
    pub target_pos: Vector3,
    /// 每次蹲起按住/松开的时间参数 (带轻微抖动, 防机械节拍)
    pub crouch_down_sec: f32,
    pub crouch_up_sec: f32,
    pub shake_freq_hz: f32,
    pub spin_dir: f32,
}

/// 写回本帧输入指令的最小增量输出
#[derive(Clone, Copy, Debug, Default)]
pub struct TauntCmdOutput {
    pub active: bool,
    pub force_duck: bool,
    pub clear_attack: bool,
    pub override_move_zero: bool,
    /// 仅铁驭近距离跑去尸体时用; 泰坦保持 None
    pub move_xy: Option<[f32; 2]>,
    pub target_yaw: Option<f32>,
    pub target_pitch: Option<f32>,
}

#[derive(Debug)]
pub struct TauntState {
    pub persona: TauntPersona,
    pub active: Option<ActiveTaunt>,
    pub cooldown_until: f32,
    pub last_hit_time: f32,
    hp_prev: i32,
    seen_kills: i32,
    seeded: bool,
    rng_state: u64,
}

impl Default for TauntState {
    fn default() -> Self {
        Self {
            persona: TauntPersona::default(),
            active: None,
            cooldown_until: 0.0,
            last_hit_time: -999.0,
            hp_prev: -1,
            seen_kills: 0,
            seeded: false,
            rng_state: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl TauntState {
    #[inline]
    fn next_f32(&mut self) -> f32 {
        // 轻量 xorshift64, 无外部依赖
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x.max(1);
        ((x >> 40) as f32) / ((1u32 << 24) as f32)
    }

    #[inline]
    fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }

    /// 受伤时调用: 立即记录受击时间并中止嘲讽
    pub fn on_damaged(&mut self, now: f32) {
        self.last_hit_time = now;
        self.active = None;
    }

    /// 强制中止 (发现新威胁 / 被骑乘 / 需要开核心 等)
    pub fn cancel(&mut self) {
        self.active = None;
    }

    /// 确认击杀敌方铁驭或泰坦时调用
    pub fn on_kill(&mut self, ctx: TauntKillContext, current_yaw: f32, current_pitch: f32) {
        // 1. 只嘲讽真实玩家级单位 (铁驭/泰坦), 绝不对小兵做动作
        if !ctx.victim_is_pilot && !ctx.victim_is_titan {
            return;
        }
        if !ctx.safe_to_taunt || ctx.now < self.cooldown_until {
            return;
        }
        // 刚挨完打 0.8s 内不嘲讽
        if ctx.now - self.last_hit_time < 0.8 {
            return;
        }

        // 2. 按人格 + 击杀含金量算触发概率
        let mut prob: f32 = match self.persona {
            TauntPersona::Respectful => 0.08,
            TauntPersona::Normal => 0.24,
            TauntPersona::Cocky => 0.48,
        };
        if ctx.is_revenge || ctx.is_execution_or_close_duel {
            prob += 0.18;
        }
        if ctx.victim_is_titan {
            prob += 0.12;
        }
        if ctx.self_hp_ratio < 0.35 {
            prob += 0.14; // 残血反杀最容易上头蹲起
        }
        prob = prob.clamp(0.05, 0.72);

        if self.next_f32() > prob {
            return;
        }

        // 3. 距离与是否贴近尸体 (泰坦不为了蹲起离开掩体)
        let dx = ctx.victim_pos.x - ctx.self_pos.x;
        let dy = ctx.victim_pos.y - ctx.self_pos.y;
        let horiz_dist = (dx * dx + dy * dy).sqrt();

        let close_enough_for_look_down = if ctx.is_titan {
            horiz_dist <= 320.0
        } else {
            horiz_dist <= 240.0
        };

        // 铁驭 85~220u 内可先小跑一下贴到包上再蹲; 泰坦一律原地
        let walk_to_corpse_until = if !ctx.is_titan && horiz_dist > 85.0 && horiz_dist <= 220.0 {
            ctx.now + (horiz_dist / 360.0).clamp(0.20, 0.50)
        } else {
            ctx.now
        };

        // 4. 选社区动作风格
        let r = self.next_f32();
        let style = match self.persona {
            TauntPersona::Respectful => {
                if r < 0.55 {
                    TauntStyle::SlowNod
                } else {
                    TauntStyle::Teabag
                }
            }
            TauntPersona::Normal | TauntPersona::Cocky => {
                if r < 0.42 {
                    TauntStyle::Teabag
                } else if r < 0.68 && (close_enough_for_look_down || walk_to_corpse_until > ctx.now)
                {
                    TauntStyle::LookDownTeabag
                } else if r < 0.84 {
                    TauntStyle::HeadShakeNo
                } else if r < 0.93 && (!ctx.is_titan || ctx.is_ronin) && !ctx.is_northstar_or_sniper
                {
                    TauntStyle::SpinWiggle
                } else {
                    TauntStyle::SlowNod
                }
            }
        };

        // 5. 蹲起节奏 (60Hz 下第三人称要明显看出真蹲下去又弹起来)
        let (crouch_down_sec, crouch_up_sec, duration) = if ctx.is_titan {
            let down = self.range_f32(0.14, 0.19);
            let up = self.range_f32(0.12, 0.17);
            let reps = self.range_f32(3.0, 5.0).round();
            (down, up, reps * (down + up))
        } else {
            let down = self.range_f32(0.09, 0.13);
            let up = self.range_f32(0.08, 0.12);
            let reps = self.range_f32(3.0, 6.0).round();
            (down, up, reps * (down + up))
        };

        let total_dur = match style {
            TauntStyle::Teabag | TauntStyle::LookDownTeabag => duration.clamp(0.85, 1.85),
            TauntStyle::HeadShakeNo => self.range_f32(0.85, 1.25),
            TauntStyle::SlowNod => self.range_f32(0.90, 1.35),
            TauntStyle::SpinWiggle => self.range_f32(0.75, 1.15),
        };

        let extra_walk = (walk_to_corpse_until - ctx.now).max(0.0);
        let spin_dir = if self.next_f32() < 0.5 { 1.0 } else { -1.0 };
        let shake_freq_hz = self.range_f32(2.6, 3.8);

        self.active = Some(ActiveTaunt {
            style,
            is_titan: ctx.is_titan,
            start_time: ctx.now,
            end_time: ctx.now + extra_walk + total_dur,
            base_yaw: current_yaw,
            base_pitch: current_pitch,
            walk_to_corpse_until,
            target_pos: ctx.victim_pos,
            crouch_down_sec,
            crouch_up_sec,
            shake_freq_hz,
            spin_dir,
        });

        // 冷却: 避免连杀时变成鬼畜蹲起机
        let cd = match self.persona {
            TauntPersona::Respectful => self.range_f32(40.0, 60.0),
            TauntPersona::Normal => self.range_f32(24.0, 42.0),
            TauntPersona::Cocky => self.range_f32(14.0, 26.0),
        };
        self.cooldown_until = ctx.now + cd;
    }

    /// 每帧在基础移动 / Layer0 / Northstar 蓄力 之后调用
    pub fn tick(
        &mut self,
        now: f32,
        self_pos: Vector3,
        has_active_threat: bool,
        is_rodeod: bool,
        needs_battery_reclaim: bool,
    ) -> TauntCmdOutput {
        // 任何危险信号 → 立刻打断, 0 延迟回战斗
        if has_active_threat
            || is_rodeod
            || needs_battery_reclaim
            || (now - self.last_hit_time < 0.8)
        {
            self.active = None;
            return TauntCmdOutput::default();
        }

        let Some(t) = self.active else {
            return TauntCmdOutput::default();
        };

        if now >= t.end_time {
            self.active = None;
            return TauntCmdOutput::default();
        }

        // 阶段 A: 铁驭近距离小跑到尸体附近
        if !t.is_titan && now < t.walk_to_corpse_until {
            let dx = t.target_pos.x - self_pos.x;
            let dy = t.target_pos.y - self_pos.y;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            return TauntCmdOutput {
                active: true,
                force_duck: false,
                clear_attack: true,
                override_move_zero: false,
                move_xy: Some([dx / len, dy / len]),
                target_yaw: Some((dy).atan2(dx).to_degrees()),
                target_pitch: Some(12.0),
            };
        }

        // 阶段 B: 执行动作
        let elapsed = (now - t.walk_to_corpse_until.max(t.start_time)).max(0.0);
        let cycle = t.crouch_down_sec + t.crouch_up_sec;
        let phase = elapsed % cycle;
        let duck_on = phase < t.crouch_down_sec;

        match t.style {
            TauntStyle::Teabag => TauntCmdOutput {
                active: true,
                force_duck: duck_on,
                clear_attack: true,
                override_move_zero: true,
                move_xy: None,
                target_yaw: Some(t.base_yaw),
                target_pitch: Some(t.base_pitch),
            },
            TauntStyle::LookDownTeabag => {
                let dx = t.target_pos.x - self_pos.x;
                let dy = t.target_pos.y - self_pos.y;
                let yaw = if dx.abs() + dy.abs() > 1.0 {
                    dy.atan2(dx).to_degrees()
                } else {
                    t.base_yaw
                };
                // Source 约定: 正 pitch 向下看
                let look_down_pitch = if t.is_titan { 28.0 } else { 22.0 };
                TauntCmdOutput {
                    active: true,
                    force_duck: duck_on,
                    clear_attack: true,
                    override_move_zero: true,
                    move_xy: None,
                    target_yaw: Some(yaw),
                    target_pitch: Some(look_down_pitch),
                }
            }
            TauntStyle::HeadShakeNo => {
                let amp = if t.is_titan { 22.0 } else { 26.0 };
                let yaw = t.base_yaw + (elapsed * t.shake_freq_hz * TAU).sin() * amp;
                TauntCmdOutput {
                    active: true,
                    force_duck: false,
                    clear_attack: true,
                    override_move_zero: true,
                    move_xy: None,
                    target_yaw: Some(yaw),
                    target_pitch: Some(t.base_pitch),
                }
            }
            TauntStyle::SlowNod => {
                // 慢速点头 2~3 次 (Source 正值向下)
                let pitch = (t.base_pitch + (elapsed * 2.2 * TAU).sin() * 14.0).clamp(-35.0, 45.0);
                TauntCmdOutput {
                    active: true,
                    force_duck: false,
                    clear_attack: true,
                    override_move_zero: true,
                    move_xy: None,
                    target_yaw: Some(t.base_yaw),
                    target_pitch: Some(pitch),
                }
            }
            TauntStyle::SpinWiggle => {
                let spin_deg_per_sec = if t.is_titan { 240.0 } else { 420.0 };
                let yaw = t.base_yaw + t.spin_dir * elapsed * spin_deg_per_sec;
                TauntCmdOutput {
                    active: true,
                    force_duck: duck_on,
                    clear_attack: true,
                    override_move_zero: true,
                    move_xy: None,
                    target_yaw: Some(yaw),
                    target_pitch: Some(t.base_pitch),
                }
            }
        }
    }
}

fn log_taunt(tag: &str, now: f32, f: impl FnOnce()) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static LAST: AtomicI32 = AtomicI32::new(-100000);
    let ms = (now * 1000.0) as i32;
    if ms - LAST.load(Ordering::Relaxed) > 700 {
        LAST.store(ms, Ordering::Relaxed);
        let _ = tag;
        f();
    }
}

/// 本仓接线点: `cmds::get_cmd` 的 `4..=10` 分支尾 (铁驭 / 泰坦共用, 因为 titan_combat 由 basic_combat 内部分流)
pub fn tick_and_apply(
    cmd: &mut CUserCmd,
    player: &mut CPlayer,
    helper: &CUserCmdHelper,
    local_data: &mut BotData,
) {
    let st = &mut local_data.taunt;
    let now = helper.globals.curTime;
    let my_idx = get_player_index(player);
    let mut v = Vector3::ZERO;
    let origin = unsafe { *player.get_origin(&mut v) };
    let team = player.m_iTeamNum;
    let is_titan = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(player)) };
    let hp = player.m_iHealth;

    // 稳定人格: 用 player index 播种 (同一个人格一整局不乱跳)
    if !st.seeded {
        st.seeded = true;
        let seed = (my_idx as u64)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(0x51ED_2701);
        st.persona = TauntPersona::from_bot_seed(seed);
        st.rng_state = seed.max(1);
        st.hp_prev = hp;
    }

    // 掉血 → 立刻中止
    if st.hp_prev >= 0 && hp < st.hp_prev {
        st.on_damaged(now);
    }
    st.hp_prev = hp;

    // 威胁 / 骑乘 / 捡电池 判定 (自己算, 参考包假设外部给)
    let mut nearest_enemy_pilot = f32::MAX;
    let mut nearest_enemy_titan = f32::MAX;
    for e in enemy_player_iterator(team, helper) {
        let mut ev = Vector3::ZERO;
        let epos = unsafe { *e.get_origin(&mut ev) };
        let d = distance3(origin, epos);
        let e_is_t = unsafe { (helper.sv_funcs.is_titan)(nudge_type::<&CBaseEntity>(e)) };
        if e_is_t {
            nearest_enemy_titan = nearest_enemy_titan.min(d);
        } else {
            nearest_enemy_pilot = nearest_enemy_pilot.min(d);
        }
    }
    let nearest_any = nearest_enemy_titan.min(nearest_enemy_pilot);
    let threat_radius = if is_titan { 1500.0 } else { 900.0 };
    let has_active_threat = nearest_any < threat_radius;
    let is_rodeod = is_titan && nearest_enemy_pilot < 160.0;
    let needs_reclaim = local_data.titan_reclaim.phase != ReclaimBatteryPhase::Idle
        || now < local_data.battery_run_until;

    // 击杀事件: gnut `kills:` token 增长 (attacker.IsPlayer() 门控, 小兵/幽灵不会进这里)
    let hint = super::basic_combat::script_aggro_hints(now)
        .kills
        .iter()
        .find(|k| k.idx == my_idx)
        .copied();
    if let Some(k) = hint {
        if k.count > st.seen_kills {
            let first_seen = st.seen_kills == 0;
            st.seen_kills = k.count;
            if !first_seen && !has_active_threat && !is_rodeod && !needs_reclaim {
                let victim_pos = Vector3::new(k.pos[0], k.pos[1], k.pos[2]);
                let cls = get_player_titan_class(player);
                let ctx = TauntKillContext {
                    now,
                    is_titan,
                    victim_is_titan: k.victim_titan,
                    victim_is_pilot: !k.victim_titan,
                    is_revenge: now - st.last_hit_time < 2.5,
                    is_execution_or_close_duel: distance3(origin, victim_pos) < 400.0,
                    self_hp_ratio: (hp as f32 / player.m_iMaxHealth.max(1) as f32).clamp(0.0, 1.0),
                    self_pos: origin,
                    victim_pos,
                    is_northstar_or_sniper: matches!(cls, Some(TC::Northstar)),
                    is_ronin: matches!(cls, Some(TC::Ronin)),
                    safe_to_taunt: true,
                };
                let ang = cmd.world_view_angles;
                let persona = st.persona;
                st.on_kill(ctx, ang.y, ang.x);
                if let Some(t) = st.active {
                    let (style, dist) = (t.style, distance3(origin, victim_pos));
                    log_taunt("start", now, || {
                        log::info!(
                            "TF2BOT taunt start: style={:?} persona={:?} titan={} victim_titan={} dist={:.0}",
                            style,
                            persona,
                            is_titan,
                            k.victim_titan,
                            dist
                        );
                    });
                }
            }
        }
    }

    let out = st.tick(now, origin, has_active_threat, is_rodeod, needs_reclaim);
    if !out.active {
        return;
    }

    if out.clear_attack {
        cmd.buttons &= !(Action::Attack as u32
            | Action::Melee as u32
            | Action::OffHand0 as u32
            | Action::OffHand1 as u32
            | Action::OffHand2 as u32
            | Action::OffHand3 as u32
            | Action::OffHand4 as u32);
    }
    if out.force_duck {
        cmd.buttons |= Action::Duck as u32;
    } else {
        cmd.buttons &= !(Action::Duck as u32);
    }
    if out.override_move_zero {
        cmd.move_ = Vector3::ZERO;
        cmd.buttons &= !(Action::Forward as u32
            | Action::Back as u32
            | Action::Moveleft as u32
            | Action::Moveright as u32
            | Action::Speed as u32);
    }
    if let Some(_mv) = out.move_xy {
        // 朝向由 target_yaw 给, 这里只按前进键
        cmd.move_ = Vector3::new(1.0, 0.0, 0.0);
        cmd.buttons |= Action::Forward as u32;
    }
    if let Some(yaw) = out.target_yaw {
        cmd.world_view_angles.y = yaw;
    }
    if let Some(pitch) = out.target_pitch {
        cmd.world_view_angles.x = pitch;
    }
    cmd.camera_angles = cmd.world_view_angles;
}
