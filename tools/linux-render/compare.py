#!/usr/bin/env python3
"""Pixel-compare two PNGs, or two directories of same-named PNGs.

    compare.py <a.png> <b.png> [--diff out.png | --no-diff] [--mask x,y,w,h ...] [--tolerance N]
    compare.py <dir-a> <dir-b> [--diff-dir DIR | --no-diff] [--mask x,y,w,h ...] [--tolerance N]

Exit 0 when every pair is pixel-identical (outside the masks), 1 when any differs,
2 on usage errors or a missing/unreadable file. For each differing pair it prints
the number of differing pixels, the largest per-channel delta (0-255) and the
bounding box (x, y, w, h in image pixels), and writes a diff image: the first
image dimmed, with differing pixels in red. A size mismatch counts as a difference.

Masks (image pixels) blank out regions known to vary, e.g. a clock. --tolerance N
ignores pixels whose channels all differ by at most N (default 0: exact); the
counts and the max delta still report what was ignored when nothing else differs. Uses Pillow
when it's installed, otherwise a stdlib PNG decoder (8-bit, non-interlaced).
"""
import argparse
import os
import struct
import sys
import zlib

try:
    from PIL import Image, ImageChops
except ImportError:  # pragma: no cover - lemonstuff has Pillow
    Image = None


# --- stdlib PNG fallback ------------------------------------------------------

def _read_png(path):
    """(width, height, list of RGB row bytes)"""
    with open(path, "rb") as f:
        data = f.read()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    pos, idat, w = 8, [], None
    while pos < len(data):
        (n,) = struct.unpack(">I", data[pos:pos + 4])
        kind, body = data[pos + 4:pos + 8], data[pos + 8:pos + 8 + n]
        pos += 12 + n
        if kind == b"IHDR":
            w, h, depth, ctype, _, _, interlace = struct.unpack(">IIBBBBB", body)
            if depth != 8 or interlace or ctype not in (0, 2, 4, 6):
                raise ValueError(f"{path}: only 8-bit non-interlaced gray/RGB(A) PNGs are supported without Pillow")
        elif kind == b"IDAT":
            idat.append(body)
        elif kind == b"IEND":
            break
    chans = {0: 1, 2: 3, 4: 2, 6: 4}[ctype]
    raw = zlib.decompress(b"".join(idat))
    stride = w * chans
    rows, prev = [], bytearray(stride)
    for y in range(h):
        ft = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - chans] if i >= chans else 0
            b = prev[i]
            c = prev[i - chans] if i >= chans else 0
            if ft == 1:
                line[i] = (line[i] + a) & 255
            elif ft == 2:
                line[i] = (line[i] + b) & 255
            elif ft == 3:
                line[i] = (line[i] + ((a + b) >> 1)) & 255
            elif ft == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        prev = line
        if chans == 3:
            rows.append(bytes(line))
        else:  # to RGB
            out = bytearray(w * 3)
            for x in range(w):
                px = line[x * chans:(x + 1) * chans]
                rgb = (px[0],) * 3 if chans in (1, 2) else px[:3]
                out[x * 3:x * 3 + 3] = bytes(rgb)
            rows.append(bytes(out))
    return w, h, rows


def _write_png(path, w, h, rows):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body) & 0xFFFFFFFF)
    raw = b"".join(b"\x00" + r for r in rows)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))


def _masked(x, y, masks):
    return any(mx <= x < mx + mw and my <= y < my + mh for mx, my, mw, mh in masks)


def _compare_stdlib(a, b, diff_path, masks, tol=0):
    wa, ha, ra = _read_png(a)
    wb, hb, rb = _read_png(b)
    if (wa, ha) != (wb, hb):
        return {"size": f"{wa}x{ha} vs {wb}x{hb}"}
    count, maxd, box = 0, 0, None
    bad = {}
    for y in range(ha):
        if ra[y] == rb[y]:
            continue
        for x in range(wa):
            p, q = ra[y][x * 3:x * 3 + 3], rb[y][x * 3:x * 3 + 3]
            if p == q or _masked(x, y, masks):
                continue
            d = max(abs(i - j) for i, j in zip(p, q))
            if d <= tol:
                continue
            count += 1
            maxd = max(maxd, d)
            bad.setdefault(y, []).append(x)
            box = (x, y, x, y) if box is None else (min(box[0], x), min(box[1], y), max(box[2], x), max(box[3], y))
    if not count:
        return None
    if diff_path:
        out = []
        for y in range(ha):
            row = bytearray(v // 3 for v in ra[y])
            for x in bad.get(y, ()):
                row[x * 3:x * 3 + 3] = b"\xff\x00\x00"
            out.append(bytes(row))
        _write_png(diff_path, wa, ha, out)
    return {"pixels": count, "max_delta": maxd, "bbox": (box[0], box[1], box[2] - box[0] + 1, box[3] - box[1] + 1)}


# --- Pillow path -----------------------------------------------------------------

def _compare_pil(a, b, diff_path, masks, tol=0):
    ia, ib = Image.open(a).convert("RGB"), Image.open(b).convert("RGB")
    if ia.size != ib.size:
        return {"size": f"{ia.size[0]}x{ia.size[1]} vs {ib.size[0]}x{ib.size[1]}"}
    d = ImageChops.difference(ia, ib)
    for mx, my, mw, mh in masks:
        d.paste((0, 0, 0), (mx, my, mx + mw, my + mh))
    if d.getbbox() is None:
        return None
    r, g, bl = d.split()
    # a pixel differs when any channel differs by more than the tolerance
    worst = ImageChops.lighter(ImageChops.lighter(r, g), bl)
    maxd = worst.getextrema()[1]
    anydiff = worst.point(lambda v: 255 if v > tol else 0)
    box = anydiff.getbbox()
    if box is None:
        return None
    count = anydiff.histogram()[255]
    if diff_path:
        dim = ia.point(lambda v: v // 3)
        dim.paste((255, 0, 0), mask=anydiff)
        dim.save(diff_path)
    x0, y0, x1, y1 = box
    return {"pixels": count, "max_delta": maxd, "bbox": (x0, y0, x1 - x0, y1 - y0)}


def compare(a, b, diff_path=None, masks=(), tol=0):
    fn = _compare_pil if Image is not None else _compare_stdlib
    return fn(a, b, diff_path, list(masks), tol)


def report(name, res):
    if res is None:
        print(f"same     {name}")
    elif "size" in res:
        print(f"DIFFERS  {name}: size {res['size']}")
    else:
        x, y, w, h = res["bbox"]
        print(f"DIFFERS  {name}: {res['pixels']} px, max delta {res['max_delta']}, bbox {x},{y} {w}x{h}")


def parse_mask(s):
    try:
        v = tuple(int(p) for p in s.split(","))
        assert len(v) == 4
        return v
    except (ValueError, AssertionError):
        raise argparse.ArgumentTypeError(f"mask must be x,y,w,h, got {s!r}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("a")
    ap.add_argument("b")
    ap.add_argument("--diff", help="diff image for a single pair (default: <b>.diff.png)")
    ap.add_argument("--diff-dir", help="where diff images go for directories (default: <dir-b>/diff)")
    ap.add_argument("--no-diff", action="store_true", help="don't write diff images")
    ap.add_argument("--mask", type=parse_mask, action="append", default=[], help="x,y,w,h to ignore")
    ap.add_argument("--tolerance", type=int, default=0, help="ignore per-channel deltas up to N")
    args = ap.parse_args()

    if os.path.isdir(args.a) and os.path.isdir(args.b):
        names = sorted(set(n for n in os.listdir(args.a) if n.endswith(".png"))
                       | set(n for n in os.listdir(args.b) if n.endswith(".png")))
        diff_dir = args.diff_dir or os.path.join(args.b, "diff")
        bad = 0
        for n in names:
            pa, pb = os.path.join(args.a, n), os.path.join(args.b, n)
            if not (os.path.isfile(pa) and os.path.isfile(pb)):
                print(f"MISSING  {n}: only in {args.a if os.path.isfile(pa) else args.b}")
                bad += 1
                continue
            if not args.no_diff:
                os.makedirs(diff_dir, exist_ok=True)
            res = compare(pa, pb, None if args.no_diff else os.path.join(diff_dir, n), args.mask, args.tolerance)
            report(n, res)
            bad += res is not None
        print(f"{len(names) - bad}/{len(names)} identical")
        return 1 if bad else 0
    for p in (args.a, args.b):
        if not os.path.isfile(p):
            print(f"compare: no such file {p}", file=sys.stderr)
            return 2
    diff = None if args.no_diff else (args.diff or (os.path.splitext(args.b)[0] + ".diff.png"))
    res = compare(args.a, args.b, diff, args.mask, args.tolerance)
    report(os.path.basename(args.b), res)
    if diff and res is not None and "size" not in res:
        print(f"diff image: {diff}")
    return 0 if res is None else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError) as e:
        print(f"compare: {e}", file=sys.stderr)
        sys.exit(2)
