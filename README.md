<div align="center">

<img src="assets/readme/banner.svg" alt="Sooavoice — dictée vocale locale pour Windows" width="100%">

<br>

**Dictée vocale locale pour Windows, écrite en Rust.**<br>
Whisper sur GPU NVIDIA, texte tapé au curseur, mode réunion avec séparation des voix.<br>
*Pas de cloud, pas d'abonnement, pas d'audio conservé.*

<br>

![Rust](https://img.shields.io/badge/Rust-2024-0a1b3d?style=for-the-badge&logo=rust&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-11-2a5fcc?style=for-the-badge&logo=windows11&logoColor=white)
![CUDA](https://img.shields.io/badge/CUDA-13.1-14774f?style=for-the-badge&logo=nvidia&logoColor=white)
![Whisper](https://img.shields.io/badge/whisper.cpp-1.8.3-3b82f6?style=for-the-badge)
![Local](https://img.shields.io/badge/100%25-local-13316e?style=for-the-badge&logo=shield&logoColor=white)

[**Guide d'utilisation**](docs/UTILISATION.md) · [**Architecture**](docs/ARCHITECTURE.md) · [**Mesures**](docs/MESURES.md) · [**Notes modules**](docs/NOTES-MODULES.md)

</div>

---

## ✨ En bref

<table>
<tr>
<td width="50%" valign="top">

### 🎙️ Dictée au curseur
Activez l'écoute avec **Ctrl+Alt+Espace** et parlez. À chaque pause, la phrase est tapée **dans la fenêtre active** : Word, Gmail, Teams, VS Code…

</td>
<td width="50%" valign="top">

### ⚡ Rapide sur GPU
`large-v3-turbo` sur CUDA avec flash attention : **68 ms** de médiane par phrase, **1,05 %** de WER. Repli **automatique** sur CPU si le GPU est indisponible.

</td>
</tr>
<tr>
<td valign="top">

### 🗣️ Commandes vocales en malgache
**Apetaho** colle, **Fafao** efface, **Alefa** envoie Entrée. Ce sont des mots qu'aucune phrase française ne contient, donc ils ne se déclenchent pas par erreur.

</td>
<td valign="top">

### 👥 Mode réunion
Enregistre deux pistes (micro + son du PC), transcrit en direct, puis sépare les voix et nomme les intervenants. Le compte rendu est écrit en **Markdown + JSON**.

</td>
</tr>
<tr>
<td valign="top">

### 🖧 Relais Synergy
Si le curseur Synergy est sur le portable Linux, la phrase part au **relais Linux** de cette machine, sur un canal chiffré et authentifié, et y est tapée.

</td>
<td valign="top">

### 🛡️ Garde-fous
Les terminaux sont protégés par défaut. Rien n'est tapé pendant qu'un menu est ouvert. Win+L coupe l'écoute et jette ce qui était en cours. Un surveillant relance l'appli si elle plante.

</td>
</tr>
</table>

---

## 🔁 Comment ça marche

```mermaid
flowchart LR
    MIC(["🎙️ Micro<br/>WASAPI · cpal"]) --> VAD["🔇 VAD Silero<br/>détection des pauses"]
    VAD --> ENG{"🧠 Whisper<br/>large-v3-turbo"}
    ENG -- GPU CUDA --> TXT["📝 Texte<br/>vocabulaire + remplacements"]
    ENG -. repli CPU<br/>small-q5_1 .-> TXT
    TXT --> CMD{"🗣️ Commande<br/>vocale ?"}
    CMD -- non --> WIN["⌨️ SendInput<br/>au curseur"]
    CMD -- oui --> ACT["Apetaho · Fafao · Alefa"]
    WIN -. curseur Synergy<br/>sur une autre machine .-> RELAY["🖧 Relais Linux<br/>ChaCha20-Poly1305"]

    classDef night fill:#0a1b3d,stroke:#3b82f6,color:#fff
    classDef brand fill:#2a5fcc,stroke:#8fb6ff,color:#fff
    classDef ok fill:#14774f,stroke:#4fd39b,color:#fff
    class MIC,VAD night
    class ENG,CMD brand
    class TXT,WIN,ACT,RELAY ok
```

---

## 🗣️ Commandes vocales

Dites le mot **seul, entre deux pauses**. Dans une phrase, il est tapé normalement.

| Dire | Prononciation | En malgache | Action |
|:--|:--|:--|:--|
| **Apetaho** | *a-pé-ta-ou* | « colle-le » | `Ctrl+V` : colle le presse-papiers |
| **Fafao** | *fa-fa-ou* | « efface-le » | efface les **5 derniers mots** dictés |
| **Fafao daholo** | *fa-fa-ou da-ou-lou* | « efface tout » | efface **tout** ce que Sooavoice vient de taper |
| **Alefa** | *a-lé-f* | « vas-y », « envoie » | `Entrée`, avec des garde-fous de pause |

> [!TIP]
> Comme Whisper est forcé en français, il écrit ces mots de façons variables. Sooavoice accepte des dizaines de variantes (« Apetao », « Aleph », « Fafaux »…). Le prompt les fait reconnaître **46 fois sur 48**. Si Whisper les écrit encore autrement avec votre voix, l'apprentissage intégré les ajoute.

---

## 🎨 L'icône vous dit tout

| Couleur de la tuile « s » | État |
|:--|:--|
| 🔵 bleu nuit barré | écoute coupée |
| 🟢 vert | écoute en cours |
| 🔷 bleu clair | transcription d'une phrase |
| 🔴 rouge | erreur : l'infobulle dit pourquoi |
| ⚪ ardoise barrée | chargement du modèle |
| 🟧 cadre ambre | **CPU de secours** : plus lent, un peu moins précis |

| Raccourci | Action |
|:--|:--|
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Espace</kbd> | activer / couper l'écoute |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>M</kbd> | ajouter la sélection au vocabulaire |

---

## 📊 Performances

<div align="center">

| | WER | Latence médiane | p90 |
|:--|:--:|:--:|:--:|
| 🚀 **GPU turbo f16 + flash attention** *(défaut)* | **1,05 %** | **68 ms** | **87 ms** |
| 🐢 **CPU small-q5_1, fenêtre auto** *(secours)* | **4,31 %** | **382 ms** | **430 ms** |

<sub>RTX 5070 Ti · Core Ultra 7 265K · 105 phrases de synthèse (384 s d'audio) · moteur seul, modèle chargé</sub>

</div>

<details>
<summary><b>📈 Toutes les configurations comparées</b></summary>

<br>

Latence = durée de `whisper_full` pour une phrase, modèle déjà chargé, après échauffement. WER calculé en minuscules, ponctuation retirée, accents conservés.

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

**Constats**
- La flash attention divise la latence GPU par deux sans perte d'exactitude : elle est activée par défaut sur GPU.
- q5_0 ne fait gagner que de la VRAM, pas de latence, et perd un peu en exactitude : f16 est retenu.
- Réduire la fenêtre de l'encodeur (`audio_ctx`) fait partir large-v3-turbo en boucle (WER > 290 %) : c'est interdit sur GPU. Sur CPU avec small, une fenêtre d'au moins 512 trames divise la latence par 3 pour +0,4 point de WER.
- Erreurs restantes sur GPU : « bogue » → « box/bug », « neuf heures » → « 9 heures », « Sooatek » → « SOTEC/Sotek ». La table de remplacements sert à corriger ces cas.

</details>

> [!NOTE]
> Ces chiffres viennent de voix de synthèse Windows. L'objectif (< 5 % de WER) reste à vérifier sur une vraie voix avec le banc intégré : `sooavoice bench`.

---

## 🚀 Démarrage rapide

<details open>
<summary><b>1 · Prérequis</b></summary>

<br>

| Outil | Version testée |
|:--|:--|
| Rust stable `x86_64-pc-windows-msvc` | rustc 1.89 |
| Visual Studio 2022 Build Tools | MSVC 14.44 (CMake + Ninja inclus) |
| LLVM (libclang, pour bindgen) | `C:\Program Files\LLVM` |
| CUDA + carte NVIDIA | CUDA 13.1 · RTX 5070 Ti (`sm_120`) |

Les chemins sont tous posés dans `scripts\env.ps1` : si une version change, c'est le seul fichier à modifier.

</details>

**2 · Compiler, installer, télécharger les modèles**

```powershell
# Compiler (release + CUDA). Variantes : -Cpu (sans CUDA), -Test (tests unitaires)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1

# Copier dans %LOCALAPPDATA%\Programs\Sooavoice (dossier stable, à l'abri des cargo clean)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1

# Modèles dans %LOCALAPPDATA%\Sooavoice\models (taille et SHA-256 vérifiés)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1
```

**3 · Lancer** `%LOCALAPPDATA%\Programs\Sooavoice\sooavoice.exe`. L'icône apparaît près de l'horloge, et le bouton flottant en bas à droite. C'est prêt.

### 📦 Modèles

| Rôle | Fichier | Taille |
|:--|:--|--:|
| 🚀 Dictée GPU | `ggml-large-v3-turbo.bin` (f16) | 1,5 Go |
| 🐢 CPU de secours | `ggml-small-q5_1.bin` | 181 Mo |
| 🔇 Détection de voix | `ggml-silero-v6.2.0.bin` | 0,9 Mo |
| 👥 Réunion : segmentation | `pyannote-segmentation-3-0.onnx` | 6 Mo |
| 👥 Réunion : empreinte de locuteur | `3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx` | 27 Mo |

---

## 🧰 En ligne de commande

Sans argument, `sooavoice.exe` lance l'application. Les sous-commandes servent aux essais et aux mesures :

```text
sooavoice bench [--perso | --textes F] [--cpu] [--no-prompt] [--beam N]   # banc : lecture au micro
sooavoice bench --replay DOSSIER [--rapide] [--attente S] [...]           # rejeu d'une session enregistrée
sooavoice essai-saisie FICHIER.wav [--collage]                            # bout en bout jusqu'au texte tapé
sooavoice transcribe a.wav [b.wav…] [--cpu] [--prompt "…"] [--beam 5] [--vocab]
sooavoice bench-fichiers testdata\tts\refs.tsv [--cpu] [--repeat 3] [--quiet]
sooavoice reunion-fichier micro.wav systeme.wav [--reference reference.json]
sooavoice micros | devices | quitter
```

Options communes : `--model <fichier>`, `--threads N`, `--flash-attn on|off`, `--audio-ctx N` (0 = 30 s, -1 = auto), `--verbose`. Les WAV, quels que soient leur fréquence et leur nombre de canaux, sont rééchantillonnés en 16 kHz mono.

---

## 🖧 Relais Linux (Synergy)

Le dépôt est un workspace Cargo. Il contient l'appli Windows et deux crates sans whisper ni CUDA :

| Crate | Rôle |
|:--|:--|
| `crates/sooavoice-proto` | protocole commun : appairage, HMAC-SHA256, ChaCha20-Poly1305, anti-rejeu, découverte UDP (std seulement) |
| `crates/sooavoice-relais` | binaire Linux qui tape la phrase reçue, « Fafao » compris : X11 (xdotool, xclip, x11rb) ou Wayland/GNOME (portail RemoteDesktop, wl-clipboard) |

```bash
# depuis WSL ou Linux
CARGO_TARGET_DIR=~/.cache/sooavoice-target-linux cargo test -p sooavoice-proto -p sooavoice-relais
bash scripts/test-relais-wsl.sh          # relais (WSL, --dry-run) <-> émetteur Windows
bash scripts/install-relais-linux.sh     # sur la machine Linux
```

---

## 🗂️ Organisation du code

```text
sooavoice/
├── src/
│   ├── audio.rs · vad.rs          capture micro + détection de voix
│   ├── engine.rs · vocab.rs       Whisper, prompt de vocabulaire, remplacements
│   ├── voicecmd.rs · apprendre.rs commandes vocales malgaches + apprentissage
│   ├── erase.rs · relay.rs        « Fafao » et envoi vers le relais Synergy
│   ├── meeting/                   mode réunion : enregistrement, diarisation, empreintes, sorties
│   ├── ui/                        icône, bouton flottant, bulles, dialogues (Win32 natif)
│   └── supervisor.rs              surveillant qui relance l'appli après un crash
├── crates/
│   ├── sooavoice-proto/           protocole chiffré partagé
│   └── sooavoice-relais/          relais Linux (X11, Wayland/GNOME)
├── scripts/                       build, install, modèles, bancs de test
└── docs/                          utilisation, architecture, mesures
```

<details>
<summary><b>🔧 Problèmes de compilation connus (résolus)</b></summary>

<br>

- **nvcc échoue en silence (code 2)** quand `TEMP` contient un espace (`C:\Users\Florent Didelot\...`), parce que nvcc passe ce chemin sans guillemets à `cl.exe`. `env.ps1` impose donc `TEMP=C:\ProgramData\sooavoice-build\tmp`, un dossier réservé à l'utilisateur courant, à SYSTEM et aux Administrateurs.
- Les Build Tools n'ont pas l'intégration CUDA de MSBuild : le générateur **Ninja** est imposé (`CMAKE_GENERATOR=Ninja`).
- Avec `CMAKE_CUDA_ARCHITECTURES=120`, ggml compile pour `sm_120a`.
- `build.ps1` copie `cublas64_13.dll` et `cublasLt64_13.dll` (~500 Mo) à côté de l'exe. cudart est lié statiquement et cuBLAS est chargé en différé : sans ces DLL, l'appli démarre en CPU.
- Le crate `sherpa-onnx` télécharge ses DLL à la première compilation. Elles sont chargées par chemin complet, parce que Windows a un autre `onnxruntime.dll` dans System32.
- Les fichiers PowerShell sont enregistrés en UTF-8 avec BOM, sinon PowerShell 5.1 abîme les accents.

</details>

---

<div align="center">

**Sooavoice** est un outil interne de **Sooatek**.

<sub>Fait avec 🦀 Rust, ☕ et beaucoup de « Fafao ».</sub>

</div>
