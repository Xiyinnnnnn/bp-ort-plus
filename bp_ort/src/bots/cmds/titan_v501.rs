//! v5.0.1 (参考包 `titan_base_instinct_v5.0` + `monarch_split_battery_v5.0.1`):
//! Layer 0 全泰坦通用基础性格 + 帝王人机分离偷电池条件
//! 与参考片段差异:
//!  - 包内 `ACTION_*` 是自造位值 → 用引擎 `Action` 位
//!  - 输入收进 `BaseIn`; `titan_class` 吃 `TitanClass` 而非 `&str`
//!  - 北极星反突脸的技能键(集束/VTOL)留给 v4.19 北极星剧本; 本层只做「反向 Dash + 后退 + 近战 + 开火」
//! v5.1.3 (主人 12-27 05:5x): 北极星近战微调 —— 贴脸时先放挂索(Tether Trap=OffHand1),
//!   肘(近战)只挥一下(1.4s 锁)并立刻硬撤 1.15s, 然后退回超远距离打狙击(1150u 架枪)
use crate::bindings::Action;
use shared::classes::TitanClass as TC;

const A_FORWARD: u32 = Action::Forward as u32;
const A_BACK: u32 = Action::Back as u32;
const A_SPEED: u32 = Action::Speed as u32;
const A_DODGE: u32 = Action::Dodge as u32;
const A_ATTACK: u32 = Action::Attack as u32;
const A_MELEE: u32 = Action::Melee as u32;
const A_OFF1: u32 = Action::OffHand1 as u32; // 北极星挂索(Tether Trap)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemyShieldKind {
    None,
    DeployableWall, // Tone 粒子墙 / 军团枪盾 → 集火打爆 或 侧翼绕过
    FlameShield,    // 烈焰热能护盾 → 边退边射拉开
    VortexShield,   // 离子漩涡盾 → 停火骗能/绕侧
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseDecision {
    CommitFirePrimary,
    BreakEnemyShield,
    FlankEnemyShield,
    BackpedalFromFlame,
    FeintVortex,
    NorthstarAntiRush,
}

pub struct TitanBaseState {
    pub locked_target_idx: Option<usize>,
    pub lock_until: f32,
    pub strafe_dir: f32,
    pub strafe_flip_at: f32,
    pub last_dash_t: f32,
    // v5.1.3 北极星近战节奏: 挂索 CD / 肘后锁 / 肘后硬撤
    pub ns_tether_t: f32,
    pub ns_melee_lock_until: f32,
    pub ns_retreat_until: f32,
}

impl Default for TitanBaseState {
    fn default() -> Self {
        Self {
            locked_target_idx: None,
            lock_until: 0.0,
            strafe_dir: 1.0,
            strafe_flip_at: 0.0,
            last_dash_t: -10.0,
            ns_tether_t: -10.0,
            ns_melee_lock_until: 0.0,
            ns_retreat_until: 0.0,
        }
    }
}

impl core::fmt::Debug for TitanBaseState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TitanBaseState")
            .field("locked", &self.locked_target_idx)
            .field("lock_until", &self.lock_until)
            .finish()
    }
}

/// 1. 目标黏性锁 (1.25s): 旧目标还活着且锁未过期时, 不切目标 → 解决多泰坦围攻时切人+左右晃
pub fn pick_sticky_target(
    st: &mut TitanBaseState,
    now: f32,
    current_best_idx: Option<usize>,
    locked_still_alive: bool,
) -> Option<usize> {
    if locked_still_alive && now < st.lock_until && st.locked_target_idx.is_some() {
        return st.locked_target_idx;
    }
    st.locked_target_idx = current_best_idx;
    st.lock_until = now + 1.25;
    current_best_idx
}

pub struct BaseIn {
    pub class: TC,
    pub now: f32,
    pub hp_ratio: f32,
    pub enemy_dist: f32,
    pub enemy_shield: EnemyShieldKind,
    pub attackers_count: usize,
    pub has_los: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct BaseOut {
    pub decision: BaseDecision,
    pub move_vec: [f32; 2],
    pub buttons: u32,
    pub allow_primary_fire: bool,
}

/// 2. Layer 0 基础性格 tick
pub fn step_titan_base(st: &mut TitanBaseState, inp: &BaseIn) -> BaseOut {
    // 稳定横移方向: 1.30s 才允许翻一次, 杜绝高频左右抽搐
    if inp.now >= st.strafe_flip_at {
        st.strafe_dir = -st.strafe_dir;
        st.strafe_flip_at = inp.now + 1.30;
    }
    let sd = st.strafe_dir;
    let mut btns: u32 = 0;

    // A. 北极星被突脸保命 (< 560u): v5.1.3 = 挂索 → 肘一下 → 立刻远离
    if inp.class == TC::Northstar && inp.enemy_dist < 560.0 {
        // A1 挂索(Tether Trap=OffHand1) 第一优先: CD 好了就甩, 绊住突脸的敌人
        if inp.now - st.ns_tether_t >= 9.0 {
            btns |= A_OFF1;
            st.ns_tether_t = inp.now;
        }
        if inp.now - st.last_dash_t >= 1.7 {
            btns |= A_DODGE;
            st.last_dash_t = inp.now;
        }
        // A2 肘一下: 300u 内 + 不在锁定期 → 只挥一次, 之后 1.4s 不再肘
        if inp.enemy_dist < 300.0 && inp.now >= st.ns_melee_lock_until {
            btns |= A_MELEE;
            st.ns_melee_lock_until = inp.now + 1.4;
            st.ns_retreat_until = inp.now + 1.15; // 肘完硬撤
        }
        // A3 肘后硬撤(侧向几乎不收, 纯后退) → 脱离后回 1150u 狙击位由剧本/前线距离接管
        let retreating = inp.now < st.ns_retreat_until;
        return BaseOut {
            decision: BaseDecision::NorthstarAntiRush,
            move_vec: if retreating {
                [-1.0, sd * 0.25]
            } else {
                [-0.95, sd * 0.65]
            },
            buttons: btns | A_BACK | A_SPEED | A_ATTACK,
            allow_primary_fire: true,
        };
    }

    // B. 护盾反制矩阵
    match inp.enemy_shield {
        EnemyShieldKind::DeployableWall => {
            let break_it = matches!(inp.class, TC::Legion | TC::Tone) || inp.hp_ratio > 0.55;
            return if break_it {
                BaseOut {
                    decision: BaseDecision::BreakEnemyShield,
                    move_vec: [0.25, sd * 0.70],
                    buttons: A_ATTACK | A_FORWARD | A_SPEED,
                    allow_primary_fire: true,
                }
            } else {
                BaseOut {
                    decision: BaseDecision::FlankEnemyShield,
                    move_vec: [0.35, sd * 0.98],
                    buttons: A_ATTACK | A_FORWARD | A_SPEED,
                    allow_primary_fire: true,
                }
            };
        }
        EnemyShieldKind::FlameShield => {
            if inp.enemy_dist < 520.0 && inp.now - st.last_dash_t >= 1.9 {
                btns |= A_DODGE;
                st.last_dash_t = inp.now;
            }
            return BaseOut {
                decision: BaseDecision::BackpedalFromFlame,
                move_vec: [-0.95, sd * 0.60],
                buttons: btns | A_BACK | A_SPEED | A_ATTACK,
                allow_primary_fire: true,
            };
        }
        EnemyShieldKind::VortexShield => {
            let allow_fire = inp.class == TC::Ronin || (inp.now % 1.4 < 0.25);
            return BaseOut {
                decision: BaseDecision::FeintVortex,
                move_vec: [0.15, sd * 0.92],
                buttons: (if allow_fire { A_ATTACK } else { 0 }) | A_FORWARD | A_SPEED,
                allow_primary_fire: allow_fire,
            };
        }
        EnemyShieldKind::None => {}
    }

    // C. 多泰坦围攻 / 常规交火: 坚定锁目标开火, 边侧后稳步拉扯
    let fwd = if inp.attackers_count >= 2 && inp.hp_ratio < 0.60 {
        -0.65
    } else if inp.enemy_dist > 820.0 {
        0.75
    } else {
        0.15
    };
    btns |= if fwd >= 0.0 {
        A_FORWARD | A_SPEED
    } else {
        A_BACK | A_SPEED
    };
    if inp.has_los {
        btns |= A_ATTACK;
    }
    BaseOut {
        decision: BaseDecision::CommitFirePrimary,
        move_vec: [fwd, sd * 0.78],
        buttons: btns,
        allow_primary_fire: inp.has_los,
    }
}

/// v5.0.1 帝王人机分离偷电池的触发条件 (冷却 25s 由调用方管)
/// 触发①: 帝王血 < 75% + 750u 内有掉落电池 + 最近敌泰坦 > 680u
/// 触发②: 帝王血 < 68% + 620u 内有「被友军缠斗的敌泰坦」+ 最近敌泰坦 > 520u
/// (引擎无 Guard Mode API: 机甲留原地只会按普通战斗逻辑行动)
pub fn monarch_wants_disembark(
    titan_hp_ratio: f32,
    bat_dist: Option<f32>,
    distracted_enemy_titan_dist: Option<f32>,
    nearest_enemy_titan_dist: f32,
) -> bool {
    if let Some(bd) = bat_dist {
        if titan_hp_ratio < 0.75 && bd < 750.0 && nearest_enemy_titan_dist > 680.0 {
            return true;
        }
    }
    if let Some(ed) = distracted_enemy_titan_dist {
        if titan_hp_ratio < 0.68 && ed < 620.0 && nearest_enemy_titan_dist > 520.0 {
            return true;
        }
    }
    false
}
