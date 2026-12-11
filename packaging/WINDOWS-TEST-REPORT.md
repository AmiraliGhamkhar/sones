# Windows installer test report template

No Windows installer tests have been run for this branch. Complete this form
for each supported Windows version and installer candidate before release; use
synthetic audio/text only, never patient content.

## Run metadata

- Operator / UTC date:
- VM image and Windows edition/version/build/architecture:
- App version / source commit:
- Installer filename / SHA-256 / Inno Setup compiler exact version:
- Test account type (standard/admin):
- Evidence location (screenshots/logs must not contain transcript text):

## Results

| Case | Expected result | Pass/fail/not run | Evidence / notes |
|---|---|---|---|
| Fresh per-user install | No elevation prompt; app and Start Menu shortcut installed; optional desktop shortcut obeys selection | Not run | |
| First launch offline | Starts without network access or model fetch; bundled model opens | Not run | |
| Upgrade | Replaces program files; existing settings and pending recovery data remain | Not run | |
| Uninstall | Removes app files, shortcuts, and uninstall registration; explicitly retained `%APPDATA%\Sones` is not deleted | Not run | |
| Asset manifest | Every listed asset SHA-256 matches; no undeclared required model/runtime asset | Not run | |
| Missing asset | Actionable model path/repair instruction; no download attempt | Not run | |
| Modified asset | Runtime rejects invalid asset visibly; installer payload corruption is rejected by installer integrity checks | Not run | |
| Non-admin | Install and launch in standard account without elevation | Not run | |
| Offline install | Install from local installer with network disabled | Not run | |
| Code signature | If signed, verify publisher, chain, timestamp and signature; otherwise record unsigned | Not run | |

## Defects / disposition

- Defect references:
- Retest results:
- Release decision owner / date:
