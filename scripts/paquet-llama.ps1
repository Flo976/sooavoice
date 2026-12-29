<#
.SYNOPSIS
  Prépare llama-server (llama.cpp b13559 officiel) pour le correcteur : <Stage>\llama\vulkan et
  <Stage>\llama\cpu. Appelé par scripts\package.ps1.

.DESCRIPTION
  1. Récupère les archives officielles de la release b13559 de ggml-org/llama.cpp (Vulkan et
     processeur) dans le cache (target\llama-b13559 par défaut), sauf si elles y sont déjà.
  2. Vérifie leur taille et leur SHA-256, figés ci-dessous (valeurs publiées par GitHub pour la
     release, identiques aux archives mesurées dans docs/MESURES-correcteur.md).
  3. N'en garde que le nécessaire : llama-server.exe et les DLL qu'il charge (sans l'une d'elles,
     il ne démarre pas), plus ggml-vulkan.dll pour la variante Vulkan. Les variantes ggml-cpu-*.dll
     sont toutes gardées : llama.cpp choisit au lancement celle du processeur. Environ 50 Mo par
     dossier (dont 21 Mo de ggml-cpu identiques entre les deux, que la compression solide
     d'Inno Setup ne compte qu'une fois).
  4. Joint les licences : MIT de llama.cpp (installer\LICENCE-llama.cpp.txt) et LLVM OpenMP
     (libomp.dll, fichier de l'archive).

.EXAMPLE
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\paquet-llama.ps1 -Stage target\paquet
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\paquet-llama.ps1 -Stage D:\essai -Cache D:\archives
#>
param(
    [Parameter(Mandatory)][string]$Stage,  # dossier du paquet : llama\ y est (re)créé
    [string]$Cache                          # archives déjà téléchargées (défaut : target\llama-b13559)
)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Cache) { $Cache = Join-Path $repo 'target\llama-b13559' }
New-Item -ItemType Directory -Force -Path $Cache | Out-Null

$build = 'b13559'
$base = "https://github.com/ggml-org/llama.cpp/releases/download/$build"
# Variante, archive, taille (octets), SHA-256 (champ « digest » de l'API GitHub de la release)
$archives = @(
    @{ Variante = 'vulkan'; Name = "llama-$build-bin-win-vulkan-x64.zip"; Size = 31118973; Sha = '4d21c498e36e6ae685ad5a42deffb3b1824957e4fce7b522069fa341ee137031' }
    @{ Variante = 'cpu';    Name = "llama-$build-bin-win-cpu-x64.zip";    Size = 27737702; Sha = '12006875947be52fd210d0b764162e86838ad7624d6e837f9978f5da8a8c8344' }
)
# Ce que llama-server.exe charge (vérifié : il ne démarre pas sans chacun d'eux).
$communs = @('llama-server.exe', 'llama-server-impl.dll', 'llama-common.dll', 'llama.dll', 'mtmd.dll',
             'ggml.dll', 'ggml-base.dll', 'libomp.dll', 'LICENSE-LLVM-OpenMP')

function Test-Archive($path, $a) {
    if (-not (Test-Path $path)) { return $false }
    if ((Get-Item $path).Length -ne $a.Size) { return $false }
    return ((Get-FileHash -Algorithm SHA256 $path).Hash.ToLower() -eq $a.Sha)
}

$licence = Join-Path $repo 'installer\LICENCE-llama.cpp.txt'
if (-not (Test-Path $licence)) { throw "licence absente : $licence" }
$dest = Join-Path $Stage 'llama'
if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
New-Item -ItemType Directory -Force -Path $dest | Out-Null
Copy-Item -Force $licence $dest

foreach ($a in $archives) {
    $zip = Join-Path $Cache $a.Name
    if (-not (Test-Archive $zip $a)) {
        Write-Host "Téléchargement $($a.Name) ($([math]::Round($a.Size / 1MB)) Mo)..."
        $tmp = "$zip.part"
        # curl écrit sa progression sur la sortie d'erreur : elle ne doit pas arrêter le script.
        $ErrorActionPreference = 'Continue'
        & curl.exe -L --fail --retry 3 -C - -o $tmp "$base/$($a.Name)"
        $code = $LASTEXITCODE
        $ErrorActionPreference = 'Stop'
        if ($code -ne 0) { throw "téléchargement en échec : $($a.Name)" }
        Move-Item -Force $tmp $zip
        if (-not (Test-Archive $zip $a)) { Remove-Item $zip; throw "taille ou SHA-256 incorrect : $($a.Name)" }
    }
    Write-Host "OK (vérifié) $($a.Name)"

    # Extraction à part, puis copie de la seule liste voulue.
    $tmpDir = Join-Path $Cache "extrait-$($a.Variante)"
    if (Test-Path $tmpDir) { Remove-Item -Recurse -Force $tmpDir }
    Expand-Archive -LiteralPath $zip -DestinationPath $tmpDir
    $out = Join-Path $dest $a.Variante
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $noms = $communs + @(Get-ChildItem -LiteralPath $tmpDir -Filter 'ggml-cpu-*.dll' | ForEach-Object { $_.Name })
    if ($a.Variante -eq 'vulkan') { $noms += 'ggml-vulkan.dll' }
    if (-not ($noms -contains 'ggml-cpu-x64.dll')) { throw "ggml-cpu-x64.dll absent de $($a.Name)" }
    foreach ($n in $noms) {
        $f = Join-Path $tmpDir $n
        if (-not (Test-Path $f)) { throw "fichier manquant dans $($a.Name) : $n" }
        Copy-Item -Force $f $out
    }
    Remove-Item -Recurse -Force $tmpDir
    $mo = [math]::Round(((Get-ChildItem $out | Measure-Object Length -Sum).Sum) / 1MB)
    Write-Host "llama\$($a.Variante) : $($noms.Count) fichiers, $mo Mo"
}
