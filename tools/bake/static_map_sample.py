#!/usr/bin/env python3
"""从 .bsp(rBSP v37) 静态复刻 MP2 探针语义: 地面/天花板/柱墙/泰坦净空/连续性
用法: static_map_sample.py <map.bsp> [out.mp2.log] [step=140]
输出行与 tf2bot_map_probe.gnut 的 MP2_* 完全同格式, 可直接被 mapdata_mp2.py 消费。
"""
import sys, math, numpy as np, bsp_tool
from bsp_tool.branches.respawn import titanfall as tf

CELL = 45.0  # 体素边长

def build_samples(bsp, sample_area=60.0, max_samples=9_000_000):
    V = np.array([[v.x, v.y, v.z] for v in bsp.VERTICES], dtype=np.float32)
    VN = np.array([[v.x, v.y, v.z] for v in bsp.VERTEX_NORMALS], dtype=np.float32)
    idx = np.asarray(bsp.MESH_INDICES, dtype=np.int64)
    ms = bsp.MATERIAL_SORTS
    lumps = {}
    for nm in ("VERTEX_UNLIT", "VERTEX_UNLIT_TS", "VERTEX_LIT_FLAT", "VERTEX_LIT_BUMP", "VERTEX_BLINN_PHONG"):
        arr = getattr(bsp, nm, None)
        if arr: lumps[nm] = np.asarray([v.position_index for v in arr], np.int64)
    tri_pos = []
    mod = bsp.MODELS[0]
    for mi in range(mod.first_mesh, mod.first_mesh + mod.num_meshes):
        m = bsp.MESHES[mi]
        if m.num_triangles == 0: continue
        lump = (m.flags & tf.MeshFlags.MASK_VERTEX).name
        pi = lumps.get(lump)
        if pi is None: continue
        vi = ms[m.material_sort].vertex_offset + idx[m.first_mesh_index*3:(m.first_mesh_index+m.num_triangles)*3]
        p = V[pi[vi]]
        t = p.reshape(-1, 3, 3)
        a, b, c = t[:,0], t[:,1], t[:,2]
        n = np.cross(b - a, c - a)
        ln = np.linalg.norm(n, axis=1)
        ok = ln > 1e-6
        t = t[ok]; n = n[ok] / ln[ok][:, None]
        area = 0.5 * ln[ok]
        # 丢弃超大三角(通常为天空/包围盒)以免污染
        t = t[area < 4.0e6]; n = n[area < 4.0e6]; area = area[area < 4.0e6]
        tri_pos.append((t, n, area))
    T = np.concatenate([x[0] for x in tri_pos]); N = np.concatenate([x[1] for x in tri_pos]); A = np.concatenate([x[2] for x in tri_pos])
    # 面积加权随机采样
    cnt = np.maximum(1, np.round(A / sample_area).astype(np.int64))
    scale = 1.0
    if cnt.sum() > max_samples: scale = max_samples / cnt.sum(); cnt = np.maximum(1, np.round(cnt * scale).astype(np.int64))
    tri_id = np.repeat(np.arange(len(T)), cnt)
    rng = np.random.default_rng(20261226)
    n_s = len(tri_id)
    r1 = np.sqrt(rng.random(n_s)); r2 = rng.random(n_s)
    a = T[tri_id, 0]; b = T[tri_id, 1]; c = T[tri_id, 2]
    P = a + (b - a) * (r1 * (1 - r2))[:, None] + (c - a) * (r1 * r2)[:, None]
    Ns = N[tri_id]
    return P, Ns

def voxelize(P, Ns, cell=CELL):
    P = np.asarray(P, np.float32); Ns = np.asarray(Ns, np.float32)
    mn = P.min(0) - cell; mx = P.max(0) + cell
    origin = mn
    dims = np.ceil((mx - mn) / cell).astype(int) + 1
    ij = np.floor((P - origin) / cell).astype(np.int64)
    np.clip(ij, 0, dims - 1, out=ij)
    occ = np.zeros(tuple(dims), dtype=bool)
    flat = (ij[:, 0] * dims[1] + ij[:, 1]) * dims[2] + ij[:, 2]
    occ.reshape(-1)[flat] = True
    # 地面: 上表面 (nz>0.75) 的最高 z 与所有层的集合
    floor_mask = Ns[:, 2] > 0.75
    return occ, ij, origin, dims, floor_mask, P, Ns

def levels_per_cell(ij, Pz, floor_mask, dims, gap=140.0):
    """每个 (ix,iy) 的上表面 z 聚类成楼层"""
    fi = ij[floor_mask]; fz = Pz[floor_mask]
    key = (fi[:, 0] * dims[1] + fi[:, 1])
    order = np.lexsort((fz, key))
    key = key[order]; fz = fz[order]
    out = {}
    if len(key) == 0: return out
    brk = np.r_[True, (key[1:] != key[:-1]) | (np.diff(fz) > gap)]
    seg = np.cumsum(brk) - 1
    seg_key = key[brk]; seg_id = seg
    sums = np.bincount(seg, weights=fz); cnts = np.bincount(seg)
    means = sums / cnts
    for i in range(len(means)):
        k = int(seg_key[i]); out.setdefault(k, []).append(float(means[i]))
    return out

def distinct(seq, tol):
    out = []
    for v in sorted(seq):
        if out and abs(v - out[-1]) < tol: out[-1] = (out[-1] + v) / 2
        else: out.append(v)
    return out

def probe_grid(bsp, step=140.0):
    P, Ns = build_samples(bsp)
    occ, ij, origin, dims, fmask, P, Ns = voxelize(P, Ns)
    lv = levels_per_cell(ij, P[:, 2], fmask, dims)
    xs = np.arange(origin[0], origin[0] + dims[0] * CELL, step)
    ys = np.arange(origin[1], origin[1] + dims[1] * CELL, step)
    def occ_at(x, y, z):
        i = int((x - origin[0]) // CELL); j = int((y - origin[1]) // CELL); k = int((z - origin[2]) // CELL)
        if i < 0 or j < 0 or k < 0 or i >= dims[0] or j >= dims[1] or k >= dims[2]: return False
        return bool(occ[i, j, k])
    dirs = [(1,0), (0,1), (-1,0), (0,-1), (0.7071,0.7071), (-0.7071,0.7071), (-0.7071,-0.7071), (0.7071,-0.7071)]
    nodes = []
    for x in xs:
        i = int((x - origin[0]) // CELL)
        for y in ys:
            j = int((y - origin[1]) // CELL)
            key = i * dims[1] + j
            zs = lv.get(key)
            if not zs: continue
            for gpz in distinct(zs, 60.0):
                gp = (x, y, gpz)
                # roof: 向上找最近占用体素
                roof = -1.0
                k0 = int((gpz + 30 - origin[2]) // CELL)
                for k in range(max(k0,0) + 1, min(dims[2], k0 + int(700 / CELL) + 1)):
                    if occ[i, j, k]:
                        roof = (k * CELL + origin[2]) - gpz
                        break
                # 眼高撞墙
                wmask = 0
                for d, (dx, dy) in enumerate(dirs):
                    L = 1.0 if (dx == 0 or dy == 0) else 1.4142
                    for k in range(1, int(110.0 / (CELL * L)) + 1):
                        if occ_at(x + dx * CELL * k, y + dy * CELL * k, gpz + 58):
                            wmask |= (1 << d); break
                wh = bin(wmask).count("1")
                # 泰坦净空
                tit = 1
                for zz in (120, 260):
                    for (dx, dy) in dirs:
                        L = 1.0 if (dx == 0 or dy == 0) else 1.4142
                        for k in range(1, int(115.0 / (CELL * L)) + 1):
                            if occ_at(x + dx * CELL * k, y + dy * CELL * k, gpz + zz):
                                tit = 0; break
                for kz in range(1, int(300 / CELL) + 1):
                    if occ_at(x, y, gpz + 20 + kz * CELL): tit = 0; break
                titd = 999.0
                for r in (115.0, 160.0, 240.0, 320.0):
                    hit = False
                    for (dx, dy) in dirs:
                        L = 1.0 if (dx == 0 or dy == 0) else 1.4142
                        n_k = int(r / (CELL * L)) + 1
                        for k in range(1, n_k + 1):
                            if occ_at(x + dx * CELL * k, y + dy * CELL * k, gpz + 120):
                                hit = True; break
                        if hit: break
                    if hit: titd = r; break
                flat = 0
                for (dx, dy) in dirs[:4]:
                    if not occ_at(x + dx * CELL, y + dy * CELL, gpz + 34): flat += 1
                nodes.append((x, y, gpz, roof, wh, wmask, tit, titd, flat))
    return nodes

def entities(bsp, limit=400):
    out = []
    for e in bsp.ENTITIES[:limit]:
        if "classname" in e and "origin" in e:
            try: x, y, z = [float(t) for t in e["origin"].split()]
            except Exception: continue
            out.append((e["classname"], x, y, z))
    return out

if __name__ == "__main__":
    path = sys.argv[1]; out = sys.argv[2] if len(sys.argv) > 2 else None
    step = float(sys.argv[3]) if len(sys.argv) > 3 else 140.0
    import os; path = os.path.abspath(path); bsp = bsp_tool.load_bsp(path)
    mapname = path.split("/")[-1].rsplit(".", 1)[0]
    nodes = probe_grid(bsp, step)
    ents = entities(bsp)
    lines = []
    cx = np.mean([n[0] for n in nodes]) if nodes else 0; cy = np.mean([n[1] for n in nodes]) if nodes else 0
    lines.append(f"MP2_BEGIN map={mapname} cx={cx:.1f} cy={cy:.1f} cz=0 r=0 s={step:.0f} t=STATIC")
    for n in nodes:
        lines.append("MP2_G " + ",".join(f"{v:.3f}" if isinstance(v, float) else str(v) for v in n))
    for cn, x, y, z in ents:
        lines.append(f"MP2_ENT {cn},{x},{y},{z}")
    lines.append(f"MP2_END count={len(nodes)} walls=0 ents={len(ents)} t=STATIC")
    text = "\n".join(lines) + "\n"
    if out:
        open(out, "w").write(text)
    indoor = [n for n in nodes if 0 < n[3] < 320]
    tit = [n for n in nodes if n[6] == 1]
    print(f"{mapname}: nodes={len(nodes)} indoor={len(indoor)} titan_ok={len(tit)} ents={len(ents)}"
          + (f" -> {out}" if out else ""))
