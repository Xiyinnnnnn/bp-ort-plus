# 泰坦 / 铁驭 仿真数值来源表 (无虚构)

## A. VPK 解包真值 (文件: ~/work/tf2-maps/titans/)
| 项 | 值 | 文件 |
|---|---|---|
| Atlas / Ogre / Stryder 血量 | 10000 / 12500 / 7500 | titan_atlas|ogre|stryder.set `health [$mp]` |
| 每机 doom 阈值 | 2500 | 同文件 `healthDoomed [$mp]` |
| 护盾 | 2500 | 同文件 `healthShield [$mp]` |
| 行走/加速 | Atlas 250/900, Ogre 210/380, Stryder 270/1000 | 同文件 stand 块 |
| 冲刺速度/时长 | Atlas 380, Ogre 310, Stryder 400 (sprintspeed); dodgeSpeed 700/600/800, dodgeDuration 0.2/0.2/0.1 | 同文件 |
| 冲刺耗能/回能 | Ion/Tone/Vanguard 100/16.66, Scorch/Legion 100/10, Northstar/Ronin 50/10, Monarch 50/8.33(pas_mobility_dash_capacity) | titan_*_*.set |
| 回血 | 8s 后 2.5%/s | titan_base.set titan_regen_delay / titan_regen_percent |
| Ion Splitter Rifle | 对甲 80/60 (近1000/远1700), 对铁驭 25/20, 9发/s, 弹夹40, 换弹4.0, ADS 散布0.75, ADS 分裂 3 弹 | mp_titanweapon_particle_accelerator.txt + vscript ADS_SHOT_COUNT_NORMAL=3 |
| Scorch 主武器 | **脚本是 stub (#base xo16) → 只能用继承值** 120/100, 对驭 100/50, 12发/s, 弹夹30, 换弹2.6 | mp_titanweapon_xo16_shorty.txt |
| Northstar 磁轨炮 | 250/250, 0.9发/s, 弹夹6, 换弹2.0, 蓄力 0.55s(<480u)/1.65s | mp_titanweapon_sniper.txt + titan_v53.rs |
| Ronin Leadwall | 100/75, 2.5发/s, 弹夹4, 换弹2.25; 剑 800 / 325u (MP 值; 625 是 SP) | mp_titanweapon_leadwall.txt, melee_titan_sword.txt |
| Tone 40mm | 330/330 + 溅射重甲 200 (r150), 1.75发/s, 弹夹12, 换弹3.0, ADS 0.1 | mp_titanweapon_sticky_40mm.txt |
| Legion 捕食者 | 100/72, 15发/s, 弹夹100, 换弹4.6, ADS 3.4 | mp_titanweapon_predator_cannon.txt |
| Monarch/Vanguard XO-16 | 120/100, 对驭 100/50, 12发/s, 弹夹30, 换弹2.6, ADS 0.4 | mp_titanweapon_xo16.txt |
| 近战 | punch 500 / 280u; sword 800 / 325u (MP) | melee_titan_punch.txt / melee_titan_sword.txt |
| 铁驭 Charge Rifle | 对甲 1025/725 (4800/5300), 1发/s, 蓄力1.3s, 换弹3.5 | mp_weapon_defender.txt |
| 铁驭 Archer | 2250, 1发/s, 弹夹1, 换弹3.0, 溅射重甲 500 | mp_weapon_rocket_launcher.txt |
| 铁驭 Thunderbolt | 1000/800, 2发/s, 弹夹1, 换弹3.35, 溅射重甲 250 | mp_weapon_arc_launcher.txt |
| 铁驭 Mag Launcher | 330(70u内)/150, 6发/s, 弹夹6, 换弹3.75 | mp_weapon_mgl.txt |
| 铁驭 SMR | 115/115, 9发/s, 弹夹20, 换弹3.0 | mp_weapon_smr.txt |
| 铁驭 | HP 100, sprint 260 | pilot_mp.set |

## B. DLL 真实策略 (bp_ort 源码, 非我构造)
| 项 | 值 | 文件 |
|---|---|---|
| 泰坦走位 | brawler(ronin/scorch) 压脸, 残血<0.30 且挨打才侧向 0.45; 非 brawler: 挨打/换弹/蓄力/hp<0.48 且某侧能断线 → move(-0.20, ±0.85); 否则 fwd 0.90(>820u) / 0.30 | titan_v53.rs decide_purposeful_titan_move |
| 侧向断线探测 | ±120u | titan_combat.rs TITAN_COVER_PROBE_DIST |
| 挨打判据 | titan_recent_dmg > 0.14 | titan_combat.rs |
| 冲刺间隔 | last_dodge >= 4.0s | titan_combat.rs |
| 近战距离 | < 320u | titan_v53.rs |
| 铁驭掩体机 | need_escape hp<0.45 或 d<850; 换掩体 0.35s; 掩体 1.4s; hp>=0.60 且 mode1 → 探头 2.4s, 首探 0.48s; 探头 0.38+0.27r, 蹲 0.65+0.40r; 到位 60u; d<520 → 绕柱 | basic_combat.rs pilot_cover_tick |
| bot preset | fire_cone_scale 1.18/0.85/0.72; acq 0.24~0.36 / 0.14~0.21 / 0.09~0.14 | sweaty_human_preset_v6.1.rs |
| 铁驭逃逸均速 | 282 u/s (实测 16 人满配局默认 Policy, 23 图) | match16_real_tiers.txt |

## C. 测量模型 (不是游戏常量, 沿用本仓库 v7.x 口径)
- 命中率: phit = clamp(ang/(sigma*1.6)), ang = atan(命中半径/d) (泰坦 60u, 铁驭 25u)
  sigma = 武器 ADS 散布(真值) × preset.fire_cone_scale + 目标速度项
- 无暴击随机、无溅射概率随机: 命中即 直击伤害 + 脚本真值 explosion_damage[_heavy_armor]

## D. 已知缺口 (未建模, 不猜)
- Scorch 铝热剂发射器的引擎内覆盖数值不在脚本里 → 只能用继承值
- 铁驭 rodeo 偷电池的伤害值在引擎内, 脚本里只有 damage_rodeo 100 → 未建模 rodeo
- Legion 近距/远距模式切换 (第 2 个 damage 块) 未切换, 只用基础块
- 手雷/技能/核心(Ronin剑舞/Tone导弹/Ion激光)未建模

## E. 全流程对局(铁驭+泰坦+小兵+模式) 真值
| 项 | 值 | 文件 |
|---|---|---|
| 击杀得分 | KillPilot 5 / KillGrunt 1 / KillSpectre 1 / KillStalker 1 / KillTitan 10 / KillSuperSpectre 3 | gamemodes/sh_gamemode_aitdm.nut |
| 小兵血量 | npc_soldier 50 [$mp] | aisettings/npc_soldier.txt Health |
| 泰坦建造时间 | 180 s | players/mp/titan_base.set titan_build_time |
| Attrition 小兵波次 | AddATWave(45.0, npc_soldier 32/活 8, 60.0, boss npc_titan 1) ; AddATWave(45.0 二次 20/12/4, 75.0) | gamemodes/sh_gamemode_at.nut AT_InitWaveInfo |
| Attrition 票数上限 | 500 (客户端 at.gnut 常规值; 脚本内未见常量 → 归入待确认) | — |
| 铁驭 vs 铁驭 | WEAPON_DECK 20 把真值武器 + base_sigma 2.2 + preset 0.72 (线上 match_sim 同口径) | main.rs match_sim |
| 模式 | attrition / pvp / titanbrawl(全泰坦, KillTitan 10) / lts(全泰坦单命) | gamemodes/sh_gamemode_ttdm.nut + mp.gnut |

## F. 泰坦技能/核心 二次解包 (scripts/weapons/mp_titan*.txt, scripts/vscripts/titan/*.gnut)
| 项 | 真值 | 文件 |
|---|---|---|
| Ion Laser Core | damage 325 / pulse 0.1s / core_duration 3.5(5.0/6.5 升级) → 3250 dps×3.5s | mp_titancore_laser_cannon.txt |
| Scorch Flame Core | damage_near_value_titanarmor 4500 (4000 变体), charge_wave_max_count 15, step 120 | mp_titancore_flame_wave.txt |
| Northstar Flight Core | core_duration 6.0, pulse 0.5s; 火箭 300 对甲(变体 200)/发, 但每波发数未在脚本 → 未建模 | mp_titancore_flight_core.txt / mp_titanweapon_flightcore_rockets.txt |
| Tone Salvo Core | ammo 30 × dmg_titanarmor 120(变体140) / core_duration 2.0 → 1800 dps×2s | mp_titancore_salvo_core.txt |
| Legion Smart Core | fire_rate 30, core_duration 12(18 升级) | mp_titancore_siege_mode.txt, mp_titanweapon_predator_cannon_siege.txt |
| Ronin Sword Core | core_duration 12.0, 剑 melee +1400 (基础 800 MP) → 2025/挥, 挥速脚本无 → 未建模 | mp_titancore_dash_core.txt, melee_titan_sword.txt |
| Monarch Upgrade Core | core_duration 0.5, 无直接伤害 | mp_titancore_upgrade.txt |
| Legion Power Shot | damage_near/far_value_titanarmor 2000, fire_rate 9, radius 150 | mp_titanability_power_shot.txt |
| Electric Smoke | 对甲 explosion heavy 250, 对铁驭 900/100, radius 120 | mp_titanability_electric_smoke.txt |
| Scorch Heat Shield | 对甲 200/s, 对铁驭 25, radius 175, charge 4.0s | mp_titanweapon_heat_shield.txt |
| Ion Vortex Shield 反打 | 对甲 140, radius 175 | mp_titanweapon_vortex_shield.txt |
| Scorch Flame Wall | radius 100, wave 15, step 100, fire_rate 1.25, 燃烧 5.2s | mp_titanweapon_flame_wall.txt + .nut |
| Scorch Meteor | 对甲 800, explosion heavy 200, radius 150, fire_rate 1.7, 弹速 2200 | mp_titanweapon_meteor.txt |
| Phase Dash | fire_duration 1.0 | mp_titanability_phase_dash.txt |
| Sonar Pulse | cooldown 15.0s | mp_titanability_sonar_pulse.txt |
| 弹射时间 | TITAN_PLAYEREJECT_DELAY 0.4 / DURATION 0.8 | sh_titan.gnut |
| 泰坦血段 | 默认 2500/段 (GetDefaultTitanSegmentHealth) | sh_titan_triple_health.gnut |
| 铝热剂燃烧 | 手雷对甲 70/跳, 对铁驭 15/跳, radius 120 | mp_weapon_thermite_grenade.txt |
