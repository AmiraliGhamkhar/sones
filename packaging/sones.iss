# Inno Setup script. This is not authorized for compilation/distribution until
# packaging/release-approval.toml has evidence-backed approvals.
#ifndef StageDir
  #error StageDir must be supplied by packaging/build_windows.py
#endif
#ifndef OutputDir
  #error OutputDir must be supplied by packaging/build_windows.py
#endif

[Setup]
AppId={{D7C98E6B-2C90-45A9-9C7F-451CB5424E7C}
AppName=Sones
AppVersion={#AppVersion}
AppPublisher=Sones Project
AppComments=Offline Persian/English dictation
DefaultDirName={localappdata}\Programs\Sones
DefaultGroupName=Sones
PrivilegesRequired=lowest
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
OutputDir={#OutputDir}
OutputBaseFilename=Sones-Setup-x64
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
Uninstallable=yes
UninstallDisplayIcon={app}\sones.exe
SetupLogging=yes
CloseApplications=yes
RestartApplications=no
DisableProgramGroupPage=yes
UsePreviousAppDir=yes

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\Sones"; Filename: "{app}\sones.exe"; WorkingDir: "{app}"
Name: "{userdesktop}\Sones"; Filename: "{app}\sones.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked

; No [UninstallDelete] entries: only files under {app} are installer-owned.
; Per-user config and recovery under %APPDATA%\Sones are retained on upgrade
; and uninstall so the user may review/copy/clear them in the application.

[Code]
function InitializeSetup(): Boolean;
begin
  Result := True;
end;
