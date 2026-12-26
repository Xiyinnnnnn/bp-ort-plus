#!/usr/bin/env python3
"""从 nslog 的 TF2BOT_LEDGE / TF2BOT_WALL / TF2BOT_PHYS 行烘焙 3D 机动路线 (map_routes_<map>.json)
用法: bake_routes_from_log.py <nslog> [out.json]
"""
import json, re, sys, os
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import simulate_3d_routes as sim

def parse_lines(path):
    ledges, walls = [], []
    mapname = "unknown"
    phys = {}
    with open(path, errors="ignore") as f:
        for ln in f:
            if "TF2BOT_LEDGE " in ln:
                try:
                    x, y, z = [float(v) for v in ln.split("TF2BOT_LEDGE ")[1].strip().split(",")[:3]]
                    ledges.append((x, y, z))
                except Exception:
                    pass
            elif "TF2BOT_WALL " in ln:
                try:
                    p = [float(v) for v in ln.split("TF2BOT_WALL ")[1].strip().split(",")]
                    if len(p) >= 5:
                        walls.append(tuple(p[:5]))
                except Exception:
                    pass
            elif "TF2BOT_MAP3D_START" in ln:
                m = re.search(r"map=(\S+)", ln)
                if m: mapname = m.group(1)
            elif "sv_gravity =" in ln or "sv_airaccelerate =" in ln or "sv_maxspeed =" in ln or "sv_friction =" in ln:
                m = re.search(r"(sv_[a-z]+)\s*=\s*(-?[\d.]+)", ln)
                if m: phys[m.group(1)] = float(m.group(2))
    return mapname, ledges, walls, phys

def main():
    log = sys.argv[1]
    out = sys.argv[2] if len(sys.argv) > 2 else None
    mapname, ledges, walls, phys = parse_lines(log)
    # 去重(网格化 1u)
    ledges = sorted(set((round(x, 1), round(y, 1), round(z, 1)) for x, y, z in ledges))
    walls = sorted(set(tuple(round(v, 2) for v in w) for w in walls))
    if not ledges:
        print("no ledges found"); return
    cx = sum(p[0] for p in ledges) / len(ledges)
    cy = sum(p[1] for p in ledges) / len(ledges)
    cz = min(p[2] for p in ledges)
    start = (cx, cy, cz)
    routes = []
    for i, a in enumerate(ledges):
        res = sim.simulate_slingshot(start, a, (a[0] - cx, a[1] - cy))
        res["id"] = f"slingshot_{i}"
        routes.append(res)
    data = {
        "map": mapname,
        "physics_measured": phys,
        "physics_used": sim.PHYS,
        "start_guess": [round(v, 1) for v in start],
        "ledge_count": len(ledges),
        "wall_count": len(walls),
        "wall_samples": [list(w) for w in walls[:40]],
        "grapple_routes": routes,
    }
    out = out or f"map_routes_{mapname}.json"
    with open(out, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2)
    peaks = [r["peak_speed_u_s"] for r in routes]
    dists = [r["dist_2_2s_u"] for r in routes]
    print(f"map={mapname} ledges={len(ledges)} walls={len(walls)} phys={phys}")
    print(f"routes={len(routes)} peak avg={sum(peaks)/len(peaks):.0f} max={max(peaks):.0f} dist2.2s avg={sum(dists)/len(dists):.0f}")
    print("->", out)

if __name__ == "__main__":
    main()
