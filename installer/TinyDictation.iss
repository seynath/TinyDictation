; TinyDictation installer (Inno Setup 6)
; Per-user install, no admin. Build via installer\build-installer.ps1
; or: ISCC.exe /DMyAppVersion=0.5.0 installer\TinyDictation.iss
#ifndef MyAppVersion
  #define MyAppVersion "0.5.0"
#endif
#define MyAppName "TinyDictation"
#define MyAppExeName "tinydictation.exe"

[Setup]
AppId={{8F3A2C41-6B7D-4E9A-A1C2-5D4E6F708192}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher=TinyDictation contributors
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=TinyDictation-{#MyAppVersion}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
AppMutex=TinyDictationSingleInstance
CloseApplications=yes
RestartApplications=yes
UninstallDisplayName={#MyAppName}
#if FileExists("..\assets\icon.ico")
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
#endif
VersionInfoVersion={#MyAppVersion}
VersionInfoDescription=TinyDictation offline dictation

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"
Name: "startup"; Description: "Start TinyDictation when I sign in to Windows"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "..\target\release\{#MyAppExeName}"; DestDir: "{app}"; Flags: ignoreversion
; Models: Sinhala + English packs + aux ONLY (never other vendor packs).
; Shipped .gz; app decompresses into models\ on first run.
Source: "..\vendor\tinyasr\models\gu-bn-pa-si-or-as.tzf.gz"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "..\vendor\tinyasr\models\en-es-it-pt.tzf.gz"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "..\vendor\tinyasr\models\silero_vad.onnx.gz"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "..\vendor\tinyasr\models\tinylid.bin.gz"; DestDir: "{app}\models"; Flags: ignoreversion
Source: "..\vendor\tinyasr\models\tinypar.tpar.gz"; DestDir: "{app}\models"; Flags: ignoreversion
; Fresh-install config only; never overwrite the user's config.
Source: "config.template.json"; DestDir: "{app}\config"; DestName: "config.json"; Flags: onlyifdoesntexist uninsneveruninstall
; Licence pack — must ship in every build.
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSES\*"; DestDir: "{app}\LICENSES"; Flags: ignoreversion recursesubdirs
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Registry]
; Per-user start-on-login (same HKCU Run key the app's Settings toggle uses).
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "TinyDictation"; ValueData: """{app}\{#MyAppExeName}"""; Tasks: startup; Flags: uninsdeletevalue

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "Launch TinyDictation now"; Flags: nowait postinstall skipifsilent unchecked

[UninstallDelete]
; Remove decompressed model cache; keep user config/history in {app}\config and {app}\data.
Type: files; Name: "{app}\models\*.tzf"
Type: files; Name: "{app}\models\silero_vad.onnx"
Type: files; Name: "{app}\models\tinylid.bin"
Type: files; Name: "{app}\models\tinypar.tpar"
