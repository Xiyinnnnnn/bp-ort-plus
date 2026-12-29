//! v5.0.2 (参考包 `bp_ort_v5.0.2_ion_scorch_ronin_boost`): 离子 / 烈焰 / 浪人 三机专项增强
//! 与参考片段差异:
//!  - 包里的 `ACTION_*` 是自造位值(1<<0..1<<10), 与引擎 `Action` 位不对应 → 这里直接用引擎位, 否则按错键
//!  - 10+ 个入参收进 `TrioBoostIn`; 状态(离子能量/浪人弹药/烈焰毒气罐步骤/横移方向)存 `TrioBoostState`
//!  - 横移方向由模块自己按 1.05s 翻 (三机接管时 playbook 不再更新 strafe_dir)
use crate::bindings::Action;
use shared::classes::TitanClass as TC;

const A_FORWARD: u32 = Action::Forward as u32;
const A_BACK: u32 = Action::Back as u32;
const A_SPEED: u32 = Action::Speed as u32;
const A_DODGE: u32 = Action::Dodge as u32;
const A_ATTACK: u32 = Action::Attack as u32;
const A_MELEE: u32 = Action::Melee as u32;
const A_RELOAD: u32 = Action::Reload as u32;
const A_OFF0: u32 = Action::OffHand0 as u32;
const A_OFF1: u32 = Action::OffHand1 as u32;
const A_OFF2: u32 = Action::OffHand2 as u32;
const A_OFF4: u32 = Action::OffHand4 as u32;

#[derive(Debug)]
pub struct TrioBoostState {
    pub ion_energy: f32,     // 0..100
    pub ronin_ammo: u8,      // 0..4
    pub scorch_gas_step: u8, // 0=丢罐子, 1=点火
    pub last_off0: f32,
    pub last_off2: f32,
    pub last_dash: f32,
    pub phase_reload_until: f32,
    pub strafe_dir: f32,
    pub strafe_next: f32,
}

impl Default for TrioBoostState {
    fn default() -> Self {
        Self {
            ion_energy: 100.0,
            ronin_ammo: 4,
            scorch_gas_step: 0,
            last_off0: -10.0,
            last_off2: -10.0,
            last_dash: -10.0,
            phase_reload_until: 0.0,
            strafe_dir: 1.0,
            strafe_next: 0.0,
        }
    }
}

pub struct TrioBoostIn {
    pub class: TC,
    pub now: f32,
    pub dt: f32,
    pub enemy_dist: f32,
    pub enemy_hp_ratio: f32,
    pub enemy_is_pilot: bool,
    pub enemy_burst_incoming: bool, // 军团扫射 / Tone 飞弹 / 北极星满蓄力
    pub enemy_shield_down: bool,    // 引擎无护盾 API: 用「非漩涡盾」近似 (恒 true)
    pub enemy_using_wall: bool,     // 引擎无粒子墙 API: 用「敌机是 Tone」近似
    pub is_doomed: bool,
    pub has_nuke_eject: bool,
    pub core_ready: bool,
    pub recent_damage: f32,
    pub landed_shot_this_tick: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TrioBoostOut {
    pub move_vec: [f32; 2],
    pub buttons: u32,
    pub suppress_primary_fire: bool,
    pub aim_slightly_behind_target: bool, // 烈焰扔毒气罐封退路用
    pub want_nuke_eject: bool,
}

pub fn step_trio_boost(st: &mut TrioBoostState, inp: &TrioBoostIn) -> TrioBoostOut {
    if inp.now >= st.strafe_next {
        st.strafe_next = inp.now + 1.05;
        st.strafe_dir = -st.strafe_dir;
    }
    match inp.class {
        TC::Ion => step_ion(st, inp),
        TC::Scorch => step_scorch(st, inp),
        TC::Ronin => step_ronin(st, inp),
        _ => TrioBoostOut::default(),
    }
}

/// 离子: 漩涡盾反砸 / 激光炮狙弱点 / 激光核心融化 / 低能缩掩体
fn step_ion(st: &mut TrioBoostState, inp: &TrioBoostIn) -> TrioBoostOut {
    let now = inp.now;
    let sd = st.strafe_dir;
    st.ion_energy = (st.ion_energy + 10.5 * inp.dt).clamp(0.0, 100.0);
    let mut btns: u32 = 0;

    // 1. 对面无盾且核心就绪 -> 激光核心直接融化
    // v7.1: 去掉 <1050u 门限 (仿真 23图×49对×250轮: Ion 总胜率 放宽 83.5% vs 限 1050 的 57.3%)
    if inp.core_ready && inp.enemy_shield_down {
        return TrioBoostOut {
            move_vec: [0.35, sd * 0.65],
            buttons: A_OFF4 | A_FORWARD | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 2. 遇高爆发火力 -> 秒举漩涡盾反砸
    if inp.enemy_burst_incoming && st.ion_energy > 18.0 {
        st.ion_energy = (st.ion_energy - 24.0 * inp.dt).max(0.0);
        return TrioBoostOut {
            move_vec: [-0.25, sd * 0.78],
            buttons: A_OFF1 | A_BACK,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 3. 能量过低 -> 主动拉掩体回能
    if st.ion_energy < 28.0 {
        return TrioBoostOut {
            move_vec: [-0.75, sd * 0.88],
            buttons: A_BACK | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 4. 激光炮优先狙铁驭或中距弱点
    let want_laser = (inp.enemy_is_pilot && inp.enemy_dist < 1600.0) || inp.enemy_dist < 1200.0;
    if want_laser && st.ion_energy >= 48.0 && (now - st.last_off0) >= 2.2 {
        btns |= A_OFF0;
        st.ion_energy = (st.ion_energy - 42.0).max(0.0);
        st.last_off0 = now;
    }

    TrioBoostOut {
        move_vec: [if inp.enemy_dist > 820.0 { 0.72 } else { 0.20 }, sd * 0.88],
        buttons: btns | A_ATTACK | A_FORWARD | A_SPEED,
        suppress_primary_fire: false,
        aim_slightly_behind_target: false,
        want_nuke_eject: false,
    }
}

/// 烈焰: 毒气罐封退路 -> 火墙点火 -> 热能护盾贴脸 / 烈焰核心收割
fn step_scorch(st: &mut TrioBoostState, inp: &TrioBoostIn) -> TrioBoostOut {
    let now = inp.now;
    let sd = st.strafe_dir;
    let mut btns: u32 = 0;

    // 1. 烈焰核心收割: 敌人半血以下且在通道射程内直接砸地板
    if inp.core_ready && inp.enemy_hp_ratio < 0.55 && inp.enemy_dist < 820.0 {
        return TrioBoostOut {
            move_vec: [0.65, sd * 0.35],
            buttons: A_OFF4 | A_FORWARD | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 2. 贴脸 (< 400u): 热能护盾糊脸烤肉 + 冲刺压住
    if inp.enemy_dist < 400.0 {
        if now - st.last_dash >= 2.1 {
            btns |= A_DODGE;
            st.last_dash = now;
        }
        return TrioBoostOut {
            move_vec: [0.95, sd * 0.45],
            buttons: btns | A_OFF1 | A_FORWARD | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 3. 中距经典连招: 先往敌方退路扔毒气罐 -> 再火墙/主炮点火
    let mut aim_behind = false;
    if st.scorch_gas_step == 0 && (now - st.last_off2) >= 4.2 && inp.enemy_dist < 1050.0 {
        btns |= A_OFF2;
        st.last_off2 = now;
        st.scorch_gas_step = 1;
        aim_behind = true;
    } else if st.scorch_gas_step == 1 && (now - st.last_off0) >= 2.4 {
        btns |= A_OFF0 | A_ATTACK;
        st.last_off0 = now;
        st.scorch_gas_step = 0;
    } else {
        btns |= A_ATTACK;
    }

    TrioBoostOut {
        move_vec: [if inp.enemy_dist > 650.0 { 0.72 } else { 0.15 }, sd * 0.85],
        buttons: btns | A_FORWARD | A_SPEED,
        suppress_primary_fire: false,
        aim_slightly_behind_target: aim_behind,
        want_nuke_eject: false,
    }
}

/// 浪人: 电弧波破墙减速 -> 贴脸铅弹 -> 相位+剑格挡换弹 -> 剑核 / 核爆
fn step_ronin(st: &mut TrioBoostState, inp: &TrioBoostIn) -> TrioBoostOut {
    let now = inp.now;
    let sd = st.strafe_dir;
    let mut btns: u32 = 0;

    // 1. 黄条核爆贴脸 (相位 + Dash 塞到对面脸上引爆)
    if inp.is_doomed && inp.has_nuke_eject && inp.enemy_dist < 560.0 {
        if now - st.last_off2 >= 5.0 {
            btns |= A_OFF2;
            st.last_off2 = now;
        }
        if now - st.last_dash >= 1.2 {
            btns |= A_DODGE;
            st.last_dash = now;
        }
        return TrioBoostOut {
            move_vec: [1.0, sd * 0.15],
            buttons: btns | A_FORWARD | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: inp.enemy_dist < 280.0,
        };
    }

    // 2. 剑核模式: 无脑高压贴脸 + 连续横扫
    if inp.core_ready && inp.enemy_dist < 900.0 {
        if now - st.last_dash >= 1.0 {
            btns |= A_DODGE;
            st.last_dash = now;
        }
        return TrioBoostOut {
            move_vec: [1.0, sd * 0.45],
            buttons: btns | A_OFF4 | A_MELEE | A_FORWARD | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 3. 相位安全换弹脱身 (举剑格挡)
    if now < st.phase_reload_until {
        return TrioBoostOut {
            move_vec: [-0.45, sd * 0.95],
            buttons: A_RELOAD | A_OFF1 | A_BACK | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    if st.ronin_ammo == 0 {
        if now - st.last_off2 >= 5.2 {
            btns |= A_OFF2;
            st.last_off2 = now;
        }
        st.phase_reload_until = now + 1.35;
        st.ronin_ammo = 4;
        return TrioBoostOut {
            move_vec: [-0.45, sd * 0.95],
            buttons: btns | A_RELOAD | A_OFF1 | A_BACK | A_SPEED,
            suppress_primary_fire: true,
            aim_slightly_behind_target: false,
            want_nuke_eject: false,
        };
    }

    // 4. 电弧波破 Tone 墙 + 减速, 贴背起手
    if (inp.enemy_using_wall || inp.enemy_dist < 760.0) && (now - st.last_off0) >= 2.8 {
        btns |= A_OFF0;
        st.last_off0 = now;
        if now - st.last_dash >= 1.5 {
            btns |= A_DODGE;
            st.last_dash = now;
        }
    }

    // 5. 挨爆发或过开阔地时举剑格挡减伤
    let block_now = inp.recent_damage > 0.24 && inp.enemy_dist > 360.0;
    if block_now {
        btns |= A_OFF1;
    } else if inp.enemy_dist < 320.0 {
        btns |= A_MELEE;
    } else {
        btns |= A_ATTACK;
        if inp.landed_shot_this_tick && st.ronin_ammo > 0 {
            st.ronin_ammo -= 1;
        }
    }

    TrioBoostOut {
        move_vec: [0.95, sd * 0.72],
        buttons: btns | A_FORWARD | A_SPEED,
        suppress_primary_fire: block_now,
        aim_slightly_behind_target: false,
        want_nuke_eject: false,
    }
}
