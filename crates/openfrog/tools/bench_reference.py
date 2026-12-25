#!/usr/bin/env python3
"""Benchmark the reference OptimFROG decoder library on the same OFR files.

Usage:
  python3 tools/bench_reference.py [--dir PATH] [--prefix STR] [--iters N]
                                   [--warmup N] [--lib PATH] [--csv]

The script is optional tooling for comparison only; the openfrog crate itself
does not link against or require the reference library.
"""

import argparse
import ctypes
import os
import statistics
import struct
import sys
import time


SAMPLE_BITS = [8, 8, 16, 16, 24, 24, 32, 32, 32, 32, 32]


def parse_header(path):
    data = open(path, "rb").read(32)
    if len(data) < 20 or data[:3] != b"OFR":
        raise ValueError("not an OFR/OFRX file")
    total = int.from_bytes(data[8:14], "little")
    sample_type = data[14]
    channels = data[15] + 1
    if sample_type >= len(SAMPLE_BITS):
        raise ValueError("unsupported sample_type")
    frame = (SAMPLE_BITS[sample_type] // 8) * channels
    return total, channels, frame


class Info(ctypes.Structure):
    _fields_ = [
        ("channels", ctypes.c_uint32),
        ("samplerate", ctypes.c_uint32),
        ("bitspersample", ctypes.c_uint32),
        ("bitrate", ctypes.c_uint32),
        ("version", ctypes.c_uint32),
        ("method", ctypes.c_char_p),
        ("speedup", ctypes.c_char_p),
        ("no_points", ctypes.c_int64),
        ("original_size", ctypes.c_int64),
        ("compressed_size", ctypes.c_int64),
        ("length_ms", ctypes.c_int64),
        ("sample_type", ctypes.c_char_p),
        ("channel_config", ctypes.c_char_p),
    ]


def load_lib(path):
    lib = ctypes.CDLL(path)
    lib.OptimFROG_getVersion.restype = ctypes.c_long
    lib.OptimFROG_createInstance.restype = ctypes.c_void_p
    lib.OptimFROG_destroyInstance.argtypes = [ctypes.c_void_p]
    lib.OptimFROG_open.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
    lib.OptimFROG_open.restype = ctypes.c_uint8
    lib.OptimFROG_getInfo.argtypes = [ctypes.c_void_p, ctypes.POINTER(Info)]
    lib.OptimFROG_getInfo.restype = ctypes.c_long
    lib.OptimFROG_read.argtypes = [
        ctypes.c_void_p,
        ctypes.c_void_p,
        ctypes.c_uint32,
        ctypes.c_int,
    ]
    lib.OptimFROG_read.restype = ctypes.c_int32
    return lib


def timed_iter_clean(lib, path):
    total_samples, channels, frame = parse_header(path)
    points = total_samples // channels
    chunk_points = max(1, 65536 // max(1, frame))

    t0 = time.perf_counter_ns()
    inst = lib.OptimFROG_createInstance()
    if not inst:
        raise RuntimeError("createInstance failed")
    t1 = time.perf_counter_ns()
    ok = lib.OptimFROG_open(inst, path.encode(), 0)
    if ok != 1:
        lib.OptimFROG_destroyInstance(inst)
        raise RuntimeError("open failed")
    t2 = time.perf_counter_ns()
    buf = ctypes.create_string_buffer(chunk_points * frame + 4096)
    decoded_points = 0
    while decoded_points < points:
        want = min(chunk_points, points - decoded_points)
        got = lib.OptimFROG_read(inst, buf, want, 0)
        if got <= 0:
            lib.OptimFROG_destroyInstance(inst)
            raise RuntimeError(
                f"read failed after {decoded_points}/{points} points: {got}"
            )
        decoded_points += got
    t3 = time.perf_counter_ns()
    lib.OptimFROG_destroyInstance(inst)
    t4 = time.perf_counter_ns()

    open_ms = (t2 - t0) / 1e6
    decode_ms = (t3 - t2) / 1e6
    drop_ms = (t4 - t3) / 1e6
    total_ms = (t4 - t0) / 1e6
    return open_ms, decode_ms, drop_ms, total_ms, points * frame, points


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", default="/tmp/opencode/ofr_test")
    ap.add_argument("--prefix", default="m_")
    ap.add_argument("--iters", type=int, default=5)
    ap.add_argument("--warmup", type=int, default=1)
    ap.add_argument("--lib", default="./libOptimFROG.so.0")
    ap.add_argument("--csv", action="store_true")
    args = ap.parse_args()
    if args.iters < 1:
        ap.error("--iters must be >= 1")

    lib = load_lib(args.lib)
    files = sorted(
        os.path.join(args.dir, name)
        for name in os.listdir(args.dir)
        if name.endswith(".ofr") and name.startswith(args.prefix)
    )
    if not files:
        print("no .ofr files found", file=sys.stderr)
        return 1

    print(
        f"# reference libOptimFROG bench: lib={args.lib} version={lib.OptimFROG_getVersion()} "
        f"dir={args.dir} prefix={args.prefix!r} iters={args.iters} warmup={args.warmup}"
    )

    rows = []
    for path in files:
        name = os.path.basename(path)
        try:
            for _ in range(args.warmup):
                timed_iter_clean(lib, path)
            samples = []
            for _ in range(args.iters):
                samples.append(timed_iter_clean(lib, path))
        except Exception as e:
            print(f"{path}: {e}", file=sys.stderr)
            return 1
        open_ms = statistics.median(s[0] for s in samples)
        decode_ms = statistics.median(s[1] for s in samples)
        drop_ms = statistics.median(s[2] for s in samples)
        total_ms = statistics.median(s[3] for s in samples)
        pcm_bytes = samples[0][4]
        points = samples[0][5]
        dec_mbps = pcm_bytes / (decode_ms * 1000.0) if decode_ms > 0 else 0.0
        tot_mbps = pcm_bytes / (total_ms * 1000.0) if total_ms > 0 else 0.0
        rows.append(
            (name, points, pcm_bytes, open_ms, decode_ms, drop_ms, total_ms, dec_mbps, tot_mbps)
        )

    if args.csv:
        print(
            "file,frames,pcm_bytes,open_ms_median,decode_ms_median,drop_ms_median,"
            "total_ms_median,decode_MBps,total_MBps"
        )
        for r in rows:
            print(
                f"{r[0]},{r[1]},{r[2]},{r[3]:.3f},{r[4]:.3f},{r[5]:.3f},"
                f"{r[6]:.3f},{r[7]:.3f},{r[8]:.3f}"
            )
    else:
        print(
            f"{'file':<22} {'frames':>8} {'pcm_B':>9} {'open_ms':>9} "
            f"{'dec_ms':>9} {'drop_ms':>9} {'total_ms':>9} {'dec_MB/s':>9}"
        )
        for r in rows:
            print(
                f"{r[0]:<22} {r[1]:>8} {r[2]:>9} {r[3]:>9.3f} {r[4]:>9.3f} "
                f"{r[5]:>9.3f} {r[6]:>9.3f} {r[7]:>9.3f}"
            )
    return 0


if __name__ == "__main__":
    sys.exit(main())
