; RustCraft Windows installer (Inno Setup 6).
; Build with scripts\build_installer.ps1 (passes /DAppVersion=<version>).
; Per-user install into %LOCALAPPDATA%\Programs\RustCraft, no admin prompt needed.
; The silent flags used by the built-in auto-updater are:
;   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS
; After a successful (silent) install the [Run] entry starts the new version.

#ifndef AppVersion
  #define AppVersion "0.7.0"
#endif
#define AppName "RustCraft"
#define AppPublisher "NASAModded"
#define AppURL "https://github.com/NASAModded/rustcraft"
#define AppExeName "RustCraft.exe"

[Setup]
AppId={{7E3B2F6A-5C1D-4E58-9B8B-3D6C5A1E9F42}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppURL}
AppSupportURL={#AppURL}
AppUpdatesURL={#AppURL}/releases
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableStartupPrompt=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=RustCraft-Setup-{#AppVersion}
SetupIconFile=icon.ico
UninstallDisplayIcon={app}\RustCraft.ico
UninstallDisplayName={#AppName} {#AppVersion}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=RustCraft.exe
RestartApplications=no
SetupLogging=yes
MinVersion=10.0
VersionInfoVersion={#AppVersion}.0
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
VersionInfoCopyright=MIT License

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional icons:"; Flags: unchecked

[Files]
Source: "..\dist\RustCraft.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist\README.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\scripts\setup.ps1"; DestDir: "{app}\scripts"; Flags: ignoreversion
Source: "icon.ico"; DestDir: "{app}"; DestName: "RustCraft.ico"; Flags: ignoreversion
; Bundled Java 21 runtime (needed for singleplayer's local vanilla server). Extracted only when
; no Java 21+ is found on PATH, so machines that already have Java 21 keep the small footprint.
Source: "..\build\jre\*"; DestDir: "{app}\runtime"; Flags: ignoreversion recursesubdirs createallsubdirs; Check: NeedsBundledJava

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\RustCraft.ico"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; IconFilename: "{app}\RustCraft.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "Launch {#AppName}"; Flags: nowait postinstall; Check: ShouldLaunchApp

[Code]
function HasJava21OnPath(): Boolean;
var
  ResultCode: Integer;
begin
  { Looks for a Java 21+ `java -version` line on PATH; the findstr regex matches version "21.x"
    .. version "99.x" (Java 8/11/17 report 1.8 / 11 / 17 and do not match). }
  Result := False;
  if Exec(ExpandConstant('{cmd}'),
    '/C java -version 2>&1 | findstr /R /C:"version \"2[1-9]\." /C:"version \"[3-9][0-9]\." >NUL',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode) then
    Result := (ResultCode = 0);
end;

function NeedsBundledJava(): Boolean;
begin
  Result := not HasJava21OnPath();
end;

function ShouldLaunchApp(): Boolean;
begin
  { The auto-updater and manual installs launch RustCraft after setup; /NORUN=1 is used
    by automated installer tests so they do not open a window. }
  Result := ExpandConstant('{param:NORUN|0}') <> '1';
end;
