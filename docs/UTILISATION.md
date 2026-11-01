# Sooavoice — guide d'utilisation

Dictée vocale locale pour Windows. Vous parlez, chaque phrase est tapée au curseur dès que vous
faites une pause, dans la fenêtre active à ce moment-là. Tout reste sur le PC : pas de cloud, pas
d'audio conservé (sauf pendant le banc de mesure, à votre demande).

## 1. Installation

Pas d'installeur : on compile l'exe sur le PC.

### Prérequis

- Rust stable `x86_64-pc-windows-msvc` (testé avec rustc 1.89) ;
- Visual Studio 2022 Build Tools (MSVC 14.44, CMake et Ninja inclus) ;
- LLVM dans `C:\Program Files\LLVM` (libclang) ;
- CUDA 13.1 et une carte NVIDIA (testé : RTX 5070 Ti). Sans CUDA, compiler avec `-Cpu`.

Les chemins sont posés dans `scripts\env.ps1`. Si une version change, c'est le seul fichier à modifier.

### Compiler

Dans un PowerShell, depuis le dossier du dépôt :

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1          # release + CUDA
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Test    # tests unitaires
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Cpu     # sans CUDA
```

Résultat : `target\release\sooavoice.exe`. Le script copie à côté les deux DLL cuBLAS (~500 Mo) :
l'exe doit rester dans ce dossier, ou être copié **avec** `cublas64_13.dll` et `cublasLt64_13.dll`.

### Télécharger les modèles

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1
```

Les modèles vont dans `%LOCALAPPDATA%\Sooavoice\models` (taille et SHA-256 vérifiés) :
`ggml-large-v3-turbo.bin` (GPU, 1,5 Go), `ggml-small-q5_1.bin` (CPU de secours, 181 Mo),
`ggml-silero-v6.2.0.bin` (détection de voix, 0,9 Mo). `-Candidates` ajoute les variantes de
comparaison (q8_0, q5_0, base).

## 2. Premier lancement

Double-cliquez sur `target\release\sooavoice.exe` (ou créez-lui un raccourci).

- Une icône apparaît dans la zone de notification, à côté de l'horloge (si elle est rangée sous
  la flèche « ^ », faites-la glisser dans la barre pour la garder visible).
- Un petit bouton rond s'affiche en bas à droite de l'écran : c'est le bouton flottant.
- L'écoute est **coupée** au démarrage. Le modèle se charge en 1 à 2 s.
- Au premier lancement, `%APPDATA%\Sooavoice\config.toml` est créé avec les réglages par défaut.

L'appli ne s'ouvre qu'une fois : la relancer affiche « Sooavoice tourne déjà ».

### Couleurs de l'icône et du bouton

| Couleur | État |
|---|---|
| gris barré | écoute coupée |
| vert | écoute en cours |
| bleu | transcription d'une phrase |
| rouge | erreur (micro absent, modèle introuvable…) : l'infobulle et la 1re ligne du menu disent pourquoi |
| gris clair | chargement du modèle |
| anneau orange autour | **mode CPU de secours** (GPU indisponible ou trop occupé) : plus lent, un peu moins précis |

### Dicter

1. Placez le curseur là où le texte doit aller (Word, Gmail, Teams, VS Code…).
2. Activez l'écoute : **Ctrl+Alt+Espace**, ou clic sur le bouton flottant, ou clic gauche sur l'icône.
3. Parlez normalement. À chaque pause d'environ une demi-seconde, la phrase est tapée.
4. Coupez l'écoute de la même façon. La phrase en cours n'est pas perdue : elle est tapée.

Bon à savoir :

- Le texte va dans la fenêtre active **au moment où la phrase est prête**. Si vous changez de
  fenêtre en parlant, la suite arrive dans la nouvelle fenêtre.
- Deux phrases successives dans la même fenêtre sont séparées par une espace.
- Le bouton flottant ne prend jamais le focus : cliquer dessus ne fait pas perdre le curseur.
  Clic droit dessus : même menu que l'icône. Glisser : le déplacer (la position est retenue).
- Fenêtre lancée « en tant qu'administrateur » : Windows interdit la frappe simulée. Le texte est
  mis dans le presse-papiers et une bulle vous demande de coller avec Ctrl+V.
- Si vous tenez Ctrl, Alt, Maj ou Win au moment où la phrase arrive, l'appli attend 1,5 s que vous
  relâchiez, puis à défaut met le texte dans le presse-papiers.
- Aucune commande vocale : « point à la ligne » est tapé tel quel.

### Le menu (clic droit sur l'icône ou sur le bouton)

- **Écoute active** : marche / arrêt.
- **Ajouter un mot…** : ajoute un mot ou un nom propre au vocabulaire (voir § 4).
- **Remplacements…** : corrige automatiquement une transcription récurrente (voir § 5).
- **Historique…** : les 200 dernières dictées (date, heure, application, texte).
- **Micro** : par défaut celui de Windows (suivi s'il change), ou un micro précis.
- **Raccourcis…** : changer les deux raccourcis.
- **Bouton flottant** : l'afficher ou le masquer.
- **Démarrer avec Windows** : lancement à l'ouverture de session (l'écoute reste coupée).
- **Réessayer le GPU** : visible seulement en mode CPU de secours.
- **Ouvrir le dossier des données** : `%APPDATA%\Sooavoice`.
- **Quitter**.

## 3. Raccourcis

| Action | Défaut |
|---|---|
| Activer / couper l'écoute | **Ctrl+Alt+Espace** |
| Ajouter le texte sélectionné au vocabulaire | **Ctrl+Alt+M** |

Pour les changer : menu **Raccourcis…**. Format : `Ctrl+Alt+Space`, `Ctrl+Shift+F9`, `Win+Alt+D`…
(les noms français « Espace », « Maj », « Entrée » sont acceptés).

Si un raccourci par défaut est déjà pris par une autre application au démarrage, Sooavoice en
prend un de repli pour la session (Ctrl+Alt+Maj+M pour l'ajout de mot, Ctrl+Alt+Maj+Espace pour
l'écoute) et l'annonce dans une bulle ; le menu affiche le raccourci réellement actif. Sur le PC
de Florent, **Ctrl+Alt+M est déjà pris** (essai du 1er novembre) : l'ajout de mot est donc sur
**Ctrl+Alt+Maj+M**, sauf à choisir autre chose dans **Raccourcis…**.

Attention au clavier AZERTY : Ctrl+Alt équivaut à AltGr. Un raccourci comme Ctrl+Alt+E volerait
le « € » et Ctrl+Alt+0 le « @ » : le dialogue les refuse et dit pourquoi. Si un raccourci est déjà
pris par une autre application, l'ancien reste actif et une bulle le signale.

## 4. Ajouter un mot au vocabulaire

Le vocabulaire aide Whisper à écrire correctement les noms propres et termes techniques (il lui
est passé comme contexte).

- **N'importe où** : sélectionnez le mot (dans un mail, un document…) et faites **Ctrl+Alt+M**.
  Une bulle confirme « Ajouté au vocabulaire : … ». L'appli copie la sélection par un Ctrl+C
  simulé puis remet votre presse-papiers comme il était.
  Limite : dans un terminal, sans sélection, ce Ctrl+C interromprait le programme en cours.
- (Sur le PC de Florent : **Ctrl+Alt+Maj+M**, voir § 3.)
- **Par le menu** : **Ajouter un mot…**, tapez-le, Entrée.

Un mot = 1 à 5 mots, 60 caractères au plus. Il est pris en compte dès la phrase suivante.

Fichiers (modifiables au Bloc-notes, un terme par ligne, `#` = commentaire, l'ordre compte) :

- `%APPDATA%\Sooavoice\vocabulaire-prompt.txt` : liste courte, **réellement envoyée** à Whisper
  (en tête : les mots ajoutés en dernier). Whisper n'accepte qu'environ 200 jetons de contexte :
  au-delà, la fin de la liste est coupée.
- `%APPDATA%\Sooavoice\vocabulaire.txt` : liste complète (référence, et casse des noms).

Pour retirer un mot : ouvrez ces fichiers (menu **Ouvrir le dossier des données**) et supprimez la
ligne ; relancez l'appli pour la prise en compte.

## 5. Remplacements

Quand Whisper écrit toujours la même chose de travers (« soatek » au lieu de « Sooatek »), ajoutez
un remplacement : menu **Remplacements…**, « Mal transcrit » = `soatek`, « Bonne forme » =
`Sooatek`, **Ajouter**. La règle s'applique dès la phrase suivante.

Règles : mots entiers seulement, sans tenir compte de la casse ; la bonne forme est écrite telle
quelle ; la règle la plus longue passe en premier. Ne mettez jamais un mot français courant à
gauche (il serait remplacé partout).

Fichier : `%APPDATA%\Sooavoice\remplacements.tsv` (`mal transcrit<TAB>bonne forme`).

## 6. Banc de mesure (WER et latence avec votre voix)

Le banc passe par exactement la même chaîne que la dictée (même détection de voix, même modèle,
même vocabulaire). Il vérifie les deux critères : moins de 5 % d'erreurs de mots, moins d'1 s
entre la fin de la phrase et le texte.

### Lire les textes

Dans un PowerShell ouvert dans le dossier du dépôt :

```powershell
.\target\release\sooavoice.exe bench
```

Une fenêtre console s'ouvre (comptez ~10 min pour les 55 textes de `assets\banc\textes.txt`) :

```
[12/55] Salut, peux-tu regarder le ticket Jira … ?
  Entrée = commencer · s = passer · q = terminer >
  ● Enregistrement… lisez, puis Entrée.
  → Salut, peux-tu regarder le ticket Jira … ?
    0 erreur(s) / 28 mots (0,00 %) · 2 segment(s) · latence max 240 ms · 9,8 s lus
  Entrée = suivante · r = recommencer · q = terminer >
```

- Lisez d'une voix naturelle, comme en dictée : les pauses découpent les phrases comme en usage
  réel. Lisez les chiffres comme ils viennent (« douze novembre ») ; Whisper peut écrire « 12 » ou
  « douze », le rapport signale ces lignes.
- `r` recommence la phrase (bafouillage, bruit), `s` la passe, `q` arrête et produit le rapport
  avec ce qui a été lu.
- Avec vos vrais noms de clients : `sooavoice.exe bench --perso` (lit
  `%APPDATA%\Sooavoice\banc-perso.txt`, hors du dépôt). Autre fichier : `--textes FICHIER`.

Tout est enregistré dans `%LOCALAPPDATA%\Sooavoice\banc\<date>\` : un WAV par phrase,
`session.json` (les références), `rapport.md` et `rapport.json`. C'est le seul cas où de l'audio
est conservé ; supprimez le dossier quand vous n'en avez plus besoin.

### Lire le rapport

`rapport.md` commence par le verdict :

| Ligne | Ce qu'elle veut dire |
|---|---|
| Erreurs de mots (WER) | (substitutions + oublis + ajouts) / mots de référence, sur tout le corpus, après normalisation (casse, ponctuation, apostrophes). L'intervalle IC 95 % donne la marge d'incertitude. Objectif < 5 %. |
| Latence pause → texte prêt | mesurée pour chaque segment, de la pause détectée (500 ms de silence) au texte prêt. Médiane, p95 (95 % des phrases font mieux), max. Objectif < 1 s. La frappe elle-même ajoute quelques ms. |

Suivent le contexte (modèle, GPU ou CPU, faisceau, prompt, VRAM) et les 10 phrases les plus
fautives, référence et texte obtenu l'une sous l'autre : c'est là qu'on repère les mots à ajouter
au vocabulaire ou aux remplacements.

### Comparer des réglages sans relire

Une session enregistrée se rejoue au rythme réel (latence réaliste) avec d'autres réglages :

```powershell
$s = "$env:LOCALAPPDATA\Sooavoice\banc\2026-11-02_09h30"
.\target\release\sooavoice.exe bench --replay $s                 # réglages actuels
.\target\release\sooavoice.exe bench --replay $s --no-prompt     # sans vocabulaire dans le prompt
.\target\release\sooavoice.exe bench --replay $s --beam 1        # décodage glouton (plus rapide)
.\target\release\sooavoice.exe bench --replay $s --cpu           # mode CPU de secours
.\target\release\sooavoice.exe bench --replay $s --model ggml-large-v3-turbo-q8_0.bin
```

Chaque rejeu écrit son rapport dans un sous-dossier `rejeu-<date>-<réglages>`. `--rapide` rejoue
au plus vite (WER seul, latence non significative). Les réglages retenus se reportent ensuite dans
`config.toml` (section `[engine]` : `gpu_beam_size`, `use_prompt`, `gpu_model`).

Sans micro, une session de test en voix de synthèse se fabrique avec
`scripts\make-bench-tts.ps1` (dans `testdata\banc-tts`, non versionné).

## 7. Réglages (`%APPDATA%\Sooavoice\config.toml`)

Modifiable au Bloc-notes, appli fermée. Un réglage absent reprend sa valeur par défaut ; un
fichier illisible est mis de côté (`config.toml.invalide-<date>`) et une bulle le signale.
Les principaux :

| Section | Clé | Défaut | Rôle |
|---|---|---|---|
| `[hotkeys]` | `toggle`, `add_selection` | `Ctrl+Alt+Space`, `Ctrl+Alt+M` | raccourcis |
| `[vad]` | `min_silence_ms` | 500 | pause qui termine une phrase |
| `[vad]` | `threshold` | 0.5 | sensibilité de la détection de voix (plus haut = moins sensible au bruit) |
| `[engine]` | `gpu_beam_size` | 5 | 1 = glouton (plus rapide), 5 = faisceau (un peu plus précis) |
| `[engine]` | `use_prompt` | true | vocabulaire passé à Whisper |
| `[engine]` | `prefer_gpu` | true | false = toujours le CPU |
| `[engine]` | `min_free_vram_mb` | 3000 | VRAM libre exigée pour le GPU |
| `[injection]` | `mode` | `unicode` | `clipboard` = collage, `auto` = collage au-delà de 400 caractères |
| `[injection]` | `continuation_case` | `keep` | `smart` = minuscule quand une pause coupe une phrase en deux |
| `[history]` | `enabled`, `retention_days` | true, 30 | historique local (texte seul) |
| `[log]` | `level`, `log_text` | `info`, false | journaux ; le texte dicté n'y est jamais écrit sauf `log_text = true` |

## 8. Où sont les fichiers

| Quoi | Où |
|---|---|
| Réglages, vocabulaire, remplacements | `%APPDATA%\Sooavoice\` |
| Historique (un fichier par jour, purgé après 30 jours) | `%APPDATA%\Sooavoice\historique\` |
| Modèles | `%LOCALAPPDATA%\Sooavoice\models\` |
| Journaux (7 jours) | `%LOCALAPPDATA%\Sooavoice\logs\` |
| Enregistrements du banc | `%LOCALAPPDATA%\Sooavoice\banc\` |

Rien de personnel n'est écrit dans le dépôt.

## 9. Dépannage

| Symptôme | Cause probable et solution |
|---|---|
| Rien ne se passe au double-clic, ou boîte « n'a pas pu démarrer » | Lire le message ; vérifier que `cublas64_13.dll` et `cublasLt64_13.dll` sont à côté de l'exe (relancer `build.ps1`). |
| Icône rouge, « modèle VAD introuvable » | Lancer `scripts\fetch-models.ps1`. |
| Anneau orange « CPU de secours : VRAM insuffisante » | Un autre programme (ComfyUI, jeu…) occupe la carte. Libérer la VRAM puis menu **Réessayer le GPU** ; l'appli réessaie aussi seule après 10 min sans dictée. |
| Anneau orange « arrêt brutal pendant une inférence GPU » | Le lancement précédent a planté pendant un calcul GPU (erreur CUDA). L'appli démarre une fois en CPU par prudence ; **Réessayer le GPU**. |
| « Accès au micro refusé » | Paramètres Windows > Confidentialité > Microphone > autoriser les applications de bureau. |
| « Micro débranché » | Rebrancher : l'appli réessaie toutes les 2 s tant que l'écoute est active. |
| Le raccourci ne fait rien | Il est peut-être pris par une autre appli (bulle au démarrage) : en choisir un autre dans **Raccourcis…**. |
| Texte tapé dans la mauvaise fenêtre | Le texte va dans la fenêtre active quand la phrase est prête : rester dans la fenêtre cible jusqu'à l'apparition du texte. |
| Caractères perdus dans une appli | Essayer `mode = "clipboard"` dans `[injection]`, ou augmenter `chunk_delay_ms`. |
| Un nom propre toujours mal écrit | **Ajouter un mot** ; si ça ne suffit pas, un **remplacement**. |
| Des mots inventés sur un bruit ou une toux | Monter `threshold` dans `[vad]` (0.6). |
| Comprendre ce qui s'est passé | Journal du jour dans `%LOCALAPPDATA%\Sooavoice\logs\` (latences, application cible, erreurs ; jamais le texte). |
| Arrêter l'appli depuis un script | `sooavoice.exe quitter` (arrêt propre, dans la même session Windows). |

Lancé depuis WSL, l'exe tourne dans la session 0 de Windows (sans bureau) : ni icône, ni frappe,
ni raccourcis. Pour les essais automatisés, `scripts\run-interactive.ps1` et
`scripts\essai-appli.ps1` le lancent dans la session de l'utilisateur.
