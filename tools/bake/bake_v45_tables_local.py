#!/usr/bin/env python3
"""用本地 nslog 地图采样 (LEDGE/WALL) 离线烘焙 v4.5.4 泰坦绕后路线 + v4.5.5 铁驭室内锚点。
与包内演示 JSON 的区别: 坐标全部来自真图采样 (21 图), 不是 ±1280 示意网格。
局限(如实标注):
  * 采样步长 280u, 不是 navmesh; 泰坦净空/室内只能用墙样点 + 上方平台样点近似
  * 无出生点/据点数据 → 绕后路线按"节点云主轴 + 侧翼极值"生成, 不做真实 A* 到敌方身后
  * 无屋顶覆盖空洞信息 → door_peek_pairs 用"室内点 + 朝最开阔方向 190u"构造
输出: ~/tf2bot-bake/v45_local_bake/{titan_flank_routes,pilot_indoor_anchors}_<map>.json
"""
import json
import math
import os

import mapdata_local

OUT = os.path.expanduser("~/tf2bot-bake/v45_local_bake")


def xy(a):
    return math.hypot(a[0] - B[0], a[1] - B[1])


def dxy(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def ground_nodes(walls, ledges, step=40.0):
    seen, out = set(), []

    def add(p):
        k = (round(p[0] / step), round(p[1] / step), round(p[2] / step))
        if k in seen:
            return
        seen.add(k)
        out.append(p)

    for w in walls:
        n = math.hypot(w[3], w[4]) or 1.0
        add((round(w[0] - w[3] / n * 130.0, 1), round(w[1] - w[4] / n * 130.0, 1), round(w[2] - 180.0, 1)))
    for l in ledges:
        add(l)
    return out


def walls_within(walls, p, r):
    return [w for w in walls if dxy(w, p) < r]


def roof_over(ledges, p):
    return any(80.0 < l[2] - p[2] < 300.0 and dxy(l, p) < 220.0 for l in ledges)


def titan_clear(walls, ledges, p):
    if walls_within(walls, p, 130.0):
        return False
    if roof_over(ledges, p):
        return False
    return True


def cluster(points, cell=200.0):
    seen, out = set(), []
    for p in points:
        k = (round(p[0] / cell), round(p[1] / cell))
        if k in seen:
            continue
        seen.add(k)
        out.append(p)
    return out


def open_dir(walls, p, r=200.0):
    """最开阔的 8 向 (返回角度)"""
    best, best_a = -1.0, 0.0
    for i in range(8):
        a = i * math.pi / 4
        ux, uy = math.cos(a), math.sin(a)
        cnt = 0
        for k in range(1, 5):
            q = (p[0] + ux * r * k / 4, p[1] + uy * r * k / 4, p[2])
            if walls_within(walls, q, 60.0):
                cnt += 1
        free = 4 - cnt
        if free > best:
            best, best_a = free, a
    return best_a, best


def bake(mapname, walls, ledges):
    gn = ground_nodes(walls, ledges)
    # ---------------- v4.5.5 铁驭室内锚点 ----------------
    pillars = cluster([p for p in gn if roof_over(ledges, p) and len(walls_within(walls, p, 130.0)) >= 1])
    pairs = []
    for p in pillars:
        a, free = open_dir(walls, p)
        if free < 3:
            continue
        peek = (round(p[0] + math.cos(a) * 190.0, 1), round(p[1] + math.sin(a) * 190.0, 1), p[2])
        if walls_within(walls, peek, 90.0):
            continue
        pairs.append({"hide_pos": list(p), "peek_pos": list(peek)})
    routes = []
    indoor = [p for p in pillars]
    for i, p in enumerate(indoor):
        chain = [list(p)]
        cur = p
        for _ in range(3):
            nxt = min((q for q in indoor if dxy(q, cur) > 90.0), key=lambda q: dxy(q, cur), default=None)
            if nxt is None or dxy(nxt, cur) > 700.0:
                break
            chain.append(list(nxt))
            cur = nxt
        if len(chain) >= 3:
            routes.append({"waypoints": chain})
        if len(routes) >= 3:
            break
    pilot = {"version": "v4.5.5-local", "map": mapname, "node_count": len(gn),
             "pillar_anchors": [list(p) for p in pillars[:40]],
             "door_peek_pairs": pairs[:20], "indoor_routes": routes[:2],
             "source": "nslog TF2BOT_LEDGE/TF2BOT_WALL (280u grid, sparse)"}

    # ---------------- v4.5.4 泰坦绕后路线 ----------------
    tclear = [p for p in gn if titan_clear(walls, ledges, p)]
    if len(tclear) < 6:
        return pilot, None
    cx = sum(p[0] for p in tclear) / len(tclear)
    cy = sum(p[1] for p in tclear) / len(tclear)
    # 主轴 = 节点云最长方向 (近似"主干道")
    sxx = sum((p[0] - cx) ** 2 for p in tclear)
    syy = sum((p[1] - cy) ** 2 for p in tclear)
    sxy = sum((p[0] - cx) * (p[1] - cy) for p in tclear)
    theta = 0.5 * math.atan2(2 * sxy, sxx - syy)
    ux, uy = math.cos(theta), math.sin(theta)
    nx, ny = -uy, ux

    def proj(p):
        return (p[0] - cx) * ux + (p[1] - cy) * uy, (p[0] - cx) * nx + (p[1] - cy) * ny

    def build(side):
        # 沿主轴分带, 每带取该侧最远节点 → 侧翼走廊
        pts = []
        lo = min(proj(p)[0] for p in tclear)
        hi = max(proj(p)[0] for p in tclear)
        bands = 5
        for b in range(bands):
            a0 = lo + (hi - lo) * b / bands
            a1 = lo + (hi - lo) * (b + 1) / bands
            cand = [p for p in tclear if a0 <= proj(p)[0] < a1]
            if not cand:
                continue
            pick = max(cand, key=lambda p: proj(p)[1] * side)
            pts.append([pick[0], pick[1], pick[2]])
        return pts

    left, right = build(1.0), build(-1.0)
    titan = {"version": "v4.5.4-local", "map": mapname, "node_count": len(tclear),
             "routes": [{"id": "flank_left_wide", "side": "left", "waypoints": left},
                        {"id": "flank_right_wide", "side": "right", "waypoints": right}],
             "source": "nslog WALL-derived ground nodes, titan clearance >=130u & no roof+300u (sparse proxy)"}
    return pilot, titan


def main():
    os.makedirs(OUT, exist_ok=True)
    maps = mapdata_local.load_maps()
    summary = []
    for mp, geo in sorted(maps.items()):
        walls, ledges = geo["walls"], geo["ledges"]
        if len(walls) < 8 or len(ledges) < 4:
            continue
        pilot, titan = bake(mp, walls, ledges)
        json.dump(pilot, open(f"{OUT}/pilot_indoor_anchors_{mp}.json", "w"), indent=1)
        if titan:
            json.dump(titan, open(f"{OUT}/titan_flank_routes_{mp}.json", "w"), indent=1)
        summary.append({
            "map": mp,
            "pilots_pillar": len(pilot["pillar_anchors"]),
            "pilot_peek_pairs": len(pilot["door_peek_pairs"]),
            "pilot_routes": len(pilot["indoor_routes"]),
            "titan_nodes": titan["node_count"] if titan else 0,
            "titan_route_len": [(len(r["waypoints"])) for r in titan["routes"]] if titan else [],
        })
    json.dump(summary, open(f"{OUT}/_summary.json", "w"), indent=1)
    print(f"{'map':24s} pillar peek route | titan_nodes flank_wp")
    for r in summary:
        print(f"{r['map']:24s} {r['pilots_pillar']:6d} {r['pilot_peek_pairs']:4d} {r['pilot_routes']:5d} | "
              f"{r['titan_nodes']:11d} {r['titan_route_len']}")
    print("\nout:", OUT, "maps:", len(summary))


if __name__ == "__main__":
    main()
