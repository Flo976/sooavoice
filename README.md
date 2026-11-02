# Sooavoice

Dictée vocale locale pour Windows, en Rust : on parle, le texte est tapé au curseur dans
l'application active. Reconnaissance par Whisper (whisper.cpp via `whisper-rs`) sur GPU
NVIDIA (CUDA), avec repli automatique sur un modèle plus petit sur CPU. Rien ne sort du PC.

> État : **MVP dictée intégré** (icône de notification, bouton flottant, raccourcis globaux,
> écoute continue avec détection de voix, saisie au curseur, vocabulaire, remplacements,
> historique, banc de mesure, commandes vocales « Sooa colle », « Sooaclean » / « Sooaclean full »
> qui effacent ce que Sooavoice vient de taper) et **mode réunion** (deux pistes micro + son de
> l'ordinateur, transcription en direct, passe finale avec séparation des voix, empreintes vocales
> opt-in chiffrées, sorties Markdown et JSON ; la dictée et les commandes vocales sont suspendues
> pendant la réunion). **Relais Synergy** : quand le curseur Synergy est sur une autre machine, rien
> n'est tapé sur Windows ; la phrase part au relais Linux de cette machine
> (`crates/sooavoice-relais`, chiffré et authentifié, « Sooaclean » compris), sinon au
> presse-papiers. Terminaux protégés par défaut ; avec `allow_terminals`, jamais de touche Entrée. Guide :
> [docs/UTILISATION.md](docs/UTILISATION.md).
> Mesures : [docs/MESURES.md](docs/MESURES.md). Architecture : [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Prérequis (poste de développement)

- Rust stable `x86_64-pc-windows-msvc` (testé avec rustc 1.89)
- Visual Studio 2022 Build Tools (MSVC 14.44) — CMake et Ninja fournis avec
- LLVM (libclang, pour bindgen) dans `C:\Program Files\LLVM`
- CUDA 13.1 (GPU testé : RTX 5070 Ti, architecture `sm_120`)

Les chemins sont posés explicitement dans `scripts\env.ps1` (à ajuster si une version change).

## Compiler

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1          # release + CUDA
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Cpu     # sans CUDA
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Test    # tests unitaires
```

Depuis WSL : `powershell.exe -NoProfile -ExecutionPolicy Bypass -File "C:\Users\...\sooavoice\scripts\build.ps1"`.

Le script copie `cublas64_13.dll` et `cublasLt64_13.dll` (~500 Mo) à côté du `.exe`
(cudart est lié statiquement ; cuBLAS est chargé en différé : sans ces DLL, l'appli démarre en CPU).
Le crate `sherpa-onnx` (mode réunion) télécharge ses DLL précompilées à la première compilation et
les copie dans `target\release` (`sherpa-onnx-c-api.dll`, `onnxruntime.dll`) ; elles sont chargées
en différé, par chemin complet (Windows a un autre `onnxruntime.dll` dans System32).

Copie dans un dossier stable (`%LOCALAPPDATA%\Programs\Sooavoice`), d'où lancer l'appli :

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
```

## Modèles

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1              # modèles utilisés
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1 -Candidates  # + variantes comparées
```

Téléchargés dans `%LOCALAPPDATA%\Sooavoice\models` (taille et SHA-256 vérifiés) :

| Rôle | Fichier | Taille |
|------|---------|--------|
| GPU | `ggml-large-v3-turbo.bin` (f16) | 1,5 Go |
| CPU de secours | `ggml-small-q5_1.bin` | 181 Mo |
| VAD | `ggml-silero-v6.2.0.bin` | 0,9 Mo |
| Réunion : segmentation des voix | `pyannote-segmentation-3-0.onnx` | 6 Mo |
| Réunion : empreinte de locuteur | `3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx` | 27 Mo |

## Utilisation

Sans argument, `sooavoice.exe` lance l'application (voir [docs/UTILISATION.md](docs/UTILISATION.md)).
Sous-commandes en console :

```text
sooavoice bench [--perso | --textes F] [--cpu] [--no-prompt] [--beam N]   # banc : lecture au micro
sooavoice bench --replay DOSSIER [--rapide] [--attente S] [...]  # rejeu d'une session enregistrée
sooavoice essai-saisie FICHIER.wav [--collage]     # bout en bout jusqu'au texte tapé (fenêtre d'essai)
sooavoice quitter                                  # arrêt propre de l'instance en cours
sooavoice micros                                   # micros vus par Windows
sooavoice devices                                  # périphériques ggml et VRAM libre
sooavoice transcribe a.wav [b.wav…] [--cpu] [--prompt "Sooatek, …"] [--beam 5] [--vocab]
sooavoice bench-fichiers testdata\tts\refs.tsv [--cpu] [--repeat 3] [--quiet]   # moteur seul
sooavoice reunion-fichier micro.wav systeme.wav [--reference reference.json] [...]  # mode réunion sur fichiers
```

Options communes : `--model <fichier>`, `--threads N`, `--flash-attn on|off`,
`--audio-ctx N` (0 = fenêtre complète de 30 s, -1 = automatique), `--verbose`.
Les WAV de toute fréquence / nombre de canaux sont rééchantillonnés en 16 kHz mono.

Banc de test synthétique : `scripts\make-test-wavs.ps1` lit `testdata\phrases.txt` avec les
voix françaises de Windows (Hortense en SAPI, Julie et Paul en OneCore) et produit
`testdata\tts\*.wav` + `refs.tsv` (non versionnés).

## Mesures du socle (moteur seul, 1er novembre 2026, RTX 5070 Ti, Core Ultra 7 265K)

Mesures de la chaîne complète : [docs/MESURES.md](docs/MESURES.md).

Banc : 105 phrases synthétiques (35 phrases × 3 voix, 2,3 à 5,8 s, 384 s d'audio, 1044 mots).
Latence = durée de `whisper_full` pour une phrase, modèle déjà chargé, après échauffement.
WER : minuscules, ponctuation retirée, accents conservés.

| Configuration | WER | Latence médiane | p90 | VRAM (pic, en plus) |
|---|---|---|---|---|
| **GPU turbo f16 + flash attention, glouton (défaut)** | **1,05 %** | **68 ms** | **87 ms** | ~2,1 Go |
| GPU turbo f16, glouton, sans flash attention | 1,05 % | 138 ms | 159 ms | ~2,3 Go |
| GPU turbo f16 + FA, faisceau 5 | 0,86 % | 92 ms | 128 ms | ~2,1 Go |
| GPU turbo q8_0 sans FA | 1,05 % | 139 ms | 162 ms | ~1,6 Go |
| GPU turbo q5_0 + FA | 1,34 % | 70 ms | 89 ms | ~1,1 Go |
| **CPU small-q5_1, fenêtre auto (défaut CPU)** | **4,31 %** | **382 ms** | **430 ms** | — |
| CPU small-q5_1, fenêtre complète | 3,93 % | 1299 ms | 1360 ms | — |
| CPU base f16, fenêtre complète + FA | 9,10 % | 540 ms | 553 ms | — |

Chargement du modèle : 0,95 s (turbo f16, GPU), 0,14 s (small-q5_1, CPU).

Constats :
- Flash attention divise la latence GPU par deux sans perte : activée par défaut sur GPU.
- q5_0 ne fait gagner que de la VRAM (pas de latence) et perd un peu en exactitude : f16 retenu.
- Réduire la fenêtre de l'encodeur (`audio_ctx`) fait partir large-v3-turbo en boucle
  (WER > 290 %) : interdit sur GPU. Sur CPU avec small, une fenêtre de 512 trames minimum
  divise la latence par 3 pour +0,4 point de WER.
- Erreurs restantes sur GPU : « bogue » → « box/bug », « neuf heures » → « 9 heures »,
  « Sooatek » → « SOTEC/Sotek » (le contexte `--prompt` corrige « Antananarivo » mais pas
  « Sooatek » tel que prononcé par la voix de synthèse : la table de remplacements est prévue
  pour ça).
- Ces chiffres viennent de voix de synthèse ; le critère (< 5 % de WER) devra être vérifié
  sur la voix de Florent avec le banc intégré.

## Problèmes de compilation connus (résolus)

- **nvcc échoue en silence (code 2)** quand `TEMP` contient un espace
  (`C:\Users\Florent Didelot\...`) : nvcc passe ce chemin sans guillemets à `cl.exe`.
  `env.ps1` impose `TEMP=C:\ProgramData\sooavoice-build\tmp` (dossier réservé à l'utilisateur
  courant, SYSTEM et Administrateurs : `C:\ProgramData` est lisible par tous par défaut).
- Les Build Tools n'ont pas l'intégration CUDA de MSBuild : générateur **Ninja** imposé
  (`CMAKE_GENERATOR=Ninja`).
- `CMAKE_CUDA_ARCHITECTURES=120` : ggml compile alors pour `sm_120a`.
- Fichiers PowerShell enregistrés en UTF-8 avec BOM (sinon PowerShell 5.1 abîme les accents).

## Relais Linux (workspace Cargo)

- `crates/sooavoice-proto` : protocole commun (appairage, HMAC-SHA256, ChaCha20-Poly1305,
  anti-rejeu, découverte UDP), std seulement.
- `crates/sooavoice-relais` : binaire Linux (X11 : xdotool, xclip, x11rb), sans whisper ni CUDA.

```bash
# depuis WSL ou Linux
CARGO_TARGET_DIR=~/.cache/sooavoice-target-linux cargo test -p sooavoice-proto -p sooavoice-relais
bash scripts/test-relais-wsl.sh          # relais Linux (WSL, --dry-run) <-> émetteur Windows
bash scripts/install-relais-linux.sh     # sur la machine Linux
```

`cargo build` à la racine (Windows) ne compile que l'appli. Guide : docs/UTILISATION.md § 2 bis.

## Architecture

Voir [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) et [docs/NOTES-MODULES.md](docs/NOTES-MODULES.md).
Threads : `sv-audio` (cpal → 16 kHz → Silero VAD → phrases) → `sv-engine` (Whisper GPU/CPU,
nettoyage, remplacements) → `sv-output` (frappe SendInput Unicode, historique) ; le thread
principal porte la boucle de messages Win32 (icône, bouton, raccourcis, dialogues).
Mode réunion : `src/meeting/` (capture loopback, enregistrement temporaire, passe finale,
diarisation, empreintes, sorties) ; interface `src/ui/meeting_window.rs` et `src/ui/forms.rs`,
charte graphique centralisée dans `src/ui/theme.rs`.
