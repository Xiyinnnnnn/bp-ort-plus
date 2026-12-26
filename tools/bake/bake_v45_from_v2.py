#!/usr/bin/env python3
"""v2 探针 (MP2_*) → v4.5.4 泰坦绕后路线 / v4.5.5 铁驭室内锚点 烘焙。
   探针给的真值字段: roof(天花板高差) / wh+wmask(眼高 8 向 110u 撞墙) / tit+titd(泰坦净空) / flat。
   输出: ~/tf2bot-bake/v45_probe_bake/{titan_flank_routes,pilot_indoor_anchors}_<map>.json + _summary.json
"""
import json
import math
import os

import mapdata_mp2

OUT = os.path.expanduser("~/tf2bot-bake/v45_probe_bake")
DIRS = [(1, 0), (0, 1), (-1, 0), (0, -1), (0.707, 0.707), (-0.707, 0.707), (-0.707, -0.707), (0.707, -0.707)]


def d2(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def cluster(points, cell=200.0):
    seen, out = set(), []
    for p in points:
        k = (round(p["pos"][0] / cell), round(p["pos"][1] / cell))
        if k in seen:
            continue
        seen.add(k)
        out.append(p)
    return out


def open_dirs(g):
    return [i for i in range(8) if not (g["wmask"] >> i) & 1]


def bake(mapname, geo):
    gs = geo["ground"]
    # ---------------- 铁驭室内锚点 ----------------
    indoor = [g for g in gs if 0.0 < g["roof"] < 320.0]
    # 柱子/墙角: 室内 + 8 向 110u 内至少 1 面墙
    pillars = cluster([g for g in indoor if g["wh"] >= 1])
    pairs = []
    for g in pillars:
        od = open_dirs(g)
        if len(od) < 3:
            continue
        # 取开口最连续的方向(与已开口方向夹角最小者) 作探头点
        best = None
        for i in od:
            dx, dy = DIRS[i]
            peek = [round(g["pos"][0] + dx * 190.0, 1), round(g["pos"][1] + dy * 190.0, 1), g["pos"][2]]
            if any(d2(peek, h["pos"]) < 90.0 for h in pillars):
                continue
            best = peek
            break
        if best:
            pairs.append({"hide_pos": list(g["pos"]), "peek_pos": best})
    routes = []
    pool = pillars
    for g in pool:
        chain = [list(g["pos"])]
        cur = g["pos"]
        for _ in range(3):
            cand = [h for h in pool if d2(h["pos"], cur) > 90.0]
            if not cand:
                break
            nxt = min(cand, key=lambda h: d2(h["pos"], cur))
            if d2(nxt["pos"], cur) > 700.0:
                break
            chain.append(list(nxt["pos"]))
            cur = nxt["pos"]
        if len(chain) >= 3:
            routes.append({"waypoints": chain})
        if len(routes) >= 3:
            break
    pilot = {"version": "v4.5.5-probe", "map": mapname, "node_count": len(gs),
             "pillar_anchors": [list(p["pos"]) for p in pillars[:60]],
             "door_peek_pairs": pairs[:30], "indoor_routes": routes[:2],
             "source": "MP2_G roof/wh/wmask (probe v2)"}

    # ---------------- 泰坦绕后路线 ----------------
    tnodes = [g for g in gs if g["titan"] == 1 and g["flat"] >= 2]
    titan = None
    if len(tnodes) >= 6:
        cx = sum(g["pos"][0] for g in tnodes) / len(tnodes)
        cy = sum(g["pos"][1] for g in tnodes) / len(tnodes)
        sxx = sum((g["pos"][0] - cx) ** 2 for g in tnodes)
        syy = sum((g["pos"][1] - cy) ** 2 for g in tnodes)
        sxy = sum((g["pos"][0] - cx) * (g["pos"][1] - cy) for g in tnodes)
        th = 0.5 * math.atan2(2 * sxy, sxx - syy)
        ux, uy = math.cos(th), math.sin(th)
        nx, ny = -uy, ux

        def proj(p):
            return (p[0] - cx) * ux + (p[1] - cy) * uy, (p[0] - cx) * nx + (p[1] - cy) * ny

        def build(side):
            lo = min(proj(g["pos"])[0] for g in tnodes)
            hi = max(proj(g["pos"])[0] for g in tnodes)
            out = []
            for b in range(6):
                a0 = lo + (hi - lo) * b / 6
                a1 = lo + (hi - lo) * (b + 1) / 6
                cand = [g for g in tnodes if a0 <= proj(g["pos"])[0] < a1]
                if not cand:
                    continue
                pick = max(cand, key=lambda g: proj(g["pos"])[1] * side)
                out.append(list(pick["pos"]))
            return out

        titan = {"version": "v4.5.4-probe", "map": mapname, "node_count": len(tnodes),
                 "routes": [{"id": "flank_left_wide", "side": "left", "waypoints": build(1.0)},
                            {"id": "flank_right_wide", "side": "right", "waypoints": build(-1.0)}],
                 "source": "MP2_G titan=1 & flat>=2 (probe v2)"}
    return pilot, titan


def main():
    os.makedirs(OUT, exist_ok=True)
    maps = mapdata_mp2.load_v2()
    if not maps:
        print("no MP2 data yet — 先在游戏里跑 script TF2BOT_ProbeMap2Here()")
        return
    summary = []
    for mp, geo in sorted(maps.items()):
        pilot, titan = bake(mp, geo)
        json.dump(pilot, open(f"{OUT}/pilot_indoor_anchors_{mp}.json", "w"), indent=1)
        if titan:
            json.dump(titan, open(f"{OUT}/titan_flank_routes_{mp}.json", "w"), indent=1)
        summary.append({"map": mp, "ground": len(geo["ground"]),
                        "pillar": len(pilot["pillar_anchors"]), "peek": len(pilot["door_peek_pairs"]),
                        "titan_nodes": titan["node_count"] if titan else 0})
    json.dump(summary, open(f"{OUT}/_summary.json", "w"), indent=1)
    print(f"{'map':24s} ground pillar peek titan_nodes")
    for r in summary:
        print(f"{r['map']:24s} {r['ground']:6d} {r['pillar']:6d} {r['peek']:4d} {r['titan_nodes']:11d}")
    print("out:", OUT)


if __name__ == "__main__":
    main()
