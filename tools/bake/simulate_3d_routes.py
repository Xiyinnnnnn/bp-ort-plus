#!/usr/bin/env python3
"""
离线 3D 机动路径仿真器:
输入: 地图采样点 (TF2BOT_LEDGE / TF2BOT_WALL) + TF2 物理参数 (sv_gravity, sv_airaccelerate...)
输出: 预烘焙的高速 GrappleSlingshot / WallrunLink / RooftopHop 路线 JSON，供 bp_ort 读取执行。
"""
import json, math, os

# 默认 TF2 物理基线 (如 nslog 有 dump 出实测值，可在此直接覆盖)
PHYS = {
    "gravity": 750.0,
    "air_accel": 100.0,
    "pull_accel": 980.0,
    "tangent_strafe": 360.0,
    "max_slingshot_spd": 890.0,
    "jump_z": 260.0,
    "dt": 1.0 / 60.0,
}

def simulate_slingshot(start, anchor, target_dir_xy):
    x, y, z = start
    ax, ay, az = anchor
    tx, ty = target_dir_xy
    tlen = math.hypot(tx, ty) or 1.0
    tx, ty = tx / tlen, ty / tlen

    vx, vy, vz = tx * 320.0, ty * 320.0, 120.0
    dt = PHYS["dt"]
    peak = 0.0
    release_t = None
    active = True
    air_ticks = 0

    for step in range(int(2.2 / dt)):
        t = step * dt
        if active:
            dx, dy, dz = ax - x, ay - y, az - z
            dist = math.sqrt(dx*dx + dy*dy + dz*dz)
            if dist < 1.0:
                break
            ux, uy, uz = dx/dist, dy/dist, dz/dist
            vx += ux * PHYS["pull_accel"] * dt
            vy += uy * PHYS["pull_accel"] * dt
            vz += uz * PHYS["pull_accel"] * 0.72 * dt
            # 模拟偏头 40° 做切向甩出
            vx += tx * PHYS["tangent_strafe"] * dt
            vy += ty * PHYS["tangent_strafe"] * dt
            spd = math.hypot(vx, vy)
            if spd > PHYS["max_slingshot_spd"] or dist < 240.0 or t > 0.90:
                active = False
                release_t = t
        else:
            vz -= PHYS["gravity"] * dt
            if z + vz * dt <= 0.0:
                z = 0.0
                vz = PHYS["jump_z"]  # 落地衔接 slide-hop
            else:
                air_ticks += 1

        x += vx * dt
        y += vy * dt
        z = max(0.0, z + vz * dt)
        peak = max(peak, math.hypot(vx, vy))

    dist_2s = math.hypot(x - start[0], y - start[1])
    return {
        "anchor": [round(ax, 1), round(ay, 1), round(az, 1)],
        "start": [round(start[0], 1), round(start[1], 1), round(start[2], 1)],
        "release_time_s": round(release_t or 0.6, 2),
        "peak_speed_u_s": round(peak, 1),
        "dist_2_2s_u": round(dist_2s, 1),
        "air_ratio": round(air_ticks / max(1, int(2.2 / dt)), 2),
    }

def generate_demo_routes():
    # 示例合成地图数据 (Agent 替换为 TF2BOT_LEDGE / TF2BOT_WALL 导出的真实坐标)
    ledges = [
        (850.0, 260.0, 380.0),
        (-920.0, 340.0, 420.0),
        (1100.0, -480.0, 310.0),
        (420.0, 960.0, 460.0),
    ]
    routes = []
    for i, a in enumerate(ledges):
        start = (0.0, 0.0, 0.0)
        res = simulate_slingshot(start, a, (a[0], a[1]))
        res["id"] = f"slingshot_{i}"
        routes.append(res)
    return {"physics": PHYS, "grapple_routes": routes}

if __name__ == "__main__":
    data = generate_demo_routes()
    out_path = os.path.join(os.path.dirname(__file__), "sample_baked_routes.json")
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2)
    print("Generated routes:", len(data["grapple_routes"]), "->", out_path)
    for r in data["grapple_routes"]:
        print(f"  {r['id']}: peak={r['peak_speed_u_s']} u/s, rel={r['release_time_s']}s, dist={r['dist_2_2s_u']}u")
