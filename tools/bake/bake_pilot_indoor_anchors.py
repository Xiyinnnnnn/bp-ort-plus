#!/usr/bin/env python3
"""
v4.5.5 本地离线烘焙铁驭室内机动路线与拉扯点
- 读取 nslog 中的 `INDOOR_NODE x y z roof wall_hits`
- 无参数时生成演示室内平面图，验证输出格式与字段完整性
"""
import json
import math
import sys
from pathlib import Path


def parse_indoor_nodes(log_path: Path):
    nodes = []
    for line in log_path.read_text(encoding="utf-8", errors="ignore").splitlines():
        if "INDOOR_NODE " in line:
            parts = line.split("INDOOR_NODE ", 1)[1].split()
            if len(parts) >= 5:
                try:
                    nodes.append({
                        "pos": [float(parts[0]), float(parts[1]), float(parts[2])],
                        "roof": int(parts[3]) == 1,
                        "wall_hits": int(parts[4]),
                    })
                except ValueError:
                    pass
    return nodes


def demo_nodes():
    # 模拟一栋带柱子与门口的小楼 + 室外边缘
    pts = []
    for ix in range(-3, 4):
        for iy in range(-3, 4):
            roof = abs(ix) <= 2 and abs(iy) <= 2
            wall_hits = 0
            if (ix, iy) in {(0, 0), (-2, 0), (2, 0)}:
                wall_hits = 3  # 柱子/拐角
            elif abs(ix) == 2 or abs(iy) == 2:
                wall_hits = 2  # 墙边/门框
            pts.append({
                "pos": [ix * 120.0, iy * 120.0, 0.0],
                "roof": roof,
                "wall_hits": wall_hits,
            })
    return pts


def dist(a, b):
    return math.sqrt((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2)


def bake(nodes):
    # 1. 绕柱/拐角拉扯点: 室内且贴墙/柱面 >= 2
    pillar_anchors = [
        n["pos"] for n in nodes
        if n["roof"] and n["wall_hits"] >= 2
    ]

    # 2. 门口 Peek 对: 室内点(hide) 与相邻室外点(peek) 距离 90..220u
    indoor = [n for n in nodes if n["roof"]]
    outdoor = [n for n in nodes if not n["roof"]]
    door_peek_pairs = []
    used_hide = set()
    for i_n in indoor:
        if i_n["wall_hits"] < 1:
            continue
        best_o = None
        best_d = 9999.0
        for o_n in outdoor:
            d = dist(i_n["pos"], o_n["pos"])
            if 90.0 <= d <= 220.0 and d < best_d:
                best_d = d
                best_o = o_n
        if best_o is not None:
            key = tuple(round(v, 1) for v in i_n["pos"])
            if key not in used_hide:
                used_hide.add(key)
                door_peek_pairs.append({
                    "hide_pos": i_n["pos"],
                    "peek_pos": best_o["pos"],
                })

    # 3. 简单室内穿梭短路线: 连接距彼此 <= 180u 的室内节点
    indoor_routes = []
    if len(indoor) >= 3:
        visited = {0}
        route = [indoor[0]["pos"]]
        cur = 0
        for _ in range(min(12, len(indoor) - 1)):
            nxt = None
            nxt_d = 9999.0
            for idx, n in enumerate(indoor):
                if idx in visited:
                    continue
                d = dist(indoor[cur]["pos"], n["pos"])
                if d <= 190.0 and d < nxt_d:
                    nxt_d = d
                    nxt = idx
            if nxt is None:
                break
            visited.add(nxt)
            route.append(indoor[nxt]["pos"])
            cur = nxt
        if len(route) >= 3:
            indoor_routes.append({"id": "indoor_loop_0", "waypoints": route})

    return {
        "version": "v4.5.5",
        "node_count": len(nodes),
        "pillar_anchors": pillar_anchors[:64],
        "door_peek_pairs": door_peek_pairs[:48],
        "indoor_routes": indoor_routes,
    }


def main():
    nodes = parse_indoor_nodes(Path(sys.argv[1])) if len(sys.argv) > 1 else demo_nodes()
    data = bake(nodes)
    out = Path("pilot_indoor_anchors.json")
    out.write_text(json.dumps(data, indent=2), encoding="utf-8")
    print(
        f"Baked pilot indoor anchors: pillars={len(data['pillar_anchors'])}, "
        f"door_peeks={len(data['door_peek_pairs'])}, routes={len(data['indoor_routes'])} -> {out}"
    )


if __name__ == "__main__":
    main()
