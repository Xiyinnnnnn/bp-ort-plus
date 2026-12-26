#!/usr/bin/env python3
"""v4.3 兔子跳(bhop) + 空中转向(air strafe/turn) 仿真.
物理: 沿用 sim_slidehop2 的 Source 近似 (G=750, MAXSPD=320, ACCEL=10, AIRACCEL=10,
      air wishspeed 封顶 30, friction FR=4 STOP=100), 可 override。
输出: bhop 扫参(地面滞留 tick x 落点连跳) + 空中转向扫 yaw_rate 的速度保持/可转角度.
"""
import math
DT = 1/60.0
G = 750.0; MAXSPD = 320.0; ACCEL = 10.0; AIRACCEL = 10.0; FR = 4.0; STOP = 100.0; JUMPZ = 260.0

def friction(vx, vy):
    sp = math.hypot(vx, vy)
    if sp < 1e-4: return vx, vy
    ns = max(0.0, sp - max(sp, STOP) * FR * DT) / sp
    return vx * ns, vy * ns

def accelerate(vx, vy, wx, wy, ws, accel):
    cur = vx * wx + vy * wy
    add = ws - cur
    if add <= 0: return vx, vy
    add = min(accel * ws * DT, add)
    return vx + add * wx, vy + add * wy

def simulate(duck_ticks=2, yaw_rate=40.0, hops=6, do_strafe=True, turn_strafe_side=1.0):
    """边跳边转视角(同向 air strafe), 记录每跳的速度/转过的角度"""
    vx, vy = MAXSPD, 0.0
    yaw = 0.0; z = 0.0; vz = 0.0; on_ground = True; gt = 0; air_t = 0.0
    hop_log = []
    cur_hop = {"start_yaw": 0.0, "peak": MAXSPD, "air": 0.0}
    for i in range(int((hops * 1.4) / DT)):
        if on_ground:
            vx, vy = friction(vx, vy)
            wx, wy = math.cos(math.radians(yaw)), math.sin(math.radians(yaw)) * 0
            wx, wy = math.cos(math.radians(yaw)), math.sin(math.radians(yaw))
            vx, vy = accelerate(vx, vy, wx, wy, MAXSPD, ACCEL)
            gt += 1
            if gt > duck_ticks:
                vz = JUMPZ; on_ground = False; gt = 0; air_t = 0.0
                cur_hop = {"start_yaw": yaw, "peak": math.hypot(vx, vy), "air": 0.0}
        else:
            vz -= G * DT; z += vz * DT; air_t += DT
            if do_strafe:
                yaw += turn_strafe_side * yaw_rate * DT
                wx = -math.sin(math.radians(yaw)) * turn_strafe_side
                wy = math.cos(math.radians(yaw)) * turn_strafe_side
                vx, vy = accelerate(vx, vy, wx, wy, 30.0, AIRACCEL)
            cur_hop["peak"] = max(cur_hop["peak"], math.hypot(vx, vy))
            cur_hop["air"] = air_t
            if z <= 0.0:
                z = 0.0; vz = 0.0; on_ground = True
                cur_hop["end_spd"] = math.hypot(vx, vy)
                cur_hop["turned"] = (yaw - cur_hop["start_yaw"])
                hop_log.append(cur_hop)
                if len(hop_log) >= hops: break
    return hop_log

def sweep_bhop():
    out = []
    for duck in [0, 1, 2, 3, 5]:
        for yr in [0.0, 20.0, 40.0, 60.0, 90.0, 120.0, 170.0]:
            log = simulate(duck_ticks=duck, yaw_rate=yr, hops=6)
            end = log[-1]["end_spd"] if log else MAXSPD
            peak = max(h["peak"] for h in log) if log else MAXSPD
            turned = log[-1]["turned"] if log else 0.0
            out.append({"duck_ticks": duck, "yaw_rate": yr, "hops": len(log),
                        "end_spd": round(end, 1), "peak": round(peak, 1),
                        "turned_deg": round(turned, 1),
                        "retain": round(end / MAXSPD, 3)})
    return out

if __name__ == "__main__":
    rows = sweep_bhop()
    rows.sort(key=lambda r: -r["end_spd"])
    print("=== 兔子跳 bhop: 按 6 跳后速度排序 (duck_ticks=落地滞留帧, yaw_rate=空中转向°/s) ===")
    for r in rows[:10]:
        print(f"  duck={r['duck_ticks']} yaw={r['yaw_rate']:5.0f} -> end {r['end_spd']:5.0f} peak {r['peak']:5.0f} 转 {r['turned_deg']:5.1f}°")
    print("  ... 最差:")
    for r in rows[-4:]:
        print(f"  duck={r['duck_ticks']} yaw={r['yaw_rate']:5.0f} -> end {r['end_spd']:5.0f} peak {r['peak']:5.0f} 转 {r['turned_deg']:5.1f}°")
    print()
    print("=== 空中转向: 保持 ≥90% 速度 还能转多少度/跳 ===")
    for yr in [20.0, 40.0, 60.0, 90.0, 120.0, 170.0]:
        log = simulate(duck_ticks=2, yaw_rate=yr, hops=1)
        h = log[0]
        print(f"  yaw_rate {yr:5.0f}°/s -> 单跳转 {h['turned']:5.1f}° / end {h['end_spd']:5.0f} ({h['end_spd']/MAXSPD*100:4.0f}%) / 滞空 {h['air']:.2f}s")
