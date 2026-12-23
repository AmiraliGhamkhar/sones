# Build the Sones Windows installer (Inno Setup) from a staged folder.
#
#   pwsh packaging/build_installer.ps1 -StageDir <folder> -Version 0.2.0-rc.1 -OutputDir dist
#
# The staged folder is the portable package (sones.exe, models\, LICENSE.txt,
# notices, config.example.toml, README-fa.txt). Uses ISCC from an existing
# Inno Setup 6.3+/7 install, or installs Inno Setup with Chocolatey when none
# is found (build host only; nothing is downloaded by the installed app).
# Prints the installer path as the last line of output. Output is unsigned.
param(
  [Parameter(Mandatory = $true)][string]$StageDir,
  [Parameter(Mandatory = $true)][string]$Version,
  [Parameter(Mandatory = $true)][string]$OutputDir
)
$ErrorActionPreference = 'Stop'

function Find-Iscc {
  $cmd = Get-Command iscc.exe -ErrorAction SilentlyContinue
  if ($cmd) { return $cmd.Source }
  $candidates = @(
    "$env:ProgramFiles\Inno Setup 7\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
  )
  foreach ($c in $candidates) { if ($c -and (Test-Path -LiteralPath $c)) { return $c } }
  return $null
}

$stage = (Resolve-Path -LiteralPath $StageDir).Path
foreach ($required in @('sones.exe', 'sones-cli.exe', 'LICENSE.txt', 'models\en-fa.tzf', 'models\silero_vad.onnx')) {
  if (-not (Test-Path -LiteralPath (Join-Path $stage $required))) { throw "staged package is missing $required" }
}

$iscc = Find-Iscc
if (-not $iscc) {
  Write-Output "Inno Setup not found; installing with Chocolatey"
  choco install innosetup -y --no-progress | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "choco install innosetup failed ($LASTEXITCODE)" }
  $iscc = Find-Iscc
  if (-not $iscc) { throw "ISCC.exe still not found after installing Inno Setup" }
}
$isccVersion = (Get-Item -LiteralPath $iscc).VersionInfo.ProductVersion
Write-Output "ISCC: $iscc (version $isccVersion)"

New-Item -ItemType Directory -Force $OutputDir | Out-Null
$out = (Resolve-Path -LiteralPath $OutputDir).Path
# Windows file version needs four numeric parts: 0.2.0-rc.1 -> 0.2.0.0
$numeric = ($Version -split '[-+]')[0]
while (($numeric -split '\.').Count -lt 4) { $numeric = "$numeric.0" }
$base = "sones-setup-$Version-x64"
$script = Join-Path $PSScriptRoot 'sones.iss'

& $iscc /Q "/DStageDir=$stage" "/DOutputDir=$out" "/DAppVersion=$Version" "/DNumericVersion=$numeric" "/DOutputBaseName=$base" $script | Out-Host
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }

$installer = Join-Path $out "$base.exe"
if (-not (Test-Path -LiteralPath $installer)) { throw "expected installer not produced: $installer" }
$size = (Get-Item -LiteralPath $installer).Length
Write-Output "Installer: $installer ($size bytes, unsigned)"
Write-Output $installer
