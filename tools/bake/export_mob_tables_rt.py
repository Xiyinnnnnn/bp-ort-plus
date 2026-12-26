#!/usr/bin/env python3
"""把 v47 机动表导出成 DLL 可直接读的紧凑文本 (60u 格量化)
输出: ~/tf2bot-bake/v47_static_mobility/rt/<map>.txt
  J kx ky kz           (禁跳: 低天花板格)
  S kx ky kz mask      (膝高小障碍 4 向位掩码)
  H kx ky kz dir       (滑铲跳直线段格 + 走向 0:+X 1:+Y 2:+X+Y 3:+X-Y)
"""
import json, glob, os, math, shutil
SRC = os.path.expanduser("~/tf2bot-bake/v47_static_mobility")
DST = f"{SRC}/rt"
GAME = os.path.expanduser("~/.local/share/Steam/steamapps/common/Titanfall2/R2Northstar/tf2bot_mobility")
os.makedirs(DST, exist_ok=True); os.makedirs(GAME, exist_ok=True)
q = lambda v: math.floor(v / 60.0)
n = 0
for f in sorted(glob.glob(f"{SRC}/nojump_zones_*.json")):
    mp = os.path.basename(f).replace("nojump_zones_", "").replace(".json", "")
    lines = []
    d = json.load(open(f))
    for x, y, z, roof in d["cells"]:
        lines.append(f"J {q(x)} {q(y)} {q(z)}")
    d2 = json.load(open(f"{SRC}/step_obstacles_{mp}.json"))
    for x, y, z, knee in d2["cells"]:
        lines.append(f"S {q(x)} {q(y)} {q(z)} {int(knee)}")
    d3 = json.load(open(f"{SRC}/hop_lanes_{mp}.json"))
    for lane in d3["lanes"]:
        if len(lane) < 2: continue
        # 走向: 用前两格差判断
        dx = lane[1][0] - lane[0][0]; dy = lane[1][1] - lane[0][1]
        if abs(dx) < 1: dir_ = 1
        elif abs(dy) < 1: dir_ = 0
        else: dir_ = 2 if dx * dy > 0 else 3
        for p in lane:
            lines.append(f"H {q(p[0])} {q(p[1])} {q(p[2])} {dir_}")
    out = f"{DST}/{mp}.txt"
    open(out, "w").write("\n".join(lines) + "\n")
    shutil.copy(out, f"{GAME}/{mp}.txt")
    n += 1
    print(mp, len(lines), "lines")
print("maps:", n, "->", DST, "and", GAME)
