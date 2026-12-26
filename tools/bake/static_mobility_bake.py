#!/usr/bin/env python3
"""v47 高精度静态机动烘焙: 60u MP2_G 日志 → 机动表 (锚点/禁跳/台阶障碍/滑铲跳直线段) + v4.5 表重烘
输出 ~/tf2bot-bake/v47_static_mobility/
"""
import sys, os, json, glob, math, collections
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import mapdata_mp2, bake_v45_from_v2 as B45

HI = os.path.expanduser("~/tf2-maps/static_logs_hi")
OUT = os.path.expanduser("~/tf2bot-bake/v47_static_mobility")

def load_hi(log_dir=HI):
    maps = {}
    for f in sorted(glob.glob(log_dir + "/nslog-hi-*.txt")):
        mp = os.path.basename(f)[len("nslog-hi-"):-4]
        g = []
        for ln in open(f, errors="ignore"):
            if "MP2_G " in ln:
                p = ln.split("MP2_G ")[1].strip().split(",")
                if len(p) < 11: continue
                g.append(dict(pos=[float(p[0]), float(p[1]), float(p[2])], roof=float(p[3]),
                              wh=int(float(p[4])), wmask=int(float(p[5])), titan=int(float(p[6])),
                              titd=float(p[7]), flat=int(float(p[8])), sky=int(float(p[9])),
                              knee=int(float(p[10]))))
        if g: maps[mp] = g
    return maps

def d2(a, b): return math.hypot(a[0]-b[0], a[1]-b[1])

def pick_anchors(nodes, limit=24):
    """锚点: 露天点做 k-center 最远点采样 → 全图均匀铺开(间距~均等), 供钩爪/飞天(450~1150u 取最近)"""
    cand = [n["pos"] for n in nodes if n["sky"] == 1 and n["flat"] >= 2]
    if not cand:
        return []
    # 先按 200u 网格抽样, 控制候选规模
    seen = {}
    for p in cand:
        k = (int(p[0] // 200), int(p[1] // 200))
        if k not in seen:
            seen[k] = p
    pts = list(seen.values())
    cx = sum(p[0] for p in pts) / len(pts)
    cy = sum(p[1] for p in pts) / len(pts)
    first = min(pts, key=lambda p: d2(p, (cx, cy, 0)))
    out = [first]
    dmin = [d2(p, first) for p in pts]
    while len(out) < limit:
        j = max(range(len(pts)), key=lambda t: dmin[t])
        if dmin[j] < 150.0:
            break
        p = pts[j]
        out.append(p)
        for t in range(len(pts)):
            dd = d2(pts[t], p)
            if dd < dmin[t]:
                dmin[t] = dd
    return out

def hop_lanes(nodes, min_run=6):
    """flat==4 且露天, 连续成直线的格子链 (供滑铲跳/bhop)"""
    grid = {}
    for n in nodes:
        if n["flat"] == 4 and n["sky"] == 1:
            grid[(round(n["pos"][0]/60.0), round(n["pos"][1]/60.0))] = n["pos"]
    runs = []
    used = set()
    for (ix, iy), p in grid.items():
        for dx, dy in ((1,0),(0,1),(1,1),(1,-1)):
            if (ix-dx, iy-dy) in grid: continue    # 不是链头
            if (ix, iy) in used: continue
            chain = []
            cx, cy = ix, iy
            while (cx, cy) in grid:
                chain.append(grid[(cx, cy)]); used.add((cx, cy)); cx += dx; cy += dy
            if len(chain) >= min_run: runs.append(chain)
    runs.sort(key=len, reverse=True)
    return runs

def bake_map(mp, nodes):
    pilot, titan = B45.bake(mp, {"ground": nodes, "walls": [], "ents": {}, "players": [], "headers": []})
    anchors = pick_anchors(nodes)
    lanes = hop_lanes(nodes)
    nojump = [[n["pos"][0], n["pos"][1], n["pos"][2], n["roof"]] for n in nodes
              if 0.0 < n["roof"] < 110.0]
    steps = [[n["pos"][0], n["pos"][1], n["pos"][2], n["knee"]] for n in nodes if n["knee"] != 0]
    return {
        "pilot": pilot, "titan": titan,
        "anchors": {"map": mp, "source": "v47 static 60u (sky+high)", "anchors": anchors},
        "hop_lanes": {"map": mp, "lanes": lanes},
        "nojump": {"map": mp, "cells": nojump},
        "steps": {"map": mp, "cells": steps},
        "stats": {
            "nodes": len(nodes),
            "indoor": sum(1 for n in nodes if 0 < n["roof"] < 320),
            "titan_ok": sum(1 for n in nodes if n["titan"] == 1),
            "sky": sum(1 for n in nodes if n["sky"] == 1),
            "nojump": len(nojump), "steps": len(steps),
            "anchors": len(anchors), "lanes": len(lanes),
            "lane_cells": sum(len(l) for l in lanes),
            "pillar": len(pilot["pillar_anchors"]), "peek": len(pilot["door_peek_pairs"]),
            "titan_nodes": titan["node_count"] if titan else 0,
        },
    }

def main():
    os.makedirs(OUT, exist_ok=True)
    maps = load_hi()
    rows = []
    for mp, nodes in sorted(maps.items()):
        r = bake_map(mp, nodes)
        json.dump(r["pilot"], open(f"{OUT}/pilot_indoor_anchors_{mp}.json", "w"), indent=1)
        if r["titan"]: json.dump(r["titan"], open(f"{OUT}/titan_flank_routes_{mp}.json", "w"), indent=1)
        json.dump(r["anchors"], open(f"{OUT}/grapple_anchors_{mp}.json", "w"), indent=1)
        json.dump(r["hop_lanes"], open(f"{OUT}/hop_lanes_{mp}.json", "w"), indent=1)
        json.dump(r["nojump"], open(f"{OUT}/nojump_zones_{mp}.json", "w"), indent=1)
        json.dump(r["steps"], open(f"{OUT}/step_obstacles_{mp}.json", "w"), indent=1)
        st = r["stats"]; st["map"] = mp; rows.append(st)
    json.dump(rows, open(f"{OUT}/_summary.json", "w"), indent=1)
    hdr = ("map", "nodes", "indoor", "titan_ok", "sky", "nojump", "steps", "anchors", "lanes", "lane_cells", "pillar", "peek", "titan_nodes")
    print(" ".join(f"{h:>11s}" for h in hdr))
    for r in rows:
        print(" ".join(f"{str(r[h]):>11s}" for h in hdr))
    print("maps:", len(rows), "out:", OUT)

if __name__ == "__main__":
    main()
