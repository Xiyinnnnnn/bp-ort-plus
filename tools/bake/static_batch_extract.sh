#!/usr/bin/env bash
# 21 张多人图: 静态解包 .bsp + .ent → 静态 MP2 采样日志
set -u
VPK=~/.local/share/Steam/steamapps/common/Titanfall2/vpk
OUT=~/tf2-maps
LOGS=$OUT/static_logs
mkdir -p "$LOGS"
MAPS="mp_angel_city mp_black_water_canal mp_colony02 mp_complex3 mp_crashsite3 mp_drydock mp_eden mp_forwardbase_kodai mp_glitch mp_grave mp_homestead mp_lf_deck mp_lf_meadow mp_lf_stacks mp_lf_township mp_lf_traffic mp_lf_uma mp_relic02 mp_rise mp_thaw mp_wargames"
for m in $MAPS; do
  log="$LOGS/nslog-static-$m.txt"
  if [ -s "$log" ]; then echo "[skip] $m 已有静态日志"; continue; fi
  d="$VPK/englishclient_$m.bsp.pak000_dir.vpk"
  [ -f "$d" ] || { echo "[warn] $m 无 vpk: $d"; continue; }
  python3 $(dirname "$0")/tf2vpk_extract.py "$d" "maps/$m.bsp" "$OUT/$m.bsp" 2>/dev/null || { echo "[fail-extract] $m"; continue; }
  for k in env fx script snd spawn; do
    python3 $(dirname "$0")/tf2vpk_extract.py "$d" "maps/${m}_$k.ent" "$OUT/${m}_$k.ent" >/dev/null 2>&1 || true
  done
  python3 $(dirname "$0")/static_map_sample.py "$OUT/$m.bsp" "$log" 140 || echo "[fail-sample] $m"
done
echo "[done] $(date +%H:%M:%S)"
