#!/usr/bin/env python3
"""静态 MP2 日志 → 老 TF2BOT_MAP3D/LEDGE/WALL 口径日志（喂 mapdata_local / sim_v415）"""
import sys, os, glob

def convert(mp2_path, out_path):
    cur = None
    dirs = [(1,0),(0,1),(-1,0),(0,-1),(0.707,0.707),(-0.707,0.707),(-0.707,-0.707),(0.707,-0.707)]
    nL = nW = 0
    with open(out_path, "w") as fo:
        for ln in open(mp2_path, errors="ignore"):
            if "MP2_BEGIN map=" in ln:
                cur = ln.split("map=")[1].split()[0]
                fo.write(f"TF2BOT_MAP3D_START map={cur}\n")
            elif "MP2_END" in ln:
                fo.write(f"TF2BOT_MAP3D_END ledges={nL} walls={nW}\n")
                cur = None
            elif "MP2_G " in ln:
                p = ln.split("MP2_G ")[1].strip().split(",")
                x, y, z, roof, wh, wmask = float(p[0]), float(p[1]), float(p[2]), float(p[3]), int(float(p[4])), int(float(p[5]))
                fo.write(f"TF2BOT_LEDGE {x:.1f},{y:.1f},{z:.1f}\n"); nL += 1
                for i in range(8):
                    if (wmask >> i) & 1:
                        dx, dy = dirs[i]
                        fo.write(f"TF2BOT_WALL {x+dx*110:.2f},{y+dy*110:.2f},{z+58:.2f},{-dx:.2f},{-dy:.2f}\n"); nW += 1
    return nL, nW

if __name__ == "__main__":
    src = sys.argv[1]; dst = sys.argv[2]
    print(convert(src, dst))
