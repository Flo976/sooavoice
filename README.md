<div align="center">

<img src="assets/readme/banner.svg" alt="Sooavoice — dictée vocale locale pour Windows" width="100%">

<br>

**Parlez, c'est tapé. Demandez, c'est fait.**<br>
Dictée vocale locale pour Windows : Whisper sur votre carte graphique, texte tapé au curseur,<br>
réunions transcrites avec les voix séparées, et un mode pilote qui commande le PC à la voix.<br>
*La dictée n'envoie rien sur Internet et ne garde aucun son.*

<br>

[![Télécharger pour Windows](https://img.shields.io/badge/T%C3%A9l%C3%A9charger-Sooavoice%20pour%20Windows-2a5fcc?style=for-the-badge&logo=windows11&logoColor=white)](https://github.com/Flo976/sooavoice/releases/latest)

![Version](https://img.shields.io/github/v/release/Flo976/sooavoice?style=for-the-badge&label=version&color=14774f)
![Rust](https://img.shields.io/badge/Rust-2024-0a1b3d?style=for-the-badge&logo=rust&logoColor=white)
![GPU](https://img.shields.io/badge/GPU-NVIDIA%20%C2%B7%20Radeon%20%C2%B7%20Arc-14774f?style=for-the-badge&logo=nvidia&logoColor=white)
![Local](https://img.shields.io/badge/dict%C3%A9e-100%25%20locale-13316e?style=for-the-badge&logo=shield&logoColor=white)
[![Licence](https://img.shields.io/badge/licence-PolyForm%20Noncommercial-0a1b3d?style=for-the-badge)](LICENSE.md)

[**L'interface**](#-linterface) · [**Installer**](#-installation) · [**Pour Claude**](#-pour-claude-et-les-autres-agents) · [**Guide d'utilisation**](docs/UTILISATION.md) · [**Architecture**](docs/ARCHITECTURE.md) · [**Mesures**](docs/MESURES.md)

<br>

<img src="assets/readme/accueil.png" alt="Accueil de Sooavoice : micro coupé, dictée ou mode pilote, dernières dictées, réunion et ajout d'un mot" width="92%">

</div>

---

## 🪟 L'interface

Une grande fenêtre où chaque réglage a une seule place, avec une recherche (<kbd>Ctrl</kbd> + <kbd>F</kbd>). Le clic droit sur l'icône ne garde que l'essentiel : ouvrir Sooavoice, couper le micro, dicter, piloter, démarrer une réunion, ajouter un mot, quitter. Thème clair, sombre, ou comme Windows.

<table>
<tr>
<td width="50%" valign="top">
<img src="assets/readme/dictee.png" alt="Page Dictée : micro, langue, écriture pendant la parole, correction automatique, commandes vocales">
<br><b>Dictée.</b> Le micro, la langue (français ou malgache), les mots qui s'écrivent pendant que vous parlez, la correction automatique et les commandes vocales.
</td>
<td width="50%" valign="top">
<img src="assets/readme/compte-rendu.png" alt="Compte rendu d'une réunion, les mots douteux soulignés en pointillés">
<br><b>Réunions.</b> Les comptes rendus se lisent dans la fenêtre, et une recherche retrouve qui a dit quoi dans toutes vos réunions. Les noms douteux sont soulignés : un clic pour les corriger.
</td>
</tr>
<tr>
<td valign="top">
<img src="assets/readme/vocabulaire.png" alt="Page Vocabulaire : noms ajoutés, remplacements, mots à vérifier">
<br><b>Vocabulaire.</b> Les noms propres que Sooavoice doit bien écrire, les remplacements, et les mots à vérifier.
</td>
<td valign="top">
<img src="assets/readme/reglages.png" alt="Page Réglages : thème, bouton flottant, démarrage, vitesse de transcription">
<br><b>Réglages.</b> L'apparence, le démarrage, les raccourcis clavier. Ce qui sert rarement est replié.
</td>
</tr>
</table>

### Pendant et après une réunion

<table>
<tr>
<td width="42%" valign="top">
<img src="assets/readme/reunion.png" alt="Fenêtre de réunion : la transcription en direct, avec le nom de chaque intervenant">
<br><b>En direct.</b> Qui parle, à quelle heure, et ce qui se dit. La fenêtre ne prend jamais le clavier.
</td>
<td width="58%" valign="top">
<img src="assets/readme/mots-a-verifier.png" alt="Fin de réunion : liste facultative de cinq mots à vérifier, avec écoute du passage">
<br><b>Après, si vous voulez.</b> Sooavoice liste les noms dont il n'est pas sûr. Écoutez le passage, corrigez : le compte rendu est mis à jour et le nom est retenu pour les prochaines fois.
</td>
</tr>
</table>

<sub>Captures de la version 1.1, avec des noms et des textes inventés.</sub>

---

## 🚀 Installation

Trois façons d'arriver au même résultat. Aucune ne demande de droits administrateur.

<table>
<tr>
<td width="33%" valign="top">

### 🖱️ En deux clics
1. Sur la [page des versions](https://github.com/Flo976/sooavoice/releases/latest), téléchargez l'installateur de votre carte graphique (tableau ci-dessous).
2. Lancez-le et suivez l'assistant.

</td>
<td width="33%" valign="top">

### ⌨️ En une ligne
Dans **PowerShell** :

```powershell
irm https://raw.githubusercontent.com/Flo976/sooavoice/main/install.ps1 | iex
```

</td>
<td width="33%" valign="top">

### 🤖 Par Claude
Dites à Claude Code :

> Installe Sooavoice en suivant le README de github.com/Flo976/sooavoice

</td>
</tr>
</table>

| Votre carte graphique | Installateur | Taille |
|:--|:--|--:|
| 🟢 **NVIDIA** (RTX 20, 30, 40, 50), ou aucune | `Sooavoice-Setup-1.2.0.exe` | ~580 Mo |
| 🔴 **AMD Radeon** ou 🔵 **Intel Arc**, y compris les circuits intégrés (Radeon 780M, 880M…) | `Sooavoice-Setup-1.2.0-vulkan.exe` | ~40 Mo |

La ligne PowerShell choisit toute seule. L'installation télécharge ensuite les **modèles de reconnaissance (1,9 Go)** et vérifie leur intégrité. Comptez quelques minutes et **3 Go** d'espace disque. Les deux installateurs contiennent aussi le **correcteur** (« Amboary », correction auto ; ~25 Mo de llama.cpp) ; son modèle n'est téléchargé que si vous cochez **Correcteur automatique** : **2,7 Go** avec une carte NVIDIA, **1,3 Go** sinon (4,5 à 6 Go de disque au total).

> [!NOTE]
> **Windows affiche « Windows a protégé votre ordinateur » ?** L'installateur n'est pas signé. Cliquez sur **Informations complémentaires**, puis **Exécuter quand même**. Vous pouvez vérifier le fichier avec le `.sha256` publié à côté.

| Il vous faut | |
|:--|:--|
| 🪟 **Windows 10 ou 11**, 64 bits | processeur avec AVX2 (tous depuis 2014 environ) |
| 🎙️ **Un microphone** | celui du casque ou de la webcam convient |
| ⚡ **Une carte graphique** *(conseillée)* | NVIDIA RTX 20 à 50, AMD Radeon ou Intel Arc, pilote récent. Sans elle : processeur, plus lent |
| 🪟 **Microsoft Edge WebView2** | pour la grande fenêtre ; livré avec Windows 11. Sans lui, les réglages courants restent dans le menu de l'icône |

**Ensuite :** l'icône **« s »** apparaît près de l'horloge. Appuyez sur <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Espace</kbd>, parlez, et la phrase s'écrit là où se trouve votre curseur. Pour les réglages : clic droit sur l'icône, **Ouvrir Sooavoice**.

<details>
<summary><b>Mettre à jour, désinstaller</b></summary>

<br>

- **Mettre à jour :** Sooavoice cherche une nouvelle version une fois par jour et la propose sur l'**Accueil** : cliquez sur **Mettre à jour**. Cela se coupe dans **Réglages**. Vous pouvez aussi relancer l'installateur ou la ligne PowerShell. Réglages, vocabulaire et modèles sont gardés.
- **Désinstaller :** *Paramètres › Applications › Sooavoice › Désinstaller*. L'assistant demande s'il faut aussi supprimer les modèles et vos réglages (non par défaut).

</details>

---

## ✨ En bref

<table>
<tr>
<td width="50%" valign="top">

### 🎙️ Dictée au curseur
Activez l'écoute avec **Ctrl+Alt+Espace** et parlez. À chaque pause, la phrase est tapée **dans la fenêtre active** : Word, Gmail, Teams, VS Code… Au choix, les mots s'écrivent **pendant que vous parlez** ([détails](docs/UTILISATION.md)).

</td>
<td width="50%" valign="top">

### ⚡ Rapide sur GPU
`large-v3-turbo` sur CUDA avec flash attention : **68 ms** de médiane par phrase, **1,05 %** de WER. Repli **automatique** sur le processeur si la carte graphique est indisponible.

</td>
</tr>
<tr>
<td valign="top">

### 🟣 Mode pilote
Maintenez **Ctrl droit** et demandez : « ouvre Gmail », « mets Chrome et le terminal côte à côte », « regarde où en sont mes colis ». Sooavoice exécute les ordres simples ; **Claude** fait le reste et **répond à voix haute**.

</td>
<td valign="top">

### 👥 Mode réunion
Enregistre deux pistes (micro + son du PC), transcrit en direct, puis sépare les voix et nomme les intervenants. Le compte rendu est écrit en **Markdown + JSON**. Une liste **facultative** des noms douteux permet de les corriger, et Sooavoice les retient.

Ensuite, un **résumé** rédigé sur le PC (l'essentiel, les décisions, qui fait quoi ; à relire, avec le grand modèle du correcteur) et une **recherche** dans toutes les réunions. Une réunion interrompue par un plantage se récupère au redémarrage.

</td>
</tr>
<tr>
<td valign="top">

### 🗣️ Commandes vocales en malgache
**Apetaho** colle, **Fafao** efface, **Alefa** envoie Entrée, **Amboary** corrige ce qui vient d'être dicté. Ce sont des mots qu'aucune phrase française ne contient, donc ils ne se déclenchent pas par erreur.

</td>
<td valign="top">

### 🇲🇬 En malgache aussi
Un modèle local transcrit le malgache. Le changement de langue se fait dans la page **Dictée**, sans relancer.

</td>
<td valign="top">

### 🖥️ Sur un PC modeste
Un PC puissant peut transcrire pour un autre, de machine à machine : voir [Dictée à distance](docs/UTILISATION.md#dictée-à-distance-un-pc-puissant-transcrit-pour-un-autre).

</td>
</tr>
<tr>
<td colspan="2" valign="top">

### 🛡️ Garde-fous
Les terminaux sont protégés par défaut. Rien n'est tapé pendant qu'un menu est ouvert. Win+L coupe l'écoute et jette ce qui était en cours. Un surveillant relance l'appli si elle plante. **Signaler un problème** prépare un fichier à envoyer vous-même, sans texte dicté ni réunion.

</td>
</tr>
</table>

---

## 🤖 Pour Claude et les autres agents

Cette section est écrite pour un agent qui installe ou dépanne Sooavoice à la place de l'utilisateur. Tout y est vérifiable par une commande.

### Installer

Dans **PowerShell** (pas en administrateur) :

```powershell
irm https://raw.githubusercontent.com/Flo976/sooavoice/main/install.ps1 | iex
```

Le script affiche cinq étapes, `[1/5]` à `[5/5]` : recherche de la version, téléchargement de l'installateur, vérification du SHA-256, installation silencieuse, modèles, lancement. Il dure de 3 à 15 minutes selon la connexion : donnez à la commande un délai de **30 minutes**. Il réussit s'il se termine par la ligne `Sooavoice vX.Y.Z est installe.` En cas d'erreur, il s'arrête avec un message qui dit quoi faire. Le relancer est sans danger : les téléchargements reprennent.

| Variable à poser avant | Effet |
|:--|:--|
| `$env:SOOAVOICE_VERSION = 'v0.1.0'` | installe cette version au lieu de la dernière |
| `$env:SOOAVOICE_VARIANTE = 'vulkan'` | force la variante : `'cuda'` (NVIDIA ou processeur) ou `'vulkan'` (Radeon, Arc). Par défaut, choisie selon la carte |
| `$env:SOOAVOICE_SANS_MODELES = '1'` | ne télécharge pas les modèles (1,9 Go) |
| `$env:SOOAVOICE_CORRECTEUR = '1'` | télécharge aussi le modèle du correcteur : 2,7 Go avec une carte NVIDIA, 1,3 Go sinon (`'2B'` ou `'4B'` pour forcer). Par défaut, non |
| `$env:SOOAVOICE_SANS_LANCEMENT = '1'` | ne lance pas l'application à la fin |
| `$env:SOOAVOICE_SANS_DEMARRAGE = '1'` | ne lance pas Sooavoice au démarrage de Windows |
| `$env:SOOAVOICE_DOSSIER = 'D:\Sooavoice'` | autre dossier d'installation |

Avec l'installateur déjà téléchargé : `Sooavoice-Setup-X.Y.Z.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART`. Ajoutez `/MERGETASKS="!modeles"` pour ne pas télécharger les modèles, `"!demarrage"` pour ne pas lancer Sooavoice avec Windows, `"correcteur"` pour télécharger aussi le modèle du correcteur.

### Vérifier

```powershell
$app = "$env:LOCALAPPDATA\Programs\Sooavoice"
Test-Path "$app\sooavoice.exe"                                   # True : programme installé
powershell -ExecutionPolicy Bypass -File "$app\scripts\fetch-models.ps1"; $LASTEXITCODE   # 0 : modèles complets et intacts
(Get-Process sooavoice -ErrorAction SilentlyContinue).Count      # 2 : l'application et son surveillant
Get-ChildItem "$env:LOCALAPPDATA\Sooavoice\logs" | Sort-Object LastWriteTime | Select-Object -Last 1 |
  Get-Content -Tail 40 -Encoding UTF8 | Select-String 'modèle chargé|prêt|ERROR'
```

Le journal doit contenir `prêt (écoute coupée)` puis `modèle chargé sur GPU` (ou `sur CPU` sans carte graphique utilisable).

### Où sont les choses

| Quoi | Où |
|:--|:--|
| Programme et DLL | `%LOCALAPPDATA%\Programs\Sooavoice\` |
| Modèles | `%LOCALAPPDATA%\Sooavoice\models\` |
| Réglages | `%APPDATA%\Sooavoice\config.toml` (créé au premier lancement) |
| Journaux | `%LOCALAPPDATA%\Sooavoice\logs\` |
| Désinstallateur | `%LOCALAPPDATA%\Programs\Sooavoice\unins000.exe` (`/VERYSILENT` : garde modèles et réglages) |
| Arrêt propre | `sooavoice.exe quitter` |
| Aide des commandes | `sooavoice.exe --help \| Out-String` |

### Règles pour l'agent

- **N'activez pas l'écoute à la place de l'utilisateur.** Après l'installation, le micro est coupé. C'est à lui d'appuyer sur <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Espace</kbd>.
- **N'installez pas en administrateur**, et ne déplacez pas le dossier du programme : le démarrage avec Windows désigne ce chemin.
- **Le mode pilote est facultatif.** Il demande [Claude Code](https://claude.com/claude-code) installé et connecté, il lance Claude avec toutes les permissions, et le texte des demandes part chez Anthropic. Ne l'activez que si l'utilisateur le demande. Détails : [guide, § 7 bis](docs/UTILISATION.md).
- **Dites à l'utilisateur ce que vous avez constaté**, pas ce que vous supposez : GPU ou processeur, modèles complets ou non.

### Dépanner

| Constat | Cause probable | Remède |
|:--|:--|:--|
| `SHA-256 incorrect` | téléchargement abîmé | relancer la commande |
| `Modeles incomplets` | connexion coupée | relancer `scripts\fetch-models.ps1` (reprise automatique) |
| Journal : `modèle chargé sur CPU`, icône au cadre ambre | pas de carte graphique utilisable, pilote trop ancien, ou mauvaise variante (Radeon avec l'installateur standard) | mettre à jour le pilote ; sur Radeon ou Arc, réinstaller avec `$env:SOOAVOICE_VARIANTE = 'vulkan'` ; sinon le processeur suffit, en plus lent |
| Cadre ambre sur un circuit intégré Radeon ou Intel avec une version 0.1.1 | la 0.1.1 refusait les circuits sans mémoire dédiée | installer la 0.1.2 ou plus récente |
| L'installateur vulkan dit « Vulkan est absent de ce PC » | pilote graphique sans Vulkan | mettre à jour le pilote, ou prendre l'installateur standard |
| Journal : `modèle introuvable` | modèles absents | `scripts\fetch-models.ps1` |
| Rien n'est tapé dans un terminal | protection par défaut | page **Dictée**, réglages rares, **Dicter aussi dans les fenêtres de commande** ; voir le guide |
| Aucune icône près de l'horloge | elle est dans la zone masquée | flèche `^` de la barre des tâches |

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
    CMD -- oui --> ACT["Apetaho · Fafao · Alefa · Amboary"]
    WIN -. curseur Synergy<br/>sur une autre machine .-> RELAY["🖧 Relais Linux<br/>ChaCha20-Poly1305"]

    classDef night fill:#0a1b3d,stroke:#3b82f6,color:#fff
    classDef brand fill:#2a5fcc,stroke:#8fb6ff,color:#fff
    classDef ok fill:#14774f,stroke:#4fd39b,color:#fff
    class MIC,VAD night
    class ENG,CMD brand
    class TXT,WIN,ACT,RELAY ok
```

---

## 🟣 Mode pilote

Maintenez **Ctrl droit**, parlez, relâchez. Trois exécutants, du plus rapide au plus capable :

| Qui | Quoi | Exemples |
|:--|:--|:--|
| ⚡ **Sooavoice** | ordres simples, immédiats | « ouvre Gmail », « range l'écran », « va sur l'onglet Supabase » |
| 🧠 **Claude** | tout le reste, dans une conversation Claude Code visible | « regarde où en sont mes colis », « prépare une réponse à ce mail » |
| 🖱️ **Freefall** | modèle local qui regarde l'écran et clique, en dernier recours | « Freefall, clique sur Exporter » |

- **Il répond à voix haute**, avec une voix fabriquée sur le PC (dix voix au choix). Une question ? Maintenez Ctrl droit et répondez.
- **Un ordre qui échoue n'est pas abandonné :** Claude regarde l'écran, trouve ce qui bloque, adapte et vérifie.
- **Il apprend votre PC :** applications, dossiers, profils Chrome et sites fréquents sont indexés sur place.

> [!IMPORTANT]
> Le mode pilote demande [Claude Code](https://claude.com/claude-code). La voix est transcrite sur le PC, mais le texte des demandes confiées à Claude part chez Anthropic, et Claude y agit **sans demander de permission**. La dictée et les réunions, elles, restent entièrement locales.

Tout le détail : [guide d'utilisation, § 7 bis](docs/UTILISATION.md).

---

## 🗣️ Commandes vocales

Dites le mot **seul, entre deux pauses**. Dans une phrase, il est tapé normalement.

| Dire | Prononciation | En malgache | Action |
|:--|:--|:--|:--|
| **Apetaho** | *a-pé-ta-ou* | « colle-le » | `Ctrl+V` : colle le presse-papiers |
| **Fafao** | *fa-fa-ou* | « efface-le » | efface les **5 derniers mots** dictés |
| **Fafao daholo** | *fa-fa-ou da-ou-lou* | « efface tout » | efface **tout** ce que Sooavoice vient de taper |
| **Alefa** | *a-lé-f* | « vas-y », « envoie » | `Entrée`, avec des garde-fous de pause |
| **Amboary** | *am-bou-ari* | « répare-le » | corrige ce que Sooavoice vient de taper, sans changer le sens (bulle avec « Annuler ») |

> [!TIP]
> Comme Whisper est forcé en français, il écrit ces mots de façons variables. Sooavoice accepte des dizaines de variantes (« Apetao », « Aleph », « Fafaux »…). Le prompt les fait reconnaître **46 fois sur 48**. Si Whisper les écrit encore autrement avec votre voix, l'apprentissage intégré les ajoute.

**Correction auto** : sans rien dire, Sooavoice corrige ce qu'il a tapé après 2 s de silence (réglable de 1 à 10 s). Elle s'allume et s'éteint d'un clic sur le petit carré du coin du bouton flottant, ou dans la grande fenêtre, page **Dictée**. Le correcteur reprend l'orthographe, les accords, la ponctuation, les « euh » et les noms de votre vocabulaire. Il ne change jamais le sens et n'ajoute jamais de point final ; « Annuler » rend le texte d'origine. Tout se fait sur ce PC : le texte n'est envoyé nulle part. Détails : [`docs/UTILISATION.md`](docs/UTILISATION.md#commande-vocale--amboary--corriger).

---

## 🎨 L'icône vous dit tout

| Couleur de la tuile « s » | État |
|:--|:--|
| 🔵 bleu nuit barré | écoute coupée |
| 🟢 vert | dictée en cours |
| 🔷 bleu clair | transcription d'une phrase |
| 🟣 violet | **mode pilote** : la phrase est un ordre |
| 🔴 rouge | erreur : l'infobulle dit pourquoi |
| ⚪ ardoise barrée | chargement du modèle |
| 🔴 point rouge dans le coin | **réunion** en cours d'enregistrement (bouton flottant) |
| 🟧 cadre ambre | **processeur de secours** : plus lent, un peu moins précis |

| Raccourci | Action |
|:--|:--|
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Espace</kbd> | activer / couper l'écoute |
| <kbd>Ctrl droit</kbd> maintenu | donner un ordre au pilote |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Maj</kbd> + <kbd>O</kbd> | entrer en mode pilote, ou en sortir |
| <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Maj</kbd> + <kbd>R</kbd> | démarrer / arrêter une réunion |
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

**Variante Vulkan** (Radeon, Arc) : mesurée faute de Radeon sur la même RTX 5070 Ti, elle donne **169 ms** de médiane contre 96 ms pour CUDA sur les trois mêmes phrases, sans erreur de transcription. Sur une vraie Radeon, le chiffre dépendra de la carte.

**Circuits graphiques intégrés** (Radeon 780M, 880M, Intel Arc intégré) : ils n'ont pas de mémoire à eux et travaillent dans la RAM du PC. Depuis la 0.1.2, Sooavoice y charge quand même le gros modèle. Selon le PC, le processeur avec le petit modèle peut rester plus rapide, mais moins juste. Pour trancher sur votre machine :

```powershell
powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\Sooavoice\scripts\comparer.ps1"
```

Le script affiche le temps par phrase et le taux d'erreurs des deux. Pour rester sur le processeur : page **Réglages**, réglages rares, **Transcrire avec** : le processeur. Pour garder la carte même lente, parce que la justesse compte plus que le délai : **la carte graphique, même lente** (ou `gpu_slow_ms = 0` dans `[engine]` de `config.toml`). Avec plusieurs cartes, `$env:SOOAVOICE_CARTE = 'bout du nom'` choisit celle à utiliser.

> [!NOTE]
> Ces chiffres viennent de voix de synthèse Windows. L'objectif (< 5 % de WER) reste à vérifier sur une vraie voix avec le banc intégré : `sooavoice bench`.

---

## 🛠️ Compiler depuis les sources

<details>
<summary><b>Prérequis, compilation, fabrication de l'installateur</b></summary>

<br>

| Outil | Version testée |
|:--|:--|
| Rust stable `x86_64-pc-windows-msvc` | rustc 1.89 |
| Visual Studio 2022 Build Tools | MSVC 14.44 (CMake + Ninja inclus) |
| LLVM (libclang, pour bindgen) | `C:\Program Files\LLVM` |
| CUDA + carte NVIDIA | CUDA 13.1 |
| Inno Setup 6 *(installateur seulement)* | `winget install JRSoftware.InnoSetup` |
| SDK Vulkan 1.4.335.0 *(variante Vulkan seulement)* | `winget install KhronosGroup.VulkanSDK --version 1.4.335.0` |

Les chemins sont tous posés dans `scripts\env.ps1` : si une version change, c'est le seul fichier à modifier.

```powershell
# Compiler (release + CUDA, pour la carte de cette machine). Variantes : -Cpu, -Test
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1

# Copier dans %LOCALAPPDATA%\Programs\Sooavoice (dossier stable, à l'abri des cargo clean)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1

# Modèles dans %LOCALAPPDATA%\Sooavoice\models (taille et SHA-256 vérifiés)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1

# Fabriquer les installateurs : target\installateur\  (standard : RTX 20 à 50 ; -Vulkan : Radeon, Arc)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1 -Vulkan
```

### 📦 Modèles

| Rôle | Fichier | Taille |
|:--|:--|--:|
| 🚀 Dictée GPU | `ggml-large-v3-turbo.bin` (f16) | 1,5 Go |
| 🐢 Processeur de secours | `ggml-small-q5_1.bin` | 181 Mo |
| 🔇 Détection de voix | `ggml-silero-v6.2.0.bin` | 0,9 Mo |
| 👥 Réunion : segmentation | `pyannote-segmentation-3-0.onnx` | 6 Mo |
| 👥 Réunion : empreinte de locuteur | `3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx` | 27 Mo |
| 🟣 Pilote : voix | `sherpa-onnx-supertonic-3-tts-int8` | 123 Mo |
| 🩹 Correcteur, carte NVIDIA *(sur demande : `-Correcteur 4B`)* | `Qwen3.5-4B-Q4_K_M.gguf` (Apache 2.0) | 2,7 Go |
| 🩹 Correcteur, processeur *(sur demande : `-Correcteur 2B`)* | `Qwen3.5-2B-Q4_K_M.gguf` (Apache 2.0) | 1,3 Go |

`-Correcteur auto` choisit selon la carte, `-CorrecteurSeul` ne vérifie pas les autres modèles. Le serveur du modèle (`llama-server`, llama.cpp b13559, licence MIT) est livré dans `llama\vulkan` et `llama\cpu` ; `scripts\package.ps1` le prend dans les archives officielles, vérifiées par SHA-256 (`scripts\paquet-llama.ps1`). Mesures : [`docs/MESURES-correcteur.md`](docs/MESURES-correcteur.md).

</details>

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

Le dépôt est un workspace Cargo. Il contient l'appli Windows et des crates sans whisper ni CUDA, dont les deux du relais :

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
│   ├── pilot/ · voix.rs           mode pilote : ordres, Claude, Freefall, réponses à voix haute
│   ├── ui/                        icône, bouton flottant, bulles, dialogues (Win32 natif)
│   ├── ui/principale/             grande fenêtre (WebView2, page locale, aucune connexion)
│   └── supervisor.rs              surveillant qui relance l'appli après un crash
├── assets/interface/              page de la grande fenêtre (HTML, CSS, JavaScript simples)
├── crates/
│   ├── sooavoice-proto/           protocole chiffré partagé
│   ├── sooavoice-correcteur/      correcteur local (« Amboary »)
│   └── sooavoice-relais/          relais Linux (X11, Wayland/GNOME)
├── installer/ · install.ps1       installateur Windows (Inno Setup) et installation en une ligne
├── scripts/                       build, package, modèles, bancs de test
└── docs/                          utilisation, architecture, mesures
```

---

## 📄 Licence

Le code est public sous licence [PolyForm Noncommercial 1.0.0](LICENSE.md). En résumé (seul le texte de la licence fait foi) :

| Vous êtes | Ce que vous pouvez faire |
|:--|:--|
| Un particulier, pour un usage sans but commercial | utiliser, modifier et partager Sooavoice gratuitement |
| Une association caritative, une école, un organisme public | la même chose |
| Une entreprise, ou un indépendant dans son activité | demander d'abord une licence commerciale à [Sooatek](https://sooatek.com) |

Les composants tiers et les modèles gardent leur propre licence : [`installer/LICENCES-TIERS.txt`](installer/LICENCES-TIERS.txt).

---

<div align="center">

**Sooavoice** est un outil de [**Sooatek**](https://sooatek.com).

<sub>Fait avec 🦀 Rust, ☕ et beaucoup de « Fafao ».</sub>

</div>
