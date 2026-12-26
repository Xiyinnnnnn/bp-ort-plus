#!/usr/bin/env python3
"""解析 nslog 里 v2 探针的 MP2_* 行 (tf2bot_map_probe.gnut)。
   MP2_G  x,y,z,roof,wh,wmask,tit,titd,flat   → 地面节点(带天花板高/柱子/泰坦净空)
   MP2_W  x,y,z,nx,ny                          → 墙面样点
   MP2_ENT class,x,y,z                         → 实体(出生点/据点/旗点...)
   MP2_P  index,team,x,y,z,isTitan             → 当时玩家位置
"""
import glob
import os

LOG_DIR = os.path.expanduser(
    "~/.local/share/Steam/steamapps/common/Titanfall2/R2Northstar/logs")


def _f(v, d=0.0):
    try:
        return float(v)
    except (TypeError, ValueError):
        return d


def load_v2(log_dir=LOG_DIR):
    per = {}
    for f in sorted(glob.glob(log_dir + "/nslog*.txt"), key=os.path.getmtime):
        cur = None
        for ln in open(f, errors="ignore"):
            if "MP2_BEGIN map=" in ln:
                cur = ln.split("map=")[1].split()[0]
                per.setdefault(cur, {"ground": {}, "walls": {}, "ents": {}, "players": [],
                                      "headers": []})
                per[cur]["headers"].append(ln.strip())
            elif "MP2_END" in ln:
                cur = None
            elif cur and "MP2_G " in ln:
                p = ln.split("MP2_G ")[1].strip().split(",")
                if len(p) >= 9:
                    g = {"pos": [_f(p[0]), _f(p[1]), _f(p[2])], "roof": _f(p[3], -1.0),
                         "wh": int(_f(p[4])), "wmask": int(_f(p[5])), "titan": int(_f(p[6])),
                         "titd": _f(p[7], 999.0), "flat": int(_f(p[8]))}
                    k = (round(g["pos"][0] / 40), round(g["pos"][1] / 40), round(g["pos"][2] / 40))
                    per[cur]["ground"][k] = g
            elif cur and "MP2_W " in ln:
                p = ln.split("MP2_W ")[1].strip().split(",")
                if len(p) >= 5:
                    w = [_f(p[0]), _f(p[1]), _f(p[2]), _f(p[3]), _f(p[4])]
                    k = (round(w[0] / 20), round(w[1] / 20), round(w[2] / 20))
                    per[cur]["walls"][k] = w
            elif cur and "MP2_ENT " in ln:
                p = ln.split("MP2_ENT ")[1].strip().split(",")
                if len(p) >= 4:
                    cn = p[0]
                    per[cur]["ents"].setdefault(cn, []).append([_f(x) for x in p[1:4]])
            elif cur and "MP2_P " in ln:
                p = ln.split("MP2_P ")[1].strip().split(",")
                if len(p) >= 6:
                    per[cur]["players"].append(p)
    for d in per.values():
        d["ground"] = list(d["ground"].values())
        d["walls"] = list(d["walls"].values())
        d["ents"] = {k: v for k, v in d["ents"].items()}
    return per


if __name__ == "__main__":
    m = load_v2()
    print("maps with MP2:", len(m))
    for k, v in sorted(m.items()):
        print(f"  {k:24s} ground={len(v['ground']):5d} walls={len(v['walls']):5d} "
              f"ents={sum(len(x) for x in v['ents'].values()):4d} players={len(v['players']):3d}")
