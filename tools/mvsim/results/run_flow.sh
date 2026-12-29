#!/bin/bash
B=$HOME/work/bp-ort-opensource/target/x86_64-unknown-linux-gnu/release/mvsim
O=$HOME/work/tf2bot-tune/big
cd $HOME/work/bp-ort-opensource/tools/mvsim
# 等前面三路(烘焙/泰坦对泰坦/1000万稀有事件)跑完再上全流程, 避免过度争抢
while pgrep -f "MVSIM_(BAKE|TITAN)=" >/dev/null 2>&1 || pgrep -x mvsim >/dev/null 2>&1; do sleep 20; done
date +%s > $O/.tflow
MVSIM_FLOW=1 MVSIM_REPS=600 MVSIM_MATCH_T=240 MVSIM_GAMEMODE=0 $B > $O/flow0_attrition.log 2>&1 &
MVSIM_FLOW=1 MVSIM_REPS=600 MVSIM_MATCH_T=240 MVSIM_GAMEMODE=1 $B > $O/flow1_pvp.log 2>&1 &
wait
MVSIM_FLOW=1 MVSIM_REPS=600 MVSIM_MATCH_T=240 MVSIM_GAMEMODE=2 $B > $O/flow2_titanbrawl.log 2>&1 &
MVSIM_FLOW=1 MVSIM_REPS=600 MVSIM_MATCH_T=240 MVSIM_GAMEMODE=3 $B > $O/flow3_lts.log 2>&1 &
wait
date +%s > $O/.tflow1
