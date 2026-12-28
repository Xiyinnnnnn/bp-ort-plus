//! v5.3.5 (主人 2026-12-28 丢的参考包 `bp_ort_v5.3_titan_human_polish_2026-12-27`):
//!  - `titan_los_break_kite_v5.3.rs`        有目的的卡视野拉扯 (取代定时器盲目横移)
//!  - `northstar_railgun_charge_fix_v5.3.rs` 北极星满蓄力硬覆写 (必须最后一步跑)
//!  - `titan_reclaim_battery_v5.3.rs`        被偷电池后下机捡回
//! 与参考片段差异: 参考包自造 `ACTION_*` 位值 → 这里不产出 buttons, 由 titan_combat 用真 `Action` 枚举映射
//! 引擎无 Guard Mode API (见 titan_v501.rs:219) → `set_titan_guard_mode` 只作意图记录, 不下发

// ===================== titan_los_break_kite_v5.3 =====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KiteReason {
    NonePushStraight,  // 没敌人/小兵/近战莽夫: 0 横移直线冲
    DodgeToLeftCover,  // 左侧能卡掉敌人视线, 缩进去躲子弹
    DodgeToRightCover, // 右侧能卡掉敌人视线, 缩进去躲子弹
    PeekOutFire,       // 躲完/蓄满/换完弹, 探出打一轮
}

#[derive(Clone, Copy, Debug)]
pub struct LosBreakKiteOut {
    pub reason: KiteReason,
    pub move_vec: [f32; 3],
    pub want_melee: bool,
}

/// 核心规则: 拟人不是随机晃动, 每个动作要有物理目的
///  1) 没敌人 / 只有小兵 → 直接全速碾过去, 禁止左右拉扯
///  2) 浪人/烈焰等近战导向 → 压脸突进, 只在残血+挨打时微侧避弹
///  3) 真拉扯: 正在挨打/换弹/蓄力/残血 且 某侧真有掩体能断线 → 缩进去
///  4) 开阔地无掩体 → 干脆前压, 不无意义乱晃
pub fn decide_purposeful_titan_move(
    titan_class: &str,
    has_los: bool,
    target_is_pilot: bool,
    target_is_titan: bool,
    target_dist: f32,
    hp_ratio: f32,
    is_reloading_or_charging: bool,
    taking_enemy_fire: bool,
    left_breaks_los: bool,
    right_breaks_los: bool,
) -> LosBreakKiteOut {
    let is_real_threat = target_is_pilot || target_is_titan;
    let is_brawler = titan_class == "ronin" || titan_class == "scorch";

    if !is_real_threat {
        return LosBreakKiteOut {
            reason: KiteReason::NonePushStraight,
            move_vec: [1.0, 0.0, 0.0],
            want_melee: target_dist < 320.0,
        };
    }

    if is_brawler {
        let side = if hp_ratio < 0.30 && taking_enemy_fire {
            if left_breaks_los {
                -0.45
            } else if right_breaks_los {
                0.45
            } else {
                0.0
            }
        } else {
            0.0
        };
        return LosBreakKiteOut {
            reason: KiteReason::NonePushStraight,
            move_vec: [1.0, side, 0.0],
            want_melee: target_dist < 320.0,
        };
    }

    let need_dodge_cover = taking_enemy_fire || is_reloading_or_charging || hp_ratio < 0.48;
    if need_dodge_cover && has_los {
        if left_breaks_los {
            return LosBreakKiteOut {
                reason: KiteReason::DodgeToLeftCover,
                move_vec: [-0.20, -0.85, 0.0],
                want_melee: false,
            };
        }
        if right_breaks_los {
            return LosBreakKiteOut {
                reason: KiteReason::DodgeToRightCover,
                move_vec: [-0.20, 0.85, 0.0],
                want_melee: false,
            };
        }
    }

    let fwd = if target_dist > 820.0 { 0.90 } else { 0.30 };
    LosBreakKiteOut {
        reason: KiteReason::PeekOutFire,
        move_vec: [fwd, 0.0, 0.0],
        want_melee: target_dist < 320.0,
    }
}

// ===================== northstar_railgun_charge_fix_v5.3 =====================
// 原理: 北极星必须按住 Zoom 且松开 Attack 才会蓄力; 任何地方偷按 Attack 都打成 0 蓄力水枪并清零

#[derive(Debug, Default)]
pub struct NorthstarChargeState {
    pub charge_start_t: f32,
}

/// 返回 (是否处于蓄力覆盖中, 这一 tick 是否放出满蓄力一枪)
pub fn enforce_northstar_railgun_charge(
    st: &mut NorthstarChargeState,
    now: f32,
    has_los: bool,
    target_dist: f32,
    cmd_buttons: &mut u32,
    action_zoom_mask: u32,
    action_attack_mask: u32,
) -> (bool, bool) {
    if st.charge_start_t <= 0.0 {
        st.charge_start_t = now;
    }

    // 贴脸 (<480u) 快狙 0.55s, 中远距老老实实蓄满 1.65s
    let min_charge_s = if target_dist < 480.0 { 0.55 } else { 1.65 };
    let elapsed = now - st.charge_start_t;

    if has_los && elapsed >= min_charge_s && elapsed < min_charge_s + 0.14 {
        *cmd_buttons |= action_zoom_mask | action_attack_mask;
        let finished = elapsed >= min_charge_s + 0.08;
        if finished {
            st.charge_start_t = now;
        }
        return (false, finished);
    }

    // 蓄力阶段: 死死按住 Zoom, 强制清空 Attack
    *cmd_buttons |= action_zoom_mask;
    *cmd_buttons &= !action_attack_mask;
    (true, false)
}

// ===================== titan_reclaim_battery_v5.3 =====================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReclaimBatteryPhase {
    Idle,
    DisembarkToGrab,
    GrabbingBattery,
    ReturningToTitan,
}

#[derive(Debug)]
pub struct ReclaimBatteryState {
    pub phase: ReclaimBatteryPhase,
    pub battery_stolen_at: f32,
    pub action_deadline: f32,
}

impl Default for ReclaimBatteryState {
    fn default() -> Self {
        Self {
            phase: ReclaimBatteryPhase::Idle,
            battery_stolen_at: -99.0,
            action_deadline: 0.0,
        }
    }
}

pub fn on_titan_battery_stolen(st: &mut ReclaimBatteryState, now: f32) {
    st.battery_stolen_at = now;
}

#[derive(Clone, Copy, Debug)]
pub struct ReclaimBatteryOut {
    pub phase: ReclaimBatteryPhase,
    pub want_disembark: bool,
    pub set_titan_guard_mode: bool,
    pub want_embark_back: bool,
    pub pilot_goal: Option<[f32; 3]>,
}

pub fn step_reclaim_stolen_battery(
    st: &mut ReclaimBatteryState,
    now: f32,
    is_in_titan: bool,
    is_doomed: bool,
    pilot_hp_ratio: f32,
    pilot_has_battery_now: bool,
    nearest_dropped_battery: Option<([f32; 3], f32)>,
    nearest_enemy_pilot_dist: f32,
    nearest_enemy_titan_dist: f32,
    own_titan_pos: [f32; 3],
) -> ReclaimBatteryOut {
    match st.phase {
        ReclaimBatteryPhase::Idle => {
            if !is_in_titan || is_doomed || (now - st.battery_stolen_at) > 6.0 {
                return ReclaimBatteryOut {
                    phase: st.phase,
                    want_disembark: false,
                    set_titan_guard_mode: false,
                    want_embark_back: false,
                    pilot_goal: None,
                };
            }
            if let Some((bat_pos, bat_dist)) = nearest_dropped_battery {
                let safe = bat_dist < 480.0
                    && nearest_enemy_pilot_dist > 320.0
                    && nearest_enemy_titan_dist > 700.0;
                if safe {
                    st.phase = ReclaimBatteryPhase::DisembarkToGrab;
                    st.action_deadline = now + 4.5;
                    return ReclaimBatteryOut {
                        phase: st.phase,
                        want_disembark: true,
                        set_titan_guard_mode: true,
                        want_embark_back: false,
                        pilot_goal: Some(bat_pos),
                    };
                }
            }
            ReclaimBatteryOut {
                phase: st.phase,
                want_disembark: false,
                set_titan_guard_mode: false,
                want_embark_back: false,
                pilot_goal: None,
            }
        }
        ReclaimBatteryPhase::DisembarkToGrab => {
            if !is_in_titan {
                st.phase = ReclaimBatteryPhase::GrabbingBattery;
            }
            ReclaimBatteryOut {
                phase: st.phase,
                want_disembark: is_in_titan,
                set_titan_guard_mode: true,
                want_embark_back: false,
                pilot_goal: nearest_dropped_battery.map(|b| b.0),
            }
        }
        ReclaimBatteryPhase::GrabbingBattery => {
            if pilot_has_battery_now || pilot_hp_ratio < 0.45 || now >= st.action_deadline {
                st.phase = ReclaimBatteryPhase::ReturningToTitan;
                return ReclaimBatteryOut {
                    phase: st.phase,
                    want_disembark: false,
                    set_titan_guard_mode: true,
                    want_embark_back: true,
                    pilot_goal: Some(own_titan_pos),
                };
            }
            ReclaimBatteryOut {
                phase: st.phase,
                want_disembark: false,
                set_titan_guard_mode: true,
                want_embark_back: false,
                pilot_goal: nearest_dropped_battery.map(|b| b.0),
            }
        }
        ReclaimBatteryPhase::ReturningToTitan => {
            if is_in_titan {
                st.phase = ReclaimBatteryPhase::Idle;
                return ReclaimBatteryOut {
                    phase: st.phase,
                    want_disembark: false,
                    set_titan_guard_mode: false,
                    want_embark_back: false,
                    pilot_goal: None,
                };
            }
            ReclaimBatteryOut {
                phase: st.phase,
                want_disembark: false,
                set_titan_guard_mode: true,
                want_embark_back: true,
                pilot_goal: Some(own_titan_pos),
            }
        }
    }
}
