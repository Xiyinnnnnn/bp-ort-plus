#!/usr/bin/env python3
"""
v4.5.4 本地离线烘焙泰坦绕后路线脚本
- 支持从 nslog 提取 `TITAN_NODE x y z`
- 若未传日志文件，则使用示例宽通道网格生成演示用 titan_flank_routes.json
"""
import heapq
import json
import math
import sys
from pathlib import Path


def parse_nodes_from_log(log_path: Path):
    nodes = []
    for line in log_path.read_text(encoding="utf-8", errors="ignore").splitlines():
        if line.startswith("TITAN_NODE ") or "TITAN_NODE " in line:
            part = line.split("TITAN_NODE ", 1)[1].split()
            if len(part) >= 3:
                try:
                    nodes.append((float(part[0]), float(part[1]), float(part[2])))
                except ValueError:
                    pass
    return nodes


def demo_nodes():
    # 9x9 示例开阔宽通道网格 (每格 320u，模拟带左右侧翼的对称地图)
    pts = []
    for ix in range(-4, 5):
        for iy in range(-4, 5):
            # 挖掉几个中路掩体柱，保留宽侧翼
            if (ix, iy) in {(0, -1), (0, 1), (-1, 0), (1, 0)}:
                continue
            pts.append((ix * 320.0, iy * 320.0, 0.0))
    return pts


def dist(a, b):
    return math.sqrt((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2)


def build_adj(nodes, max_edge=470.0):
    adj = {i: [] for i in range(len(nodes))}
    for i in range(len(nodes)):
        for j in range(i + 1, len(nodes)):
            d = dist(nodes[i], nodes[j])
            if d <= max_edge:
                adj[i].append((j, d))
                adj[j].append((i, d))
    return adj


def bake_flank_path(nodes, adj, start_i, goal_i, side_sign=1.0, main_lane_penalty=2.6):
    # 主干道近似为 start -> goal 的直线，绕后路线惩罚贴近中线的节点并偏好指定侧翼
    s, g = nodes[start_i], nodes[goal_i]
    vx, vy = g[0] - s[0], g[1] - s[1]
    vlen = max(1e-5, math.hypot(vx, vy))
    nx, ny = -vy / vlen, vx / vlen  # 垂直主干道的侧向单位向量

    def node_cost(idx):
        p = nodes[idx]
        lat = (p[0] - s[0]) * nx + (p[1] - s[1]) * ny
        # 靠近中线重罚；目标侧翼给折让
        center_pen = main_lane_penalty * max(0.0, 1.0 - abs(lat) / 700.0)
        wrong_side_pen = 1.4 if lat * side_sign < -180.0 else 0.0
        return 1.0 + center_pen + wrong_side_pen

    pq = [(0.0, 0.0, start_i)]
    best = {start_i: 0.0}
    prev = {}

    while pq:
        _f, cost, u = heapq.heappop(pq)
        if u == goal_i:
            break
        if cost > best.get(u, float("inf")):
            continue
        for v, edge_d in adj[u]:
            nc = cost + edge_d * node_cost(v)
            if nc < best.get(v, float("inf")):
                best[v] = nc
                prev[v] = u
                h = dist(nodes[v], g)
                heapq.heappush(pq, (nc + h, nc, v))

    if goal_i not in prev and goal_i != start_i:
        return []
    path = [goal_i]
    cur = goal_i
    while cur != start_i:
        cur = prev[cur]
        path.append(cur)
    path.reverse()
    return [list(nodes[i]) for i in path]


def main():
    nodes = parse_nodes_from_log(Path(sys.argv[1])) if len(sys.argv) > 1 else demo_nodes()
    if len(nodes) < 4:
        print("Not enough nodes to bake Titan flank routes.", file=sys.stderr)
        sys.exit(1)

    adj = build_adj(nodes)
    # 选取两端最远点作为示例阵营出生方向
    start_i = min(range(len(nodes)), key=lambda i: nodes[i][0])
    goal_i = max(range(len(nodes)), key=lambda i: nodes[i][0])

    left_route = bake_flank_path(nodes, adj, start_i, goal_i, side_sign=1.0)
    right_route = bake_flank_path(nodes, adj, start_i, goal_i, side_sign=-1.0)

    out = {
        "version": "v4.5.4",
        "node_count": len(nodes),
        "routes": [
            {"id": "flank_left_wide", "side": "left", "waypoints": left_route},
            {"id": "flank_right_wide", "side": "right", "waypoints": right_route},
        ],
    }
    out_path = Path("titan_flank_routes.json")
    out_path.write_text(json.dumps(out, indent=2), encoding="utf-8")
    print(f"Baked {len(out['routes'])} Titan flank routes ({len(left_route)} / {len(right_route)} waypoints) -> {out_path}")


if __name__ == "__main__":
    main()
