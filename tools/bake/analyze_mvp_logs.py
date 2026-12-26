#!/usr/bin/env python3
"""
v4.7 真人 MVP 日志分析脚本
用法: python3 analyze_mvp_logs.py nslog*.txt
输出: 每位真人玩家的铁驭/泰坦平均速度、峰值速度、空中占比、击杀平均距离与残血反杀比例
"""
import sys
from collections import defaultdict
from pathlib import Path


def percentile(vals, p):
    if not vals:
        return 0.0
    s = sorted(vals)
    idx = min(len(s) - 1, int(len(s) * p))
    return s[idx]


def main():
    if len(sys.argv) < 2:
        print("用法: python3 analyze_mvp_logs.py <nslog1.txt> [nslog2.txt ...]")
        sys.exit(1)

    pilot_spd = defaultdict(list)
    pilot_air = defaultdict(lambda: [0, 0])  # [air, total]
    titan_spd = defaultdict(list)
    kills = defaultdict(list)  # (dist, hpPct, aTitan, vTitan)

    for arg in sys.argv[1:]:
        p = Path(arg)
        if not p.is_file():
            continue
        for line in p.read_text(encoding="utf-8", errors="ignore").splitlines():
            if "MVP_SAMPLE " in line:
                raw = line.split("MVP_SAMPLE ", 1)[1].split(",")
                if len(raw) >= 12:
                    try:
                        name = raw[1]
                        is_titan = int(raw[2])
                        on_ground = int(raw[3])
                        hspd = float(raw[5])
                    except ValueError:
                        continue
                    if is_titan == 1:
                        titan_spd[name].append(hspd)
                    else:
                        pilot_spd[name].append(hspd)
                        pilot_air[name][1] += 1
                        if on_ground == 0:
                            pilot_air[name][0] += 1
            elif "MVP_KILL " in line:
                raw = line.split("MVP_KILL ", 1)[1].split(",")
                if len(raw) >= 6:
                    try:
                        name = raw[1]
                        a_t = int(raw[2])
                        v_t = int(raw[3])
                        dist = float(raw[4])
                        hp_pct = float(raw[5])
                        kills[name].append((dist, hp_pct, a_t, v_t))
                    except ValueError:
                        continue

    players = sorted(set(pilot_spd.keys()) | set(titan_spd.keys()) | set(kills.keys()))
    if not players:
        print("未找到 MVP_SAMPLE / MVP_KILL 日志（确认启动时开了 +tf2bot_mvp_probe 1）。")
        return

    print(f"=== 真人玩家基线汇总（共 {len(players)} 人）===")
    for name in players:
        ps = pilot_spd[name]
        ts = titan_spd[name]
        air_n, tot_n = pilot_air[name]
        ks = kills[name]
        print(f"\n[{name}]")
        if ps:
            print(
                f"  铁驭机动: avg={sum(ps)/len(ps):.1f} u/s | p90={percentile(ps, 0.90):.1f} | "
                f"peak={max(ps):.1f} | air_ratio={air_n/max(1,tot_n):.2f}"
            )
        if ts:
            print(
                f"  泰坦机动: avg={sum(ts)/len(ts):.1f} u/s | p90={percentile(ts, 0.90):.1f} | "
                f"peak={max(ts):.1f}"
            )
        if ks:
            avg_d = sum(k[0] for k in ks) / len(ks)
            low_hp = sum(1 for k in ks if k[1] < 45.0)
            print(f"  击杀统计: count={len(ks)} | avg_dist={avg_d:.0f}u | low_hp_kills(<45%)={low_hp}")


if __name__ == "__main__":
    main()
