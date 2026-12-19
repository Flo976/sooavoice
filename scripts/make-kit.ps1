<#
.SYNOPSIS
  Assemble le kit d'essai de Sooavoice pour un PC tiers : une archive .zip à déplier, avec son
  script d'installation (scripts\kit\installer.ps1). Ne publie rien, n'envoie rien.

.DESCRIPTION
  Le kit contient l'exe compilé SANS CUDA (il tourne sur tout PC x64 avec AVX2, sans carte
  NVIDIA), les DLL de sherpa-onnx (voix), le runtime Visual C++ posé à côté de l'exe (aucune
  installation, aucun droit administrateur) et la liste des empreintes. Les modèles n'y sont pas :
  l'installation les télécharge.

  L'exe doit venir d'une compilation faite HORS du profil Windows (sources, registre cargo et
  dossier cible), sinon le nom du compte reste écrit des centaines de fois dans le binaire. Le
  script refuse un binaire où il le trouve. Compilation attendue :
    git archive HEAD | tar -x -C C:\ProgramData\sooavoice-build\kit\src
    . .\scripts\env.ps1 -Cpu
    $env:CARGO_HOME = 'C:\ProgramData\sooavoice-build\kit\cargo-home'
    $env:CARGO_TARGET_DIR = 'C:\ProgramData\sooavoice-build\kit\target'
    cargo build --release --locked --no-default-features --bin sooavoice   (depuis ...\kit\src)

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\make-kit.ps1
#>
param(
    [string]$Cible = 'C:\ProgramData\sooavoice-build\kit\target\release',
    [string]$Sortie = 'C:\ProgramData\sooavoice-build\kit\dist'
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $Cible 'sooavoice.exe'
if (-not (Test-Path $exe)) { throw "exe introuvable : $exe (voir la compilation attendue en tête de ce script)" }

# Runtime Visual C++ redistribuable (copie « à côté de l'exe », permise par sa licence).
$crt = Get-ChildItem 'C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT' -Directory |
    Sort-Object FullName | Select-Object -Last 1
if (-not $crt) { throw "runtime Visual C++ redistribuable introuvable dans les Build Tools" }

$version = (& $exe --version | Out-String).Trim() -replace '^\S+\s+', ''
if ($version -notmatch '^\d+\.\d+') { throw "version illisible : « $version »" }
$nom = "sooavoice-kit-$version-cpu"
# L'ancien zip part tout de suite : un échec plus bas ne doit pas laisser un kit périmé à envoyer.
$zip = Join-Path $Sortie "$nom.zip"
if (Test-Path $zip) { Remove-Item $zip }
$dossier = Join-Path $Sortie $nom
if (Test-Path $dossier) { Remove-Item -Recurse -Force $dossier }
New-Item -ItemType Directory -Force -Path $dossier | Out-Null

$binaires = @(
    @{ De = $exe },
    @{ De = (Join-Path $Cible 'sherpa-onnx-c-api.dll') },
    @{ De = (Join-Path $Cible 'onnxruntime.dll') },
    @{ De = (Join-Path $Cible 'onnxruntime_providers_shared.dll') },
    @{ De = (Join-Path $crt.FullName 'msvcp140.dll') },
    @{ De = (Join-Path $crt.FullName 'vcruntime140.dll') },
    @{ De = (Join-Path $crt.FullName 'vcruntime140_1.dll') }
)
foreach ($b in $binaires) {
    if (-not (Test-Path $b.De)) { throw "fichier manquant : $($b.De)" }
    Copy-Item $b.De $dossier
}

# Rien de propre à ce PC dans les binaires : nom du compte, dossier du profil (forme longue et
# courte), chacun de ses mots, nom du PC. Sans tenir compte de la casse, en
# UTF-8 comme en UTF-16.
$profil = Split-Path -Leaf $env:USERPROFILE
$court = Split-Path -Leaf ((New-Object -ComObject Scripting.FileSystemObject).GetFolder($env:USERPROFILE).ShortPath)
$interdits = @($env:USERNAME, $profil, $court, $env:COMPUTERNAME, ($profil -replace ' ', '%20')) +
    @(($env:USERNAME, $profil) -split '[\s._-]+' | Where-Object { $_.Length -ge 4 }) |
    Where-Object { $_ } | ForEach-Object { $_.ToLowerInvariant() } | Select-Object -Unique
$l1 = [Text.Encoding]::GetEncoding(28591)   # un octet = un caractère
foreach ($f in Get-ChildItem $dossier -File) {
    $texte = $l1.GetString([IO.File]::ReadAllBytes($f.FullName)).ToLowerInvariant()
    foreach ($mot in $interdits) {
        $u16 = $l1.GetString([Text.Encoding]::Unicode.GetBytes($mot))
        if ($texte.Contains($l1.GetString([Text.Encoding]::UTF8.GetBytes($mot))) -or $texte.Contains($u16)) {
            throw "$($f.Name) contient une trace de ce PC (compte, profil ou nom du PC) : compiler hors du profil (voir l'en-tête)."
        }
    }
}

# Scripts et notice en UTF-8 avec BOM (PowerShell 5.1 lit sinon les accents de travers).
$bom = New-Object Text.UTF8Encoding $true
[IO.File]::WriteAllText((Join-Path $dossier 'installer.ps1'), [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'kit\installer.ps1')), $bom)
# Fins de ligne Windows : l'ancien Bloc-notes affiche sinon la notice sur une seule ligne.
[IO.File]::WriteAllText((Join-Path $dossier 'LISEZMOI.txt'), ([IO.File]::ReadAllText((Join-Path $PSScriptRoot 'kit\LISEZMOI.txt')) -replace "`r?`n", "`r`n"), $bom)

# Empreintes des fichiers que l'installation copie (format « sha256  nom »).
$lignes = foreach ($b in $binaires) {
    $n = Split-Path -Leaf $b.De
    '{0}  {1}' -f (Get-FileHash -Algorithm SHA256 (Join-Path $dossier $n)).Hash.ToLower(), $n
}
[IO.File]::WriteAllLines((Join-Path $dossier 'empreintes.txt'), $lignes, (New-Object Text.UTF8Encoding $false))

# Pas Compress-Archive : sous PowerShell 5.1 il écrit des « \ » dans les chemins de l'archive,
# que les outils autres que Windows déplient de travers.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($f in Get-ChildItem $dossier -File | Sort-Object Name) {
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $f.FullName, "$nom/$($f.Name)", [IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally { $archive.Dispose() }
$z = Get-Item $zip
Write-Host "Kit     : $($z.FullName)"
Write-Host "Taille  : $($z.Length) octets ($([math]::Round($z.Length / 1MB, 1)) Mo)"
Write-Host "SHA-256 : $((Get-FileHash -Algorithm SHA256 $zip).Hash.ToLower())"
