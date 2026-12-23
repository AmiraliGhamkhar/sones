#!/usr/bin/env python3
"""Run the offline sones CLI against a user-owned TOML speech benchmark.

No recordings or transcripts are downloaded. The report omits transcript text
by default because clinical speech can contain sensitive information.

Primary benchmark (v0.3.1): the owner's nursing report forms,
benchmarks/nursing-reports (scripts/build_nursing_benchmark.py, audio by
scripts/gen_fa_tts.py --set benchmarks/nursing-reports). Its samples carry a
`typed_reference` (what Sones must type), `terms`, `numbers` and `negations`;
for them the report adds the end-to-end WER/CER, medical-term recall, number
accuracy and the number / negation fidelity of the text pipeline (the binary
is run with `--transcribe <wav> --json`, which prints the recognizer text and
the final text). Long runs resume from `--cache` (JSON lines) and stop after
`--max-seconds`; `--compare A.jsonl B.jsonl` checks that biasing changed no
number, unit or negation between two runs (biasing off vs on).

    python3 scripts/benchmark_asr.py benchmarks/nursing-reports/manifest.toml \
        --binary target/release/sones-cli --biasing off --cache off.jsonl --out off.json
    python3 scripts/benchmark_asr.py benchmarks/nursing-reports/manifest.toml \
        --binary target/release/sones-cli --biasing on --cache on.jsonl --out on.json
    python3 scripts/benchmark_asr.py --compare off.jsonl on.jsonl
"""
from __future__ import annotations

import argparse
import ctypes
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import unicodedata
from pathlib import Path
from typing import Any

LOAD_RE = re.compile(r"models: ([0-9.]+) ms load")
METRICS_RE = re.compile(
    r"decode: ([0-9.]+) ms \(RTF ([0-9.]+)\); first_partial: (n/a|[0-9.]+ ms); "
    r"finalization: ([0-9.]+) ms; events: ([0-9]+)"
)
SCORED_FIELDS = (
    "medical_terms",
    "numbers_units",
    "medication_dosages",
    "negations",
    "english_terms",
    "code_switch_terms",
)


def canonical(text: str) -> str:
    return " ".join(unicodedata.normalize("NFKC", text).casefold().split())


_FA_CHAR_MAP = str.maketrans({
    "\u064a": "\u06cc",  # Arabic yeh -> Persian yeh
    "\u0649": "\u06cc",  # alef maksura -> Persian yeh
    "\u0643": "\u06a9",  # Arabic kaf -> Persian keheh
    "\u0640": None,       # tatweel
    "\u200c": None,       # ZWNJ: spelling variant, not a word boundary
    "\u200d": None,
    "\u200e": None,
    "\u200f": None,
    **{chr(0x06F0 + d): str(d) for d in range(10)},  # Persian digits
    **{chr(0x0660 + d): str(d) for d in range(10)},  # Arabic-Indic digits
})


def normalize_fa(text: str) -> str:
    """Orthographic normalization for Persian scoring.

    On top of :func:`canonical`: unify Arabic/Persian yeh and kaf, drop
    tatweel and zero-width joiners, map Persian/Arabic digits to ASCII and
    remove punctuation. These differences do not change meaning, so they
    are not counted as recognition errors in the normalized metrics.
    Clinically meaningful differences (words, numbers, units) still count.
    """
    text = unicodedata.normalize("NFKC", text).casefold().translate(_FA_CHAR_MAP)
    text = text.replace("\u066b", ".").replace("\u066c", "")  # Arabic decimal/thousands
    kept = []
    for i, ch in enumerate(text):
        between_digits = 0 < i < len(text) - 1 and text[i - 1].isdigit() and text[i + 1].isdigit()
        if ch in "./" and between_digits:
            # "38.5" and "120/80" carry meaning: keep them intact.
            kept.append(ch)
        elif unicodedata.category(ch).startswith("P"):
            kept.append(" ")
        else:
            kept.append(ch)
    text = "".join(kept)
    return " ".join(text.split())


def edit_distance(left: list[Any], right: list[Any]) -> int:
    previous = list(range(len(right) + 1))
    for i, a in enumerate(left, 1):
        current = [i]
        for j, b in enumerate(right, 1):
            current.append(min(current[-1] + 1, previous[j] + 1,
                               previous[j - 1] + (a != b)))
        previous = current
    return previous[-1]


def error_counts(reference: str, hypothesis: str) -> dict[str, int]:
    ref = canonical(reference)
    hyp = canonical(hypothesis)
    ref_words, hyp_words = ref.split(), hyp.split()
    nref, nhyp = normalize_fa(reference), normalize_fa(hypothesis)
    return {
        "word_errors": edit_distance(ref_words, hyp_words),
        "reference_words": len(ref_words),
        "character_errors": edit_distance(list(ref), list(hyp)),
        "reference_characters": len(ref),
        "word_errors_normalized": edit_distance(nref.split(), nhyp.split()),
        "reference_words_normalized": len(nref.split()),
        "character_errors_normalized": edit_distance(list(nref), list(nhyp)),
        "reference_characters_normalized": len(nref),
    }


# --- v0.3.1 end-to-end metrics (nursing-report benchmark) -------------------

# Spoken and written units → canonical id (a compact mirror of
# src/processing/units.rs, so the fidelity check is independent of the Rust
# guard it audits).
_UNIT_FORMS = [
    ("mg/dl", "mg/dL"), ("mmhg", "mmHg"), ("میلی متر جیوه", "mmHg"), ("میلیمتر جیوه", "mmHg"), ("میکروگرم", "mcg"),
    ("میکرو گرم", "mcg"), ("mcg", "mcg"), ("میلی گرم", "mg"), ("mg", "mg"), ("کیلو گرم", "kg"),
    ("کیلوگرم", "kg"), ("kg", "kg"), ("میلی لیتر", "mL"), ("سی سی", "mL"), ("سیسی", "mL"), ("ml", "mL"), ("cc", "mL"),
    ("میلی اکی والان", "mEq"), ("meq", "mEq"), ("واحد", "units"), ("units", "units"), ("unit", "units"),
    ("درصد", "%"), ("%", "%"), ("درجه", "°"), ("°c", "°"), ("گرم", "g"), ("لیتر", "L"),
    ("دقیقه", "min"), ("ساعت", "h"), ("ثانیه", "s"), ("گیج", "gauge"),
]
_NEGATION_CUES = frozenset({
    "نه", "نیست", "ندارد", "نداشت", "نشد", "نمی", "عدم", "منفی", "بدون", "فاقد", "هیچ",
    "no", "not", "without", "negative", "denies", "nil", "absent",
})


def _fold(text: str) -> str:
    text = unicodedata.normalize("NFKC", text).casefold().translate(_FA_CHAR_MAP)
    text = text.replace("\u066b", ".")
    return " ".join(re.sub(r"[^\w%°./&-]+", " ", text).replace("‌", " ").split())


_DIGIT_WORDS = {"صفر": "0", "یک": "1", "دو": "2", "سه": "3", "چهار": "4", "پنج": "5", "شش": "6",
                "شیش": "6", "هفت": "7", "هشت": "8", "نه": "9"}


def _join_spoken_decimals(folded: str) -> str:
    # «۳۶ ممیز نه» / «36 ممیز 9» is the value 36.9 (the pipeline writes it so)
    def one(m: re.Match) -> str:
        frac = _DIGIT_WORDS.get(m.group(2), m.group(2))
        return f"{m.group(1)}.{frac}"
    words = "|".join(_DIGIT_WORDS)
    return re.sub(rf"(\d+) ممیز (\d+|{words})(?!\w)", one, folded)


def number_items(text: str) -> list[tuple[str, str | None]]:
    """Numbers in order with the unit that follows each (canonical id or None).

    Digits inside a Latin identifier (SpO2, q12h, 20G) are not numbers; a
    spoken decimal («۳۶ ممیز نه») is one number."""
    folded = _join_spoken_decimals(_fold(text))
    items = []
    for m in re.finditer(r"(?<![a-z\d.])(\d+(?:[.]\d+)?)(?![a-z\d])", folded):
        rest = folded[m.end():].lstrip()
        unit = None
        for form, canon in _UNIT_FORMS:
            if rest.startswith(form) and not re.match(r"\w", rest[len(form):len(form) + 1]):
                unit = canon
                break
        items.append((m.group(1), unit))
    return items


def negation_count(text: str) -> int:
    words = _fold(text).split()
    count = 0
    for i, w in enumerate(words):
        prev = words[i - 1] if i else ""
        if w == "نه" and (prev in ("ممیز", "و") or prev[-1:].isdigit()):
            continue  # «نه» = nine inside a number
        if w in _NEGATION_CUES or w.startswith("نمی"):
            count += 1
    return count


def term_hits(hypothesis: str, terms: list[str]) -> int:
    """Expected typed terms found in the final text (whole tokens, each
    occurrence counted at most as often as it is expected)."""
    hay = _format_tokens(hypothesis)
    hits = 0
    used: dict[str, int] = {}
    for term in terms:
        needle = _format_tokens(term)
        span = len(needle)
        count = sum(1 for i in range(len(hay) - span + 1)
                    if [t.casefold() for t in hay[i:i + span]] == [t.casefold() for t in needle])
        key = term.casefold()
        if used.get(key, 0) < count:
            used[key] = used.get(key, 0) + 1
            hits += 1
    return hits


def number_hits(hypothesis: str, numbers: list[str]) -> int:
    found = [value for value, _ in number_items(hypothesis)]
    hits = 0
    for value in numbers:
        if value in found:
            found.remove(value)
            hits += 1
    return hits


def end_to_end_scores(sample: dict[str, Any], raw: str | None, final: str) -> dict[str, Any]:
    """Scores of a sample that carries `typed_reference` (nursing-report set)."""
    ref = sample["typed_reference"]
    nref, nhyp = normalize_fa(ref), normalize_fa(final)
    out: dict[str, Any] = {
        "e2e_word_errors": edit_distance(nref.split(), nhyp.split()),
        "e2e_reference_words": len(nref.split()),
        "e2e_character_errors": edit_distance(list(nref.replace(" ", "")), list(nhyp.replace(" ", ""))),
        "e2e_reference_characters": len(nref.replace(" ", "")),
        "terms_total": len(sample.get("terms", [])),
        "terms_hit": term_hits(final, sample.get("terms", [])),
        "numbers_total": len(sample.get("numbers", [])),
        "numbers_hit": number_hits(final, sample.get("numbers", [])),
        "negations_said": len(sample.get("negations", [])),
        "negations_final": negation_count(final),
    }
    if raw is not None:
        nspoken, nraw = normalize_fa(sample["reference"]), normalize_fa(raw)
        out.update({
            "asr_word_errors": edit_distance(nspoken.split(), nraw.split()),
            "asr_reference_words": len(nspoken.split()),
            # fidelity of the text pipeline: what the recognizer heard vs what is typed
            "pipeline_numbers_unchanged": number_items(raw) == number_items(final),
            "pipeline_negations_unchanged": negation_count(raw) == negation_count(final),
        })
    return out


def aggregate_end_to_end(rows: list[dict[str, Any]]) -> dict[str, Any] | None:
    rows = [r for r in rows if "e2e_word_errors" in r]
    if not rows:
        return None

    def ratio(num: str, den: str) -> float | None:
        d = sum(r.get(den, 0) for r in rows)
        return sum(r.get(num, 0) for r in rows) / d if d else None

    with_raw = [r for r in rows if "pipeline_numbers_unchanged" in r]
    return {
        "samples": len(rows),
        "wer_typed": ratio("e2e_word_errors", "e2e_reference_words"),
        "cer_typed": ratio("e2e_character_errors", "e2e_reference_characters"),
        "wer_recognizer": ratio("asr_word_errors", "asr_reference_words") if with_raw else None,
        "term_recall": ratio("terms_hit", "terms_total"),
        "terms": f"{sum(r['terms_hit'] for r in rows)}/{sum(r['terms_total'] for r in rows)}",
        "number_accuracy": ratio("numbers_hit", "numbers_total"),
        "numbers": f"{sum(r['numbers_hit'] for r in rows)}/{sum(r['numbers_total'] for r in rows)}",
        "pipeline_number_fidelity": (sum(r["pipeline_numbers_unchanged"] for r in with_raw) / len(with_raw)
                                     if with_raw else None),
        "pipeline_negation_fidelity": (sum(r["pipeline_negations_unchanged"] for r in with_raw) / len(with_raw)
                                       if with_raw else None),
        "mean_rtf": sum(r["rtf"] for r in rows) / len(rows),
        "rtf_total": (sum(r["decode_ms"] for r in rows) / 1000 / sum(r["audio_s"] for r in rows)
                      if all(r.get("audio_s") for r in rows) else None),
    }


def compare_runs(a_path: Path, b_path: Path) -> dict[str, Any]:
    """Bias fidelity: the recognizer text of run B (biasing on) must carry the
    numbers, units and negations of run A (biasing off) for every sample."""
    def load(path: Path) -> dict[str, dict[str, Any]]:
        return {r["id"]: r for r in map(json.loads, path.read_text(encoding="utf-8").splitlines()) if r}
    a, b = load(a_path), load(b_path)
    ids = sorted(set(a) & set(b))
    numbers = [i for i in ids if number_items(a[i]["raw"]) != number_items(b[i]["raw"])]
    negations = [i for i in ids if negation_count(a[i]["raw"]) != negation_count(b[i]["raw"])]
    changed = [i for i in ids if a[i]["raw"] != b[i]["raw"]]
    return {
        "samples": len(ids), "samples_changed_by_biasing": len(changed),
        "number_fidelity": 1 - len(numbers) / len(ids) if ids else None,
        "negation_fidelity": 1 - len(negations) / len(ids) if ids else None,
        "number_changes": numbers, "negation_changes": negations,
    }


def phrase_hit(hypothesis: str, phrase: str) -> bool:
    # Whole-token match after Persian normalization, so "80" does not hit
    # inside "180" and spelling variants (ZWNJ, yeh/kaf) still match.
    needle = normalize_fa(phrase).split()
    haystack = normalize_fa(hypothesis).split()
    if not needle:
        return False
    return any(haystack[i:i + len(needle)] == needle for i in range(len(haystack) - len(needle) + 1))


_EDGE_PUNCT = "\"'()[]{}«»<>.,;:!?،؛؟…"
_LATIN_WORD_RE = re.compile(r"[A-Za-z][A-Za-z0-9&/-]*")
_PERSIAN_LETTER_RE = re.compile(r"[\u0600-\u06FF]")


def _format_tokens(text: str) -> list[str]:
    """Whitespace tokens with edge punctuation stripped; case is KEPT."""
    text = unicodedata.normalize("NFKC", text).replace("\u200c", " ")
    tokens = (token.strip(_EDGE_PUNCT) for token in text.split())
    return [token for token in tokens if token]


def term_format_status(hypothesis: str, term: str) -> str:
    """Classify one annotated term spelling in the final text.

    ``exact``: the term appears with exactly the annotated spelling (case
    included, whole tokens). ``miswritten``: it appears only in another
    spelling (``Aspirin`` for ``aspirin``, ``Spo2`` for ``SpO2``), so it
    was recognized but written against the style guide. ``missing``: not
    recognized at all (an ASR miss, not a format error).
    """
    needle = _format_tokens(term)
    haystack = _format_tokens(hypothesis)
    if not needle:
        return "missing"
    span = len(needle)
    windows = [haystack[i:i + span] for i in range(len(haystack) - span + 1)]
    if needle in windows:
        return "exact"
    folded = [token.casefold() for token in needle]
    if any([token.casefold() for token in window] == folded for window in windows):
        return "miswritten"
    return "missing"


def score_term_format(hypothesis: str, sample: dict[str, Any]) -> dict[str, int]:
    terms = sample.get("term_format", [])
    if isinstance(terms, str):
        terms = [terms]
    counts = {"exact": 0, "miswritten": 0, "missing": 0, "total": len(terms)}
    for term in terms:
        counts[term_format_status(hypothesis, term)] += 1
    return counts


def load_style_lint(root: Path) -> dict[str, Any]:
    path = root / "data" / "style_lint.toml"
    if not path.is_file():
        return {"capitalized_words": [], "banned_tokens": []}
    return tomllib.loads(path.read_text(encoding="utf-8"))


def style_violations(hypothesis: str, lint: dict[str, Any]) -> list[str]:
    """Latin words in the final text that break the style guide.

    The same checks the rule lint (tests/style_lint.rs) applies to rule
    targets, run over the dictated output: a banned (ISMP error-prone)
    token, or a Title-case word that is not an allowlisted eponym, brand
    or mixed-case abbreviation. The first word of an English-only sentence
    may be capitalized. Unannotated: it counts every Latin word.
    """
    allowed = set(lint.get("capitalized_words", []))
    for phrase in lint.get("capitalized_phrases", []):
        allowed.update(phrase.split())
    banned = set(lint.get("banned_tokens", []))
    english_only = not _PERSIAN_LETTER_RE.search(hypothesis)
    found = []
    for index, token in enumerate(_format_tokens(hypothesis)):
        if not _LATIN_WORD_RE.fullmatch(token):
            continue
        if token in banned:
            found.append(token)
            continue
        # Same definition as is_title_case in tests/style_lint.rs: one ASCII
        # capital followed only by ASCII lowercase (SpO2, HbA1c are not).
        title = (len(token) >= 2 and "A" <= token[0] <= "Z"
                 and all("a" <= c <= "z" for c in token[1:]))
        if title and token not in allowed and not (english_only and index == 0):
            found.append(token)
    return found


# Fillers as src/processing/cleanup.rs removes them (standalone tokens).
FILLERS = frozenset({
    "اِم", "اِ", "اوم", "اومم", "اوممم", "اه", "اهه", "ااا", "اااا", "آآ", "آآآ", "ممم",
    "um", "umm", "ummm", "uh", "uhh", "uhhh", "uhm", "hmm", "hmmm", "erm", "er",
})
# Repeats that are grammatical or clinically meaningful, never counted.
_KEEP_REPEATS = frozenset({
    "کم", "آرام", "آهسته", "یواش", "تند", "قطره", "ذره", "دانه", "تکه", "لایه", "دسته",
    "گروه", "جور", "رنگ", "نم", "چکه", "پله", "خرد", "ریز", "دوتا", "یکی", "had", "that",
    "نه", "نخیر", "هرگز", "هیچ", "no", "not", "never", "none", "nor",
    "ای", "بی", "سی", "دی", "اف", "جی", "اچ", "آی", "کی", "ال", "ان", "او", "پی", "کیو",
    "آر", "اس", "تی", "یو", "وی", "دبلیو", "اکس", "ایکس", "وای", "زد", "زی",
})


def disfluency_counts(text: str) -> dict[str, int]:
    """Fillers and adjacent exact word repeats left in a transcript.

    Counted on whitespace tokens with edge punctuation stripped. A repeat
    is the same word twice in a row with no punctuation between; tokens
    with a digit, negations, grammatical reduplications and spelled-out
    letter names are not counted (the cleanup stage keeps them on purpose).
    Run once with --no-processing and once with the pipeline on to see
    how many the recognizer produced and how many the cleanup removed.
    """
    raw = unicodedata.normalize("NFKC", text).split()
    fillers = repeats = 0
    previous = None
    for token in raw:
        core = token.strip(_EDGE_PUNCT)
        if core.casefold() in FILLERS:
            fillers += 1
            previous = None
            continue
        countable = (bool(core) and not any(c.isdigit() for c in core)
                     and core.casefold() not in _KEEP_REPEATS and len(core) > 1)
        if countable and previous is not None and core == previous:
            repeats += 1
        # Punctuation after a word ends the run ("فشار، فشار" is not a repeat).
        previous = core if countable and core == token.lstrip(_EDGE_PUNCT) else None
    return {"fillers": fillers, "repeats": repeats}


def score_annotations(hypothesis: str, sample: dict[str, Any]) -> dict[str, dict[str, int]]:
    scores: dict[str, dict[str, int]] = {}
    for field in SCORED_FIELDS:
        expected = sample.get(field, [])
        if isinstance(expected, str):
            expected = [expected]
        hits = sum(phrase_hit(hypothesis, phrase) for phrase in expected)
        scores[field] = {"correct": hits, "total": len(expected)}
    return scores


class ProcessSampler:
    """Sample peak RSS and CPU for the child without third-party packages."""
    def __init__(self, pid: int):
        self.pid = pid
        self.peak_rss_bytes: int | None = None
        self.cpu_seconds: float | None = None
        self._handle = None
        if os.name == "nt":
            self._init_windows()

    def _init_windows(self) -> None:
        from ctypes import wintypes

        class FILETIME(ctypes.Structure):
            _fields_ = [("low", wintypes.DWORD), ("high", wintypes.DWORD)]

        class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
            _fields_ = [
                ("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t),
            ]

        self._filetime_type = FILETIME
        self._memory_type = PROCESS_MEMORY_COUNTERS
        self._kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self._kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
        self._kernel32.OpenProcess.restype = wintypes.HANDLE
        self._kernel32.GetProcessTimes.argtypes = [
            wintypes.HANDLE, ctypes.POINTER(FILETIME), ctypes.POINTER(FILETIME),
            ctypes.POINTER(FILETIME), ctypes.POINTER(FILETIME),
        ]
        self._kernel32.GetProcessTimes.restype = wintypes.BOOL
        self._kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
        self._kernel32.CloseHandle.restype = wintypes.BOOL
        self._psapi = ctypes.WinDLL("psapi", use_last_error=True)
        self._psapi.GetProcessMemoryInfo.argtypes = [
            wintypes.HANDLE, ctypes.POINTER(PROCESS_MEMORY_COUNTERS), wintypes.DWORD,
        ]
        self._psapi.GetProcessMemoryInfo.restype = wintypes.BOOL
        self._handle = self._kernel32.OpenProcess(0x1000 | 0x0010, False, self.pid)
        if not self._handle:
            self._handle = None

    @staticmethod
    def _filetime_seconds(value: Any) -> float:
        ticks = (int(value.high) << 32) | int(value.low)
        return ticks / 10_000_000.0

    def sample(self) -> None:
        if os.name == "nt" and self._handle:
            counters = self._memory_type()
            counters.cb = ctypes.sizeof(counters)
            if self._psapi.GetProcessMemoryInfo(self._handle, ctypes.byref(counters), counters.cb):
                self.peak_rss_bytes = max(self.peak_rss_bytes or 0, int(counters.PeakWorkingSetSize))
            creation, exit_time = self._filetime_type(), self._filetime_type()
            kernel, user = self._filetime_type(), self._filetime_type()
            if self._kernel32.GetProcessTimes(
                self._handle, ctypes.byref(creation), ctypes.byref(exit_time),
                ctypes.byref(kernel), ctypes.byref(user)
            ):
                self.cpu_seconds = self._filetime_seconds(kernel) + self._filetime_seconds(user)
            return
        if sys.platform.startswith("linux"):
            try:
                for line in Path(f"/proc/{self.pid}/status").read_text().splitlines():
                    if line.startswith("VmHWM:"):
                        self.peak_rss_bytes = int(line.split()[1]) * 1024
                        break
                stat = Path(f"/proc/{self.pid}/stat").read_text().split()
                hz = os.sysconf(os.sysconf_names["SC_CLK_TCK"])
                self.cpu_seconds = (int(stat[13]) + int(stat[14])) / hz
            except (OSError, ValueError, IndexError):
                pass

    def close(self) -> None:
        if os.name == "nt" and self._handle:
            self._kernel32.CloseHandle(self._handle)
            self._handle = None


def capture_pipe(pipe: Any, sink: list[bytes]) -> None:
    sink.append(pipe.read())


def run_one(binary: Path, project_root: Path, sample: dict[str, Any], timeout: int,
            settings: dict[str, Any], lint: dict[str, Any] | None = None) -> dict[str, Any]:
    wav = (project_root / sample["wav"]).resolve()
    if not wav.is_file():
        raise FileNotFoundError(f"sample {sample['id']}: missing WAV: {wav}")
    with tempfile.NamedTemporaryFile(mode="w", suffix=".toml", encoding="utf-8", delete=False) as config:
        config.write("[app]\nlanguage = " + json.dumps(sample.get("language", "auto")) + "\n")
        config.write("\n[asr]\n")
        config.write(f"beam = {settings['beam']}\nthreads = {settings['threads']}\n")
        config.write(f"low_cpu = {str(settings['low_cpu']).lower()}\n")
        config.write(f"decode_rtf = {settings['decode_rtf']}\n")
        if settings.get("biasing") is not None:
            # v0.3.0: decoder biasing toward the medical lexicon, on/off + weights
            config.write("\n[asr.biasing]\n")
            config.write(f"enabled = {str(settings['biasing']).lower()}\n")
            for key in ("weight", "completion", "max_boost", "max_blank_prob", "min_token_logp"):
                if settings.get(f"bias_{key}") is not None:
                    config.write(f"{key} = {settings[f'bias_{key}']}\n")
        if not settings.get("processing", True):
            config.write("\n[processing]\nenabled = false\n")
        else:
            # `--transcribe` uses the app's term_style (default replace since
            # v0.3.3); the `typed` references are written in replace style. The
            # style is written explicitly so a user config cannot change it.
            config.write("\n[processing]\nterm_style = "
                         + json.dumps(settings.get("term_style", "replace")) + "\n")
        config_path = Path(config.name)
    env = os.environ.copy()
    env["SONES_CONFIG"] = str(config_path)
    started = time.perf_counter()
    command = [str(binary), "--transcribe", str(wav)] + (["--json"] if settings.get("json") else [])
    proc = subprocess.Popen(command, cwd=project_root,
                            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    stdout_parts: list[bytes] = []
    stderr_parts: list[bytes] = []
    out_thread = threading.Thread(target=capture_pipe, args=(proc.stdout, stdout_parts), daemon=True)
    err_thread = threading.Thread(target=capture_pipe, args=(proc.stderr, stderr_parts), daemon=True)
    out_thread.start()
    err_thread.start()
    sampler = ProcessSampler(proc.pid)
    try:
        while proc.poll() is None:
            sampler.sample()
            if time.perf_counter() - started > timeout:
                proc.kill()
                proc.wait()
                out_thread.join(timeout=2)
                err_thread.join(timeout=2)
                raise TimeoutError(f"sample {sample['id']} exceeded {timeout}s")
            time.sleep(0.025)
        sampler.sample()
        out_thread.join()
        err_thread.join()
    finally:
        sampler.close()
        config_path.unlink(missing_ok=True)
    wall_ms = (time.perf_counter() - started) * 1000
    stdout = stdout_parts[0].decode("utf-8", errors="replace").strip()
    stderr = stderr_parts[0].decode("utf-8", errors="replace")
    if proc.returncode != 0:
        raise RuntimeError(f"sample {sample['id']} failed (exit {proc.returncode}): {stderr.strip()}")
    match = METRICS_RE.search(stderr)
    load_match = LOAD_RE.search(stderr)
    if not match or not load_match:
        raise RuntimeError(f"sample {sample['id']}: sones output lacks benchmark metrics")
    load_ms = float(load_match.group(1))
    decode_ms, rtf, first_partial, finalize_ms, events = match.groups()
    raw = None
    if settings.get("json"):
        printed = json.loads(stdout.splitlines()[-1])
        raw, stdout = printed["raw"], printed["text"]
    audio = re.search(r"audio: ([0-9.]+) s", stderr)
    errors = error_counts(sample["reference"], stdout)
    annotation = score_annotations(stdout, sample)
    term_format = score_term_format(stdout, sample)
    violations = style_violations(stdout, lint if lint is not None else load_style_lint(project_root))
    return {
        "id": sample["id"], "categories": sample.get("categories", []),
        "authorization": sample["authorization"], "provenance": sample["provenance"],
        **errors, "annotations": annotation,
        "term_format": term_format,
        **{f"{k}_left": v for k, v in disfluency_counts(stdout).items()},
        "spoken_disfluencies": int(sample.get("spoken_disfluencies", 0)),
        # Count only: the offending words are transcript text.
        "style_violations": len(violations),
        **({"hypothesis": stdout, "reference": sample["reference"]} if settings.get("include_text") else {}),
        **(end_to_end_scores(sample, raw, stdout) if "typed_reference" in sample else {}),
        "audio_s": float(audio.group(1)) if audio else None,
        "_raw": raw, "_text": stdout,
        "model_load_ms": load_ms,
        "decode_ms": float(decode_ms), "rtf": float(rtf),
        "first_partial_ms": None if first_partial == "n/a" else float(first_partial.removesuffix(" ms")),
        "finalization_ms": float(finalize_ms), "events": int(events),
        "wall_ms": wall_ms, "cpu_seconds": sampler.cpu_seconds,
        "peak_rss_bytes": sampler.peak_rss_bytes,
        # The --transcribe WAV path bypasses the live bounded audio queue.
        "audio_drops": None,
    }


def aggregate(rows: list[dict[str, Any]]) -> dict[str, Any]:
    word_errors = sum(row["word_errors"] for row in rows)
    reference_words = sum(row["reference_words"] for row in rows)
    char_errors = sum(row["character_errors"] for row in rows)
    reference_chars = sum(row["reference_characters"] for row in rows)
    categories: dict[str, dict[str, int]] = {field: {"correct": 0, "total": 0} for field in SCORED_FIELDS}
    for row in rows:
        for field, values in row["annotations"].items():
            categories[field]["correct"] += values["correct"]
            categories[field]["total"] += values["total"]
    term = {"exact": 0, "miswritten": 0, "missing": 0, "total": 0}
    for row in rows:
        for key in term:
            term[key] += row.get("term_format", {}).get(key, 0)
    recognized = term["exact"] + term["miswritten"]
    return {
        "end_to_end": aggregate_end_to_end(rows),
        "sample_count": len(rows),
        "wer": word_errors / reference_words if reference_words else None,
        "cer": char_errors / reference_chars if reference_chars else None,
        "word_errors": word_errors, "reference_words": reference_words,
        "character_errors": char_errors, "reference_characters": reference_chars,
        "wer_normalized": _ratio(rows, "word_errors_normalized", "reference_words_normalized"),
        "cer_normalized": _ratio(rows, "character_errors_normalized", "reference_characters_normalized"),
        "annotation_phrase_recall": {
            key: (v["correct"] / v["total"] if v["total"] else None) for key, v in categories.items()
        },
        "annotation_counts": categories,
        # Term format: of the annotated terms the recognizer produced, the
        # share written exactly as the style guide requires; recall is
        # exact over all annotated terms (ASR misses count against it).
        "term_format_counts": term,
        "term_format_accuracy": term["exact"] / recognized if recognized else None,
        "term_format_recall": term["exact"] / term["total"] if term["total"] else None,
        "style_violations": sum(row.get("style_violations", 0) for row in rows),
        # Disfluencies left in the final text; spoken_disfluencies is how
        # many the recording script asked the speaker to produce.
        "fillers_left": sum(row.get("fillers_left", 0) for row in rows),
        "repeats_left": sum(row.get("repeats_left", 0) for row in rows),
        "spoken_disfluencies": sum(row.get("spoken_disfluencies", 0) for row in rows),
        "samples_with_style_violations": sum(1 for row in rows if row.get("style_violations", 0)),
        "mean_model_load_ms": sum(r["model_load_ms"] for r in rows) / len(rows) if rows else None,
        "mean_rtf": sum(r["rtf"] for r in rows) / len(rows) if rows else None,
        "mean_wall_ms": sum(r["wall_ms"] for r in rows) / len(rows) if rows else None,
        "mean_first_partial_ms": _mean([r["first_partial_ms"] for r in rows]),
        "mean_finalization_ms": sum(r["finalization_ms"] for r in rows) / len(rows) if rows else None,
        "max_peak_rss_bytes": max((r["peak_rss_bytes"] for r in rows if r["peak_rss_bytes"] is not None), default=None),
        "max_cpu_seconds": max((r["cpu_seconds"] for r in rows if r["cpu_seconds"] is not None), default=None),
        "audio_drops": None,
    }


def _ratio(rows: list[dict[str, Any]], num: str, den: str) -> float | None:
    total = sum(row[den] for row in rows)
    return sum(row[num] for row in rows) / total if total else None


def _mean(values: list[float | None]) -> float | None:
    present = [value for value in values if value is not None]
    return sum(present) / len(present) if present else None


def sha256_file(path: Path) -> str | None:
    if not path.is_file():
        return None
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def host_memory_bytes() -> int | None:
    if os.name == "nt":
        class MEMORYSTATUSEX(ctypes.Structure):
            _fields_ = [("dwLength", ctypes.c_ulong), ("dwMemoryLoad", ctypes.c_ulong),
                        ("ullTotalPhys", ctypes.c_ulonglong), ("ullAvailPhys", ctypes.c_ulonglong),
                        ("ullTotalPageFile", ctypes.c_ulonglong), ("ullAvailPageFile", ctypes.c_ulonglong),
                        ("ullTotalVirtual", ctypes.c_ulonglong), ("ullAvailVirtual", ctypes.c_ulonglong),
                        ("ullAvailExtendedVirtual", ctypes.c_ulonglong)]
        status = MEMORYSTATUSEX()
        status.dwLength = ctypes.sizeof(status)
        if ctypes.WinDLL("kernel32", use_last_error=True).GlobalMemoryStatusEx(ctypes.byref(status)):
            return int(status.ullTotalPhys)
        return None
    if hasattr(os, "sysconf"):
        try:
            return int(os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE"))
        except (ValueError, OSError, AttributeError):
            return None
    return None


def repository_metadata(root: Path, binary: Path) -> dict[str, Any]:
    def git(*args: str) -> str | None:
        try:
            return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True,
                                  text=True, timeout=5).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            return None

    models = {}
    for relative in ("models/en-fa.tzf", "models/silero_vad.onnx", "models/tinypar.tpar"):
        models[relative] = sha256_file(root / relative)
    dirty_status = git("status", "--porcelain")
    power_profile = None
    if os.name == "nt":
        try:
            power_profile = subprocess.run(
                ["powercfg", "/getactivescheme"], cwd=root, check=True,
                capture_output=True, text=True, timeout=5,
            ).stdout.strip()
        except (OSError, subprocess.SubprocessError):
            pass
    default_config_path = root / "config/default.toml"
    default_config = tomllib.loads(default_config_path.read_text(encoding="utf-8"))
    return {
        "git_commit": git("rev-parse", "HEAD"),
        "working_tree_dirty": None if dirty_status is None else bool(dirty_status),
        "default_config_sha256": sha256_file(default_config_path),
        "binary_sha256": sha256_file(binary),
        "model_sha256": models,
        "os": platform.platform(),
        "cpu_model": platform.processor() or None,
        "logical_cpu_count": os.cpu_count(),
        "installed_ram_bytes": host_memory_bytes(),
        "power_profile": power_profile,
        "asr_configuration": {
            "engine": default_config["asr"]["engine"],
            # beam/threads/low_cpu come from the profile unless set
            # explicitly; each run also writes them explicitly.
            "profile": default_config["asr"].get("profile"),
            "para": default_config["asr"].get("para"),
            "beam": default_config["asr"].get("beam"),
            "threads": default_config["asr"].get("threads"),
            "low_cpu": default_config["asr"].get("low_cpu"),
            "decode_rtf": default_config["asr"]["decode_rtf"],
            "endpointing": default_config["session"]["eou_policy"],
            "eou_min_p": default_config["session"]["eou_min_p"],
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path, nargs="?", help="local TOML benchmark manifest")
    parser.add_argument("--compare", nargs=2, type=Path, metavar=("OFF_CACHE", "ON_CACHE"),
                        help="bias fidelity between two --cache files (biasing off, on) and exit")
    parser.add_argument("--cache", type=Path, default=None,
                        help="JSON-lines cache of finished samples (resume; holds transcript text: synthetic data only)")
    parser.add_argument("--max-seconds", type=float, default=None,
                        help="stop after this many seconds (exit 3; rerun with the same --cache to continue)")
    parser.add_argument("--no-json", action="store_true",
                        help="binary without `--transcribe --json` (v0.3.0 and older): no recognizer text, no fidelity")
    parser.add_argument("--binary", type=Path, default=Path("target/release/sones-cli"))
    parser.add_argument("--project-root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--out", type=Path, default=Path("benchmark-report.json"))
    parser.add_argument("--timeout", type=int, default=900)
    parser.add_argument("--threads", type=int, default=2, choices=range(1, 65))
    parser.add_argument("--beam", type=int, default=4, choices=range(1, 17))
    parser.add_argument("--low-cpu", action="store_true")
    parser.add_argument("--decode-rtf", type=float, default=0.1)
    parser.add_argument("--biasing", choices=("on", "off"), default=None,
                        help="[asr.biasing] enabled (default: the shipped config)")
    for key in ("weight", "completion", "max_boost", "max_blank_prob", "min_token_logp"):
        parser.add_argument(f"--bias-{key.replace('_', '-')}", type=float, default=None)
    parser.add_argument("--term-style", choices=("replace", "bilingual"), default="replace",
                        help="[processing] term_style; the typed references are replace style, so "
                             "bilingual runs are for number/negation fidelity, not WER")
    parser.add_argument("--no-processing", action="store_true",
                        help="score raw recognizer output (text pipeline disabled)")
    parser.add_argument("--include-text", action="store_true",
                        help="store reference and hypothesis text in the report (synthetic data only)")
    args = parser.parse_args()
    if args.compare:
        print(json.dumps(compare_runs(*args.compare), ensure_ascii=False, indent=2))
        return 0
    if args.manifest is None:
        # the primary benchmark (v0.3.1): the owner's nursing report forms
        args.manifest = Path(__file__).resolve().parents[1] / "benchmarks" / "nursing-reports" / "manifest.toml"
        if not args.manifest.is_file():
            parser.error(f"{args.manifest} not found: run scripts/gen_fa_tts.py --set benchmarks/nursing-reports")
    if not 0.01 <= args.decode_rtf <= 2.0:
        parser.error("--decode-rtf must be between 0.01 and 2.0")
    settings = {
        "threads": args.threads, "beam": args.beam,
        "biasing": None if args.biasing is None else args.biasing == "on",
        "bias_weight": args.bias_weight, "bias_completion": args.bias_completion,
        "bias_max_boost": args.bias_max_boost, "bias_max_blank_prob": args.bias_max_blank_prob,
        "bias_min_token_logp": args.bias_min_token_logp,
        "low_cpu": args.low_cpu, "decode_rtf": args.decode_rtf,
        "processing": not args.no_processing, "include_text": args.include_text,
        "term_style": args.term_style,
        "json": False,
    }
    root = args.project_root.resolve()
    binary = (args.binary if args.binary.is_absolute() else root / args.binary).resolve()
    manifest_path = args.manifest.resolve()
    if not binary.is_file():
        parser.error(f"binary not found: {binary}")
    manifest = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    samples = manifest.get("sample", [])
    if not samples:
        parser.error("manifest contains no [[sample]] entries")
    ids = [sample.get("id") for sample in samples]
    if any(not value for value in ids) or len(set(ids)) != len(ids):
        parser.error("every sample needs a unique non-empty id")
    for sample in samples:
        if not sample.get("authorization", "").strip() or not sample.get("provenance", "").strip():
            parser.error(f"sample {sample.get('id', '<unknown>')} needs authorization and provenance fields")
        if not sample.get("reference", "").strip() or not sample.get("wav", "").strip():
            parser.error(f"sample {sample.get('id', '<unknown>')} needs wav and reference fields")
    lint = load_style_lint(root)
    settings["json"] = (not args.no_json) and any("typed_reference" in s for s in samples)
    cached: dict[str, dict[str, Any]] = {}
    if args.cache and args.cache.is_file():
        for line in args.cache.read_text(encoding="utf-8").splitlines():
            if line.strip():
                row = json.loads(line)
                cached[row["id"]] = row
    started = time.perf_counter()
    rows = []
    for sample in samples:
        if sample["id"] in cached:
            entry = cached[sample["id"]]
            row = entry["row"]
            if "typed_reference" in sample:
                # rescored from the cached texts, so metric fixes apply to old runs
                for key in ("pipeline_numbers_unchanged", "pipeline_negations_unchanged",
                            "asr_word_errors", "asr_reference_words"):
                    row.pop(key, None)
                row.update(end_to_end_scores(sample, entry["raw"] if entry.get("json") else None,
                                             entry["text"]))
            rows.append(row)
            continue
        if args.max_seconds is not None and time.perf_counter() - started > args.max_seconds:
            print(f"partial: {len(rows)}/{len(samples)} samples; rerun with the same --cache to continue")
            return 3
        row = run_one(binary, root, sample, args.timeout, settings, lint)
        raw, text = row.pop("_raw"), row.pop("_text")
        if args.cache:
            with args.cache.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps({"id": sample["id"], "raw": raw if raw is not None else text,
                                         "text": text, "json": raw is not None, "row": row},
                                        ensure_ascii=False) + "\n")
        rows.append(row)
    report = {
        "manifest": str(manifest_path),
        "manifest_sha256": sha256_file(manifest_path),
        "command": [sys.executable, *sys.argv],
        "binary": str(binary),
        "platform": sys.platform,
        "python": sys.version.split()[0],
        "environment": repository_metadata(root, binary),
        "run_configuration": settings,
        "dataset_description": manifest.get("description", ""),
        "aggregate": aggregate(rows),
        "samples": rows,
        "notes": [
            "WER/CER use NFKC, case-folding, and whitespace normalization; character unit is Unicode code point.",
            "Clinical annotation scores are exact normalized phrase-presence checks, not clinical validation.",
            "term_format scores annotated spellings case-sensitively: exact / miswritten (recognized, wrong form) / missing (not recognized).",
            "style_violations counts Latin words breaking the style guide (banned token or non-allowlisted Title case) in the final text.",
            "Offline WAV transcription has no live capture queue; audio_drops is null, not zero.",
            "First-partial latency is observed at the CLI chunk boundary (up to 0.5 seconds granularity).",
        ],
    }
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    if os.name != "nt":
        args.out.chmod(0o600)
    print(json.dumps(report["aggregate"], indent=2))
    print(f"Report saved locally to {args.out}; transcript text was not included.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
