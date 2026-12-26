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
| 铁驭反应 | 受击急转 0.16~0.28s；听枪声辨位（慢于受击、带概率与冷却） | `update_damage_react`、`basic_combat.rs` 听声状态机 |
| 铁驭投掷 | 榴弹抛物线解算 + 速度提前量 + 140u 防自爆净空 + 温雷 | `solve_grenade_ballistics` |
| 瞄准 | FOV 门控 铁驭 ±55°/±42°、泰坦 ±80°/±55°；单帧角速度钳位 260 / 380（受击）/ 320°/s；确认延迟 0.30 / 0.10~0.14s | `human_aim`、`titan_optics` |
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

Tone / 北极星 保持原站位剧本，不吃「反站桩绕后」改走位，仅超射程时让位。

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
| `data/mobility/` | 21 图静态机动表（运行时读） | 60u 量化格：`J kx ky kz` 禁跳 / `S kx ky kz mask` 膝高障碍 / `H kx ky kz dir` 滑铲跳直线段 |
| `data/anchors/` | 21 图 `grapple_anchors` / `pilot_indoor_anchors` / `titan_flank_routes` + `_report.md` | JSON，由 `patch_gnut_anchors.py` 内联进 gnut |
| `tools/bake/` | 解包 → 采样 → 烘焙 → 导出 全链路 + 探针 + 仿真 + 分析 | 见 `tools/bake/README.md` |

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
