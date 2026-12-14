; Inno Setup script for the Sones Windows x64 installer.
;
; Built by packaging/build_installer.ps1 (CI and the Release workflow) from
; the same staged folder as the portable zip: sones.exe, models/, LICENSE,
; third-party notices, source pointer and the example config. The installer
; is UNSIGNED unless a signing step is added with a real certificate.
;
; Default is a per-user install (no admin rights) into
; %LOCALAPPDATA%\Programs\Sones; the wizard (or /ALLUSERS on the command
; line) can install for all users into Program Files instead.
; Per-user settings and recovery text under %APPDATA%\Sones are never owned
; or deleted by the installer/uninstaller.
#ifndef StageDir
  #error StageDir must be supplied (/DStageDir=...)
#endif
#ifndef OutputDir
  #error OutputDir must be supplied (/DOutputDir=...)
#endif
#ifndef AppVersion
  #error AppVersion must be supplied (/DAppVersion=...)
#endif
#ifndef NumericVersion
  #define NumericVersion "0.0.0.0"
#endif
#ifndef OutputBaseName
  #define OutputBaseName "sones-setup-" + AppVersion + "-x64"
#endif

[Setup]
AppId={{D7C98E6B-2C90-45A9-9C7F-451CB5424E7C}
AppName=Sones
AppVersion={#AppVersion}
AppVerName=Sones {#AppVersion}
AppPublisher=Sones Project
AppPublisherURL=https://github.com/AmiraliGhamkhar/sones
AppSupportURL=https://github.com/AmiraliGhamkhar/sones/issues
AppUpdatesURL=https://github.com/AmiraliGhamkhar/sones/releases
AppComments=Offline Persian/English medical dictation
VersionInfoVersion={#NumericVersion}
VersionInfoProductVersion={#NumericVersion}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoDescription=Sones {#AppVersion} Setup
DefaultDirName={autopf}\Sones
DefaultGroupName=Sones
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
LicenseFile={#StageDir}\LICENSE.txt
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
Uninstallable=yes
UninstallDisplayIcon={app}\sones.exe
UninstallDisplayName=Sones {#AppVersion}
SetupLogging=yes
CloseApplications=yes
RestartApplications=no
DisableProgramGroupPage=yes
UsePreviousAppDir=yes

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

[Icons]
Name: "{autoprograms}\Sones"; Filename: "{app}\sones.exe"; WorkingDir: "{app}"
Name: "{autoprograms}\Sones - README (Persian)"; Filename: "{app}\README-fa.txt"
Name: "{autodesktop}\Sones"; Filename: "{app}\sones.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\sones.exe"; WorkingDir: "{app}"; Description: "Launch Sones"; Flags: nowait postinstall skipifsilent unchecked

; No [UninstallDelete] entries: only files under {app} are installer-owned.
; Per-user config and recovery under %APPDATA%\Sones are retained on upgrade
; and uninstall so the user may review/copy/clear them in the application.
