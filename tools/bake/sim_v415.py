#!/usr/bin/env python3
"""v4.15 (Gemini v4.5 suite) 补丁离线仿真 —— 用本地地图数据 (nslog LEDGE/WALL, 21 图)。
目的: 不进游戏先量「决策层」指标, 对比 v4.7 旧逻辑 vs v4.15 新逻辑:
  泰坦: move_ 非零占比 / ZERO 冻结时长 / dash 与技能按键频率 / 打不到门内目标时的行为
  铁驭: 残血(<45%) 时是否真的进掩体 / 静止发呆占比 / 看门狗触发次数
限制(如实标注):
  * 位置静止(只跑决策不积分位移) → speed 用 move 模长 × 假设基准速度 (泰坦 260, 铁驭 450 u/s)
  * 几何来自 280u 步长的稀疏采样, 不是 navmesh; LOS / 掩体只是统计近似
  * 敌人不进掩体、不开火, 只有周期性掉血事件驱动 recent_dmg
输出: ~/tf2bot-bake/v415_sim_report.json + 控制台表
"""
import json
import math
import os
import random

import mapdata_local

DT = 1.0 / 30.0
T_TOTAL = 20.0
TITAN_BASE_SPEED = 260.0
PILOT_BASE_SPEED = 450.0
TARGETS = {"titan_move_nonzero_pct": 85.0, "idle_gt1_5s_pct": 2.0}


def xy_dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def walls_near(walls, p, r):
    return sum(1 for w in walls if xy_dist(w, p) < r)


def seg_blocked(walls, a, b, tol=32.0):
    """沿 a->b 线段每 28u 取样, 附近 32u 内有墙样点即视为被挡(水平投影+高度带)"""
    d = xy_dist(a, b)
    if d < 1.0:
        return False
    n = max(2, int(d / 28.0))
    for i in range(1, n):
        t = i / n
        px = a[0] + (b[0] - a[0]) * t
        py = a[1] + (b[1] - a[1]) * t
        pz = a[2] + (b[2] - a[2]) * t
        for w in walls:
            if abs(w[2] - pz) > 200.0:
                continue
            if math.hypot(w[0] - px, w[1] - py) < tol:
                return True
    return False


def roof_over(walls, ledges, p):
    """头顶 240u 内有更高平台/屋顶 → 室内"""
    for l in ledges:
        if 80.0 < l[2] - p[2] < 300.0 and xy_dist(l, p) < 220.0:
            return True
    return False


def small_room(walls, p):
    """泰坦进不去的小空间近似: 110u 内 >=2 个不同朝向的墙样点"""
    ns = [(w[3], w[4]) for w in walls if xy_dist(w, p) < 130.0]
    if len(ns) < 2:
        return False
    for i in range(len(ns)):
        for j in range(i + 1, len(ns)):
            a, b = ns[i], ns[j]
            na = math.hypot(*a) or 1.0
            nb = math.hypot(*b) or 1.0
            dot = (a[0] * b[0] + a[1] * b[1]) / (na * nb)
            if abs(dot) < 0.7:
                return True
    return False


# ---------------------------------------------------------------- 泰坦旧逻辑 (v4.7)
def titan_old(now, st, dist, dr, target_ok, should_shoot, hp):
    mv = (0.0, 0.0)
    dash = False
    off = []
    if not target_ok:
        mv = (0.0, 0.0)
    elif should_shoot:
        if dist > dr + 90:
            mv = (1.0, 0.0)
        elif dist < dr - 90:
            mv = (-1.0, 0.0)
        else:
            mv = (0.0, 0.0)
    if should_shoot and now - st["last_dodge"] >= 1.2:
        dash = True
        st["last_dodge"] = now
    if should_shoot:
        c = st["counter"]
        st["counter"] += 1
        if c % 300 < 60:
            off.append("OffHand0")
        elif c % 300 < 120:
            off.append("OffHand1")
        elif c % 300 < 180:
            off.append("OffHand2")
        elif c % 300 < 240:
            off.append("OffHand3")
        else:
            off.append("OffHand4")
            st["counter"] = 0
    return mv, dash, off


# ---------------------------------------------------------------- 泰坦新逻辑 (v4.15)
def titan_new(now, st, dist, dr, target_ok, should_shoot, hp, rng, cls):
    mv = (0.0, 0.0)
    dash = False
    off = []
    # 承伤衰减 (按 30Hz: 0.97^2 ≈ 0.94/tick 近似 60Hz 的 0.97)
    st["recent_dmg"] *= 0.94
    if target_ok:
        st["unreach_since"] = 0.0

    if not target_ok:
        if st["unreach_since"] <= 0.0:
            st["unreach_since"] = now
        if now >= st["phase_until"]:
            st["strafe_dir"] = -1.0 if st["strafe_dir"] >= 0 else 1.0
            st["phase_until"] = now + 1.05
        side = st["strafe_dir"] * 0.85
        fwd = -0.70 if dist < 380 else (0.55 if dist > 650 else 0.0)
        mv = (fwd, side)
        off.append("Attack")
        if now >= st["ord2_next"]:
            off.append("OffHand0")
            st["ord2_next"] = now + 3.0
        if now - st["unreach_since"] >= 2.2:
            st["unreach_since"] = now
    else:
        if now >= st["phase_until"]:
            st["strafe_dir"] = 1.0 if rng.random() < 0.5 else -1.0
            r = rng.random()
            if hp < 0.35:
                st["phase"] = 4
            elif cls == "northstar" and should_shoot:
                st["phase"] = 4 if st["phase"] == 3 else 3
            else:
                st["phase"] = 1 if r > 0.5 else 2
            st["phase_until"] = now + (1.2 + r * 0.8 if st["phase"] == 4 else
                                       (0.9 + r * 0.9 if st["phase"] == 3 else 1.0 + r * 1.1))
        if dist > dr + 110:
            fwd, side = 1.0, st["strafe_dir"] * 0.35
        elif dist < dr - 110:
            fwd = 0.75 if cls in ("ronin", "scorch") else -0.85
            side = st["strafe_dir"] * 0.65
        else:
            fwd = {-1: 0.0}.get(0, {4: -0.55, 3: 0.40}.get(st["phase"], 0.15))
            side = st["strafe_dir"] * 0.95
        mv = (fwd, side)

    dash_cd = 1.8 if cls == "ronin" else 2.8
    want_dash = (should_shoot or dist > 500.0) and (
        st["recent_dmg"] > 0.22
        or (cls == "ronin" and dist > 360.0)
        or (hp < 0.38 and dist < 650.0))
    if want_dash and now - st["last_dodge"] >= dash_cd:
        dash = True
        st["last_dodge"] = now

    if should_shoot:
        if st["recent_dmg"] > 0.18 and now >= st["shield_next"]:
            off.append("OffHand1")
            st["shield_next"] = now + 3.0
        if st["enemy_is_titan"] and dist < dr + 450 and now >= st["ord2_next"]:
            off.append("OffHand0")
            st["ord2_next"] = now + 5.5 + rng.random() * 2.0
        if cls == "ronin" and (hp < 0.42 or st["recent_dmg"] > 0.35) and now >= st["ord2_next"]:
            off.append("OffHand2")
            st["ord2_next"] = now + 4.0
        if now >= st["core_next"] and dist < dr + 350 and (hp > 0.20 or st["enemy_is_titan"]):
            off.append("OffHand4")
            st["core_next"] = now + 9.0
    return mv, dash, off


TITAN_RANGE = {"scorch": 180.0, "ronin": 180.0, "northstar": 650.0,
               "tone": 500.0, "legion": 450.0, "ion": 420.0, "monarch": 430.0}


def ground_nodes(walls, ledges, step=40.0):
    """站人点: 墙面样点沿法线回退 130u (z-180 ≈ 该处地面) + 平台顶面 LEDGE; 按 40u 去重"""
    seen, out = set(), []
    def add(p):
        k = (round(p[0] / step), round(p[1] / step), round(p[2] / step))
        if k in seen:
            return
        seen.add(k)
        out.append(p)
    for w in walls:
        n = math.hypot(w[3], w[4]) or 1.0
        add((w[0] - w[3] / n * 130.0, w[1] - w[4] / n * 130.0, w[2] - 180.0))
    for l in ledges:
        add(l)
    return out


def run_titan(mapname, ledges, walls, pairs, cls, rng):
    dr = TITAN_RANGE[cls]
    res = {"move_nonzero": [], "zero_time": [], "dash": [], "offh": [], "freeze_when_unreach": [],
           "move_nonzero_nolos": [], "skill_press_pct": []}
    for (a, b) in pairs:
        dist = xy_dist(a, b)
        target_ok = not small_room(walls, b)
        should_shoot = not seg_blocked(walls, a, b)
        # 敌人是泰坦与否: 用高度差近似(不同高度层=可能泰坦/平台)
        enemy_is_titan = abs(a[2] - b[2]) < 120.0
        for mode in ("old", "new"):
            st = {"last_dodge": 0.0, "counter": 0, "recent_dmg": 0.0, "phase": 1,
                  "phase_until": 0.0, "strafe_dir": 1.0, "unreach_since": 0.0,
                  "shield_next": 0.0, "ord2_next": 0.0, "core_next": 0.0,
                  "enemy_is_titan": enemy_is_titan}
            hp = 1.0
            nz = 0
            zero_run = 0.0
            max_zero = 0.0
            n_dash = 0
            n_off = 0
            n_skill_ticks = 0
            n_nolos = 0
            nz_nolos = 0
            freeze_unreach = 0
            ticks = int(T_TOTAL / DT)
            dmg_rate = 0.12 if should_shoot else 0.05
            for i in range(ticks):
                now = i * DT
                # 随机掉血 → recent_dmg
                if rng.random() < dmg_rate * DT:
                    hp = max(0.05, hp - rng.uniform(0.18, 0.30))
                    if mode == "new":
                        st["recent_dmg"] = min(1.0, st["recent_dmg"] + 0.28)
                if mode == "old":
                    mv, dash, off = titan_old(now, st, dist, dr, target_ok, should_shoot, hp)
                else:
                    mv, dash, off = titan_new(now, st, dist, dr, target_ok, should_shoot, hp, rng, cls)
                mag = math.hypot(mv[0], mv[1])
                if not should_shoot:
                    n_nolos += 1
                    if mag > 0.08:
                        nz_nolos += 1
                if mag > 0.08:
                    nz += 1
                    zero_run = 0.0
                else:
                    zero_run += DT
                    max_zero = max(max_zero, zero_run)
                    if not target_ok:
                        freeze_unreach += 1
                if dash:
                    n_dash += 1
                n_off += len(off)
                if off:
                    n_skill_ticks += 1
            res["move_nonzero"].append(100.0 * nz / ticks)
            res["skill_press_pct"].append(100.0 * n_skill_ticks / ticks)
            res["move_nonzero_nolos"].append(
                100.0 * nz_nolos / n_nolos if n_nolos else float("nan"))
            res["zero_time"].append(max_zero)
            res["dash"].append(n_dash * 60.0 / T_TOTAL)
            res["offh"].append(n_off * 60.0 / T_TOTAL)
            res["freeze_when_unreach"].append(100.0 * freeze_unreach / ticks)
    return res


# ---------------------------------------------------------------- 铁驭旧/新逻辑
def pilot_old(now, st, dist, walls, ledges, pos, enemy, rng):
    # v4.7: 抖步 + 全速前推, 无掩体
    if st["strafe_next"] <= now:
        st["strafe_dir"] = 1.0 if rng.random() < 0.5 else -1.0
        st["strafe_next"] = now + 0.28 + rng.random() * 0.4
    return (1.0, st["strafe_dir"])


def pick_cover(walls, ledges, pos, enemy, enemy_titan):
    best_score, best_mv = -9999.0, None
    for i in range(8):
        ang = i * math.pi / 4
        cand = (pos[0] + math.cos(ang) * 190.0, pos[1] + math.sin(ang) * 190.0, pos[2])
        if seg_blocked(walls, pos, cand, tol=36.0):
            continue  # 走不过去
        score = 0.0
        if seg_blocked(walls, cand, enemy):
            score += 45.0
        if roof_over(walls, ledges, cand):
            score += 50.0 if enemy_titan else 24.0
        if walls_near(walls, cand, 130.0) >= 1:
            score += 22.0
        if score > best_score:
            best_score, best_mv = score, cand
    if best_score > 20.0:
        # 世界方向 → 相对"朝敌"的 (前,右)
        fx, fy = enemy[0] - pos[0], enemy[1] - pos[1]
        l = math.hypot(fx, fy) or 1.0
        fx, fy = fx / l, fy / l
        rx, ry = -fy, fx
        dx, dy = best_mv[0] - pos[0], best_mv[1] - pos[1]
        dl = math.hypot(dx, dy) or 1.0
        dx, dy = dx / dl, dy / dl
        return (max(-1.0, min(1.0, dx * fx + dy * fy)), max(-1.0, min(1.0, dx * rx + dy * ry))), best_mv
    return None, None


def pilot_new(now, st, dist, walls, ledges, pos, enemy, enemy_titan, hp, rng):
    need_escape = hp < 0.45 or (enemy_titan and dist < 850.0)
    if need_escape:
        if now >= st["cover_next"]:
            st["cover_next"] = now + 0.35
            mv, cp = pick_cover(walls, ledges, pos, enemy, enemy_titan)
            if mv is not None:
                st["cover_mode"] = 2 if (enemy_titan and dist < 520.0) else 1
                st["cover_mv"] = mv
                st["cover_pos"] = cp
            else:
                st["cover_mode"] = 0
            st["cover_until"] = now + 1.4
    elif st["cover_mode"] != 0:
        if hp >= 0.60 and st["cover_mode"] == 1 and now >= st["cover_until"]:
            st["cover_mode"] = 3
            st["cover_until"] = now + 2.4
            st["peek_fire"] = True
            st["peek_next"] = now + 0.48
        elif now >= st["cover_until"]:
            st["cover_mode"] = 0
    m = st["cover_mode"]
    if m in (1, 2):
        d = xy_dist(pos, st["cover_pos"])
        if d < 60.0:
            return (0.0, max(-1.0, min(1.0, st["cover_orbit"])))
        return st["cover_mv"]
    if m == 3:
        if now >= st["peek_next"]:
            st["peek_fire"] = not st["peek_fire"]
            st["peek_next"] = now + (0.48 if st["peek_fire"] else 0.68)
            st["cover_orbit"] = -st["cover_orbit"]
        return (0.20, st["cover_orbit"] * 0.90) if st["peek_fire"] else (-0.30, -st["cover_orbit"] * 0.95)
    # 默认: 抖步
    if st["strafe_next"] <= now:
        st["strafe_dir"] = 1.0 if rng.random() < 0.5 else -1.0
        st["strafe_next"] = now + 0.28 + rng.random() * 0.4
    return (1.0, st["strafe_dir"])


def run_pilot(mapname, ledges, walls, pairs, rng):
    out = {}
    for mode in ("old", "new"):
        nz, idle_pct, cover_when_hurt, wd_trig = [], [], [], []
        escape_pct, cover_avail = [], []
        for pi, (a, b) in enumerate(pairs):
            dist = xy_dist(a, b)
            enemy_titan = (pi % 2 == 0) and dist < 900.0
            st = {"strafe_dir": 1.0, "strafe_next": 0.0, "cover_mode": 0, "cover_next": 0.0,
                  "cover_until": 0.0, "cover_mv": (1.0, 0.0), "cover_pos": a,
                  "cover_orbit": 1.0, "peek_fire": True, "peek_next": 0.0,
                  "idle_since": -1.0, "unstick_until": 0.0, "_pick_probe": 0.0}
            hp = 1.0
            n_nz = 0
            idle_ticks = 0
            hurt_ticks = 0
            hurt_cover = 0
            escape_ticks = 0
            escape_taken = 0
            pick_tries = 0
            pick_ok = 0
            wd = 0
            ticks = int(T_TOTAL / DT)
            rng2 = random.Random(rng.randrange(1 << 30))
            for i in range(ticks):
                now = i * DT
                if rng2.random() < 0.30 * DT:
                    hp = max(0.05, hp - rng2.uniform(0.12, 0.22))
                if mode == "old":
                    mv = pilot_old(now, st, dist, walls, ledges, a, b, rng2)
                else:
                    mv = pilot_new(now, st, dist, walls, ledges, a, b, enemy_titan, hp, rng2)
                    if hp < 0.45:
                        hurt_ticks += 1
                        if st["cover_mode"] != 0:
                            hurt_cover += 1
                    if hp < 0.45 or (enemy_titan and dist < 850.0):
                        escape_ticks += 1
                        if st["cover_mode"] != 0:
                            escape_taken += 1
                        if now >= st["_pick_probe"]:
                            st["_pick_probe"] = now + 0.35
                            pick_tries += 1
                            if pick_cover(walls, ledges, a, b, enemy_titan)[0] is not None:
                                pick_ok += 1
                speed = math.hypot(mv[0], mv[1]) * PILOT_BASE_SPEED
                if speed < 95.0:
                    idle_ticks += 1
                    if st["idle_since"] < 0:
                        st["idle_since"] = now
                    if mode == "new" and now >= st["unstick_until"] and now - st["idle_since"] >= 0.9:
                        st["unstick_until"] = now + 0.85
                        st["idle_since"] = -1.0
                        wd += 1
                        mv = (1.0, 0.55)
                else:
                    n_nz += 1
                    st["idle_since"] = -1.0
                if mode == "new" and now < st["unstick_until"]:
                    mv = (1.0, 0.55)
            nz.append(100.0 * n_nz / ticks)
            idle_pct.append(100.0 * idle_ticks / ticks)
            cover_when_hurt.append(100.0 * hurt_cover / hurt_ticks if hurt_ticks else 0.0)
            escape_pct.append(100.0 * escape_taken / escape_ticks if escape_ticks else 0.0)
            cover_avail.append(100.0 * pick_ok / pick_tries if pick_tries else 0.0)
            wd_trig.append(wd * 60.0 / T_TOTAL)
        out[mode] = {"move_nonzero_pct": round(sum(nz) / len(nz), 2),
                     "idle_pct": round(sum(idle_pct) / len(idle_pct), 2),
                     "cover_when_hurt_pct": round(sum(cover_when_hurt) / len(cover_when_hurt), 2),
                     "cover_take_when_escape_pct": round(sum(escape_pct) / len(escape_pct), 2),
                     "cover_candidate_avail_pct": round(sum(cover_avail) / len(cover_avail), 2),
                     "watchdog_per_min": round(sum(wd_trig) / len(wd_trig), 2)}
    return out


def main():
    maps = mapdata_local.load_maps()
    rng = random.Random(20261226)
    report = {"titan": {}, "pilot": {}, "maps": []}
    agg = {"titan_old": [], "titan_new": [], "pilot_old": [], "pilot_new": []}
    for mp, geo in sorted(maps.items()):
        ledges, walls = geo["ledges"], geo["walls"]
        if len(ledges) < 4 or len(walls) < 8:
            continue
        rng_m = random.Random(sum(ord(c) for c in mp) * 7919)
        # 取节点对: 站人点 = 墙前地面点 + 平台顶面
        nodes = ground_nodes(walls, ledges)
        pairs = []
        tries = 0
        while len(pairs) < 48 and tries < 3000:
            tries += 1
            a, b = rng_m.choice(nodes), rng_m.choice(nodes)
            d = xy_dist(a, b)
            if 250.0 <= d <= 1600.0:
                pairs.append((a, b))
        if len(pairs) < 8:
            continue
        cls = ["ronin", "northstar", "ion", "tone", "legion", "monarch", "scorch"][len(pairs) % 7]
        t = run_titan(mp, ledges, walls, pairs, cls, random.Random(rng_m.randrange(1 << 30)))
        p = run_pilot(mp, ledges, walls, pairs, random.Random(rng_m.randrange(1 << 30)))
        # 旧/新分开汇总: run_titan 内每个 pair 先 old 后 new → 列表交错; 拆开
        def split(lst):
            return lst[0::2], lst[1::2]

        def avg(lst):
            return round(sum(lst) / len(lst), 2) if lst else 0.0

        o_nz, n_nz = split(t["move_nonzero"])
        o_zt, n_zt = split(t["zero_time"])
        o_da, n_da = split(t["dash"])
        o_of, n_of = split(t["offh"])
        o_fz, n_fz = split(t["freeze_when_unreach"])
        o_nl, n_nl = split(t["move_nonzero_nolos"])
        o_sk, n_sk = split(t["skill_press_pct"])

        def avg_skipnan(lst):
            v = [x for x in lst if x == x]
            return round(sum(v) / len(v), 2) if v else 0.0
        row = {
            "map": mp, "pairs": len(pairs), "titan_class": cls,
            "titan_old": {"move_nonzero_pct": avg(o_nz), "max_zero_s": avg(o_zt),
                          "dash_per_min": avg(o_da), "offhand_per_min": avg(o_of),
                          "freeze_when_unreach_pct": avg(o_fz),
                          "move_nonzero_nolos_pct": avg_skipnan(o_nl),
                          "skill_press_pct": avg(o_sk)},
            "titan_new": {"move_nonzero_pct": avg(n_nz), "max_zero_s": avg(n_zt),
                          "dash_per_min": avg(n_da), "offhand_per_min": avg(n_of),
                          "freeze_when_unreach_pct": avg(n_fz),
                          "move_nonzero_nolos_pct": avg_skipnan(n_nl),
                          "skill_press_pct": avg(n_sk)},
            "pilot_old": p["old"], "pilot_new": p["new"],
        }
        report["maps"].append(row)
        agg["titan_old"].append(row["titan_old"])
        agg["titan_new"].append(row["titan_new"])
        agg["pilot_old"].append(row["pilot_old"])
        agg["pilot_new"].append(row["pilot_new"])

    def mean(rows, key):
        return round(sum(r[key] for r in rows) / len(rows), 2) if rows else 0.0

    report["titan"] = {
        "maps": len(report["maps"]),
        "old": {k: mean(agg["titan_old"], k) for k in agg["titan_old"][0]},
        "new": {k: mean(agg["titan_new"], k) for k in agg["titan_new"][0]},
    }
    report["pilot"] = {
        "old": {k: mean(agg["pilot_old"], k) for k in agg["pilot_old"][0]},
        "new": {k: mean(agg["pilot_new"], k) for k in agg["pilot_new"][0]},
    }
    out = os.path.expanduser("~/tf2bot-bake/v415_sim_report.json")
    json.dump(report, open(out, "w"), indent=1)
    print("maps simulated:", report["titan"]["maps"])
    print("\n== 泰坦 (21 图均值, 决策层) ==")
    for k in report["titan"]["old"]:
        print(f"  {k:26s} old={report['titan']['old'][k]:8.2f}   new={report['titan']['new'][k]:8.2f}")
    print("\n== 铁驭 (21 图均值, 决策层) ==")
    for k in report["pilot"]["old"]:
        print(f"  {k:26s} old={report['pilot']['old'][k]:8.2f}   new={report['pilot']['new'][k]:8.2f}")
    print("\nreport ->", out)


if __name__ == "__main__":
    main()
