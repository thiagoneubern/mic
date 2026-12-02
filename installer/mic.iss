; Instalador do mic (Inno Setup 7). Gerado por scripts\build-release.ps1, que prepara a pasta
; dist\ e chama:  ISCC.exe installer\mic.iss /DAppVersion=x.y.z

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
; Admin: o VB-CABLE e um driver e a regra do firewall exige administrador.
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\dist
OutputBaseFilename=mic-setup-{#AppVersion}
LicenseFile={#Dist}\LICENSE.txt
InfoBeforeFile=antes.txt
UninstallDisplayIcon={app}\micapp.exe
SetupIconFile=..\assets\icon\mic.ico
UninstallDisplayName=mic
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Dist}\micapp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\mic.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\THIRD-PARTY-LICENSES.html"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Dist}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
; Pacote oficial do VB-CABLE, sem alteracoes; so e extraido se ainda nao estiver instalado.
Source: "{#Dist}\vbcable\*"; DestDir: "{tmp}\vbcable"; Flags: ignoreversion recursesubdirs deleteafterinstall; Check: NeedsVBCable

[Icons]
; Nome descritivo: so "mic" perdia na busca do menu Iniciar para "Microsoft ...", e assim
; digitar "microfone" tambem encontra.
Name: "{autoprograms}\mic - Microfone do celular"; Filename: "{app}\micapp.exe"; Comment: "Use o celular como microfone"
Name: "{autodesktop}\mic - Microfone do celular"; Filename: "{app}\micapp.exe"; Tasks: desktopicon

[InstallDelete]
; Atalhos com o nome antigo (versoes ate 0.4.0).
Type: files; Name: "{autoprograms}\mic.lnk"
Type: files; Name: "{autodesktop}\mic.lnk"

[Registry]
; "Iniciar com o Windows" e ligado pelo proprio app (HKCU\...\Run, valor "mic").
; Aqui nada e criado: so garante que o valor seja apagado ao desinstalar.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "mic"; \
  Flags: uninsdeletevalue dontcreatekey

[Run]
; Abre o instalador oficial da VB-Audio: o usuario clica em "Install Driver".
Filename: "{tmp}\vbcable\VBCABLE_Setup_x64.exe"; WorkingDir: "{tmp}\vbcable"; \
  StatusMsg: "Instalando o VB-CABLE (microfone virtual da VB-Audio, www.vb-cable.com)..."; \
  Flags: waituntilterminated; Check: NeedsVBCable; AfterInstall: VBCableInstallAttempted
; Libera o audio do celular no Firewall do Windows (somente redes privadas). Apaga antes a regra
; de uma instalacao anterior, para nao acumular regras repetidas a cada atualizacao.
Filename: "{sys}\netsh.exe"; \
  Parameters: "advfirewall firewall delete rule name=""mic"" program=""{app}\micapp.exe"""; \
  Flags: runhidden waituntilterminated
Filename: "{sys}\netsh.exe"; \
  Parameters: "advfirewall firewall add rule name=""mic"" dir=in action=allow program=""{app}\micapp.exe"" enable=yes profile=private"; \
  StatusMsg: "Configurando o Firewall do Windows..."; Flags: runhidden waituntilterminated
; runasoriginaluser: abre como o usuario normal, nao como administrador (o instalador e admin).
Filename: "{app}\micapp.exe"; Description: "{cm:LaunchProgram,mic}"; Flags: nowait postinstall skipifsilent runasoriginaluser; Check: not NeedRestartAfterVBCable
; Atualizacao pelo proprio app (/AUTOUPDATE, em modo silencioso): reabre o mic no fim.
Filename: "{app}\micapp.exe"; Flags: nowait runasoriginaluser; Check: IsAutoUpdate

[UninstallRun]
; O micapp pode estar escondido na bandeja; fecha antes de remover os arquivos.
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

{ Instalador aberto pelo botao "Atualizar agora" do app (ver src/update.rs, INSTALLER_ARGS). }
function IsAutoUpdate(): Boolean;
begin
  Result := Pos('/AUTOUPDATE', Uppercase(GetCmdTail())) > 0;
end;

{ Ao atualizar, fecha o micapp (pode estar escondido na bandeja) para substituir o executavel. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM micapp.exe', '', SW_HIDE,
    ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

{ A VB-Audio recomenda reiniciar depois de instalar o VB-CABLE. }
function NeedRestart(): Boolean;
begin
  Result := VBCableInstalledNow;
end;
