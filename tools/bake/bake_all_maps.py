#!/usr/bin/env python3
import glob, os, re, json, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import simulate_3d_routes as sim

base = os.path.expanduser("~/.local/share/Steam/steamapps/common/Titanfall2/R2Northstar/logs")
outdir = os.path.expanduser("~/tf2bot-bake")
files = sorted(glob.glob(base + "/nslog*.txt"), key=os.path.getmtime)

per = {}  # map -> {"ledges":[], "walls":[], "phys":{}}
for f in files:
    cur = None
    for ln in open(f, errors="ignore"):
        if "TF2BOT_MAP3D_START map=" in ln:
            cur = ln.split("map=")[1].strip(); per.setdefault(cur, {"ledges": set(), "walls": set(), "phys": {}})
        elif "TF2BOT_MAP3D_END" in ln:
            cur = None
        elif cur and "TF2BOT_LEDGE " in ln:
            try: per[cur]["ledges"].add(tuple(round(float(v),1) for v in ln.split("TF2BOT_LEDGE ")[1].strip().split(",")[:3]))
            except: pass
        elif cur and "TF2BOT_WALL " in ln:
            try: per[cur]["walls"].add(tuple(round(float(v),2) for v in ln.split("TF2BOT_WALL ")[1].strip().split(",")[:5]))
            except: pass
        else:
            m = re.search(r"(sv_[a-z]+)\s*=\s*(-?[\d.]+)", ln)
            if m and "PHYS" in ln:
                mp = re.search(r"map=(\S+)", ln)
                pass

anchors = {}
for mp, d in sorted(per.items()):
    ledges = sorted(d["ledges"]); walls = sorted(d["walls"])
    if not ledges: continue
    cx = sum(p[0] for p in ledges)/len(ledges); cy = sum(p[1] for p in ledges)/len(ledges); cz = min(p[2] for p in ledges)
    routes = []
    for i,a in enumerate(ledges):
        r = sim.simulate_slingshot((cx,cy,cz), a, (a[0]-cx, a[1]-cy)); r["id"]=f"slingshot_{i}"; routes.append(r)
    data = {"map": mp, "start_guess":[round(v,1) for v in (cx,cy,cz)], "ledge_count": len(ledges), "wall_count": len(walls),
            "grapple_routes": routes, "wall_samples": [list(w) for w in walls[:40]]}
    json.dump(data, open(f"{outdir}/map_routes_{mp}.json","w"), indent=1)
    rs = sorted(routes, key=lambda r: -(0.5*r["peak_speed_u_s"] + 0.05*r["dist_2_2s_u"]))
    seen=set(); top=[]
    for r in rs:
        a=r["anchor"]; k=(round(a[0]/400), round(a[1]/400), round(a[2]/600))
        if k in seen: continue
        seen.add(k); top.append(a)
        if len(top)>=8: break
    anchors[mp]=top
    print(f"{mp:24s} ledges={len(ledges):3d} walls={len(walls):3d} routes={len(routes):3d} top1={top[0] if top else None}")

# gnut snippet
lines = ["\tswitch ( GetMapName() )", "\t{"]
for mp, top in anchors.items():
    lines.append(f'\t\tcase "{mp}":')
    lines.append("\t\t\ttf2botBakedAnchors = [ " + ", ".join(f"Vector( {a[0]:.1f}, {a[1]:.1f}, {a[2]:.1f} )" for a in top) + " ]")
    lines.append("\t\t\tbreak")
lines += ["\t}"]
open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "anchors_snippet.gnut"), "w").write("\n".join(lines)+"\n")
json.dump(anchors, open(os.path.join(outdir,"map_anchors.json"),"w"), indent=1)
print("maps baked:", len(anchors))
