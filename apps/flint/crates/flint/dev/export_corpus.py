#!/usr/bin/env python3
"""Export the HTML bodies of a Flint mailbox as a private render-test corpus.

    python3 crates/flint/dev/export_corpus.py <mail.db> <out-dir> [--sample-per-sender N]

Writes, under <out-dir>:
  html/<id>.html    one file per message body (drafts skipped)
  manifest.jsonl    id, date, sender, subject, folder, size, template hash, in_sample
  sample.txt        ids of a deduplicated subset: one per (sender, template), at most N
                    per sender, newest first

Ids are a hash of the account and Gmail id, so they stay stable across exports and
re-running only adds new mail. Recipients, plain-text bodies and account details are not
exported. The output is real mail: keep it out of every git repository.

Needs Python 3.14+ (compression.zstd). Opens the database read-only.
"""

import argparse
import hashlib
import json
import re
import sqlite3
import sys
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path

from compression import zstd

TAG = re.compile(rb"<\s*([a-zA-Z][a-zA-Z0-9]*)")


def decode(blob, codec):
    if blob is None:
        return None
    if codec == "none":
        return blob.encode() if isinstance(blob, str) else blob
    if codec == "zstd":
        return zstd.decompress(blob)
    raise ValueError(f"unsupported body codec {codec!r}")


def template_hash(html: bytes) -> str:
    """The sequence of tag names, which is what a template keeps from one send to the next"""
    tags = b" ".join(m.group(1).lower() for m in TAG.finditer(html[:400_000]))
    return hashlib.sha256(tags).hexdigest()[:12]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("db")
    ap.add_argument("out")
    ap.add_argument("--sample-per-sender", type=int, default=3)
    args = ap.parse_args()

    out = Path(args.out)
    (out / "html").mkdir(parents=True, exist_ok=True)
    db = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True)
    # v6 keeps bodies in their own table; older stores have them inline
    split = db.execute("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'bodies'").fetchone()
    source = "messages JOIN bodies ON bodies.message_id = messages.id" if split else "messages"
    rows = db.execute(
        f"""SELECT account_id, COALESCE(gmail_id, message_id_hdr, CAST(id AS TEXT)), date,
                  from_name, from_addr, subject, folder, body_html, body_codec
           FROM {source}
           WHERE body_html IS NOT NULL AND folder != 'drafts' AND state != 'draft'
           ORDER BY date DESC"""
    )

    manifest = []
    seen_templates = set()
    per_sender = defaultdict(int)
    written = 0
    for account, mid, date, from_name, from_addr, subject, folder, body, codec in rows:
        html = decode(body, codec)
        if not html:
            continue
        mid_hash = hashlib.sha256(f"{account}:{mid}".encode()).hexdigest()[:16]
        path = out / "html" / f"{mid_hash}.html"
        if not path.exists():
            path.write_bytes(html)
            written += 1
        sender = (from_addr or "").lower()
        tpl = template_hash(html)
        in_sample = (sender, tpl) not in seen_templates and per_sender[sender] < args.sample_per_sender
        if in_sample:
            seen_templates.add((sender, tpl))
            per_sender[sender] += 1
        manifest.append(
            {
                "id": mid_hash,
                "date": datetime.fromtimestamp(date / 1000, timezone.utc).strftime("%Y-%m-%d"),
                "from": sender,
                "from_name": from_name,
                "subject": subject,
                "folder": folder,
                "bytes": len(html),
                "template": tpl,
                "in_sample": in_sample,
            }
        )

    with open(out / "manifest.jsonl", "w") as f:
        for m in manifest:
            f.write(json.dumps(m, ensure_ascii=False) + "\n")
    sample = [m["id"] for m in manifest if m["in_sample"]]
    (out / "sample.txt").write_text("\n".join(sample) + "\n")
    total = sum(m["bytes"] for m in manifest)
    print(
        f"{len(manifest)} bodies ({total / 1e6:.0f} MB, {written} new), "
        f"{len(sample)} in the sample, {len(per_sender)} senders",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
