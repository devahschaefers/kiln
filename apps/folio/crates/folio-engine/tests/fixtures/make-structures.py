#!/usr/bin/env python3
"""Writes tests/fixtures/structures/: one small document in every way a PDF can be laid out and
protected, for tests/structure.rs and script/check-password. Needs qpdf (the files are committed,
so the tests don't).

  make-structures.py <folder>

  <cipher>-<layout>.pdf
    cipher  clear; rc4-40, rc4-128, aes-128, aes-256 (user password "reader", owner's "owner");
            aes-128-open, aes-256-open (the same, but the metadata says it isn't encrypted)
    layout  table (a cross-reference table), packed (object streams and a cross-reference
            stream), web (linearized), webpacked (both)
  clear-hybrid.pdf    a table for old readers, with a stream beside it (/XRefStm), as Word
                      writes them
  clear-reused.pdf    two revisions: page 2 and its metadata have generation 1 numbers

Three pages. The document and page 2 have XMP metadata, which says "Secret title"; page 1 has
another app's highlight (with a popup) and note.
"""
import os, struct, subprocess, sys, zlib

XMP = b"""<?xpacket begin="\xef\xbb\xbf" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Secret title %s</dc:title></rdf:Description>
</rdf:RDF></x:xmpmeta>
<?xpacket end="w"?>"""


def stream(d, data):
    return b"<< " + d + b" /Length %d >>\nstream\n" % len(data) + data + b"\nendstream"


def objects():
    """1 catalog, 2 pages, 3-5 a page each, 6-8 their contents, 9 font, 10 info, 11 and 12 metadata,
    13 highlight, 14 its popup, 15 note"""
    page = lambda i, more=b"": b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 9 0 R >> >> /Contents %d 0 R%s >>" % (5 + i, more)
    text = lambda i: b"BT /F1 28 Tf 72 670 Td (Structure page %d) Tj 0 -40 Td (Set in Helvetica.) Tj ET" % i
    return {
        1: b"<< /Type /Catalog /Pages 2 0 R /Metadata 11 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>",
        3: page(1, b" /Annots [13 0 R 14 0 R 15 0 R]"),
        4: page(2, b" /Metadata 12 0 R"),
        5: page(3),
        6: stream(b"", text(1)),
        7: stream(b"", text(2)),
        8: stream(b"", text(3)),
        9: b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        10: b"<< /Title (Secret title in the Info) >>",
        11: stream(b"/Type /Metadata /Subtype /XML", XMP % b"of the document"),
        12: stream(b"/Type /Metadata /Subtype /XML", XMP % b"of page 2"),
        13: b"<< /Type /Annot /Subtype /Highlight /Rect [50 700 250 720] /QuadPoints [50 720 250 720 50 700 250 700] /C [0 0.8 0] /Contents (Their words) /Popup 14 0 R >>",
        14: b"<< /Type /Annot /Subtype /Popup /Rect [300 600 500 700] /Parent 13 0 R >>",
        15: b"<< /Type /Annot /Subtype /Text /Rect [400 740 420 760] /Contents (Their note) /C [1 0.85 0] >>",
    }


def body(out, objs, gens={}):
    at = {}
    for n, o in sorted(objs.items()):
        at[n] = len(out)
        out += b"%d %d obj\n" % (n, gens.get(n, 0)) + o + b"\nendobj\n"
    return at


ID = b"/ID [<0123456789abcdef0123456789abcdef> <0123456789abcdef0123456789abcdef>]"


def table(out, rows, extra):
    """rows: {number: (offset, generation, b"n" or b"f")}"""
    xref = len(out)
    out += b"xref\n"
    nums = sorted(rows)
    while nums:
        run = [nums.pop(0)]
        while nums and nums[0] == run[-1] + 1:
            run.append(nums.pop(0))
        out += b"%d %d\n" % (run[0], len(run)) + b"".join(b"%010d %05d %s \n" % rows[n] for n in run)
    out += b"trailer\n<< /Root 1 0 R /Info 10 0 R " + ID + b" " + extra + b" >>\nstartxref\n%d\n%%%%EOF\n" % xref
    return xref


HEAD = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n"
FREE = (0, 65535, b"f")


def plain():
    out = bytearray(HEAD)
    objs = objects()
    at = body(out, objs)
    table(out, {0: FREE, **{n: (o, 0, b"n") for n, o in at.items()}}, b"/Size %d" % (len(objs) + 1))
    return bytes(out)


def hybrid():
    """As Word writes them: the highlight, popup and note are in an object stream; old readers see
    a table that calls them free, new ones the stream an empty second table points at"""
    out = bytearray(HEAD)
    objs = objects()
    packed = {n: objs.pop(n) for n in (13, 14, 15)}
    at = body(out, objs)
    head, data = b"", b""
    for n, o in packed.items():
        head += b"%d %d " % (n, len(data))
        data += o + b"\n"
    at[16] = len(out)
    out += b"16 0 obj\n" + stream(b"/Type /ObjStm /N 3 /First %d" % len(head), head + data) + b"\nendobj\n"
    beside = len(out)
    rows = b"".join(struct.pack(">BIH", 2, 16, i) for i in range(3)) + struct.pack(">BIH", 1, at[16], 0) + struct.pack(">BIH", 1, beside, 0)
    out += b"17 0 obj\n" + stream(b"/Type /XRef /Size 18 /W [1 4 2] /Index [13 5] /Filter /FlateDecode /Root 1 0 R", zlib.compress(rows)) + b"\nendobj\n"
    rows = {0: FREE, **{n: (o, 0, b"n") for n, o in at.items() if n != 16}, **{n: FREE for n in (13, 14, 15, 16, 17)}}
    first = table(out, rows, b"/Size 18")
    second = len(out)
    out += b"xref\n0 0\ntrailer\n<< /Root 1 0 R /Info 10 0 R " + ID + b" /Size 18 /Prev %d /XRefStm %d >>\nstartxref\n%d\n%%%%EOF\n" % (first, beside, second)
    return bytes(out)


def reused():
    """The first revision's page 2 and its metadata were deleted, and their numbers used again"""
    out = bytearray(HEAD)
    objs = objects()
    at = body(out, {**objs, 4: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] >>", 12: b"(gone)"})
    first = table(out, {0: FREE, **{n: (o, 0, b"n") for n, o in at.items()}}, b"/Size 16")
    new = {2: objs[2].replace(b"4 0 R", b"4 1 R"), 4: objs[4].replace(b"12 0 R", b"12 1 R"), 12: objs[12]}
    at = body(out, new, {4: 1, 12: 1})
    table(out, {n: (o, 0 if n == 2 else 1, b"n") for n, o in at.items()}, b"/Size 16 /Prev %d" % first)
    return bytes(out)


CIPHERS = {
    "clear": None,
    "rc4-40": ["40"],
    "rc4-128": ["128", "--use-aes=n"],
    "aes-128": ["128", "--use-aes=y"],
    "aes-256": ["256"],
    "aes-128-open": ["128", "--use-aes=y", "--cleartext-metadata"],
    "aes-256-open": ["256", "--cleartext-metadata"],
}
LAYOUTS = {
    "table": ["--object-streams=disable"],
    "packed": ["--object-streams=generate"],
    "web": ["--object-streams=disable", "--linearize"],
    "webpacked": ["--object-streams=generate", "--linearize"],
}


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    folder = sys.argv[1]
    os.makedirs(folder, exist_ok=True)
    at = lambda name: os.path.join(folder, name + ".pdf")
    for name, make in (("clear-hybrid", hybrid), ("clear-reused", reused), ("source", plain)):
        with open(at(name), "wb") as f:
            f.write(make())
        subprocess.run(["qpdf", "--check", at(name)], check=True, stdout=subprocess.DEVNULL)
    for cipher, how in CIPHERS.items():
        for layout, args in LAYOUTS.items():
            lock = ["--allow-weak-crypto", "--static-aes-iv", "--encrypt", "reader", "owner", *how, "--"] if how else []
            subprocess.run(["qpdf", "--static-id", *args, *lock, at("source"), at(f"{cipher}-{layout}")], check=True)
    os.remove(at("source"))


main()
