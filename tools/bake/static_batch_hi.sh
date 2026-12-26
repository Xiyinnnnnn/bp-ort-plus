#!/usr/bin/env bash
set -u
OUT=~/tf2-maps/static_logs_hi
mkdir -p "$OUT"
MAPS="mp_angel_city mp_black_water_canal mp_colony02 mp_complex3 mp_crashsite3 mp_drydock mp_eden mp_forwardbase_kodai mp_glitch mp_grave mp_homestead mp_lf_deck mp_lf_meadow mp_lf_stacks mp_lf_township mp_lf_traffic mp_lf_uma mp_relic02 mp_rise mp_thaw mp_wargames"
for m in $MAPS; do
  log="$OUT/nslog-hi-$m.txt"
  if [ -s "$log" ]; then echo "[skip] $m"; continue; fi
  # 复用 /tmp 里已算好的 angel_city
  if [ "$m" = "mp_angel_city" ] && [ -s /tmp/static2_angel.log ]; then cp /tmp/static2_angel.log "$log"; echo "[copy] mp_angel_city"; continue; fi
  python3 $(dirname "$0")/static_map_sampler2.py ~/tf2-maps/$m.bsp "$log" 60 || echo "[fail] $m"
done
echo "[hi done] $(date +%H:%M:%S)"
