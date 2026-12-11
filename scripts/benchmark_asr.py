#!/usr/bin/env python3
"""Run the offline sones CLI against a user-owned TOML speech benchmark.

No recordings or transcripts are downloaded. The report omits transcript text
by default because clinical speech can contain sensitive information.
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
    return {
        "word_errors": edit_distance(ref_words, hyp_words),
        "reference_words": len(ref_words),
        "character_errors": edit_distance(list(ref), list(hyp)),
        "reference_characters": len(ref),
    }


def phrase_hit(hypothesis: str, phrase: str) -> bool:
    return canonical(phrase) in canonical(hypothesis)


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
            settings: dict[str, Any]) -> dict[str, Any]:
    wav = (project_root / sample["wav"]).resolve()
    if not wav.is_file():
        raise FileNotFoundError(f"sample {sample['id']}: missing WAV: {wav}")
    with tempfile.NamedTemporaryFile(mode="w", suffix=".toml", encoding="utf-8", delete=False) as config:
        config.write("[app]\nlanguage = " + json.dumps(sample.get("language", "auto")) + "\n")
        config.write("\n[asr]\n")
        config.write(f"beam = {settings['beam']}\nthreads = {settings['threads']}\n")
        config.write(f"low_cpu = {str(settings['low_cpu']).lower()}\n")
        config.write(f"decode_rtf = {settings['decode_rtf']}\n")
        config_path = Path(config.name)
    env = os.environ.copy()
    env["SONES_CONFIG"] = str(config_path)
    started = time.perf_counter()
    proc = subprocess.Popen([str(binary), "--transcribe", str(wav)], cwd=project_root,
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
    errors = error_counts(sample["reference"], stdout)
    annotation = score_annotations(stdout, sample)
    return {
        "id": sample["id"], "categories": sample.get("categories", []),
        "authorization": sample["authorization"], "provenance": sample["provenance"],
        **errors, "annotations": annotation,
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
    return {
        "sample_count": len(rows),
        "wer": word_errors / reference_words if reference_words else None,
        "cer": char_errors / reference_chars if reference_chars else None,
        "word_errors": word_errors, "reference_words": reference_words,
        "character_errors": char_errors, "reference_characters": reference_chars,
        "annotation_phrase_recall": {
            key: (v["correct"] / v["total"] if v["total"] else None) for key, v in categories.items()
        },
        "annotation_counts": categories,
        "mean_model_load_ms": sum(r["model_load_ms"] for r in rows) / len(rows) if rows else None,
        "mean_rtf": sum(r["rtf"] for r in rows) / len(rows) if rows else None,
        "mean_wall_ms": sum(r["wall_ms"] for r in rows) / len(rows) if rows else None,
        "mean_first_partial_ms": _mean([r["first_partial_ms"] for r in rows]),
        "mean_finalization_ms": sum(r["finalization_ms"] for r in rows) / len(rows) if rows else None,
        "max_peak_rss_bytes": max((r["peak_rss_bytes"] for r in rows if r["peak_rss_bytes"] is not None), default=None),
        "max_cpu_seconds": max((r["cpu_seconds"] for r in rows if r["cpu_seconds"] is not None), default=None),
        "audio_drops": None,
    }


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
            "beam": default_config["asr"]["beam"],
            "threads": default_config["asr"]["threads"],
            "low_cpu": default_config["asr"]["low_cpu"],
            "decode_rtf": default_config["asr"]["decode_rtf"],
            "endpointing": default_config["session"]["eou_policy"],
            "eou_min_p": default_config["session"]["eou_min_p"],
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path, help="local TOML benchmark manifest")
    parser.add_argument("--binary", type=Path, default=Path("target/release/sones"))
    parser.add_argument("--project-root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--out", type=Path, default=Path("benchmark-report.json"))
    parser.add_argument("--timeout", type=int, default=900)
    parser.add_argument("--threads", type=int, default=2, choices=range(1, 65))
    parser.add_argument("--beam", type=int, default=4, choices=range(1, 17))
    parser.add_argument("--low-cpu", action="store_true")
    parser.add_argument("--decode-rtf", type=float, default=0.1)
    args = parser.parse_args()
    if not 0.01 <= args.decode_rtf <= 2.0:
        parser.error("--decode-rtf must be between 0.01 and 2.0")
    settings = {
        "threads": args.threads, "beam": args.beam,
        "low_cpu": args.low_cpu, "decode_rtf": args.decode_rtf,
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
    rows = [run_one(binary, root, sample, args.timeout, settings) for sample in samples]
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
