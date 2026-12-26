"""纯 Python LZ4 raw block 解码（Titanfall2 VPK 块实测）"""
def decompress(src, expected=None):
    out = bytearray(); i = 0; n = len(src)
    while i < n:
        tok = src[i]; i += 1
        lit = tok >> 4
        if lit == 15:
            while True:
                b = src[i]; i += 1; lit += b
                if b != 255: break
        out += src[i:i+lit]; i += lit
        if i >= n: break
        off = src[i] | (src[i+1] << 8); i += 2
        ml = (tok & 0xF) + 4
        if (tok & 0xF) == 15:
            while True:
                b = src[i]; i += 1; ml += b
                if b != 255: break
        if off == 0: raise ValueError("bad offset 0")
        start = len(out) - off
        if start < 0: raise ValueError("offset before output start")
        for k in range(ml):
            out.append(out[start + k])
        if expected is not None and len(out) > expected:
            raise ValueError("overshoot")
    return bytes(out), i
