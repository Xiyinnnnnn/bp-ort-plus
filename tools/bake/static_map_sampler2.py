#!/usr/bin/env python3
"""v47 高精度静态几何采样（矢量版）：.bsp → 地面/天花板/净空/台阶障碍 网格
用法: static_map_sampler2.py <map.bsp> <out.mp2.log> [step=60]
输出: 与 MP2 探针同格式 MP2_G (末尾追加 ,sky,knee 两列, 老解析器自动忽略) + MP2_ENT/MP2_END
"""
import sys, os, numpy as np, bsp_tool
from bsp_tool.branches.respawn import titanfall as TFC

CELL = 45.0

def build_samples(bsp, sample_area=70.0, max_samples=8_000_000):
    V = np.array([[v.x, v.y, v.z] for v in bsp.VERTICES], dtype=np.float32)
    idx = np.asarray(bsp.MESH_INDICES, dtype=np.int64)
    ms = bsp.MATERIAL_SORTS
    lumps = {}
    for nm in ("VERTEX_UNLIT", "VERTEX_UNLIT_TS", "VERTEX_LIT_FLAT", "VERTEX_LIT_BUMP", "VERTEX_BLINN_PHONG"):
        arr = getattr(bsp, nm, None)
        if arr: lumps[nm] = np.asarray([v.position_index for v in arr], np.int64)
    tri = []
    mod = bsp.MODELS[0]
    for mi in range(mod.first_mesh, mod.first_mesh + mod.num_meshes):
        m = bsp.MESHES[mi]
        if m.num_triangles == 0: continue
        lump = (m.flags & TFC.MeshFlags.MASK_VERTEX).name
        pi = lumps.get(lump)
        if pi is None: continue
        vi = ms[m.material_sort].vertex_offset + idx[m.first_mesh_index*3:(m.first_mesh_index+m.num_triangles)*3]
        p = V[pi[vi]].reshape(-1, 3, 3)
        a, b, c = p[:,0], p[:,1], p[:,2]
        n = np.cross(b - a, c - a)
        ln = np.linalg.norm(n, axis=1)
        ok = ln > 1e-6
        p, n, ln = p[ok], n[ok], ln[ok]
        tri.append((p, n / ln[:,None], 0.5 * ln))
    P3 = np.concatenate([t[0] for t in tri]); N3 = np.concatenate([t[1] for t in tri]); A3 = np.concatenate([t[2] for t in tri])
    keep = A3 < 4.0e6
    P3, N3, A3 = P3[keep], N3[keep], A3[keep]
    cnt = np.maximum(1, np.round(A3 / sample_area).astype(np.int64))
    if cnt.sum() > max_samples:
        cnt = np.maximum(1, np.round(cnt * (max_samples / cnt.sum())).astype(np.int64))
    tid = np.repeat(np.arange(len(P3)), cnt)
    rng = np.random.default_rng(20261226)
    n = len(tid)
    r1 = np.sqrt(rng.random(n)); r2 = rng.random(n)
    a, b, c = P3[tid,0], P3[tid,1], P3[tid,2]
    P = a + (b-a)*(r1*(1-r2))[:,None] + (c-a)*(r1*r2)[:,None]
    return P.astype(np.float32), N3[tid].astype(np.float32)

def sample(bsp, step=60.0):
    P, N = build_samples(bsp)
    mn = P.min(0) - CELL; mx = P.max(0) + CELL
    dims = (np.ceil((mx - mn) / CELL).astype(int) + 1)
    ij = np.floor((P - mn) / CELL).astype(np.int64)
    np.clip(ij, 0, dims-1, out=ij)
    occ = np.zeros(tuple(dims), dtype=bool)
    occ.reshape(-1)[(ij[:,0]*dims[1] + ij[:,1])*dims[2] + ij[:,2]] = True

    # ---- 楼层节点 (每个 cell 上表面聚类 gap=140) ----
    fm = N[:,2] > 0.75
    fi = ij[fm]; fz = P[fm,2]; fx = P[fm,0]; fy = P[fm,1]
    key = fi[:,0]*dims[1] + fi[:,1]
    o = np.lexsort((fz, key)); key=key[o]; fz=fz[o]; fx=fx[o]; fy=fy[o]; fi=fi[o]
    brk = np.r_[True, (key[1:]!=key[:-1]) | (np.diff(fz) > 140.0)]
    seg = np.cumsum(brk) - 1
    cnt = np.bincount(seg); keep = cnt >= 2
    sx = np.bincount(seg, weights=fx)/cnt; sy = np.bincount(seg, weights=fy)/cnt; sz = np.bincount(seg, weights=fz)/cnt
    seg_key = key[brk]  # 每段起始 key (长度 = 段数)
    sx, sy, sz, seg_key = sx[keep], sy[keep], sz[keep], seg_key[keep]
    ix = seg_key // dims[1]; iy = seg_key % dims[1]
    # 网格抽稀: 只保留落在 step 网格上的节点
    gx = np.floor((sx - mn[0]) / step).astype(np.int64)
    gy = np.floor((sy - mn[1]) / step).astype(np.int64)
    cellkey = gx * 100000 + gy
    # 同一步格同层去重
    o2 = np.lexsort((np.round(sz/60), cellkey))
    ck = cellkey[o2]; lv = np.round(sz[o2]/60)
    first = np.r_[True, (ck[1:]!=ck[:-1]) | (lv[1:]!=lv[:-1])]
    sel = o2[first]
    ix, iy, sx, sy, sz = ix[sel], iy[sel], sx[sel], sy[sel], sz[sel]
    ix = ix.astype(np.int32); iy = iy.astype(np.int32)
    kz = np.floor((sz - mn[2]) / CELL).astype(np.int32)
    n = len(sx)

    def look(di, dj, kk, m):
        i = np.clip(ix + di, 0, dims[0]-1); j = np.clip(iy + dj, 0, dims[1]-1)
        valid = (i==ix+di) & (j==iy+dj) & (kk>=0) & (kk<dims[2])
        v = occ[i, j, np.clip(kk,0,dims[2]-1)] & valid
        return v & m

    # roof: 向上 700u 最近占用带
    roof = np.full(n, -1.0, dtype=np.float32)
    todo = np.ones(n, dtype=bool)
    base_k = np.floor((sz + 30.0 - mn[2]) / CELL).astype(np.int32)
    for k in range(0, 16):
        kk = base_k + k
        hit = look(0, 0, kk, todo)
        if hit.any():
            roof[hit] = (kk[hit]*CELL + mn[2]) - sz[hit]
            todo &= ~hit
        if not todo.any(): break
    # wmask: 眼高 +58, 8 向 110u
    eye_k = np.floor((sz + 58.0 - mn[2]) / CELL).astype(np.int32)
    dirs = [(1,0),(0,1),(-1,0),(0,-1),(1,1),(-1,1),(-1,-1),(1,-1)]
    wmask = np.zeros(n, dtype=np.int32)
    for d,(dx,dy) in enumerate(dirs):
        L = 1.0 if dx==0 or dy==0 else 1.41421356
        km = max(1, int(110.0/(CELL*L)))
        for k in range(1, km+1):
            wmask |= (~wmask.astype(bool) & look(dx*k, dy*k, eye_k, np.ones(n,bool))).astype(np.int32) << d
    wh = np.zeros(n, dtype=np.int32)
    for d in range(8): wh += ((wmask >> d) & 1).astype(np.int32)
    # 泰坦净空: +120/+260 八向 115u + 竖直 300u
    mid_k = np.floor((sz + 120.0 - mn[2]) / CELL).astype(np.int32)
    hi_k  = np.floor((sz + 260.0 - mn[2]) / CELL).astype(np.int32)
    tit_bad = np.zeros(n, dtype=bool)
    for d,(dx,dy) in enumerate(dirs):
        L = 1.0 if dx==0 or dy==0 else 1.41421356
        km = max(1, int(115.0/(CELL*L)))
        for k in range(1, km+1):
            tit_bad |= look(dx*k, dy*k, mid_k, np.ones(n,bool))
            tit_bad |= look(dx*k, dy*k, hi_k, np.ones(n,bool))
    v0 = np.floor((sz + 20.0 - mn[2]) / CELL).astype(np.int32)
    for k in range(1, 8):
        tit_bad |= look(0, 0, v0 + k, np.ones(n,bool))
    tit = (~tit_bad).astype(np.int32)
    # titd: 115/160/240/320 首命中半径
    titd = np.full(n, 999.0, dtype=np.float32)
    for r in (115.0, 160.0, 240.0, 320.0):
        hit_r = np.zeros(n, dtype=bool)
        for d,(dx,dy) in enumerate(dirs):
            L = 1.0 if dx==0 or dy==0 else 1.41421356
            km = max(1, int(r/(CELL*L)))
            for k in range(1, km+1):
                hit_r |= look(dx*k, dy*k, mid_k, np.ones(n,bool))
        m = (titd == 999.0) & hit_r
        titd[m] = r
    # flat: 4 邻 +34 45u 通过数
    fk = np.floor((sz + 34.0 - mn[2]) / CELL).astype(np.int32)
    flat = np.zeros(n, dtype=np.int32)
    for d,(dx,dy) in enumerate(dirs[:4]):
        flat += (~look(dx, dy, fk, np.ones(n,bool))).astype(np.int32)
    # v47 新增: 膝高小障碍 (kz+1 带 4 邻 45u) / 露天 sky
    knee = np.zeros(n, dtype=np.int32)
    for d,(dx,dy) in enumerate(dirs[:4]):
        knee |= look(dx, dy, kz+1, np.ones(n,bool)).astype(np.int32) << d
    sky = (roof < 0).astype(np.int32)
    return dict(x=sx, y=sy, z=sz, roof=roof, wh=wh, wmask=wmask, tit=tit, titd=titd, flat=flat, sky=sky, knee=knee)

if __name__ == "__main__":
    path = os.path.abspath(sys.argv[1]); out = sys.argv[2]
    step = float(sys.argv[3]) if len(sys.argv) > 3 else 60.0
    bsp = bsp_tool.load_bsp(path)
    mapname = os.path.basename(path).rsplit(".",1)[0]
    r = sample(bsp, step)
    n = len(r["x"])
    lines = [f"MP2_BEGIN map={mapname} cx=0 cy=0 cz=0 r=0 s={step:.0f} t=STATIC2"]
    rows = zip(r["x"], r["y"], r["z"], r["roof"], r["wh"], r["wmask"], r["tit"], r["titd"], r["flat"], r["sky"], r["knee"])
    for x,y,z,roof,wh,wm,ti,td,fl,sk,kn in rows:
        lines.append(f"MP2_G {x:.1f},{y:.1f},{z:.1f},{roof:.1f},{wh},{wm},{ti},{td:.0f},{fl},{sk},{kn}")
    ents = []
    for e in bsp.ENTITIES[:400]:
        if "classname" in e and "origin" in e:
            try: ex,ey,ez = [float(t) for t in e["origin"].split()]
            except Exception: continue
            ents.append(f"MP2_ENT {e['classname']},{ex},{ey},{ez}")
    lines += ents
    lines.append(f"MP2_END count={n} walls=0 ents={len(ents)} t=STATIC2")
    open(out, "w").write("\n".join(lines)+"\n")
    print(f"{mapname}: nodes={n} indoor={int(((r['roof']>0)&(r['roof']<320)).sum())} titan_ok={int((r['tit']==1).sum())} sky={int(r['sky'].sum())} knee_cells={int((r['knee']!=0).sum())} -> {out}")
