# 泰坦/铁驭 超大杯仿真 结论 (全部真值 + 真实策略, 无虚构)
来源表见 PROVENANCE.md。机器: Ryzen 7 9700X 16T, 5 路并行满载 (load 50+)。

## 1. 泰坦 vs 泰坦 — 3,381,000 场 (23 图 × 49 对 × 3000 轮)
对阵平均胜率排名: Scorch 93.3% > Legion 75.0% > Tone 60.2% > Monarch 54.5% > Ion 50.3% > Ronin 15.9% > Northstar 0.9%
平均 TTK 9.50s ｜ 对泰坦甲命中 87.6% ｜ 平均 doom 率 65.9%
(注: Scorch 主武器脚本是 #base xo16 的 stub, 只能用继承值 120/100+12发/s → 数值口径已标注)

## 2. 铁驭 vs 泰坦 (双向) — 1,932,000 场 (23 图 × 7 泰坦 × 5 反泰坦武器 × 3 档 × 800 轮)
- 满血泰坦 1v1 铁驭反杀率 ≈ 0~0.1% (仅 Ronin + 充能步枪/Archer 达 15~17%)
- 泰坦杀铁驭 TTK 0.5~1.8s (真武器伤害 + preset 反应 0.24~0.36s)
- 泰坦对铁驭命中率 31~47%, 铁驭对泰坦命中 81~95%

## 3. 极小概率事件 — 10,000,000 场
铁驭杀泰坦 1.126% (1/89) ｜ 泰坦进 doom 1.943% ｜ doom 后弹射存活 1.126%
泰坦近战杀铁驭 7.936% (1/13) ｜ 泰坦 0 伤杀铁驭 3.560%
铁驭 >4000u 命中 0 次 (0/1e7) ｜ 铁驭 1s 内反杀 0 次 ｜ 泰坦 3s 内杀铁驭 71.30%
铁驭命中<20% 3.85% ｜ 泰坦命中<10% 11.42% ｜ doom 后被杀死占 doom 场次 57.9%
平均 TTK 2.49s ｜ 铁驭平均露头占比 89.5%

## 4. 铁驭机动路线库 — 3,652 条 (23 图 × 5 档长度 × 4 类场地; 已上线 bake_all_maps 增量扩展)
最快: mp_lf_stacks 中/wall 1052u 均速 985 (平跑 272) ｜ mp_lf_traffic 短/flat 962u 980 u/s
超长档最优: mp_lf_stacks wall 3720u 均速 568 墙跑 88%
躲枪线(dodge_line)路线占 11.6%
图覆盖 23/23, 每图 11~371 条

## 5. 战斗策略搜索 (16 人满配 60s, 真装备/真 preset, 线上口径) — 12 代 × 16 个体
最优 K/D 1.086 vs 默认: sg=324 seek=270 near=143 ck=0.60 air_c=19 kout=0.36 touch=53 ride=1 sw=0

## 6. 全流程对局 (铁驭+泰坦+小兵) — 每模式 23 图 × 600 轮 = 13,800 场 (8v8, 240s)
- attrition(500 票, 45s/75s 小兵波次, 180s 泰坦条): 比分 81.3:75.3, 铁驭击杀 15.7:14.6, 泰坦击杀 0.0:0.0, 小兵 2.7:2.5, 按场次胜率 51.9%/43.7%
- pvp(无泰坦/小兵): 比分 146.5:135.9, 击杀 29.3:27.2
- titanbrawl(全泰坦): 泰坦击杀 16.5:16.3 (两队对称)
- lts(全泰坦单命): 泰坦击杀 2.4:2.4, 对局 240s 内

## 未建模(不猜)
Scorch 引擎内铝热数值 / rodeo 偷电池 / 技能与核心 / Legion 远近模式切换 / 铁驭 rodeo

---
## 7. v7.1 追加 (16:38-16:40) — 核心门限 5 组实验 + csearch 复验
来源: gate_inf/1500/1050/600/600hp55.log (各 23 图 × 49 对 × 250 轮 = 281,750 场, 用时 ~206s),
      verify_csearch.log (23 图 × 20 轮 × 16 人 = 7360 场), tt_v7core/tp_v7core (v7 口径, 近战有 CD + 剑 800 + 核心真值)
### 7.1 核心门限实验 (同组内双方用同一门限)
| 门限 | 平均TTK | Legion | Ion | Northstar | Scorch | Tone | Monarch | Ronin |
|---|---|---|---|---|---|---|---|---|
| ∞ (到位即开) | 5.55s | 99.8% | 83.5% | 66.4% | 50.0% | 33.6% | 8.5% | 8.2% |
| <1500u | 7.01s | 94.7% | 81.2% | 62.2% | 53.4% | 38.2% | 12.2% | 8.0% |
| <1050u (=DLL 现状) | 8.40s | 90.3% | 77.4% | 57.3% | 57.7% | 43.0% | 16.2% | 8.2% |
| <600u | 10.14s | 89.0% | 71.1% | 47.4% | 64.7% | 46.9% | 22.7% | 8.0% |
| <600u & hp<0.55 | 12.15s | 87.3% | 61.4% | 34.0% | **82.7%** | **53.6%** | 25.8% | 5.1% |
→ 结论: **持续 dps 核心 (Legion/Northstar/Ion) 越早开越强** (门限∞ 比 1050 多 +9.5/+9.1/+6.1 点);
  **需要窗口的核心 (Scorch 4500 一击 / Tone Salvo 2s) 越憋越强** (Scorch 50.0 → 82.7, Tone 33.6 → 53.6);
  Ronin 剑核全场 8% 无差 (它的胜负不吃门限), Monarch 只有升级核心 → 不作判据。
### 7.2 已落地 DLL v7.1 (commit 0dcd74a, md5 742da5897626155e5bf6cd93f9369fa4, 3,160,064B)
- titan_playbooks.rs: Northstar/Legion core 去掉 1050u/HP 门限 (到位即开); Tone 收紧到 hp<0.55 && <820u
- titan_v502.rs: Ion 激光核心去掉 <1050u 门限
- 未改: Scorch (现状即最憋档)、Ronin
### 7.3 csearch 最优参数 → **判否, 不采用**
- csearch 报 K/D 1.086 (12 代×16 个体, 3 轮/个体 → 噪声大)
- 20 轮 × 23 图 × 16 人大样本复验: 候选 vs 当前默认 **K/D = 0.984** (击杀 10205), vs 基线只冲刺 1.041
- → 搜索出的 sg324 seek270 near143 ck0.60 kout0.36 touch53 sw0 **不优于** mv_core::Policy::default (sg300 seek275 near120 ck0.40 air_c20 kout0.66 touch82 sw=true) → Policy 默认值不动
- 教训: csearch 的 3 轮/个体太小, 任何 csearch 出来的 best 必须先过 verify (20 轮) 才准装
### 7.4 其他仿真数据能直接换成 bot 行为的备选 (未实施, 需更大改动)
- tp_v7core: 铁驭反泰坦成功率 Ronin 6.59% > Northstar 2.35% >> 其余 ≤0.03% (Scorch/Monarch 0.00%) → bot 铁驭只该对 Ronin/Northstar 做反泰坦流程, 见其他五机直接跑
- tp_v7core 武器: ChargeRifle 3.12% ≈ Archer 2.95% >> SMR 0.38% >> Thunderbolt 0.01% / MagLauncher 0.00%
- rare10m: 铁驭平均露头 89.5% (几乎全程暴露) → 掩体纪律仍是最弱点; 泰坦 3s 内杀铁驭 71.3%
- bake: routes_pilot_v80_big.jsonl 3652 条 (最快 985 u/s) 可作新机动表候选

### 7.5 v7.2 落地 (16:43, commit cb3783a, DLL md5 d419b6bf23bc63682277181259cce1bc, 3,157,504B)
- tp_v7core (193.2 万场) → 铁驭反泰坦门控 (bp_ort/src/bots/cmds/v57_apply.rs):
  只在敌泰坦 = Ronin (6.59%) / Northstar (2.35%) 且副武器 = ChargeRifle (3.12%) / Archer (2.95%) 时才走 anti_titan 状态机;
  其余 5 泰坦 (Scorch/Monarch 0.00%, 其余 <=0.03%) 或 SMR/Thunderbolt/MagLauncher → 不进反泰坦
- rare10m (1000 万场, 铁驭平均露头 89.5%) → 反泰坦撤退方向从「直线背对泰坦」改为 pick_best_cover() 真掩体点
  (basic_combat::pick_best_cover 提升可见性; 无掩体才回退背离方向)
- tt_v7core/tp_v7core 数字口径: 近战有 CD + 剑 800 (MP 真值) + Northstar/Ronin 核心真值, 旧 tt_base1000/tt_core/…stale 作废

## 8. 发布（v7.2，12-29 16:57）

- 仓库 `Xiyinnnnnn/bp-ort-plus`：main 已推到 `4834277`（v7.0 36ea09d → v7.1 0dcd74a → v7.2 cb3783a → 文档+仿真资产 4834277），tag `v7.2`。
- Release 资产 `bp-ort-plus-v7.2-win64.zip`（10,836,775 B，md5 `91f291a8a9a1f979047e3f1fdb6d0b22`），内含读取自 remap 重编的 DLL（3,156,480 B，md5 `010731e21849cdc6739afcda02d4e5b9`，本机路径串 0 条）。
- 本章全部结论与日志随仓库 `tools/mvsim/results/` 一起公开；作废口径（没开核心的 `tt_base1000`、近战无冷却的三份旧日志）放 `results/superseded/` 并注明不可引用。
- 已装机（`R2Northstar/plugins/bp_ort.dll` = 上述 md5）。
- 仍缺：物理常量标定（等实机 mv 日志）；`bake` 路线库未接进 DLL；`~/tf2-maps/static_logs_hi` 与 `libtf2lzham.so` 不在本机 → 路线重烘跑不了。
