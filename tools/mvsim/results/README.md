# 仿真落盘 (mvsim 输出)

`tools/mvsim`（60Hz Source 物理的机动/战斗仿真器）跑出的全量结果，**全部真值、无虚构**。
数值来源表见 `PROVENANCE.md`（A 解包真值 / B DLL 真实策略 / C 测量模型 / D 缺口 / E 全流程 / F 技能核心）。

## 有效口径（v7.2 装机依据）

| 文件 | 规模 | 说明 |
|---|---|---|
| `tt_v7core.log` | 23 图 × 49 对 × 1000 轮 = 1,127,000 场 | 泰坦 vs 泰坦，**开核心 + 近战有冷却 + 剑 800(MP) + 核心真值** |
| `tp_v7core.log` | 193.2 万场 | 铁驭 vs 泰坦 双向；铁驭反杀率 Ronin 6.59% > Northstar 2.35% >> 其余 ≤0.03% |
| `gate_*.log` | 5 组 × 140 万场 | 核心激活门限扫描：持续伤害核心越早开越强（Northstar/Legion/Ion），有输出窗口的核心越晚开越强（Scorch/Tone） |
| `rare10m.log` | 10,000,000 场 | 极小概率事件：铁驭露头占比 89.5%、泰坦 3s 内杀铁驭 71.3% |
| `flow*.log` | 每模式 23 图 × 600 轮 = 13,800 场 | 全流程对局（attrition / pvp / titanbrawl / lts） |
| `csearch.log` / `verify_csearch.log` | 12 代 × 16 个体；复验 20 轮 × 23 图 × 16 人 | 策略搜索初值 K/D 1.086 → 复验 0.984 < 1，**判过拟合，不采用** |
| `routes_pilot_v80_big.jsonl` | 3,652 条 | 铁驭机动路线库（最快 985~1052 u/s） |
| `bake.log` | — | 路线烘焙日志（路径已脱敏为 `$HOME`） |

## 作废口径（不复用，仅存档）

`superseded/` 下：`tt_base1000.log`（**没开核心**的假基线，TTK 差约 3 倍）、`tt_core.log`、`tp.log`、`tt_sweaty.log`
（三份均早于「近战加冷却 / 剑改 MP 800 / 补 Northstar·Ronin 核心真值」，数字不可引用）。

## 复现

```bash
# 单模块（示例：泰坦 vs 泰坦 1000 轮）
cargo build --release --manifest-path tools/mvsim/Cargo.toml
tools/mvsim/target/x86_64-unknown-linux-gnu/release/mvsim tt 1000 > tt_v7core.log
# 全套脚本（沿用 $HOME 路径，按本机改）
bash run_big.sh
```
核心默认开（`MVSIM_NOCORE=1` 才关）。
