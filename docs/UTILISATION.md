# Sooavoice — guide d'utilisation

Dictée vocale locale pour Windows. Vous parlez, chaque phrase est tapée au curseur dès que vous
faites une pause, dans la fenêtre active à ce moment-là. Tout reste sur le PC : pas de cloud, pas
d'audio conservé (sauf pendant le banc de mesure, à votre demande).

## 1. Installation

Pas d'installeur : on compile l'exe sur le PC, puis on le copie dans un dossier stable.

### Prérequis

- Rust stable `x86_64-pc-windows-msvc` (testé avec rustc 1.89) ;
- Visual Studio 2022 Build Tools (MSVC 14.44, CMake et Ninja inclus) ;
- LLVM dans `C:\Program Files\LLVM` (libclang) ;
- CUDA 13.1 et une carte NVIDIA (testé : RTX 5070 Ti). Sans CUDA, compiler avec `-Cpu`.

Les chemins sont posés dans `scripts\env.ps1`. Si une version change, c'est le seul fichier à modifier.

### Mettre à jour en un clic

Peu après son démarrage, puis une fois par jour, Sooavoice demande à GitHub le numéro de la dernière
version publiée. Rien d'autre n'est envoyé : ni identifiant, ni réglage, ni votre version. S'il y en a
une plus récente, une bulle le dit (une seule fois) et l'**Accueil** montre un bandeau :

- **Mettre à jour** télécharge l'installateur de votre carte graphique, vérifie son empreinte
  SHA-256, l'installe et relance Sooavoice. L'avancement se voit ; **Annuler** arrête tout tant que
  l'installation n'a pas commencé. Vos réglages, vos modèles, l'icône du bureau et le démarrage avec
  Windows restent comme ils sont. Un Sooavoice lancé en administrateur est relancé en administrateur.
- **Plus tard** cache le bandeau jusqu'à la recherche suivante (le lendemain, ou au redémarrage).

Jamais pendant une réunion, un compte rendu en préparation, des noms à valider ou la fenêtre de fin de
réunion : le bouton dit pourquoi il faut attendre. Si une réunion commence pendant le téléchargement,
la mise à jour reste prête et attend que vous cliquiez sur **Installer**.

**Réglages › Mises à jour** : **Chercher les mises à jour** (éteint, plus aucune demande n'est faite) et
**Chercher maintenant**.

Une copie lancée depuis un autre dossier que celui de l'installateur (`target\release`, par exemple) ne
se remplace pas : le bandeau propose la page de la version. Une copie posée par `scripts\install.ps1`
dans le dossier habituel est remplacée par la version publiée.

### Compiler

Dans un PowerShell, depuis le dossier du dépôt :

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1          # release + CUDA
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Test    # tests unitaires
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build.ps1 -Cpu     # sans CUDA
```

Résultat : `target\release\sooavoice.exe`, avec à côté les deux DLL cuBLAS (~500 Mo) copiées par
le script.

### Copier dans un dossier stable

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
```

Copie l'exe et les DLL dans `%LOCALAPPDATA%\Programs\Sooavoice\`. **Lancez Sooavoice depuis ce
dossier** : un `cargo clean` ou une recompilation ne touche alors ni l'appli en cours d'usage ni le
démarrage avec Windows. Pour mettre à jour : menu **Quitter**, relancer `install.ps1`, relancer.
Pour le correcteur, il pose aussi `scripts\fetch-models.ps1` et, s'ils manquent, `llama\vulkan`
et `llama\cpu` (par `scripts\paquet-llama.ps1` : environ 59 Mo téléchargés depuis la release
officielle de llama.cpp s'ils ne sont pas déjà dans `target\llama-b13559`, vérifiés par SHA-256) ;
`-SansLlama` s'en passe (correction simple seule).

cuBLAS est chargé « en différé » : si les DLL manquent, l'appli démarre quand même, en CPU de
secours (cadre ambre, raison affichée dans l'infobulle de l'icône et sur l'Accueil).

### Télécharger les modèles

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\fetch-models.ps1
```

Les modèles vont dans `%LOCALAPPDATA%\Sooavoice\models` (taille et SHA-256 vérifiés) :
`ggml-large-v3-turbo.bin` (GPU, 1,5 Go), `ggml-small-q5_1.bin` (CPU de secours, 181 Mo),
`ggml-silero-v6.2.0.bin` (détection de voix, 0,9 Mo). `-Candidates` ajoute les variantes de
comparaison (q8_0, q5_0, base). Si le modèle de détection de voix manquait au lancement, il est
rechargé à la prochaine activation de l'écoute : pas besoin de relancer l'appli.

Correcteur (« Amboary », correction auto ; facultatif) : `-Correcteur auto` ajoute son modèle,
choisi d'abord selon `[correcteur]` de `config.toml` (`materiel = "cpu"` : le 2B ;
`"sans-modele"` : rien ; `modele` : ce fichier s'il est l'un des deux), puis selon la carte
(`Qwen3.5-4B-Q4_K_M.gguf`, 2,7 Go, avec une carte NVIDIA ; `Qwen3.5-2B-Q4_K_M.gguf`, 1,3 Go,
sinon ; `2B` ou `4B` pour forcer), `-CorrecteurSeul` ne télécharge que lui. Si le modèle
attendu par l'appli manque mais que l'autre est là, l'appli prend l'autre. Modèles Qwen3.5 sous
licence Apache 2.0. Son serveur, `llama-server` (llama.cpp b13559, licence MIT), est livré par
l'installateur et par `install.ps1` dans `llama\vulkan` et `llama\cpu` ; à la main :
`scripts\paquet-llama.ps1 -Stage "$env:LOCALAPPDATA\Programs\Sooavoice"` (archives officielles,
vérifiées par SHA-256).
L'installateur propose aussi la case **Correcteur automatique** (décochée), et le menu Démarrer
**Sooavoice - télécharger le correcteur**.

## 2. Premier lancement

Double-cliquez sur `%LOCALAPPDATA%\Programs\Sooavoice\sooavoice.exe` (ou créez-lui un raccourci).

- Une icône apparaît dans la zone de notification, à côté de l'horloge (si elle est rangée sous
  la flèche « ^ », faites-la glisser dans la barre pour la garder visible).
- Un petit bouton rond s'affiche en bas à droite de l'écran : c'est le bouton flottant.
- L'écoute est **coupée** au démarrage. Le modèle se charge en 1 à 2 s.
- Au premier lancement, `%APPDATA%\Sooavoice\config.toml` est créé avec les réglages par défaut.

La **grande fenêtre** s'ouvre quand vous lancez Sooavoice depuis le menu Démarrer, par
**Ouvrir Sooavoice** en tête du menu de l'icône, ou en relançant l'appli (elle ne tourne qu'une
fois). Elle ne s'ouvre pas au démarrage de Windows. La fermer n'arrête pas Sooavoice : l'icône et le
bouton flottant restent. Ses pages : Accueil, Dictée, Réunions, Vocabulaire, Historique, Mode pilote,
Réglages ; **Ctrl+F** cherche un réglage, et propose de chercher les mêmes mots dans vos réunions
(§ 7, « Chercher dans vos réunions »). Un réglage change tout de suite (« Enregistré »), sauf trois
réglages rares du mode pilote, qui attendent le **prochain démarrage** (la page le dit).
Elle a besoin de Microsoft Edge WebView2 (livré avec Windows 11) ; sans lui, une bulle le dit et le menu de
l'icône gagne un sous-menu **Réglages** avec les réglages les plus courants ; les autres restent dans
`config.toml` (§ 8).

Le Gestionnaire des tâches montre **deux** processus `sooavoice.exe` : un petit surveillant
(quelques Mo) et l'appli elle-même. Si l'appli s'arrête brutalement (erreur du pilote NVIDIA,
VRAM reprise par un jeu pendant une transcription), le surveillant la relance seule, en CPU de
secours, avec une bulle d'explication (au plus 3 fois en 10 minutes). Quitter l'appli arrête aussi
le surveillant.

### Couleurs de l'icône et du bouton

| Couleur (tuile « s » Sooatek) | État |
|---|---|
| bleu nuit barré | écoute coupée |
| vert | écoute en cours |
| bleu clair | transcription d'une phrase |
| rouge | erreur (micro absent, modèle introuvable…) : l'infobulle et l'Accueil disent pourquoi |
| ardoise barrée | chargement du modèle |
| cadre ambre autour | **le processeur remplace la carte graphique** (absente ou trop occupée) : plus lent, un peu moins précis |
| violet | **mode pilote** : chaque phrase est un ordre (voir § 7 bis) |
| violet clair | mode pilote, transcription d'un ordre |
| violet + point ambre (coin haut-droit) | mode pilote, **tâche en cours** : Freefall agit sur l'écran |
| violet + cadre ambre + point ambre | mode pilote, **confirmation demandée** : dites « Eny » (oui) ou « Tsia » (non) |
| violet + point gris | mode pilote, **modèle non prêt** (Magnitude ne répond pas) |

L'infobulle de l'icône dit l'état en toutes lettres (« Sooavoice — réunion en cours (carte graphique) »,
« Sooavoice — pilote : tâche en cours (carte graphique) »…).

### Dicter

1. Cliquez là où le texte doit aller (Word, Gmail, Teams, VS Code…).
2. Activez l'écoute : **Ctrl+Alt+Espace** ou clic sur le bouton flottant (les deux gestes les plus
   sûrs : le curseur ne bouge pas). Le menu « Dictée » et le clic gauche sur l'icône marchent
   aussi, voir plus bas.
3. Parlez normalement. À chaque pause d'environ une demi-seconde, la phrase est tapée.
4. Coupez l'écoute de la même façon. La phrase en cours n'est pas perdue : elle est tapée.

Bon à savoir :

- Le texte va dans la fenêtre active **au moment où la phrase est prête**. Si vous changez de
  fenêtre en parlant, la suite arrive dans la nouvelle fenêtre.
- Deux phrases successives dans le même champ sont séparées par une espace. Si vous avez tapé,
  cliqué ou appuyé sur Entrée entre-temps, ou changé de champ, la phrase suivante arrive sans
  espace devant (le curseur a pu bouger).
- Une pause d'hésitation au milieu d'une phrase (« Je pense que… nous devrions ») la coupe en
  deux. Sooavoice retire alors le point que Whisper ajoute à la fin d'un morceau qui se termine
  visiblement au milieu d'une phrase (« que », « de », « le », « et »…) et met la suite en
  minuscule : « Je pense que nous devrions… ». Pour les autres fins de morceau, le point reste.
- **Clic gauche sur l'icône** : cliquer dans la zone de notification met la barre des tâches au
  premier plan. Sooavoice ne tape jamais dans la barre des tâches ni dans ses propres fenêtres :
  la phrase est mise dans le presse-papiers avec une bulle. Cliquez dans votre fenêtre avant de
  parler. Un double-clic sur l'icône ne bascule qu'une fois.
- **Menu** (« Dictée », « Mode pilote »…) : après le choix, Sooavoice rend le premier
  plan à la fenêtre où vous travailliez. Si vous fermez le menu sans rien choisir (Échap, clic
  ailleurs), recliquez dans votre fenêtre.
- Sooavoice ne tape **jamais** pendant qu'un menu est ouvert (les lettres choisiraient des
  entrées du menu) : la phrase va au presse-papiers.
- Le bouton flottant ne prend jamais le focus : cliquer dessus ne fait pas perdre le curseur.
  Clic droit dessus : même menu que l'icône. Glisser : le déplacer (la position est retenue).
- **Verrouillage de la session** (Win+L), déconnexion du Bureau à distance : l'écoute est coupée
  aussitôt, et ce qui était en cours de transcription est **jeté** (rien n'est tapé ni inscrit
  dans l'historique). Au retour, l'écoute reste coupée et une bulle le rappelle.
- Cinq commandes vocales, des mots **malgaches** dits seuls entre deux pauses :
  **« Apetaho »** (colle le presse-papiers), **« Fafao »** (efface les 5 derniers mots dictés),
  **« Fafao daholo »** (efface tout ce qui vient d'être dicté ici), **« Alefa »** (touche
  Entrée) et **« Amboary »** (corrige ce qui vient d'être dicté), voir ci-dessous. Les autres (« point à la ligne »…) sont tapées telles quelles.

### Frappe en direct : le texte s'écrit pendant que vous parlez

Grande fenêtre, **Dictée**, **Écrire pendant que je parle** (éteint par défaut ; le choix est retenu
et prend effet tout de suite).
Les mots s'écrivent au curseur, dans votre fenêtre, environ toutes les 0,6 s. À la pause, la
transcription complète de la phrase corrige ce qui diffère : c'est le même texte que sans ce réglage.

- Le dernier mot est retenu jusqu'au suivant : c'est presque toujours lui qui change.
- Les phrases de quatre mots ou moins n'apparaissent qu'à la pause, pour que les commandes vocales
  (« Fafao », « Alefa »…) ne s'écrivent pas dans votre texte.
- **Si vous tapez ou cliquez pendant une phrase**, Sooavoice n'efface plus rien : ce qui est écrit
  reste, et la suite de la phrase s'ajoute au curseur. Attendez donc la fin de la phrase avant
  d'appuyer sur Entrée, sinon ses derniers mots arrivent après.
- Si vous changez de fenêtre, le début reste dans la première et la phrase entière va dans la seconde.
- La carte graphique travaille pendant que vous parlez. Très lente, ou saturée par un autre programme : la
  frappe en direct se suspend et réessaie de plus en plus rarement (5 s, 10 s… 40 s).
- Tout arrive à la pause, comme d'habitude : quand le curseur Synergy est sur une autre machine, quand
  le processeur ou un autre PC transcrit, en malgache, en mode pilote, en réunion, et quand la saisie
  est réglée sur le presse-papiers.

### Dicter dans une fenêtre administrateur

Windows interdit à un programme normal de taper dans une fenêtre administrateur. Pour lever ce
blocage, lancer une fois `scripts\admin.ps1` dans un PowerShell administrateur : Sooavoice démarre
ensuite toujours en administrateur, sans invite. `scripts\admin.ps1 -Retirer` annule ce choix.

**Risque** : le mode pilote (Claude) et les applications que Sooavoice ouvre sont alors administrateur
aussi, et un programme malveillant qui remplacerait `sooavoice.exe` le deviendrait. L'invite de
Windows (contrôle de compte) et l'écran verrouillé restent toujours hors d'atteinte.

### Quand le texte n'est pas tapé

Dans certains cas Sooavoice ne peut pas taper, ou s'arrête en cours de phrase :

| Cas | Ce qui se passe |
|---|---|
| Fenêtre lancée « en tant qu'administrateur » (ou fenêtre protégée) | Windows jetterait les frappes : rien n'est tapé, sauf si Sooavoice est lui-même en administrateur (voir ci-dessus) |
| Ctrl, Alt, Maj ou Win tenu quand la phrase arrive | attente de 1,5 s, puis rien n'est tapé |
| Ctrl, Alt ou Win enfoncé **pendant** la frappe d'une longue phrase, ou changement de fenêtre | la frappe s'arrête proprement |
| Barre des tâches, fenêtre de Sooavoice, menu ouvert | rien n'est tapé |
| Écran verrouillé, fenêtre de sécurité Windows (UAC) | rien n'est tapé |
| **Terminal** (Windows Terminal, cmd, PowerShell, WSL, mintty, Alacritty, WezTerm, PuTTY…) | par défaut rien n'est tapé : une ligne dictée pourrait y être **exécutée** (`allow_terminals = true` dans `[injection]` pour l'autoriser, voir ci-dessous) |
| **Curseur Synergy sur une autre machine** | rien n'est tapé sur ce PC : relais de cette machine (§ 2 bis), sinon presse-papiers |

Dans tous ces cas, le texte (ou **la partie non tapée**) est mis dans le presse-papiers et une
bulle dit exactement ce qui s'est passé (« Phrase tapée en partie (40 caractères sur 95)… »).
Collez avec Ctrl+V. Attention : **le contenu précédent du presse-papiers est remplacé** (et si
plusieurs phrases ne sont pas tapées de suite, seule la dernière y est). Toutes les phrases restent
dans l'**historique** (grande fenêtre, page **Historique**, marquées « non tapé »). Si même le presse-papiers est
inaccessible, la bulle le dit et la phrase n'est que dans l'historique.

#### Dicter dans un terminal (`allow_terminals = true`)

Pour travailler dans un terminal (Claude Code, PowerShell, WSL…), mettre `allow_terminals = true`
dans `[injection]` de `config.toml` (puis relancer l'appli). Le texte est alors tapé dans le
terminal comme ailleurs, avec ces règles :

- **jamais de touche Entrée** : un retour à la ligne ou une tabulation dans le texte transcrit est
  remplacé par une espace ; une phrase dictée ne s'exécute **jamais** toute seule, c'est vous qui
  validez avec Entrée ;
- frappe Unicode (Windows Terminal, console classique, mintty l'acceptent) ; les phrases longues
  (mode `auto`, plus de 400 caractères) sont **collées par Maj+Inser**, le raccourci de collage
  commun à tous les terminaux Windows (Windows Terminal, console cmd/PowerShell, mintty, PuTTY),
  alors que Ctrl+V n'y colle pas partout ; le presse-papiers est restauré après lecture ;
- « Apetaho » envoie aussi **Maj+Inser** dans un terminal (Ctrl+V ailleurs) ; attention : ce
  que vous aviez copié est collé tel quel, retours à la ligne compris (Windows Terminal demande
  confirmation pour un collage de plusieurs lignes) ;
- « Fafao » efface par Retour arrière dans la ligne en cours (voir plus bas).

Le terminal intégré d'un éditeur (VS Code) n'est pas reconnu comme terminal : il reçoit le texte
comme un éditeur (tapé), retours à la ligne compris.

### Dictée en malgache

Grande fenêtre, **Dictée**, **Langue de la dictée** (gardée dans `config.toml` :
`[engine] dictation_language = "mg"`, `"fr"` par défaut).

- **Malgache** : la dictée passe en malgache tout de suite, sans relancer. La première fois, bulle
  « Chargement du modèle malgache… » (environ 2 s), puis « Dictée en malgache. » ; le modèle reste
  ensuite en mémoire (environ 1,1 Go). Si le modèle est absent ou abîmé (taille et empreinte
  SHA-256 vérifiées avant le chargement), une bulle d'erreur le dit, le réglage revient et la
  dictée reste en français.
- **Français** : retour immédiat au français (bulle « Dictée en français. »).
- **Au lancement**, si le malgache était choisi, son modèle se charge juste après celui de
  Whisper ; s'il manque, la dictée française marche normalement (bulle d'erreur, réglage revenu au français).
- **Texte** : minuscules sans accents (le modèle n'en a pas) ; Sooavoice ajoute la majuscule
  initiale et le point final. Pas de vocabulaire (ce modèle n'a pas de prompt) ; les
  **remplacements** (§ 5) s'appliquent ; la casse « intelligente » française
  (`continuation_case`) est coupée.
- **Commandes vocales** : en français, « Colle », « Efface », « Efface tout », « Envoie » (voir
  « En mode malgache » ci-dessous) ; les noms affichés suivent.
- **Reste en français** : le mode pilote (et ses mots Ajanony, Eny, Tsia) et les réunions
  (transcription en direct et finale). Pendant une réunion, la langue ne peut pas être changée
  (bulle) : changez-la après.
- **Modèle** : `%LOCALAPPDATA%\Sooavoice\models\w2v-bert-malagasy-int8\` (`model.int8.onnx`,
  876 Mo, et `tokens.txt`) : w2v-BERT 2.0 malgache (Flo976/w2v-bert-malagasy, CC-BY-4.0), sur le
  processeur. Il n'est **pas** dans l'installateur ni dans `fetch-models.ps1`.
- **Mesurer** : `sooavoice.exe bench-fichiers <refs.tsv> --moteur malgache [--threads N]` (fichiers
  WAV et références, sans micro) ; `sooavoice.exe bench --moteur malgache --textes <phrases.txt>`
  (phrases malgaches lues au micro, comme le banc français) ou `--replay <session>`.

### Commandes vocales : les mots-clés malgaches

Les commandes sont des **mots malgaches**, un verbe par action, choisis parce qu'ils n'ont pas
d'équivalent français plausible (l'ancien préfixe « Sooa » était transcrit « Soit », « So »,
« sous »… : des mots courants, d'où des confusions).

| Dire | Prononciation | Sens en malgache | Action |
|---|---|---|---|
| **Apetaho** | « a-pé-ta-ou » | « colle-le » | Ctrl+V (colle le presse-papiers) |
| **Fafao** | « fa-fa-ou » | « efface-le » | efface les 5 derniers mots dictés |
| **Fafao daholo** | « fa-fa-ou da-ou-lou » | « efface tout » | efface tout ce que Sooavoice a tapé ici |
| **Alefa** | « a-lé-f » (a final presque muet) | « envoie », « vas-y » | touche Entrée (après une pause) |
| **Amboary** | « am-bou-ari » | « répare-le » | corrige ce que Sooavoice vient de taper |

La page **Dictée** de la grande fenêtre les rappelle (**Commandes vocales**), avec un interrupteur
pour chacune.

- **Seul, entre deux pauses** : le segment ne doit contenir **que** le mot-clé (1 à 3 mots
  transcrits, 4 pour « Fafao daholo »). « Apetaho le texte », « Alors fafao », « Alefa
  maintenant » sont tapés normalement ; une commande au milieu d'une longue phrase sans pause
  n'est pas reconnue (segment coupé de force).
- **Whisper est forcé en français** : il écrit ces mots de façon variable. Casse, accents et
  ponctuation ne comptent pas, et les transcriptions connues sont acceptées :
  - Apetaho : « Apetao », « Apétaho », « A petaho », « Appétaux », « Apetaou », « À pétaou »,
    « Apeta haut », « Apetahou »… ;
  - Fafao : « Fafa o », « Fafaho », « Fafaou », « Fafaux », « Fafau »… ;
  - daholo : « daolo », « da olo », « dahoulou », « d'ahol », « daho lo », « daoulou »… ;
  - Alefa : « Aléfa », « Alépha », « Alef », « Aleph », « Alpha », « À l'effa », « Alif »… ;
  - Amboary : « Amboarny », « Amboari », « Ambouari », « Ambo ari »… ;
  - et ce qui est **à une lettre** d'une de ces formes (si c'est assez long et commence par la
    même lettre).
- **Jamais** une commande (exclus exprès) : « à pétaux », « fa fa », « le fafa », « da olo »
  seul, « à l'effet », « la version alpha », « alphabet », « Alfa Romeo », « allez », « Amboise »,
  « Ambroise », « en bois rit »…
- **« Alefa » (Entrée) a des garde-fous de pauses pour TOUTES ses formes**, parce qu'« Alpha »
  est un mot technique courant : au moins **1,2 s de silence avant** (mesuré par la détection de
  voix, début d'écoute compris), une **vraie pause après** (0,6 s), et refus si la phrase
  précédente est inachevée ou finit par un mot de liaison (voir « Alefa » plus bas). « Alpha »
  dit seul après une pause **envoie donc Entrée** ; dans une phrase (« la version alpha »), non.
- **Le prompt de Whisper** commence par « Apetaho, Fafao, Fafao daholo, Alefa, Amboary,
  Sooavoice, Sooatek » : il écrit alors ces mots presque toujours correctement (mesure, avant
  l'ajout d'« Amboary » : 46 commandes reconnues sur 48 avec ce prompt, 33 avec l'ancien, 22 sans
  prompt ; docs/MESURES.md). « Amboary » y est malgré le risque qu'il soit recopié sur un bruit :
  le pire serait une correction non demandée, que le gardien du correcteur limite à l'orthographe
  (le sens ne change jamais) et qu'on peut annuler ; commande « Amboary » coupée, il n'y est
  pas. « Eny » (le oui du pilote) n'y est jamais.
- **Si Whisper les écrit autrement chez vous** : lancez l'apprentissage (ci-dessous), ou ajoutez
  la transcription vue dans l'historique à `apetaho_variants`, `fafao_variants`,
  `fafao_daholo_variants`, `alefa_variants` ou `amboary_variants` (§ 8, relancer l'appli).

#### En mode malgache (dictée en malgache)

Apetaho, Fafao, Fafao daholo et Alefa sont alors du malgache ordinaire : ils sont **tapés comme du
texte**. Les commandes deviennent des mots **français**, dits seuls entre deux pauses, avec les
mêmes interrupteurs et les mêmes garde-fous :

| Dire | Action |
|---|---|
| **Colle** | Ctrl+V (comme Apetaho) |
| **Efface** | efface les 5 derniers mots dictés (comme Fafao) |
| **Efface tout** | efface tout ce que Sooavoice a tapé ici (comme Fafao daholo) |
| **Envoie** | touche Entrée, après une pause (comme Alefa) ; refusée si la phrase précédente finit par un mot de liaison malgache (« sy », « ary », « fa », « ka », « ny »…) il y a moins de 3 s |

- Le modèle malgache écrit ces mots à sa façon (« kaola », « efasa », « efa stoa », « aovoa »…) ;
  les formes qui sont du malgache courant (« kala », « efa », « efa asa », « avoay ») ne sont
  **jamais** des commandes. Il en rate donc une partie (environ une sur deux avec les voix de
  synthèse ; docs/MESURES.md) : lancez l'apprentissage **en mode malgache**, il range vos formes
  dans `colle_variants`, `efface_variants`, `efface_tout_variants` et `envoie_variants` (les
  variantes d'Apetaho… ne changent pas).
- **Pilote** : il reste en français. Une phrase dictée en malgache n'est **jamais** prise pour
  « Eny » ou « Tsia » (ce sont des mots courants) : pour répondre au pilote, passez par le mode
  pilote (transcrit en français). Seule exception : pendant une tâche du pilote, « Ajanony » dit
  **seul** (le mot exact, rien d'autre dans la phrase) l'arrête, comme en français.
- La case est refusée pendant une réunion, une tâche du pilote ou une question oui/non du pilote.
  Si Sooavoice s'arrête net pendant le chargement du modèle malgache, il redémarre en français :
  recochez la case.

#### Apprendre les commandes (votre voix)

Il n'existe pas de voix malgache de synthèse pour tester : c'est **votre voix** qui dit comment
Whisper écrit ces mots. Grande fenêtre, **Dictée**, **Réglages rares**,
**Commencer…**, ou dans un terminal :

```powershell
& "$env:LOCALAPPDATA\Programs\Sooavoice\sooavoice.exe" apprendre-commandes
```

1. Sooavoice est **arrêté** pendant l'apprentissage (micro, carte graphique et `config.toml`
   libres ; depuis un terminal, il demande confirmation), puis **relancé** à la fin. Refusé
   pendant une réunion.
2. Pour chaque mot-clé (rappel de la prononciation et du sens) : **5 essais**. Entrée, dites le
   mot **seul** d'une voix naturelle, puis Entrée (comme le banc). `s` = passer ce mot, `q` =
   terminer.
3. Chaque essai est transcrit par **exactement la chaîne de la dictée** (détection de voix,
   modèle, prompt, nettoyage, remplacements) ; la console affiche ce que Whisper a écrit et si
   c'est reconnu (garde-fous de pauses d'« Alefa » non compris).
4. Les formes non reconnues sont **proposées** comme variantes (Entrée = oui). Une forme faite
   uniquement de mots français courants (« Alpha », « à l'effet », « fa fa ») est signalée par un
   **ATTENTION** et n'est ajoutée que si vous tapez `o`. Une forme qui est déjà une **autre**
   commande (« Fafao » pendant l'essai de « Fafao daholo »), ou un mot du pilote (« Ajanony »,
   « Eny », « Tsia »), n'est jamais ajoutée.
5. Les variantes acceptées sont écrites dans `config.toml` ; rapport :
   `%LOCALAPPDATA%\Sooavoice\banc\commandes-<date>.md` (transcriptions, statut, ajouts). **Aucun
   audio n'est conservé.**

#### Anciennes commandes « Sooa… »

« Sooa colle », « Sooaclean », « Sooaclean full », « Sooa valide » (et « Soit » pour « Sooa »)
sont **désactivées** par défaut (`legacy_sooa = false` dans `[commands]`) : ces phrases sont
tapées comme du texte. Pour les réactiver (en plus des mots malgaches) : `legacy_sooa = true`,
puis relancer l'appli ; leurs variantes (`paste_variants`, `clean_variants`,
`clean_all_variants`, `enter_variants`) redeviennent actives, et « Soit valide » suit
`enter_accept_soit` (à régler dans `config.toml`). Les règles de l'époque : « Soit », « Sois », « Soie », « Soi » valaient « Sooa »
seulement en premier mot d'un segment de 2 ou 3 mots qui n'est que la commande.

### Commande vocale « Apetaho » (coller)

Dites **« Apetaho »**, seul, après une pause (et suivi d'une pause) : au lieu de taper ce
mot, Sooavoice envoie **Ctrl+V**, ce qui colle le contenu **actuel** du presse-papiers là où se
trouve le curseur. Le presse-papiers n'est ni lu ni modifié par Sooavoice : vous collez ce que vous
avez copié vous-même (Ctrl+C), pas le texte dicté.

- **Reconnaissance** : voir « Commandes vocales : les mots-clés malgaches » ci-dessus. Si
  Whisper l'écrit autrement chez vous (regardez l'historique), lancez l'apprentissage ou ajoutez
  la transcription à `apetaho_variants` (§ 8).
- **Curseur sur une autre machine** (Synergy) : l'ordre « coller » est envoyé au **relais** de
  cette machine, qui fait Ctrl+V à son curseur (Ctrl+Maj+V dans un terminal autorisé). Sans
  relais appairé : **rien n'est fait** sur ce PC (bulle). Avant le 02/11/2026, Ctrl+V était
  simulé ici en comptant sur Synergy pour le relayer : Synergy **ne relaie pas** les frappes
  simulées, elles arrivaient dans la dernière fenêtre active de Windows. C'est fini.
- **Garde-fous** : jamais sur l'écran verrouillé ni l'invite UAC, ni avec Ctrl/Alt/Maj/Win tenu.
  Curseur sur ce PC : mêmes refus que la dictée (fenêtre administrateur, barre des tâches ou
  bureau, fenêtres de Sooavoice, menu ouvert, terminal).
- **Historique** : une ligne « [Apetaho] → ce PC » (avec l'application) ou
  « [Apetaho] → écran ubuntu-2823a28e » (application « Synergy »), marquée « non tapé » si
  la commande a été refusée. **Bulle** seulement en cas d'échec (« « Apetaho » non exécuté :
  fenêtre administrateur. »…).
- **Désactiver** : grande fenêtre, **Dictée**, **Commandes vocales**, ou `paste_enabled`.

**Quel écran reçoit le clavier ?** Sooavoice détecte l'écran Synergy actif ainsi :

1. **Fenêtre « SynergyDesk »** du processus `synergy-core` : quand le curseur quitte Windows,
   Synergy affiche cette fenêtre de 1×1 pixel au centre de l'écran principal (1280,720 ici) et la
   cache au retour. Lu directement, instantané : c'est la méthode utilisée sur ce PC (vérifié :
   fenêtre présente, cachée quand le curseur est sur Windows). Fiabilité : tient tant que Synergy
   garde ce mécanisme (identique dans Synergy 1, Barrier, Deskflow) ; en cas de changement de
   version, la fenêtre n'est plus trouvée et on passe aux replis.
2. **Journaux de Synergy** (lignes « switch from "X" to "Y" », « leaving / entering screen ») :
   `C:\Program Files\Synergy\synergy-daemon.log` et `C:\ProgramData\Synergy\logs\synergy.log`.
   Constaté le 02/11/2026 : `synergy.log` n'avait rien reçu du 06/09 au 02/11 à 05:55 (réinstallation
   du service Synergy 3.6.0, il est de nouveau écrit), alors que `synergy-daemon.log` recevait bien
   les bascules d'écran. Les deux sont lus ; un journal n'est retenu que s'il a été écrit depuis le
   lancement de Synergy (ou du démarrage de Windows), et la ligne la plus récente l'emporte. Ils
   servent surtout à **nommer** la machine distante (« ubuntu-2823a28e ») ; ils ne décident de
   l'écran que si la fenêtre SynergyDesk est introuvable. Sooavoice ne modifie jamais les fichiers
   ni la configuration de Synergy (niveau de journal `INFO` dans `local.json`, laissé tel quel).
3. **Curseur caché et immobile au centre** de l'écran principal : dernier repli, moins sûr (une
   application qui cache le curseur pile au centre de l'écran tromperait la détection).

Le **nom** de la machine distante vient des journaux s'ils sont à jour, sinon du bord de l'écran par
lequel le curseur est sorti (gauche → `ubuntu-2823a28e`, le portable Linux ; droite →
`laptop1-42e20686`, un autre PC Windows, d'après `synergy.conf`) ; à défaut, « autre machine »
(jamais envoyé à un relais : presse-papiers). Ce nom choisit le relais (§ 2 bis).

Test : voir § 2 bis (« Test en 30 s »).

### Commande vocale « Alefa » (touche Entrée)

Dites **« Alefa »**, seul, entre deux pauses : Sooavoice appuie sur **Entrée** (une vraie
touche, sans Ctrl/Alt/Maj) là où est le curseur. C'est la façon de valider une commande dans un
**terminal**, où la dictée n'envoie jamais d'Entrée (si `allow_terminals = true`), ou d'envoyer un
message.

- **Reconnaissance** : « Alefa », « Aléfa », « Alépha », « Alef », « Aleph », « Alpha », « À
  l'effa »… (voir les mots-clés malgaches ci-dessus), et `alefa_variants`. Jamais : « la version
  alpha », « à l'effet », « alphabet », une phrase qui contient « alpha ».
- **Garde-fous de pauses** (Entrée EXÉCUTE la ligne dans un terminal), pour **toutes** les formes
  d'« Alefa » (« Alpha » est un mot technique courant) :
  - refusé si la phrase précédente s'est terminée il y a moins de **1,2 s**
    (`enter_min_pause_ms`) — inachevée ou non —, ou si elle finit par un mot de liaison (que, de,
    à, le, la, les, un, une, ce, qui, et, ou, mais, pour, sur, dans, avec, en, si) il y a moins de
    **3 s** (« on passe à la | alpha ») ;
  - au moins 1,2 s de silence **AVANT** (mesuré par la détection de voix, depuis la voix
    précédente ou le début de l'écoute) et au moins **0,6 s APRÈS** (le segment doit être clos
    par une vraie pause, pas par une coupe forcée) ;
  - refusé : rien n'est tapé ni envoyé, le journal note « commande Entrée ignorée (pause
    insuffisante) » et une bulle discrète rappelle « Dites « Alefa » seul, après une pause. ».
  - anciennes commandes (`legacy_sooa = true`) : « Sooa valide » n'exige que la pause après la
    phrase précédente ; « Soit valide » a les garde-fous complets et suit `enter_accept_soit`.
- **Ce PC** : mêmes garde-fous que la dictée (écran verrouillé, invite UAC, Ctrl/Alt/Maj/Win
  tenu, fenêtres de Sooavoice, barre des tâches ou bureau, menu ouvert, fenêtre administrateur) ;
  dans un terminal seulement si `allow_terminals = true` (sinon bulle, rien n'est envoyé).
- **Autre machine** (Synergy) : envoyé au relais (`xdotool key --clearmodifiers Return`, mêmes
  garde-fous, terminaux si `allow_terminals` du relais). Sans relais : bulle, rien n'est envoyé.
- Après Entrée, la ligne est **validée** : « Fafao » n'efface plus rien d'avant, et la phrase
  suivante ne commence pas par une espace de jonction.
- **Historique** : « [Alefa] → ce PC » (avec l'application) ou « [Alefa] → écran
  ubuntu-… ».
- **Désactiver** : grande fenêtre, **Dictée**, **Commandes vocales**, ou `enter_enabled = false`
  dans `[commands]` ; transcriptions supplémentaires : `enter_variants`.

### Commandes vocales « Fafao » et « Fafao daholo » (effacer)

Dites **« Fafao »**, seul, entre deux pauses : Sooavoice efface les **5 derniers mots qu'il a
lui-même tapés** (réglable : grande fenêtre, **Dictée**, **Nombre de mots effacés**, 3 à 6, ou
`clean_words`, 1 à 10). Redites-le : il efface 5 mots de plus, et ainsi de suite. **« Fafao daholo »** efface
**tout ce que Sooavoice a tapé** depuis le début du contexte courant (voir ci-dessous). Rien de la
commande n'est tapé.

**Ce que « tout » veut dire.** Sooavoice garde en mémoire le texte exact qu'il a tapé ou collé
(phrases longues collées par le presse-papiers comprises) dans le **contexte courant**. Le
contexte recommence à zéro, et ce qui a été tapé avant n'est **plus jamais effaçable**, dès que :

- vous changez de fenêtre, ou le focus passe à un autre champ de la fenêtre ;
- vous tapez une touche ou cliquez (n'importe où, sauf sur le bouton flottant) — **raccourcis
  compris** (Ctrl+Z, Ctrl+←, Ctrl+V, Alt+Tab…) : tout ce qui a pu déplacer le curseur ;
- vous relancez l'écoute (raccourci, icône, bouton) ;
- une phrase n'a pas pu être tapée en entier, ou « Apetaho » a collé quelque chose ;
- une phrase contient un retour à la ligne ou une tabulation : seul ce qui suit compte.

Sooavoice **n'efface jamais au-delà** de ce qu'il a tapé : le texte que vous avez écrit vous-même
reste intact, même avec « Fafao daholo » (ce n'est **pas** un Ctrl+A + Suppr). S'il reste moins
de 5 mots dictés, seuls ceux-là sont effacés. S'il n'y a rien à effacer (contexte perdu), rien
n'est effacé et une **bulle** le dit (« « Fafao » : rien effacé, rien à effacer… »).

**Comment.** Sooavoice envoie des **Retour arrière** (touche réelle VK_BACK), autant que de
caractères à effacer, en comptant un emoji composé (👍🏽, 👨‍👩‍👧, 🇫🇷) ou une lettre avec accent
combinant pour **un seul** caractère : dans les applications qui effacent un emoji morceau par
morceau, il peut rester un fragment, jamais un caractère de trop. Un « mot » est une suite sans
espace qui n'est pas que de la ponctuation (« l'été », « c'est-à-dire », « 2026 », « 😀 » comptent
pour un) ; la ponctuation isolée (« ? », « : », « » ») part avec son mot, et l'espace devant le
premier mot effacé aussi : la phrase dictée ensuite se raccroche normalement.

- **Reconnaissance** : voir les mots-clés malgaches ci-dessus (« Fafao », « Fafaou », « Fafa
  o »… ; « Fafao daholo », « Fafao daolo », « Fafaou dahoulou », « Fafa o da olo »…). Ne sont
  **pas** des commandes : « fa fa », « le fafa », « da olo » seul, « Fafao le mot ». En cas de
  doute, la phrase est tapée telle quelle (visible, effaçable). Variantes à ajouter :
  `fafao_variants`, `fafao_daholo_variants` (§ 8), ou par l'apprentissage.
- **Garde-fous** : ceux de la dictée — rien sur l'écran verrouillé ou l'invite UAC, ni avec
  Ctrl/Alt/Maj/Win tenu, ni dans une fenêtre administrateur, la barre des tâches, une fenêtre de
  Sooavoice ou avec un menu ouvert. Les Retour arrière partent par paquets ; si la fenêtre active
  change ou si Ctrl/Alt est enfoncé entre deux paquets, l'effacement s'arrête (bulle « effacement
  interrompu ») et plus rien n'est effaçable ensuite.
- **Curseur Synergy sur une autre machine** : rien n'est fait sur ce PC. Si la machine a un relais
  appairé (§ 2 bis), la commande lui est envoyée et **c'est le relais qui efface ce qu'il a tapé
  lui-même** (même règle : même fenêtre, aucune frappe ni aucun clic sur cette machine depuis,
  même écoute) ; sinon bulle « rien effacé : … sans relais appairé ». Historique :
  « [Fafao] → écran ubuntu-2823a28e : 5 mots effacés ».
- **Terminaux** (si `allow_terminals = true` : Windows Terminal, PowerShell, Claude Code…) : la
  commande marche comme la dictée (Retour arrière dans la ligne en cours). Jamais de retour à la
  ligne tapé dans un terminal, donc on n'efface jamais une ligne déjà envoyée.
- **Historique** : « [Fafao] 5 mots effacés », « [Fafao] 2 mots effacés (tout ce que
  Sooavoice avait tapé ici) », « [Fafao daholo] 23 mots effacés », ou « [Fafao] rien
  effacé : … » (marqué « non tapé »).
- **Repli Ctrl+Retour arrière** (`clean_fallback_ctrl_backspace`, **désactivé** par défaut) :
  quand le contexte est perdu, « Fafao » envoie alors Ctrl+Retour arrière × 5 (efface 5 mots
  dans la plupart des éditeurs), **y compris des mots que vous avez tapés vous-même**, et rien
  pour « Fafao daholo ». Dans le Bloc-notes classique et certains champs anciens, Ctrl+Retour
  arrière insère un petit carré (caractère de contrôle) au lieu d'effacer. À n'activer qu'en connaissance de cause.
- **Désactiver** : grande fenêtre, **Dictée**, **Commandes vocales** (un interrupteur pour chacune), ou
  `clean_enabled` / `clean_all_enabled`.

### Commande vocale « Amboary » (corriger)

Dites **« Amboary »** (« répare-le », « am-bou-ari »), seul, entre deux pauses : Sooavoice
corrige ce qu'il vient de taper dans le champ (noms du vocabulaire mal transcrits, accords,
ponctuation, hésitations « euh », « heu », « hum », « ben », « bah », mots-outils doublés comme « le le »),
**sans jamais changer le sens** et sans rien envoyer sur Internet. « Ben » prénom reste (« Ben arrive
demain », « Ben vous appelle », « oui, ben est là ») : « ben » n'est retiré que devant « je »,
« tu », « on », « c' », « ça », « oui », « non », « si », « voilà », « alors », « bon ». « hum »,
« bah », « ben » qui sont des noms restent (« un hum dans l'enregistrement », « M. Bah », « chez
Ben », « Bah arrive demain ») ; une hésitation seule dans sa phrase (« Bah. », « Hum ! ») aussi.
« son son », « ton ton » (noms), « est est », « elle elle », « lui lui » (« La zone Est est
fermée », « Pour elle elle a tout fait ») restent aussi. Par prudence, un mot seul n'est jamais
remplacé par un nom du vocabulaire qui lui ressemble, ni mis en majuscule s'il peut être un mot
courant (« vite », « signal »), et un nom de plusieurs mots ne prend pas sa majuscule juste après
un déterminant (« une passion web » reste). **De vrais mots français ne deviennent jamais un nom de
la liste de base livrée** (« mal caché » ne devient pas « malgache », « ma botte » pas « Mayotte »,
« son net » pas « Sonnet », « Claude a codé » pas « Claude Code »), **et un prénom ne devient
jamais un produit** (« Soa cette semaine » reste, « claudia code » ne devient pas « Claude
Code ») : un mot que le dictionnaire français de Windows ne connaît pas n'est pas une preuve de
faute, c'est le plus souvent un nom. Plusieurs mots ne deviennent donc jamais un nom de la liste de
base, et aucun nom n'est rapproché « à peu près » ; seules les paires exactes de
`remplacements.tsv` corrigent une transcription ratée. Un mot seul ne prend la casse d'un nom de
base que s'il ne peut pas être un nom propre (« rgpd » → « RGPD », « github » → « GitHub »). Les
noms que **vous** avez ajoutés au vocabulaire prennent leur casse d'un mot seul, et de plusieurs
mots collés seulement aux mêmes lettres quand l'un d'eux est inconnu du dictionnaire (« sooa tek »
→ « Sooatek »), jamais depuis de vrais mots (« son net » reste même si vous avez ajouté « Sonnet »).
Pour un nom que Whisper écrit mal ou en minuscules, ajoutez une paire exacte dans
`remplacements.tsv` (« hugging face » → « Hugging Face »).

- **Portée** : ce que Sooavoice a tapé dans le champ depuis votre dernière frappe ou votre dernier
  clic, et depuis la dernière correction (une phrase déjà corrigée ne l'est jamais deux fois), au
  plus les 3 dernières phrases. Le mot lui-même n'est jamais tapé ; une bulle « correction… »
  confirme tout de suite qu'il a été reconnu.
- **Remplacement direct** : seule la fin qui change est effacée (Retour arrière) puis retapée, avec
  la même règle que « Fafao » : même fenêtre, même champ, aucune frappe ni aucun clic de votre part
  entre la demande et l'écriture, aucune phrase dictée entre-temps. Sinon rien n'est écrit et une
  bulle le dit. Texte avec des emojis ou des accents décomposés : laissé tel quel (le nombre de
  Retour arrière serait incertain).
- **Jamais corrigé** : un champ de mot de passe (style Windows `ES_PASSWORD`, ou UI Automation)
  — rien n'est réécrit, rien n'en est montré dans une bulle ni dans l'historique ; un champ dont UI
  Automation ne dit pas s'il est un mot de passe (application qui ne répond pas, fenêtre lancée en
  administrateur) n'est pas corrigé non plus, avec sa propre bulle (« le champ ne se laisse pas
  lire »), et reste à corriger plus tard ; une phrase dictée en malgache, ni ce qui la précède (le correcteur est
  français : seule la phrase française qui suit est reprise) ; ce qui a été tapé avant un ordre du
  pilote (touche du pilote, Ctrl+V, Entrée, clic, tâche de Freefall, geste de Claude par
  `pilote-souris` ou `pilote-ui` : le champ a pu changer). Curseur
  Synergy sur une autre machine : refusé (« curseur sur l'écran … »), le texte local n'est pas touché.
- **Modèle sans réponse** (délai dépassé, erreur, modèle absent) : la bulle ne dit ni « Corrigé » ni
  « rien à corriger » mais « Correction simple seulement (…) » ou « rien de vérifié, … », et ces
  phrases ne sont pas marquées corrigées : un « Amboary » suivant les reprend.
- **Bulle avec « Annuler »** : elle montre l'écart en court (« « cloud code » → « Claude Code » »,
  « « euh » retiré »), ou « rien à corriger », 10 s. « Annuler » retape le texte d'origine par le
  même mécanisme, tant que le curseur n'a pas bougé et que rien n'a été dicté depuis ; la bulle ne
  prend pas le focus. Original et correction vont dans l'historique (« [Amboary] », « [Amboary
  annulé] »), comme les autres commandes ; le journal ne garde que des comptes.
- **Frappe interrompue** (fenêtre changée, touche tenue) : si l'effacement a eu lieu mais pas la
  frappe, ce qui a été tapé est effacé et l'original retapé ; si même cela échoue, la fin d'origine
  est mise dans le presse-papiers et une bulle demande de vérifier le texte.
- **Modèle local** : sur une carte NVIDIA, Qwen3.5-4B sur la carte (abandon au-delà de 2 s) ;
  sinon Qwen3.5-2B sur le processeur (abandon au-delà de 4 s ; sur un circuit intégré, le
  processeur est deux fois plus rapide). Sans le modèle, seule la correction simple s'applique
  (remplacements, vocabulaire, hésitations, mots doublés) et une seule bulle dit ce qui manque
  (`llama-server` d'abord, puis le modèle) et comment le télécharger : menu Démarrer **Sooavoice -
  télécharger le correcteur** et `scripts\fetch-models.ps1 -Correcteur 2B -CorrecteurSeul`
  (1,3 Go) ou `-Correcteur 4B` (2,7 Go), chacun cité seulement s'il existe sur ce poste. Si seul
  l'autre modèle est présent, il est pris (le 2B sur la carte NVIDIA, ou le 4B sur le processeur).
  **Mémoire de la carte** : juste avant de lancer le modèle sur une carte NVIDIA, sa mémoire libre
  est lue (`nvidia-smi`) ; il en faut la taille mesurée du modèle plus 1 Go (environ 4,5 Go pour le
  4B). Sinon, ou si elle ne se lit pas, le modèle tourne sur le processeur (le 2B, ou à défaut le
  4B ; une bulle le dit) : rien n'est jamais retiré de la carte (Whisper, modèle de Freefall). Avant son premier chargement, le modèle est vérifié (taille et SHA-256, quelques
  secondes, une seule fois : le résultat est noté dans `<modèle>.verifie`, refait si le fichier
  change). Un modèle abîmé n'est pas chargé : une bulle le dit, et la même commande le remplace. Le
  serveur du modèle (`llama-server`, dans `llama\vulkan` et `llama\cpu` à côté de
  `sooavoice.exe`) démarre à la première correction, sans fenêtre, et s'arrête après 10 minutes
  sans usage et à la fermeture de Sooavoice. S'il ne démarre pas, ou s'il dépasse le délai ou
  échoue trois phrases de suite, la correction simple prend le relais et le modèle est réessayé
  10 minutes plus tard. S'il s'arrête de lui-même en cours de session, il est relancé une fois à
  la correction suivante ; s'il s'arrête encore, une bulle le dit et la correction simple prend le
  relais. Quand le modèle partage le calcul avec Whisper (tout sauf une carte NVIDIA), il n'est pas
  sollicité pendant qu'une phrase se transcrit : la dictée passe toujours d'abord. Une nouvelle
  phrase dictée abandonne la correction en cours.
- **Réglages** (`[correcteur]` de `config.toml`) : `materiel` = `"auto"` (défaut), `"gpu"`
  (le modèle sur la carte, même un circuit intégré : Radeon 880M non mesurée), `"cpu"` ou
  `"sans-modele"` ; `modele` (fichier .gguf du dossier des modèles, vide = selon le matériel) ;
  `carte` (périphérique de llama-server, « Vulkan1 »…) ; `arret_minutes` (10 ; 0 = jamais) ;
  `delai_ms` (0 = 2 s sur NVIDIA, 4 s sinon) ; `dossier_llama` (vide = à côté de l'exe).
- **Reconnaissance** : voir les mots-clés malgaches ci-dessus (« Amboary », « Amboarny »,
  « Ambouari »…), et `amboary_variants`. Jamais dans une phrase (« Amboary le texte » est tapé
  tel quel), ni « Amboise », « Ambroise ».
- **Désactiver** : grande fenêtre, **Dictée**, **Commandes vocales**, ou
  `correct_enabled = false` dans `[commands]` : le mot est alors tapé comme du texte.

#### Mode « correction auto »

Sans rien dire : **après 2 secondes de silence** qui suivent une phrase tapée, Sooavoice corrige
ce qu'il a tapé dans ce champ et qui n'a pas encore été corrigé (au plus les 3 dernières phrases),
par le même mécanisme que « Amboary » : même gardien, même bulle « Annuler » quand le texte change.
Éteint par défaut.

- **Allumer / éteindre** : grande fenêtre, **Accueil** ou **Dictée**, **Correction automatique**.
  Allumé, un **petit carré bleu cerné de blanc** est dessiné dans
  le coin bas-droit du bouton flottant ; un clic sur ce carré l'éteint. Éteint, il n'y a pas de
  carré et tout le bouton, coin compris, garde son clic (dictée) : un clic pour couper le micro
  n'allume jamais la correction automatique. Le glisser ne change pas.
- **Silence** : **Dictée**, **Attendre avant de corriger** (1, 2, 3, 5 ou 10 secondes), ou
  `delai_silence_s` (1 à 10) dans `[correcteur]` de `config.toml` ; `correction_auto = true`
  l'allume.
- **Ce qui l'interrompt** : une nouvelle parole fait repartir l'attente ; une frappe ou un clic
  l'arrête (rien n'est corrigé avant la phrase dictée suivante). Pendant le calcul, toute parole,
  frappe ou clic abandonne la correction sans rien écrire.
- **Discret** : rien n'est dit quand il n'y a rien à corriger, ni quand la correction est abandonnée
  ou refusée ; seules les corrections faites vont dans l'historique (« [Correction auto] »).
  Une phrase déjà corrigée (par le mode auto ou par « Amboary ») n'est jamais reprise.
- **Jamais** en mode pilote ni pendant une réunion. Allumer le mode lance le modèle tout de suite
  (il se charge pendant la première phrase).

#### Ce que le correcteur garantit, et ce qu'il ne garantit pas

Garanti (vérifié mot à mot par le gardien, après le modèle, pour chaque phrase) :

- **Le sens ne change pas** : chaque écart doit être d'un type permis (majuscules, ponctuation,
  accents, terminaisons d'accord, élision, trait d'union, hésitations « euh », « heu », « hum »,
  mots doublés, noms du vocabulaire, « ne » de la négation, espace dans un nombre ou une heure), et
  restent identiques les nombres, négations, noms propres, dates, heures, pronoms et questions. Au
  moindre écart hors de cette liste, la phrase entière reste telle quelle (« refusée »).
- **Pas de point final ajouté** : une phrase dictée sans point n'en reçoit pas (le gardien retire
  un point ajouté par le modèle et juge le reste).
- **Rien hors de la portée** : seulement ce que Sooavoice a tapé dans le champ, depuis votre
  dernière frappe ou votre dernier clic, au plus les 3 dernières phrases, et jamais deux fois.
- **Rien d'écrit si la situation a changé** : autre fenêtre, frappe, clic ou nouvelle phrase
  entre la demande et l'écriture ; « Annuler » rend l'original.
- **Délai borné** : une phrase non corrigée à temps (2 s sur NVIDIA, 4 s ailleurs) reste telle
  quelle ; la dictée ne l'attend jamais.

Pas garanti :

- **Que tout soit corrigé** : un petit modèle laisse passer des fautes, et le gardien refuse
  parfois une bonne correction par prudence (mesures : `docs/MESURES-correcteur.md`).
- **Que la correction soit la bonne** quand deux graphies sont possibles (« a » ou « à »,
  homophones) : le sens global est gardé, pas forcément l'intention ; relisez ce qui compte.
- **Le compte exact des caractères** quand l'application modifie elle-même le texte et ne se
  laisse pas relire (voir les limites ci-dessous) : la correction s'abstient sur les emojis et
  accents décomposés, et sur un champ relu qui ne finit pas par le texte tapé.

**Confidentialité** : tout reste sur ce PC. Le modèle tourne localement (`llama-server` écoute
sur 127.0.0.1 seulement, sur un port libre, et s'arrête avec Sooavoice) ; aucun texte n'est envoyé
sur Internet. Le seul téléchargement est celui du modèle, à votre demande. Le journal ne garde que
des comptes et des durées, celui de `llama-server` (`correcteur-serveur.log`) ne contient pas
le texte ; original et correction ne vont que dans l'historique, comme vos dictées.

Relecture du champ : avant d'effacer, la correction relit le champ par UI Automation (texte à
gauche du curseur, sinon valeur du champ). S'il ne finit pas par ce que Sooavoice a tapé, ou si
une sélection y est posée (complétion en ligne de la barre d'adresse, d'Excel), rien n'est écrit
(« le champ ne finit pas par ce que Sooavoice a tapé »). Après la frappe, il est relu de nouveau :
s'il ne montre pas le texte attendu, la bulle demande de vérifier (jamais « Corrigé »). Champ qui
ne se relit pas : le mode auto n'y écrit rien ; « Amboary » y écrit, mais la bulle dit « champ non
relu (vérifiez) », et une phrase que le mode auto n'a pas pu y écrire reste à corriger. Champ dont
on ne lit que la valeur, qui contient le texte tapé sans finir par lui (complétion en ligne,
dictée au milieu d'un texte) : rien n'est écrit, ni par le mode auto ni par « Amboary » (« le
curseur n'est peut-être pas juste après »), car des Retour arrière pourraient effacer autre chose.

Limite de « Fafao » : il ne relit pas le champ. Si l'application **modifie elle-même** ce
qui vient d'être tapé (correction automatique de Word ou Outlook : « ... » → « … »,
« oeuvre » → « œuvre », complétion automatique), le compte peut être faux d'autant de caractères :
effacer une phrase où Word a remplacé « ... » par « … » efface 2 caractères de trop. Les
applications de texte simple (Bloc-notes, navigateurs, VS Code, terminaux) ne font pas cela.

#### Limites connues du correcteur

Ce qui n'est pas corrigé, ou seulement en partie (relecture du 21/12/2026) :

- **Mode malgache** : « Amboary » n'y est pas reconnu (le mot est tapé) et le mode auto ne
  corrige jamais après une phrase malgache ; le texte malgache n'est jamais corrigé. Il n'existe
  pas de commande pour corriger dans ce mode. **Question ouverte** : faut-il un mot de commande et
  une correction en mode malgache, ou les laisser coupés ?
- **Relecture du champ** : seulement là où l'application expose son texte à UI Automation
  (TextPattern ou ValuePattern). Ailleurs, le mode auto ne corrige plus rien et « Amboary » écrit
  sans relecture (bulle « non relu »). Avec la seule valeur du champ (sans position du curseur),
  une dictée au milieu d'un texte n'est pas vérifiable : rien n'y est corrigé. Les changements d'un caractère pour un
  que font les applications (apostrophe ou guillemets droits devenus typographiques, majuscule de
  début de phrase) sont acceptés ; ceux qui changent le nombre de caractères (« ... » → « … »,
  guillemets français avec espaces de Word) font refuser la correction et vider le tampon (« Fafao »
  n'efface plus rien de cette phrase). Après la frappe, le champ est relu pendant 1 s au plus : une
  application plus lente peut encore donner l'avertissement « le champ ne montre pas le texte
  attendu » (et la fin d'origine au presse-papiers) alors que la correction est juste. Aucun essai
  réel dans Word, Outlook, Excel ou la barre d'adresse : le comportement de ces applications n'a
  pas été observé. « Fafao » ne relit pas le champ.
- **Hésitations et doublons** : par prudence, « ben » devant « il », « nous », « vous » ou une
  virgule reste (« ben il faut » n'est pas nettoyé) ; « hum », « hm », « bah », « beh », « ben » ne
  partent qu'en tête de proposition (début de phrase, après une virgule, « et », « mais »…) :
  « il est hum parti » reste tel quel, comme « un léger hum » ou « il a dit bah » ; en tête de
  phrase avec une majuscule, seulement devant une virgule ou « je », « oui », « non »… (« Hum, je
  crois », pas « Hum est une onomatopée »). « est est » et « elle elle » ne sont plus nettoyés même
  quand ce sont de vrais bégaiements ; un mot répété trois fois ou plus (« le le le chat », « la la
  la ») ou dont une copie a une majuscule hors tête de phrase (« La La Land ») reste aussi ; « Ben
  c'est mon frère » (prénom sans virgule devant « c' ») perd encore « Ben ».
- **Noms de produits dictés en plusieurs mots** (troisième relecture du 21/12/2026, voie prudente) :
  ils ne se corrigent plus sans paire exacte, que le nom soit de la liste de base ou ajouté par
  vous : « hugging face », « claude code », « google drive », « vs code », « mondial relay »,
  « play right » restent tels quels, comme les à-peu-près (« cloud code », « cloude code », « lama
  cpp »). Raison : un mot inconnu du dictionnaire est le plus souvent un prénom (« Soa », « Hery »,
  « claudia », « malo »), et la dictée met en minuscule le premier mot d'un morceau qui continue une
  phrase. Remède : une paire exacte dans `remplacements.tsv` (« hugging face » → « Hugging Face »),
  qui s'applique partout où ces mots apparaissent, y compris après un prénom. Un mot seul ne prend
  la casse d'un nom de base que s'il ne peut pas être un nom propre : sigle sans voyelle (« rgpd »,
  « pdf »), mot à plusieurs capitales (« GITHUB »), ou nom à casse mêlée (« github » → « GitHub »,
  « javascript » → « JavaScript » si Windows ne connaît pas le mot) ; « cuda », « tana », « yolo »
  restent (un prénom pourrait s'écrire ainsi). Les noms que vous avez ajoutés ne se rapprochent
  plus « toujours » : d'un mot seul aux mêmes lettres (accents à part), de plusieurs mots collés aux
  mêmes lettres seulement avec la langue française installée, si l'un des mots lui est inconnu et
  qu'aucun n'est un prénom écrit en minuscules (« claude »). Une paire exacte de la table de base
  s'applique même après un prénom (« Soa tek » → « Sooatek »). Si le dictionnaire de Windows tarde
  (plus de 300 ms pour un mot), le correcteur travaille une minute comme sans langue française.
- **Sans langue française, ou dictionnaire mis en pause** (quatrième relecture du 21/12/2026) : un
  nom que vous avez ajouté ne se remet plus d'un mot seul aux accents près (« Radéon » reste, sinon
  « Marché » deviendrait « Marche » si vous avez ajouté « Marche »), ni dans la casse d'un sigle si
  le mot dicté peut être un prénom (« nvidia » reste, « Nvidia » aussi) ; seule une casse mêlée se
  remet (« sooavoice » → « SooaVoice »). Avec le dictionnaire, ces corrections reviennent pour un
  mot qu'il ne connaît pas. Un mot sans réponse du dictionnaire (délai) compte comme un prénom
  possible. Un texte écrit en capitales ne prend jamais la casse d'un nom de base qui n'est pas à
  casse mêlée (« ATTENTION AU SIGNAL » reste ; « GITHUB » → « GitHub » se fait).
- **Deux prénoms dictés sans virgule** : si vous avez ajouté un nom qui est leur collage
  (« Lovasoa »), « lova soa et moi » devient « Lovasoa et moi » quand Windows ne connaît pas l'un
  des deux mots. C'est la règle des noms ajoutés (mêmes lettres, un mot inconnu) ; le cas est
  ambigu sans virgule. Remède : dicter la virgule, ou retirer le nom du vocabulaire.
- **Hésitation après « et », « ou », « mais »… en fin de proposition** (« entre oui et euh. ») : elle
  reste, pour ne pas laisser la conjonction seule.
- **Paires de la table de base** (`assets/remplacements-base.tsv`) : le correcteur n'applique pas
  celles dont le côté gauche n'est fait que de vrais mots français (« soit voix », « type script »,
  « java script », « git hub », « open AI », « API platform », « AI acte », « IA acte » : liste
  `assets/remplacements-base-vrais-mots.tsv`), ni celles qui ne changent que la casse (« claude
  code » → « Claude Code », « github » → « GitHub » : elles suivent les règles de la casse ci-dessus).
  **La dictée, elle, les applique toujours** à la transcription, depuis votre `remplacements.tsv`
  (copié de la table de base au premier lancement) : « Il choisit soit voix soit texte » y devient
  encore « Il choisit Sooavoice soit texte ». Retirez la ligne de `remplacements.tsv` si cela
  vous gêne. Une de ces paires que vous auriez ajoutée vous-même, à l'identique, est aussi ignorée
  par le correcteur (elle ne se distingue pas de la copie). Hors de cette liste, la table livrée ne
  garde que des paires dont un mot de gauche est inconnu du dictionnaire de Windows (test
  `table_de_base_hors_dictionnaire`, vérifié le 21/12/2026) ; un sigle épelé (« R G P D ») compte
  comme inconnu.
- **Gestes de Claude** (`pilote-souris`, `pilote-ui`) : chaque geste prévient Sooavoice par le canal
  du pilote juste avant de partir, et ce qui a été dicté avant n'est plus effaçable ni corrigeable.
  Le geste attend que Sooavoice ait fini ce qu'il écrit (phrase, « Fafao », « Amboary ») ; au-delà
  de 2,5 s il est refusé (rien d'autre ne change) et Claude le refait. Du préavis à la sortie de la
  sous-commande, ce qui est dicté n'entre pas non plus dans ce qui est effaçable ou corrigeable, et
  « Fafao » ou « Amboary » dits pendant ce temps ne font rien (« rien à effacer ») ; une
  sous-commande tuée avant de dire qu'elle a fini est attendue 15 s. Le préavis va au Sooavoice en
  service même si la sous-commande vient d'un autre programme (build d'un autre dossier) ; seul
  l'accord d'un geste verrouillé exige le même programme. `pilote-ordre` (ouverture, rangement,
  ChatGPT, tâche de Freefall) prévient aussi, une fois l'ordre reconnu (un ordre non reconnu rend
  le code 2 sans rien invalider), et renouvelle son préavis toutes les 5 s tant que l'ordre dure.
  Le renouvellement porte l'identifiant de l'ordre : lui seul n'attend pas la fin d'une phrase en
  train de s'écrire (il ne peut pas être refusé tant que l'ordre est en cours) ; le geste d'une
  autre sous-commande, même pendant l'ordre, attend la fin de l'écriture. Chaque préavis ferme sa
  connexion au canal dès la réponse reçue. Si Sooavoice tourne sans canal du pilote (démarrage en cours, pilote indisponible),
  les gestes de `pilote-souris`, `pilote-ui` et les ordres de `pilote-ordre` sont refusés avec
  « refais le geste dans 10 s » ; un Sooavoice en service d'avant le préavis les refuse aussi
  (redémarrez-le). Un préavis refusé ne consomme pas la capture numérotée. Seul Sooavoice absent
  les laisse partir sans préavis. La mise au premier plan d'une fenêtre par `pilote-souris` part
  encore avant le préavis. Les outils du navigateur de Claude (claude-in-chrome) ne préviennent
  pas : après un clic de Claude dans une page web pendant que vous dictez dans la même page,
  « Fafao », et « Amboary » sur un champ qui ne se relit pas, peuvent écrire dans le champ où
  Claude a cliqué (là où le champ se relit, « Amboary » et le mode auto refusent).
- **Mémoire de la carte** : mesurée au lancement seulement, par `nvidia-smi`, et seulement pour une
  carte NVIDIA. Un modèle chargé sur la carte après le correcteur (Freefall, Whisper rechargé) peut
  encore manquer de place : rien n'est déchargé ni d'un côté ni de l'autre. Une autre carte forcée
  par `materiel = "gpu"` n'est pas vérifiée. La marge de 1 Go est une estimation.
- **4B sur le processeur** (seul modèle présent, carte trop occupée) : vitesse non mesurée ; trois
  délais dépassés de suite le coupent.
- **Serveur arrêté en cours de session** : vu seulement à la correction suivante ; celle pendant
  laquelle il s'arrête rend la correction simple (« le modèle n'a pas répondu à temps »).
- **`-Correcteur auto`** lit le nom des cartes par Windows, sans distinguer une NVIDIA intégrée ;
  l'appli prend alors l'autre modèle s'il est seul présent.
- **Port de `llama-server`** : choisi libre puis rendu avant le lancement ; un autre programme peut
  le prendre entre-temps (rare ; tout reste sur 127.0.0.1).
- **Frappe interrompue** : si Windows n'accepte qu'une partie du premier Retour arrière, la bulle
  peut dire « rien corrigé » alors que quelques caractères ont disparu ; quand la fin d'origine va
  au presse-papiers, la copie précédente y est remplacée.
- **Mode auto** : une correction sans réponse au bout de 30 s n'est pas annulée ; un second
  « Amboary » n'annule pas le premier (sa bulle remplace la première).
- **Mots de passe** : seuls les champs que Windows ou UI Automation disent masqués sont reconnus ;
  la dictée elle-même y tape et l'historique garde la phrase, comme avant le correcteur.
- **Saisie tactile ou au stylet** : non vérifié qu'elle annule la correction comme une frappe.

### Le menu (clic droit sur l'icône ou sur le bouton)

Sept lignes ; tout le reste est dans la grande fenêtre. Les raccourcis actifs sont affichés à droite.

- **Ouvrir Sooavoice** : la grande fenêtre (§ 2).
- **Micro coupé** / **Dictée** / **Mode pilote** : un seul est coché ; recliquer dessus ne fait rien.
- **Démarrer une réunion** (§ 7). Pendant une réunion, **Arrêter la réunion** et **Mettre en pause** ;
  Dictée et Mode pilote sont alors grisés. Ensuite « Compte rendu en préparation… », puis **Nommer les
  intervenants…**, qui ramène l'écran des noms.
- **Ajouter un mot…** : ajouter un nom propre au vocabulaire, ou en retirer un (§ 4).
- **Quitter** : la phrase en cours et celles en attente sont encore transcrites et tapées. Pendant une
  réunion, Sooavoice demande confirmation : le son serait effacé, sans compte rendu.

Une ligne s'ajoute en tête quand la transcription a un problème : **Réessayer la carte graphique**
(le processeur la remplace) ou **Réessayer la transcription** (elle ne marche plus, et aucune réunion ne
peut démarrer). Pas pendant une réunion.

Si la grande fenêtre ne peut pas s'ouvrir (WebView2 absent, ou arrêté sur une erreur), un sous-menu
**Réglages** reprend les réglages les plus courants : micro, langue, commandes vocales, remplacements,
historique, raccourcis de la dictée et de l'ajout d'un mot, voix, réunions, démarrage, ordinateur Linux,
dossier des données. Le reste se règle dans `config.toml` (§ 8), Sooavoice fermé : thème, taille du
bouton, durée de l'historique, votre nom, dossier des réunions, touche et vitesse de voix du pilote,
raccourcis des réunions et du pilote.

## 2 bis. Écrire sur une machine Linux via Synergy (relais)

Le clavier et la souris du PC fixe pilotent aussi, par **Synergy**, le portable Linux (écran
Synergy `ubuntu-2823a28e`, Ubuntu 24.04, session X11, à **gauche** du PC fixe). Quand le curseur
est sur le portable, la phrase dictée doit être tapée **là-bas**, pas sur Windows.

**Ce qui se passe à chaque phrase** (le PC fixe regarde l'écran Synergy actif juste avant) :

| Curseur | Relais appairé et joignable | Résultat |
|---|---|---|
| Sur ce PC | — | tapé ici (garde-fous habituels, terminaux refusés sauf `allow_terminals`) |
| Sur le portable | oui | envoyé au relais (quelques millisecondes de réseau en Wi-Fi), qui le tape au curseur du portable |
| Sur le portable | non, ou pas de réponse en 500 ms | **rien n'est tapé nulle part** ; phrase dans le presse-papiers (partagé par Synergy : Ctrl+V sur le portable), bulle « Curseur sur l'écran ubuntu-2823a28e : phrase copiée (relais non configuré) » ; plusieurs phrases de suite sont cumulées |
| Sur `laptop1-42e20686` (PC Windows, sans relais) | — | presse-papiers + bulle |
| Machine non identifiée | — | presse-papiers + bulle |

Historique : « → écran ubuntu-2823a28e : envoyé au relais (tapé) », « … : copié ».

Le **relais** est un petit programme Linux (`sooavoice-relais`, sans modèle ni micro) lancé avec
la session graphique (service systemd --user). Il écrit au curseur du portable, avec ses propres
garde-fous :

- **frappe ou collage selon le clavier** : la phrase est tapée par `xdotool type` (8 ms au moins
  entre deux caractères) seulement si **chacun** de ses caractères est sur une touche du **groupe
  XKB actif** de la disposition (niveaux 1 à 4 : seul, Maj, AltGr, AltGr+Maj). En AZERTY : é è à
  ç ù ’ « » € passent ; **ô ê î œ É À ✓ …, emojis** non (touche morte ou aucune touche : xdotool
  devrait remapper une touche libre le temps de la frappe, et l'application lit parfois la
  mauvaise table : « à côté » devenait « à cbté », « ✓ » disparaissait). Une telle phrase est
  **collée** : presse-papiers (xclip) + Ctrl+V, puis l'ancien texte du presse-papiers est remis
  après `paste_restore_delay_ms` (500 ms). **Synergy partage le presse-papiers** : la phrase y
  passe aussi côté Windows le temps du collage, puis l'ancien contenu revient ; un contenu qui
  n'est pas du texte (image, fichiers copiés) est remplacé par la phrase. `sooavoice-relais etat`
  affiche le groupe actif et ce qui sera tapé ou collé (ligne « Clavier ») ;
- **terminal** au premier plan (GNOME Terminal, Console, Konsole, xterm, Alacritty, kitty,
  WezTerm, Tilix, Terminator…, d'après la classe de la fenêtre) : par défaut pas de frappe, phrase
  dans le presse-papiers + notification (« Ctrl+Maj+V pour coller »). Pour l'autoriser :
  `"allow_terminals": true` dans `~/.config/sooavoice-relais/relais.json` (voir « Terminaux » plus
  bas). Dans un terminal autorisé, jamais de touche Entrée (retours à la ligne → espace), collage
  par **Ctrl+Maj+V** ;
- **bureau à distance** au premier plan (NoMachine `nxplayer.bin`/`nxrunner.bin`, Remmina, VNC,
  RDP, AnyDesk…) : même chose (`allow_remote_desktop`) ;
- **écran verrouillé** : rien n'est tapé (presse-papiers, sans notification) ;
- **espace entre les phrases** : seulement si la fenêtre est la même qu'à la phrase précédente et
  que vous n'avez rien tapé ni cliqué entre-temps (comme sur Windows) ;
- **aucune fenêtre active** (`_NET_ACTIVE_WINDOW` = 0 : aucune fenêtre n'a le focus clavier, par
  exemple après un clic sur le bureau ou la fermeture d'une fenêtre) : presse-papiers +
  notification « cliquer dans la fenêtre où écrire » ;
- phrase de plus de 400 caractères : collée (même collage, presse-papiers restauré) ;
- « Apetaho » : Ctrl+V au curseur du portable (Ctrl+Maj+V dans un terminal autorisé ; refusé
  dans un terminal non autorisé) ;
- « Alefa » : touche Entrée au curseur du portable (refusée dans un terminal non autorisé) ;
  le relais doit être à jour (message `key` ; un relais plus ancien répond « requête inconnue ») ;
- **« Fafao » / « Fafao daholo »** : le relais garde le texte exact qu'il a tapé ou collé
  dans le contexte courant ; ce contexte recommence à zéro au changement de fenêtre active, à la
  moindre frappe ou au moindre clic sur le portable (temps d'inactivité X11), à un collage
  « Apetaho », à une remise en route de l'écoute sur le PC fixe, et après un retour à la ligne.
  L'effacement se fait par `xdotool key --clearmodifiers BackSpace` par paquets de 10, avec arrêt
  si la fenêtre active change ou si vous tapez entre deux paquets. Jamais au-delà de ce que le
  relais a tapé.

**Wayland** (Ubuntu 25.10 et suivantes, dont 26.04 : GNOME n'a plus de session X11). Sous
Wayland, `xdotool` n'atteint plus les fenêtres (XTEST ne touche que les fenêtres XWayland) : la
phrase arrivait au presse-papiers mais n'était plus tapée. Le relais tape désormais par le
**portail RemoteDesktop** de GNOME (xdg-desktop-portal) :

- **autorisation une fois** : au premier démarrage du service (ou à la première phrase), GNOME
  demande « Autoriser le contrôle à distance ? » : accepter. Un jeton
  (`~/.config/sooavoice-relais/portail.token`, 0600) la rappelle ensuite sans question, y compris
  après redémarrage. Effacer ce fichier pour redemander ; un refus met les phrases au
  presse-papiers pendant 5 min, puis la question revient ;
- **témoin** dans la barre du haut de GNOME tant que la session est ouverte. L'arrêter depuis le
  témoin ferme la session ; le relais en rouvre une (sans question) à la phrase suivante ;
- même règle de clavier qu'en X11 (disposition lue par XWayland) : tapé si chaque caractère est
  sur une touche, sinon collé (`wl-copy` + Ctrl+V par le portail) ;
- **fenêtre active illisible** sous Wayland : terminal et bureau à distance ne sont **pas
  détectables**. Sauf `"allow_terminals": true`, retours à la ligne et tabulations deviennent une
  espace **partout** (rien ne s'exécute tout seul dans un terminal) ; collage par Ctrl+V seulement
  (dans un terminal, utiliser Ctrl+Maj+V soi-même). « Alefa » (Entrée) est envoyé quelle que soit
  la fenêtre (commande explicite) ;
- espace entre les phrases et « Fafao » : d'après le temps d'inactivité de **Mutter**
  (`org.gnome.Mutter.IdleMonitor`) ; un clic ou Alt+Tab remet le contexte à zéro. Illisible :
  ni espace ni effacement (prudence) ;
- `sooavoice-relais etat` affiche « Wayland, … frappe par le portail : … ».

### Installation sur le portable

Dans un terminal du portable (dépôt cloné, ou binaire copié depuis le PC fixe) :

```bash
git clone https://github.com/Flo976/sooavoice.git ~/dev/sooavoice   # dépôt privé : gh auth login avant
cd ~/dev/sooavoice && git checkout main
bash scripts/install-relais-linux.sh
# ou, avec un binaire compilé ailleurs (WSL du PC fixe : même glibc 2.39 qu'Ubuntu 24.04) :
bash scripts/install-relais-linux.sh --binaire /chemin/sooavoice-relais
```

Le script : installe ce qui manque parmi `xdotool`, `xclip`, `libnotify-bin` (X11) ou
`wl-clipboard`, `xdg-desktop-portal-gnome`, `libnotify-bin` (Wayland), compile si besoin (`cargo build --release -p sooavoice-relais`, cargo 1.89 suffit),
copie le binaire dans `~/.local/bin`, crée et démarre le service
`~/.config/systemd/user/sooavoice-relais.service` (lié à `graphical-session.target`, environnement
`DISPLAY`/`XAUTHORITY` de la session importé : `DISPLAY=:1` sur le portable, jamais supposé).

**Pare-feu** : ufw est inactif sur le portable (rien à faire). S'il est activé un jour :

```bash
sudo ufw allow from 192.168.3.180 to any port 47310 proto tcp
sudo ufw allow from 192.168.3.180 to any port 47310 proto udp
```

(192.168.3.180 = PC fixe ; ou `bash scripts/install-relais-linux.sh --ufw`.) Rien à ouvrir sur
le PC fixe : il ne fait que des connexions sortantes.

### Appairage (une fois)

1. PC fixe : grande fenêtre, **Réglages**, **Réglages rares**, **Écrire sur un ordinateur Linux**. Le dialogue affiche
   `sooavoice-relais appairer XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX` (code de 128 bits + 10 bits de
   contrôle, nouveau à chaque appairage) : bouton **Copier**.
2. Portable, dans un terminal : coller (Ctrl+Maj+V ; le presse-papiers est partagé par Synergy) et
   ajouter le nom d'écran :
   `sooavoice-relais appairer XXXX-…-XXXX --ecran ubuntu-2823a28e`
3. Le PC fixe cherche le relais tout seul pendant 3 min (diffusion UDP authentifiée sur le réseau
   local, adresses des clients vues dans les journaux de Synergy, ou l'adresse saisie dans le
   dialogue) puis affiche « Appairé : écran ubuntu-2823a28e = Flo976 (192.168.3.44:47310),
   aller-retour chiffré … ms ». C'est enregistré dans `config.toml` (`[[relays]]`), secret chiffré
   par DPAPI.

Côté portable, le secret est dans `~/.config/sooavoice-relais/relais.json` (droits 0600, dossier
0700). Le service le voit sans redémarrer.

### Terminaux sur le portable (`allow_terminals`)

Par défaut, rien n'est tapé dans un terminal du portable. Pour y dicter (Claude Code…) :

```bash
f=~/.config/sooavoice-relais/relais.json
cp "$f" "$f.bak"
python3 - "$f" <<'PY'
import json, sys
p = sys.argv[1]; c = json.load(open(p)); c["allow_terminals"] = True
json.dump(c, open(p, "w"), indent=2, ensure_ascii=False)
PY
chmod 600 "$f"
systemctl --user restart sooavoice-relais
sooavoice-relais etat | grep Terminaux     # « Terminaux autorisés : true »
```

(Le service lit la configuration au démarrage : redémarrage nécessaire.) Dans un terminal
autorisé : la phrase est tapée (ou collée par **Ctrl+Maj+V** si elle contient un caractère hors
clavier), retours à la ligne remplacés par une espace, **jamais de touche Entrée** dans le texte
dicté ; seule la commande **« Alefa »** envoie Entrée ; « Apetaho » envoie Ctrl+Maj+V ;
« Fafao » efface par Retour arrière dans la ligne en cours.

### Test en 30 s

L'éditeur de texte d'Ubuntu 24.04 est **GNOME Text Editor** (`gnome-text-editor`, « Éditeur de
texte ») ; gedit n'y est plus installé.

1. Portable : `sooavoice-relais etat` → « service à l'écoute » sur 192.168.3.x, session X11, 1
   appairage, ligne « Clavier : groupe XKB actif … ; collés : ô ê œ ✓ ». Ouvrir l'Éditeur de texte
   (`gnome-text-editor &`), lancer `sooavoice-relais essai-frappe` et cliquer dans l'éditeur dans
   les 3 s : attendu « Essai Sooavoice : l'été, ça à côté » (première partie tapée, « à côté ✓ »
   collé, puis « ✓ » effacé par « Fafao »), et le presse-papiers d'avant remis.
2. Curseur Synergy sur le portable, cliquer dans l'éditeur.
3. Écoute Sooavoice active (Ctrl+Alt+Espace), dicter deux phrases avec une pause (dont une avec
   « côté » ou « œuvre »).
4. Attendu : les deux phrases dans l'éditeur, séparées par une espace, accents exacts ; **rien**
   sur Windows. Historique (PC fixe) : « → écran ubuntu-2823a28e : envoyé au relais (tapé) » ou
   « (collé) ».
5. Dire « Fafao » : les 5 derniers mots dictés disparaissent ; « Fafao daholo » : tout ce qui
   a été dicté depuis le dernier clic. Cliquer dans l'éditeur puis « Fafao » : rien n'est
   effacé, bulle « rien à effacer » sur le PC fixe.
6. Copier un mot, dire « Apetaho » : il est collé dans l'éditeur.
7. Cliquer dans GNOME Terminal, dicter : sans `allow_terminals`, rien n'est tapé, notification
   « Phrase copiée dans le presse-papiers (fenêtre active = terminal…) » ; avec
   `allow_terminals: true`, la phrase est tapée **sans** être exécutée (pas d'Entrée).
8. Arrêter le service (`systemctl --user stop sooavoice-relais`), dicter : bulle sur le PC fixe
   « … phrase copiée (relais injoignable : …) », rien de tapé ; `systemctl --user start
   sooavoice-relais` pour le relancer.

### Dépannage

| Symptôme | Que faire |
|---|---|
| Bulle « relais non configuré » alors que l'appairage est fait | L'écran détecté n'est pas celui du relais : voir l'historique (« → écran … ») et `[[relays]] screen` dans `config.toml`. |
| Bulle « relais injoignable » | `sooavoice-relais etat` sur le portable (service arrêté ? autre adresse ?) ; `journalctl --user -u sooavoice-relais -f`. Une nouvelle adresse (DHCP) est retrouvée seule par diffusion et enregistrée. |
| « appairage inconnu du relais » | Le code a été effacé ou saisi sur une autre machine : refaire l'appairage. |
| Rien n'est tapé, notification « terminal » | Voulu. `allow_terminals: true` dans `relais.json` pour l'autoriser. |
| Notification « bureau à distance » | Fenêtre NoMachine au premier plan : cliquer dans une fenêtre du portable, ou `allow_remote_desktop: true`. |
| Le service ne démarre pas (« DISPLAY absent ») | Lancer depuis la session graphique : `systemctl --user import-environment DISPLAY XAUTHORITY && systemctl --user restart sooavoice-relais`. |
| Lettres manquantes ou accents faux | `sooavoice-relais etat` (ligne « Clavier ») : un caractère tapé alors qu'il n'est pas sur le clavier ? Augmenter `type_delay_ms` (défaut et minimum 8) dans `relais.json`, ou `"mode": "clipboard"` (tout collé). |
| Notification « aucune fenêtre n'a le focus » | `_NET_ACTIVE_WINDOW` = 0 : cliquer dans la fenêtre où écrire (la phrase est dans le presse-papiers). |
| Le presse-papiers de Windows change pendant une dictée sur le portable | Normal pour une phrase collée (caractère hors clavier, phrase longue) : Synergy partage le presse-papiers ; l'ancien contenu revient 0,5 s après. |
| « Alefa » sur le portable : « requête inconnue » | Relais antérieur au 02/11/2026 (pas de message `key`) : `git pull`, `bash scripts/install-relais-linux.sh`. |
| « Fafao » sur le portable : « requête inconnue » | Relais d'une version antérieure : le mettre à jour (`git pull`, `bash scripts/install-relais-linux.sh`). |
| Le PC fixe ne trouve pas le relais | Saisir l'adresse du portable (192.168.3.44) dans le dialogue, puis Rechercher. |

**Sécurité** : le relais n'accepte que des messages authentifiés (HMAC-SHA256 avec les clés
dérivées du secret d'appairage) et chiffrés (ChaCha20-Poly1305 : le texte dicté ne circule
jamais en clair) ; chaque connexion a ses clés (nonces aléatoires des deux côtés) et chaque
message un compteur : un message rejoué ou modifié est refusé et la connexion fermée. Le relais
n'écoute (TCP) que sur l'adresse du réseau local (interface de la route par défaut, pas Docker ni
Tailscale), refuse toute connexion qui ne vient pas d'une adresse privée, et ne répond à la
découverte UDP (port 47310, toutes interfaces : nécessaire pour recevoir une diffusion) qu'à une
demande qui prouve la connaissance du secret. Pas de TLS : inutile avec ce schéma sur le réseau
local, mais pas de confidentialité persistante (« forward secrecy ») : qui volerait le secret
d'appairage ET aurait enregistré le trafic pourrait le déchiffrer après coup ; refaire
l'appairage (`sooavoice-relais oublier`) en cas de doute.

## 3. Raccourcis

| Action | Défaut |
|---|---|
| Activer / couper l'écoute (dictée) ; depuis le mode pilote : couper | **Ctrl+Alt+Espace** |
| Entrer dans le mode pilote ; depuis le pilote : revenir à l'état d'avant | **Ctrl+Alt+Maj+O** (`[pilot] hotkey`) |
| Ajouter le texte sélectionné au vocabulaire | **Ctrl+Alt+M** |

Si le raccourci du mode pilote est déjà pris au démarrage,
Sooavoice prend **Ctrl+Alt+Maj+F8** (bulle ; enregistré dans la configuration si c'était le
défaut).

Pour les changer, avec ceux des réunions (§ 7) : grande fenêtre, **Réglages**, **Raccourcis
clavier**, **Modifier…**, puis appuyez sur les touches voulues. Tant que cette saisie est ouverte, aucun
raccourci de Sooavoice ne se déclenche ; Échap l'annule. Un raccourci refusé laisse l'ancien actif.
**Remettre les raccourcis d'origine** rétablit les cinq. Dans `config.toml`, le format est `Ctrl+Alt+Space`, `Ctrl+Shift+F9`, `Win+Alt+D`…
(les noms français « Espace », « Maj », « Entrée » sont acceptés).

Si un raccourci **par défaut** est déjà pris par une autre application (ou produit un caractère
AltGr sur ce clavier), Sooavoice en prend un de repli (Ctrl+Alt+Maj+M pour l'ajout de mot,
Ctrl+Alt+Maj+Espace pour l'écoute), **l'enregistre dans la configuration** et le dit une fois
dans une bulle. Si c'est un raccourci que vous aviez choisi vous-même, votre choix est gardé dans
la configuration et le repli ne vaut que pour la session (bulle à chaque démarrage, jusqu'à ce
que vous en choisissiez un autre). En dernier recours, seule la bascule de l'écoute est
enregistrée. Le menu affiche toujours le raccourci réellement actif.

Sur le PC de Florent, **Ctrl+Alt+M est déjà pris** : l'ajout de mot passe donc sur
**Ctrl+Alt+Maj+M** (enregistré dans `config.toml` au premier lancement de cette version).

Attention au clavier AZERTY : Ctrl+Alt équivaut à AltGr. Un raccourci comme Ctrl+Alt+E volerait
le « € » et Ctrl+Alt+0 le « @ » : le dialogue les refuse et dit pourquoi. Si un raccourci choisi
dans le dialogue est déjà pris par une autre application, l'ancien reste actif et une bulle le
signale.

## 4. Vocabulaire (ajouter, retirer un mot)

Le vocabulaire aide Whisper à écrire correctement les noms propres et termes techniques (il lui
est passé comme contexte).

- **N'importe où** : sélectionnez le mot (dans un mail, un document…) et faites **Ctrl+Alt+M**
  (Ctrl+Alt+Maj+M sur le PC de Florent). Le dialogue du vocabulaire s'ouvre avec la sélection
  déjà saisie : **Entrée** pour l'ajouter, **Échap** pour annuler (une sélection prise par erreur
  n'entre donc pas dans le contexte de Whisper). L'appli copie la sélection par un Ctrl+C simulé
  puis remet votre presse-papiers comme il était, y compris si l'appli source copie en retard.
  Limite : dans un terminal, sans sélection, ce Ctrl+C interromprait le programme en cours.
- **Par le menu de l'icône** : **Ajouter un mot…**, tapez-le, Entrée.
- **Dans la grande fenêtre** : page **Vocabulaire**, onglet **Mots** ; « Mal écrit (facultatif) »
  ajoute en même temps un remplacement (§ 5).
- **Retirer** : la croix du mot dans cette page, ou **Retirer** dans le dialogue.

Un mot = 1 à 5 mots, 60 caractères au plus. Il est pris en compte dès la phrase suivante.

Fichiers (modifiables au Bloc-notes, appli fermée, un terme par ligne, `#` = commentaire, l'ordre
compte) :

- `%APPDATA%\Sooavoice\vocabulaire-prompt.txt` : liste courte, **réellement envoyée** à Whisper
  (en tête : les mots ajoutés en dernier). Whisper n'accepte qu'environ 200 jetons de contexte :
  au-delà, la fin de la liste est coupée.
- `%APPDATA%\Sooavoice\vocabulaire.txt` : liste complète (référence, et casse des noms).

## 5. Remplacements

Quand Whisper écrit toujours la même chose de travers (« soatek » au lieu de « Sooatek »), ajoutez
un remplacement : grande fenêtre, **Vocabulaire**, **Remplacements**, « Mal écrit » = `soatek`,
« Bonne écriture » = `Sooatek`, **Ajouter**. La règle s'applique dès la phrase suivante.

Règles : mots entiers seulement, sans tenir compte de la casse, y compris après une élision
(« l'api platform » → « l'API Platform ») ; la bonne forme est écrite telle quelle, avec une
majuscule si le mot remplacé en avait une (« Bug » en début de phrase → « Bogue ») ; la règle la
plus longue passe en premier. Ne mettez jamais un mot français courant à gauche (il serait
remplacé partout) : Sooavoice vous prévient, comme pour une commande vocale, et demande une seconde
validation (de même dans le dialogue **Remplacements…**, si la grande fenêtre manque).

Fichier : `%APPDATA%\Sooavoice\remplacements.tsv` (`mal transcrit<TAB>bonne forme`).

## 6. Banc de mesure (WER et latence avec votre voix)

Le banc passe par exactement la même chaîne que la dictée (même détection de voix, même modèle,
même vocabulaire). Il vérifie les deux critères : moins de 5 % d'erreurs de mots, moins d'1 s
entre la fin de la phrase et le texte.

### Lire les textes

Dans un PowerShell :

```powershell
& "$env:LOCALAPPDATA\Programs\Sooavoice\sooavoice.exe" bench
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

- Lisez d'une voix naturelle, comme en dictée, **hésitations comprises** : les pauses découpent
  les phrases comme en usage réel, et le banc mesure aussi la ponctuation.
- Lisez les chiffres comme ils viennent (« douze novembre ») : le WER du verdict ne compte pas
  « 12 » contre « douze » comme une erreur.
- `r` recommence la phrase (bafouillage, bruit), `s` la passe, `q` arrête et produit le rapport
  avec ce qui a été lu.
- Avec vos vrais noms de clients : `sooavoice.exe bench --perso` (lit
  `%LOCALAPPDATA%\Sooavoice\banc-perso.txt`, hors du dépôt). Autre fichier : `--textes FICHIER`.

Tout est enregistré dans `%LOCALAPPDATA%\Sooavoice\banc\<date>\` : un WAV par phrase,
`session.json` (les références), `rapport.md` et `rapport.json`. C'est le seul cas où de l'audio
est conservé ; supprimez le dossier quand vous n'en avez plus besoin.

### Lire le rapport

`rapport.md` commence par le verdict :

| Ligne | Ce qu'elle veut dire |
|---|---|
| Erreurs de mots (WER, chiffres rapprochés) | (substitutions + oublis + ajouts) / mots de référence, sur tout le corpus, après normalisation : casse, ponctuation, apostrophes, et nombres rapprochés (« neuf heures » = « 9h », « 3 500 » = « 3500 »). L'intervalle IC 95 % donne la marge d'incertitude. **C'est lui qui sert au verdict < 5 %.** |
| Latence pause → texte prêt (frappe exclue) | mesurée pour chaque segment, de la pause détectée (500 ms de silence) au texte prêt à taper. Médiane, p95 (95 % des phrases font mieux), max. Objectif < 1 s. |

Juste en dessous : le WER normalisé simple (où « 9h » ≠ « neuf heures ») et le **WER avec
ponctuation et casse**, qui compte les points et majuscules parasites (« Je pense que. Nous… »).
Suivent le contexte (modèle, GPU ou CPU, faisceau, prompt, VRAM), les segments jetés par motif
(silence, hallucination, recopie du prompt) et les 10 phrases les plus fautives, référence et
texte obtenu l'une sous l'autre : c'est là qu'on repère les mots à ajouter au vocabulaire ou aux
remplacements.

La latence jusqu'au texte **tapé** (le vrai critère « apparition du texte ») est mesurée par
l'essai de saisie, qui passe par le même code de frappe que la dictée :
`sooavoice.exe essai-saisie <fichier.wav>` (une zone de texte s'ouvre ~15 s puis se ferme ;
`--collage` pour tester le collage). La frappe ajoute quelques millisecondes.

### Comparer des réglages sans relire

Une session enregistrée se rejoue au rythme réel (latence réaliste) avec d'autres réglages :

```powershell
$s = "$env:LOCALAPPDATA\Sooavoice\banc\2026-11-02_09h30"
.\sooavoice.exe bench --replay $s                 # réglages actuels
.\sooavoice.exe bench --replay $s --no-prompt     # sans vocabulaire dans le prompt
.\sooavoice.exe bench --replay $s --beam 1        # décodage glouton (plus rapide)
.\sooavoice.exe bench --replay $s --cpu           # mode CPU de secours
.\sooavoice.exe bench --replay $s --attente 1800  # après 30 min d'inactivité du GPU
.\sooavoice.exe bench --replay $s --model ggml-large-v3-turbo-q8_0.bin
```

Chaque rejeu écrit son rapport dans un sous-dossier `rejeu-<date>-<réglages>`. `--rapide` rejoue
au plus vite (WER seul, latence non significative). Les réglages retenus se reportent ensuite dans
`config.toml` (section `[engine]` : `gpu_beam_size`, `use_prompt`, `gpu_model`).

Sans micro, des sessions de test en voix de synthèse se fabriquent avec
`scripts\make-bench-tts.ps1` (phrases séparées par de vraies pauses, `testdata\banc-tts`) et
`scripts\make-bench-long.ps1` (phrase continue de 25 s et pauses d'hésitation,
`testdata\banc-long`), non versionnés.

## 7. Mode réunion

Le mode réunion transcrit une visio (Meet, Teams, Zoom, WhatsApp…) qui passe par le son de **ce
PC**, en direct puis proprement à la fin, avec qui a dit quoi. Tout reste sur le PC.

- **Votre micro** (celui choisi à la page **Dictée**) = **« Moi »** : attribué sans
  reconnaissance de voix. Le nom affiché se règle dans `config.toml` (`[meeting] self_name`).
- **Le son de l'ordinateur** (capture « loopback » de la **sortie audio par défaut** de Windows)
  = les autres participants, séparés par reconnaissance des voix.
- Prévu pour un **casque** : avec des haut-parleurs, votre micro capterait aussi les autres (pas
  de suppression d'écho).

### Démarrer, mettre en pause, arrêter

| Action | Menu de l'icône | Raccourci par défaut | Fenêtre réunion |
|---|---|---|---|
| Démarrer / arrêter | **Démarrer une réunion** / **Arrêter la réunion** | **Ctrl+Alt+Maj+R** | bouton **Arrêter** |
| Pause / reprise | **Mettre en pause** / **Reprendre la réunion** | **Ctrl+Alt+Maj+P** | **Pause** / **Reprendre** |

- **Au démarrage**, la dictée est suspendue (la phrase en cours est d'abord tapée) ; à l'arrêt,
  elle revient comme elle était. Pendant la réunion, le raccourci de dictée affiche une bulle et ne
  fait rien.
- **Titre** : repris du titre de la fenêtre de visio (Meet dans Chrome ou Edge, Teams, Zoom,
  WhatsApp, Webex… ; au premier plan d'abord, sinon la première fenêtre de visio trouvée), sinon
  « Réunion ». Modifiable pendant la réunion (bouton **Titre…**) et à la fin.
- **Pause** : rien n'est enregistré ni transcrit ; la transcription porte « [pause HH:MM–HH:MM] ».
  Arrêter pendant une pause compte la pause jusqu'à l'arrêt.
- Les raccourcis se changent dans la grande fenêtre (**Réglages**, **Raccourcis clavier**) ou dans
  `config.toml` (`[meeting] hotkey_toggle`, `hotkey_pause` ; vide = aucun). S'ils sont déjà pris, une bulle le dit au
  démarrage et le menu reste utilisable.

### Pendant la réunion : la fenêtre latérale

Elle s'ouvre au bord droit de l'écran, **sans jamais prendre le focus** (vous continuez à taper
dans la visio ou ailleurs) ; on peut la déplacer et la redimensionner (position retenue).

- Chaque phrase s'affiche avec son heure et son intervenant : **Moi**, **Intervenant 1**,
  **Intervenant 2**… (provisoires : regroupement des voix au fil de l'eau), ou le **nom** d'une voix
  mémorisée reconnue. La passe finale refait l'attribution proprement.
- **Interlocuteurs distants : auto / 1 / 2 / 3 / 4 / 5** (sous les boutons) : combien de
  personnes parlent au bout du fil. Le plus fréquent, une visio à deux : cliquez **1**, et tout le
  son de l'ordinateur sera attribué à une seule personne. **auto** (défaut, réglable par
  `remote_speakers`) laisse Sooavoice compter les voix. Modifiable jusqu'à l'arrêt ; c'est la
  valeur au moment de l'arrêt qui compte pour la transcription finale.
- **Au-dessus** : toujours au-dessus des autres fenêtres (activé par défaut, retenu).
- La fermer (×) pendant la réunion la **réduit** seulement : la réunion continue.
- Si la **sortie audio par défaut change** (casque branché, autre appareil choisi dans Windows),
  une bulle et une note dans la fenêtre le signalent ; la capture suit la nouvelle sortie.
- Seul le son de la **sortie par défaut** est capté : si Teams envoie le son vers un autre appareil
  (réglage « Haut-parleur » de Teams différent du périphérique par défaut de Windows), les autres ne
  seront pas entendus. Garder la visio sur la sortie par défaut.

### À l'arrêt : transcription finale et nommage

1. La fenêtre affiche l'avancement (« transcription 12/38… »). Toute la réunion est retranscrite
   avec le même modèle (large-v3-turbo, déjà chargé), les voix des autres sont séparées (sherpa-onnx,
   sur le processeur), puis les deux pistes sont fusionnées. Compter **environ 2 min pour 1 h**
   de réunion (mesuré : 117 s ; plus si la carte graphique est occupée, voir docs/MESURES.md). La dictée, revenue entre-temps, reste prioritaire.
2. La transcription est **aussitôt écrite** (rien n'est perdu si le PC s'arrête ensuite), puis
   l'**écran de nommage** s'ouvre, sans prendre le focus : cliquez dedans quand vous êtes prêt.
3. En haut, le nombre de voix trouvées et les boutons **Ils étaient 1 / 2 / 3 / 4** (et **Auto**
   si un nombre a été imposé) : si le compte est faux, un clic refait le regroupement des voix
   en une seconde (les empreintes de chaque morceau sont gardées en mémoire jusqu'à la
   validation : ni nouvelle analyse ni nouvelle transcription), réécrit la transcription
   provisoire et rouvre l'écran à la même place (le titre saisi est gardé, les noms sont à
   saisir à nouveau).
4. Pour chaque intervenant : sa durée de parole, un extrait de ce qu'il a dit, **▶ Écouter** (court extrait, tant que
   l'audio temporaire existe), un champ **Nom**, et la case **« Cette personne a accepté que sa voix
   soit mémorisée »**. Une voix reconnue est pré-remplie avec son score (« Voix reconnue : Marc ·
   0,91 ») ; une voix non reconnue montre son meilleur score.
5. **Valider** (ou Entrée, Échap, ×, qui valident aussi ce qui est saisi) : les noms remplacent
   « Intervenant N », le titre est appliqué (le dossier est renommé), les empreintes des seules
   cases cochées sont créées ou mises à jour, puis Sooavoice cherche les noms dont il doute (voir
   « Mots à vérifier »). **L'audio temporaire est effacé** à la fin de cette étape, 30 minutes au
   plus tard ; tout de suite s'il n'y a rien à vérifier ou si `verifier_mots = false`.
   **Même nom = même personne** : les intervenants qui reçoivent le même nom (majuscules et
   espaces ignorées : « Marc », « marc ») sont fusionnés en un seul dans les fichiers (un seul
   identifiant, ses tours de parole consécutifs réunis en un paragraphe), avec **une seule
   empreinte** : la moyenne des groupes cochés, pondérée par leur durée de parole, qui met à
   jour l'empreinte existante de cette personne.

Tant que le nommage n'est pas validé, une nouvelle réunion ne peut pas démarrer : **Nommer les
intervenants…**, dans le menu de l'icône, ramène cet écran devant.

### Mots à vérifier (facultatif)

Une fois le compte rendu enregistré, Sooavoice cherche les noms qu'il a peut-être mal écrits : proches
d'un mot de votre vocabulaire, d'un intervenant ou du titre, écrits de plusieurs façons, ou inconnus
et répétés (12 au plus). Après **Valider les noms**, la liste s'ouvre à la place de l'écran des noms.
Si vous l'avez fermé par sa croix ou Échap, une bulle la propose (**Vérifier**).

- Pour chaque mot : la phrase où il a été entendu, **Écouter** (tant que le son est là), puis
  **Corriger**, **C'est juste** ou **Ignorer**. Le mot suivant s'ouvre tout seul.
- **Toujours remplacer**, jamais coché d'avance, ajoute aussi un remplacement (§ 5), valable en dictée.
  Il n'est pas proposé pour un mot français courant ; si un autre remplacement existe déjà pour ce mot,
  Sooavoice le dit et attend une seconde validation.
- **Retenir ces noms pour les prochaines fois** : décoché, le compte rendu est corrigé sans rien
  apprendre. **Un autre nom à retenir** ajoute un nom que la liste n'a pas.
- **Finir plus tard**, ou fermer la fenêtre : la liste attend dans le dossier de la réunion
  (`mots-a-verifier.json`) et le son est effacé. Elle se reprend, sans écoute, par **Vocabulaire**,
  **À vérifier**, par la page **Réunions**, ou en cliquant un mot souligné dans le compte rendu.
- Dernière étape : **Lire le compte rendu** ou **Ouvrir le dossier**.
- Sans WebView2, la liste est gardée de la même façon mais ne peut pas être montrée.

- La correction change le mot partout dans `transcription.md` et `transcription.json` ; si c'est
  aussi un mot français courant, seul le passage montré. Un `.md` que vous avez retouché n'est pas
  refait : seuls les mots y changent.
- Ce qui est retenu va dans votre vocabulaire, et dans `%APPDATA%\Sooavoice\apprentissage.tsv` pour
  ne pas redemander. Retirer le mot (ou le remplacement) du vocabulaire annule cette décision.
- Une nouvelle réunion peut commencer à tout moment : le son de la précédente est alors effacé.

### Empreintes vocales (opt-in par personne)

- Seule une **case cochée** crée ou met à jour une empreinte : la moyenne des empreintes de la
  personne, réunion après réunion. Une voix reconnue mais non cochée sert à nommer, sans mise à jour.
- **Une empreinte par personne** : deux empreintes du même nom (laissées par une version
  précédente) sont fusionnées au démarrage de l'appli (moyenne pondérée par le nombre de
  réunions ; ligne « empreintes vocales en double fusionnées » dans le journal).
- Stockées dans `%LOCALAPPDATA%\Sooavoice\voix\` (un fichier `.empreinte` par personne),
  **chiffrées pour votre compte Windows** (DPAPI) : illisibles depuis un autre compte ou un autre PC.
  Jamais envoyées ailleurs.
- Grande fenêtre, **Réunions**, **Voix mémorisées** : la liste (nom,
  nombre de réunions, date) et **Supprimer**.
- Reconnaissance : similarité cosinus ≥ **0,60** (`voiceprint_threshold`, réglage prudent : en
  dessous, « Intervenant N » ; le score est toujours affiché). Chaque empreinte n'est attribuée
  qu'à un seul intervenant par réunion.
- En comptage automatique, si la même personne mémorisée a été découpée en deux et que les deux
  morceaux lui ressemblent beaucoup (≥ 0,80), Sooavoice les réunit. **Ils étaient N** garde toujours
  le nombre que vous donnez.

### Résumé

Une fois les noms validés, et les mots à vérifier finis ou remis à plus tard, Sooavoice rédige un résumé
en arrière-plan, sur cet ordinateur. Il est en tête du compte rendu, page **Réunions** : l'essentiel en
quelques phrases, les points abordés, les décisions, qui fait quoi (et pour quand, si c'est dit), les
questions ouvertes.

- **Rédigé automatiquement, à relire.** Il peut oublier une décision ou une tâche, et se tromper.
  Chaque phrase porte l'heure de son passage : un clic y mène.
- Ce qui n'est pas dit dans les passages cités (nombre, date, nom, personne) est retiré. Un nom ou une
  échéance douteux restent vides.
- **Rédiger le résumé** : pour une réunion ancienne. **Refaire** : pour recommencer. Si un mot ou un nom
  change dans le compte rendu, le résumé est marqué **À refaire**, dans la page et dans `resume.md`.
- **Copier le résumé** copie le texte. Il est aussi dans le dossier de la réunion.
- La dictée et la correction passent devant : le résumé attend. Pendant une réunion, il s'arrête et
  reprend après. Quitter Sooavoice l'abandonne ; le bouton **Rédiger le résumé** reste.
- Il faut le grand modèle du correcteur (Qwen3.5 4B, 2,7 Go). S'il manque, rien ne se passe, et la page
  dit comment l'obtenir. Le petit (2B) ne suffit pas : il écrit des phrases fausses. Sans carte NVIDIA,
  ou si elle est occupée, le résumé se fait sur le processeur, plus lentement (6 Go de mémoire libre).
- Une réunion de moins de 40 mots n'a pas de résumé.
- Durées et erreurs mesurées : `docs/MESURES.md`.

### Ce qui est écrit

`Documents\Sooavoice\Réunions\AAAA-MM-JJ HHhMM - <titre>\` (**Ouvrir le dossier des
réunions**, page **Réunions**), jamais purgé automatiquement. La page **Réunions** de la grande fenêtre les liste et les
affiche en lecture seule :

- `transcription.md` : en-tête (titre, date, durée, participants), puis un paragraphe par tour de
  parole : « **14:03 Marc :** … », pauses marquées « *[pause 14:20–14:25]* ».
- `resume.md` et `resume.json` (`version` = 1) : le résumé. Les passages de `resume.json` sont des
  rangs dans `segments` de `transcription.json`, à partir de 0. Un `resume.md` que vous avez retouché est
  gardé sous le nom `resume (ancien).md` (puis `resume (ancien 2).md`…) quand le résumé est refait.
- `transcription.json` : structure stable et **versionnée** (`schema_version` = 1), pensée pour un
  envoi ultérieur à app.sooatek.com :

```json
{
  "schema_version": 1,
  "meeting": { "title": "…", "start": "2026-11-02T14:00:00+01:00", "end": "…",
               "duration": 3720.0, "recorded_duration": 3420.0, "language": "fr" },
  "speakers": [ { "id": "moi", "name": "Moi", "is_self": true, "voiceprint_matched": false, "score": null },
                { "id": "s1", "name": "Marc", "is_self": false, "voiceprint_matched": true, "score": 0.91 } ],
  "segments": [ { "start": 183.2, "end": 187.9, "speaker_id": "s1", "text": "…" } ],
  "pauses": [ { "start": 1200.0, "end": 1500.0 } ],
  "generator": { "app": "sooavoice", "version": "0.1.0", "asr_model": "…", "diarization": "…", "final_pass_seconds": 128.4 }
}
```

Temps en secondes depuis le début de la réunion (pauses comprises) ; `duration` = fin − début,
`recorded_duration` = hors pauses ; `score` = meilleure similarité avec une voix mémorisée (null si
non calculée). Changement incompatible = `schema_version` incrémenté ; ajout de champ = non.

**Audio** : les deux pistes sont écrites en temporaire dans
`%LOCALAPPDATA%\Sooavoice\reunion-temp\` (passe finale, écoute des extraits), puis supprimées à la
fin de « Mots à vérifier » (30 minutes au plus après la validation des noms), au démarrage d'une
autre réunion, ou à la fermeture de l'appli.

**Réunion interrompue** (plantage, arrêt du PC, Sooavoice quitté pendant la réunion, compte rendu en
échec) : l'enregistrement est gardé. Au démarrage suivant, une bulle et les pages Accueil et Réunions
proposent **Faire le compte rendu** ou **Supprimer**. Un arrêt brutal perd au plus les 2 dernières
secondes. Sans réponse, l'enregistrement est supprimé au bout de 7 jours ; moins de 5 secondes de son,
rien n'est proposé.

### Chercher dans vos réunions

Page **Réunions**, champ **Chercher dans vos réunions** : tapez (ou dictez) des mots, ou une question
comme « qu'est-ce qu'on a dit sur le devis ? ». Les passages trouvés sont groupés par réunion, avec qui
parle, l'heure, la phrase, et celles d'avant et d'après. Un clic ouvre le compte rendu à cet endroit ;
**Résultats** ramène à la liste.

- Tout se passe sur le PC, sans modèle : Sooavoice ne rédige aucune réponse, il montre ce qui a été dit.
- Accents, majuscules, pluriels et formes proches (facture, facturer) sont acceptés, ainsi qu'une petite
  faute dans un mot long. Les synonymes ne le sont pas : « tarif » ne trouve pas « prix ».
- **Une personne** : « ce que Paul a dit sur le logo », « ce que j'ai dit du budget ». Il faut que la
  personne ait un nom dans les comptes rendus. « Sur Paul » ou « le devis de Paul » cherchent le mot « Paul ».
  « Est-ce que Paul a envoyé le contrat ? » aussi : quelqu'un d'autre a pu le dire. « Les réunions avec Paul »
  montre celles où il parle.
- **Une période** : hier, la semaine dernière, en novembre, le 12 novembre, il y a deux semaines, depuis
  lundi, en 2025… Une échéance (« pour le 15 janvier », « avant le 31 décembre ») ou une date à venir est
  cherchée dans les phrases.
- Le filtre compris est affiché sous le champ ; sa croix le retire.
- Les comptes rendus illisibles, de plus de 30 Mo, ou restés en ligne (OneDrive) sont ignorés, et leur
  nombre est affiché. Seuls les 5 000 plus récents sont lus.

En console : `sooavoice.exe reunions-chercher "question" [--dossier D]` (code de sortie 1 : rien trouvé).

### Réglages (`[meeting]` de `config.toml`)

| Clé | Défaut | Rôle |
|---|---|---|
| `self_name` | `Moi` | nom de la piste micro |
| `hotkey_toggle`, `hotkey_pause` | `Ctrl+Alt+Shift+R`, `Ctrl+Alt+Shift+P` | raccourcis |
| `always_on_top` | true | fenêtre réunion au-dessus |
| `output_dir` | (absent) | dossier des transcriptions (défaut : Documents\Sooavoice\Réunions) |
| `verifier_mots` | true | chercher les mots à vérifier après une réunion ; false : le son est effacé dès la validation des noms |
| `resumer` | true | rédiger le résumé après une réunion, si le grand modèle du correcteur (4B) est installé |
| `remote_speakers` | 0 | interlocuteurs distants au démarrage d'une réunion (0 = auto) ; modifiable dans la fenêtre réunion |
| `cluster_threshold` | 0.6 | 1re étape de sherpa-onnx : distance cosinus maximale entre deux fenêtres d'un même groupe (plus petit = plus de groupes) ; sert surtout à couper aux changements de voix |
| `merge_similarity` | 0.65 | regroupement des voix : similarité moyenne au-dessus de laquelle deux groupes sont la même personne (plus grand = plus d'intervenants) |
| `min_group_seconds` | 20 | une voix de moins de N secondes de parole en tout est rattachée à la voix la plus proche (0 = jamais), sauf si elle est nettement différente des autres et tient au moins 5 % de la parole (6 s au moins) : dans une réunion courte, chacun parle peu |
| `segmentation_step` | 0.25 | pas de la segmentation (plus grand = plus rapide, moins précis) |
| `voiceprint_threshold` | 0.6 | reconnaissance des voix mémorisées |
| `live_threshold` | 0.5 | regroupement provisoire en direct |
| `final_beam_size` | 1 | faisceau de la passe finale : 1 = glouton (même WER mesuré, 117 s au lieu de 137 s pour 1 h) ; 0 = celui de la dictée |
| `diarization_threads` | 4 | threads processeur de la diarisation |
| `segmentation_model`, `embedding_model` | pyannote 3.0, 3D-Speaker CAM++ | modèles (dossier des modèles) |

### Modèles et DLL

`scripts\fetch-models.ps1` télécharge aussi `pyannote-segmentation-3-0.onnx` (6 Mo) et
`3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx` (27 Mo), SHA-256 vérifiés.
`scripts\install.ps1` copie `sherpa-onnx-c-api.dll`, `onnxruntime.dll` et
`onnxruntime_providers_shared.dll` à côté de l'exe : ils **doivent** y être (Windows a un autre
`onnxruntime.dll` dans System32, incompatible). Sans eux, la dictée marche, et la réunion aussi,
mais sans distinguer les autres intervenants (bulle au démarrage de la réunion).

### Rejouer une réunion enregistrée (essais, mesures)

```powershell
sooavoice.exe reunion-fichier micro.wav systeme.wav [--titre T] [--sortie DOSSIER] [--reference reference.json]
              [--empreintes DOSSIER] [--memoriser "s1=Marc,s2=Léa"] [--faisceau 1] [--seuil-diarisation 0.6] [--cpu]
              [--interlocuteurs N] [--seuil-fusion S] [--groupe-min SECONDES]
              [--diarisation-seule] [--balayage "fusion=0.4,0.5;groupe=10,20;n=1,2,3"] [--balayage-sortie F.jsonl]
```

Même chaîne que la passe finale de l'appli ; affiche la durée de chaque étape, les intervenants
(score, extrait) et, avec `--reference`, le WER et la part du temps attribuée au bon intervenant.
`--memoriser` équivaut aux cases cochées (même nom donné à deux intervenants = fusion).
`--diarisation-seule` saute la transcription (mesure de l'attribution en quelques secondes) ;
`--balayage` refait le regroupement avec plusieurs réglages sur les mêmes empreintes et affiche
une ligne par réglage. Réunions synthétiques : `scripts\make-reunion-tts.ps1` (voix propres),
`scripts\make-reunion-degradee.ps1` (voix colorées, codec Opus, bruit : voir docs/MESURES.md).

## 7 bis. Mode pilote : piloter le PC à la voix

Troisième état à côté de « micro coupé » et « dictée » : en **mode pilote** (icône **violette**),
chaque phrase est un **ordre** au lieu d'être tapée. Qui l'exécute :

1. **Sooavoice**, tout de suite : ouvrir une application, un dossier ou un site, ranger les
   fenêtres, changer d'onglet, défiler…
2. **Claude**, pour tout le reste, sans mot-clé : une conversation Claude Code permanente et visible.
3. **Freefall** (modèle local qui regarde l'écran), seulement si vous le nommez, ou si Claude n'a
   pas d'autre moyen. Jamais pour envoyer, payer ou supprimer.

La voix est transcrite sur le PC. Le texte des demandes confiées à Claude part chez Anthropic.

### Parler au pilote : touche maintenue (défaut) ou mains libres

- **Maintenez Ctrl droit, parlez, relâchez.** La phrase entière part au relâchement, pauses
  comprises (90 s au plus). Cela marche dans **tous les états** : en dictée, en mode pilote, et
  micro coupé (le micro s'ouvre le temps de la phrase). L'icône devient violette pendant l'appui.
- Un appui de moins d'un quart de seconde, ou Ctrl droit utilisé pour un raccourci (Ctrl+C), ne fait
  rien.
- Avec ce réglage, le pilote **n'entend rien d'autre** : ni les conversations autour de vous, ni la
  télévision.
- **Mains libres** : grande fenêtre, **Mode pilote**, **Quand écouter**, « Tout le temps ». En mode pilote, tout ce qui
  est dit devient un ordre, découpé aux pauses ; une phrase de moins de trois mots qui n'est pas un
  ordre connu est ignorée. La touche maintenue marche toujours.
- Autre touche : même page, **Touche à maintenir**, ou `[pilot] touche` (`Maj droite`, `Windows droite`, `Menu`, `Pause`, `Arrêt défil`,
  `Inser`, `F13` à `F24` ; vide = aucune, le pilote est alors mains libres).

### Tout le reste : la conversation Claude

« Regarde où en sont mes colis », « réponds à Paul que c'est d'accord », « le deuxième »… partent
dans **une seule conversation** Claude Code, dans sa propre fenêtre Windows Terminal. Elle garde le
contexte d'une demande à l'autre.

- Première demande : la fenêtre s'ouvre. Les suivantes y sont écrites **sans la mettre devant** :
  vous pouvez continuer à travailler. Une demande faite pendant qu'elle travaille attend son tour.
- La réponse s'affiche dans une bulle (début seulement si elle est longue), et l'essentiel est dit à
  voix haute.

| Dites | Effet |
|---|---|
| « Montre Claude » | la conversation au premier plan |
| « Ajanony » (ou « Claude, arrête ») | interrompt ce que Claude fait |
| « Nouvelle conversation » | repart de zéro dans la même fenêtre |
| « Eny » / « Tsia » touche maintenue | répond « Oui » / « Non » à la question de Claude |
| « Freefall, clique sur … » | confie la tâche à Freefall ; s'il ne la finit pas, **Claude la reprend** |

- Claude agit **sans demander de permission** (`--dangerously-skip-permissions`) avec ses outils :
  Chrome, connecteurs, fichiers, et les outils de Sooavoice (voir « Les outils que Sooavoice donne à
  Claude »).
- Sa consigne met la **confiance** en tête : il ne dit « c'est fait » que s'il l'a constaté. Sa
  première phrase dit le résultat et son degré : fait et constaté ; fait, non vérifié (et quoi) ;
  pas pu (et pourquoi).
- Il ne vous demande pas de confirmation, sauf pour une décision qui vous revient (deux contacts du
  même nom, un texte que vous lui avez demandé de préparer). Paiement, suppression définitive,
  envoi à un destinataire incertain : votre accord est exigé (voir « Verrous »). Un mail dont vous
  dictez le contenu, à un destinataire certain, part sans question. Il ne tape jamais de mot de
  passe.
- Fermer la fenêtre termine la conversation ; la demande suivante en ouvre une autre. Quitter
  Sooavoice ne la ferme pas : elle est retrouvée au lancement suivant. Après une mise à jour de
  Sooavoice, **fermez-la** : une conversation garde la consigne de son ouverture (« Nouvelle
  conversation » n'y change rien). Une bulle le rappelle.
- « Claude, dans Sooavoice, … » ouvre toujours un onglet à part dans ce dossier.
- `[pilot] cerveau = "freefall"` revient à l'ancien fonctionnement (tout en local).

### Le pilote vous répond à voix haute

Dès que Claude a un résultat ou une question, il le **dit** dans les haut-parleurs (sortie par
défaut de Windows). La voix est fabriquée sur le PC.

- **Ce qui est dit** : la première ligne de la réponse de Claude, et sa question finale s'il en pose
  une, au plus 300 caractères environ. Le reste est dans la bulle et dans la conversation. Sont
  dits aussi : les confirmations demandées par Freefall, les échecs, les ordres refusés, et
  « Freefall pense avoir fini » (il n'a pas vérifié). Un ordre simple réussi n'est pas annoncé.
- **Lecture longue** : quand un texte doit être entendu en entier (un brouillon avant envoi, la
  réponse de ChatGPT, la description de l'écran), Claude le met dans un bloc `[lire]` … `[/lire]`.
  Le bloc est dit en entier après la première ligne, jusqu'à 4000 caractères (quatre à cinq
  minutes) ; au-delà, la voix s'arrête en fin de phrase et dit « La suite est à l'écran. ». Le
  code, les tableaux, les adresses web et les chemins ne sont pas dits ; quand des lignes de code
  ou de tableau, une adresse web (même sans « https:// ») ou un morceau de code qui ne se prononce
  pas (un montant écrit avec son symbole, une formule) ont été retirés d'un texte lu jusqu'au bout, la voix finit
  par « Une partie du texte ne se lit pas à voix haute : elle est à l'écran. » (vous savez ainsi
  qu'un brouillon n'a pas été entendu en entier). Un bloc de code ouvert et jamais refermé ne
  fait pas taire la suite du texte. Les balises ne sont ni dites ni affichées.
- **Répondre** : maintenez Ctrl droit et parlez. L'appui fait **taire la voix tout de suite**, et ce
  qu'elle avait encore à dire est abandonné. « Ajanony » la fait taire aussi, et tout changement
  d'état d'écoute (raccourci d'écoute, entrée ou sortie du mode pilote) la coupe, sauf pendant une
  question d'accord. Une lecture longue attend que vous ayez fini de parler (hors du mode pilote :
  3 s de silence) ; si vous parlez encore au bout de 60 s, elle est abandonnée et une bulle le dit.
- **Pendant que la voix parle, le micro est sourd** (dictée et mains libres), sinon elle serait prise
  pour vous : attendez la fin, ou maintenez la touche.
- Si vous êtes en train de parler, la voix attend que vous ayez fini ; au bout de 10 s elle renonce,
  la bulle suffit.
- **Jamais** pendant une réunion (elle enregistre les haut-parleurs) ni session verrouillée.
- Grande fenêtre, **Mode pilote** : **Répondre à voix haute**, **Voix** (cinq femmes, cinq hommes, voix
  de Windows ; chaque choix dit une phrase d'exemple) et **Vitesse**.
- Sans le modèle de voix (`scripts\fetch-models.ps1`), c'est la voix française de Windows.

### Entrer et sortir

- **Ctrl+Alt+Maj+O** : entre en mode pilote (depuis coupé ou dictée) ; refait, revient à l'état
  d'avant.
- **Ctrl+Alt+Espace** (ou clic sur le bouton flottant / l'icône) depuis le pilote : coupe le micro.
- Menu de l'icône : **Micro coupé**, **Dictée**, **Mode pilote** (un seul coché).
- Une phrase commencée en mode pilote n'est jamais tapée, même si vous changez d'état pendant
  qu'elle se transcrit ; mais si vous avez **quitté** le mode pilote entre-temps, elle n'exécute
  rien (bulle « Mode pilote quitté : ordre ignoré », historique « → pilote (mode quitté) »).
  Inversement, une phrase de dictée commencée avant reste tapée.
- Mains libres, une parole trop longue, **coupée** automatiquement (environ 18 s), n'exécute rien : l'ordre
  serait tronqué (bulle « Ordre trop long (coupé) »). Redites-le plus brièvement.
- Sortir du mode pilote **arrête la tâche en cours**. Le verrouillage de la session, une erreur
  du micro, un moteur indisponible ou le démarrage d'une réunion coupent aussi le pilote et
  arrêtent sa tâche ; après une réunion, Sooavoice ne revient pas en mode pilote tout seul.
  Tant que la tâche n'est pas finie, son point ambre reste affiché et « Ajanony », « Eny »,
  « Tsia » dits seuls lui sont transmis (jamais tapés), même en dictée.

### Ordres simples (immédiats, sans modèle)

Reconnus seulement si la **phrase entière** est l'ordre (« Défile. » oui ; « Défile jusqu'aux
commentaires » part à Freefall) :

| Dites | Action |
|---|---|
| « Défile », « Descends », « Défile vers le bas » / « Monte », « Remonte » | molette (5 crans) là où est la souris |
| « Page suivante » / « Page précédente » | Page suivante / Page précédente |
| « Onglet suivant » / « Onglet précédent » / « Nouvel onglet » / « Ferme l'onglet » | Ctrl+Tab / Ctrl+Maj+Tab / Ctrl+T / Ctrl+W |
| « Retour » / « Avance » / « Actualise » | Alt+Gauche / Alt+Droite / F5 |
| « Copie » / « Colle » / « Coupe » / « Annule » / « Rétablis » / « Tout sélectionner » | Ctrl+C / V / X / Z / Y / A |
| « Zoom avant » / « Zoom arrière » | Ctrl+Plus / Ctrl+Moins |
| « Fenêtre suivante » / « Affiche le bureau » | Alt+Tab / Win+D |
| « Agrandis la fenêtre » / « Réduis la fenêtre » | Win+Haut / Win+Bas |
| « Entrée », « Valide » / « Échap » | Entrée / Échap |
| « Ouvre … » / « Lance … » | voir ci-dessous |

**« Ouvre X »** (ou « Lance X ») : X est cherché, dans l'ordre :

1. dans les **alias** que vous avez appris (« Retiens : mon CRM, c'est app.exemple.fr », voir
   plus bas) ;
2. dans la **table intégrée** : Bloc-notes, Calculatrice, Explorateur, Téléchargements, Documents,
   Images, Paramètres, Chrome, Edge, Firefox, Word, Excel, PowerPoint, Outlook, Teams, VS Code,
   Terminal, Gestionnaire des tâches, Paint, Corbeille ; sites : Gmail, YouTube, Google, Agenda,
   Drive, Maps, Wikipédia, LinkedIn, Facebook, WhatsApp, Malt, Amazon, Leboncoin… ;
3. dans la **base de connaissance du PC** (ci-dessous) : applications installées, sites que vous
   visitez souvent, dossiers et projets, avec une correspondance tolérante aux transcriptions
   (sans accents, « Malte » ~ « Malt », « Affinity » ~ « Affinity Photo 2 », « Acrobat » ~
   « Adobe Acrobat ») ; avant l'adresse : « Ouvre Paint.net » lance l'application Paint.NET si
   elle est installée ;
4. comme **adresse** dite ou écrite : « Ouvre malt.fr », « Ouvre le site exemple point com » ;
5. sinon, le nom est **inconnu**. Avec `cerveau = "claude"` (le défaut), rien n'est ouvert et la
   phrase part à Claude, qui cherche ce que vous désignez : jamais de recherche Google à la place
   (elle « réussirait » sans rien ouvrir de ce qui est demandé). Avec `cerveau = "freefall"`, un
   nom court (3 mots au plus, sans « et », « pour », « dans »…) est cherché sur Google, dans le
   profil Chrome par défaut (« Default ») si la base connaît Chrome, sinon dans le navigateur par
   défaut. « Cherche … sur Google » lance toujours une recherche.

**Ouverture vérifiée.** Après le lancement, Sooavoice attend la fenêtre (5 s au plus) et la
reconnaît : fenêtre du programme, ou fenêtre du navigateur qui porte le nom du site. Le résultat a
trois degrés : fait et constaté ; lancé mais non constaté (bulle « Ouverture non vérifiée : … »,
par exemple quand une fenêtre est passée devant sans être reconnue, ou quand rien de nouveau
n'est apparu et qu'une fenêtre déjà ouverte, devant ou derrière, porte seulement le nom dans son
titre : un document, un dossier ou un terminal de ce nom n'est pas le programme, et cette fenêtre
n'est pas mise au premier plan. Une application que Sooavoice ne reconnaît que par son titre
(certaines applications du Store) et qui était déjà ouverte sans passer devant donne le même
résultat) ; échec (rien ne s'est ouvert).
Le profil Chrome d'une fenêtre ne se lit pas : une ouverture dans un profil est notée « profil non
vérifiable ». Une application qui met plus de 5 s à démarrer est comptée en échec, et reprise par
Claude. « Tu peux annuler », « peux-tu fermer la fenêtre ? » ne sont jamais pris pour un raccourci :
ces phrases vont à Claude.

La correspondance est volontairement **stricte** : « Ouvre X » ne lance jamais autre chose que X.
Une lettre d'écart n'est tolérée que pour un nom de 6 lettres ou plus (« Affiniti »), ou en fin de
mot pour 5 lettres (« Malte ») : « Ouvre Point » n'ouvre pas Paint.
« Ouvre Star » n'ouvre pas « Star Wars Outlaws », « Ouvre Windows » n'ouvre pas « Outils
Windows » (le nom commence d'autres applications), deux applications aussi proches l'une que
l'autre (« Affinity Photo » / « Affinity Designer » pour « Ouvre Affinity ») : dans le doute,
recherche Google. Ce que vous ouvrez souvent l'emporte ensuite (voir « Apprentissage »).

La **recherche du menu Démarrer** (Win, le nom, Entrée) n'est plus le repli : elle avait lancé
un jeu à la place d'une application. `repli_menu_demarrer = true` la rétablit à la place de
Google ; le nom n'est alors tapé, et Entrée appuyée, que si le menu Démarrer est réellement ouvert
au premier plan (attente de 2 s au plus ; sinon bulle « menu Démarrer non ouvert »).
Une phrase plus riche (« Ouvre Gmail et écris un brouillon à Paul ») part à Freefall.

**« Ouvre X et / puis … »** avec X connu (alias, table, adresse, base : « Ouvre la calculatrice
et calcule 12 fois 7 ») : Sooavoice ouvre X lui-même d'abord (sans passer par le menu Démarrer,
donc sans « Eny » à dire pour Entrée dans la recherche Windows), attend sa fenêtre (5 s au plus),
puis passe la phrase entière à Freefall avec la note « X vient d'être ouvert, ne l'ouvre pas une
deuxième fois ». X inconnu (« Ouvre Steam et… ») : Freefall l'ouvre lui-même par le menu
Démarrer, et Entrée y est demandée à la voix. `quick_commands = false` désactive aussi ceci.

Avec `cerveau = "claude"`, la suite va à Claude au lieu de Freefall, précédée d'une note entre
crochets qui dit ce que Sooavoice a constaté : « a déjà ouvert … : fenêtre constatée. Ne rouvre
pas », « a lancé l'ouverture de … : non vérifié. Regarde l'écran avant de rouvrir », ou « a tenté
d'ouvrir …, sans le constater : motif ». X inconnu : la phrase part telle quelle.

### Base de connaissance du PC

Sooavoice apprend ce que contient **ce** PC pour ouvrir juste du premier coup, sans recherche
Windows à l'aveugle. Tout reste sur le PC.

- **Applications** : raccourcis du menu Démarrer (le vôtre et celui de tous les utilisateurs ;
  désinstalleurs, aides, « Lisez-moi » écartés), applis du Store (comme `Get-StartApps`, lancées
  par `shell:AppsFolder\…` ou leur adresse de protocole, par exemple les jeux Steam), « App
  Paths » du registre.
- **Sites** : historique de Chrome (tous les profils) et d'Edge, lu dans une **copie** (le fichier
  est verrouillé par le navigateur). Seulement les **domaines** visités **au moins 5 fois sur 90
  jours** (`sites_visites_min`, `sites_jours`), avec le titre de leur page d'accueil : jamais
  d'adresse complète, de chemin ni de paramètres. Une **liste noire** (`sites_liste_noire` :
  banques, paiement, impôts, santé, sites pour adultes par défaut) écarte tout domaine qui en
  contient un motif, aussi des fichiers récents. La navigation privée n'est jamais lue.
- **Profils Chrome** : noms lus dans `Local State` (nom du profil, du raccourci, du compte, et le
  domaine du compte : « jean@exemple.com » → « exemple » ; pas gmail, outlook…).
- **Dossiers** : accès rapide de l'Explorateur, récents de Windows, projets
  `%USERPROFILE%\dev\*`. Les fichiers récents qui lancent un programme (`.exe`, `.msi`, scripts
  `.js`, `.vbs`, `.ps1`, `.hta`, raccourcis…) ne sont jamais gardés : « ouvre facture » n'ouvre
  qu'un document.

Mise à jour : scan complet au démarrage de Sooavoice puis toutes les 30 min (`rescan_minutes`),
dans un fil à part (`sv-connaissance`) qui ne ralentit jamais la dictée ; une application
installée devient lançable quelques secondes après (surveillance du menu Démarrer). Limite : une
appli du **Store** (sans raccourci dans le menu Démarrer) n'arrive qu'au scan complet suivant
(30 min au plus) ; `sooavoice.exe connaissance` l'ajoute tout de suite. Un historique de navigateur
illisible (copie faite pendant une écriture, réessayée une fois) : la liste des sites est gardée
telle quelle jusqu'au scan suivant. Les copies de l'historique sont lues en lecture seule puis
supprimées ; une copie laissée par un arrêt brutal du PC est supprimée au démarrage suivant de
Sooavoice (aussi quand `connaissance = false`). La résolution
d'un « ouvre X » lit une copie en mémoire (moins d'une milliseconde). Le scan peut être lancé à la
main : `sooavoice.exe connaissance` (affiche les nombres trouvés).

Fichiers : `%LOCALAPPDATA%\Sooavoice\connaissance\pc.sqlite` (la base) et **`PC.md`** à côté,
réécrit à chaque mise à jour, lisible par vous ou par Claude : applications, sites fréquents avec
leur profil Chrome, profils, dossiers, alias. `connaissance = false` désactive tout (ni scan ni
fichier ; « ouvre X » se limite à la table, aux adresses et à Google).

**Profils Chrome.** Un site de la base s'ouvre dans le profil Chrome où vous le visitez **le plus**
(`chrome.exe --profile-directory="Profile 5" https://…`) ; plus visité dans Edge : navigateur par
défaut. À la voix :

| Dites | Effet |
|---|---|
| « Ouvre Chrome avec le profil Travail » | Chrome dans ce profil (page de démarrage) |
| « Ouvre Supabase avec le profil Travail » | le site dans ce profil (inconnu : recherche Google dans ce profil) |
| « Ouvre Chrome avec le profil Travail et connecte-toi sur Supabase » | Sooavoice ouvre le site dans le profil, puis Freefall se connecte |

Un nom porté par deux profils : le plus utilisé l'emporte. Profil inconnu : bulle « Profil Chrome
« X » inconnu », rien n'est ouvert. Sans base de connaissance (désactivée, ou pas encore chargée
juste après le démarrage) : la phrase part à Freefall comme une tâche ordinaire. Ajoutez vos propres noms de profil par l'apprentissage
(« Retiens : développeur, c'est le profil Travail »).

**« … et connecte-toi ».** Toute tâche qui demande de se connecter (« Ouvre X et connecte-toi »,
« Connecte-toi sur Supabase », même si X est inconnu ou que les ordres simples sont désactivés)
part à Freefall avec la consigne `consigne_connexion` : cliquer
« Se connecter » ou « Continuer avec Google », laisser la saisie automatique de Chrome remplir,
**ne jamais taper de mot de passe**, et s'arrêter (question ou fin) dès qu'un mot de passe ou un
code de validation (2FA) est demandé : à vous de le saisir.

### Apprentissage

| Dites | Effet |
|---|---|
| « Retiens : mon CRM, c'est app.exemple.fr » / « Retiens que mon CRM c'est app.exemple.fr » | alias : « Ouvre mon CRM » ouvre ce site (bulle « Retenu : mon CRM → app.exemple.fr ») |
| « Retiens : la compta, c'est le dossier Factures » | alias vers un dossier de la base |
| « Retiens : musique, c'est Spotify » | alias vers une application de la base |
| « Retiens : développeur, c'est le profil Travail » | nom de profil Chrome |
| « Oublie mon CRM » | supprime l'alias (bulle « Oublié : mon CRM ») |

Articles et possessifs en tête sont ignorés (« mon CRM » = « le CRM » = « CRM »). Y doit être
une adresse, une application, un dossier, un site ou un profil connus : sinon bulle « … introuvable :
rien retenu ». Pour un site, seul le domaine est retenu ; un site de la liste noire n'est jamais
retenu (bulle « Site de la liste noire : rien retenu »). Chaque ouverture **réussie** par un ordre
simple augmente le score de sa cible (départage des noms proches) ; un ordre raté, une
recherche Google (même dans un profil) ou un site de la liste noire n'apprennent rien. Un motif
ajouté à la liste noire efface aussi, au scan suivant, les scores et alias qui le contiennent.

### Ordres complexes : Freefall

« Freefall, … » (ou toute demande avec `cerveau = "freefall"`) est une **tâche** pour Freefall
(`freefall run --live`), qui regarde l'écran et
clique / tape avec le modèle local. Premier geste en 3 s environ, puis 3 à 6 s par étape.

- **Une seule tâche à la fois.** Pendant une tâche (point ambre), Sooavoice **ne tape rien** et
  n'exécute aucun ordre simple : Freefall prendrait ces frappes pour vous et s'interromprait. Une
  phrase dite alors est ignorée (bulle « Tâche en cours : dites « Ajanony » pour l'arrêter ») ;
  une phrase de dictée n'est pas tapée (elle reste dans l'historique).
- Ne touchez ni souris ni clavier pendant la tâche : Freefall attend alors 1,5 s sans action de
  votre part avant de reprendre.
- Fin : bulle « Fait : … », « Pas fini après N tours : … », « Échec : … » ou « Freefall a refusé
  la tâche : … » (par exemple un autre agent agit déjà sur l'écran).
- Avec `cerveau = "claude"`, toute tâche qui ne finit pas en « Fait » (question, échec, geste raté ou non accordé, délai
  dépassé, refus, plantage, modèle pas prêt, Freefall introuvable) passe à la conversation Claude,
  avec votre demande, le motif et les dernières étapes (elles peuvent contenir du texte tapé ou lu à
  l'écran, qui part alors chez Anthropic). Bulle : « Claude prend la suite. » Jamais si vous l'avez
  arrêtée : « Ajanony » ou « arrête », Échap deux fois, sortie du mode pilote, verrouillage.
- Le modèle est vérifié avant chaque tâche (Magnitude sur 127.0.0.1:10100). S'il ne répond pas :
  bulle « Modèle pas prêt », point gris, l'ordre est **ignoré** (redites-le ; avec
  `cerveau = "claude"`, il passe à Claude et l'icône ne change pas) et la tâche planifiée
  `\Sooavoice\Magnitude` est relancée si elle existe. En mode pilote, sans tâche, le modèle est
  revérifié toutes les 20 s : le point gris disparaît de lui-même quand le modèle a fini de
  charger (et revient s'il s'arrête).
- Pendant une tâche, les bulles laissent passer les clics (Freefall clique d'après des captures
  d'écran où elles figurent), et les confirmations accordées d'office n'en affichent plus.
- Freefall tourne dans un « job » Windows : si Sooavoice s'arrête brutalement (plantage,
  Gestionnaire des tâches), Windows arrête aussi Freefall, qui ne continue jamais seul. Après une
  fin forcée de Freefall, Sooavoice relâche Ctrl, Alt, Maj, Windows et les boutons de la souris
  restés enfoncés (au déverrouillage si la session était verrouillée).
- Une phrase commencée dans une session du mode pilote que vous avez quittée ne lance rien, même
  si vous y êtes revenu avant la fin de sa transcription.
- Les fenêtres lancées **en administrateur** ne peuvent pas être pilotées (sécurité de Windows).

### Déléguer à Claude Code ou ChatGPT (mot-clé en tête de phrase)

Le mot-clé sert à choisir ChatGPT, ou un dossier précis pour Claude. Avec `cerveau = "claude"`,
« Claude, … » sans dossier rejoint la conversation permanente (ou le terminal Claude Code au premier
plan), et « demande à ChatGPT … et copie / envoie … » va à Claude, qui peut lire la réponse. Le
reste de cette section décrit les onglets séparés.

| Dites | Effet |
|---|---|
| « Claude, corrige le test qui échoue » / « Demande à Claude de … » / « Dis à Claude … » | Claude Code dans un **nouvel onglet Windows Terminal**, visible, dossier `ClaudePilote` |
| « Claude, dans Sooavoice, lance les tests » / « Claude, dans le dossier Factures, renomme les PDF » | même chose, dans ce dossier (base de connaissance : projets `dev\*`, accès rapide, alias) |
| « ChatGPT, une idée de titre » / « Demande à ChatGPT … » | **ChatGPT Desktop** ouvert ou mis au premier plan, nouvelle conversation (Ctrl+Maj+O), demande écrite, relue, envoyée ; l'envoi est vérifié. Si aucun message n'était reconnu avant le raccourci, rien ne prouve que la conversation est neuve : la bulle dit « ChatGPT : demande envoyée (nouvelle conversation non vérifiée) » |

- **« … et lis-moi la réponse »** (aussi « et lis-la-moi », « et réponds-moi à voix haute », « et
  dis-moi ce qu'il répond ») : la suite est retirée de la demande, Sooavoice envoie le reste à
  ChatGPT, attend la fin de la réponse (2 minutes au plus ; bulle « ChatGPT réfléchit… » après 8 s
  sans début de réponse), dit « ChatGPT répond : » puis **lit la réponse en entier** (4000
  caractères au plus, code non dit). Le pilote reste libre pendant l'attente. « Ajanony » ou une
  nouvelle demande à ChatGPT abandonne l'attente (bulle « réponse précédente non lue »). Si la
  réponse ne peut pas être lue, Claude reprend, en sachant que la demande est déjà partie. Ces
  suites ne sont reconnues qu'après « et », « puis », « ensuite » ou une virgule : « voici ma
  lettre, lis-la » reste une demande entière.
- **Mot-clé en tête seulement**, et pour « Claude, … » / « ChatGPT, … » suivi d'une ponctuation
  (virgule, deux-points, point) : « Claude est en retard » ou « écris à Claude que … » partent à
  Freefall comme avant, « Ouvre Claude » ouvre l'application. Variantes de transcription
  comprises : « Clode », « Claud », « Claude Code », « Chat GPT », « chatte GPT », « Chat G P T »…
  Sans mot-clé, rien ne change.
- **Claude** est lancé directement (`wt.exe -w 0 nt -d <dossier> claude.exe
  --dangerously-skip-permissions "<demande>"`, sans shell), **tout autorisé** : il agit sans
  demander de permission. `claude.exe` est cherché dans `%USERPROFILE%\.local\bin` puis dans le
  PATH. Dans la demande, `;` devient une virgule (Windows Terminal y couperait la commande), `"`
  devient “ ”, `%` devient `％` ; `&`, `|`, `<`, `>` restent tels quels (aucun shell).
- **Dossier par défaut** : `%USERPROFILE%\ClaudePilote`, créé au premier usage avec un `CLAUDE.md`
  (lancé à la voix depuis Sooavoice, tout autorisé, réponses courtes en français, description du PC
  dans `%LOCALAPPDATA%\Sooavoice\connaissance\PC.md` ; l'accord pour un paiement, une
  suppression définitive ou un envoi à un destinataire incertain est demandé à la voix par
  Sooavoice, pas par Claude). Sa première ligne est un marqueur de Sooavoice (version et
  empreinte du texte). Tant que le fichier est resté tel que Sooavoice l'a écrit (marqueur et
  texte intacts, ou copie exacte d'un ancien texte généré sans marqueur), une mise à jour le
  remplace au prochain lancement de la conversation du pilote, ou d'un « Claude, … » dans ce
  dossier. Dès que vous le modifiez, il est à
  vous et n'est plus jamais réécrit ; supprimez-le pour recevoir le nouveau. Dossier nommé mais inconnu (ou absent du disque) : dossier par défaut,
  signalé dans la bulle, la demande entière est passée à Claude.
- **Dossiers acceptés** (Claude y travaille « tout autorisé ») : projets `%USERPROFILE%\dev\*`,
  accès rapide de l'Explorateur, et dossiers appris par alias (« Retiens : compta, c'est le
  dossier Factures ») ; jamais un dossier seulement **récent** (Téléchargements, archive
  décompressée). Le nom doit être exact, sauf s'il est annoncé par « dossier », « projet »… :
  « Claude, dans le code ajoute des logs » ne part pas dans le projet « codex ».
- **Suite d'une conversation** : si la fenêtre au premier plan est déjà un terminal où tourne Claude
  Code (titre posé par Claude Code, « ✳ … » ou « Claude Code », et un `claude.exe` lancé **dans
  cette fenêtre**), ou l'application ChatGPT, la demande y est **tapée puis envoyée** (Entrée) au lieu d'ouvrir une
  nouvelle conversation. Avec un dossier nommé, toujours un nouvel onglet. La fenêtre est
  revérifiée juste avant la frappe : si elle a changé, rien n'est tapé. Ce cas voulu ne change rien
  aux protections des terminaux ailleurs (la dictée n'y tape toujours rien sans `allow_terminals`,
  Freefall y demande toujours confirmation, « ferme la fenêtre » y reste refusé).
- Bulles : « Claude : demande envoyée (dossier X) », « Claude : demande envoyée (conversation en
  cours) », « ChatGPT : demande envoyée » ; en cas d'échec « … : demande non envoyée (motif) ».
  Pour Claude, « envoyée » veut dire onglet lancé, ou demande tapée dans la fenêtre revérifiée :
  rien ne relit que Claude Code a démarré ni qu'il a reçu la demande.
  Historique : « → Claude », « → ChatGPT ». Le journal ne contient jamais le texte de la demande,
  ni le nom d'un dossier dit à la voix.
- **Pendant une tâche Freefall**, une demande déléguée **arrête d'abord la tâche** (comme
  « Ajanony »), puis part dès qu'elle est finie.
- Limites : Windows ne dit pas quel onglet de Windows Terminal est au premier plan. La suite
  n'est donc tapée que si **chaque** onglet de cette fenêtre porte un `claude.exe` (un onglet
  PowerShell resté avec le titre de Claude Code après sa fermeture suffit à ouvrir un nouvel
  onglet à la place). Une console ouverte hors de Windows Terminal puis confiée à lui (terminal
  par défaut de Windows : raccourci PowerShell, `claude` lancé depuis l'Explorateur) n'est pas
  reliée à sa fenêtre : nouvel onglet. ChatGPT Desktop est l'application du paquet OpenAI du
  Store trouvée dans la base, sinon son identifiant (`OpenAI.Codex_2p2nqsd0c76g0!App`) ; une
  application web « ChatGPT » de Chrome ou d'Edge n'est jamais prise pour elle.

### Quand un ordre échoue

Avec `cerveau = "claude"`, un ordre direct en échec (ouverture, rangement, demande à ChatGPT) n'est
plus abandonné : la voix dit « Ça n'a pas marché. Claude regarde et reprend. », et Claude reçoit
votre phrase et le motif. Il regarde l'écran, trouve ce qui bloque (fenêtre d'accueil, mauvaise
page…), adapte et vérifie. Après trois essais différents, il s'arrête et vous pose une question.

- « ChatGPT : demande envoyée » n'est affiché que si l'envoi est prouvé : zone de saisie vidée, et
  demande visible dans la conversation ou réponse commencée. Zone vidée sans cette seconde preuve :
  « envoi non vérifié », et Claude a pour règle de ne pas renvoyer la demande à l'aveugle. Un
  brouillon déjà présent n'est jamais écrasé, et rien n'est écrit si la conversation est illisible :
  ce sont des échecs, repris par Claude.
- Pas de reprise : session verrouillée, « annule le rangement » sans rien à annuler, tâche que vous
  avez arrêtée.

### Verrous : paiement, suppression définitive, envoi incertain

Claude agit seul, sauf pour trois gestes, qui exigent votre accord :

- un **paiement** (achat, commande, abonnement, don) ;
- une **suppression définitive** (fichier hors du dossier temporaire, corbeille vidée, compte,
  données d'une base) ;
- un **envoi** à un destinataire pas encore confirmé, ou depuis une messagerie web.

Les onglets ouverts par « Claude, … » (voir « Déléguer à Claude Code ou ChatGPT ») sont lancés avec
les mêmes réglages : le verrou les surveille aussi.

Principe : chaque appel d'outil de la conversation Claude passe devant Sooavoice avant d'être
exécuté. Sooavoice le laisse passer, le **refuse** (Claude
reçoit un motif qui commence par « Verrou Sooavoice : » et doit s'y prendre autrement, ou renoncer),
ou vous **demande l'accord** à voix haute. Tout le reste
est libre : aucune confirmation n'est ajoutée ailleurs.

**Donner l'accord.** La voix se tait, puis pose la question (« Envoyer le devis à … ? Maintenez la
touche du pilote, puis dites oui ou non. »). La question reste affichée dans une bulle jusqu'à la
réponse.

- **Maintenez la touche du pilote et dites « oui »** (aussi « d'accord », « OK », « je confirme »,
  « Eny »), seul. En mode pilote mains libres, la question finit par « Dites oui ou non. » et la
  touche n'est pas nécessaire.
- Le oui ne compte que s'il vient de votre micro et si vous avez **commencé à parler après le
  début de la question**. Un oui dit avant, coupé, ou injecté par `pilote-essai` est ignoré.
- « Non » (aussi « annule », « stop », « Tsia », « Ajanony ») refuse, d'où qu'il vienne. Toute autre phrase refuse aussi : rien n'est
  fait, et la phrase suit son chemin normal.
- **Sans réponse** dans le délai (30 s par défaut après la fin de la question, 60 s au plus) :
  refus, la voix dit « Pas de réponse : je n'ai rien fait. ».
- Un destinataire accepté une fois est retenu (par une empreinte, jamais son adresse en clair) :
  les envois suivants à cette adresse ne redemandent pas.

**Quand la question ne peut pas être dite, c'est non.** En **réunion**, session **verrouillée**,
« Réponses à voix haute » décoché, ou hors du mode pilote sans touche configurée : l'accord est
refusé tout de suite, avec une bulle (« la question ne peut pas être dite maintenant. Refusé, rien
n'a été fait. »). De même si la voix ne se tait pas en 5 s ou si la question n'a pas commencé en
15 s. Pendant une tâche Freefall ou un autre accord : refus aussi. Claude doit alors vous dire que
le geste n'a pas été fait, sans le tenter autrement ni relancer le même appel de lui-même :
redemandez-le si vous le voulez toujours.

Limites à connaître : le verrou lit le nom de l'outil et ce qu'on lui passe, pas son effet. Il lit
aussi le script qu'une commande lance (écrit dans un appel précédent) et refuse les frappes ou
clics simulés quand un navigateur ou une messagerie est devant. Mais son analyse reste une liste de
formes connues : une forme inhabituelle, un programme compilé ou Freefall (`pilote-ordre
--freefall`, qui a ses propres confirmations) lui échappent. La consigne de Claude lui interdit
ces moyens pour les trois gestes ; ce n'est alors qu'une consigne, pas un mécanisme. `pilote-ui`
a son propre verrou sur le nom du bouton et ce qui l'entoure : il demande l'accord à voix haute
avant de cliquer, et rend le code 3 sans rien faire si l'accord n'est pas donné. `pilote-souris`
applique le même verrou à l'élément **réellement sous le curseur**, relu juste avant le geste
(voir « La souris de Claude »).

### Les outils que Sooavoice donne à Claude

Des sous-commandes courtes, sans l'application, que Claude lance lui-même. Elles disent sur leur
sortie ce qui a été **constaté**. Vous pouvez les lancer à la main pour voir ce que Claude voit.

| Commande | Rôle |
|---|---|
| `pilote-ordre "<ordre>"` | ouverture, rangement, onglet, demande à ChatGPT, exécutés comme à la voix. Lignes « vérifié : oui » ou « non », puis « détail : … » ou « échec : … » |
| `pilote-ordre "ChatGPT, <demande>" --lire` | envoie, attend la réponse et l'imprime entre « --- réponse de ChatGPT » et « --- fin » (rien n'est dit à voix haute) |
| `pilote-ordre --freefall "<étape>"` | une étape par Freefall, dernier recours ; refusé pour envoyer, payer ou supprimer |
| `pilote-ecran [--sans-image] [--fenetre <fenêtre>] [--ecran <n>]` | fenêtre au premier plan, fenêtres ouvertes, écrans, session verrouillée ou non, en texte ; puis une capture PNG dans `%TEMP%\sooavoice-pilote-ecran` (supprimée après 10 minutes) |
| `pilote-ui lire <fenêtre>` | éléments de la fenêtre par UI Automation (rôle, nom, valeur, repère #n) ; pour Chrome et Edge, la page de l'onglet actif si le navigateur l'expose |
| `pilote-ui cliquer <fenêtre> "<nom>"` | actionne un élément sans souris ni clavier simulés, sans prendre le premier plan, puis dit ce qui a changé ; un candidat unique est exigé, dans une fenêtre désignée sans égalité |
| `pilote-ui ecrire <fenêtre> "<champ>" "<texte>"` | remplace le contenu d'un champ et le relit ; jamais un champ mot de passe |
| `pilote-ui pointer <fenêtre> "<champ>"` | vrai clic au centre d'un champ de saisie, pour y placer le curseur (remplissage automatique du navigateur) ; prend le premier plan ; rien n'est cliqué si autre chose que ce champ se trouve à son emplacement ; jamais un champ mot de passe |
| `pilote-ui attendre <fenêtre> "<texte>" [--delai <s>]` | attend qu'un élément de ce nom apparaisse (15 s par défaut, 600 s au plus) |
| `pilote-ecran --reperes --fenetre <fenêtre>` | capture d'une fenêtre où chaque élément lisible porte un numéro de capture `[k]` (liste aussi en texte), avec une règle graduée tous les 100 px ; pour `pilote-souris` |
| `pilote-souris <geste> <fenêtre> "<nom>" [--role <rôle>]` | **vrai geste de souris** (`clic`, `double`, `droit`, `survol`) sur un élément nommé ; la fenêtre passe au premier plan, le curseur revient ; voir « La souris de Claude » |
| `pilote-souris <geste> <fenêtre> --capture <image> --numero <k>` ou `--point <x>,<y>` | même geste sur un numéro ou un point d'une capture `--reperes` (60 s, un seul geste) |
| `pilote-souris defiler <fenêtre> ["<zone>"] --crans <n>` | fait défiler une zone (de -15 à 15 crans, négatif vers le haut), par l'accessibilité d'abord, sinon à la molette |
| `pilote-fichier chercher <mots> [--type pdf,docx] [--dans <dossier>]` | cherche par le nom dans vos dossiers (Documents, Bureau, Téléchargements…, `dev`, dossiers synchronisés), en lecture seule ; dit si un candidat est net |
| `pilote-fichier ouvrir "<chemin>"` | ouvre avec l'application par défaut et constate la fenêtre ; refuse programmes, scripts et raccourcis |

- `<fenêtre>` : « active », un programme (chrome, terminal, excel…) ou des mots du titre. Les
  fenêtres de Sooavoice ne se pilotent pas. Plusieurs fenêtres à égalité (deux fenêtres du même
  programme) : `lire` et `attendre` prennent la plus haute et le disent ; `cliquer` et `ecrire`
  ne font rien (code 2, fenêtres listées), il faut préciser par des mots du titre ou « active ».
- `pilote-ui cliquer` lit la fenêtre deux fois avant le geste, à 1,5 s d'écart, pour savoir ce
  qui y change tout seul, puis jusqu'à deux fois après. Valent « constaté » : l'état de
  l'élément (coché, sélectionné, désactivé, valeur), sa disparition, la fermeture de la fenêtre,
  son titre s'il était stable, une fenêtre du même programme ouverte ou fermée. Le contenu de la
  fenêtre qui change, seul, ne prouve pas le geste (un message entrant fait de même) : « effet
  non constaté », code 1.
- `pilote-fichier ouvrir` ne tient pas un terminal pour la preuve de l'ouverture (le titre de
  celui où tourne Claude reprend souvent le nom du fichier demandé).
- Codes de `pilote-ecran`, `pilote-ui`, `pilote-souris` et `pilote-fichier` : **0** le geste a agi, constat à
  l'appui (pour un clic : ce qui a changé, pas la preuve que le but est atteint) ; **1** échec
  ou effet non constaté ; **2** ambigu ou introuvable (candidats listés, rien n'est fait) ; **3**
  refusé, rien n'est fait : accord vocal non donné ou impossible à demander pour un geste
  verrouillé, ou mot de passe (`pilote-ui`, `pilote-souris`), élément sans nom dans un contexte
  sensible sans votre oui, double clic verrouillé, clic droit qui collerait (`pilote-souris`),
  fenêtre de Sooavoice, programme, script, raccourci ou fichier sans extension (`pilote-fichier ouvrir`).
- Codes de `pilote-ordre` : **0** l'ordre est parti, et la ligne « vérifié » dit si l'effet est
  constaté ; **1** échec (ou tâche Freefall non finie, ou réponse de ChatGPT non lue, par exemple
  « conversation trop longue pour être lue en entier » quand la fenêtre dépasse ce que Sooavoice
  lit : un début de réponse n'est jamais rendu comme la réponse) ; **2** rien
  n'a été fait : ordre non reconnu, ou « nom inconnu » pour « ouvre <nom> » (jamais de recherche
  Google à la place).
- Ces outils n'écrivent rien au journal de ce qu'ils lisent : titres et noms ne vont que sur leur
  sortie. `pilote-ordre` y note son début et sa fin (nombres et durées).
- Jamais essayés sur un vrai bureau à ce jour : `pilote-ecran`, `pilote-ui` et `pilote-fichier
  ouvrir` ne sont couverts que par des tests de leur logique. En particulier, rien ne prouve encore
  que Chrome expose le contenu de ses pages à `pilote-ui`. (Depuis, `pilote-souris --sans-action` a lu
  une page de Chrome en vue brute ; voir « La souris de Claude ».)

### La souris de Claude (`pilote-souris`)

Quand un élément n'a pas de nom, ne réagit qu'à la souris (double clic, clic droit, menu au
survol, zone à faire défiler) ou ne se laisse pas actionner par `pilote-ui cliquer`, Claude se
sert d'une vraie souris : `pilote-souris`. Elle remplace Freefall pour ces cas : plus rapide, et
Sooavoice lit ce qu'elle va toucher. Le défilement à la voix (« défile », « descends ») ne change pas.

**Ce que vous voyez.** Pour un clic, un double clic, un clic droit ou un survol, la fenêtre visée
**passe au premier plan** (même si vous travailliez dans une autre) et le curseur va sur
l'élément, puis **revient où il était** une fois le résultat constaté. Après un survol, il reste
sur l'élément pour que le menu reste ouvert. Le défilement se fait le plus souvent sans souris
ni premier plan (par l'accessibilité) ; sinon à la molette au point, la fenêtre pouvant passer
devant. Claude préfère donc `pilote-ui cliquer`, qui ne déplace rien, quand il suffit.

**Vous gardez la main.** Avant de bouger la souris, Sooavoice attend **1 s sans saisie de votre
part** (clavier ou souris) et renonce au bout de **3 s** : rien n'est fait (« l'utilisateur se
sert de la souris »), Claude relancera plus tard. Rien non plus si un bouton de la souris ou Ctrl,
Alt, Maj, Windows est enfoncé, si la session est verrouillée, si la souris est sur un autre PC
(Synergy), si une tâche Freefall tourne, ou si une autre commande `pilote-souris` est en cours
(une à la fois : mutex `Local\sooavoice-souris`).

**Comment Claude vise.** Trois façons, une par appel :

| Visée | Commande | Pour |
|---|---|---|
| par le nom | `pilote-souris clic chrome "Exporter" [--role Bouton]` | un élément nommé ; plusieurs candidats : code 2 et leur liste |
| par un numéro de capture | `pilote-ecran --reperes --fenetre chrome`, puis `pilote-souris clic chrome --capture <image> --numero 12` | une icône sans nom ; chaque élément lisible porte un numéro `[k]` sur l'image |
| par un point | même capture, puis `--capture <image> --point 812,344` | un dessin, une image, un canevas immobile ; pixels de l'image, règle tous les 100 px |

Une capture `--reperes` ne vaut que **60 s**, tant que la fenêtre n'a pas bougé, et pour **un
seul geste** dans cette fenêtre (un geste ou un défilement la rend caduque) ; pour un point, la zone
autour doit être restée identique à l'image. Sinon : rien n'est fait, Claude refait la capture. Les
numéros sont dessinés dans l'image, pas à l'écran : vous ne voyez rien. À côté de chaque image,
une fiche `ecran-<horodatage>.json` sert à Sooavoice seul ; le verrou interdit à Claude de la lire
ou de l'écrire, et Sooavoice refuse une fiche dont l'empreinte n'est pas celle qu'il a gardée.

**Ce qui est jugé.** Juste avant le geste, Sooavoice lit l'élément **réellement sous le point**
(deux lectures concordantes à 400 ms, puis une dernière juste avant d'appuyer), jamais le nom donné
par Claude, et le juge par le même verrou que `pilote-ui cliquer` :

- **envoi, paiement, suppression définitive** (aussi le texte « 12,90 € » d'un lien « Payer ») :
  question à voix haute, comme pour les autres verrous (« Je dois cliquer sur « Envoyer » … Je le
  fais ? ») ;
- **élément sans nom** dans un navigateur, une messagerie, une application du Store, un programme
  inconnu, une application de `toujours_demander_apps` ou une fenêtre de `titres_messagerie`, ou
  dans un dialogue de paiement ou de suppression définitive (quel que soit le programme) : Sooavoice
  vous **demande un oui**, par une question qu'il construit lui-même à partir de ce qu'il lit, jamais
  d'une description venue de Claude : « Je dois cliquer sur un élément sans nom dans chrome, près
  de « Rechercher ». D'accord ? » (le programme, puis le texte lisible le plus proche du point, à
  200 px au plus, 60 caractères), ou « … dans chrome, aucun texte lisible autour. D'accord ? ».
  Dans une page web, ce texte voisin est celui de la page : la question dit où est l'élément, pas
  ce qu'il fait. À vous de juger ;
- un élément sans nom dans un programme connu et non sensible (Paint, un logiciel métier) : le clic
  part sans question ;
- `droit`, `survol` et `defiler` ne valident rien : jamais de question ; c'est le clic suivant,
  dans le menu ouvert, qui est jugé.

Après un oui, la fenêtre, le point et l'élément sont relus : s'ils ont bougé pendant la question,
rien n'est fait. **Non, pas de réponse, ou question impossible** : code 3, rien n'est fait, et la
consigne interdit à Claude d'essayer autrement (ni Freefall, ni clic par référence dans Chrome, ni
script) ; il doit vous dire que le geste n'a pas été fait.

**Toujours refusés** (code 3, sans question) : un champ mot de passe ; une fenêtre de Sooavoice ;
un double clic sur un élément verrouillé ou sans nom en contexte sensible (« fais un clic simple » :
un seul oui ne couvre pas deux clics) ; un double clic, ou « Ouvrir » / « Exécuter en tant
qu'administrateur », dans l'Explorateur ou sur le bureau (Claude passe par `pilote-fichier
ouvrir`) ; un clic droit dans un terminal, ou dans un éditeur (VS Code, Cursor, JetBrains) ou sur
un élément nommé « Terminal… » quand le presse-papiers contient plusieurs lignes (le collage y
exécuterait des commandes).

**Défilement.** `pilote-souris defiler chrome --crans 3` fait défiler la page (sans zone : le
document du navigateur, ou la zone au centre de la fenêtre). La molette n'est jamais envoyée sur
une liste déroulante, un champ numérique ou un curseur de réglage, dont elle changerait la valeur
(code 1). La sortie dit `défilement : 40 % → 65 %`, `fin atteinte : oui/non` et les éléments
entrés dans la vue.

**La sortie.** Chaque appel imprime la fenêtre, la cible, puis une ligne fixe `geste : fait` ou
`geste : non fait (<raison>)` (ou `fait (en partie)`), ce qui a été lu sous le point, ce qui a été
**constaté** (élément changé ou disparu, fenêtre du programme apparue, focus, entrées du menu
ouvert par un clic droit, pixels changés pour un point sans élément nommé) ou « effet non
constaté », et une dernière ligne `durées : lecture …, premier plan …, geste …, constat …,
total … ms` (que des nombres). « non fait » se corrige et se relance sans risque ; « fait » sans
constat se relit avant de recommencer. Codes : 0 fait et constaté, 1 non fait ou effet non
constaté, 2 ambigu, introuvable, hors de la vue ou capture sans fiche, 3 refusé.

**Essayer à la main, sans rien bouger** : `--sans-action` décrit la fenêtre, la cible, l'élément
sous le point et le verdict (« le geste serait fait sans question », « demanderait l'accord : … »,
ou le refus), sans premier plan, sans geste, sans question :

```powershell
sooavoice.exe pilote-souris clic active "Retour" --sans-action | Write-Output; $LASTEXITCODE
sooavoice.exe pilote-souris defiler active --crans 3 --sans-action | Write-Output; $LASTEXITCODE
```

Le `| Write-Output` est nécessaire : `sooavoice.exe` est une application fenêtrée, et sans tube
PowerShell n'attend pas sa fin (la sortie arrive après l'invite et `$LASTEXITCODE` est faux).
Code 0 quand le geste serait permis (y compris après un oui), 3 quand il serait refusé ; 1 ou 2
quand il ne pourrait pas être fait, pour les mêmes motifs que sans l'option (fenêtre introuvable
ou ambiguë, capture périmée, Freefall en cours…), et 1 pour `defiler` quand la molette, seul
moyen, tomberait sur une valeur (liste déroulante, champ numérique, curseur de réglage).

**Hors de cette version** : glisser-déposer ; jeux, vidéos, cartes et toute zone animée (la zone
change entre la capture et le geste : refus à chaque fois) ; clic du milieu, défilement horizontal,
Ctrl+clic, Maj+clic, appui long ; viser sur une capture de tout l'écran ; les ordres vocaux directs
(« clique sur … »), prévus ensuite.

**Pas encore essayé avec un vrai geste.** À ce jour, seules la logique (tests) et des lectures à
blanc (`--sans-action`, dans Chrome) ont tourné ; aucun clic réel, aucune question d'accord réelle,
aucune capture `--reperes` sur le bureau. Les durées lues à blanc sont dans `docs/MESURES.md`.

### Ranger les fenêtres et aller sur un onglet

Ordres rapides (sans modèle, en moins de 300 ms pour une mosaïque), reconnus sur la **phrase
entière** comme les ordres simples, après le mot-clé de délégation et avant Freefall
(`quick_commands = false` les désactive aussi) :

| Dites | Effet |
|---|---|
| « Range l'écran », « Organise les fenêtres », « Mosaïque » | **principale + pile** : la fenêtre active à gauche (60 % de la largeur, toute la hauteur), les 3 fenêtres les plus récentes empilées à droite, les autres réduites. 1 fenêtre : agrandie ; 2 : 60/40 |
| « Mets Word et Excel côte à côte », « Chrome, Word et Excel en colonnes » | seules ces fenêtres sont placées, en colonnes égales dans l'ordre dit (4 au plus) ; les autres sont réduites |
| « Mets Word à gauche et Excel à droite » | deux colonnes égales, du côté dit (le verbe « mets », « place » ou « dispose » est exigé : « Clique à gauche et … à droite » part à Freefall) |
| « Va sur l'onglet Gmail », « Passe à l'onglet facture Orange » | l'onglet est trouvé dans toutes les fenêtres de Chrome et d'Edge, sélectionné, et sa fenêtre mise au premier plan (restaurée si réduite) |
| « Annule le rangement », « Remets comme avant » | position, taille et état (agrandie, réduite, normale) de chaque fenêtre touchée par le **dernier** rangement (un seul niveau), puis la fenêtre active d'alors au premier plan |

- **Écran** : celui de la fenêtre active ; la mosaïque ne touche que les fenêtres de cet écran
  (les autres écrans restent tels quels). Une disposition nommée amène les fenêtres nommées sur
  cet écran, même réduites.
- **Fenêtres prises en compte** (« utiles ») : visibles, sur le bureau virtuel courant, de
  premier niveau, avec un titre, d'au moins 200×150 ; jamais la barre des tâches, le bureau, le
  menu Démarrer et la recherche, ni les fenêtres de Sooavoice. La mosaïque laisse les fenêtres déjà
  réduites ; une disposition nommée les restaure. Une fenêtre qui ne répond plus n'est pas touchée.
- **Désigner une fenêtre** : par son programme (« Chrome », « Word », « bloc-notes »), son titre
  (« Rapport annuel »), un nom de la base de connaissance (nom d'application, site, alias), ou un
  **onglet** de Chrome / Edge (« Gmail », « l'onglet YouTube »), sans accents ni casse, avec la
  même tolérance aux transcriptions que « Ouvre X ». Deux fenêtres du même programme : la plus
  récente. Un nom introuvable : bulle « X introuvable : rien n'est placé », **aucune** fenêtre ne
  bouge.
- **Un onglet dans une disposition** (« Mets Gmail et Word côte à côte » alors que Gmail est un
  onglet parmi d'autres) : l'onglet est d'abord **détaché dans sa propre fenêtre** par le menu de
  l'onglet de Chrome (« Déplacer l'onglet vers une nouvelle fenêtre », ou « … vers une autre
  fenêtre » → « Nouvelle fenêtre »), puis placé. L'onglet n'est **jamais fermé puis rouvert** :
  formulaire, connexion, vidéo restent tels quels. Un onglet seul dans sa fenêtre : la fenêtre est
  placée telle quelle. « Annule le rangement » remet les fenêtres en place mais ne rattache pas
  l'onglet détaché (glissez-le dans l'autre fenêtre).
- **Onglets illisibles** (UI Automation indisponible) : « Va sur l'onglet X » passe par la
  recherche d'onglets de Chrome (Ctrl+Maj+A, le nom, Entrée), seulement si Chrome est resté au
  premier plan à chaque étape ; dans une disposition, le titre de la fenêtre (onglet actif) sert,
  et la fenêtre entière est placée.
- **Fenêtres administrateur** : si Sooavoice n'est pas lui-même lancé en administrateur, Windows
  refuse de les déplacer ; elles sont laissées telles quelles et la bulle le dit (« 1 fenêtre
  administrateur ignorée »).
- Placement **au pixel près** : les bordures invisibles de Windows 10/11 sont compensées (pas de
  marge entre les fenêtres) ; tout est calculé en pixels physiques, quelle que soit la mise à
  l'échelle de l'écran. Une fenêtre agrandie est restaurée avant d'être placée ; la fenêtre
  principale (ou la première nommée) est activée à la fin, les autres ne prennent pas le focus.
  Une application qui impose une taille minimale peut déborder un peu de sa case.
- Aucune frappe n'est envoyée, sauf dans le repli Ctrl+Maj+A de Chrome (et Échap pour refermer
  le menu d'un onglet s'il n'a pas l'élément attendu, seulement si le navigateur est au premier
  plan). Pendant une tâche Freefall, ces ordres sont ignorés comme les autres. Pas de rangement
  automatique à l'ouverture d'une fenêtre, pas de bureaux virtuels, pas d'onglets Firefox.
- **Rangement vérifié** : après le placement, la position de chaque fenêtre est relue (à 8 pixels
  près). La bulle « Disposition : … » ou « Écran rangé : … » n'est donnée que si tout est en place ;
  sinon le motif dit ce qui manque (fenêtre réduite, restée à sa place, sur un autre écran,
  recouverte…) et, avec `cerveau = "claude"`, Claude reprend. Une fenêtre qui garde sa taille
  minimale, plus grande que sa case, est signalée sans être un échec. « Va sur l'onglet X » dit
  « Onglet affiché » si la sélection est relue, « sélection non vérifiée » sinon. « Annule le
  rangement » relit aussi : « annulation incomplète : 2 fenêtres sur 3 remises comme avant ».
  L'annulation remet les fenêtres à leur place, sans rattacher un onglet que le rangement avait
  détaché ni refermer un programme qu'il avait lancé : la bulle le dit (« … ; 1 onglet détaché
  par le rangement n'est pas rattaché »).
- « Le terminal » : entre deux fenêtres de terminal qui correspondent aussi bien, celle de la
  conversation du pilote passe après l'autre.
- Le journal note le type de l'ordre, le temps et les nombres de fenêtres ; jamais les noms dits
  ni les titres des fenêtres ou des onglets.

### Mots de contrôle (malgache, seuls entre deux pauses)

| Dites | Effet |
|---|---|
| **« Ajanony »** (« arrête », ~ « adjanouni ») | arrête la tâche : Échap deux fois (Freefall relâche les touches tenues), puis fin forcée après 5 s ; fait taire la voix |
| **« Eny »** (« oui », ~ « éni ») | approuve la confirmation demandée |
| **« Tsia »** (« non », ~ « tsi-a ») | refuse la confirmation demandée |

**Confirmations** : avant un geste sensible (envoyer, supprimer, payer, Entrée dans un champ
inconnu…), Freefall demande la permission : cadre ambre, bulle « Confirmer : … ? Dites « Eny »
(oui) ou « Tsia » (non) ». Cette bulle reste affichée jusqu'à la réponse (et revient si une autre
bulle l'a remplacée). Sans réponse en 55 s, c'est **non**. Un « Eny » dont la parole s'est
terminée avant l'affichage de la question (dit deux fois, transcrit en retard) n'y répond pas :
bulle « « Eny » ignoré : dit avant cette question », redites-le.

Sous Windows, Freefall n'a pas l'arbre d'accessibilité : il ne voit pas l'élément qui a le focus
et demande une confirmation pour presque chaque Entrée ou frappe (« the focused element is
unknown »), et pour Win+R (« opens Run or locks the PC »). Répondre à chaque fois à la voix
rendrait le pilote très lent. Sooavoice applique donc une **politique** (`[pilot] confirmations =
"voix"`, le défaut) :

- **accordé d'office** (« y » tout de suite, noté au journal, sans bulle) : un motif
  de `motifs_benins` (par défaut ces deux-là), si la fenêtre au premier plan n'est **pas** une
  messagerie ;
- **demandé à la voix** :
  - tout autre motif : envoi, suppression, paiement, mot de passe, quitter ou fermer une
    application, champ « où Entrée peut envoyer », motif inconnu ;
  - « opens Run or locks the PC » pour autre chose que Win+R seul : Win+L (verrouille le PC),
    ou une combinaison avec une touche de plus (Win+Maj+L…) ;
  - fenêtre au premier plan d'un programme de `toujours_demander_apps` : messageries et courrier
    (WhatsApp, Signal, Telegram, Teams, Slack, Discord, Outlook classique et nouveau, Courrier,
    Thunderbird, Messenger, Skype, Viber, Zoom…), SMS (Lien avec Windows), éditeurs à terminal
    intégré (VS Code, Cursor, Windsurf), Bureau à distance (les touches partent vers une autre
    machine) ;
  - fenêtre dont le titre contient un mot de `titres_messagerie` : messagerie, courrier, réseau
    social, paiement, connexion (Gmail, Mail, Messages, Chat, LinkedIn, Facebook, Paiement,
    Checkout, PayPal, Panier, Banque, Connexion, Sign in, Mot de passe… ; ex. « Boîte de
    réception - Gmail » dans Chrome) ;
  - terminal au premier plan (Entrée y exécute une commande), y compris une console classique
    reconnue par sa classe de fenêtre quel que soit le programme (python, node, diskpart…) ;
  - Entrée dans le menu Démarrer ou la recherche Windows (elle exécute une ligne de commande
    tapée, sans que Sooavoice puisse lire le texte), même si ces programmes sont dans
    `auto_confirm_apps` ; la frappe seule y est accordée ;
  - Entrée dans l'Explorateur ou sur le bureau (elle ouvrirait ou **exécuterait** le fichier
    sélectionné, un `setup.exe` téléchargé par exemple) ;
  - éditeur de documents (`editeurs_documents` : Bloc-notes, WordPad, Word, Excel, PowerPoint,
    LibreOffice, Notepad++, Sublime Text, Obsidian, Notion, OneNote) sur un document **existant** :
    seule la frappe dans un nouveau document (nom « Sans titre », « Untitled », « Document1 »,
    « Classeur1 », « new 1 »… : un mot de `titres_nouveau_document` seul ou suivi d'un numéro)
    est accordée d'office ; « Document 2024 contrat.docx » est un document enregistré. Au banc
    d'essai, Freefall avait tapé dans un document déjà ouvert avant d'ouvrir un nouvel onglet ;
  - Entrée dans la boîte **Exécuter** (Win+R) si son texte n'est pas `shell:<dossier>` : elle
    lancerait n'importe quelle commande ;
  - fenêtre au premier plan inconnue, ou qui change entre deux lectures à 150 ms d'écart (une
    application qui s'ouvre : la touche irait peut-être ailleurs).

Une ligne **complète** du journal de Freefall qui imite une question (texte du modèle recopié)
est ignorée : seule la vraie question, en attente de réponse sans fin de ligne, reçoit une
réponse (un « y » de trop resterait dans le tube et répondrait à la question suivante). Pour la
même raison, l'attente d'une réponse à la voix est plafonnée à 55 s (Freefall abandonne à 60 s).

Les listes sont des listes **d'exclusion** : un site de messagerie ou de paiement absent de
`titres_messagerie` reçoit le « y » d'office pour Entrée si le modèle de risque de Freefall l'a
jugée sans danger. Ajoutez-y les sites que vous utilisez, ou `confirmations = "toujours"`.

Le journal (`sooavoice.log`) indique pour chaque demande le geste, le motif et la raison de la
décision (« pilote : confirmation accordée d'office » / « … demandée à la voix »). Comme le
reste du texte dicté, le texte tapé par Freefall n'y figure pas sauf `[log] log_text = true` :
seuls le verbe (`type`, `click`…) et la longueur du texte, ou les touches d'un `press`.

| `confirmations` | Effet |
|---|---|
| `"voix"` (défaut) | politique ci-dessus |
| `"toujours"` | tout est demandé à la voix, même les motifs bénins |
| `"jamais"` | `--no-confirm` : Freefall ne demande plus rien, sauf quitter ou fermer une application (demandé à la voix). Déconseillé |

L'ancien `confirmations = true` vaut `"voix"`, `false` vaut `"jamais"`.

Vous pouvez aussi arrêter une tâche avec **Échap deux fois** au clavier, ou en sortant du mode
pilote. Si Whisper transcrit vos mots autrement, ajoutez les transcriptions dans `config.toml`
(`[pilot] ajanony_variants`, `eny_variants`, `tsia_variants`).

En mode pilote, le prompt de Whisper commence par « Ajanony, Tsia » (la dictée garde son prompt
habituel) : au banc TTS (3 voix françaises de Windows, 2 débits), Ajanony passe de 7 à 16 reconnus
sur 18, Tsia de 1 à 9 sur 12 (variantes comprises). « Eny » n'y est **pas** : Whisper recopie
parfois un mot du prompt sur un bruit ou un quasi-silence, et un « Eny » inventé approuverait un
envoi ou un paiement. Pour la même raison, « Any » et « Annie » (transcriptions anglaises) ne
valent pas « Eny » ; ajoutez-les à `eny_variants` si vous y tenez.

**Ordres trop courts.** Une phrase de moins de 3 mots qui n'est ni un mot de contrôle ni un ordre
simple n'est jamais envoyée à Freefall (bulle « Ordre non compris ») : un mot de contrôle mal
transcrit (« Annie ? », « Ciao. ») lancerait sinon une tâche absurde. Dites l'ordre en entier.
Les ordres simples courts (« Ferme Chrome », « Défile », « Copie ») ne sont pas concernés.

### Fermer une fenêtre

| Dites | Effet |
|---|---|
| « Ferme la fenêtre », « Ferme cette fenêtre », « Ferme la fenêtre active » | Alt+F4 sur la fenêtre au premier plan |
| « Ferme Chrome », « Ferme le bloc-notes », « Ferme la fenêtre de Word » | Alt+F4 **seulement si** le programme ou le titre de la fenêtre au premier plan contient ce nom (sans casse ni accents ; « explorateur » = explorer.exe, « bloc-notes » = notepad.exe…) ; sinon bulle « Fenêtre Chrome pas au premier plan » et rien n'est envoyé |

Alt+F4 laisse l'application proposer d'enregistrer : aucun processus n'est jamais tué. Refusé sur
le bureau ou la barre des tâches (Alt+F4 y ouvrirait « Arrêter Windows »). Sur un **terminal**,
« Ferme la fenêtre » sans nom est refusé (Alt+F4 y arrête ce qui tourne, et le focus peut y sauter
sans qu'on le voie) : dites « Ferme le terminal ». « Ferme l'onglet »
reste Ctrl+W ; « Ferme les fenêtres », « Ferme tout » ou une phrase plus longue partent à Freefall.

### Essai sans micro

`pilote-essai "<phrase>"` passe par la **voie réelle** : la phrase est injectée dans le pilote de
l'application en cours, par un canal local (voir plus bas). Elle suit le même chemin qu'une phrase
dite : ordre simple, conversation Claude, voix, bulles, historique, journal. La commande affiche les
événements au fil de l'eau avec leurs durées (`[traité]`, `[bulle]`, `[voix]`, `[question]`,
`[réponse]`, `[fin]`) et attend la réponse de Claude.

```
sooavoice.exe pilote-essai "Ouvre le bloc-notes" --touche            # comme dit touche maintenue, pour de vrai
sooavoice.exe pilote-essai "Résume mes mails du jour" --touche --attendre 300   # attend la réponse de Claude 300 s au plus
sooavoice.exe pilote-essai "Ouvre le bloc-notes" --sans-action       # dit ce qui serait fait
sooavoice.exe pilote-essai "Ouvre Affinity" --sans-action            # résolu par la base enregistrée
sooavoice.exe pilote-essai "Envoie le mail, confirme" --faux --sans-action   # faux Freefall
sooavoice.exe pilote-essai "Range l'écran" --local                   # pilote propre à la commande, pour de vrai
sooavoice.exe pilote-essai "Claude, dans Sooavoice, lance les tests" --sans-action  # dossier et ligne de commande
sooavoice.exe pilote-ordre "mets Word et Excel côte à côte"          # ordre simple seulement (utilisé par Claude)
sooavoice.exe pilote-ordre "ChatGPT, une idée de titre" --lire       # envoie, attend et imprime la réponse
sooavoice.exe pilote-ordre --freefall "clique sur Exporter"          # une étape par Freefall : lignes « statut » et « détail », code 0 seulement si « done »
sooavoice.exe voix-essai "Rendez-vous à 14h30." --voix M1 --vitesse 1.1         # dit le texte (voix F1 à F5, M1 à M5, Windows)
sooavoice.exe voix-essai "Rendez-vous à 14h30." --wav essai.wav                 # l'écrit sans rien jouer
```

| Drapeau de `pilote-essai` | Effet |
|---|---|
| (aucun) | voie réelle, dans l'application en cours ; hors du mode pilote, la phrase est ignorée comme une phrase dite sans la touche |
| `--touche` | phrase traitée comme dite **touche maintenue** : adressée au pilote dans tous les états |
| `--attendre <s>` | attente de la réponse de Claude (180 s par défaut) |
| `--local` | pilote propre à la commande, même si l'application tourne : ni voix ni historique |
| `--sans-action` | pilote propre à la commande ; décrit les ordres simples sans les exécuter |
| `--faux` | pilote propre à la commande ; faux Freefall (`testdata\faux-freefall.ps1`), sans vérification du modèle |

Codes de sortie par la voie réelle : **0** phrase traitée ou réponse reçue ; **1** refus, échec,
ou réponse peut-être due à une demande antérieure encore en cours (ligne `[attention]`) ; **3**
délai écoulé sans réponse ; **4** application absente (rien n'a été fait : lancez-la, ou ajoutez
`--local`).

- Un essai **ne peut pas dire oui** : un « Eny » ou un « oui » injecté ne confirme ni un geste de
  Freefall ni un accord de verrou (il est ignoré, code 1). Un « Tsia » injecté refuse.
- Une ligne `[voix] … (non dit : voix coupée, réunion, session verrouillée ou accord vocal en
  cours)` signale un texte qui aurait été dit.
- Avec `--local`, `--sans-action` ou `--faux`, les lignes tapées ensuite sont dites comme des
  phrases (« Eny », « Tsia », « Ajanony ») et, là, comptent.
- `--sans-action` affiche, pour une délégation, le dossier et la ligne de commande échappée sans
  rien lancer ni créer ; pour un rangement, il lit les vraies fenêtres et affiche le plan calculé
  (fenêtre → rectangle en pixels physiques, réduite, agrandie, onglet qui serait détaché) sans rien
  déplacer.

**Canal local.** L'application sert un tube nommé (`\\.\pipe\sooavoice-pilote-<SID>-<session Windows>`), réservé à
votre compte sur ce PC, clients distants refusés. Il sert à `pilote-essai` et aux demandes d'accord
des verrous. S'il est absent (application arrêtée, pilote indisponible), `pilote-essai` rend le
code 4. Rien du texte d'une phrase, d'une question ou d'une réponse n'y est journalisé.

**Mesure des délais.** Chaque phrase adressée au pilote laisse **une** ligne « pilote : phrase
traitée » dans `sooavoice.log`, sans son texte :

| Champ | Sens |
|---|---|
| `decision` | ce que le pilote en a fait : `quick` (ordre simple), `arrange`, `delegue`, `session` (conversation Claude), `tache` (Freefall), `controle`, `apprend`, `court`, `vide`, `accord` |
| `origine` | `micro`, `essai` (injectée par `pilote-essai`) ou `local` (pilote d'une sous-commande) |
| `ptt` | dite touche maintenue |
| `audio_ms`, `inference_ms` | durée de la parole, durée de la transcription par le moteur |
| `detection_ms` | de la fin réelle de la parole à sa détection (silence attendu) |
| `transcription_ms` | de la détection au texte |
| `attente_ms` | du texte à l'entrée dans le pilote |
| `action_ms` | traitement par le pilote (pour une demande à Claude : pas jusqu'à sa réponse) |
| `total_ms` | de la détection à la fin du traitement |

Les ordres simples ajoutent « pilote : ordre simple exécuté » (`execution_ms`, `fenetre_ms`,
`verifie`), les rangements « pilote : rangement fait », les accords « pilote : accord » (catégorie,
accordé ou non, motif, attente). Le délai jusqu'à la réponse de Claude se lit avec `pilote-essai`
(ligne `[durée]`).

### Réglages (`[pilot]` de `config.toml`)

| Clé | Défaut | Rôle |
|---|---|---|
| `ecoute` | `"touche"` | `"touche"` : le pilote n'entend que la touche maintenue ; `"mains_libres"` : tout ce qui est dit en mode pilote |
| `touche` | `"Ctrl droit"` | touche à maintenir pour parler au pilote |
| `cerveau` | `"claude"` | qui reçoit ce qui n'est pas un ordre simple : `"claude"` ou `"freefall"` |
| `voix` | true | dire à voix haute les réponses de Claude, les confirmations et les échecs |
| `voix_nom` | `"F1"` | `"F1"` à `"F5"` (femmes), `"M1"` à `"M5"` (hommes), `"Windows"` |
| `voix_vitesse` | 1.0 | vitesse de la voix (0,7 à 1,5) |
| `hotkey` | `Ctrl+Alt+Shift+O` | raccourci du mode pilote |
| `quick_commands` | true | ordres simples exécutés directement, et X de « ouvre X et … » ouvert avant Freefall (false = tout part à Freefall) |
| `confirmations` | `"voix"` | `"voix"` : motifs bénins accordés d'office hors messageries, le reste à la voix ; `"toujours"` : tout à la voix ; `"jamais"` : `--no-confirm` (ancien `true` = `"voix"`, `false` = `"jamais"`) |
| `motifs_benins` | `["the focused element is unknown", "opens Run or locks the PC"]` | motifs de Freefall accordés d'office (texte entre parenthèses de la demande, sans casse ; « motif » couvre « motif: détail ») ; `[]` = tout à la voix |
| `toujours_demander_apps` | messageries, courrier, SMS, VS Code / Cursor / Windsurf, Bureau à distance | programmes (nom de l'exe) au premier plan où toute confirmation est demandée à la voix |
| `titres_messagerie` | Gmail, Outlook, WhatsApp, Mail, Messages, Chat, LinkedIn, Facebook, Paiement, Checkout, PayPal, Panier, Banque, Connexion, Sign in, Mot de passe… | mots (entiers) du titre de la fenêtre au premier plan qui la font traiter comme une messagerie (Entrée peut envoyer, payer, se connecter) |
| `editeurs_documents` | Bloc-notes, WordPad, Word, Excel, PowerPoint, LibreOffice, Notepad++, Sublime Text, Obsidian, Notion, OneNote | éditeurs où un motif bénin n'est accordé d'office que sur un nouveau document ; `[]` = sans distinction |
| `titres_nouveau_document` | Sans titre, Untitled, Document, Classeur, Book, Présentation, new | débuts de titre d'un nouveau document jamais enregistré |
| `auto_confirm_apps` | Calculatrice | programmes sûrs : un motif bénin y est accordé sans regarder le titre (sauf Entrée dans le menu Démarrer ou la recherche Windows, toujours demandée) |
| `max_turns` | 8 | étapes de planification au plus par tâche (1 à 30 ; 8 suffit au banc d'essai) |
| `consignes` | voir ci-dessous | texte ajouté après chaque ordre envoyé à Freefall ; `""` = aucun |
| `python` | `C:\Program Files\Freefall\brain\python\python.exe` | Python embarqué de Freefall |
| `command` | `[]` | commande de remplacement de Freefall (essais) |
| `magnitude` | `127.0.0.1:10100` | adresse de Magnitude |
| `check_model` | true | vérifier le modèle avant chaque tâche (et à l'entrée dans le mode pilote) |
| `model` | `""` | modèle attendu dans Magnitude ; vide = celui de Freefall (voir ci-dessous) |
| `warm_up` | true | préchauffer le modèle à l'entrée dans le mode pilote |
| `magnitude_task` | `\Sooavoice\Magnitude` | tâche planifiée relancée si le modèle ne répond pas |
| `stop_grace_s` | 5 | délai avant la fin forcée d'une tâche arrêtée |
| `confirm_timeout_s` | 55 | délai de réponse à une confirmation (Freefall : 60 s) |
| `task_timeout_s` | 300 | durée maximale d'une tâche |
| `ajanony_variants`, `eny_variants`, `tsia_variants` | `[]` | transcriptions supplémentaires des mots de contrôle |
| `connaissance` | true | base de connaissance du PC (scans, `PC.md`, alias, profils Chrome) |
| `seuil_correspondance` | 0.8 | sévérité de la correspondance floue de « ouvre X » (0,6 à 1 ; 1 = noms exacts seulement) |
| `repli_menu_demarrer` | false | « ouvre X » inconnu : recherche du menu Démarrer au lieu de Google |
| `sites_liste_noire` | banques, paiement, impôts, santé, sites pour adultes | motifs d'hôtes (sans casse) jamais gardés dans la base |
| `sites_visites_min` | 5 | visites au moins d'un domaine sur la période (1 à 1000) |
| `sites_jours` | 90 | période d'historique lue (1 à 365 jours) |
| `rescan_minutes` | 30 | scan complet toutes les N minutes (5 à 1440) |
| `consigne_connexion` | voir « … et connecte-toi » | consigne ajoutée à Freefall pour une connexion à un site |

**Consignes.** `freefall run` ignore les notes par application (`freefall notes`) : Sooavoice
ajoute donc lui-même des astuces après l'ordre dit (« ouvre Téléchargements. Consignes : … »),
dans le même texte passé à Freefall. Par défaut, celles validées au banc d'essai Qwen4 : nouvel
onglet (Ctrl+N) avant d'écrire dans un éditeur déjà ouvert, Win+R puis `shell:Downloads` /
`shell:Personal` / `shell:Desktop` pour les dossiers spéciaux, Ctrl+L dans un navigateur, et
vérifier à l'écran avant de répondre « done ». Restez bref : chaque mot est relu par le modèle à
chaque étape.

**Modèle attendu.** La vérification et le préchauffage visent le modèle que Freefall demandera :
`[pilot] model` s'il est rempli, sinon le `provider` de `%USERPROFILE%\.config\freefall\config.toml`
(sans le préfixe `openai-compatible:`), sinon la première ligne utile de
`%LOCALAPPDATA%\Sooavoice\pilote\modele.txt`. S'il n'est pas dans la liste servie par Magnitude,
le pilote est « modèle non prêt ».

**Préchauffage.** À l'entrée dans le mode pilote, une fois le modèle vérifié, une requête d'un
jeton (sans réflexion) part en arrière-plan, au plus une fois toutes les 5 minutes : le premier
ordre ne paie pas le démarrage à froid (près de 2 minutes mesurées, contre 2 secondes ensuite).
Le journal indique « modèle préchauffé » et sa durée.

Les phrases du pilote vont dans l'historique avec la destination « → pilote » (ordre simple,
mot de contrôle), « → Claude » ou « → Freefall » (tâche). Les réponses de Claude passent par un
fichier de `%LOCALAPPDATA%\Sooavoice\pilote\claude\`, supprimé dès qu'il est lu. Les traces des tâches de Freefall sont dans
`%LOCALAPPDATA%\Sooavoice\pilote\runs\` ; elles contiennent le texte des ordres et ce que
Freefall a vu à l'écran, et sont supprimées après `[history] retention_days` jours (30 au plus),
comme l'historique.

## 8. Réglages (`%APPDATA%\Sooavoice\config.toml`)

Modifiable au Bloc-notes, appli fermée. Un réglage absent reprend sa valeur par défaut ; un
fichier illisible est mis de côté (`config.toml.invalide-<date>`) et une bulle le signale ; une
valeur hors bornes est ramenée à une valeur sûre (bulle aussi). Les principaux :

| Section | Clé | Défaut | Rôle |
|---|---|---|---|
| `[hotkeys]` | `toggle`, `add_selection` | `Ctrl+Alt+Space`, `Ctrl+Alt+M` | raccourcis |
| `[vad]` | `min_silence_ms` | 500 | pause qui termine une phrase (monter à 700-800 si vous hésitez souvent) |
| `[vad]` | `threshold` | 0.5 | sensibilité de la détection de voix (plus haut = moins sensible au bruit) |
| `[engine]` | `gpu_beam_size` | 5 | 1 = glouton (plus rapide), 5 = faisceau |
| `[engine]` | `use_prompt` | true | vocabulaire passé à Whisper |
| `[engine]` | `prefer_gpu` | true | false = toujours le CPU |
| `[engine]` | `min_free_vram_mb` | 3000 | VRAM libre exigée pour le GPU |
| `[engine]` | `language` | `fr` | **toujours `fr`** : toute autre valeur est ramenée à `fr` |
| `[engine]` | `dictation_language` | `fr` | `mg` = dictée en malgache (page **Dictée**) ; toute autre valeur est ramenée à `fr` |
| `[injection]` | `mode` | `unicode` | `clipboard` = collage, `auto` = collage au-delà de 400 caractères (voir ci-dessous) |
| `[injection]` | `continuation_case` | `smart` | `smart` = minuscule quand une pause coupe une phrase ; `keep` = casse de Whisper |
| `[injection]` | `allow_terminals` | false | true = taper aussi dans les terminaux (Windows Terminal, cmd, PowerShell, WSL…), jamais de touche Entrée, collage par Maj+Inser ; sinon presse-papiers + bulle |
| `[history]` | `enabled`, `retention_days` | true, 30 | historique local (texte seul) ; 30 jours **au plus** |
| `[commands]` | `paste_enabled` | true | commande vocale « Apetaho » = Ctrl+V (aussi à la page **Dictée**) |
| `[commands]` | `paste_remote` | true | false = « Apetaho » jamais envoyé à une autre machine (relais) |
| `[commands]` | `apetaho_variants` | `[]` | transcriptions supplémentaires de « Apetaho » (3 mots au plus, relancer l'appli ; remplies par l'apprentissage) |
| `[commands]` | `fafao_variants`, `fafao_daholo_variants` | `[]` | transcriptions supplémentaires de « Fafao » (3 mots) et « Fafao daholo » (4 mots) |
| `[commands]` | `alefa_variants` | `[]` | transcriptions supplémentaires de « Alefa » (3 mots ; mêmes garde-fous de pauses) |
| `[commands]` | `clean_enabled`, `clean_all_enabled` | true, true | « Fafao », « Fafao daholo » (aussi à la page **Dictée**) |
| `[commands]` | `enter_enabled` | true | commande vocale « Alefa » = touche Entrée (aussi à la page **Dictée**) |
| `[commands]` | `correct_enabled` | true | commande vocale « Amboary » = corriger (aussi à la page **Dictée**) |
| `[commands]` | `amboary_variants` | `[]` | transcriptions supplémentaires de « Amboary » (3 mots au plus ; remplies par l'apprentissage) |
| `[ui]` | `apercu_direct` | false | frappe en direct : la phrase s'écrit au curseur pendant la dictée (aussi à la page **Dictée**) |
| `[correcteur]` | `correction_auto` | false | mode « correction auto » (carré du bouton flottant, page **Dictée**) |
| `[correcteur]` | `delai_silence_s` | 2 | silence (1 à 10 s) avant la correction auto |
| `[commands]` | `enter_min_pause_ms` | 1200 | silence minimal avant « Alefa » (0 à 10 000 ms) ; voir ses garde-fous |
| `[commands]` | `clean_words` | 5 | mots effacés par « Fafao » (1 à 10 ; page **Dictée** : 3 à 6) |
| `[commands]` | `clean_fallback_ctrl_backspace` | false | contexte perdu : Ctrl+Retour arrière × `clean_words` (efface aussi VOTRE texte) au lieu de ne rien faire |
| `[commands]` | `legacy_sooa` | false | true = réactive les anciennes commandes « Sooa colle », « Sooaclean », « Sooaclean full », « Sooa valide », « Soit … » (en plus des mots malgaches) |
| `[commands]` | `paste_variants`, `clean_variants`, `clean_all_variants`, `enter_variants` | `[]` | variantes des anciennes commandes, actives seulement si `legacy_sooa = true` |
| `[commands]` | `enter_accept_soit` | true | anciennes commandes : false = jamais « Soit valide » |
| `[maj]` | `chercher` | true | chercher une version plus récente une fois par jour ; false = aucune demande (aussi à la page **Réglages**) |
| `[pilot]` | voir § 7 bis | | mode pilote (raccourci, confirmations, Freefall, Magnitude, mots de contrôle) |
| `[log]` | `level`, `log_text` | `info`, false | journaux ; le texte dicté n'y est jamais écrit sauf `log_text = true` |
| `[[relays]]` | `screen`, `host`, `port`, `key` | — | relais appairés (écrit par l'appairage ; `host` mis à jour seul si l'adresse change ; `key` chiffrée par DPAPI) |

Une configuration écrite par une version précédente avec `continuation_case = "keep"` (l'ancien
défaut) passe à `"smart"` au premier lancement, avec une bulle ; remettre `"keep"` à la main est
respecté ensuite.

Mode collage (`clipboard` / `auto`) : le texte est proposé dans le presse-papiers « à la demande »,
ce qui permet de savoir quand l'application cible l'a vraiment lu ; votre presse-papiers n'est
restauré **qu'après** cette lecture. Si l'appli ne le lit pas dans les 3 s (appli figée, Bureau à
distance lent), rien n'est restauré : le texte reste à coller (bulle), votre ancien contenu est
perdu mais jamais collé à la place de la phrase. Limite : après un collage, un contenu copié
depuis Excel est restauré sans le « mode copie » d'Excel (cadre clignotant).

## 9. Où sont les fichiers

| Quoi | Où |
|---|---|
| Réglages, vocabulaire, remplacements | `%APPDATA%\Sooavoice\` |
| Historique (un fichier par jour, purgé après 30 jours) | `%LOCALAPPDATA%\Sooavoice\historique\` |
| Traces des tâches du pilote (Freefall, purgées comme l'historique) | `%LOCALAPPDATA%\Sooavoice\pilote\runs\` |
| Textes de test personnels (`banc-perso.txt`) | `%LOCALAPPDATA%\Sooavoice\` |
| Modèles | `%LOCALAPPDATA%\Sooavoice\models\` |
| Modèle du correcteur et sa vérification (`Qwen3.5-…gguf`, `….gguf.verifie`) | `%LOCALAPPDATA%\Sooavoice\models\` |
| Serveur du correcteur (`llama-server`, livré) | `llama\vulkan\` et `llama\cpu\` à côté de `sooavoice.exe` |
| Fichiers de travail de la grande fenêtre (WebView2) | `%LOCALAPPDATA%\Sooavoice\interface\` |
| Journaux (7 jours) | `%LOCALAPPDATA%\Sooavoice\logs\` |
| Enregistrements du banc | `%LOCALAPPDATA%\Sooavoice\banc\` |
| Mise à jour en cours (supprimée ensuite) | `%TEMP%\sooavoice-maj-…\` ; en administrateur : `C:\ProgramData\sooavoice-maj-…\` |
| Exécutable installé | `%LOCALAPPDATA%\Programs\Sooavoice\` |
| Transcriptions de réunion | `Documents\Sooavoice\Réunions\` |
| Rapports de problème (« Signaler un problème ») | `Documents\Sooavoice\Rapports\` |
| Empreintes vocales (chiffrées) | `%LOCALAPPDATA%\Sooavoice\voix\` |
| Audio temporaire d'une réunion (supprimé après « Mots à vérifier », 30 min au plus) | `%LOCALAPPDATA%\Sooavoice\reunion-temp\` |
| Mode pilote : traces des tâches Freefall, état du modèle (`status.json`) | `%LOCALAPPDATA%\Sooavoice\pilote\` |
| Mode pilote : témoin « Freefall en cours » (`freefall.temoin`, enlevé à la fin de la tâche) | `%LOCALAPPDATA%\Sooavoice\pilote\` |
| Mode pilote : captures PNG et fiches `ecran-*.json` de `pilote-ecran` (supprimées après 10 minutes) | `%TEMP%\sooavoice-pilote-ecran\` |
| Mode pilote : empreintes des fiches et instant du dernier geste par fenêtre (`pilote-souris`) | `%LOCALAPPDATA%\Sooavoice\pilote\captures\` |

L'historique et les textes personnels sont dans `%LOCALAPPDATA%` (« Local ») : ils ne suivent pas
un profil itinérant ni une synchronisation du profil. Ils ne sont pas chiffrés. L'ancien
historique de `%APPDATA%` est déplacé automatiquement au premier lancement de cette version.

Rien de personnel n'est écrit dans le dépôt.

## 10. Dépannage

| Symptôme | Cause probable et solution |
|---|---|
| Mise à jour : « GitHub ne répond pas » | Pas de connexion, ou un proxy ou un pare-feu bloque `api.github.com`. Sooavoice réessaie seul une heure après ; sinon **Réglages › Chercher maintenant**. |
| Mise à jour : « n'a pas pu s'installer (code …) » | L'installateur s'est arrêté ; Sooavoice a été relancé. Réessayer, ou relancer l'installateur à la main depuis la page des versions. Lancé à la main, il ne peut pas arrêter un Sooavoice en administrateur : le quitter d'abord par son menu. |
| Rien ne se passe au double-clic, ou boîte « n'a pas pu démarrer » | Lire le message ; relancer `scripts\install.ps1`. |
| Anneau orange « un fichier nécessaire à la carte graphique manque » | Les DLL cuBLAS (`cublas64_13.dll`) manquent à côté de l'exe : relancer `scripts\install.ps1`. |
| Sooavoice épinglé dans la barre des tâches : icône blanche ou vide | Les versions d'avant le 02/11/2026 n'avaient pas d'icône dans l'exe. Après la mise à jour : désépingler puis réépingler Sooavoice (Windows garde l'ancienne icône en cache) ; si elle reste blanche, `ie4uinit.exe -show` ou redémarrer l'Explorateur. |
| Icône rouge, « modèle VAD introuvable » | Lancer `scripts\fetch-models.ps1`, puis réactiver l'écoute. |
| Anneau orange « la carte graphique n'a pas assez de mémoire libre » | Un autre programme (ComfyUI, jeu…) occupe la carte. Libérer la VRAM puis menu **Réessayer la carte graphique** ; l'appli réessaie aussi seule après 10 min sans dictée, écoute coupée. |
| Anneau orange « la carte graphique est trop occupée » | Pas de retour automatique (il ferait des va-et-vient) : menu **Réessayer la carte graphique** quand la carte est libre. |
| Bulle « Sooavoice s'est arrêté brutalement… relancé » | Erreur CUDA ou pilote réinitialisé pendant une transcription : l'appli a été relancée par le surveillant, en CPU par prudence. Menu **Réessayer la carte graphique**. |
| Anneau orange « Sooavoice s'est arrêté pendant un calcul de la carte graphique » | Le lancement précédent s'est arrêté pendant un calcul GPU (plantage, ou arrêt forcé du PC). Une fois en CPU par prudence ; menu **Réessayer la carte graphique**. |
| Bulle « Transcription impossible… Écoute coupée » | Ni GPU ni modèle CPU utilisables : vérifier les modèles, puis menu **Réessayer la transcription**. |
| « Accès au micro refusé » | Paramètres Windows > Confidentialité > Microphone > autoriser les applications de bureau. |
| « Micro débranché » | Rebrancher : l'appli réessaie toutes les 2 s tant que l'écoute est active. |
| Bulle « Transcription en retard » ou « blocs audio perdus » | Le PC est saturé (souvent en CPU de secours) : les phrases arrivent en retard ou dégradées. |
| Le raccourci ne fait rien | Il est peut-être pris par une autre appli (bulle au démarrage) : en choisir un autre dans **Réglages**, **Raccourcis clavier**. |
| Bulle « Texte non tapé : … » | Voir « Quand le texte n'est pas tapé » (§ 2) : Ctrl+V pour coller. |
| Texte tapé dans la mauvaise fenêtre | Le texte va dans la fenêtre active quand la phrase est prête : rester dans la fenêtre cible jusqu'à l'apparition du texte. |
| Caractères perdus dans une appli | Essayer `mode = "clipboard"` dans `[injection]`, ou augmenter `chunk_delay_ms`. |
| Un nom propre toujours mal écrit | **Ajouter un mot** ; si ça ne suffit pas, un **remplacement**. |
| Des mots inventés sur un bruit ou une toux | Monter `threshold` dans `[vad]` (0.6). |
| Une phrase dictée n'apparaît pas | Le journal note « segment jeté » avec le motif (pas de parole, hallucination connue, recopie du prompt), jamais le texte. Le signaler : les filtres sont réglés sans votre voix. |
| Comprendre ce qui s'est passé | Journal du jour dans `%LOCALAPPDATA%\Sooavoice\logs\` (latences, résultat de la frappe, erreurs ; jamais le texte ; l'application cible seulement au niveau `debug`). |
| Réunion : les autres participants ne sont pas transcrits | Le son de la visio ne sort pas par la sortie par défaut de Windows (réglage audio de Teams/Zoom) : choisir le périphérique par défaut dans la visio. |
| Réunion : bulle « les autres intervenants ne seront pas distingués » | `sherpa-onnx-c-api.dll` / `onnxruntime.dll` absents à côté de l'exe : relancer `scripts\install.ps1`. Modèles absents : `scripts\fetch-models.ps1`. |
| Réunion : une même personne apparaît en deux intervenants (ou deux en un) | À l'écran de nommage : **Ils étaient N** ; ou donner le même nom aux deux (fusion). Pour la suite : annoncer le nombre dans la fenêtre réunion, ou baisser (monter) `merge_similarity` par pas de 0,05. |
| Réunion : une voix mémorisée n'est pas reconnue | Score affiché à l'écran de nommage ; cocher la case à chaque réunion affine l'empreinte. Baisser `voiceprint_threshold` avec prudence (risque de confondre deux personnes). |
| Pilote : bulle « Modèle pas prêt » | Magnitude n'est pas lancé ou le modèle se charge (3 min à froid) : attendre, ou `magnitude status`. |
| Pilote : « Freefall a refusé la tâche : … another agent is acting » | Une autre tâche Freefall tourne déjà (autre programme) : attendre sa fin. |
| Pilote : un ordre simple part à Freefall | Seule la phrase exacte compte (« Défile. », pas « Défile un peu plus bas s'il te plaît ») : redire l'ordre seul. |
| Pilote : « Ajanony », « Eny » ou « Tsia » mal compris | Les dire seuls, après une pause ; ajouter la transcription vue dans l'historique à `[pilot] …_variants`. |
| Pilote : il ne parle pas | **Mode pilote**, **Répondre à voix haute** allumé ? Réunion en cours ? Vérifier la sortie par défaut de Windows, puis `sooavoice.exe voix-essai "Bonjour."` : il affiche ce qui ne va pas. Réponses de Claude muettes ou mal formées après une mise à jour : fermer la fenêtre Claude. |
| Une phrase dictée pendant que le pilote parlait a disparu | Le micro est sourd pendant la voix : maintenir la touche pour lui couper la parole. |
| Correcteur : bulle « modèle … absent » | Menu Démarrer **Sooavoice - télécharger le correcteur**, ou `scripts\fetch-models.ps1 -Correcteur auto -CorrecteurSeul` ; pas besoin de relancer l'appli. |
| Correcteur : bulle « modèle … abîmé ou incomplet » | Téléchargement interrompu ou fichier modifié : la même commande le remplace (taille et SHA-256 revérifiés). |
| Correcteur : bulle « modèle indisponible (…) » | `llama\vulkan` ou `llama\cpu` absent ou incomplet : réinstaller. Sinon trop lent : voir `correcteur-serveur.log` dans les journaux ; `materiel = "cpu"` dans `[correcteur]` si la carte est trop occupée. |
| Demander de l'aide | Réglages, À propos, **Signaler un problème** (ou le bouton de la bulle qui suit un arrêt brutal). La page montre tout ce que contient le rapport ; **Créer le fichier** fait un seul `.zip` dans `Documents\Sooavoice\Rapports`. Rien n'est envoyé : envoyez ce fichier à la personne qui vous aide. Il ne contient ni texte dicté, ni son, ni réunion, ni vocabulaire, ni nom, ni adresse ; une ligne de journal inconnue y est « (ligne masquée) ». |
| Sooavoice ne démarre plus | `sooavoice.exe rapport` crée le même fichier (`--sortie DOSSIER` pour le mettre ailleurs). |
| Arrêter l'appli depuis un script | `sooavoice.exe quitter` (arrêt propre, dans la même session Windows). |

Lancé depuis WSL, l'exe tourne dans la session 0 de Windows (sans bureau) : ni icône, ni frappe,
ni raccourcis. Pour les essais automatisés, `scripts\run-interactive.ps1` et
`scripts\essai-appli.ps1` le lancent dans la session de l'utilisateur.

## 11. Limites connues

- **Pas mesuré avec votre voix** : tous les chiffres de `docs/MESURES.md` viennent de voix de
  synthèse. Faire le banc (§ 6), hésitations comprises.
- **Ponctuation après une hésitation** : seul le point d'un morceau qui finit par un mot-outil
  (« que », « de », « le »…) est retiré. « Je voudrais. Envoyer le devis » reste possible : le
  WER avec ponctuation du banc le mesurera. Pistes : passer la fin de la phrase précédente en
  contexte à Whisper, ou monter `min_silence_ms`.
- **Phrase de plus de 18 s sans pause** : elle est coupée de force, de préférence sur une
  micro-pause ; un mot peut quand même être coupé.
- **Première phrase dans une nouvelle fenêtre** : pas d'espace ajoutée devant, même si le curseur
  suit un mot (« fin.Début »).
- **Arrêt brutal de ggml-cuda** : il n'est pas rattrapable dans le processus ; le surveillant
  relance l'appli, mais la phrase en cours est perdue.
- **Chemin des modèles avec accents** (profil Windows « Désiré ») : passé à whisper.cpp par son
  nom court 8.3 ; si les noms courts sont désactivés sur le disque, le chargement échoue avec un
  message clair (déplacer les modèles). Sans effet sur le PC de Florent.
- **Historique non chiffré** (texte en clair dans `%LOCALAPPDATA%`).
- **Relais Linux** : essayé de bout en bout entre Windows et un relais Linux lancé sous WSL (mode
  essai) ; la frappe réelle sur le portable reste à valider par le test en 30 s (§ 2 bis).
  Wayland non couvert (presse-papiers seulement). Le terminal intégré d'un éditeur (VS Code) n'est
  pas reconnu comme terminal, ni sur Windows ni sur Linux.
- **Écran Synergy mal détecté** : si la détection dit « ce PC » alors que le curseur est sur le
  portable, la phrase est tapée sur Windows (seule la garde des terminaux protège alors).
- **Détection de l'écran Synergy** fondée sur un détail interne de Synergy (fenêtre SynergyDesk) :
  à revérifier après une mise à jour de Synergy (`scripts\test-interactive.ps1 -Filter
  win::synergy -IncludeIgnored -NoCapture` affiche ce qui est détecté).
- **« Fafao » et la correction automatique** : Word, Outlook… peuvent modifier le texte
  juste tapé (« ... » → « … ») sans que Sooavoice le sache ; l'effacement peut alors déborder de
  quelques caractères. Pas de souci dans le Bloc-notes, les navigateurs, VS Code, les terminaux.
- **« Fafao » sur une autre machine (Synergy)** : pas encore pris en charge (bulle, rien
  n'est effacé) ; prévu avec le relais.
- **Réunion** : une seule vraie visio à ce jour (voir docs/MESURES.md) ; intervenants en direct
  provisoires (une phrase qui contient deux voix prend une seule étiquette) ; deux personnes qui
  parlent en même temps sur la piste système : une seule est retenue par morceau ; son capté
  seulement sur la sortie par défaut ; pas d'écho géré (casque requis).
- **Couper l'écoute ne jette pas** la phrase en cours : elle est tapée (comportement voulu). Pour
  que rien de ce qui vient d'être dit ne soit tapé, verrouiller la session (Win+L) le garantit.

## Dictée à distance (un PC puissant transcrit pour un autre)

Un PC sans carte graphique peut faire transcrire ses phrases par un PC puissant, à travers
Tailscale ou le réseau local. S'il ne répond pas, la phrase est transcrite sur place : rien n'est
perdu, c'est seulement plus lent.

1. Sur le PC puissant, Sooavoice ouvert : `sooavoice.exe distant autoriser PORTABLE`. Un code
   s'affiche (il vaut un mot de passe). À la première ouverture du port 27330, le pare-feu de
   Windows demande l'accord.
2. Sur l'autre PC : `sooavoice.exe distant connecter <adresse Tailscale> <code>`.
3. Couper puis remettre l'écoute : l'infobulle de l'icône indique « transcription par … ».

- `distant etat` : ce qui est en place, et si le PC puissant répond.
- `distant essai fichier.wav` : durée totale et durée du calcul.
- `distant deconnecter` (portable) ou `distant retirer PORTABLE` (PC puissant) : arrêter. Une
  connexion déjà ouverte reste valable jusqu'à sa fermeture : relancer Sooavoice pour la couper.

La dictée faite sur le PC puissant passe en premier. Après un échec, l'autre PC transcrit seul
pendant 20 s avant de réessayer. Réunions et dictée en malgache restent toujours locales. Le
vocabulaire du PC puissant s'applique, puis les remplacements de l'autre PC. Le son est chiffré,
n'est écrit sur aucun disque, et le texte n'apparaît pas dans le journal. Les deux PC doivent avoir une
version de Sooavoice qui comprend cette fonction.
