//! v4.19 (参考包 v4.9 `titan_seven_playbooks_v4.9.rs`): 七大泰坦社区连招剧本状态机
//! 每台机体一套「起手 → 连招 → 收手」：不再共用一套平庸的交战距离逻辑。
//! 与原包差异：不另立 ACTION_* 位值，直接出引擎 `Action` 位；输入不吃 `&str` 而吃 `TitanClass`。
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum PbStep {
    // Northstar
    NsChargeCover,
    NsPeekShot,
    NsDashRetreat,
    // Monarch
    MnFarmSiphon,
    MnDoomedExecuteRush,
    MnCore3RaidBoss,
    // Ronin
    RnArcOpen,
    RnLeadwallBurst,
    RnPhaseReset,
    RnNukeRush,
    // Scorch
    ScTrapChoke,
    ScShieldMelt,
    ScCornerReset,
    // Ion
    IonLaserPoke,
    IonVortexReflect,
    IonEnergyCover,
    // Tone
    TnWallAndLock,
    TnArcRocketSalvo,
    TnWallBrokenBack,
    // Legion
    #[default]
    LgSuppressHold,
    LgClosePowerShot,
    LgHoldFireVortex,
}

#[derive(Debug)]
pub struct PbState {
    pub step: PbStep,
    pub step_until: f32,
    pub strafe_dir: f32,
    pub last_off0: f32,
    pub last_off1: f32,
    pub last_off2: f32,
    pub last_dash: f32,
    pub tone_locks: u8,
    pub tone_lock_t: f32,
    pub ronin_shots: u8,
    pub ion_energy: f32,
    pub monarch_cores: u8,
}

impl Default for PbState {
    fn default() -> Self {
        Self {
            step: PbStep::LgSuppressHold,
            step_until: 0.0,
            strafe_dir: 1.0,
            last_off0: -10.0,
            last_off1: -10.0,
            last_off2: -10.0,
            last_dash: -10.0,
            tone_locks: 0,
            tone_lock_t: 0.0,
            ronin_shots: 4,
            ion_energy: 100.0,
            monarch_cores: 0,
        }
    }
}

pub struct PbIn {
    pub class: TC,
    pub now: f32,
    pub dt: f32,
    pub hp_ratio: f32,
    pub is_doomed: bool,
    pub has_nuke_eject: bool,
    pub core_ready: bool,
    pub enemy_dist: f32,
    pub enemy_is_doomed: bool,
    pub enemy_is_ion_vortex: bool,
    pub enemy_high_burst_fire: bool,
    pub recent_damage: f32,
    pub landed_primary_hit: bool,
    pub seed: u32,
}

pub struct PbOut {
    pub step: PbStep,
    pub move_vec: [f32; 2],
    pub buttons: u32,
    pub hold_zoom: bool,
    pub suppress_primary_fire: bool,
    pub arc_pitch_deg: f32,
    pub want_nuke_eject: bool,
}

pub fn step_playbook(st: &mut PbState, inp: &PbIn) -> PbOut {
    let mut btns: u32 = 0;
    let mut zoom = false;
    let mut suppress = false;
    let mut arc_pitch = 0.0f32;
    let mut want_nuke = false;
    let now = inp.now;

    // 通用: 离子能量自然回复
    st.ion_energy = (st.ion_energy + 9.0 * inp.dt).clamp(0.0, 100.0);

    // 通用: 定期翻转横移方向
    if now >= st.step_until {
        st.strafe_dir = if (inp.seed & 1) == 0 { 1.0 } else { -1.0 };
    }

    // v7.1 核心时机按超大杯仿真标定 (big/gate_inf|gate_1500|gate_1050|gate_600|gate_600hp55.log,
    //   23图 × 49对 × 250轮 = 281,750 场/组):
    //   Northstar(exact 66.4@∞ vs 57.3@1050) / Legion(99.8@∞ vs 90.3@1050) 是持续 dps 核心 → 到位即开, 不再限 1050u
    //   Tone(53.6@hp<0.55&<820 vs 33.6@∞) Salvo 2s 需要窗口 → 收紧到残血+近距
    //   其余保持原判据 (Monarch 只有升级核心, 无直接伤害)
    let core_ok = match inp.class {
        TC::Northstar | TC::Legion => true,
        TC::Tone => inp.hp_ratio < 0.55 && inp.enemy_dist < 820.0,
        _ => inp.enemy_dist < 1050.0 && (inp.hp_ratio > 0.25 || inp.enemy_dist < 620.0),
    };
    if inp.core_ready && core_ok {
        btns |= A_OFF4;
        if inp.class == TC::Monarch && st.monarch_cores < 3 {
            st.monarch_cores += 1;
        }
    }

    let mv: [f32; 2] = match inp.class {
        // 1. 北极星: 墙后满蓄力 -> 探头 0.48s 重狙 -> 瞬缩回墙 + 绊索/集束
        TC::Northstar => {
            if inp.enemy_dist < 500.0 {
                if now - st.last_dash >= 1.8 {
                    btns |= A_DODGE;
                    st.last_dash = now;
                }
                if now - st.last_off2 >= 5.0 {
                    btns |= A_OFF2;
                    st.last_off2 = now;
                }
                if now - st.last_off0 >= 3.2 {
                    btns |= A_OFF0;
                    st.last_off0 = now;
                }
                st.step = PbStep::NsDashRetreat;
                btns |= A_BACK | A_SPEED | A_ATTACK;
                [-0.95, st.strafe_dir * 0.72]
            } else {
                if now >= st.step_until {
                    st.step = match st.step {
                        PbStep::NsChargeCover => {
                            st.step_until = now + 0.48;
                            PbStep::NsPeekShot
                        }
                        PbStep::NsPeekShot => {
                            st.step_until = now + 0.65;
                            PbStep::NsDashRetreat
                        }
                        _ => {
                            st.step_until = now + 1.65;
                            PbStep::NsChargeCover
                        }
                    };
                }
                match st.step {
                    PbStep::NsChargeCover => {
                        zoom = true;
                        suppress = true;
                        btns |= A_BACK;
                        [-0.30, st.strafe_dir * 0.65]
                    }
                    PbStep::NsPeekShot => {
                        zoom = true;
                        suppress = inp.enemy_is_ion_vortex;
                        btns |= A_FORWARD | A_ATTACK;
                        [0.35, -st.strafe_dir * 0.85]
                    }
                    _ => {
                        suppress = true;
                        if now - st.last_dash >= 2.1 {
                            btns |= A_DODGE;
                            st.last_dash = now;
                        }
                        if now - st.last_off0 >= 4.0 {
                            btns |= A_OFF0;
                            st.last_off0 = now;
                        }
                        btns |= A_BACK | A_SPEED;
                        [-0.70, st.strafe_dir * 0.90]
                    }
                }
            }
        }

        // 2. 帝王: 前期虹吸磨核 -> 见黄条疯冲处决偷电池 -> 3 核强推
        TC::Monarch => {
            if inp.enemy_is_doomed && inp.enemy_dist < 980.0 {
                st.step = PbStep::MnDoomedExecuteRush;
                if now - st.last_dash >= 1.4 {
                    btns |= A_DODGE;
                    st.last_dash = now;
                }
                if now - st.last_off1 >= 2.8 {
                    btns |= A_OFF1;
                    st.last_off1 = now;
                }
                btns |= if inp.enemy_dist < 330.0 { A_MELEE } else { A_ATTACK };
                btns |= A_FORWARD | A_SPEED;
                [1.0, st.strafe_dir * 0.25]
            } else if st.monarch_cores >= 3 {
                st.step = PbStep::MnCore3RaidBoss;
                if now - st.last_off1 >= 3.2 {
                    btns |= A_OFF1;
                    st.last_off1 = now;
                }
                if now - st.last_off0 >= 2.6 {
                    btns |= A_OFF0;
                    st.last_off0 = now;
                }
                suppress = inp.enemy_is_ion_vortex;
                btns |= A_FORWARD | A_SPEED;
                if !suppress {
                    btns |= A_ATTACK;
                }
                [0.75, st.strafe_dir * 0.75]
            } else {
                st.step = PbStep::MnFarmSiphon;
                if now - st.last_off1 >= 3.4 {
                    btns |= A_OFF1;
                    st.last_off1 = now;
                }
                if now - st.last_off0 >= 2.8 {
                    btns |= A_OFF0;
                    st.last_off0 = now;
                }
                let fwd = if inp.enemy_dist > 820.0 {
                    0.80
                } else if inp.enemy_dist < 560.0 {
                    -0.70
                } else {
                    0.10
                };
                suppress = inp.enemy_is_ion_vortex;
                btns |= if fwd >= 0.0 {
                    A_FORWARD | A_SPEED
                } else {
                    A_BACK | A_SPEED
                };
                if !suppress {
                    btns |= A_ATTACK;
                }
                [fwd, st.strafe_dir * 0.88]
            }
        }

        // 3. 浪人: 电弧波减速 -> 贴背铅弹 -> 相位换弹/脱身 -> 黄条核爆
        TC::Ronin => {
            if inp.is_doomed && inp.has_nuke_eject && inp.enemy_dist < 520.0 {
                st.step = PbStep::RnNukeRush;
                if now - st.last_dash >= 1.3 {
                    btns |= A_DODGE;
                    st.last_dash = now;
                }
                want_nuke = inp.enemy_dist < 280.0;
                suppress = true;
                btns |= A_FORWARD | A_SPEED;
                [1.0, st.strafe_dir * 0.2]
            } else if st.ronin_shots == 0
                || (inp.recent_damage > 0.30 && now - st.last_off2 >= 5.5)
            {
                st.step = PbStep::RnPhaseReset;
                if now - st.last_off2 >= 5.5 {
                    btns |= A_OFF2;
                    st.last_off2 = now;
                }
                btns |= A_RELOAD | A_BACK | A_SPEED;
                st.ronin_shots = 4;
                suppress = true;
                [-0.55, st.strafe_dir * 0.90]
            } else if now - st.last_off0 >= 3.0 && inp.enemy_dist < 780.0 {
                st.step = PbStep::RnArcOpen;
                btns |= A_OFF0 | A_FORWARD | A_SPEED | A_ATTACK;
                st.last_off0 = now;
                if now - st.last_dash >= 1.6 {
                    btns |= A_DODGE;
                    st.last_dash = now;
                }
                [1.0, st.strafe_dir * 0.55]
            } else {
                st.step = PbStep::RnLeadwallBurst;
                if inp.enemy_dist < 330.0 {
                    btns |= A_MELEE;
                } else {
                    btns |= A_ATTACK;
                    if inp.landed_primary_hit && st.ronin_shots > 0 {
                        st.ronin_shots -= 1;
                    }
                }
                if inp.recent_damage > 0.24 {
                    btns |= A_OFF1;
                }
                btns |= A_FORWARD | A_SPEED;
                [0.90, st.strafe_dir * 0.72]
            }
        }

        // 4. 烈焰: 毒气罐+火墙封门 -> 近距热能护盾融肉 -> 拐角重整
        TC::Scorch => {
            if inp.enemy_dist < 380.0 {
                st.step = PbStep::ScShieldMelt;
                btns |= A_OFF1 | A_FORWARD | A_SPEED;
                [0.85, st.strafe_dir * 0.55]
            } else if now - st.last_off0 >= 2.8 {
                st.step = PbStep::ScTrapChoke;
                btns |= A_OFF0 | A_OFF2 | A_ATTACK | A_FORWARD | A_SPEED;
                st.last_off0 = now;
                [0.45, st.strafe_dir * 0.85]
            } else {
                st.step = PbStep::ScCornerReset;
                btns |= A_ATTACK;
                if inp.enemy_dist > 650.0 {
                    btns |= A_FORWARD | A_SPEED;
                } else {
                    btns |= A_BACK | A_SPEED;
                }
                [
                    if inp.enemy_dist > 650.0 { 0.60 } else { -0.40 },
                    st.strafe_dir * 0.90,
                ]
            }
        }

        // 5. 离子: 激光炮偷弱点 -> 漩涡盾反砸爆发 -> 低能缩掩体
        TC::Ion => {
            if inp.enemy_high_burst_fire && st.ion_energy > 20.0 {
                st.step = PbStep::IonVortexReflect;
                suppress = true;
                st.ion_energy = (st.ion_energy - 22.0 * inp.dt).max(0.0);
                btns |= A_OFF1 | A_BACK;
                [-0.35, st.strafe_dir * 0.75]
            } else if st.ion_energy < 30.0 {
                st.step = PbStep::IonEnergyCover;
                suppress = true;
                btns |= A_BACK | A_SPEED;
                [-0.75, st.strafe_dir * 0.85]
            } else {
                st.step = PbStep::IonLaserPoke;
                if now - st.last_off0 >= 2.8 && st.ion_energy >= 52.0 {
                    btns |= A_OFF0;
                    st.ion_energy = (st.ion_energy - 45.0).max(0.0);
                    st.last_off0 = now;
                }
                suppress = inp.enemy_is_ion_vortex;
                if !suppress {
                    btns |= A_ATTACK;
                }
                btns |= A_FORWARD | A_SPEED;
                [
                    if inp.enemy_dist > 800.0 { 0.70 } else { 0.15 },
                    st.strafe_dir * 0.88,
                ]
            }
        }

        // 6. Tone (强力): 【v5.1.1 主人指定流程】先声纳(OffHand2) → 粒子墙(OffHand1) → 站后面慢慢 40mm 叠 3 层锁 → 抬头甩导弹(OffHand0)
        TC::Tone => {
            if inp.landed_primary_hit {
                st.tone_locks = (st.tone_locks + 1).min(3);
                st.tone_lock_t = now;
            } else if st.tone_locks > 0 && now - st.tone_lock_t > 4.0 {
                st.tone_locks = 0; // 4s 没再命中 → 锁衰减 (别攒着旧锁)
            }
            if st.tone_locks >= 3 {
                st.step = PbStep::TnArcRocketSalvo;
                btns |= A_OFF0 | A_ATTACK | A_BACK;
                arc_pitch = -22.0;
                st.tone_locks = 0;
                st.last_off0 = now;
                [-0.35, st.strafe_dir * 0.80]
            } else if inp.enemy_dist < 480.0 {
                st.step = PbStep::TnWallBrokenBack;
                if now - st.last_dash >= 2.2 {
                    btns |= A_DODGE;
                    st.last_dash = now;
                }
                btns |= A_BACK | A_SPEED | A_ATTACK;
                [-0.85, st.strafe_dir * 0.78]
            } else {
                st.step = PbStep::TnWallAndLock;
                // ① 先声纳: 战术位 OffHand2, 6.5s 一次, 1100u 内才值得开
                if inp.enemy_dist < 1100.0 && now - st.last_off2 >= 6.5 {
                    btns |= A_OFF2;
                    st.last_off2 = now;
                } else if now - st.last_off2 >= 0.30
                    && now - st.last_off1 >= 9.0
                    && inp.enemy_dist > 520.0
                {
                    // ② 声纳开完 0.3s 才放粒子墙: 防御位 OffHand1
                    btns |= A_OFF1;
                    st.last_off1 = now;
                }
                // ③ 站后面慢慢打 40mm 叠锁 (不停火, 除非对面离子漩涡盾)
                suppress = inp.enemy_is_ion_vortex;
                if !suppress {
                    btns |= A_ATTACK;
                }
                // ④ 站位: 只往前挪一点, 中近距往后退, 一律不冲脸
                let fwd = if inp.enemy_dist > 980.0 {
                    0.45
                } else if inp.enemy_dist > 620.0 {
                    -0.10
                } else {
                    -0.55
                };
                btns |= if fwd >= 0.0 { A_FORWARD | A_SPEED } else { A_BACK | A_SPEED };
                [fwd, st.strafe_dir * 0.78]
            }
        }

        // 7. 军团: 远距架枪压制 -> 近距 Power Shot 喷飞 -> 遇漩涡盾停火
        _ => {
            if inp.enemy_is_ion_vortex {
                st.step = PbStep::LgHoldFireVortex;
                suppress = true;
                btns |= A_BACK;
                [-0.35, st.strafe_dir * 0.65]
            } else if inp.enemy_dist < 440.0 && now - st.last_off0 >= 3.2 {
                st.step = PbStep::LgClosePowerShot;
                btns |= A_OFF0 | A_ATTACK | A_BACK;
                st.last_off0 = now;
                [-0.45, st.strafe_dir * 0.75]
            } else {
                st.step = PbStep::LgSuppressHold;
                if inp.recent_damage > 0.22 && now - st.last_off1 >= 4.5 {
                    btns |= A_OFF1;
                    st.last_off1 = now;
                }
                if now - st.last_off0 >= 3.6 {
                    btns |= A_OFF0;
                    st.last_off0 = now;
                }
                btns |= A_ATTACK | A_FORWARD;
                [if inp.enemy_dist > 880.0 { 0.65 } else { 0.20 }, st.strafe_dir * 0.60]
            }
        }
    };

    PbOut {
        step: st.step,
        move_vec: mv,
        buttons: btns,
        hold_zoom: zoom,
        suppress_primary_fire: suppress,
        arc_pitch_deg: arc_pitch,
        want_nuke_eject: want_nuke,
    }
}
