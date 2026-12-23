# Silent install / run / uninstall smoke test for the Sones installer.
#
#   pwsh packaging/smoke_installer.ps1 -Installer dist\sones-setup-<ver>-x64.exe -Wav tests\data\jfk.wav
#
# Installs per-user into a temporary folder with /VERYSILENT, checks the
# installed files, Start Menu shortcut and uninstall registration, runs the
# installed sones.exe (--version, offline --transcribe), then uninstalls
# silently and checks that the program files and registration are gone.
param(
  [Parameter(Mandatory = $true)][string]$Installer,
  [Parameter(Mandatory = $true)][string]$Wav
)
$ErrorActionPreference = 'Stop'
$appId = '{D7C98E6B-2C90-45A9-9C7F-451CB5424E7C}_is1'
$uninstKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$appId"
$dir = Join-Path $env:RUNNER_TEMP 'sones-install-smoke'
if (-not $env:RUNNER_TEMP) { $dir = Join-Path $env:TEMP 'sones-install-smoke' }
if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
$log = Join-Path (Split-Path $dir) 'sones-setup.log'
$wavPath = (Resolve-Path -LiteralPath $Wav).Path

# 1. Silent per-user install.
$p = Start-Process -FilePath $Installer -Wait -PassThru -ArgumentList @(
  '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/CURRENTUSER', "/DIR=`"$dir`"", "/LOG=`"$log`"")
if ($p.ExitCode -ne 0) { if (Test-Path $log) { Get-Content $log | Select-Object -Last 40 }; throw "installer exited $($p.ExitCode)" }

foreach ($f in @('sones.exe', 'sones-cli.exe', 'unins000.exe', 'LICENSE.txt', 'THIRD_PARTY_NOTICES.txt', 'SOURCE.txt',
                 'config.example.toml', 'models\en-fa.tzf', 'models\silero_vad.onnx', 'models\tinypar.tpar')) {
  if (-not (Test-Path -LiteralPath (Join-Path $dir $f))) { throw "installed file missing: $f" }
}
$startMenu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Sones.lnk'
if (-not (Test-Path -LiteralPath $startMenu)) { throw "Start Menu shortcut missing: $startMenu" }
if (-not (Test-Path -LiteralPath $uninstKey)) { throw "uninstall registration missing: $uninstKey" }
$reg = Get-ItemProperty -LiteralPath $uninstKey
Write-Output "Installed: $($reg.DisplayName) $($reg.DisplayVersion) -> $dir"

# 2. The installed app runs and transcribes offline from its install folder
#    (the working directory the Start Menu shortcut uses).
Push-Location $dir
try {
  # sones.exe is a windowed app (no console); the command line goes
  # through sones-cli.exe, which PowerShell waits for.
  & (Join-Path $dir 'sones-cli.exe') --version
  if ($LASTEXITCODE -ne 0) { throw "installed sones-cli.exe --version exited $LASTEXITCODE" }
  $transcript = & (Join-Path $dir 'sones-cli.exe') --transcribe $wavPath 2>$null | Out-String
  if ($LASTEXITCODE -ne 0) { throw "installed sones-cli.exe --transcribe exited $LASTEXITCODE" }
  if ($transcript -notmatch '\S') { throw "installed sones-cli.exe produced an empty transcript" }
  Write-Output "Installed app transcript bytes: $($transcript.Length)"
} finally { Pop-Location }

# 3. Silent uninstall. unins000.exe relaunches itself from %TEMP%, so wait
#    for the program folder's uninstaller to disappear.
$u = Start-Process -FilePath (Join-Path $dir 'unins000.exe') -Wait -PassThru -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
if ($u.ExitCode -ne 0) { throw "uninstaller exited $($u.ExitCode)" }
$deadline = (Get-Date).AddSeconds(120)
while ((Test-Path -LiteralPath (Join-Path $dir 'sones.exe')) -or (Test-Path -LiteralPath (Join-Path $dir 'unins000.exe'))) {
  if ((Get-Date) -gt $deadline) { throw "uninstall did not remove program files within 120 s" }
  Start-Sleep -Seconds 2
}
Start-Sleep -Seconds 2
if (Test-Path -LiteralPath $uninstKey) { throw "uninstall registration still present" }
if (Test-Path -LiteralPath $startMenu) { throw "Start Menu shortcut still present after uninstall" }
if (Test-Path -LiteralPath (Join-Path $dir 'models')) { throw "models folder still present after uninstall" }
Write-Output "Silent install / run / uninstall smoke test passed."
