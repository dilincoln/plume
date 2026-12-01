; Inno Setup script for the Windows installer.
; Normally driven by build-and-install.sh, which passes /DAppVersion from Cargo.toml.
; By hand: cargo xwin build --release --target x86_64-pc-windows-msvc
;          ISCC.exe /DAppVersion=0.1.1 packaging\windows\plume.iss   (output in dist\)

#define AppName "Plume"
#ifndef AppVersion
  #define AppVersion "0.1.1"
#endif
#define AppExe "plume.exe"

[Setup]
AppId={{78F33D78-8A79-41D5-B644-9930EA06A6E2}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppName}
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
; Installs for the current user without admin rights; the user can still choose all users.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=plume-{#AppVersion}-windows-x64-setup
SetupIconFile=plume.ico
UninstallDisplayIcon={app}\plume.ico
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ChangesAssociations=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"
Name: "plmassoc"; Description: "Open .plm files with {#AppName}"; GroupDescription: "File associations:"
Name: "penassoc"; Description: "Open .pen files with {#AppName}"; GroupDescription: "File associations:"; Flags: unchecked

[Files]
Source: "..\..\target\x86_64-pc-windows-msvc\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "plume.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExe}"; IconFilename: "{app}\plume.ico"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; IconFilename: "{app}\plume.ico"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.plm"; ValueType: string; ValueName: ""; ValueData: "Plume.Design"; Flags: uninsdeletevalue; Tasks: plmassoc
Root: HKA; Subkey: "Software\Classes\.pen"; ValueType: string; ValueName: ""; ValueData: "Plume.Design"; Flags: uninsdeletevalue; Tasks: penassoc
Root: HKA; Subkey: "Software\Classes\Plume.Design"; ValueType: string; ValueName: ""; ValueData: "Plume design"; Flags: uninsdeletekey; Tasks: plmassoc penassoc
Root: HKA; Subkey: "Software\Classes\Plume.Design\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\plume.ico"; Tasks: plmassoc penassoc
Root: HKA; Subkey: "Software\Classes\Plume.Design\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\{#AppExe}"" ""%1"""; Tasks: plmassoc penassoc

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
