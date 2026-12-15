; Built by .github/workflows/release.yml: iscc /DAppVersion=1.2.3 /DSourceDir=<dist folder> /DOutDir=<out> serafin.iss
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\..\dist"
#endif
#ifndef OutDir
  #define OutDir "."
#endif

[Setup]
; Never change AppId: it is how a new setup finds and replaces the installed copy.
AppId={{6F1B7C1E-5D0A-4B7B-9C55-2E3F5A1D8A40}
AppName=Serafin
AppVersion={#AppVersion}
AppPublisher=hireri
AppPublisherURL=https://github.com/hireri/serafin
DefaultDirName={autopf}\Serafin
DefaultGroupName=Serafin
DisableProgramGroupPage=yes
; Per-user install: no admin prompt, and the in-app updater can replace files without elevating.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=serafin.ico
UninstallDisplayIcon={app}\serafin.exe
OutputDir={#OutDir}
OutputBaseFilename=Serafin-Setup-{#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Restart Manager closes a running Serafin before files are replaced; the data folder is never touched.
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
; Drop the previous version's runtime and presets so files removed upstream don't linger.
Type: filesandordirs; Name: "{app}\daemon"
Type: filesandordirs; Name: "{app}\jre"
Type: filesandordirs; Name: "{app}\presets"
Type: filesandordirs; Name: "{app}\textures"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{autoprograms}\Serafin"; Filename: "{app}\serafin.exe"
Name: "{autodesktop}\Serafin"; Filename: "{app}\serafin.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Classes\serafin"; ValueType: string; ValueName: ""; ValueData: "URL:Serafin Protocol"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\serafin"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\serafin\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\serafin.exe"" ""%1"""

[Run]
; No skipifsilent: the in-app updater runs this setup silently and expects Serafin to come back.
Filename: "{app}\serafin.exe"; Description: "{cm:LaunchProgram,Serafin}"; Flags: nowait postinstall
