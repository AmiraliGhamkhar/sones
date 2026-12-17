#!/usr/bin/env python3
"""Vendor Rust dependency sources from GitHub into third_party/.

Why this exists
---------------
This project is developed and built in environments where crates.io is not
reachable (see README "Offline dependency policy"). Every third-party crate
is therefore vendored as source from its official GitHub repository at an
exact tag or commit, and wired in via ``[patch.crates-io]`` path entries in
the root ``Cargo.toml``. ``cargo build --offline`` then works with zero
network.

What it does
------------
For each entry of ``SPECS``:

1. downloads ``https://codeload.github.com/<repo>/tar.gz/...`` (cached per
   repo+ref so monorepos are fetched once),
2. extracts only the requested ``subdir`` (or the whole tree) and locates
   the crate manifest,
3. copies it to ``third_party/<dest>/``,
4. rewrites its ``Cargo.toml`` to be self-contained:
   - workspace-inherited ``[workspace.package]`` / ``[workspace.dependencies]``
     values are inlined,
   - ``path = ...`` keys are dropped (the crate is resolved by version),
   - optional dependencies we never enable are stripped, and feature edges
     referencing anything that did not survive are scrubbed,
   - unsupported platform target tables can be dropped (``keep_targets``),
   - dev-dependencies and the ``[workspace]``/``[patch]``/``[lints]`` tables
     are removed, as are ``[[bin]]``/``[[example]]`` targets.

Special cases are declared per spec (``build_script`` replacement,
``prune``d files, the ``windows`` crate's feature-closure module prune).

Checksum note: path dependencies carry no registry checksums, so no
``.cargo-checksum.json`` is needed. Cargo.lock entries for these crates are
likewise checksum-free and remain fully reproducible.

Usage:  python3 scripts/vendor_deps.py [--force]
"""

from __future__ import annotations

import argparse
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
THIRD_PARTY = ROOT / "third_party"

WINDOWS_RS_SHA = "4113a57c55398ad539ac04bfb729c3aa960684b6"

# Features CPAL enables on the `windows` crate (its WASAPI backend). The
# vendored `windows` source is pruned to the module closure of these
# features (83 MB -> ~15 MB); the feature table is left intact.
CPAL_WINDOWS_FEATURES = [
    "Win32_Media",
    "Win32_Media_Audio",
    "Win32_Foundation",
    "Win32_Devices_Properties",
    "Win32_Media_KernelStreaming",
    "Win32_System_Com_StructuredStorage",
    "Win32_System_Threading",
    "Win32_System_Performance",
    "Win32_Security",
    "Win32_System_SystemServices",
    "Win32_System_Variant",
    "Win32_Media_Multimedia",
    "Win32_UI_Shell_PropertiesSystem",
]

# Features Phase 6 (focus tracking + text injection) enables on the `windows`
# crate: window/focus enumeration and styles, SendInput, clipboard access,
# and memory helpers for clipboard payloads (plus the loader for window-class
# registration). Win32_Graphics_Gdi is required because WNDCLASSW (window
# class registration) carries a Gdi::HBRUSH field and is gated on it; RichEdit
# controls are supported as injection *targets* by class name only, so the
# RichEdit feature is intentionally not enabled.
INJECTION_WINDOWS_FEATURES = [
    "Win32_UI_WindowsAndMessaging",
    "Win32_UI_Input_KeyboardAndMouse",
    "Win32_UI_Controls",
    "Win32_System_DataExchange",
    "Win32_System_Memory",
    "Win32_System_LibraryLoader",
    "Win32_System_Threading",
    "Win32_Security",
    "Win32_Graphics_Gdi",
    # Step 2 (window/injection safety): UI Automation focused-element
    # inspection (IUIAutomation::GetFocusedElement, IsPassword, Value/Text
    # patterns) and the COM runtime it needs (CoInitializeEx /
    # CoCreateInstance), plus GetTickCount to order GetLastInputInfo
    # against Sones' own SendInput (explicit-click re-binding).
    "Win32_UI_Accessibility",
    "Win32_System_Com",
    "Win32_System_Ole",
    "Win32_System_Variant",
    "Win32_System_SystemInformation",
]

ALL_WINDOWS_FEATURES = list(dict.fromkeys(CPAL_WINDOWS_FEATURES + INJECTION_WINDOWS_FEATURES))

ALSA_SYS_BUILD_RS = """\
// Vendored build script (scripts/vendor_deps.py): upstream probes
// pkg-config for alsa and panics when the tool or headers are missing; the
// only build output we need is the link directive (bindings are
// pre-generated in src/generated.rs).
fn main() {
    println!("cargo:rustc-link-lib=asound");
}
"""

# Each spec: dest dir name + GitHub repo + ref (tag or 40-hex commit).
# Optional keys:
#   package      - [package].name if it differs from the dest dir
#   subdir       - crate location inside the repo tarball
#   prune        - files/dirs removed after copy
#   keep_targets - keep only [target.<cfg>] tables whose cfg mentions one
#   drop_build_deps - delete [build-dependencies] wholesale
#   build_script - replacement build.rs text
#   windows_modules - prune src/Windows to this feature closure
SPECS: list[dict] = [
    # --- structured logging (tracing) ------------------------------------
    # `attributes` (#[instrument]) is intentionally NOT enabled: it pulled
    # tracing-attributes -> syn 2 while serde_derive/thiserror-impl need
    # syn 3 (both majors now coexist via a second `[patch]` entry, but the
    # event/span macros do not need the attribute proc-macro). The
    # event/span macros (info!/warn!/debug!/trace!/error!/span!) suffice.
    {"name": "tracing", "repo": "tokio-rs/tracing", "ref": "tracing-0.1.44"},
    {"name": "tracing-core", "repo": "tokio-rs/tracing", "ref": "tracing-core-0.1.36"},
    {"name": "tracing-subscriber", "repo": "tokio-rs/tracing", "ref": "tracing-subscriber-0.3.23"},
    {"name": "pin-project-lite", "repo": "taiki-e/pin-project-lite", "ref": "v0.2.19"},
    {"name": "sharded-slab", "repo": "hawkw/sharded-slab", "ref": "v0.1.7"},
    {"name": "lazy_static", "repo": "rust-lang-nursery/lazy-static.rs", "ref": "1.5.0"},
    {"name": "once_cell", "repo": "matklad/once_cell", "ref": "v1.21.4"},
    {"name": "thread_local", "repo": "Amanieu/thread_local-rs", "ref": "v1.1.10"},
    {"name": "cfg-if", "repo": "rust-lang/cfg-if", "ref": "v1.0.5"},
    # --- config (serde + toml) ------------------------------------------
    {"name": "serde", "repo": "serde-rs/serde", "ref": "v1.0.229"},
    {"name": "serde_core", "repo": "serde-rs/serde", "ref": "v1.0.229"},
    {"name": "serde_derive", "repo": "serde-rs/serde", "ref": "v1.0.229"},
    {"name": "toml", "repo": "toml-rs/toml", "ref": "v0.25.21"},
    {"name": "toml_parser", "repo": "toml-rs/toml", "ref": "v0.25.21"},
    {"name": "toml_writer", "repo": "toml-rs/toml", "ref": "v0.25.21"},
    {"name": "toml_datetime", "repo": "toml-rs/toml", "ref": "v0.25.21"},
    {"name": "serde_spanned", "repo": "toml-rs/toml", "ref": "v0.25.21"},
    {"name": "winnow", "repo": "winnow-rs/winnow", "ref": "v1.0.5"},
    # --- error handling (thiserror) -------------------------------------
    {"name": "thiserror", "repo": "dtolnay/thiserror", "ref": "2.0.21"},
    {"name": "thiserror-impl", "repo": "dtolnay/thiserror", "ref": "2.0.21"},
    # --- proc-macro plumbing --------------------------------------------
    # syn 3 serves thiserror-impl/serde_derive; syn 2.0.119 serves
    # windows-implement/windows-interface (Phase 2 capture stack). Both
    # majors coexist via two `[patch]` entries (`syn` + `syn-2` with
    # `package = "syn"`).
    {"name": "syn", "repo": "dtolnay/syn", "ref": "3.0.10"},
    {"name": "syn2", "package": "syn", "repo": "dtolnay/syn", "ref": "2.0.119"},
    {"name": "quote", "repo": "dtolnay/quote", "ref": "1.0.47"},
    {"name": "proc-macro2", "repo": "dtolnay/proc-macro2", "ref": "1.0.107"},
    {"name": "unicode-ident", "repo": "dtolnay/unicode-ident", "ref": "1.0.27"},
    # --- Phase 5: Unicode normalization (deterministic text) ------------
    # UAX #15 NFKC for the normalize stage (same algorithm the reference
    # Python implementation gets from `unicodedata.normalize`). MIT/Apache-2.0.
    {"name": "unicode-normalization", "repo": "unicode-rs/unicode-normalization", "ref": "v0.1.24"},
    # unicode-normalization's only dependency (tiny dynamic vectors for the
    # decomposition tables). MIT/Apache-2.0.
    {"name": "tinyvec", "repo": "Lokathor/tinyvec", "ref": "v1.13.3",
     "prune": ["tests", ".github"]},
    # --- Step 1: overlap-aware terminology matcher ----------------------
    # Aho-Corasick automaton for processing/fst.rs (all candidate matches,
    # then filter, then choose). Unlicense/MIT. Built with default features
    # off (`std` only), so its optional memchr/log deps are stripped.
    {"name": "aho-corasick", "repo": "BurntSushi/aho-corasick", "ref": "1.1.4",
     "prune": ["fuzz", "benchmarks", ".github", "aho-corasick-debug"]},
    # --- ASR engine (GPL-3.0-or-later! see src/license/mod.rs) ----------
    # Pinned by commit SHA (no tagged releases).
    {"name": "tinyasr", "repo": "dkaraush/tinyasr", "ref": "8ca4715e57fce38e7e48a3fc2558776dd29b1d53"},
    # --- Phase 2: native capture (CPAL + WASAPI) ------------------------
    {"name": "cpal", "repo": "RustAudio/cpal", "ref": "v0.18.2",
     "keep_targets": ['target_os = "windows"', 'target_os = "linux"'],
     "prune": ["examples", "benches", "tests", ".github", "assets"]},
    {"name": "dasp_sample", "repo": "RustAudio/dasp",
     "ref": "d0892971a3b72dee9b3ff0d16f94b0962605e858", "subdir": "dasp_sample",
     "copy_from_root": {"LICENSE-APACHE": "LICENSE-APACHE", "LICENSE-MIT": "LICENSE-MIT"}},
    # alsa 0.11.0 (cpal's pin) predates any v0.11 tag in diwic/alsa-rs;
    # pinned by the commit whose root manifest says version 0.11.0.
    {"name": "alsa", "repo": "diwic/alsa-rs",
     "ref": "5a7caec6be40909bc4d26dcbe8348e395a1c0e23",
     "prune": ["examples", "synth-example", ".github"]},
    {"name": "alsa-sys", "repo": "diwic/alsa-sys", "ref": "v0.4.0",
     "drop_build_deps": True,
     "build_script": ALSA_SYS_BUILD_RS,
     "prune": ["regenerate_bindings.rs", "regenerate_bindings.sh", "wrapper.h", ".github"]},
    {"name": "libc", "repo": "rust-lang/libc", "ref": "0.2.191",
     "prune": ["libc-test", "ci", "fuzz", ".github"]},
    {"name": "bitflags", "repo": "bitflags/bitflags", "ref": "2.13.2",
     "prune": ["tests", ".github"]},
    # --- Phase 2: windows-rs family (cpal WASAPI backend) ---------------
    # windows 0.62.0: the version line cpal 0.18.2 targets. (0.62.2 in this
    # repo restructured every Win32 feature/module name and was evidently
    # yanked — the restructure shipped as 0.100.x instead; cpal's
    # "Win32_*" features match 0.62.0 only.)
    {"name": "windows", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/windows", "windows_modules": ALL_WINDOWS_FEATURES,
     "prune": [".github"]},
    {"name": "windows-core", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/core", "prune": [".github"]},
    {"name": "windows-collections", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/collections", "prune": [".github"]},
    {"name": "windows-future", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/future", "prune": [".github"]},
    {"name": "windows-numerics", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/numerics", "prune": [".github"]},
    {"name": "windows-threading", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/threading", "prune": [".github"]},
    {"name": "windows-link", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/link", "prune": [".github"]},
    {"name": "windows-result", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/result", "prune": [".github"]},
    {"name": "windows-strings", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/strings", "prune": [".github"]},
    {"name": "windows-implement", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/implement", "prune": [".github"]},
    {"name": "windows-interface", "repo": "microsoft/windows-rs", "ref": WINDOWS_RS_SHA,
     "subdir": "crates/libs/interface", "prune": [".github"]},
]

# Optional dependencies that must survive the manifest rewrite because our
# feature selection activates them. Every other optional dependency (and the
# feature edges that mention it) is stripped.
KEEP_OPTIONAL: dict[str, set[str]] = {
    "tracing": set(),
    "tracing-core": {"once_cell"},
    "tracing-subscriber": {"sharded-slab", "thread_local"},
    "pin-project-lite": set(),
    "sharded-slab": set(),
    "lazy_static": set(),
    "once_cell": set(),
    "thread_local": set(),
    "cfg-if": set(),
    "serde": {"serde_derive"},
    "serde_core": set(),
    "serde_derive": set(),
    "toml": {"serde_core", "toml_parser", "toml_writer", "winnow"},
    "toml_parser": {"winnow", "memchr"},
    "toml_writer": {"memchr"},
    "toml_datetime": {"serde", "serde_core", "serde_spanned"},
    "serde_spanned": {"serde", "serde_core"},
    "winnow": set(),
    "thiserror": set(),
    "thiserror-impl": set(),
    "syn": {"proc-macro2", "quote", "unicode-ident"},
    "syn2": {"proc-macro2", "quote", "unicode-ident"},
    "quote": {"proc-macro2", "unicode-ident"},
    "proc-macro2": {"unicode-ident"},
    "unicode-ident": set(),
    "tinyasr": set(),
    "aho-corasick": set(),
    # Phase 2: every cpal optional backend (jack, pipewire, pulseaudio,
    # ASIO, wasm, realtime scheduling) is off; we use the platform default
    # host only (WASAPI on Windows, ALSA on Linux).
    "cpal": set(),
    "dasp_sample": set(),
    "alsa": set(),
    "alsa-sys": set(),
    "libc": set(),
    "bitflags": set(),
    # windows-core's proc-macros feature (windows default) activates these.
    "windows": set(),
    "windows-core": {"windows-implement", "windows-interface"},
    "windows-collections": set(),
    "windows-future": set(),
    "windows-numerics": set(),
    "windows-reference": set(),
    "windows-time": set(),
    "windows-threading": set(),
    "windows-link": set(),
    "windows-result": set(),
    "windows-strings": set(),
    "windows-implement": set(),
    "windows-interface": set(),
}

# Tables that never belong to a vendored library crate.
DROP_TABLES = {"workspace", "patch", "lints", "cargo-udeps", "badges"}
DROP_KEYS = {"dev-dependencies", "workspace.dependencies", "workspace.package", "workspace.lints"}

# Directories inside a vendored crate that are runtime data or build
# artifacts (not needed to compile the library), removed after copy.
PRUNE_DIRS: dict[str, list[str]] = {
    # Model files (~1.6 GB) and prebuilt wasm are runtime assets fetched at
    # deployment time; they are not build inputs. LICENSE stays.
    "tinyasr": ["models", "web", "target"],
    # Benchmark corpora / doc assets / fuzz fixtures: not build inputs.
    "winnow": ["assets", "third_party"],
}


def log(msg: str) -> None:
    print(f"[vendor] {msg}", file=sys.stderr)


def fetch_tarball(repo: str, ref: str, dest: Path) -> None:
    url = (
        f"https://codeload.github.com/{repo}/tar.gz/{ref}"
        if re.fullmatch(r"[0-9a-f]{7,40}", ref)
        else f"https://codeload.github.com/{repo}/tar.gz/refs/tags/{ref}"
    )
    log(f"fetch {repo}@{ref}")
    subprocess.run(["curl", "-sL", "--max-time", "600", url, "-o", str(dest)], check=True)
    if not tarfile.is_tarfile(dest):
        raise RuntimeError(f"not a tarball: {url}")


def _tar_extract(tar: tarfile.TarFile, member: str | None, dest: Path) -> None:
    """tar.extract(all) with the Python 3.12+ `filter` argument when
    available (defends against path traversal; tarballs are pinned GitHub
    archives)."""
    try:
        if member is None:
            tar.extractall(dest, filter="data")
        else:
            tar.extract(member, dest, filter="data")
    except TypeError:
        if member is None:
            tar.extractall(dest)
        else:
            tar.extract(member, dest)


def extract_tarball(tarball: Path, dest: Path, subdir: str | None) -> Path:
    """Extract the tarball; when `subdir` is set only that subtree. Returns
    the repo top-level directory inside `dest`."""
    with tarfile.open(tarball) as tar:
        names = tar.getnames()
        top = names[0].split("/")[0]
        if subdir:
            prefix = f"{top}/{subdir}"
            members = [n for n in names if n == prefix or n.startswith(prefix + "/")]
            # The repo-root manifest carries [workspace.package] /
            # [workspace.dependencies] used by the member manifests.
            members.append(f"{top}/Cargo.toml")
            if not any(n.startswith(prefix) for n in members):
                raise RuntimeError(f"subdir {subdir} not in {tarball}")
            for name in members:
                if name in names:
                    _tar_extract(tar, name, dest)
        else:
            _tar_extract(tar, None, dest)
    return dest / top


def find_member(root: Path, crate: str) -> Path:
    """Directory holding the Cargo.toml whose [package].name == crate."""
    matches = []
    for manifest in root.rglob("Cargo.toml"):
        try:
            data = tomllib.loads(manifest.read_text(encoding="utf-8"))
        except Exception:
            continue
        if data.get("package", {}).get("name") == crate:
            matches.append(manifest.parent)
    if not matches:
        raise RuntimeError(f"crate `{crate}` not found under {root}")
    # Prefer the shortest path (repo root or a top-level member).
    matches.sort(key=lambda p: len(p.parts))
    return matches[0]


def expand(value, workspace_pkg: dict, key: str):
    """Resolve `x.workspace = true` inheritance for package fields."""
    if isinstance(value, dict) and value.get("workspace") is True:
        if key not in workspace_pkg:
            raise RuntimeError(f"workspace.package missing `{key}`")
        return workspace_pkg[key]
    return value


def rewrite_deps(section: dict, workspace_deps: dict, crate: str) -> dict:
    out = {}
    for name, spec in section.items():
        if isinstance(spec, dict) and spec.get("workspace") is True:
            base = dict(workspace_deps.get(name, {}))
            extra = {k: v for k, v in spec.items() if k != "workspace"}
            spec = {**base, **extra}
        if isinstance(spec, dict):
            spec = {k: v for k, v in spec.items() if k != "path"}
            if "version" not in spec and "git" not in spec:
                # A workspace dep without a version (pure path dep inside
                # the upstream repo) has no crates.io version to match.
                log(f"  WARNING: {crate}: dep `{name}` has no version after rewrite")
        out[name] = spec
    return out


def strip_optional_deps(data: dict, crate: str) -> dict:
    """Drop optional dependencies we never enable, and scrub feature edges
    that reference anything that did not survive (bare name, `dep:name`,
    `name/feat`, `name?/feat`) — including dangling dev-dependency refs."""
    keep = KEEP_OPTIONAL.get(crate, set())
    for table in ("dependencies", "build-dependencies"):
        section = data.get(table, {})
        for name, spec in list(section.items()):
            if isinstance(spec, dict) and spec.get("optional") and name not in keep:
                del section[name]
    for cfg_tables in data.get("target", {}).values():
        for sub in ("dependencies", "build-dependencies"):
            section = cfg_tables.get(sub, {})
            for name, spec in list(section.items()):
                if isinstance(spec, dict) and spec.get("optional") and name not in keep:
                    del section[name]

    # Present dependency names across all kept tables (after stripping).
    present: set[str] = set()
    for table in ("dependencies", "build-dependencies"):
        present.update(data.get(table, {}).keys())
    for cfg_tables in data.get("target", {}).values():
        for sub in ("dependencies", "build-dependencies"):
            present.update(cfg_tables.get(sub, {}).keys())

    features = data.get("features", {})
    feature_names = set(features)

    def ref_base(item: str) -> tuple[str, bool]:
        """(referenced name, is dependency-style reference)."""
        dep_style = item.startswith("dep:") or "/" in item or "?" in item
        base = item.split("?", 1)[0]
        base = base.removeprefix("dep:").split("/", 1)[0]
        return base, dep_style

    scrubbed: dict[str, list[str]] = {}
    for fname, items in features.items():
        new_items = []
        for item in items if isinstance(items, list) else [items]:
            base, dep_style = ref_base(item)
            if dep_style:
                # `dep:x`, `x/feat`, `x?/feat`: keep only if x survived.
                if base in present:
                    new_items.append(item)
            elif base in feature_names or base in present:
                # Bare name enabling a feature or an optional dependency.
                new_items.append(item)
            # else: dangling reference — remove it.
        scrubbed[fname] = new_items
    data["features"] = scrubbed
    return data


def prune_windows_modules(crate_dir: Path, base_features: list[str]) -> None:
    """Keep only the src/Windows modules reachable from `base_features`
    (plus all their feature-name prefixes, i.e. parent namespaces) and
    delete every other namespace directory. The [features] table is left
    intact; cfg-gated module declarations for deleted directories are never
    enabled in this build and are not resolved by rustc."""
    manifest = tomllib.loads((crate_dir / "Cargo.toml").read_text(encoding="utf-8"))
    features = manifest.get("features", {})

    keep: set[str] = set()
    stack = list(base_features)
    while stack:
        f = stack.pop()
        if f in keep:
            continue
        keep.add(f)
        # Parent namespaces: `Win32_Media_Audio` implies `Win32_Media`, `Win32`.
        parts = f.split("_")
        for i in range(1, len(parts)):
            stack.append("_".join(parts[:i]))
        for item in features.get(f, []):
            if not isinstance(item, str):
                continue
            base = item.split("?", 1)[0].removeprefix("dep:").split("/", 1)[0]
            if base in features:
                stack.append(base)

    root = crate_dir / "src" / "Windows"

    def visit(dirpath: Path) -> None:
        modrs = dirpath / "mod.rs"
        text = modrs.read_text(encoding="utf-8")
        decls = re.findall(
            r'#\[cfg\(feature = "([^"]+)"\)\]\s*\n\s*pub mod (\w+);', text
        )
        for feat, name in decls:
            for candidate in (dirpath / name, dirpath / f"{name}.rs"):
                if not candidate.exists():
                    continue
                if feat in keep:
                    if candidate.is_dir():
                        visit(candidate)
                else:
                    if candidate.is_dir():
                        shutil.rmtree(candidate)
                    else:
                        candidate.unlink()
                break

    visit(root)
    log(f"  pruned windows modules to {len(keep)} features")


def rewrite_manifest(manifest_path: Path, crate: str, root_data: dict, spec: dict) -> None:
    data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    # `[workspace.package]` / `[workspace.dependencies]` live in the
    # repo-root manifest; fall back to the crate's own manifest for
    # single-crate repos.
    workspace = root_data.get("workspace", {})
    workspace_pkg = workspace.get("package", {})
    workspace_deps = workspace.get("dependencies", {})

    keep_targets = spec.get("keep_targets")
    if keep_targets and "target" in data:
        data["target"] = {
            k: v
            for k, v in data["target"].items()
            if any(sub in k for sub in keep_targets)
        }

    if spec.get("drop_build_deps"):
        data.pop("build-dependencies", None)

    data = strip_optional_deps(data, crate)

    lines: list[str] = []
    lines.append("# Vendored by scripts/vendor_deps.py — do not edit by hand.")
    lines.append("[package]")
    pkg = data.get("package", {})
    for key in ("name", "version", "edition", "rust-version", "license", "description"):
        if key in pkg:
            value = expand(pkg[key], workspace_pkg, key)
            lines.append(f"{key} = {toml_value(str(value))}")
    if "build" in pkg:
        lines.append(f'build = {toml_value(pkg["build"])}')
    if "links" in pkg:
        lines.append(f'links = {toml_value(pkg["links"])}')
    lines.append("")

    # [lib] carries load-bearing keys such as `proc-macro = true`.
    if "lib" in data:
        lines.append("[lib]")
        for key, value in data["lib"].items():
            lines.append(f"{key} = {toml_value(value)}")
        lines.append("")

    for table in ("features",):
        if table in data:
            lines.append(f"[{table}]")
            for name, value in data[table].items():
                lines.append(f"{name} = {toml_array(value)}")
            lines.append("")

    for table in ("dependencies", "build-dependencies"):
        if table in data:
            lines.append(f"[{table}]")
            for name, spec2 in rewrite_deps(data[table], workspace_deps, crate).items():
                lines.append(f"{name} = {toml_value(spec2)}")
            lines.append("")

    # Target-specific dependencies: [target.'cfg(...)'.dependencies] parses
    # as nested tables: data["target"]["cfg(...)"]["dependencies"].
    for cfg_name, cfg_tables in data.get("target", {}).items():
        for sub, subval in cfg_tables.items():
            if sub in ("dependencies", "build-dependencies") and isinstance(subval, dict):
                lines.append(f"[target.{toml_value(cfg_name)}.{sub}]")
                for name, spec2 in rewrite_deps(subval, workspace_deps, crate).items():
                    lines.append(f"{name} = {toml_value(spec2)}")
                lines.append("")

    manifest_path.write_text("\n".join(lines).rstrip() + "\n", encoding="utf-8")


def toml_value(v) -> str:
    import json

    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return str(v)
    if isinstance(v, str):
        return json.dumps(v)
    if isinstance(v, list):
        return toml_array(v)
    if isinstance(v, dict):
        inner = ", ".join(f"{k} = {toml_value(val)}" for k, val in v.items())
        return "{ " + inner + " }"
    raise RuntimeError(f"unsupported TOML value: {v!r}")


def toml_array(v) -> str:
    import json

    if isinstance(v, list):
        return "[" + ", ".join(json.dumps(x) if isinstance(x, str) else toml_value(x) for x in v) + "]"
    return toml_value(v)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--force", action="store_true", help="re-vendor existing crates")
    ap.add_argument("--only", help="vendor a single crate by dest name")
    args = ap.parse_args()

    THIRD_PARTY.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        cache: dict[tuple[str, str], Path] = {}

        extracted: dict[tuple[str, str, str | None], Path] = {}

        def root_for(repo: str, ref: str, subdir: str | None) -> Path:
            key = (repo, ref, subdir)
            if key not in extracted:
                tarball = tmp / (repo.replace("/", "_") + ".tgz")
                if not tarball.exists():
                    fetch_tarball(repo, ref, tarball)
                extracted[key] = extract_tarball(tarball, tmp / f"ex_{len(extracted)}", subdir)
                log(f"extract {repo}@{ref} subdir={subdir}")
            return extracted[key]

        for spec in SPECS:
            crate = spec["name"]
            package = spec.get("package", crate)
            dest = THIRD_PARTY / crate
            if args.only and crate != args.only:
                continue
            if dest.exists() and not args.force:
                log(f"skip {crate} (exists)")
                continue
            repo, ref = spec["repo"], spec["ref"]
            top = root_for(repo, ref, spec.get("subdir"))
            if spec.get("subdir"):
                member = top / spec["subdir"]
            else:
                member = find_member(top, package)
            # Repo-root manifest for workspace tables: walk up from member
            # to the extraction top (workspace inheritance only applies to
            # workspace members; the extraction top is the repo root).
            root_manifest = top / "Cargo.toml"
            root_data = tomllib.loads(root_manifest.read_text(encoding="utf-8")) if root_manifest.exists() else {}
            if dest.exists():
                shutil.rmtree(dest)
            # Drop symlinks that escape the member (e.g. shared LICENSE
            # links at a repo root); `copy_from_root` restores what matters.
            for victim in member.rglob("*"):
                if victim.is_symlink():
                    victim.unlink()
            shutil.copytree(member, dest)
            for src_name, dst_name in spec.get("copy_from_root", {}).items():
                src = top / src_name
                if src.exists():
                    shutil.copy(src, dest / dst_name)
            for prune in PRUNE_DIRS.get(crate, []) + spec.get("prune", []):
                target = dest / prune
                if target.is_dir():
                    shutil.rmtree(target, ignore_errors=True)
                elif target.exists():
                    target.unlink()
            if spec.get("build_script"):
                (dest / "build.rs").write_text(spec["build_script"], encoding="utf-8")
            if spec.get("windows_modules"):
                prune_windows_modules(dest, spec["windows_modules"])
            rewrite_manifest(dest / "Cargo.toml", package, root_data, spec)
            log(f"vendored {crate} -> third_party/{crate} ({repo}@{ref})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
