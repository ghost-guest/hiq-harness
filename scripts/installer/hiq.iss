; HIQ Windows x64 installer.
;
; Per-user install under %LocalAppData%\Programs, no elevation. The launcher
; HIQ.exe sets the process environment the or-bit GPUI app and Dima bridge
; need; shortcuts always point at that launcher, never at HIQApp.exe.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\dist\HIQ"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif

#define AppName "HIQ"
#define AppExeName "HIQ.exe"

[Setup]
AppId={{4A1C3B6E-2F7D-4C4B-9E35-2C9A8F1D6B70}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=HIQ
DefaultDirName={localappdata}\Programs\HIQ
DefaultGroupName=HIQ
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir={#OutputDir}
OutputBaseFilename=HIQ-{#AppVersion}-x86_64-Setup
SetupIconFile=..\..\apps\orbit\assets\icons\icon.ico
UninstallDisplayIcon={app}\{#AppExeName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
MinVersion=10.0.17763
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
CloseApplications=force
RestartApplications=no

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\HIQ"; Filename: "{app}\{#AppExeName}"; AppUserModelID: "HIQ.Desktop"
Name: "{autodesktop}\HIQ"; Filename: "{app}\{#AppExeName}"; Tasks: desktopicon; AppUserModelID: "HIQ.Desktop"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; Flags: unchecked

[Run]
Filename: "{app}\{#AppExeName}"; Description: "启动 HIQ"; Flags: nowait postinstall skipifsilent
