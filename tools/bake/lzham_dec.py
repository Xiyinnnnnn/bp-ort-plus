"""ctypes 调用自编译 liblzham.so 解压 Titanfall2 VPK 压缩块"""
import ctypes, os

LIB = ctypes.CDLL("/tmp/liblzham.so")

class Params(ctypes.Structure):
    _fields_ = [
        ("m_struct_size", ctypes.c_uint32),
        ("m_dict_size_log2", ctypes.c_uint32),
        ("m_table_update_rate", ctypes.c_uint32),
        ("m_decompress_flags", ctypes.c_uint32),
        ("m_num_seed_bytes", ctypes.c_uint32),
        ("m_pSeed_bytes", ctypes.c_void_p),
        ("m_table_max_update_interval", ctypes.c_uint32),
        ("m_table_update_interval_slow_rate", ctypes.c_uint32),
    ]

LIB.lzham_decompress_memory.restype = ctypes.c_int
LIB.lzham_decompress_memory.argtypes = [
    ctypes.POINTER(Params), ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
    ctypes.c_void_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_uint32)]

def decompress(src, expected, dict_log2=20, table_update_rate=0, flags=0):
    p = Params()
    p.m_struct_size = ctypes.sizeof(Params)
    p.m_dict_size_log2 = dict_log2
    p.m_table_update_rate = table_update_rate
    p.m_decompress_flags = flags
    p.m_num_seed_bytes = 0
    p.m_pSeed_bytes = None
    p.m_table_max_update_interval = 0
    p.m_table_update_interval_slow_rate = 0
    dst = ctypes.create_string_buffer(expected)
    dst_len = ctypes.c_size_t(expected)
    src_buf = ctypes.create_string_buffer(src, len(src))
    adler = ctypes.c_uint32(0)
    st = LIB.lzham_decompress_memory(ctypes.byref(p), dst, ctypes.byref(dst_len),
                                     src_buf, len(src), ctypes.byref(adler))
    return st, dst_len.value, dst.raw[:dst_len.value]
