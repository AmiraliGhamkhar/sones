# Stage the Windows x64 package folder (the portable zip's content and the
# installer's payload) from a release build and provisioned models.
#
#   pwsh packaging/stage_package.ps1 -OutDir sones-v0.2.0-rc.1-windows-x64 -Tag v0.2.0-rc.1 -Repository owner/sones
param(
  [Parameter(Mandatory = $true)][string]$OutDir,
  [Parameter(Mandatory = $true)][string]$Tag,
  [Parameter(Mandatory = $true)][string]$Repository
)
$ErrorActionPreference = 'Stop'
if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
New-Item -ItemType Directory -Force $OutDir | Out-Null
Copy-Item target\release\sones.exe $OutDir\
Copy-Item target\release\sones-cli.exe $OutDir\
Copy-Item -Recurse models $OutDir\models
Copy-Item LICENSE $OutDir\LICENSE.txt
Copy-Item config\default.toml $OutDir\config.example.toml
target\release\sones-cli.exe --licenses | Out-File -Encoding utf8 $OutDir\THIRD_PARTY_NOTICES.txt
if ($LASTEXITCODE -ne 0) { throw "sones-cli.exe --licenses failed" }
@(
  "Sones $Tag - complete corresponding source (GPL-3.0-or-later):",
  "https://github.com/$Repository/tree/$Tag",
  "The source archive sones-$Tag-source.zip is attached to the same release.",
  "TinyASR models: https://github.com/dkaraush/tinyasr (GPL-3.0-or-later)."
) | Out-File -Encoding utf8 $OutDir\SOURCE.txt
@(
  "راهنمای سریع Sones",
  "1. با نصب‌کننده (sones-setup-...-x64.exe) نصب کنید و از منوی Start اجرا کنید؛ یا در نسخه zip، sones.exe را کنار پوشه models نگه دارید و اجرا کنید.",
  "2. داخل متنی که می‌خواهید بنویسید کلیک کنید.",
  "3. Ctrl+Alt+Space (یا دکمه شروع) را بزنید، صحبت کنید و دوباره بزنید.",
  "4. اگر فیلد متنی فعالی نباشد یا فوکوس عوض شود، متن جای دیگری تایپ نمی‌شود: نگه داشته می‌شود و از منوی کلیک راست دکمه «کپی متن تایپ‌نشده» را بزنید و در فیلد Ctrl+V بزنید.",
  "هشدار: دقت بالینی روی گفتار واقعی پزشکان هنوز سنجیده نشده است؛ هر متن را پیش از استفاده بالینی بازبینی کنید."
) | Out-File -Encoding utf8 $OutDir\README-fa.txt
Get-ChildItem -Recurse $OutDir | Select-Object FullName, Length | Out-String
