#!/bin/bash
# 超大杯并行: 5 路同时榨 16 线程 (AMD 9700X 16T), 全部真实解包数值 + 真实 23 图几何
B=$HOME/work/bp-ort-opensource/target/x86_64-unknown-linux-gnu/release/mvsim
O=$HOME/work/tf2bot-tune/big
cd $HOME/work/bp-ort-opensource/tools/mvsim
date +%s > $O/.t0
# 1) 铁驭机动路线 超大杯: 5 档长度 × 4 类场地 × 23 图
MVSIM_BAKE=1 MVSIM_PER=40 MVSIM_CAP=40 MVSIM_ATTEMPT=800 MVSIM_MODES=flat,wall,roof,indoor \
  MVSIM_OUT=$O/routes_pilot_v80_big.jsonl $B > $O/bake.log 2>&1 &
# 2) 泰坦 vs 泰坦: 23 图 × 49 对 × 3000 轮 = 3,381,000 场
MVSIM_TITAN=tt MVSIM_REPS=3000 MVSIM_SK=0 $B > $O/tt_sweaty.log 2>&1 &
# 3) 泰坦 vs 铁驭: 23 图 × 105 格 × 800 轮 = 1,932,000 场
MVSIM_TITAN=tp MVSIM_REPS=800 $B > $O/tp.log 2>&1 &
# 4) 极小概率事件专项: 10,000,000 场
MVSIM_TITAN=rare MVSIM_N=10000000 $B > $O/rare10m.log 2>&1 &
# 5) 战斗策略搜索 (已上线口径, 16 人满配 60s, 真装备/真 preset)
MVSIM_CSEARCH=1 MVSIM_GENS=12 MVSIM_POP=16 MVSIM_REPS=3 MVSIM_MATCH_T=60 $B > $O/csearch.log 2>&1 &
wait
date +%s > $O/.t1
