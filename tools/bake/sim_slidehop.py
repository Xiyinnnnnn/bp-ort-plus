#!/usr/bin/env python3
"""v3.9.1 滑铲跳/空中侧移 参数仿真 (Source 风格加速模型, 物理用 mp_lf_uma 实测值)
扫: 蹲的帧数 duck_ticks / 空中侧移换向周期 air_turn / 每帧偏航 yaw_rate
目标: 6s 平均水平速度 >= 400 u/s (文档验收), 并尽量小抖动(换向不频繁)
"""
import itertools

DT = 1.0 / 60.0
SV_GRAVITY = 750.0
SV_MAXSPEED = 320.0
SV_ACCEL = 10.0          # 实测 sv_accelerate 读不到, 用默认 10
SV_AIRACCEL = 10.0       # 实测
SV_FRICTION = 4.0
SV_STOPSPEED = 100.0
JUMP_Z = 260.0

def friction(vx, vy, dt):
    sp = (vx*vx + vy*vy) ** 0.5
    if sp < 1e-4: return vx, vy
    drop = max(sp, SV_STOPSPEED) * SV_FRICTION * dt
    ns = max(0.0, sp - drop) / sp
    return vx*ns, vy*ns

def accel(vx, vy, wx, wy, wishspeed, a, dt):
    cur = vx*wx + vy*wy
    add = wishspeed - cur
    if add <= 0: return vx, vy
    acc = min(a * wishspeed * dt, add)
    return vx + acc*wx, vy + acc*wy

def run(duck_ticks=1, air_turn=0.25, yaw_rate=170.0, air_time=0.62, strafe=True, seq_strafe=True):
    x = y = 0.0
    vx, vy = SV_MAXSPEED, 0.0      # 起跑满速
    z = 0.0; vz = 0.0
    on_ground = True
    ground_ticks = 0
    side = 1.0
    yaw = 0.0                      # deg, 向前跑
    air_t = 0.0
    acc_hist = []
    for i in range(int(6.0 / DT)):
        if on_ground:
            vx, vy = friction(vx, vy, DT)
            # 朝当前 yaw 前推
            import math
            wx, wy = math.cos(math.radians(yaw)), math.sin(math.radians(yaw))
            vx, vy = accel(vx, vy, wx, wy, SV_MAXSPEED, SV_ACCEL, DT)
            ground_ticks += 1
            if ground_ticks > duck_ticks:
                vz = JUMP_Z; on_ground = False; ground_ticks = 0; air_t = 0.0
        else:
            vz -= SV_GRAVITY * DT
            z += vz * DT
            air_t += DT
            if seq_strafe and (air_t % air_turn) < DT:
                side = -side
            # 空中只侧移 (禁 W) + 视角偏航
            import math
            if strafe:
                yaw += side * yaw_rate * DT
                wx = -math.sin(math.radians(yaw)) * side
                wy = math.cos(math.radians(yaw)) * side
                vx, vy = accel(vx, vy, wx, wy, min(30.0, SV_MAXSPEED), SV_AIRACCEL, DT)
            if z <= 0.0:
                z = 0.0; vz = 0.0; on_ground = True
        x += vx*DT; y += vy*DT
        acc_hist.append((vx*vx+vy*vy)**0.5)
    avg = sum(acc_hist[int(1.0/DT):]) / len(acc_hist[int(1.0/DT):])
    return avg, max(acc_hist)

if __name__ == "__main__":
    print("avg6s_speed sweep (duck_ticks x air_turn x yaw_rate)")
    best = []
    for duck_ticks, air_turn, yaw_rate in itertools.product([1,2,3,4,5,6], [0.15,0.25,0.35,0.5,0.7], [120.0,170.0,220.0]):
        avg, peak = run(duck_ticks, air_turn, yaw_rate)
        best.append((avg, peak, duck_ticks, air_turn, yaw_rate))
    best.sort(reverse=True)
    for avg, peak, d, t, y in best[:10]:
        print(f"duck_ticks={d} air_turn={t} yaw_rate={y} -> avg={avg:.0f} peak={peak:.0f}")
    print("...")
    worst = best[-3:]
    for avg, peak, d, t, y in worst:
        print(f"duck_ticks={d} air_turn={t} yaw_rate={y} -> avg={avg:.0f} peak={peak:.0f}")
    # 当前设定: duck_ticks=1 (mobility_tick) / ~5 (human_combat_move slide 0.09s), turn 0.4, yaw 170 近似
    for d in (1,5):
        avg, peak = run(d, 0.4, 170.0)
        print(f"CURRENT-ish duck_ticks={d} air_turn=0.4 yaw=170 -> avg={avg:.0f} peak={peak:.0f}")
    avg, peak = run(2, 0.35, 170.0, strafe=False)
    print(f"no-air-strafe duck=2 -> avg={avg:.0f} peak={peak:.0f}")
