; mic installer (Inno Setup 7). Built by scripts\build-release.ps1, which prepares the dist\
; folder and runs:  ISCC.exe installer\mic.iss /DAppVersion=x.y.z
;
; Two languages: English and Brazilian Portuguese. Inno picks the one matching the Windows
; language (and, on updates, the one used last time); the texts below exist in both.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define Dist "..\dist\app"

[Setup]
AppId={{6F1C2B8E-3D4A-4E7B-9A51-2C8D7E0F4B63}
AppName=mic
AppVersion={#AppVersion}
AppVerName=mic {#AppVersion}
AppPublisher=Thiago Neubern
AppPublisherURL=https://github.com/thiagoneubern/mic
AppSupportURL=https://github.com/thiagoneubern/mic/issues
AppUpdatesURL=https://github.com/thiagoneubern/mic/releases
DefaultDirName={autopf}\mic
DefaultGroupName=mic
DisableProgramGroupPage=yes
; Admin: VB-CABLE is a driver and the firewall rule needs administrator rights.
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=mic-setup-{#AppVersion}
LicenseFile={#Dist}\LICENSE.txt
UninstallDisplayIcon={app}\micapp.exe
SetupIconFile=..\assets\icon\mic.ico
UninstallDisplayName=mic
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
; The first one is used when the Windows language is neither of the two.
Name: "en"; MessagesFile: "compiler:Default.isl"; InfoBeforeFile: "before-en.txt"
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"; InfoBeforeFile: "before-pt.txt"

[CustomMessages]
en.ShortcutName=mic - Phone microphone
ptbr.ShortcutName=mic - Microfone do celular
en.ShortcutComment=Use your phone as a microphone
ptbr.ShortcutComment=Use o celular como microfone
en.InstallingVBCable=Installing VB-CABLE (virtual microphone by VB-Audio, www.vb-cable.com)...
ptbr.InstallingVBCable=Instalando o VB-CABLE (microfone virtual da VB-Audio, www.vb-cable.com)...
en.ConfiguringFirewall=Configuring Windows Firewall...
ptbr.ConfiguringFirewall=Configurando o Firewall do Windows...

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Dist}\micapp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\mic.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\THIRD-PARTY-LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
; Official VB-CABLE package, unmodified; only extracted if it is not installed yet.
Source: "{#Dist}\vbcable\*"; DestDir: "{tmp}\vbcable"; Flags: ignoreversion recursesubdirs deleteafterinstall; Check: NeedsVBCable

[Icons]
; Descriptive name: plain "mic" lost to "Microsoft ..." in the Start menu search.
Name: "{autoprograms}\{cm:ShortcutName}"; Filename: "{app}\micapp.exe"; Comment: "{cm:ShortcutComment}"
Name: "{autodesktop}\{cm:ShortcutName}"; Filename: "{app}\micapp.exe"; Tasks: desktopicon

[InstallDelete]
; Shortcuts with other names: the old one (up to 0.4.0) and the one in the other language, so
; installing in a different language does not leave two shortcuts behind.
Type: files; Name: "{autoprograms}\mic.lnk"
Type: files; Name: "{autodesktop}\mic.lnk"
Type: files; Name: "{autoprograms}\mic - Phone microphone.lnk"
Type: files; Name: "{autodesktop}\mic - Phone microphone.lnk"
Type: files; Name: "{autoprograms}\mic - Microfone do celular.lnk"
Type: files; Name: "{autodesktop}\mic - Microfone do celular.lnk"

[Registry]
; "Start with Windows" is turned on by the app itself (HKCU\...\Run, value "mic").
; Nothing is created here: this only makes sure the value is removed on uninstall.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "mic"; \
  Flags: uninsdeletevalue dontcreatekey

[Run]
; Opens the official VB-Audio installer: the user clicks "Install Driver".
Filename: "{tmp}\vbcable\VBCABLE_Setup_x64.exe"; WorkingDir: "{tmp}\vbcable"; \
  StatusMsg: "{cm:InstallingVBCable}"; \
  Flags: waituntilterminated; Check: NeedsVBCable; AfterInstall: VBCableInstallAttempted
; Allows the phone audio through Windows Firewall (private networks only). Deletes the rule from a
; previous install first, so rules do not pile up with each update.
Filename: "{sys}\netsh.exe"; \
  Parameters: "advfirewall firewall delete rule name=""mic"" program=""{app}\micapp.exe"""; \
  Flags: runhidden waituntilterminated
Filename: "{sys}\netsh.exe"; \
  Parameters: "advfirewall firewall add rule name=""mic"" dir=in action=allow program=""{app}\micapp.exe"" enable=yes profile=private"; \
  StatusMsg: "{cm:ConfiguringFirewall}"; Flags: runhidden waituntilterminated
; runasoriginaluser: opens as the normal user, not as administrator (the installer is admin).
Filename: "{app}\micapp.exe"; Description: "{cm:LaunchProgram,mic}"; Flags: nowait postinstall skipifsilent runasoriginaluser; Check: not NeedRestartAfterVBCable
; Update started from the app (/AUTOUPDATE, in silent mode): reopens mic at the end.
Filename: "{app}\micapp.exe"; Flags: nowait runasoriginaluser; Check: IsAutoUpdate

[UninstallRun]
; micapp may be hidden in the tray; close it before removing the files.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM micapp.exe"; Flags: runhidden waituntilterminated; RunOnceId: "CloseMicapp"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""mic"" program=""{app}\micapp.exe"""; \
  Flags: runhidden waituntilterminated; RunOnceId: "RemoveFirewallRule"

[Code]
var
  VBCableInstalledNow: Boolean;

function VBCableDriverPresent(): Boolean;
begin
  Result := FileExists(ExpandConstant('{sys}\drivers\vbaudio_cable64_win10.sys'));
end;

function NeedsVBCable(): Boolean;
begin
  Result := not VBCableDriverPresent();
end;

procedure VBCableInstallAttempted();
begin
  VBCableInstalledNow := VBCableDriverPresent();
end;

function NeedRestartAfterVBCable(): Boolean;
begin
  Result := VBCableInstalledNow;
end;

{ Installer opened by the app's "Update now" button (see src/update.rs, INSTALLER_ARGS). }
function IsAutoUpdate(): Boolean;
begin
  Result := Pos('/AUTOUPDATE', Uppercase(GetCmdTail())) > 0;
end;

{ When updating, close micapp (it may be hidden in the tray) so the executable can be replaced. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM micapp.exe', '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

{ VB-Audio recommends a restart after installing VB-CABLE. }
function NeedRestart(): Boolean;
begin
  Result := VBCableInstalledNow;
end;
