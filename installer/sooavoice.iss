; Installateur de Sooavoice (Inno Setup 6). Fabriqué par scripts\package.ps1 :
;   ISCC /DAppVersion=0.1.0 /DStage=<dossier préparé> /O<sortie> installer\sooavoice.iss
; Par utilisateur, sans droits administrateur, dans %LOCALAPPDATA%\Programs\Sooavoice.
; Les modèles (1,9 Go) ne sont pas dans l'installateur : scripts\fetch-models.ps1 les télécharge
; et vérifie leur SHA-256 à la fin de l'installation.

#ifndef AppVersion
  #error AppVersion manquant (lancer scripts\package.ps1)
#endif
#ifndef Suffixe
  #define Suffixe ""
#endif
#ifndef Stage
  #error Stage manquant (lancer scripts\package.ps1)
#endif

[Setup]
AppId={{6F0C3B0E-52C7-4B58-9E0B-6B1F6C1D8A41}
AppName=Sooavoice
AppVersion={#AppVersion}
AppVerName=Sooavoice {#AppVersion}
AppPublisher=Sooatek
AppPublisherURL=https://github.com/Flo976/sooavoice
AppSupportURL=https://github.com/Flo976/sooavoice/issues
DefaultDirName={localappdata}\Programs\Sooavoice
DisableDirPage=auto
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputBaseFilename=Sooavoice-Setup-{#AppVersion}{#Suffixe}
SetupIconFile=..\res\sooavoice.ico
UninstallDisplayIcon={app}\sooavoice.exe
UninstallDisplayName=Sooavoice
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
LZMAUseSeparateProcess=yes
CloseApplications=no
InfoBeforeFile=avant.txt

[Languages]
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "modeles"; Description: "Télécharger les modèles de reconnaissance vocale (1,9 Go, vérifiés)"
Name: "demarrage"; Description: "Lancer Sooavoice au démarrage de Windows (écoute coupée)"
Name: "bureau"; Description: "Créer une icône sur le Bureau"; Flags: unchecked

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Sooavoice"; Filename: "{app}\sooavoice.exe"
Name: "{userprograms}\Sooavoice - télécharger les modèles"; Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -ExecutionPolicy Bypass -NoExit -File ""{app}\scripts\fetch-models.ps1"""; IconFilename: "{app}\sooavoice.exe"
Name: "{userdesktop}\Sooavoice"; Filename: "{app}\sooavoice.exe"; Tasks: bureau

[Registry]
; Même valeur que l'option « Démarrer avec Windows » du menu de l'application.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Sooavoice"; ValueData: """{app}\sooavoice.exe"" --autostart"; Tasks: demarrage

[Run]
Filename: "{app}\sooavoice.exe"; Description: "Lancer Sooavoice"; Flags: nowait postinstall skipifsilent

[Code]
// Arrête Sooavoice s'il tourne depuis CE dossier : arrêt propre demandé, puis fin forcée du reste
// (le surveillant relancerait l'application). Une copie lancée d'ailleurs n'est pas touchée.
procedure StopRunning(Dir: String);
var
  Code: Integer;
  Cmd: String;
begin
  Cmd := '$d=''' + Dir + '\''; ' +
    '$p={ Get-Process sooavoice -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($d,[StringComparison]::OrdinalIgnoreCase) } }; ' +
    'if(& $p){ Start-Process ($d+''sooavoice.exe'') quitter; Start-Sleep 3; & $p | Stop-Process -Force; Start-Sleep 1 }';
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -ExecutionPolicy Bypass -Command "' + Cmd + '"', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

#if Suffixe == "-vulkan"
// La variante Vulkan ne démarre pas sans vulkan-1.dll (livrée par les pilotes graphiques).
function InitializeSetup(): Boolean;
begin
  Result := FileExists(ExpandConstant('{sys}\vulkan-1.dll'));
  if not Result then
    SuppressibleMsgBox('Vulkan est absent de ce PC (vulkan-1.dll).' + #13#10 + #13#10 +
      'Mettez à jour le pilote de la carte graphique, ou installez la version standard de Sooavoice, qui fonctionne aussi sur le processeur.',
      mbError, MB_OK, IDOK);
end;
#endif

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopRunning(ExpandConstant('{app}'));
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if (CurStep = ssPostInstall) and WizardIsTaskSelected('modeles') then
  begin
    WizardForm.StatusLabel.Caption := 'Téléchargement des modèles (1,9 Go) : voir la fenêtre noire...';
    if (not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
        '-NoProfile -ExecutionPolicy Bypass -File "' + ExpandConstant('{app}') + '\scripts\fetch-models.ps1"',
        '', SW_SHOW, ewWaitUntilTerminated, Code)) or (Code <> 0) then
      SuppressibleMsgBox('Les modèles ne sont pas tous téléchargés.' + #13#10 + #13#10 +
        'Sooavoice est installé, mais ne transcrira pas sans eux. Vérifiez la connexion, puis lancez ' +
        '« Sooavoice - télécharger les modèles » depuis le menu Démarrer : le téléchargement reprend où il s''est arrêté.',
        mbError, MB_OK, IDOK);
  end;
end;

function InitializeUninstall(): Boolean;
begin
  StopRunning(ExpandConstant('{app}'));
  Result := True;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Cmd: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    // Démarrage avec Windows : retiré seulement s'il désigne CETTE copie.
    if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Sooavoice', Cmd)
       and (Pos(Lowercase(ExpandConstant('{app}\')), Lowercase(Cmd)) > 0) then
    begin
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Sooavoice');
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run', 'Sooavoice');
    end;
    // Données gardées par défaut (et toujours en mode silencieux) : modèles, réglages, historique.
    if (not UninstallSilent) and (MsgBox('Supprimer aussi les modèles téléchargés, vos réglages, votre vocabulaire et votre historique ?' + #13#10 + #13#10 +
        'Non : ils sont gardés pour une prochaine installation.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES) then
    begin
      DelTree(ExpandConstant('{localappdata}\Sooavoice'), True, True, True);
      DelTree(ExpandConstant('{userappdata}\Sooavoice'), True, True, True);
    end;
  end;
end;
