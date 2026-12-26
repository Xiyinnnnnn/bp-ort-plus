#!/usr/bin/env python3
"""本地地图数据读取: 从 nslog 的 TF2BOT_MAP3D / TF2BOT_LEDGE / TF2BOT_WALL 行重建每图几何。
   注意: LEDGE = 高于基准面 >=140u 的平台/屋顶顶面; WALL = 基准面 +180u 高度水平探到的墙面点(带法线)。
   采样步长 280u → 稀疏, 只适合统计/粗网格, 不等价于 navmesh。"""
import glob
import os

LOG_DIR = os.path.expanduser(
    "~/.local/share/Steam/steamapps/common/Titanfall2/R2Northstar/logs")


def load_maps(log_dir=LOG_DIR):
    per = {}
    for f in sorted(glob.glob(log_dir + "/nslog*.txt")):
        cur = None
        for ln in open(f, errors="ignore"):
            if "TF2BOT_MAP3D_START map=" in ln:
                cur = ln.split("map=")[1].strip()
                per.setdefault(cur, {"L": set(), "W": set()})
            elif "TF2BOT_MAP3D_END" in ln:
                cur = None
            elif cur and "TF2BOT_LEDGE " in ln:
                try:
                    v = ln.split("TF2BOT_LEDGE ")[1].strip().split(",")
                    per[cur]["L"].add(tuple(round(float(x), 1) for x in v[:3]))
                except ValueError:
                    pass
            elif cur and "TF2BOT_WALL " in ln:
                try:
                    v = ln.split("TF2BOT_WALL ")[1].strip().split(",")
                    per[cur]["W"].add(tuple(round(float(x), 2) for x in v[:5]))
                except ValueError:
                    pass
    out = {}
    for mp, d in per.items():
        if not d["L"] and not d["W"]:
            continue
        out[mp] = {"ledges": sorted(d["L"]), "walls": sorted(d["W"])}
    return out


if __name__ == "__main__":
    m = load_maps()
    print("maps", len(m), "ledges", sum(len(v["ledges"]) for v in m.values()),
          "walls", sum(len(v["walls"]) for v in m.values()))
