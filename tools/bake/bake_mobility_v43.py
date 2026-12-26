#!/usr/bin/env python3
"""v4.3 3D 机动仿真 (+兔子跳 bhop +空中转向 air turn): 跳跃 / 二段跳 / 爬墙(wallrun) / 勾爪 四类链接 + 锚点重排。
数据来源: nslog TF2BOT_LEDGE / TF2BOT_WALL (21 张图)
物理: g=750, jump_vz=270 (apex 48.6u, 滞空 0.72s), 二段跳再 +270, 空中横速 320,
      wallrun 400u/s 沿墙 1.0s 爬升 ~150u, 勾爪 slingshot 沿用 simulate_3d_routes。
"""
import glob, os, re, json, math, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import simulate_3d_routes as sim
import sim_bhop_airturn as bhop

G = 750.0
JUMP_VZ = 270.0
AIR_HSPD = 320.0
SINGLE_APEX = JUMP_VZ * JUMP_VZ / (2 * G)      # 48.6u
DOUBLE_APEX = SINGLE_APEX * 2                   # 97.2u
SINGLE_T = 2 * JUMP_VZ / G                      # 0.72s
DOUBLE_T = SINGLE_T * 1.83                      # ~1.32s (二段跳延长滞空)
WALLRUN_SPD = 400.0
WALLRUN_T = 1.0
WALLRUN_GAIN = 150.0
STEP_MAX = 40.0

base = os.path.expanduser("~/.local/share/Steam/steamapps/common/Titanfall2/R2Northstar/logs")
outdir = os.path.expanduser("~/tf2bot-bake")

per = {}
for f in sorted(glob.glob(base + "/nslog*.txt"), key=os.path.getmtime):
    cur = None
    for ln in open(f, errors="ignore"):
        if "TF2BOT_MAP3D_START map=" in ln:
            cur = ln.split("map=")[1].strip(); per.setdefault(cur, {"ledges": set(), "walls": set()})
        elif "TF2BOT_MAP3D_END" in ln:
            cur = None
        elif cur and "TF2BOT_LEDGE " in ln:
            try: per[cur]["ledges"].add(tuple(round(float(v),1) for v in ln.split("TF2BOT_LEDGE ")[1].strip().split(",")[:3]))
            except: pass
        elif cur and "TF2BOT_WALL " in ln:
            try: per[cur]["walls"].add(tuple(round(float(v),2) for v in ln.split("TF2BOT_WALL ")[1].strip().split(",")[:5]))
            except: pass

def hdist(a,b): return math.hypot(a[0]-b[0], a[1]-b[1])

def simulate_jump(start, target, double):
    """简化: 用解析式判断 + 模拟落点 (落地平面取 start.z)"""
    dh = target[2] - start[2]
    d = hdist(start, target)
    apex = DOUBLE_APEX if double else SINGLE_APEX
    t_air = DOUBLE_T if double else SINGLE_T
    reach = AIR_HSPD * t_air
    ok = (dh <= apex - 4.0) and (d <= reach)
    return {"ok": bool(ok), "dh": round(dh,1), "d": round(d,1), "apex": round(apex,1), "reach": round(reach,1)}

def simulate_wallclimb(w, direction=1):
    """w=(x,y,z,nx,ny); 沿墙切线跑 1.0s -> 爬升 z+150, 横移 400"""
    x,y,z,nx,ny = w[0],w[1],w[2],w[3],w[4]
    n = math.hypot(nx,ny) or 1.0
    tx, ty = -ny/n*direction, nx/n*direction
    ex, ey, ez = x + tx*WALLRUN_SPD*WALLRUN_T, y + ty*WALLRUN_SPD*WALLRUN_T, z + WALLRUN_GAIN
    return {"start":[round(x,1),round(y,1),round(z,1)], "end":[round(ex,1),round(ey,1),round(ez,1)],
            "tangent":[round(tx,3),round(ty,3)], "gain_z": WALLRUN_GAIN}

anchors = {}
summary = {}
for mp, d in sorted(per.items()):
    ledges = sorted(d["ledges"]); walls = sorted(d["walls"])
    if not ledges: continue
    lset = ledges[:200]
    jump_links, double_links = [], []
    for i,a in enumerate(lset):
        best_j = best_d = None
        for j,b in enumerate(lset):
            if i==j: continue
            dh = b[2]-a[2]; dd = hdist(a,b)
            if dh < -200 or dd > 600: continue
            r1 = simulate_jump(a,b,False); r2 = simulate_jump(a,b,True)
            if r1["ok"] and (best_j is None or dd < best_j[1]): best_j=(j,dd,dh)
            if r2["ok"] and (best_d is None or dd < best_d[1]): best_d=(j,dd,dh, r1["ok"])
        if best_j: jump_links.append({"from":list(a),"to":list(lset[best_j[0]]),"d":round(best_j[1],1),"dh":round(best_j[2],1),"kind":"jump"})
        if best_d and not best_d[3]:
            double_links.append({"from":list(a),"to":list(lset[best_d[0]]),"d":round(best_d[1],1),"dh":round(best_d[2],1),"kind":"double_jump"})
    # v4.3 兔子跳 / 空中转向 (全局结论, 每图都写一份方便 DLL/文档对齐)
    bhop_rows = bhop.sweep_bhop()
    bhop_best = max(bhop_rows, key=lambda r: r["end_spd"])
    air_turn = []
    for yr in [20.0, 40.0, 60.0, 90.0, 120.0, 170.0]:
        h = bhop.simulate(duck_ticks=2, yaw_rate=yr, hops=1)[0]
        air_turn.append({"yaw_rate": yr, "turned_deg": round(h["turned"],1),
                         "end_spd": round(h["end_spd"],1), "retain": round(h["end_spd"]/320.0,3)})
    # 每跳 (air 0.68s + ground ~0.03s) 跑 ~235u, 6 跳 ~1410u 平地/下坡
    HOP_DIST = 235.0
    bhop_links = []
    for i, a in enumerate(lset):
        for j, b in enumerate(lset):
            if i == j: continue
            dh = b[2] - a[2]; dd = hdist(a, b)
            if dh > 12.0 or dd <= 300.0 or dd > 1400.0: continue
            hops = max(1, int(math.ceil(dd / HOP_DIST)))
            bhop_links.append({"from": list(a), "to": list(b), "d": round(dd,1),
                               "dh": round(dh,1), "hops": hops, "kind": "bhop"})
    climb_links = []
    for w in walls:
        n = math.hypot(w[3], w[4])
        if n < 0.5 or n > 1.2: continue
        climb_links.append(simulate_wallclimb(w, 1))
        climb_links.append(simulate_wallclimb(w, -1))
    cx = sum(p[0] for p in ledges)/len(ledges); cy = sum(p[1] for p in ledges)/len(ledges); cz = min(p[2] for p in ledges)
    routes = []
    for i,a in enumerate(ledges):
        r = sim.simulate_slingshot((cx,cy,cz), a, (a[0]-cx, a[1]-cy)); r["id"]=f"slingshot_{i}"; routes.append(r)

    # 锚点评分: 勾爪爆发 + 二段跳可达性加成 + 靠墙可攀爬加成
    def score(r):
        a = r["anchor"]
        bonus = 0.0
        for l in lset:
            if simulate_jump(l, a, True)["ok"]:
                bonus += 120.0; break
        # 附近 200u 内有可攀墙点 -> +40
        for w in walls[:400]:
            if abs(w[0]-a[0])<250 and abs(w[1]-a[1])<250: bonus += 40.0; break
        # v4.3: 有 bhop(兔跳/滑铲跳链) 可达的坡/平台 -> +60
        for l in lset:
            if abs(l[2]-a[2]) < 60.0 and 80.0 < hdist(l, a) < 1200.0: bonus += 60.0; break
        return 0.5*r["peak_speed_u_s"] + 0.05*r["dist_2_2s_u"] + bonus

    rs = sorted(routes, key=lambda r:-score(r))
    seen=set(); top=[]
    for r in rs:
        a=r["anchor"]; k=(round(a[0]/400), round(a[1]/400), round(a[2]/600))
        if k in seen: continue
        seen.add(k); top.append(a)
        if len(top)>=8: break
    anchors[mp]=top
    data = {"map": mp, "physics":{"g":G,"jump_vz":JUMP_VZ,"single_apex":round(SINGLE_APEX,1),
              "double_apex":round(DOUBLE_APEX,1),"wallrun_spd":WALLRUN_SPD,"wallrun_gain":WALLRUN_GAIN},
            "ledge_count":len(ledges), "wall_count":len(walls),
            "jump_links":jump_links[:60], "double_links":double_links[:60],
            "climb_links":climb_links[:80], "grapple_routes":routes[:200],
            "bhop_links":bhop_links[:80],
            "bhop":{"best":bhop_best,"sweep":bhop_rows,"air_turn":air_turn,
                     "hop_dist_u":HOP_DIST,"hops_full_range_u":round(HOP_DIST*6,1)},
            "anchors":top, "start_guess":[round(cx,1),round(cy,1),round(cz,1)]}
    json.dump(data, open(f"{outdir}/map_mobility_{mp}.json","w"), indent=1)
    summary[mp]={"ledges":len(ledges),"walls":len(walls),"jump":len(jump_links),"double":len(double_links),
                 "climb":len(climb_links),"bhop":len(bhop_links),"routes":len(routes)}
    print(f"{mp:22s} jump={len(jump_links):3d} dbl={len(double_links):3d} climb={len(climb_links):4d} routes={len(routes):3d}")

lines = ["\tswitch ( GetMapName() )", "\t{"]
for mp, top in anchors.items():
    lines.append(f'\t\tcase "{mp}":')
    lines.append("\t\t\ttf2botBakedAnchors = [ " + ", ".join(f"Vector( {a[0]:.1f}, {a[1]:.1f}, {a[2]:.1f} )" for a in top) + " ]")
    lines.append("\t\t\tbreak")
lines += ["\t}"]
open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "anchors_snippet.gnut"), "w").write("\n".join(lines)+"\n")
json.dump(anchors, open(os.path.join(outdir,"map_anchors.json"),"w"), indent=1)
json.dump(summary, open(os.path.join(outdir,"mobility_summary.json"),"w"), indent=1)
print("maps:", len(anchors), "total", sum(v['jump'] for v in summary.values()), "jump /",
      sum(v['double'] for v in summary.values()), "double /", sum(v['climb'] for v in summary.values()), "climb")
