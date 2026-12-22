; Mask Download Manager (MDM) Inno Setup Installer Script
#define MyAppName "Mask Download Manager"
#ifndef MyAppVersion
#define MyAppVersion "1.3.0"
#endif
#define MyAppPublisher "Mask Download Manager Contributors"
#define MyAppExeName "mdm.exe"
#ifndef TargetArch
#define TargetArch "x64"
#endif
#if LowerCase(TargetArch) == "arm64"
#define MyArchAllowed "arm64"
#define MyArchInstall64 "arm64"
#define MyArchLabel "arm64"
#ifndef SourceExe
#define SourceExe "..\target\aarch64-pc-windows-msvc\release\mdm.exe"
#endif
#else
#define MyArchAllowed "x64compatible"
#define MyArchInstall64 "x64compatible"
#define MyArchLabel "x64"
#ifndef SourceExe
#define SourceExe "..\target\release\mdm.exe"
#endif
#endif

[Setup]
AppId={{8F6E2B3A-4C19-4E8B-9F7A-5D2A9C1E0B44}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
DefaultDirName={autopf}\Mask Download Manager
DefaultGroupName=Mask Download Manager
AllowNoIcons=yes
LicenseFile=..\LICENSE
OutputDir=..\target\installer
OutputBaseFilename=setup-{#MyArchLabel}-v{#MyAppVersion}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed={#MyArchAllowed}
ArchitecturesInstallIn64BitMode={#MyArchInstall64}
SetupIconFile=..\assets\icons\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "startup"; Description: "Start Mask Download Manager minimized with Windows"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,{#MyAppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "MaskDownloadManager"; ValueData: """{app}\{#MyAppExeName}"" --minimized"; Flags: uninsdeletevalue; Tasks: startup

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,{#StringChange(MyAppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent
