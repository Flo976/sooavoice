# Installe Sooavoice sans clic, depuis la derniere version publiee sur GitHub :
#
#   irm https://raw.githubusercontent.com/Flo976/sooavoice/main/install.ps1 | iex
#
# Etapes : telecharge Sooavoice-Setup-<version>.exe, verifie son SHA-256 (fichier .sha256 de la
# meme version), l'installe en silence dans %LOCALAPPDATA%\Programs\Sooavoice (sans droits
# administrateur), telecharge et verifie les modeles (1,9 Go), puis lance l'application.
# Le correcteur (llama-server) est installe ; son modele (1,3 ou 2,7 Go) seulement sur demande.
#
# Reglages, a poser avant la commande :
#   $env:SOOAVOICE_VERSION = 'v0.1.0'     version precise (defaut : la derniere)
#   $env:SOOAVOICE_SANS_MODELES = '1'     ne telecharge pas les modeles
#   $env:SOOAVOICE_CORRECTEUR = '1'       telecharge aussi le modele du correcteur : 2,7 Go avec
#                                         une carte NVIDIA, 1,3 Go sinon ; '2B' ou '4B' pour forcer
#   $env:SOOAVOICE_SANS_LANCEMENT = '1'   ne lance pas l'application a la fin
#   $env:SOOAVOICE_SANS_DEMARRAGE = '1'   ne lance pas Sooavoice au demarrage de Windows
#   $env:SOOAVOICE_VARIANTE = 'vulkan'   'cuda' (NVIDIA ou processeur) ou 'vulkan' (Radeon, Arc) ;
#                                         defaut : choisie selon la carte graphique
#   $env:SOOAVOICE_DOSSIER = 'D:\Sooavoice'  autre dossier d'installation
#
# Ce fichier reste en ASCII : Windows PowerShell 5.1 lit en Latin-1 un script recu par irm.

function Install-Sooavoice {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $repo = 'Flo976/sooavoice'

    if (-not [Environment]::Is64BitOperatingSystem) { throw 'Sooavoice demande un Windows 64 bits.' }
    $api = if ($env:SOOAVOICE_VERSION) { "https://api.github.com/repos/$repo/releases/tags/$($env:SOOAVOICE_VERSION)" }
           else { "https://api.github.com/repos/$repo/releases/latest" }
    Write-Host "[1/5] Recherche de la version ($api)"
    $rel = Invoke-RestMethod -Uri $api -Headers @{ 'User-Agent' = 'sooavoice-install' }
    # Variante : NVIDIA ou aucune carte -> standard (CUDA, repli processeur) ; Radeon ou Arc -> Vulkan.
    $variante = $env:SOOAVOICE_VARIANTE
    if (-not $variante) {
        $cartes = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
        $vk = Test-Path (Join-Path $env:SystemRoot 'System32\vulkan-1.dll')
        $variante = if ($cartes -match 'NVIDIA') { 'cuda' } elseif ($vk -and ($cartes -match 'Radeon|AMD|Intel\(R\) Arc')) { 'vulkan' } else { 'cuda' }
        Write-Host "      Carte graphique : $($cartes -join ', ') -> variante $variante"
    }
    $motif = if ($variante -eq 'vulkan') { '^Sooavoice-Setup-[0-9.]+-vulkan\.exe$' } else { '^Sooavoice-Setup-[0-9.]+\.exe$' }
    $setup = $rel.assets | Where-Object { $_.name -match $motif } | Select-Object -First 1
    $sum = $rel.assets | Where-Object { $_.name -eq "$($setup.name).sha256" } | Select-Object -First 1
    if (-not $setup -or -not $sum) { throw "La version $($rel.tag_name) n'a pas d'installateur ou pas de fichier .sha256 (variante $variante)." }

    $dir = Join-Path $env:TEMP 'sooavoice-install'
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $exe = Join-Path $dir $setup.name
    Write-Host "[2/5] Telechargement de $($setup.name) ($([math]::Round($setup.size / 1MB)) Mo)"
    # curl ecrit sa progression sur la sortie d'erreur : elle ne doit pas arreter le script.
    $ErrorActionPreference = 'Continue'
    & curl.exe -L --fail --retry 3 -C - -o $exe $setup.browser_download_url
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($code -ne 0) { throw 'Telechargement en echec. Relancez la commande : il reprend ou il s''est arrete.' }
    $expected = ((Invoke-RestMethod -Uri $sum.browser_download_url -Headers @{ 'User-Agent' = 'sooavoice-install' }) -split '\s+')[0].ToLower()
    $actual = (Get-FileHash -Algorithm SHA256 $exe).Hash.ToLower()
    if ($expected -notmatch '^[0-9a-f]{64}$' -or $actual -ne $expected) {
        Remove-Item -Force $exe
        throw "SHA-256 incorrect (attendu $expected, obtenu $actual). Fichier supprime : relancez la commande."
    }
    Write-Host "      SHA-256 verifie : $actual"

    Write-Host '[3/5] Installation (silencieuse, sans droits administrateur)'
    $app = if ($env:SOOAVOICE_DOSSIER) { $env:SOOAVOICE_DOSSIER } else { Join-Path $env:LOCALAPPDATA 'Programs\Sooavoice' }
    $tasks = if ($env:SOOAVOICE_SANS_DEMARRAGE) { '!modeles,!correcteur,!demarrage' } else { '!modeles,!correcteur' }
    $p = Start-Process -FilePath $exe -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/MERGETASKS=`"$tasks`"", "/DIR=`"$app`"" -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "L'installateur a rendu le code $($p.ExitCode)." }
    $bin = Join-Path $app 'sooavoice.exe'
    if (-not (Test-Path $bin)) { throw "Installation incomplete : $bin est absent." }
    Remove-Item -Force $exe

    # Correcteur : 'auto' (selon la carte, comme l'application), sauf '2B' / '4B' forces.
    $corr = @()
    if ($env:SOOAVOICE_CORRECTEUR) {
        $v = $env:SOOAVOICE_CORRECTEUR.Trim().ToUpper()
        $corr = @('-Correcteur', $(if ($v -eq '2B' -or $v -eq '4B') { $v } else { 'auto' }))
    }
    $fetch = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $app 'scripts\fetch-models.ps1')) + $corr
    $models = $true
    if ($env:SOOAVOICE_SANS_MODELES -and $corr.Count -eq 0) {
        Write-Host '[4/5] Modeles : ignores (SOOAVOICE_SANS_MODELES)'
        $models = $false
    } else {
        if ($env:SOOAVOICE_SANS_MODELES) {
            Write-Host '[4/5] Modele du correcteur seul (SOOAVOICE_SANS_MODELES ; 1,3 ou 2,7 Go, verifie)'
            $fetch += '-CorrecteurSeul'
            $models = $false
        } elseif ($corr.Count -gt 0) {
            Write-Host '[4/5] Modeles (1,9 Go) et correcteur (1,3 ou 2,7 Go), taille et SHA-256 verifies'
        } else {
            Write-Host '[4/5] Modeles (1,9 Go, taille et SHA-256 verifies)'
        }
        $ErrorActionPreference = 'Continue'
        & powershell.exe @fetch
        $code = $LASTEXITCODE
        $ErrorActionPreference = 'Stop'
        if ($code -ne 0) {
            $models = $false
            Write-Warning "Modeles incomplets. Relancez : powershell -ExecutionPolicy Bypass -File `"$app\scripts\fetch-models.ps1`" $($corr -join ' ')"
        }
    }

    if ($env:SOOAVOICE_SANS_LANCEMENT) {
        Write-Host '[5/5] Lancement : ignore (SOOAVOICE_SANS_LANCEMENT)'
    } else {
        Write-Host '[5/5] Lancement'
        Start-Process -FilePath $bin
    }

    Write-Host ''
    Write-Host "Sooavoice $($rel.tag_name) est installe."
    Write-Host "  Programme : $bin"
    Write-Host "  Modeles   : $(Join-Path $env:LOCALAPPDATA 'Sooavoice\models')$(if (-not $models) { ' (INCOMPLETS)' })"
    Write-Host "  Reglages  : $(Join-Path $env:APPDATA 'Sooavoice\config.toml')"
    Write-Host "  Journaux  : $(Join-Path $env:LOCALAPPDATA 'Sooavoice\logs')"
    Write-Host '  Usage     : Ctrl+Alt+Espace active ou coupe l''ecoute. Icone "s" pres de l''horloge.'
}
Install-Sooavoice
