#!/usr/bin/env python3
"""Writes password-protected sample PDFs, for tests/protected.rs and script/check-password.
Nothing beyond Python's own library: the standard security handler (ISO 32000-2, 7.6.4) and
the AES it needs are written out below.

  make-protected.py <folder> [pages] [password]

  rc4-40, rc4-128, aes-128, aes-256       .pdf   open with "reader", or "owner" for everything
  rc4-40-owner, … aes-256-owner           .pdf   open without a password; "owner" lifts the
                                                 limits (notes are allowed, changes aren't)
  aes-256-unicode.pdf                            opens with "pässwörd ✓"
  aes-128-broken.pdf                             aes-128 with its cross-reference table gone
                                                 (a save has to write the whole file)
A [password] given stands in for "reader".
Every page holds text find can look for: "Protected page <n>" and, on the last, "walrus".
"""
import hashlib, os, struct, sys

PAD = bytes.fromhex("28BF4E5E4E758A4164004E56FFFA01082E2E00B6D0683E802F0CA9FE6453697A")
FILE_ID = bytes.fromhex("0123456789abcdef0123456789abcdef")
# Everything but changing the contents and assembling pages (bits 4 and 11 clear)
PERMS = -1 & ~0b11 & ~(1 << 3) & ~(1 << 10)


def rc4(key, data):
    s = list(range(256))
    j = 0
    for i in range(256):
        j = (j + s[i] + key[i % len(key)]) % 256
        s[i], s[j] = s[j], s[i]
    i = j = 0
    out = bytearray()
    for b in data:
        i = (i + 1) % 256
        j = (j + s[i]) % 256
        s[i], s[j] = s[j], s[i]
        out.append(b ^ s[(s[i] + s[j]) % 256])
    return bytes(out)


# --- AES, encryption only, with the usual tables ---------------------------------------------------
def _tables():
    exp, x = [], 1
    for _ in range(255):
        exp.append(x)
        x ^= (x << 1) ^ (0x11B if x & 0x80 else 0)
        x &= 0xFF
    log = {v: i for i, v in enumerate(exp)}
    sbox = []
    for v in range(256):
        inv = exp[(255 - log[v]) % 255] if v else 0
        r = 0x63
        for k in range(5):
            r ^= ((inv << k) | (inv >> (8 - k))) & 0xFF
        sbox.append(r)
    dbl = lambda b: ((b << 1) ^ (0x1B if b & 0x80 else 0)) & 0xFF
    t0 = [(dbl(s) << 24) | (s << 16) | (s << 8) | (dbl(s) ^ s) for s in sbox]
    ror = lambda w, n: ((w >> n) | (w << (32 - n))) & 0xFFFFFFFF
    return sbox, t0, [ror(w, 8) for w in t0], [ror(w, 16) for w in t0], [ror(w, 24) for w in t0]


S, T0, T1, T2, T3 = _tables()


def aes_key(key):
    n = len(key) // 4
    w = list(struct.unpack(f">{n}I", key))
    sub = lambda t: (S[t >> 24] << 24) | (S[t >> 16 & 255] << 16) | (S[t >> 8 & 255] << 8) | S[t & 255]
    rcon = 1
    for i in range(n, 4 * (n + 7)):
        t = w[-1]
        if i % n == 0:
            t = sub(((t << 8) | (t >> 24)) & 0xFFFFFFFF) ^ (rcon << 24)
            rcon = (rcon << 1) ^ (0x11B if rcon & 0x80 else 0)
        elif n > 6 and i % n == 4:
            t = sub(t)
        w.append(w[i - n] ^ t)
    return w


def aes_block(w, a, b, c, d):
    a, b, c, d = a ^ w[0], b ^ w[1], c ^ w[2], d ^ w[3]
    end = len(w) - 4
    for i in range(4, end, 4):
        a, b, c, d = (
            T0[a >> 24] ^ T1[b >> 16 & 255] ^ T2[c >> 8 & 255] ^ T3[d & 255] ^ w[i],
            T0[b >> 24] ^ T1[c >> 16 & 255] ^ T2[d >> 8 & 255] ^ T3[a & 255] ^ w[i + 1],
            T0[c >> 24] ^ T1[d >> 16 & 255] ^ T2[a >> 8 & 255] ^ T3[b & 255] ^ w[i + 2],
            T0[d >> 24] ^ T1[a >> 16 & 255] ^ T2[b >> 8 & 255] ^ T3[c & 255] ^ w[i + 3],
        )
    last = lambda p, q, r, s, k: ((S[p >> 24] << 24) | (S[q >> 16 & 255] << 16) | (S[r >> 8 & 255] << 8) | S[s & 255]) ^ k
    return last(a, b, c, d, w[end]), last(b, c, d, a, w[end + 1]), last(c, d, a, b, w[end + 2]), last(d, a, b, c, w[end + 3])


def aes_cbc(key, iv, data, pad=True):
    if pad:
        n = 16 - len(data) % 16
        data += bytes([n]) * n
    w, out = aes_key(key), []
    v = struct.unpack(">4I", iv)
    words = struct.unpack(f">{len(data) // 4}I", data)
    for i in range(0, len(words), 4):
        v = aes_block(w, v[0] ^ words[i], v[1] ^ words[i + 1], v[2] ^ words[i + 2], v[3] ^ words[i + 3])
        out.append(struct.pack(">4I", *v))
    return b"".join(out)


assert aes_cbc(bytes(range(16)), bytes(16), bytes.fromhex("00112233445566778899aabbccddeeff"), False).hex() == "69c4e0d86a7b0430d8cdb78070b4c55a"
assert aes_cbc(bytes(range(32)), bytes(16), bytes.fromhex("00112233445566778899aabbccddeeff"), False).hex() == "8ea2b7ca516745bfeafc49904b496089"


# --- the standard security handler -------------------------------------------------------------------
def pad(pw):
    return (pw + PAD)[:32]


def old_handler(kind, user, owner):
    """Revisions 2 to 4: (file key, O, U)"""
    n, rounds = (5, 0) if kind == "rc4-40" else (16, 50)
    k = hashlib.md5(pad(owner)).digest()
    for _ in range(rounds):
        k = hashlib.md5(k[:n]).digest()
    o = pad(user)
    for i in range(20 if rounds else 1):
        o = rc4(bytes(b ^ i for b in k[:n]), o)
    key = hashlib.md5(pad(user) + o + struct.pack("<i", PERMS) + FILE_ID).digest()
    for _ in range(rounds):
        key = hashlib.md5(key[:n]).digest()
    key = key[:n]
    if rounds:
        u = hashlib.md5(PAD + FILE_ID).digest()
        for i in range(20):
            u = rc4(bytes(b ^ i for b in key), u)
        u += bytes(16)
    else:
        u = rc4(key, PAD)
    return key, o, u


def hash_r6(pw, salt, udata=b""):
    k = hashlib.sha256(pw + salt + udata).digest()
    i = 0
    while True:
        e = aes_cbc(k[:16], k[16:32], (pw + k + udata) * 64, False)
        k = [hashlib.sha256, hashlib.sha384, hashlib.sha512][sum(e[:16]) % 3](e).digest()
        i += 1
        if i >= 64 and e[-1] <= i - 32:
            return k[:32]


def new_handler(user, owner):
    """Revision 6: (file key, the encryption dictionary's strings)"""
    key = hashlib.sha256(b"folio's sample key").digest()
    zero = bytes(16)
    u = hash_r6(user, b"uvalsalt") + b"uvalsalt" + b"ukeysalt"
    ue = aes_cbc(hash_r6(user, b"ukeysalt"), zero, key, False)
    o = hash_r6(owner, b"ovalsalt", u) + b"ovalsalt" + b"okeysalt"
    oe = aes_cbc(hash_r6(owner, b"okeysalt", u), zero, key, False)
    # (one block of CBC from a zero vector is ECB)
    perms = aes_cbc(key, zero, struct.pack("<i", PERMS) + b"\xff" * 4 + b"T" + b"adb" + b"folo", False)
    return key, o, u, oe, ue, perms


def write(path, kind, user, owner, pages, broken=False):
    aes = kind.startswith("aes")
    if kind == "aes-256":
        key, o, u, oe, ue, perms = new_handler(user, owner)
    else:
        key, o, u = old_handler(kind, user, owner)
    hx = lambda b: b"<" + b.hex().encode() + b">"

    def seal(num, data):
        if kind == "aes-256":
            k = key
        else:
            salt = b"sAlT" if aes else b""
            k = hashlib.md5(key + struct.pack("<I", num)[:3] + b"\0\0" + salt).digest()[: min(len(key) + 5, 16)]
        if not aes:
            return rc4(k, data)
        iv = hashlib.md5(b"iv" + struct.pack("<I", num) + data[:32]).digest()
        return iv + aes_cbc(k, iv, data)

    enc = b"/Filter /Standard /O " + hx(o) + b" /U " + hx(u) + b" /P %d" % PERMS
    if kind == "rc4-40":
        enc += b" /V 1 /R 2"
    elif kind == "rc4-128":
        enc += b" /V 2 /R 3 /Length 128"
    elif kind == "aes-128":
        enc += b" /V 4 /R 4 /Length 128 /CF << /StdCF << /CFM /AESV2 /AuthEvent /DocOpen /Length 16 >> >> /StmF /StdCF /StrF /StdCF"
    else:
        enc += b" /V 5 /R 6 /Length 256 /OE " + hx(oe) + b" /UE " + hx(ue) + b" /Perms " + hx(perms)
        enc += b" /CF << /StdCF << /CFM /AESV3 /AuthEvent /DocOpen /Length 32 >> >> /StmF /StdCF /StrF /StdCF"

    # 1 catalog, 2 pages, 3 font, 4 info, 5 encrypt, then a page and its contents each
    first = 6
    kids = b" ".join(b"%d 0 R" % (first + 2 * i) for i in range(pages))
    objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [" + kids + b"] /Count %d >>" % pages,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
        b"<< /Title " + hx(seal(4, b"Sealed sample (" + kind.encode() + b")")) + b" >>",
        b"<< " + enc + b" >>",
    ]
    for i in range(pages):
        num = first + 2 * i
        lines = [b"Protected page %d" % (i + 1), b"Sealed with %s." % kind.encode(), b"Only its reader should see this."]
        if i == pages - 1:
            lines.append(b"The walrus is on the last page.")
        text = b"0.16 0.42 0.62 rg 72 640 468 6 re f 0 g BT /F1 28 Tf 72 670 Td (" + lines[0] + b") Tj /F1 14 Tf "
        text += b"".join(b"0 -%d Td (" % (60 if k == 0 else 22) + s + b") Tj " for k, s in enumerate(lines[1:])) + b"ET"
        objs.append(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 3 0 R >> >> /Contents %d 0 R >>" % (num + 1))
        data = seal(num + 1, text)
        objs.append(b"<< /Length %d >>\nstream\n" % len(data) + data + b"\nendstream")

    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = []
    for i, ob in enumerate(objs):
        offsets.append(len(out))
        out += b"%d 0 obj\n" % (i + 1) + ob + b"\nendobj\n"
    xref = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objs) + 1)
    for off in offsets:
        out += b"%010d 00000 n \n" % off
    out += b"trailer\n<< /Size %d /Root 1 0 R /Info 4 0 R /Encrypt 5 0 R /ID [%s %s] >>\nstartxref\n%d\n%%%%EOF\n" % (
        len(objs) + 1, hx(FILE_ID), hx(FILE_ID), 9 if broken else xref)
    with open(path, "wb") as f:
        f.write(out)


def main():
    if len(sys.argv) not in (2, 3, 4):
        sys.exit(__doc__)
    folder, pages = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 3
    reader = sys.argv[3].encode() if len(sys.argv) > 3 else b"reader"
    os.makedirs(folder, exist_ok=True)
    at = lambda name: os.path.join(folder, name + ".pdf")
    for kind in ("rc4-40", "rc4-128", "aes-128", "aes-256"):
        write(at(kind), kind, reader, b"owner", pages)
        write(at(kind + "-owner"), kind, b"", b"owner", pages)
    write(at("aes-256-unicode"), "aes-256", "pässwörd ✓".encode(), b"owner", pages)
    write(at("aes-128-broken"), "aes-128", reader, b"owner", pages, broken=True)


main()
