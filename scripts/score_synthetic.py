#!/usr/bin/env python3
"""Score synthetic-benchmark runs per split: WER/CER, term recall, term format, RTF.

This is the scorer behind the numbers of docs/benchmark-v0.3.0-lexicon-biasing.md
(v0.3.1: moved into the repository so they are reproducible from it). It reads the
JSON-lines caches that scripts/benchmark_asr.py writes with --cache (one line per
sample: id, text, row{decode_ms, audio_s}); the older run_eval.py lines
(id, text, audio_s, decode_ms at top level) are read as well.

    python3 scripts/benchmark_asr.py benchmarks/fa_nursing_synthetic/manifest.toml \\
        --binary target/release/sones-cli --biasing on --cache on.jsonl --out on.json
    python3 scripts/score_synthetic.py benchmarks/fa_nursing_synthetic/manifest.toml off.jsonl on.jsonl

Splits: `dev` / `test` from the sample categories, `anti` for plain_* samples (no
lexicon term; biasing must not hurt them), `ALL` over everything. WER/CER here use a
light normalization (NFKC, Arabic → Persian letters, Persian digits → ASCII, ZWNJ =
space, punctuation dropped except inside numbers) against the sample `reference`, i.e.
the spoken form; the nursing-report set's end-to-end metrics against the typed
reference are in scripts/benchmark_asr.py (aggregate.end_to_end).
"""
from __future__ import annotations

import json
import re
import sys
import tomllib
import unicodedata
from pathlib import Path

PD = str.maketrans("۰۱۲۳۴۵۶۷۸۹٠١٢٣٤٥٦٧٨٩", "01234567890123456789")


def norm(t: str) -> str:
    t = unicodedata.normalize("NFKC", t).translate(PD)
    t = t.replace("ي", "ی").replace("ك", "ک").replace("\u200c", " ")
    t = re.sub(r"[\u064B-\u065F]", "", t)
    t = re.sub(r"[^\w\s./]", " ", t)
    t = re.sub(r"(?<!\d)[./]|[./](?!\d)", " ", t)
    return " ".join(t.lower().split())


def ed(a, b) -> int:
    d = list(range(len(b) + 1))
    for i in range(1, len(a) + 1):
        p, d[0] = d[0], i
        for j in range(1, len(b) + 1):
            p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (a[i - 1] != b[j - 1]))
    return d[len(b)]


def split_of(sample: dict) -> str:
    cats = sample.get("categories", [])
    if sample["id"].startswith("plain_"):
        return "anti"
    for c in ("dev", "test"):
        if c in cats:
            return c
    return "all"


def load(path: Path) -> list[dict]:
    rows = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        r = json.loads(line)
        row = r.get("row", {})
        rows.append({"id": r["id"], "text": r["text"],
                     "audio_s": r.get("audio_s", row.get("audio_s")),
                     "decode_ms": r.get("decode_ms", row.get("decode_ms"))})
    return rows


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    man = tomllib.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    samples = {s["id"]: s for s in man["sample"]}
    for path in sys.argv[2:]:
        agg: dict[str, dict] = {}
        for r in load(Path(path)):
            s = samples[r["id"]]
            for sp in (split_of(s), "ALL"):
                a = agg.setdefault(sp, dict(we=0, wn=0, ce=0, cn=0, tt=0, th=0, thl=0, au=0.0, de=0, n=0,
                                            tf=0, tfh=0))
                ref, hyp = norm(s["reference"]), norm(r["text"])
                a["we"] += ed(ref.split(), hyp.split())
                a["wn"] += len(ref.split())
                a["ce"] += ed(ref.replace(" ", ""), hyp.replace(" ", ""))
                a["cn"] += len(ref.replace(" ", ""))
                for t in s.get("medical_terms", []):
                    a["tt"] += 1
                    nt = norm(t)
                    a["th"] += f" {nt} " in f" {hyp} "
                    a["thl"] += nt.replace(" ", "") in hyp.replace(" ", "")
                for t in s.get("term_format", []):
                    a["tf"] += 1
                    a["tfh"] += t in r["text"]
                a["au"] += r["audio_s"] or 0
                a["de"] += r["decode_ms"] or 0
                a["n"] += 1
        print(f"== {path}")
        for sp, a in sorted(agg.items()):
            tr = (f"{a['th']}/{a['tt']} ({a['th'] / a['tt']:.1%}) loose {a['thl']}/{a['tt']}"
                  if a["tt"] else "-")
            tf = f"{a['tfh']}/{a['tf']}" if a["tf"] else "-"
            rtf = f"{a['de'] / 1000 / a['au']:.3f}" if a["au"] else "-"
            print(f"  {sp:5s} n={a['n']:3d} WER {a['we'] / a['wn']:.1%} ({a['we']}/{a['wn']})  "
                  f"CER {a['ce'] / a['cn']:.1%}  terms {tr}  term_format {tf}  RTF {rtf}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
