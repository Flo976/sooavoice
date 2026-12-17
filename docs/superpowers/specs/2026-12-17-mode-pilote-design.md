# Mode pilote : piloter le PC à la voix (Sooavoice + Freefall + modèle local)

Date : 17/12/2026. Branche : `mode-pilote` (worktree `dev\sooavoice-pilote`).
Décisions prises en autonomie (Florent : « Tu es totalement autonome »). Chaque choix fait ici,
et non par Florent, est marqué **[choix]**.

## 1. Intention

Florent veut **piloter tout le PC Windows et toutes les applications à la voix**, avec une
réactivité proche de Skydive. Sooavoice gagne un troisième état à côté de « micro coupé » et
« dictée » : le **mode pilote**, avec sa propre couleur. Dans ce mode, chaque phrase est un
**ordre** exécuté sur l'écran au lieu d'être tapée au curseur.

Au démarrage de Windows, tout doit être prêt sans rien lancer à la main : Magnitude, le modèle
chargé, Freefall utilisable, Sooavoice.

### Objectifs
- Trois états exclusifs : coupé, dictée, pilote. Un raccourci et le menu de l'icône pour entrer
  et sortir du mode pilote.
- Ordres simples (défiler, onglet suivant, copier, ouvrir une appli…) exécutés **sans modèle**,
  en moins de 300 ms après la fin de la phrase.
- Ordres complexes (« ouvre Gmail et écris un brouillon à… ») exécutés par Freefall avec le
  modèle local, premier geste en environ 3 s.
- Confirmations de sécurité de Freefall (envoyer, supprimer, payer…) **répondues à la voix**.
- Arrêt immédiat à la voix (« Ajanony ») ou avec Échap deux fois.
- Démarrage automatique de Magnitude + modèle à l'ouverture de session.

### Non-objectifs
- Pas de cloud : tout reste local (Whisper sur GPU, planificateur sur Magnitude).
- Pas de pilotage des fenêtres lancées en administrateur (UIPI : Sooavoice et Freefall sont
  `asInvoker`).
- Pas de modification de Freefall (installé dans Program Files, réécrit à chaque mise à jour).

### Anti-objectifs (ce qui serait un échec même si « ça marche »)
- Une phrase de dictée qui part en ordre, ou un ordre tapé comme du texte.
- Une action irréversible (envoi, suppression, paiement) sans confirmation vocale.
- Sooavoice qui tape pendant qu'une tâche Freefall tourne (Freefall prendrait ces frappes pour
  l'utilisateur et s'interromprait).

## 2. Constats qui fondent la conception

- **Freefall agit sur Windows uniquement par `freefall run --live`** : il capture l'écran,
  interroge le modèle et injecte avec `SendInput` (ctypes) dans son propre processus. Le client
  `freefall-windows.exe` refuse le mode Drive sans interface ; `freefall mcp` reste en dry-run
  sans client connecté.
- Lancer `run` coûte environ **0,4 s** (imports 0,19 s + première capture 0,2 s).
- **Confirmations** : `terminal_confirm` lit stdin (`[y/N]`, 60 s). Avec un stdin en pipe, écrire
  `y\n` approuve, `n\n` ou EOF refuse. `--no-confirm` les coupe (sauf quitter/fermer).
- **Encodage** : avec stdout en pipe, le Python embarqué écrit en cp1252 et plante sur un
  caractère hors cp1252. `-X utf8` est obligatoire ; Sooavoice décode en UTF-8.
- **Interruption** : toute entrée clavier/souris non marquée `OUR_TAG` (0x05C7D1FE) interrompt
  Freefall. Sooavoice tape avec `dwExtraInfo = 0` : il ne doit rien injecter pendant une tâche.
  Pour arrêter proprement : Échap deux fois en moins de 1 s (`TerminateProcess` laisse des touches
  enfoncées).
- **Modèle** : Qwen4-35B-A3B (Magnitude) convient **à deux conditions**, déjà appliquées dans
  `%USERPROFILE%\.config\freefall\config.toml` : `coordinate_space = "norm1000"` (13 cibles sur
  15 à moins de 8 px, contre 7 sur 15 ratées de 56 à 298 px en pixels) et
  `reasoning_effort = "none"` (tour du planificateur 2,2–2,5 s au lieu d'environ 6 s).
  Holo4-35B-A3B (spécialisé interfaces, OSWorld 80,8 % annoncé) est téléchargé pour un
  comparatif en conditions réelles.

## 3. Approches envisagées

1. **Sooavoice lance `freefall run --live` par ordre** (stdin/stdout en pipe), et exécute
   lui-même les ordres simples en Rust. Repose sur l'interface en ligne de commande, la partie
   la plus stable de Freefall. Coût : 0,4 s par ordre complexe. **[choix] Retenue.**
2. Un processus Python « pilote » permanent qui réutilise les modules internes de Freefall
   (commandes instantanées, connexion HTTP chaude). Gain d'environ 0,4 s, mais dépend d'API
   internes qu'une mise à jour de Freefall peut casser. Gardée comme évolution si 0,4 s gêne.
3. Client WebSocket Rust vers le cerveau Freefall. Il faudrait réécrire capture, encodage JPEG,
   grammaire des commandes et injection : trop coûteux pour le gain.

## 4. Conception

### 4.1 États et commandes
- `Mode { Coupe, Dictee, Pilote }` remplace le booléen `listening` comme source de vérité
  (l'écoute micro est active en Dictée et en Pilote).
- **Ctrl+Alt+Shift+Space** (bascule existante) : Coupé ↔ Dictée ; depuis Pilote → Coupé.
- **Ctrl+Alt+Shift+O** **[choix]** (« O » comme ordre ; M, R, P déjà pris) : entre en Pilote
  depuis Coupé ou Dictée ; depuis Pilote, revient à l'état d'avant (Coupé ou Dictée).
  Configurable : `[pilot] hotkey`. Repli si déjà pris, comme la bascule.
- Menu de l'icône : trois choix exclusifs (Micro coupé / Dictée / Mode pilote).
- Les cas qui coupent l'écoute aujourd'hui (verrouillage de session, erreur audio, moteur
  indisponible, mode réunion) coupent aussi le pilote et arrêtent la tâche en cours.
- Le segment audio est **marqué à la capture** (`pilot: bool`, comme `meeting`) pour qu'une
  phrase commencée avant une bascule parte au bon endroit.

### 4.2 Icône **[choix]**
- Pilote au repos : **violet** (#7c3aed, déjà dans la palette `SPEAKERS`).
- Pilote, transcription en cours : violet clair (#b79cff).
- Pilote, tâche Freefall en cours : violet avec un point ambre (ou anneau), pour voir que le PC
  « travaille ».
- Pilote, attente de confirmation : violet avec un point rouge/ambre clignotant n'est pas
  possible simplement ; on utilise un anneau ambre + infobulle « Confirmer ? Eny / Tsia ».
- Infobulle : « Sooavoice — pilote (prêt | tâche en cours | confirmation demandée | modèle non
  prêt) ».

### 4.3 Mots de contrôle vocaux (malagasy, seuls entre deux pauses, variantes tolérées)
Même règle que les commandes existantes (`voicecmd.rs`) : mot seul entre deux pauses.
- **Ajanony** (« arrête ») : arrête la tâche en cours (Échap Échap via SendInput, puis
  `TerminateProcess` après 5 s si le processus vit encore).
- **Eny** (« oui ») : approuve la confirmation en attente.
- **Tsia** (« non ») : refuse la confirmation en attente.
- Variantes à mesurer avec Whisper forcé en français (ex. « Ajanoni », « à jeanne », « Eni »,
  « Tsia », « Tia ») ; listes configurables dans `[pilot]`.

### 4.4 Ordres simples, exécutés par Sooavoice sans modèle
Correspondance sur **la phrase entière normalisée** (minuscules, sans accents ni ponctuation
finale), pour ne jamais déclencher sur une phrase plus longue. Exemples **[choix]** :
- défile / descends / défile vers le bas → molette ou PageDown ; monte / défile vers le haut.
- page suivante / page précédente → PageDown / PageUp.
- onglet suivant / onglet précédent → Ctrl+Tab / Ctrl+Shift+Tab ; nouvel onglet → Ctrl+T ;
  ferme l'onglet → Ctrl+W.
- retour / page précédente du navigateur → Alt+Gauche ; avance → Alt+Droite ; actualise → F5.
- copie / colle / coupe / annule / rétablis / tout sélectionner → Ctrl+C/V/X/Z/Y/A.
- zoom avant / zoom arrière → Ctrl+Plus / Ctrl+Moins.
- fenêtre suivante → Alt+Tab ; bureau / affiche le bureau → Win+D ; agrandis / réduis la
  fenêtre → Win+Haut / Win+Bas ; entrée / valide → Entrée.
- **ouvre <X>** / lance <X> : table d'applications connues (Bloc-notes, Calculatrice,
  Explorateur, Téléchargements, Documents, Paramètres, Chrome, Edge, Word, Excel, Outlook,
  Teams, VS Code…) → `ShellExecute` ; sites connus (Gmail, YouTube…) → URL dans le navigateur
  par défaut ; sinon Win, taper X, attendre, Entrée (recherche du menu Démarrer).
- Tout le reste part à Freefall.

### 4.5 Ordres complexes : Freefall
- Commande (chemins configurables dans `[pilot]`) :
  `"C:\Program Files\Freefall\brain\python\python.exe" -I -B -X utf8 -m freefall.cli run --live --yes-live --stt-language fr --max-turns <N> --runs-dir <%LOCALAPPDATA%\Sooavoice\pilote\runs> --text "<phrase>"`
- `CREATE_NO_WINDOW`, stdin/stdout/stderr en pipe, répertoire courant
  `%LOCALAPPDATA%\Sooavoice\pilote`.
- Lecture ligne à ligne de stdout (UTF-8) dans un thread : progression (`turn N`, `cmd`),
  demande de confirmation (`[confirm] … [y/N]`) → état « confirmation », notification, attente
  de Eny/Tsia (60 s → refus) ; ligne finale `result: <statut> after N turn(s)…: <résumé>` →
  notification « Fait : <résumé> » ou « Échec : … ». Code de sortie 2 = refus/erreur de
  configuration (dont « un autre agent agit »).
- Confirmations **activées** par défaut (`[pilot] confirmations = true`) **[choix]** : sécurité
  avant tout, réponse à la voix.
- Une seule tâche à la fois. Une phrase dite pendant une tâche (hors Ajanony/Eny/Tsia) est
  ignorée avec une notification « tâche en cours — dites Ajanony pour arrêter » **[choix]**.
- Pendant une tâche, Sooavoice n'injecte rien (ni ordres simples ni texte).
- Avant de lancer, vérifier que Magnitude répond (connexion TCP à 127.0.0.1:10100 et
  `GET /health`) ; sinon notification « modèle pas prêt » et relance de la tâche planifiée.

### 4.6 Démarrage automatique
- Sooavoice : entrée HKCU Run existante, inchangée.
- Magnitude : tâche planifiée `\Sooavoice\Magnitude` à l'ouverture de session (+15 s), sans
  admin, cachée (`conhost.exe --headless`), priorité normale, relance en cas d'arrêt, qui lance
  un script superviseur : démarre `magnitude serve` si besoin, charge le modèle choisi, le
  réchauffe, écrit `%LOCALAPPDATA%\Sooavoice\pilote\status.json`, revérifie toutes les 30 s.
- Réglages Magnitude : `modelIdleTimeoutMinutes: null` (pas de déchargement après 1 h),
  `memory set --vram-reserve 3G` (laisser Whisper sur GPU quel que soit l'ordre de démarrage).
- Freefall : rien à lancer au démarrage (un processus `run` par ordre). Le cerveau ouvert par
  `freefall.cmd` est inutile pour le pilote.

### 4.7 Tests
- Tests unitaires : reconnaissance des ordres simples (positifs et négatifs : phrases longues
  qui contiennent le mot), mots de contrôle, analyse des lignes de stdout Freefall
  (progression, confirmation, résultat, caractères accentués), transitions d'état, icônes
  distinctes (`etats_distincts`).
- Sous-commande d'essai sans micro : `sooavoice pilote-essai "<phrase>"` (passe par le même
  chemin que le mode pilote, sans audio).
- Essais réels sur le bureau (bénins : Bloc-notes, Téléchargements, Calculatrice, navigateur)
  avec Qwen4 puis Holo4, mesure du taux de réussite et de la latence.

## 5. Laissé à l'implémenteur
- Forme exacte de l'enum d'état et des événements (`AppEvent::Pilot(..)`).
- Choix molette vs PageDown pour « défile ».
- Variantes exactes des mots de contrôle (à calibrer en générant de l'audio TTS, comme
  `scripts\make-commandes-mg.ps1`).
