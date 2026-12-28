; VYNX CLI & Studio — Lightweight Windows Installer (Inno Setup 6)
; Build locally:
;   iscc /DMyAppVersion=0.5.3.3 /DBinDir=..\target\release installer\vynx.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.5.3.3"
#endif
#ifndef BinDir
  #define BinDir "..\target\release"
#endif

[Setup]
AppId={{8F9C3F1A-6E22-4C8B-A1E7-5C8F3F7B9E01}
AppName=VYNX CLI & Studio
AppVersion={#MyAppVersion}
AppVerName=VYNX {#MyAppVersion}
AppPublisher=VYNX
AppPublisherURL=https://github.com/Maks0101aps/VYNX-CLI-STUDIO
AppSupportURL=https://github.com/Maks0101aps/VYNX-CLI-STUDIO/issues
AppUpdatesURL=https://github.com/Maks0101aps/VYNX-CLI-STUDIO/releases
DefaultDirName={localappdata}\VYNX
DefaultGroupName=VYNX
AllowNoIcons=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist
OutputBaseFilename=vynx-setup-v{#MyAppVersion}-x86_64
Compression=lzma2/ultra64
SolidCompression=yes
LZMAUseSeparateProcess=yes
WizardStyle=modern
WizardResizable=no
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
ChangesEnvironment=yes
SetupIconFile=..\crates\vynx-studio\assets\vynx.ico
UninstallDisplayName=VYNX CLI & Studio
UninstallDisplayIcon={app}\vynx-studio.exe

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "addtopath"; Description: "Add VYNX CLI (`vynx`) to user PATH"; GroupDescription: "System integration:"
Name: "desktopicon"; Description: "Create a Desktop shortcut for VYNX Studio"; GroupDescription: "Additional icons:"; Flags: unchecked

[Files]
Source: "{#BinDir}\vynx.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#BinDir}\vynx-studio.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\VYNX Studio"; Filename: "{app}\vynx-studio.exe"
Name: "{group}\VYNX CLI (Terminal)"; Filename: "{cmd}"; Parameters: "/k ""{app}\vynx.exe"" --help"
Name: "{group}\Uninstall VYNX"; Filename: "{uninstallexe}"
Name: "{autodesktop}\VYNX Studio"; Filename: "{app}\vynx-studio.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\vynx-studio.exe"; Description: "Launch VYNX Studio"; Flags: nowait postinstall skipifsilent

[Code]
const
  EnvKey = 'Environment';

procedure AddToUserPath(Dir: String);
var
  CurrentPath: String;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', CurrentPath) then
    CurrentPath := '';
  if Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(CurrentPath) + ';') = 0 then
  begin
    if (CurrentPath <> '') and (CurrentPath[Length(CurrentPath)] <> ';') then
      CurrentPath := CurrentPath + ';';
    CurrentPath := CurrentPath + Dir;
    RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', CurrentPath);
  end;
end;

procedure RemoveFromUserPath(Dir: String);
var
  CurrentPath, UpperDir, Segment, ResultPath: String;
  P: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', CurrentPath) then
    Exit;
  UpperDir := Uppercase(Dir);
  ResultPath := '';
  while CurrentPath <> '' do
  begin
    P := Pos(';', CurrentPath);
    if P = 0 then
    begin
      Segment := CurrentPath;
      CurrentPath := '';
    end
    else
    begin
      Segment := Copy(CurrentPath, 1, P - 1);
      Delete(CurrentPath, 1, P);
    end;
    if (Segment <> '') and (Uppercase(Segment) <> UpperDir) then
    begin
      if ResultPath <> '' then
        ResultPath := ResultPath + ';';
      ResultPath := ResultPath + Segment;
    end;
  end;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, EnvKey, 'Path', ResultPath);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('addtopath') then
    AddToUserPath(ExpandConstant('{app}'));
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromUserPath(ExpandConstant('{app}'));
end;
