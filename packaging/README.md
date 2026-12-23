# Windows release packaging

## Installer built by CI and the Release workflow

At the owner's direction (2026-12-14) the release candidate ships an
**unsigned** Inno Setup installer next to the portable zip:

- `stage_package.ps1` stages the package folder (sones.exe, sones-cli.exe, `models/`,
  `LICENSE.txt`, `THIRD_PARTY_NOTICES.txt`, `SOURCE.txt`,
  `config.example.toml`, `README-fa.txt`) — the zip's content and the
  installer's payload.
- `build_installer.ps1` compiles `sones.iss` with ISCC (Inno Setup 6.3+/7,
  installed with Chocolatey on the runner if missing) into
  `sones-setup-<version>-x64.exe`.
- `smoke_installer.ps1` installs it silently (`/VERYSILENT /CURRENTUSER`),
  checks files, Start Menu shortcut and uninstall registration, runs the
  installed `sones-cli.exe` offline, then uninstalls silently and checks cleanup.

CI runs all three on every push/PR (artifact `sones-setup-windows-x64`);
`release.yml` runs them on a `v*` tag and attaches the installer, the zip,
the source archive and `SHA256SUMS.txt` to the draft release.

The installer defaults to a per-user install (`%LOCALAPPDATA%\Programs\Sones`,
no admin); the wizard or `/ALLUSERS` installs for all users into Program
Files. Start Menu shortcut, optional desktop shortcut, uninstaller in
Apps & Features. `%APPDATA%\Sones` (settings, recovery) is kept on uninstall.

The evidence-backed gate below (`build_windows.py` + `release-approval.toml`)
is **not** satisfied by this: its approvals are still unfilled, the build is
not code-signed, and clinical accuracy on real speech is not measured. It
remains the checklist for a production (non-RC) release.

# Approval-gated production packaging

**Release status: BLOCKED.** The gate is deliberately fail-closed. No installer
is produced by this repository until the TinyASR/model redistribution and
licensing review is resolved, production readiness is evidenced, and the chosen
tool's applicable terms are approved. Do not treat an unsigned installer as
approved for distribution.

## Release gate

`release-approval.toml` is the release record. Each gate requires all fields
filled with an approval owner, UTC timestamp, evidence path, and SHA-256 of that
evidence. Evidence must be reviewed and cover the stated scope; changing a
status alone is not approval. The release script checks presence and integrity
but cannot make legal or product judgments.

Required evidence:

- **Licensing:** written review of TinyASR and every bundled model's precise
  license, source and notice obligations (including any GPL obligations), and
  explicit permission to redistribute the resulting application. Include
  license/notice texts in the release bundle only after review.
- **Product:** verified production UI/composition and Windows application
  acceptance, including no unapproved network/model-download behavior, user
  data/recovery paths, and actionable asset error handling.
- **Installer tool:** As checked on 2026-12-11, the vendor lists Inno Setup
  7.1.1 (2026-10-28) as the current stable release; it is the selected
  implementation target after checking the official release/docs: x64 compiler,
  native x64 app install, lowest-privilege per-user mode, shortcuts and complete
  uninstall are supported. Its installer supports a single EXE and Windows
  support is broad, but the app's own minimum Windows version still needs
  validation. Its license permits commercial-purpose use and binary/source
  redistribution with conditions; the vendor also requests that commercial
  users purchase a commercial license. The release owner must document the
  release's applicable use category and terms decision, retain required
  notices, pin and verify the compiler version, and attach evidence. See
  [vendor downloads](https://jrsoftware.org/inno-setup/downloads),
  [usage documentation](https://jrsoftware.org/ishelp/topic_whatisinnosetup.htm),
  [license text](https://jrsoftware.org/files/is/license.txt), and
  [commercial license guidance](https://jrsoftware.org/inno-setup/purchase).
  This resolves tool capability selection, not release-specific terms approval.
- **Assets:** the complete, reviewed runtime/model inventory and explicit
  distribution authorization for every asset. Keep model files local; this
  package must not fetch assets after installation.

`dependency-license-manifest.json` is inventory-only until reviewed. It lists
vendored package versions and discovered license-text files, but is not a
complete SBOM, license conclusion, or substitute for source obligations. The
current scan found a declared-license-text gap for `dasp_sample`; the root
application license is also not declared. Close these findings before
approval. `WINDOWS-TEST-REPORT.md` is an unfilled test-record template.

The application currently stores its configuration under `%APPDATA%\Sones`
on Windows, and the recovery store is placed in that config directory. Recovery
contains only undelivered text and is conditionally persisted; the installer
never owns or deletes it. It remains for explicit review/copy/clear by the
user after upgrades and uninstall. Verify actual app UI behavior during product
acceptance.

Never put patient transcript content in packaging logs or test fixtures.

## Build (Windows only, after approvals)

Prerequisites: x64 Windows, Python 3.11+ (packaging/build host only), Rust
stable with the `x86_64-pc-windows-msvc` target, MSVC Build Tools, the approved
Inno Setup compiler, and the project's validated native dependencies. Python is
not included in the installed product. Build uses the `cpal` feature for
native Windows microphone capture. Provision the complete approved asset set
under `packaging/assets/manifest.json`'s declared root, preserving paths such
as `models/en-fa.tzf`; they are staged at the install root because the app's
configuration uses relative model paths.

```powershell
$env:SONES_RELEASE_APPROVAL = 'packaging/release-approval.toml'
py -3 packaging/build_windows.py --check-only
$env:ISCC = 'C:\Program Files (x86)\Inno Setup 7\ISCC.exe'
py -3 packaging/build_windows.py --build
```

Python 3.11+ standard library only; no pip packages are required. `--check-only`
verifies the evidence-backed release gates and asset inventory/hash list. It is
expected to fail while any gate is blocked. The build path additionally requires
x64 Windows, the pinned Rust toolchain, Cargo, MSVC Build Tools, and ISCC; it
verifies ISCC's executable version against the pin, builds the locked optimized
x64 binary offline, stages only declared assets and emits a SHA-256 manifest.
No model download, signing, or network access is performed by the script. Its
Cargo invocation uses `--offline`. Output is under `dist/windows/` and is
ignored by Git. A build is not a release approval.

## Windows validation required before distribution

On clean supported Windows VMs, record OS/build, app and installer versions,
checksums, test operator/date, and results. Validate:

1. Fresh per-user install, shortcuts, first launch, offline.
2. Upgrade over the prior supported release; verify user settings and recovery
   data survive.
3. Uninstall, including confirmation that user data is retained or removed
   according to the documented user choice; no app files/shortcuts left.
4. Asset manifest verification, then missing and modified model/runtime assets;
   confirm actionable diagnostics and no silent download.
5. Standard-account non-admin install (the configured installer is per-user).
6. Code signing only if a valid certificate is available; verify the signature
   and timestamp independently. Otherwise label the artifact **unsigned**.

Do not claim any validation until the corresponding Windows run is recorded.
