#!/usr/bin/env python3
"""Vendor Rust dependency sources from GitHub tags into third_party/.

Why this exists
---------------
This project is developed and built in environments where crates.io is not
reachable (see README "Offline dependency policy"). Every third-party crate
is therefore vendored as source from its official GitHub repository at an
exact tag, and wired in via ``[patch.crates-io]`` path entries in the root
``Cargo.toml``. ``cargo build --offline`` then works with zero network.

What it does
------------
For each entry of ``SPECS``:

1. downloads ``https://codeload.github.com/<repo>/tar.gz/refs/tags/<tag>``,
2. locates the workspace member (or repo root) that carries the crate,
3. copies it to ``third_party/<crate>/``,
4. rewrites its ``Cargo.toml`` to be self-contained:
   - workspace-inherited ``[workspace.package]`` fields are filled in,
   - ``[workspace.dependencies]`` entries are inlined,
   - ``path = ...`` keys are dropped (the crate is resolved by version),
   - dev-dependencies and the ``[workspace]``/``[patch]`` tables are removed.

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

# (crate name, GitHub repo, git tag). Multi-crate repositories are scanned
# for the member whose Cargo.toml declares `name = "<crate>"`.
SPECS: list[tuple[str, str, str]] = [
    # --- structured logging (tracing) ------------------------------------
    # `attributes` (#[instrument]) is intentionally NOT enabled: it pulls
    # tracing-attributes -> syn 2, while serde_derive/thiserror-impl need
    # syn 3 and `[patch]` can only supply one `syn`. The event/span macros
    # (info!/warn!/debug!/trace!/error!/span!) do not need it.
    ("tracing", "tokio-rs/tracing", "tracing-0.1.44"),
    ("tracing-core", "tokio-rs/tracing", "tracing-core-0.1.36"),
    ("tracing-subscriber", "tokio-rs/tracing", "tracing-subscriber-0.3.23"),
    ("pin-project-lite", "taiki-e/pin-project-lite", "v0.2.19"),
    ("sharded-slab", "hawkw/sharded-slab", "v0.1.7"),
    ("lazy_static", "rust-lang-nursery/lazy-static.rs", "1.5.0"),
    ("once_cell", "matklad/once_cell", "v1.21.4"),
    ("thread_local", "Amanieu/thread_local-rs", "v1.1.10"),
    ("cfg-if", "rust-lang/cfg-if", "v1.0.5"),
    # --- config (serde + toml) ------------------------------------------
    ("serde", "serde-rs/serde", "v1.0.229"),
    ("serde_core", "serde-rs/serde", "v1.0.229"),
    ("serde_derive", "serde-rs/serde", "v1.0.229"),
    ("toml", "toml-rs/toml", "v0.25.21"),
    ("toml_parser", "toml-rs/toml", "v0.25.21"),
    ("toml_writer", "toml-rs/toml", "v0.25.21"),
    ("toml_datetime", "toml-rs/toml", "v0.25.21"),
    ("serde_spanned", "toml-rs/toml", "v0.25.21"),
    ("winnow", "winnow-rs/winnow", "v1.0.5"),
    # --- error handling (thiserror) -------------------------------------
    ("thiserror", "dtolnay/thiserror", "2.0.21"),
    ("thiserror-impl", "dtolnay/thiserror", "2.0.21"),
    # --- proc-macro plumbing (syn stack) --------------------------------
    ("syn", "dtolnay/syn", "3.0.10"),
    ("quote", "dtolnay/quote", "1.0.47"),
    ("proc-macro2", "dtolnay/proc-macro2", "1.0.107"),
    ("unicode-ident", "dtolnay/unicode-ident", "1.0.27"),
    # --- ASR engine (GPL-3.0-or-later! see src/license/mod.rs) -----------
    # Pinned by commit SHA (no tagged releases).
    ("tinyasr", "dkaraush/tinyasr", "8ca4715e57fce38e7e48a3fc2558776dd29b1d53"),
]

# Optional dependencies that must survive the manifest rewrite because our
# feature selection activates them. Every other optional dependency (and the
# feature edges that mention it) is stripped, so unused extras (indexmap,
# terminal_size, anstream, ...) never need to exist — optional dependencies
# are still *resolved* by Cargo even when their features are off.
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
    "quote": {"proc-macro2", "unicode-ident"},
    "proc-macro2": {"unicode-ident"},
    "unicode-ident": set(),
    "tinyasr": set(),
}

# Tables that never belong to a vendored library crate.
DROP_TABLES = {"workspace", "patch", "lints", "cargo-udeps", "badges"}
DROP_KEYS = {"dev-dependencies", "workspace.dependencies", "workspace.package", "workspace.lints"}


# Directories inside a vendored crate that are runtime data or build artifacts
# (not needed to compile the library), removed after copy.
PRUNE_DIRS: dict[str, list[str]] = {
    # Model files (~1.6 GB) and prebuilt wasm are runtime assets fetched at
    # deployment time; they are not build inputs. LICENSE stays.
    "tinyasr": ["models", "web", "target"],
    # Benchmark corpora / doc assets / fuzz fixtures: not build inputs.
    "winnow": ["assets", "third_party"],
}


def log(msg: str) -> None:
    print(f"[vendor] {msg}", file=sys.stderr)


def fetch_tarball(repo: str, tag: str, dest: Path) -> None:
    # A 40-hex "tag" is treated as a commit SHA (unreleased pins).
    ref = tag if not re.fullmatch(r"[0-9a-f]{40}", tag) else tag
    url = f"https://codeload.github.com/{repo}/tar.gz/{ref}" if re.fullmatch(r"[0-9a-f]{40}", tag) \
        else f"https://codeload.github.com/{repo}/tar.gz/refs/tags/{tag}"
    log(f"fetch {repo}@{tag}")
    subprocess.run(["curl", "-sL", "--max-time", "300", url, "-o", str(dest)], check=True)
    if not tarfile.is_tarfile(dest):
        raise RuntimeError(f"not a tarball: {url}")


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


def expand(value, workspace_pkg: dict, workspace_deps: dict, key: str):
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
                # A workspace dep without a version (pure path dep inside the
                # upstream repo) has no crates.io version to match against.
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
            # else: dangling reference (e.g. a dropped dev-dependency such as
            # syn's `syn-test-suite`) — remove it.
        scrubbed[fname] = new_items
    data["features"] = scrubbed
    return data


def rewrite_manifest(manifest_path: Path, crate: str, root_data: dict) -> None:
    data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    # `[workspace.package]` / `[workspace.dependencies]` live in the repo-root
    # manifest; fall back to the crate's own manifest for single-crate repos.
    workspace = root_data.get("workspace", {})
    workspace_pkg = workspace.get("package", {})
    workspace_deps = workspace.get("dependencies", {})
    data = strip_optional_deps(data, crate)

    lines: list[str] = []
    lines.append("# Vendored by scripts/vendor_deps.py — do not edit by hand.")
    lines.append("[package]")
    pkg = data.get("package", {})
    for key in ("name", "version", "edition", "rust-version", "license", "description"):
        if key in pkg:
            value = expand(pkg[key], workspace_pkg, workspace_deps, key)
            lines.append(f"{key} = {toml_value(str(value))}")
    if "build" in pkg:
        lines.append(f'build = {toml_value(pkg["build"])}')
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
            for name, spec in rewrite_deps(data[table], workspace_deps, crate).items():
                lines.append(f"{name} = {toml_value(spec)}")
            lines.append("")

    # Target-specific dependencies: [target.'cfg(...)'.dependencies] parses as
    # nested tables: data["target"]["cfg(...)"]["dependencies"].
    for cfg_name, cfg_tables in data.get("target", {}).items():
        for sub, subval in cfg_tables.items():
            if sub in ("dependencies", "build-dependencies") and isinstance(subval, dict):
                lines.append(f'[target."{cfg_name}".{sub}]')
                for name, spec in rewrite_deps(subval, workspace_deps, crate).items():
                    lines.append(f"{name} = {toml_value(spec)}")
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
    args = ap.parse_args()

    THIRD_PARTY.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        for crate, repo, tag in SPECS:
            dest = THIRD_PARTY / crate
            if dest.exists() and not args.force:
                log(f"skip {crate} (exists)")
                continue
            tarball = tmp / f"{crate}.tgz"
            fetch_tarball(repo, tag, tarball)
            extract_dir = tmp / crate
            with tarfile.open(tarball) as tar:
                tar.extractall(extract_dir)
            roots = [p for p in extract_dir.iterdir() if p.is_dir()]
            member = find_member(roots[0], crate)
            root_manifest = roots[0] / "Cargo.toml"
            root_data = tomllib.loads(root_manifest.read_text(encoding="utf-8"))
            if dest.exists():
                shutil.rmtree(dest)
            shutil.copytree(member, dest)
            for prune in PRUNE_DIRS.get(crate, []):
                shutil.rmtree(dest / prune, ignore_errors=True)
            rewrite_manifest(dest / "Cargo.toml", crate, root_data)
            log(f"vendored {crate} -> third_party/{crate} ({repo}@{tag})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
