# bp-ort-plus

Titanfall 2 / Northstar 拟人化 Bot 增强分支，底为 [catornot/bp-ort](https://github.com/catornot/bp-ort)（Apache-2.0）+ [ze1245019-cyber/Titanfall2-OfflineBot](https://github.com/ze1245019-cyber/Titanfall2-OfflineBot) 离线补丁。

## 安装

前置：正版 Titanfall 2 + Northstar（实测基线 `Northstar.Client` 1.31.16）。

| Release 内容 | 目标路径 |
|---|---|
| `bp_ort.dll` | `Titanfall2/R2Northstar/plugins/` |
| `mods/TF2BOT.*`（3 个） | `Titanfall2/R2Northstar/mods/` |
| `tf2bot_mobility/*.txt` | `Titanfall2/R2Northstar/tf2bot_mobility/` |

机动表搜索顺序：`R2Northstar/tf2bot_mobility/` → `Titanfall2/R2Northstar/tf2bot_mobility/` → 环境变量 `TF2BOT_MOBILITY_DIR`；无表时退化为无表行为。

```
-northstar +ns_private_match_override_maxplayers 1 +bot_manager_max 16 +ns_auth_allow_insecure 1
```

`ns_auth_allow_insecure 1` 只跳过 Northstar 主服对本地私服的鉴权，不跳过 EA App / Steam 正版校验。

## ConVar

| 名称 | 默认 | 说明 |
|---|---|---|
| `tf2bot_pve_targets` | `0` | 1 = Bot 也打 PvE 波次 NPC |
| `tf2bot_mvp_probe` | `0` | 1 = 真人 MVP 采样探针（`MVP_SAMPLE` / `MVP_KILL`） |
| `bot_manager_max` | `8` | 停止补 Bot 的总玩家数上限 |
| `bot_manager_target` | `4` | 补足的最小总玩家数 |
| `bot_pilot_settings` / `bot_titan_settings` | 空 | 强制 Bot 配装 |
| `bot_force_pilot_*` / `bot_force_titan_*` | 空 | 强制武器 / 技能位 |

## 功能

| 域 | 能力 | 实现 |
|---|---|---|
| 铁驭机动 | 滑铲跳、空中转向、抖步、激素冲锋 | `cmds/basic_combat.rs`（`mobility_tick`）、`cmds/slide_hopper.rs` |
| 铁驭掩体 | 压上 / 缩掩体 / 绕柱 / 门框探头状态机 | `basic_combat.rs`（`cover_mode` 1~3） |
| 铁驭偷枪 | 开放窗口短点射 → 蹲回窗台；换窗节奏 | `basic_combat.rs`（`at_open_window`、`window_phase`） |
| 铁驭反泰坦 | 6 态：走位(掩体/死角) / 屋顶垂射 / 偷电池 / 撤离 / 队友顶前输出 / 安全补一枪(1.6s CD) | `eval_pilot_anti_titan`，正面锥 `cos>0.78 ≈ ±38°` |
| 铁驭反应 | 受击急转 0.16~0.28s；听枪声辨位（旧版：带概率与 1.2~2.6s 冷却，v5.9 起被更灵敏的听声预瞄接管） | `update_damage_react`、`basic_combat.rs` 听声状态机 |
| 听声辨位 v5.9 | 无透视声源感知：可听半径 420~1450（消音 ×0.45）+ 延迟 0.16~0.30s + 方向误差 ±7°~±16°；铁驭无视野时朝声源提前架枪（缓入缓出，瞥完写回 `aim_cur` 不弹回）；泰坦听声防偷背（抓钩/喷气/拔电池） | `audio_awareness_v5.9.rs`、`v59_apply.rs::iron_preaim_tick` |
| 受击反击 v5.9 | 铁驭：受击扭身横移 / 首 0.14s 起跳破坏准星 / 0.18~0.42s 蹲抖 / 残血撤掩体 + 交战术技能；泰坦：高爆发开盾（`OffHand1`）、横冲（`Dodge`）、被骑乘交烟、背后 240u 拍击、转身限速 185~265°/s | `hit_react_evade_v5.9.rs`、`titan_audio_and_hit_react_v5.9.1.rs` |
| 战报感知 v5.8 | kill feed 驱动全局仇恨：捞薯条（bounty）/ 90s 复仇 / 队友集火助攻加分（+26/+20/+16）；连死换线学习（risk≥1.65 绕主路）；泰坦侧加 `is_at_or_rodeo` 护栏（远处普通铁驭清零加分） | `killfeed_v58.rs`、`aggro_lane_v58.rs`、`v58_apply.rs`、`titan_killfeed_adapter_v581.rs` |
| 铁驭投掷 | 榴弹抛物线解算 + 速度提前量 + 140u 防自爆净空 + 温雷 | `solve_grenade_ballistics` |
| 瞄准 | FOV 门控 铁驭 ±55°/±42°、泰坦 ±80°/±55°；单帧角速度钳位 / 确认延迟自 v6.1 起按难度预设缩放，自 v6.2 起默认 SweatyAce 实际为 230.6°/s（受击 380）、确认 0.15~0.23s | `human_aim`、`titan_optics` |
| 瞄准点 | 射线起点=泰坦眼位 +120u；质心 泰坦 +95u、铁驭 +36u | `titan_v52.rs` |
| 泰坦感知 | 目标回退评分、LOS 门槛、重火力压制 | `titan_v493.rs` |
| 泰坦剧本 | 七机「起手→连招→收手」 | `titan_playbooks.rs` |
| 泰坦基础层 | 目标黏性 1.25s、开火承诺、护盾反制矩阵、北极星反突脸（挂索→肘→撤） | `titan_v501.rs` |
| 泰坦三机层 | 离子 / 烈焰 / 浪人 连招 | `titan_v502.rs` |
| 泰坦仇恨 | 威胁打分 + 1.0s 黏性锁（甩开 55 分才切） | `titan_v51.rs` |
| 泰坦精度 | 军团锥角 3.6~4.6° 动态；有效射程上限；2.8s 位移 <140u → 强制绕后 1.6s | `titan_v51.rs` |
| 泰坦推进 | 六团队角色；`move_goal` 与 `shoot_target` 解耦 | `titan_v52.rs` |
| 其他 | 主动推战线、反发呆看门狗、防卡墙角面壁 | `titan_combat.rs`、`engage_watchdog`、`titan_anti_facewall` |
| 公屏 | 终局 `gg`；击杀后限频 `ez` / `?` / `6` / `wtf`；连蹲嘲讽 | `offline_delayed_bots.gnut`（`TF2BOT_MaybeSay`） |
| 公屏 v5.4 | 击杀后社区嘲讽：蹲起 / 低头看包 / 摇头 / 点头 / 转圈（3 人格 5 风格） | `taunt_v54.rs`；gnut kills token 扩为 `kills:idx:n:isTitan:x:y:z` |
| 铁驭规避 v5.5 | 雷烟规避（电烟 / 电弧 / 火焰星 / 手雷 / 狗 / 重力星分级半径 + 逃跑向量 + Dodge） | `hazard_v55.rs`、`v55_v56_apply.rs` |
| 铁驭机动 v5.5 | 抓钩骑泰坦、蹭墙跳（wall parkour） | `grapple_rodeo_v55.rs`、`wall_parkour_v55.rs` |
| 泰坦枪线 v5.6 | 北极星找枪线（换位到可视线再蓄力） | `northstar_repo_v56.rs` |
| 泰坦 v5.7 | 骗盾 / 骗技能、Doomed 核爆贴脸、敌核爆反方向逃生；帮队友拍背 + 蹲下配合插电池 | `titan_bait_nuke_v57.rs`、`titan_teamplay_v57.rs` |
| 泰坦 v5.7.1 | 矮门蹲射（脚下 +120 / +82 双射线判矮门）+ 安全起身 | `titan_crouch_peek_v571.rs` |
| 泰坦 v5.7.2 | 自有电子烟：gnut `sm:` 带 team → 阵营校验；自己放烟 + 正被骑乘 → 原地稳蹲、不被骑乘/无集火则恢复机动 | `titan_own_smoke_guard_v572.rs` |
| 铁驭 v5.7 | 反泰坦露头-开炮-缩回节奏 + 火焰星糊驾驶舱；捏雷空爆（3.5s 引信 - 飞行 - 0.18s）；滑铲跳保速 / 空中变向 / 战术技能真时机 | `pilot_anti_titan_v57.rs`、`pilot_frag_cook_v57.rs`、`pilot_move_tact_v57.rs` |
| 铁驭机动 v6.11 | 兔子跳「高速维持」：≥430u/s（≈40km/h）时着地当帧连跳（按住 Jump）+ 首帧补蹲 + 冲刺常按，地面摩擦零损失；空中纯侧移（wishdir 垂直于速度）+ 视角按 360/speed 缓转（≥880 收力）；失速<400 探侧墙 → 蹭墙跑救速；空中贴墙每 0.30s 蹬墙换侧叠速；钩爪三式（极限跳/过墙角 90°/蜘蛛侠快发快断）；激素拳皇、隐身仅不可见时开+绕后捏雷、捏雷加速 | `basic_combat.rs::mobility_tick` |
| 泰坦 v5.7.3 | 泰坦侧也吃雷烟规避（`collect_enemy_hazards` 铁驭/泰坦共用；停火/停技能/放蹲 + 逃跑向量 + Dodge 门控） | `v57_apply.rs`（1a 段） |
| 泰坦拟人 v5.3.5 | 卡视野拉扯 / 北极星满蓄力 / 被偷电池下机捡回；墙角脱困（v5.3.2） | `titan_v53.rs`、`titan_combat.rs` |
| 双通道 v6.0 | Body（世界移动方向）与 Eyes（准星/开火）解耦，tick 末尾按最终视角统一投影（后置层改视角不再带偏脚步）；开火/开镜不锁脚（按武器策略补最小横移）；强腰射枪近中距/空中抑制 ADS | `dual_channel_mixer_v6.0.rs`、`weapon_mobility_policy_v6.0.rs`、`v60_apply.rs` |
| 拟人档位 v6.1 | 三档预设 Casual / Veteran / SweatyAce（反应、跟枪、锥角、抖步、闪避跳、残血补刀、泰坦转枪与锥角）；环境变量 `BPORT_TIER=Casual\|Veteran\|SweatyAce`，默认 `SweatyAce` | `sweaty_human_preset_v6.1.rs`、`v60_apply.rs::tier` |
| 去挂感瞄准 v6.2 | 默认档铁驭瞄准降到「熟练老鸟」（索敌 0.15~0.23s、跟枪 275°/s、甩枪 395°/s、锥角 ×0.94、高速空中目标折扣 0.727）；切目标时准星已在 ±22° 内 → 反应 0.085s；首甩 2.2° 过冲 0.22s 回稳 | `aim_de_robot_and_preaim_v6.2.rs`、`human_aim`、`v62_apply.rs::pilot_preset` |
| 赶路预瞄 v6.2 | 无视野目标时枪口稳在胸口水平线 -1.5°（钳 ±5°，上方有威胁 -42~-5°）；听到声音或前方 300u 有转角/门框时提前架过去；写回 `aim_cur`（真预瞄）；抓钩/滑索抬头时让位 | `compute_traverse_preaim`、`v62_apply.rs` |
| 长枪纪律 v6.2 | 带瞄具长枪（狙击/DMR/双管/G2/Hemlok/充能步枪）：敌 <560u 回撤掩体、<390u 切副武器、换弹或血 <65% 缩墙角、偏离掩体拉回、全程禁向空地前压 | `scoped_cover_discipline_v6.2.rs`、`v62_apply.rs` |
| 飞天防空 v6.2 | 侧向 ≤145u 有墙起跳墙跑；平地 ≥195u 链滑铲跳（滑铲只跟起跳配对）；友军 <260u 横向斥力防扎堆；头顶 dz>75u（听声线索 / 打我的人）抬头搜索 | `pilot_air_bias_and_anti_clump_v6.2.rs`、`v62_apply.rs` |

Tone / 北极星 保持原站位剧本，不吃「反站桩绕后」改走位，仅超射程时让位。

## 更新日志

| 版本 | 主要内容 |
|---|---|
| v7.14 | 反哨戒炮塔 + 连杀王/刷分王全局仇恨：① 解包 `englishclient_frontend…_dir.vpk → scripts/vscripts/sh_consts.gnut` 拿消耗战分值真值（GRUNT 10 / SPECTRE 15 / STALKER 20 / AIR_DRONE 10 / PROWLER 10 / SENTRYTURRET 10 / SUPER_SPECTRE 50 / MEGATURRET 50 / BOSS 100，铁驭 10、泰坦 50 走 `AT_PlayerTryStealBonusPoints` 的 PILOT_MIN/TITAN_MIN）；② gnut 新增 `px:idx:kills:deaths:score:team;` token，score 直接读引擎 `GetPlayerGameStat(PGS_ASSAULT_SCORE)`（**本局累计不衰减 → 仇恨持续全局**）；③ 新 `v714_aggro.rs`：KD 分档 k≥8&kd≥3→×1.9 / ≥6&≥2.2→×1.55 / ≥4&≥1.5→×1.25（连杀王），score≥100 且 ≥同队平均×1.35→×1.45（刷分王），铁驭 `aggro_pick_target` 与泰坦 `pick_highest_threat_target_ex_v714` 基础威胁分统一乘该乘数 → 全队集火；泰坦「>1100u 普通铁驭清零」护栏对仇恨目标开例外；`aggro_lane_v58` 的 bounty/revenge 放开小兵；④ 反炮塔：新 `v714_turret.rs` 铁驭侧接管（射程 2000u = `aisettings/npc_turret_sentry.txt` 的 `maxEnemyDist` 真值，`view_rate≥0.98` 才开火，瞄本体 + 点射节奏 + `human_combat_move` 横移，600u 内有敌铁驭让位）；泰坦侧新 `ThreatEntityKind::EnemySentryTurret` base 62（≥泰坦一半 55，普通敌人泰坦 110 / 铁驭 78）|
| v7.13 | 压枪改武器脚本真值 + 拟人化：① 解包 vpk `scripts/weapons/mp_weapon_*.txt`（65 把）+ `springs.txt`（27 根弹簧），每发 kick = `(base+random×0.5)×0.5×(soft+hard)×0.5×(hip_min+hip_max)`，稳态后坐 = `射速×|kick|/damping`；建 27 把铁驭武器真值表（r97 0.02° / car 0.07° / wingman 0.60° / 半自动手枪 0.44° / 狙击 0.27° / EVA-8 0.16°）；② 旧代码 ±7°/±14° 钳位**从未生效**（真值只有 0.02~0.6°），改为 `钳位 = 稳态×1.8`、下限 0.20°；③ **压枪拟人化**（不能像挂）：只压 72% / 80ms 一阶滞后 / 0.25° 死区（SMG 那点后坐手不动）/ ±12% 力度抖动 |
| v7.12 | 真命中盒：① 解包 `englishclient_mp_common.bsp.pak000_dir.vpk` → `models/humans/pilots/pilot_*.mdl`（MDL v53，hitbox 表 68B/条），5 个铁驭模型一致：头 60.34~71.70（中心 66.02）、颈/上胸 50.40~62.27、胸 39.37~50.51、全身 −0.89~71.70、眼 64.0 → **引擎 origin 在眼高附近，故偏移 = 实测高度−64：头 +2.0 / 胸 −19.0 / 散弹 −28.5**（此前写的头 56u/胸 36u 其实是脖子和腹部，枪线从头顶飞过）；② 运行时每 0.5s trace 实测目标盒顶/盒底/头盒区间，蹲滑自动跟随；③ 散弹打点取实测盒 47%、头部瞄准取实测头盒中心、默认盒 62% 不越头下沿；④ 散弹射程门 620u；⑤ snap 窗口 18°/10° → 9°/6° |
| v7.11 | 散弹/预瞄修正：① 散弹打点压到 28u（胸腹）、垂直预判 ×0.25、水平预判 ×1.35；② 预热转头 0→14° 线性（消除「呆住→猛甩」）、受击急转上限 420/380 → 330/300°/s；③ 丢视野 3s 内预瞄最后目击点（胸 +36u）并前推 ≤0.55s |
| v7.10 | 上压力但像真人：① 见人就射角窗 近 18°→远 10°；② 跟枪增益 近 ×1.28 → 远 ×1.05（只放大增益不动转速上限）；③ 瞄准噪声 近 ×0.85 → 远 ×1.00；④ 人类反应下限 索敌 ≥0.10s / 受击 ≥0.06s、受击爆发 1.4→1.8s；⑤ 近距马枪窗 ≤700u amp 封顶 1.15；⑥ 被打且 ≤1500u 强制转火攻击者（仍走限速） |
| v7.9b | 半自动只响一枪 → `fire_gate` 改每 tick 松/按键交替（60Hz ⇒ 30 click/s 上限，由引擎按射速截断） |
| v7.9 | 半自动扣成全自动 + 刚枪机动：① `fire_gate` 放行；② 刚枪左右机动 A-D 抖步 / 原地 bhop / 侧墙蹭墙跑 + 主动前压；③ 近身仍走 v7.6 一拳秒杀 |
| v7.8 | 开火频率 + 中远距交战：① 射速两档（rps×1.30 / 节拍贴满）+ 锥角 ×1.32；② 视距 3000→4800（中远距交战，`far_comp` 回收惩罚）；③ 残血（<50%）才找掩体、满血硬刚 |
| v7.7 | 准度 +两档 + 胸/头打点 + 受击爆发（铁驭）：① 常驻 噪声×0.62 / 开火锥角×0.72 / 跟枪增益×1.18 / 索敌-受击反应×0.80；② 打点 `aim_mood_v77`：默认胸口 +36u、头 +56u，头窗 48%（20% 稳头 0.50/0.78 + 28% 略抖头 0.80/0.90），马枪窗 26%→10%；③ 被真人打后 1.4s 爆发窗：噪声×0.50 / 锥角×1.35（更早扣扳机）/ 跟枪×1.15 / 反应×0.55 / 半自动强制满速 / 整段锁头 56u；泰坦未改 |
| v7.6 | 雷/烟/炸蛛强化闪避 + 距离曲线 + 近身一拳秒杀：① gnut `TF2BOT_FastThreats()`（~8Hz）快照 4 雷 + 电烟投掷弹（kind5，vpk 真值 fuse 0 / 半径 210 / 重甲 800）+ 炸蛛 Tick（kind6：`npc_frag_drone` + 飞行物 `mp_weapon_frag_drone`，真值 Health 60 / 自爆延迟 1.25s / 引爆距离 100u）+ 电烟体积 `sm:`；② 逃生：按 g=750 真值弹道推落点 + 引信 age 位置匹配估算 + 16 方向 trace 打分（墙检 ≥0.86）+ 方向滞回，铁驭雷快炸时起跳 / 泰坦走不出去交冲刺；炸蛛隔墙不躲、有视线 ≤950u 优先射杀、≤165u 直接拍爆；③ 距离曲线（越近）：索敌/受击反应 ×0.40（220u）→×1.0（1200u+）、开火锥角 ×1.90、瞄准噪声 ×0.68、跟枪增益 ×1.35、跟枪角速度上限 ×1.55、压枪补偿 1.0→0.82、预判前推 ×1.35、半自动 ≤520u 贴满速泼水、出口视角限速 铁驭 300→420 / 泰坦 330→400；④ 近身一拳秒杀：敌铁驭 ≤185u（泰坦 ≤300u）→ 清开火/技能/蹲 + 视角贴胸 + Melee + 前压，冷却 0.45/0.55s |
| v7.5b | 破片雷加移动目标提前量迭代（4 次 t_fly 自洽）｜并行物理仿真（numpy 向量化 + Pool(14)，96 格 × 1500 = 144k 条弹道 / 0.37s）：clean 空爆 97.6%·击杀 100%；real（瞄准 σ0.6° + 60Hz cook 定量）空爆 96.0%·击杀 100%；noisy（cook σ0.05s）52.7%/33.1% ⇒ cook 必须精确不抖 |
| v7.5 | 距离-精度曲线 + 狙击枪精度 + 真值破片雷 + 被狙复仇：① 非狙 <300u 锥角×0.70/噪声×0.78 → <700 0.88/0.90 → <1300 1.08/1.08 → >1300 1.25/1.20；狙/DMR <400 0.86/0.90 → <1000 0.62/0.70 → <1800 0.50/0.55 → >1800 0.42/0.45（越远越准，仍吃 v7.4 马枪窗）；② 破片雷改用 vpk 解包真值（`projectile_launch_speed`=1100、`grenade_fuse_time`=3.25、`GRAVITY`=750、`projectile_launch_pitch_offset`=8°、`projectile_inherit_owner_velocity_scale`=1.0、`toss_time`=0.33），反解 `|v_req(t)−own_v|=1100` 双根，优先小 cook 高弧、顶点超天花板退低弧 → 颗颗空爆；③ 被狙复仇（持久仇恨 60s）：攻击者武器 ∈ {sniper, dmr, doubletake} → >760u 冲刺贴近、240~1500u 空爆雷，复活不丢 |
| v7.4 | 拟人化限速 + 防跳变：① 跟枪 290→252°/s、甩枪 420→345°/s，切目标 0.40s 增益 0.60→1.0 建立（不瞬锁）；② 噪声谐波 1.9/4.1Hz → 0.9/2.1Hz，甩枪阈值 7.5°→11°；③ `aim_mood` 情绪窗：26% 块马枪（噪声×2.10 锥角×1.45）、8% 块运气好连爆头（噪声×0.42 锥角×0.72 抬 56u）；④ 即时命中枪预判跟枪 0.06~0.13s；⑤ 受击延迟 0.09~0.14 → 0.04~0.09s + 0.9s 压制窗（锥角×2.2，正面 ±40° 直接扣扳机）；⑥ 出口视角限速 300°/s（泰坦 330）并回写 `aim_cur`，治击杀回放超高速跳变 |
| v7.3 | 射速 / 压枪 / 预瞄区 / 远距受击 / 扎堆禁蹲：① 删 `frameCount/2%4` 的 3/4 占空比与 `is_timedout(last_shot,0.8)` 锁火，改为武器表（模式 + 发/s）驱动——连射 100% 按住由引擎按武器上限出弹，半自动按 `1/射速` 节拍点射（`v73_apply::fire_spec` / `fire_gate`）；② 压枪：读 `CPlayer.m_currentFrameLocalPlayer.m_vecPunch{Base,Weapon}_Angle` 反向抵消（钳 ±7°/±4°），连射中噪声 ×0.70、跟枪 ×1.12；③ 反应提速：索敌 0.115~0.18s（预瞄到位 0.065s）、跟枪 290°/s、甩枪 420°/s、锥角 ×0.90；④ 远距受击：0.10~0.20s 后 300°/s 转向攻击者 + 0.55s 一次侧跳/冲刺（2.2s 窗口）；⑤ 预瞄区（准星 ≤16° 且在武器射程内）：半自动节奏抖动 1.00~1.04、锥角 ×0.80、噪声 ×0.75；⑥ 240u 内同队 ≥2 人：清 Duck + 断蹲闩锁 + 横向斥力散开 |
| v7.2 | 铁驭反泰坦门控 + 撤退真掩体：只有当敌方泰坦是浪人/北极星、且手上是充能步枪/Archer 时才走反泰坦流程（其余五机反杀率 ≤0.03%，直接跑）+ 撤退方向从直线背对改 `pick_best_cover()` 真掩体（1000 万场：铁驭露头占比 89.5%）；依据 `tools/mvsim/results/tp_v7core.log`、`rare10m.log` |
| v7.1 | 核心时机按仿真标定：Northstar / Legion / Ion 去掉 1050u 距离门限（到位即开）、Tone 收紧到 `hp<0.55 && <820u`；依据 `tools/mvsim/results/gate_*.log`（5 组 × 23 图 × 49 对 × 250 轮 = 140 万场） |
| v7.0 | 机动重写：`mv_core.rs` 零依赖判定核（DLL 与仿真同源）+ `mobility_v7.rs` 适配层 + `tools/mvsim` 60Hz Source 物理仿真（泰坦/铁驭对战、核心门限、极小概率、全流程） |
| v6.11 | 机动重做 + 钩爪三式 + 战术技能：兔子跳高速维持（着地当帧连跳/纯侧移/880 收力）、失速蹭墙救速、连续蹭墙跳（0.30s 蹬墙叠速）、空中漂移门槛 150；钩爪 极限跳（最大射程 + 抓前起跳）/ 过墙角（蹭墙 + 硬拧 90°）/ 蜘蛛侠（快发快断卡冷却），冷却拆成独立 `grapple_next`（0.28s / 0.05s）；激素拳皇（不开枪抢身位 + 210u 出拳 0.55s）、隐身仅在敌人不可见时开、捏雷加速（frag boost）；机动表 J/S/H 与钩爪锚点全部由地图几何重烘（23 图） |
| v6.3 | 底层 3 点微改 + 高速路线选择 / 边跑边打底线 / 真抛物线雷（Source pitch 负值=抬头、0.72 提前量、空爆捏雷）/ 预瞄狙击收口 |
| v6.2 | 去挂感瞄准 + 赶路胸口水平预瞄 + 长枪掩体纪律 + 飞天防空防扎堆：`aim_de_robot_and_preaim`（SweatyAce 的铁驭瞄准数值被熟练老鸟档顶掉；预瞄到位反应 0.085s；首甩过冲回稳）+ `scoped_cover_discipline`（长枪回掩体/切副武器/禁前压）+ `pilot_air_bias_and_anti_clump`（找墙起跳、平地链滑铲跳、友军斥力、抬头防空）；接线层 `v62_apply.rs`，铁驭在 v5.9 之后 / v6.0 之前跑，v5.5/v5.7 接管或 v5.9 听声瞥枪接管时让位；泰坦只吃预瞄 |
| v6.1 | 三档拟人预设 `BotDifficultyTier`（Casual / Veteran / SweatyAce）：反应、跟枪/甩枪、开火锥角、抖步换向、受击闪避跳、残血补刀、泰坦转枪与锥角全部可按档切换；`BPORT_TIER` 环境变量覆盖，默认 `SweatyAce` |
| v6.0 | 双通道跑打：`dual_channel_mixer_v6.0`（Body 世界方向 + Eyes 准星，tick 末尾统一世界→视角投影）+ `weapon_mobility_policy_v6.0`（腰射跑打 / 短开镜 / 泰坦不锁脚三类策略）；开火/开镜不再停脚；接线层 `v60_apply.rs` |
| v5.9 | 听声辨位与受击反击：`audio_awareness`（半径/延迟/误差全按参考参数）+ `hit_react_evade`（铁驭受击扭身/跳蹲/残血撤）+ `titan_audio_and_hit_react`（泰坦听声防偷背/开盾/横冲/交烟）；铁驭听声预瞄接管旧版 v5.1.1（更灵敏）；声音事件用物理代理喂入（开火 `m_lastFiredTime` / 喷气 / 泰坦重步 / 电烟 / 骑乘） |
| v5.8.1 | 泰坦轻量接入战报系统：远端普通铁驭清零战报加分（护栏）；泰坦也吃换线偏航（`pick_titan_safe_lane`，risk≥1.9） |
| v5.8 | 战报感知与全局仇恨脑：gnut `kf:` token（`AddCallback_OnPlayerKilled`）→ 团队 tracker；目标倾斜 +26 制裁 / +20 复仇 / +16 集火；连死换线偏航；顺带修 gnut `hz:` 段 catch 变量重名（曾导致 SERVER 脚本编译失败被踢回主菜单） |
| v5.7.3 | 泰坦侧接 v5.5 雷烟规避：`hazard` 构造抽成 `collect_enemy_hazards`（铁驭 / 泰坦共用），`v57_apply` 更名段 1a 触发停火+放蹲+逃跑+Dodge；蹲射打断加 `!hazards.is_empty()` |
| v5.7.2 | 泰坦自有电子烟阵营校验 + 留烟反骑乘（`is_enemy_electric_smoke`）；铁驭侧 hazard 不再硬编码 `is_enemy:true` |
| v5.7.1 | 泰坦矮门蹲射 + 安全起身（浪人 / 突脸烈焰 / 贴脸 <360u 禁用） |
| v5.7 | 泰坦读盾/骗技能 + 团队配合 + 铁驭反泰坦节奏 / 捏雷 / 滑铲跳与战术技能；任一 v5.7 模块激活即 `taunt.cancel()` |
| v5.5 + v5.6 | 雷烟规避、抓钩骑泰坦、蹭墙跳、北极星找枪线；gnut 加 `hz:`（投掷物）/`sm:`（电烟）token |
| v5.4 | 击杀后社区嘲讽（3 人格 5 风格），安全门控：掉血 / 敌 900~1500u / 骑乘 160u / 捡电池 |
| v5.3.5 | 泰坦拟人化收尾：卡视野拉扯（trace 判左右掩体 120u/95u）、北极星满蓄力、被偷电池下机捡回 |
| v5.3.2 | 泰坦墙角脱困：4 向墙距 + V 型墙角口袋 + 门口拉扯 |
| v5.3.1 | 首个公开版：相对上游的隐私清理、个人路径改相对 + `TF2BOT_MOBILITY_DIR`、ConVar 默认值修复 |

判活串统一前缀：`TF2BOT v5.7 ` / `TF2BOT v5.7.2 ` / `TF2BOT v5.7.3 ` / `TF2BOT v5.8 ` / `TF2BOT v5.8.1 ` / `TF2BOT v5.9 ` / `TF2BOT v6.0 ` / `TF2BOT v6.2 ` / `TF2BOT v6.3 ` / `TF2BOT v6.9 ` / `TF2BOT v6.11 ` / `TF2BOT v7.5 ` / `TF2BOT v7.6 ` / `TF2BOT v7.7 ` / `TF2BOT v7.8 ` / `TF2BOT v7.9 ` / `TF2BOT v7.11 ` / `TF2BOT v7.12 ` / `TF2BOT v7.13 ` / `TF2BOT v7.14 `（900ms~1s 限频，写入 `R2Northstar/logs/nslog*.txt`）。

- v5.8 / v5.8.1：`kf: n= seq= bounty=`、`aggro: pilot|titan bot= tgt= bonus= flags=`、`lane: bot= cur= risk= -> best=`、`titan_lane: bot= cur= risk= -> best=`
- v5.9：`iron_hit: evade= retreat= jump= crouch= tact= preaim= vis= yaw=`、`titan_react: preaim= shield= dash= smoke= melee= rear= behind= yaw=`
- v6.0：`mixer selfcheck: east body south dir -> forward= side= right_positive= tier=`、`run_and_gun: iron w= dist= ground= ads= hip= scale= inject= stop= tier=`、`run_and_gun: titan cls= …`
- v6.2：`pilot: w= preaim= pitch= longgun= back= sidearm= clump= air_jump= slide= overhead= vis= dist= speed=`、`sidearm_switch: w= dist= hp=`、`titan_preaim: pitch= cue= vis=`
- v6.3：`frag: pitch= yaw= cook= fly= dist=`（空爆解算，1s 限频）
- v6.9：`fragboost: spd= hp= yaw=`（捏雷加速）
- v7.x：`TF2BOT v7.7 aim:`、`TF2BOT v7.6 hazard:`、`TF2BOT v7.6 tick_shoot:`、`TF2BOT v7.6 tick_melee:`、`TF2BOT v7.6 melee_kill:`、`TF2BOT v7.5 grapple-melee:`、`TF2BOT v7.9 gravstar boost:`、`TF2BOT v7.11 jumpgate:`、`TF2BOT v7.8 fire:`（射速档/锥角/视距/残血门）、`TF2BOT v7.9 duel:`（刚枪机动）、`TF2BOT v7.12 box:`（实测命中盒 top/bot/head/grp）、`TF2BOT v7.13 recoil:`（武器真值钳位 + 拟人压枪参数）、`TF2BOT v7.14 turret:`（铁驭拆炮塔 pilot/ent/d）、`TF2BOT v7.14 bounty:`（全局仇恨表 n/hot/top=idx:mult:kd:k:d:score:tag）
- v6.11：`mob: air_ratio X / peak_spd N / grapple_ok A / slide_ok B / zipline_ok C / bhop_ok D / wall_scrape E / wall_kick F`（30s 一条，看 peak_spd 是否站上 550+、wall_kick 是否连涨）

## 真人 MVP 探针

内联在 `mods/TF2BOT.OfflineDelayedBots/.../offline_delayed_bots.gnut`（`tools/bake/mvp_probe_v4.7_standalone.gnut` 为同逻辑独立参考版）。

| 项 | 值 |
|---|---|
| 开关 | ConVar `tf2bot_mvp_probe`，默认 0（关=零开销） |
| 采样 | 跳过 `IsBot()`，约 5Hz，写入 `nslog*.txt` 单行 CSV：`MVP_SAMPLE` / `MVP_KILL` |
| 分析 | `python3 tools/bake/analyze_mvp_logs.py <R2Northstar>/logs/nslog*.txt` |

## 烘焙资产

| 目录 | 内容 | 格式 |
|---|---|---|
| `data/mobility/` | 23 图静态机动表（运行时读，v6.11 由碰撞几何全量重烘） | 60u 量化格：`J kx ky kz` 禁跳 / `S kx ky kz mask` 膝高障碍 / `H kx ky kz dir` 滑铲跳直线段 |
| `data/anchors/` | 23 图 `grapple_anchors`（v6.11 重烘：露天净空≥400u + 四向无膝挡，k-center 24 点） / `pilot_indoor_anchors` / `titan_flank_routes` + `_report.md` | JSON，由 `patch_gnut_anchors.py` 内联进 gnut |
| `tools/bake/` | 解包 → 采样 → 烘焙 → 导出 全链路 + 探针 + 仿真 + 分析 | 见 `tools/bake/README.md` |
| `tools/mvsim/` | 60Hz Source 物理仿真器（机动 / 泰坦与铁驭对战 / 核心门限 / 全流程 / 策略搜索）+ `results/` 全量落盘与数值来源表 | 见 `tools/mvsim/results/README.md`、`PROVENANCE.md` |

数据全部由自有工具从地图几何派生，非官方资产。

## 构建

| 项 | 值 |
|---|---|
| 工具链 | `rust-toolchain.toml` 指定 nightly + target `x86_64-pc-windows-gnu`（`.cargo/config.toml` 已设） |
| 链接器 | llvm-mingw 的 `x86_64-w64-mingw32-clang`；`libgcc.a` / `libgcc_eh.a` 软链到 llvm-mingw 的 `libclang_rt.builtins` / `libunwind.a` |
| 去个人路径 | 可选 `--remap-path-prefix=<home>=build` |

```bash
export PATH=<llvm-mingw>/bin:$HOME/.cargo/bin:$PATH
export RUSTFLAGS="-C linker=x86_64-w64-mingw32-clang -L <shim-dir>"
cargo build -p bp_ort --release
<llvm-mingw>/bin/llvm-objdump -p target/x86_64-pc-windows-gnu/release/bp_ort.dll | grep -A4 'Export Table'
```

导出表须含 `CreateInterface` 与 `DllMain`。

相对上游的修改集中：`bp_ort/src/bots/**`（铁驭与泰坦 AI）、`bp_ort/src/bots/cmds/**`（泰坦模块）、`rrplug/src/high/squirrel.rs`（`sq_call` 后 `sq_poptop`，修 SQVM `_top` 泄漏 + 只读采样探针）、`Cargo.toml`（rrplug 改 path 依赖）。

## 致谢

| 项目 | 用途 |
|---|---|
| [catornot/bp-ort](https://github.com/catornot/bp-ort)（bp 原版） | 上游 Rust Northstar Bot 框架（Apache-2.0） |
| [ze1245019-cyber/Titanfall2-OfflineBot](https://github.com/ze1245019-cyber/Titanfall2-OfflineBot)（bp 离线版） | 离线 Bot 补丁基础 |
| [R2Northstar/Northstar](https://github.com/R2Northstar/Northstar)（北极星） | Mod 加载器与私服框架 |
| [R2Northstar/NorthstarNavs](https://github.com/R2Northstar/NorthstarNavs) | 社区 navmesh |
| [pg9182/tf2vpk](https://github.com/pg9182/tf2vpk) | VPK 解包与 LZHAM 解码 |
| [snake-biscuits/bsp_tool](https://github.com/snake-biscuits/bsp_tool) | `.bsp` 静态解析 |
| [snake-biscuits/io_import_rbsp](https://github.com/snake-biscuits/io_import_rbsp) | Blender `.bsp` 可视化 |

## 许可证与声明

| 项 | 内容 |
|---|---|
| 许可证 | Apache-2.0（`LICENSE`，沿用上游）；相对上游的修改见「构建」节与源码注释（Apache-2.0 §4(b)） |
| 归属 | 社区模组，与 Respawn Entertainment / Electronic Arts 无关 |
| 资产 | 仓库不含 Titanfall 2 官方 `.vpk` / `.bsp` / 贴图 / 音频 |
