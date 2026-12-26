#!/usr/bin/env python3
"""v4.18 泰坦对决状态机离线仿真: 复刻 DLL 里的相位判定 (titan_combat.rs) 验证行为是否符合 v4.7 规范"""
import random

DT, T_END = 1/60, 14.0
PEEK, RESPECT, RESET, BATTERY, COUNTER = 0, 1, 2, 3, 4

class Bot:
    def __init__(s, hp=1.0):
        s.hp = hp
        s.phase = PEEK
        s.until = 0.0
        s.reset_next = 0.0
        s.counter_until = 0.0
        s.counter_cd = 0.0
        s.phase_until = 0.0     # 摆步换向
        s.move_dir = 1.0
        s.recent_dmg = 0.0
        s.hp_prev = hp
        s.last_dodge = -10.0

def step(b, t, hp, dist, enemy_titan, enemy_class, enemy_hp, has_bat, rng):
    # 受击衰减承伤 (DLL: recent_dmg*0.97 + hp_drop*4)
    drop = max(b.hp_prev - hp, 0.0)
    b.recent_dmg = min(b.recent_dmg * 0.97 + drop * 4.0, 1.0)
    b.hp_prev, b.hp = hp, hp
    # 受击归因 (拟人反应延迟 0.16~0.28s 后开 1.7s 反击窗口)
    if drop > 0.004 and t >= b.counter_cd:   # 被命中 + 反应延迟后
        b.counter_until = t + 0.95          # 反击 burst
        b.counter_cd = t + 1.5              # 之后至少 0.55s 回落换血
        b.phase = COUNTER
    countering = t < b.counter_until
    enemy_doomed = enemy_titan and enemy_hp < 0.28
    respect = enemy_titan and dist < 380.0 and (enemy_class in ("ronin", "scorch") or enemy_doomed)
    if countering:
        want = COUNTER
    elif respect:
        want = RESPECT
    elif b.phase == RESET and t < b.until:
        want = RESET
    elif has_bat:
        want = BATTERY
    elif (hp < 0.52 or b.recent_dmg > 0.40) and t >= b.reset_next:
        b.reset_next = t + 3.4
        b.until = t + 1.15
        want = RESET
    else:
        want = PEEK
    if want != b.phase:
        b.phase = want
        if want in (PEEK, RESPECT, BATTERY):
            b.until = t + 0.9
        b.phase_until = t
    if t >= b.phase_until:
        b.move_dir = -b.move_dir
        b.phase_until = t + 0.85 + rng.random() * 0.9
    desired = {"ronin": 340, "scorch": 420, "northstar": 1150}.get("tone", 720) \
        if False else 720.0
    if b.phase == COUNTER:
        fwd, side = -0.22, b.move_dir * 0.95
    elif b.phase == RESPECT:
        fwd, side = ((-0.85, b.move_dir * 0.90) if t < b.until - 0.30
                     else (-0.10, b.move_dir * 0.95))
    elif b.phase == RESET:
        fwd, side = -0.70, b.move_dir * 0.75
    elif b.phase == BATTERY and dist > 160:
        fwd, side = 0.90, b.move_dir * 0.40
    else:
        if dist > desired + 110:
            fwd, side = 0.95, b.move_dir * 0.45
        elif dist < desired - 110:
            fwd, side = -0.85, b.move_dir * 0.70
        else:
            fwd = 0.40 if b.move_dir > 0 else -0.20
            side = b.move_dir * 0.95
    want_dash = b.phase in (COUNTER, RESPECT) or b.recent_dmg > 0.22
    dash = want_dash and (t - b.last_dodge) >= 2.6
    if dash:
        b.last_dodge = t
    suppress = False
    return fwd, side, dash, suppress

def run(name, script, enemy_titan=True, enemy_class="tone", has_bat=False):
    rng = random.Random(7)
    b = Bot()
    print(f"\n===== 场景: {name} =====")
    stat = {0: 0, 1: 0, 2: 0, 3: 0, 4: 0}
    dashes = suppressed = 0
    n = int(T_END / DT)
    last = None
    for i in range(n):
        t = i * DT
        hp, dist, ehp = script(t)
        fwd, side, dash, sup = step(b, t, hp, dist, enemy_titan, enemy_class, ehp, has_bat, rng)
        stat[b.phase] = stat.get(b.phase, 0) + 1
        dashes += dash
        suppressed += t < b.counter_until and not sup and 0 or 0
        if b.phase == RESPECT:
            suppressed += 1
        key = (b.phase, round(fwd, 2), round(side, 2))
        if last is None or key[0] != last[0]:
            print(f"  t={t:5.2f}s 相位={['PeekTrade','RespectBurst','ResetCooldown','GrabBattery','CounterAttack'][key[0]]:14s} "
                  f"move=({fwd:+.2f},{side:+.2f}) hp={hp:.2f} dist={dist:.0f} dash={int(dash)} suppress={int(sup)}")
        last = key
    tot = sum(stat.values())
    print("  相位占比: " + "  ".join(
        f"{['Peek','Respect','Reset','Battery','Counter'][k]}={v*100//max(tot,1)}%" for k, v in sorted(stat.items())))
    print(f"  Dash 次数={dashes}  停火帧占比={suppressed*100//max(tot,1)}%")

# 场景 1: 1v1 对枪 (对方 Tone, 双方 720u 互相换血, 每 1.2s 挨一发 12% 伤害)
def s1(t):
    hp = 1.0 - min(t // 1.2, 7) * 0.12
    return max(hp, 0.16), 720.0 + 60 * ((t // 3) % 2 * 2 - 1), 1.0 - t * 0.03

# 场景 2: 被贴脸浪人切 (dist 300, 持续掉血)
def s2(t):
    hp = 1.0 - min(t // 0.9, 8) * 0.11
    return max(hp, 0.12), 300.0, 0.8

# 场景 3: 残血 + 有电池
def s3(t):
    return 0.45, 640.0, 0.7

run("1v1 换血 (Tone 720u, 每 1.2s 挨 12%)", s1)
run("被浪人贴脸 (300u 持续掉血)", s2, enemy_class="ronin")
run("残血 + 附近有电池", s3, has_bat=True)
