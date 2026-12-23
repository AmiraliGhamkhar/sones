#!/usr/bin/env python3
"""Fail-closed Windows packaging driver; never downloads or signs artifacts."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath, PureWindowsPath
import platform
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_APPROVAL = ROOT / "packaging" / "release-approval.toml"
MANIFEST = ROOT / "packaging" / "assets" / "manifest.json"
TARGET = "x86_64-pc-windows-msvc"


class GateError(RuntimeError):
    pass


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def checked_evidence(section: dict, name: str) -> None:
    if section.get("status") != "approved":
        raise GateError(f"{name} gate is not approved (status={section.get('status')!r})")
    for key in ("owner", "approved_utc", "evidence_file", "evidence_sha256"):
        if not section.get(key):
            raise GateError(f"{name} gate missing {key}")
    path = (ROOT / section["evidence_file"]).resolve()
    if not path.is_relative_to(ROOT) or not path.is_file():
        raise GateError(f"{name} evidence file missing or outside repository")
    expected = section["evidence_sha256"].lower()
    if len(expected) != 64 or sha256(path) != expected:
        raise GateError(f"{name} evidence SHA-256 mismatch")


def current_dependency_inventory() -> dict[tuple[str, str], tuple[str | None, str | None, str | None, list[str]]]:
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    vendored: dict[tuple[str, str], tuple[Path, dict]] = {}
    for cargo_toml in (ROOT / "third_party").glob("*/Cargo.toml"):
        metadata = tomllib.loads(cargo_toml.read_text(encoding="utf-8")).get("package", {})
        key = (metadata.get("name", ""), metadata.get("version", ""))
        vendored[key] = (cargo_toml.parent, metadata)
    current = {}
    for package in lock["package"]:
        name, version = package["name"], package["version"]
        match = vendored.get((name, version))
        vendor_dir, metadata = match if match else (None, {})
        texts = []
        if vendor_dir:
            for item in vendor_dir.iterdir():
                if item.is_file() and item.name.lower().startswith(("license", "copying", "notice")):
                    texts.append(item.relative_to(ROOT).as_posix())
        current[(name, version)] = (
            vendor_dir.relative_to(ROOT).as_posix() if vendor_dir else None,
            metadata.get("license"), metadata.get("license-file"), sorted(texts),
        )
    return current


def load_and_check() -> list[tuple[str, Path, str]]:
    approval_path = Path(os.environ.get("SONES_RELEASE_APPROVAL", DEFAULT_APPROVAL)).resolve()
    if not approval_path.is_relative_to(ROOT) or not approval_path.is_file():
        raise GateError("approval record must exist inside the repository")
    approvals = tomllib.loads(approval_path.read_text(encoding="utf-8"))
    for gate in ("licensing", "product", "installer_tool"):
        checked_evidence(approvals.get(gate, {}), gate)

    notices = (ROOT / "packaging" / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8")
    if "RELEASE BLOCKED" in notices:
        raise GateError("third-party notice placeholder has not been replaced by the reviewed release notices")
    dependency_manifest = json.loads((ROOT / "packaging" / "dependency-license-manifest.json").read_text(encoding="utf-8"))
    current_dependencies = current_dependency_inventory()
    recorded_dependencies = {}
    for package in dependency_manifest.get("packages", []):
        key = (package.get("name"), package.get("version"))
        recorded_dependencies[key] = (
            package.get("vendor_path"), package.get("license_expression"), package.get("license_file"),
            sorted(package.get("license_text_files", [])),
        )
    if current_dependencies != recorded_dependencies:
        raise GateError("dependency/license inventory is stale against Cargo.lock or vendored metadata")
    if dependency_manifest.get("status") != "approved" or any(
        package.get("review_status") != "approved" for package in dependency_manifest.get("packages", [])
    ):
        raise GateError("dependency/license inventory is not reviewed and approved")

    raw = json.loads(MANIFEST.read_text(encoding="utf-8"))
    if raw.get("schema_version") != 1 or raw.get("status") != "approved":
        raise GateError("asset manifest is not approved; complete asset/license inventory first")
    entries = raw.get("assets")
    if not isinstance(entries, list) or not entries:
        raise GateError("asset manifest is empty; refusing an incomplete package")
    asset_root = (ROOT / "packaging" / raw.get("asset_root", "")).resolve()
    if not asset_root.is_relative_to((ROOT / "packaging").resolve()):
        raise GateError("asset_root must stay inside packaging/")
    result = []
    seen: set[str] = set()
    for entry in entries:
        rel = entry.get("path", "")
        digest = entry.get("sha256", "").lower()
        posix = PurePosixPath(rel)
        windows = PureWindowsPath(rel)
        if (not rel or not posix.parts or posix.as_posix() != rel
                or posix.is_absolute() or windows.is_absolute() or windows.drive
                or ".." in posix.parts or "\\" in rel or ":" in rel):
            raise GateError(f"invalid asset path: {rel!r}")
        invalid_windows = set('<>\"|?*')
        device_names = {"CON", "PRN", "AUX", "NUL"} | {f"COM{i}" for i in range(1, 10)} | {f"LPT{i}" for i in range(1, 10)}
        for part in posix.parts:
            if part.endswith((" ", ".")) or any(char in invalid_windows for char in part) or part.split(".")[0].upper() in device_names:
                raise GateError(f"asset path contains a Windows-invalid component: {rel!r}")
        reserved = {"sones.exe", "sones-cli.exe", "assets-manifest.json", "THIRD-PARTY-NOTICES.txt", "dependency-license-manifest.json", "licenses"}
        if posix.parts[0].casefold() in {name.casefold() for name in reserved}:
            raise GateError(f"asset path collides with reserved package content: {rel!r}")
        if rel.casefold() in {path.casefold() for path in seen}:
            raise GateError(f"duplicate asset path: {rel}")
        seen.add(rel)
        path = (asset_root / Path(*posix.parts)).resolve()
        if not path.is_relative_to(asset_root) or not path.is_file():
            raise GateError(f"required asset is missing or escapes asset root: {rel}")
        if len(digest) != 64 or sha256(path) != digest:
            raise GateError(f"asset SHA-256 mismatch: {rel}")
        result.append((rel, path, digest))
    return result


def run_build(entries: list[tuple[str, Path, str]]) -> None:
    if os.name != "nt":
        raise GateError("release build must run on Windows; only gate checks run cross-platform")
    if shutil.which("cargo") is None:
        raise GateError("cargo not found")
    if platform.machine().lower() not in ("amd64", "x86_64"):
        raise GateError("build host must be x64")
    iscc = os.environ.get("ISCC") or shutil.which("ISCC.exe") or shutil.which("ISCC")
    if not iscc or not Path(iscc).is_file():
        raise GateError("ISCC not found; set ISCC to the approved Inno Setup compiler")

    dist = ROOT / "dist" / "windows"
    stage = dist / "stage"
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)
    try:
        approval_path = Path(os.environ.get("SONES_RELEASE_APPROVAL", DEFAULT_APPROVAL)).resolve()
        expected_is_version = tomllib.loads(approval_path.read_text(encoding="utf-8"))["installer_tool"].get("compiler_version")
        if not expected_is_version:
            raise GateError("approved Inno Setup compiler_version is not pinned")
        ps = shutil.which("powershell.exe") or shutil.which("powershell")
        if not ps:
            raise GateError("PowerShell is required to verify the ISCC executable version")
        version_env = os.environ.copy()
        version_env["SONES_ISCC_PATH"] = str(iscc)
        version_result = subprocess.run(
            [ps, "-NoProfile", "-Command", "(Get-Item -LiteralPath $env:SONES_ISCC_PATH).VersionInfo.ProductVersion"],
            cwd=ROOT, check=True, capture_output=True, text=True, env=version_env,
        )
        if version_result.stdout.strip() != expected_is_version:
            raise GateError(f"ISCC version {version_result.stdout.strip()!r} does not match approved {expected_is_version!r}")

        subprocess.run(["cargo", "build", "--offline", "--locked", "--release", "--target", TARGET, "--features", "cpal"], cwd=ROOT, check=True)
        for name in ("sones.exe", "sones-cli.exe"):
            exe = ROOT / "target" / TARGET / "release" / name
            if not exe.is_file():
                raise GateError(f"expected release executable missing: {exe}")
            shutil.copy2(exe, stage / name)
        for rel, path, digest in entries:
            # Keep the manifest's relative paths intact: the app's defaults
            # resolve model assets as ./models/... from its install directory.
            dest = stage / Path(*PurePosixPath(rel).parts)
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, dest)
            if sha256(dest) != digest:
                raise GateError(f"staged asset failed SHA-256 verification: {rel}")
        release_manifest = {
            "schema_version": 1,
            "assets": [{"path": rel, "sha256": digest} for rel, _, digest in entries],
        }
        (stage / "assets-manifest.json").write_text(json.dumps(release_manifest, indent=2) + "\n", encoding="utf-8")
        (stage / "THIRD-PARTY-NOTICES.txt").write_text(
            (ROOT / "packaging" / "THIRD-PARTY-NOTICES.txt").read_text(encoding="utf-8"), encoding="utf-8"
        )
        shutil.copy2(ROOT / "packaging" / "dependency-license-manifest.json", stage / "dependency-license-manifest.json")
        # Preserve all vendored license-named texts in the installed package;
        # this is deliberately additive and does not itself satisfy any legal
        # notice/source obligation or override the approval gate.
        legal_texts = set()
        for pattern in ("*/LICENSE*", "*/license*", "*/COPYING*", "*/copying*", "*/NOTICE*", "*/notice*"):
            legal_texts.update((ROOT / "third_party").glob(pattern))
        for license_file in sorted(legal_texts):
            destination = stage / "licenses" / "third_party" / license_file.parent.name / license_file.name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(license_file, destination)
        app_version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
        subprocess.run(
            [str(iscc), str(ROOT / "packaging" / "sones.iss"), f"/DStageDir={stage}", f"/DOutputDir={dist}", f"/DAppVersion={app_version}"],
            cwd=ROOT, check=True,
        )
        installers = list(dist.glob("*.exe"))
        if len(installers) != 1:
            raise GateError(f"expected exactly one installer output, found {len(installers)}")
        (dist / "SHA256SUMS.txt").write_text(f"{sha256(installers[0])}  {installers[0].name}\n", encoding="ascii")
    finally:
        if stage.exists():
            shutil.rmtree(stage)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--check-only", action="store_true")
    group.add_argument("--build", action="store_true")
    args = parser.parse_args()
    try:
        entries = load_and_check()
        print(f"Release gates passed; {len(entries)} assets verified.")
        if args.build:
            run_build(entries)
            print("Unsigned installer built. Verify/sign only under approved release procedure.")
        else:
            print("Check only: no binary or installer was built.")
        return 0
    except (GateError, OSError, ValueError, TypeError, KeyError, AttributeError, subprocess.CalledProcessError) as exc:
        print(f"RELEASE BLOCKED: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
