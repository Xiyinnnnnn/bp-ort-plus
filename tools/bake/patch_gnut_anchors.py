#!/usr/bin/env python3
"""用 v47 60u 高精度锚点重写 gnut 的 tf2botBakedAnchors switch 块 (21 图 × 24 点)"""
import json, glob, os, re, sys

GNUT = os.path.expanduser("~/.local/share/Steam/steamapps/common/Titanfall2/R2Northstar/mods/TF2BOT.OfflineDelayedBots/mod/scripts/vscripts/offline_delayed_bots.gnut")
SRC = os.path.expanduser("~/tf2bot-bake/v47_static_mobility")

def vecs(pts):
    return ", ".join(f"Vector( {p[0]:.1f}, {p[1]:.1f}, {p[2]:.1f} )" for p in pts)

anchors = {}
for f in sorted(glob.glob(f"{SRC}/grapple_anchors_*.json")):
    d = json.load(open(f))
    anchors[d["map"]] = d["anchors"]

s = open(GNUT).read()
start = s.index("switch ( GetMapName() )")
block_start = s.index("{", start)
# 找匹配的右大括号 (逐字符计数)
depth, i = 0, block_start
while True:
    c = s[i]
    if c == "{": depth += 1
    elif c == "}":
        depth -= 1
        if depth == 0: break
    i += 1
block_end = i
old = s[block_start:block_end+1]

lines = ["{"]
for mp in sorted(anchors):
    lines.append(f'\t\tcase "{mp}":')
    lines.append(f"\t\t\ttf2botBakedAnchors = [ {vecs(anchors[mp])} ]")
    lines.append("\t\t\tbreak")
lines.append("\t}")
new = "\n".join(lines)
open(GNUT + ".bak-v47-anchors", "w").write(s)
s2 = s[:block_start] + new + s[block_end+1:]
open(GNUT, "w").write(s2)
print("rewrote", len(anchors), "maps;", len(old), "->", len(new), "chars")
