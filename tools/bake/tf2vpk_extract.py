#!/usr/bin/env python3
"""Titanfall2 VPK 提取（LZHAM 解压）—— 2026-12-26 实测
用法: tf2vpk_extract.py <englishclient_xxx_dir.vpk> <entry子串> <输出文件>
"""
import struct, sys, ctypes, os, collections

SIG = 0x55aa1234
LZ = ctypes.CDLL(os.environ.get("TF2LZHAM_SO", "libtf2lzham.so"))  # 见 README: 需自备 libtf2lzham.so (pg9182 tf2vpk 的 LZHAM 解码库)
LZ.tf2lzham_decompress.restype = ctypes.c_uint32
LZ.tf2lzham_decompress.argtypes = [ctypes.c_char_p, ctypes.POINTER(ctypes.c_size_t),
                                   ctypes.c_char_p, ctypes.c_size_t,
                                   ctypes.POINTER(ctypes.c_uint32), ctypes.POINTER(ctypes.c_uint32)]
_lz_err = LZ.tf2lzham_decompress_strerror

def parse(path):
    d = open(path, "rb").read()
    sig, ver, tree_size, unk = struct.unpack_from("<IIII", d, 0)
    assert sig == SIG, hex(sig)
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
                    lf, tf_, off, csz, usz = struct.unpack_from("<IHQQQ", t, i); i += 30
                    blocks.append((arch, off, csz, usz))
                    sep = struct.unpack_from("<H", t, i)[0]; i += 2
                    if sep == 0xffff: break
                    arch = sep
                ents.append(((pp + "/" + nm if pp else nm) + "." + ext, crc, pre, blocks))
    assert i == len(t), (i, len(t))
    return d, ents, ver

def lzham_decompress(src, usz):
    dst = ctypes.create_string_buffer(usz)
    dl = ctypes.c_size_t(usz); a = ctypes.c_uint32(); c = ctypes.c_uint32()
    st = LZ.tf2lzham_decompress(dst, ctypes.byref(dl), src, len(src), ctypes.byref(a), ctypes.byref(c))
    if st != 3 or dl.value != usz:
        raise RuntimeError("lzham fail st=%d (%s) out=%d/%d" % (st, _lz_err(st).decode(), dl.value, usz))
    return dst.raw[:usz]

def extract(dirvpk, ents, pat, out_path):
    hits = [e for e in ents if e[0] == pat] or [e for e in ents if e[0].endswith("/" + pat)] or [e for e in ents if pat in e[0]]
    assert hits, "not found: " + pat
    name, crc, pre, blocks = hits[0]
    base = dirvpk.replace("_dir.vpk", "_").replace("englishclient_", "client_")
    fh = {}; out = bytearray(); ncomp = 0
    for (arch, off, csz, usz) in blocks:
        if arch not in fh: fh[arch] = open(base + "%03d.vpk" % arch, "rb")
        f = fh[arch]; f.seek(off); raw = f.read(csz); assert len(raw) == csz
        if csz != usz:
            raw = lzham_decompress(raw, usz); ncomp += 1
        out += raw
    open(out_path, "wb").write(bytes(out))
    return name, len(out), len(blocks), ncomp, pre

if __name__ == "__main__":
    dirvpk, pat, outp = sys.argv[1], sys.argv[2], sys.argv[3]
    d, ents, ver = parse(dirvpk)
    print("ver=0x%08x entries=%d preload>0=%d" % (ver, len(ents), sum(1 for e in ents if e[2])), file=sys.stderr)
    name, sz, nb, nc, pre = extract(dirvpk, ents, pat, outp)
    print(f"OK {name} -> {outp} size={sz} blocks={nb} compressed={nc} preload={pre}")
