#!/usr/bin/env python3
"""Titanfall 2 VPK 目录解析/提取（零依赖，2026-12-26 实测）
树: ext -> path -> name -> head[crc u32, preload u16, arch u16]
    -> 块 <HIQQQ>(30B: flags=0x0101, pad, x, data_off, data_len) + u16 sep
        sep==0xffff: 条目结束; 否则 sep 为下一块的归档号(如 0 或 4)
"""
import struct, sys, collections

SIG = 0x55aa1234

def parse(path):
    d = open(path, "rb").read()
    sig, ver, tree_size, unk = struct.unpack_from("<IIII", d, 0)
    assert sig == SIG
    t = d[16:16 + tree_size]
    i = 0
    def cs():
        nonlocal i
        j = t.index(b"\0", i); s = t[i:j].decode("utf8", "replace"); i = j + 1
        return s
    ents = []
    while i < len(t):
        ext = cs()
        if ext == "": break
        while True:
            pp = cs()
            if pp == "": break
            while True:
                nm = cs()
                if nm == "": break
                crc, pre, arch = struct.unpack_from("<IHH", t, i); i += 8
                blocks = []
                while True:
                    f0, f1, x, off, ln = struct.unpack_from("<HIQQQ", t, i); i += 30
                    blocks.append((arch, x, off, ln))
                    sep = struct.unpack_from("<H", t, i)[0]; i += 2
                    if sep == 0xffff: break
                    arch = sep
                    assert len(blocks) < 4096, nm
                full = (pp + "/" + nm if pp else nm) + "." + ext
                ents.append((full, crc, pre, blocks))
    assert i == len(t), (i, len(t))
    return d, ents, (ver, tree_size, unk)

def extract(dirvpk, ents, pat):
    hit = [e for e in ents if e[0] == pat] or [e for e in ents if e[0].endswith(pat)]
    assert hit, "not found: " + pat
    name, crc, pre, blocks = hit[0]
    base = dirvpk.replace("_dir.vpk", "_").replace("englishclient_", "client_")
    out = bytearray(); fhs = {}
    for (arch, x, off, ln) in blocks:
        if arch not in fhs: fhs[arch] = open(base + "%03d.vpk" % arch, "rb")
        f = fhs[arch]; f.seek(off); chunk = f.read(ln); assert len(chunk) == ln, (len(chunk), ln)
        out += chunk
    return hit[0], bytes(out)

if __name__ == "__main__":
    cmd, dirvpk = sys.argv[1], sys.argv[2]
    d, ents, meta = parse(dirvpk)
    print(f"# entries={len(ents)} blocks_dist={dict(collections.Counter(len(e[3]) for e in ents))} "
          f"arches={sorted({b[0] for e in ents for b in e[3]})}", file=sys.stderr)
    if cmd == "list":
        pat = sys.argv[3] if len(sys.argv) > 3 else ""
        for name, crc, pre, blocks in ents:
            if pat in name:
                print(f"{name}  nblk={len(blocks)} arches={sorted({b[0] for b in blocks})} size={sum(b[3] for b in blocks)} x0={blocks[0][1]} off0={blocks[0][2]}")
    elif cmd == "extract":
        e, data = extract(dirvpk, ents, sys.argv[3])
        open(sys.argv[4], "wb").write(data)
        print(f"extracted {e[0]} -> {sys.argv[4]} ({len(data)} bytes) nblk={len(e[3])}")
