# Notes des modules

Chaque agent tient sa section. Modifications des fichiers partagés, choix et mesures.

## Agent 1 — audio-vad (`src/audio.rs`, `src/vad.rs`)

### Fichiers partagés touchés (ajouts seulement)

- `Cargo.toml` : 4 lignes ajoutées sous `[dependencies]` : `cpal = "0.18.2"`, `crossbeam-channel = "0.5"`,
  `serde` (derive), `chrono` (serde, clock). Les deux dernières servent à `types.rs`.
- `src/types.rs` : **créé** (il n'existait pas, lot 0 non fait) comme copie conforme du §4.1 de
  ARCHITECTURE.md, plus les `impl Default` avec les valeurs en commentaire. `#![allow(dead_code)]` en tête
  tant que tout n'est pas branché. Aucun type ajouté ou modifié par rapport au §4.1.
- `src/main.rs` : `mod vad;` et `mod types;` ajoutés.
- `src/audio.rs` garde `load_wav_16k_mono`, `resample` et `WHISPER_SAMPLE_RATE` (utilisés par la CLI).

### Interfaces livrées (conformes au §4.2)

`vad::{FRAME_SAMPLES, SpeechProb, WhisperSileroVad, Segmenter}` et
`audio::{list_input_devices, AudioHandle}`. Ajouts publics : `Segmenter::config()`,
`audio::{downmix, StreamResampler, write_wav_16k_mono}`.

### Comportement

- Trames Silero de 512 échantillons (32 ms) ; toutes les durées du `VadSettings` sont arrondies à la trame
  supérieure : pause 500 ms → 16 trames (512 ms), parole min. 250 → 8 trames, marge avant 200 → 7 trames,
  marge après 150 → 5 trames, coupe forcée 18 s → 563 trames.
- `speech_end_at` = fin de la dernière trame de parole ; `detected_at` = fin de la trame qui atteint la pause
  (ou la coupe forcée), en temps de **capture** (instant du callback cpal moins la latence du
  rééchantillonneur). Ce choix est prudent : l'attente éventuelle dans le thread audio est comptée dans la
  latence mesurée ensuite.
- Coupe forcée : au point de plus faible probabilité des 2 dernières secondes ; la suite repart comme début
  du segment suivant (`forced_cut = true` sur le premier).
- Les segments ne sont **jamais** envoyés de façon bloquante : file locale + `try_send` ; à l'arrêt du thread,
  1 s maximum pour livrer les derniers.
- `start(Microphone(None))` suit le périphérique par défaut de Windows (erreur `StreamInvalidated` de cpal
  + contrôle toutes les 3 s) ; perte du micro (`DeviceNotAvailable`, ou plus de données pendant 2 s) →
  flush du segment, `AudioEvent::DeviceLost`, nouvelle tentative toutes les 2 s. Accès refusé →
  `AudioEvent::Error` avec le message « Paramètres > Confidentialité > Microphone » (détection du refus
  **non testée** : je n'ai pas coupé l'accès au micro).
- `start(WavFile{..})` : rejoue le WAV par la même chaîne (+ 1 s de silence final pour que la dernière phrase
  se termine par une vraie pause), puis `Stopped`. `realtime: false` = au plus vite.
- `start(Loopback(..))` → `AudioEvent::Error("… v2, non implémentée")`.
- `tap` : utiliser un canal **non borné** (un `try_send` refusé perd l'audio de la copie).

### À savoir pour l'intégrateur

- **Journaux whisper.cpp** : `whisper_vad_detect_speech` écrit 3 lignes INFO **à chaque appel**, soit
  ~90 lignes/s pendant l'écoute. Avec `tracing_backend`, filtrer `whisper_rs=warn` (ou plus haut) dans
  le subscriber, sinon le fichier de log explose. Sans feature de log, `install_logging_hooks()` les rend
  muets (c'est ce que font les tests).
- `AudioHandle::spawn` charge le modèle Silero tout de suite (erreur immédiate si le fichier manque).
- `AudioHandle` implémente `Drop` (arrêt + join) ; `shutdown()` reste disponible.

### Mesures (PC de Florent, Core Ultra 7 265K, build release)

- Coût CPU du VAD à fenêtre glissante, 12 phrases de synthèse (50,2 s d'audio), traitées d'un bloc :
  K = 8 : 0,74 s, soit **1,5 % d'un cœur** ; K = 16 : 1,43 s, soit **2,9 % d'un cœur**.
  Les deux donnent 12 segments pour 12 phrases, durées quasi identiques. K = 16 (défaut) tient l'objectif
  < 3 % d'un cœur, de justesse ; K = 8 est une option si besoin.
- Silence numérique : probabilité Silero max 0,009.
- Micro réel : le flux s'ouvre sur le périphérique par défaut (casque G733), ~2,95 s d'audio 16 kHz reçues
  en 3 s, `Started` puis `Stopped`. Aucun audio conservé.

### Tests

`cargo test --release -- vad:: audio::` : 17 tests sans matériel (segmenter scripté : pause, marges,
hystérésis, segment trop court, coupe forcée au minimum, flush, blocs de taille quelconque, horodatage,
config ; découpage d'un signal synthétique avec un VAD à énergie ; rééchantillonneur en flux 48 k et
44,1 k ; mixage ; WAV aller-retour). 3 tests `#[ignore]` qui demandent le PC :
`silero_on_tts_wavs` (modèle + testdata/tts), `replay_wav_through_audio_thread`,
`microphone_opens_and_streams` (ouvre le micro 3 s). Lancer avec `--include-ignored --nocapture`.

### Non fait / non testé

- `examples/demo_audio.rs` (affichage des segments au micro en direct) : pas écrit. Le crate est un binaire
  sans `lib.rs`, un exemple devrait inclure les modules par `#[path]` ; plutôt une sous-commande du CLI,
  à décider par l'intégrateur.
- Micro débranché pendant l'écoute, changement de périphérique par défaut, accès refusé : codés, **non testés**
  (demandent une manipulation physique ou des réglages Windows).
- Latence de détection en conditions réelles avec la voix de Florent : à mesurer au banc.

## Agent 3 — windows (`src/win/*.rs`)

### Fichiers partagés touchés (ajouts seulement)

- `Cargo.toml` : 5 lignes sous `[dependencies]` (commentaire `# Module win`) : `windows = 0.62.2` (features
  Foundation, Security, DataExchange, Memory, RemoteDesktop, Threading, KeyboardAndMouse, TextServices,
  WindowsAndMessaging), `global-hotkey = 0.9.0`, `winreg = 0.56.0`, `thiserror = 2`.
  Les features `windows` dont l'agent UI a besoin (Gdi, Shell, HiDpi, Controls, LibraryLoader…) sont à ajouter
  à cette même ligne.
- `src/main.rs` : `mod win;`.
- `src/types.rs` : rien.
- **Nouveau script** `scripts/test-interactive.ps1` (voir plus bas, utile à tous).
- `clipboard-win` (prévu au §7) n'est **pas** utilisé : le presse-papiers est codé directement sur l'API Win32
  (`windows`), ce qui donne l'accès brut à tous les formats sans dépendance de plus.

### Interfaces livrées (conformes au §4.4)

`win::{foreground, inject, clipboard, selection, hotkeys, autostart, instance}` avec exactement les signatures
du §4.4. `win::single_instance` est un alias de `win::instance`. Ajouts publics :
- `win::in_service_session()` : vrai en session 0 (voir piège ci-dessous) ;
- `foreground::modifiers_down()` ;
- `hotkeys::canonical_hotkey(spec)` : forme à écrire dans config.toml (« ctrl+maj+f9 » → « Ctrl+Shift+F9 ») ;
- `autostart::registered_command()` : commande inscrite, pour détecter un exe déplacé (rappeler
  `set_enabled(true)` si elle diffère) ;
- `instance::{MUTEX_NAME, MSG_WINDOW_CLASS, WM_APP_SECOND_INSTANCE}` : **`ui::msgloop` doit créer sa fenêtre
  de messages avec la classe `MSG_WINDOW_CLASS` ("SooavoiceMsgWindow") et traduire
  `WM_APP_SECOND_INSTANCE` (= `WM_APP + 0x51`) en `AppEvent::SecondInstance`**.
- `ClipboardBackup::{seq, is_empty, is_partial, formats}` ; son `Debug` n'affiche jamais le contenu.

### Piège majeur : session 0 depuis WSL

Les processus Windows lancés depuis WSL (cargo test, l'exe) tournent en **session 0** (`WinSta0` de la session
des services), pas dans la session 1 de Florent. Conséquences mesurées : `RegisterHotKey` → « Accès refusé »,
`GetForegroundWindow` → 0, `SetForegroundWindow` sans effet, et le presse-papiers n'est pas celui de Florent.
Le micro, lui, s'ouvre (cf. agent 1). **L'appli complète doit être lancée dans la session de Florent**
(double-clic, raccourci, clé Run), ou par `scripts/test-interactive.ps1` pour les tests.

`scripts/test-interactive.ps1 [-Filter win::] [-IncludeIgnored] [-NoCapture] [-Cpu]` compile les tests, puis les
exécute dans la session interactive par une **tâche planifiée temporaire** (utilisateur courant, `Interactive`)
qui lance le binaire **caché** (wscript, style 0) ; la sortie est recopiée, la tâche et les fichiers temporaires
(`C:\ProgramData\sooavoice-build\interactive\`) sont supprimés à la fin.

### Comportement

- **Injection** (`inject_text`) : attente du relâchement de Ctrl/Alt/Maj/Win (sinon texte → presse-papiers,
  `ModifiersHeld`) ; pas de fenêtre au premier plan → texte dans le presse-papiers + `Failed` ; cible élevée et
  nous non → `BlockedElevated` + texte dans le presse-papiers. Élévation : `TokenElevation` ; si le jeton est
  illisible (`E_ACCESSDENIED`) et que nous ne sommes pas élevés, la cible est **considérée élevée** (c'est le cas
  normal d'un processus admin vu d'un processus standard).
  Frappe : une paire bas/haut `KEYEVENTF_UNICODE` par unité UTF-16, `\n` → `VK_RETURN`, `\t` → `VK_TAB`, `\r` et
  autres caractères de contrôle supprimés ; paquets de `chunk_chars` caractères (jamais coupés au milieu d'une
  paire de substitution), un `SendInput` par paquet, `chunk_delay_ms` entre paquets. Collage (`Clipboard`, ou
  `Auto` au-delà de `paste_threshold_chars` **caractères**) : sauvegarde, écriture privée, Ctrl+V,
  `paste_restore_delay_ms`, restauration si le numéro de séquence n'a pas bougé.
- **Presse-papiers** : sauvegarde de tous les formats HGLOBAL (GDI, privés et « owner display » ignorés →
  `is_partial()`), 64 Mo max ; ouverture réessayée 50 × 10 ms ; écriture privée = `CF_UNICODETEXT` +
  `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory`=0, `CanUploadToCloudClipboard`=0
  (aussi ajoutés à la restauration, pour ne pas dupliquer l'entrée dans l'historique Win+V).
- **Sélection** : attente des modificateurs (1,5 s, sinon erreur), sauvegarde, Ctrl+C simulé, attente du
  changement de numéro de séquence (`timeout`, sinon `Ok(None)` sans rien toucher), relecture jusqu'à obtenir du
  texte (+200 ms), restauration, `trim`. La validation 1-5 mots / 60 caractères reste côté App.
- **Raccourcis** : analyse tolérante (« ctrl + maj + F9 », « Ctrl+Alt+Espace », « Win+Shift+keyD », touches
  françaises : Espace, Entrée, Échap, Suppr, Inser, Origine, Fin, Haut, Bas…) ; il faut Ctrl, Alt ou Win (sauf
  F13-F24) ; AltGr refusé ; les deux raccourcis doivent différer. Contrôle AltGr par `ToUnicodeEx` (drapeau 0x4,
  sans toucher à l'état des touches mortes) sur la disposition de la fenêtre au premier plan ; un blanc (espace)
  n'est pas un conflit. `apply` : retrait des anciens, enregistrement des nouveaux, et en cas d'échec retour aux
  anciens. `GlobalHotKeyEvent::set_event_handler` ne peut être posé qu'**une fois par processus** : le
  gestionnaire lit une table globale (action par id + sink) mise à jour par `Hotkeys`. À créer sur le thread de
  la boucle de messages (la fenêtre cachée de `global-hotkey` y reçoit `WM_HOTKEY`).
- **Démarrage auto** : `HKCU\…\Run\Sooavoice = "\"<exe>\" --autostart"` ; « activé » = valeur présente et
  StartupApproved non désactivé (1er octet impair = désactivé). `set_enabled(true)` lève une désactivation
  faite dans le Gestionnaire des tâches (on supprime la valeur StartupApproved).
- **Instance unique** : `CreateMutexW("Local\Sooavoice.Instance")` + `ERROR_ALREADY_EXISTS` ; la 2e instance
  cherche la fenêtre de messages pendant 2 s au plus, poste `WM_APP_SECOND_INSTANCE`, renvoie `None`.

### Tests

`build.ps1 -Test win::` : **25 tests OK** en session 0 et en session 1 (`test-interactive.ps1`), 2 ignorés.
- Purs : `build_inputs` (accents, `’`, « », emoji en paire de substitution, `\r\n`, `\t`, contrôles), découpage en
  paquets, choix du mode, Ctrl+V ; analyse / refus / affichage des raccourcis ; StartupApproved ; commande Run ;
  décodage UTF-16 ; formats ignorés ; normalisation de la sélection.
- Système : processus courant (nom, élévation) ; mutex nommé (2e acquisition refusée, libération) ;
  autostart complet dans une clé de test `HKCU\Software\Sooavoice-tests\<pid>` supprimée ensuite (la vraie clé
  Run n'est jamais touchée par les tests) ; **en session 1** : vrais `RegisterHotKey` (Ctrl+Alt+Maj+F20 à F24),
  conflit entre deux gestionnaires → `AlreadyRegistered` et anciens raccourcis rétablis ; AltGr sur la
  disposition réelle de Florent (0x040C AZERTY) : Ctrl+Alt+E → « € », Ctrl+Alt+0 → « @ », Ctrl+Alt+Espace et
  Ctrl+Alt+M acceptés.
- Ignorés : `clipboard::aller_retour_reel` (**exécuté et OK en session 0**, dont le presse-papiers est distinct de
  celui de Florent : écriture privée, relecture avec accents, restauration, refus de restaurer après une écriture
  tierce) ; `inject::injection_reelle` (frappe puis collage dans une zone EDIT créée par le test, refuse de
  taper si sa fenêtre n'est pas au premier plan) : **non exécuté** (Florent était actif sur le PC ; il ouvre
  une fenêtre ~1 s). En session 0 il est inopérant (vérifié : pas de premier plan).

### Non fait / non testé

- **Aucune frappe réelle testée** dans une vraie appli : la matrice manuelle du §4.4 (Bloc-notes, Word, Outlook,
  Chrome/Gmail/Docs, VS Code, Windows Terminal, Teams, appli admin → `BlockedElevated`) reste à remplir, ainsi
  que `capture_selection` sur une vraie sélection. Commencer par
  `test-interactive.ps1 -Filter injection_reelle -IncludeIgnored -NoCapture`.
- `examples/demo_win.rs` : pas écrit (crate binaire sans `lib.rs`, même remarque que l'agent 1).
- Limites connues : Ctrl+C simulé dans un terminal sans sélection = interruption du programme ; la sauvegarde du
  presse-papiers force le rendu différé de tous les formats (lent après une grande copie Excel) et ne restaure
  pas les formats GDI-seuls ni la « propriété » OLE (ex. collage avec liaison d'Excel).

## Agent 4 — ui-config-history (`src/ui/*.rs`, `src/config.rs`, `src/history.rs`, `examples/demo_ui.rs`)

### Fichiers partagés touchés (ajouts seulement)

- `Cargo.toml` :
  - 3 dépendances ajoutées sous `[dependencies]` (bloc « Module ui/config/history ») : `toml = "1.1.8"`,
    `serde_json = "1"`, `tray-icon = "0.24.2"` (menus via `tray_icon::menu`, muda 0.19 ; pas de
    dépendance directe à `muda`).
  - 4 features ajoutées en fin de la liste `windows` existante : `Win32_Graphics_Gdi`,
    `Win32_System_LibraryLoader`, `Win32_UI_HiDpi`, `Win32_UI_Shell`.
    `EM_SETSEL` est défini en constante locale pour éviter `Win32_UI_Controls`.
- `src/main.rs` : `#[allow(dead_code)] mod config;`, `mod history;`, `mod ui;` (3 lignes, `allow` tant que
  `app.rs` ne les utilise pas).
- `src/types.rs` : non modifié.

### Interfaces livrées (conformes au §4.5)

Toutes les signatures du §4.5 sont présentes. Le fichier du bouton s'appelle `src/ui/float.rs`
(nom de l'architecture), pas `floating.rs`.

Ajouts publics :
- `config::{config_path, APP_DIR_NAME, CONFIG_FILE_NAME}`, `Config::{from_toml_str, to_toml_string, sanitize}`.
- `history::HISTORY_DIR_NAME`, `History::{dir, set_retention_days, retention_days, purge_relative_to}`.
- `ui::msgloop::{WM_APP_WAKE, WM_APP_SECOND_INSTANCE, MSG_WINDOW_CLASS, TICK_MS}`, `MsgWindow::hwnd()`.
  **Pour `win::instance`** : la 2e instance doit poster `WM_APP_SECOND_INSTANCE = WM_APP + 2` (0x8002) à la
  fenêtre de classe `SooavoiceMsgWindow` (`FindWindowExW(HWND_MESSAGE, None, "SooavoiceMsgWindow", None)`).
- `ui::float::FLOAT_CLASS`, `FloatButton::is_visible()`.
- `ui::toast::close()`, `ui::dialogs::{close_all, open_count, HotkeyValidator, validate_word,
  validate_replacement, validate_hotkeys, history_line, history_text}`.
- `ui::tray::{parse_menu_id, device_menu_id, info_text, toggle_text}` et les identifiants `ID_*`.
- `ui::icons::{visual, cpu_fallback, app_rgba, encode_ico, truncate_chars}` (`encode_ico` permet à
  l'intégrateur de produire l'icône de l'exe depuis le même dessin).

### Comportement et choix

- **Config** : `#[serde(default)]` partout ; BOM UTF-8 accepté (Bloc-notes) ; clés inconnues ignorées ;
  TOML invalide → fichier renommé `config.toml.invalide-AAAA-MM-JJ_HHhMMmSS`, défauts, 2 avertissements ;
  fichier verrouillé ou illisible → défauts **sans** renommer. `sanitize()` ramène les valeurs absurdes
  (seuils VAD, durées, rétention 0 → 1 jour, niveau de log inconnu → info) et produit un avertissement par
  correction. Écriture atomique : `.tmp` + `sync_all` + `std::fs::rename` (= `MoveFileExW` remplaçant).
  Dossiers : `%APPDATA%` / `%LOCALAPPDATA%`, repli `%USERPROFILE%\AppData\…` (pas de
  `SHGetKnownFolderPath`, qui demanderait `Win32_System_Com` pour `CoTaskMemFree`).
- **Historique** : un fichier JSONL par jour (date locale de `entry.at`), une seule écriture par ligne sous
  verrou. Rétention N jours = on garde aujourd'hui et les N-1 jours précédents (fichier de J-N supprimé) :
  aucune entrée n'a plus de N jours. Les fichiers qui ne sont pas `AAAA-MM-JJ.jsonl` ne sont jamais touchés.
  Lignes corrompues (JSON invalide, non UTF-8, tronquées) ignorées à la lecture.
- **Icônes** (charte Sooatek) : tuile aux coins arrondis portant le « s » du logo Sooatek en blanc (glyphe extrait de
  `assets/ui/wordmark-40`), dessinée à la taille système (`SM_CXSMICON`) : bleu nuit barré = coupé,
  ardoise barrée = modèle en chargement, vert = écoute, bleu Sooatek = transcription, rouge = erreur,
  cadre ambre = CPU de secours (cumulable). Bouton flottant : même tuile, ombre
  douce, liseré clair. Bulles et dialogues à la charte (`ui::theme`, `ui::paint`, polices Inter /
  JetBrains Mono embarquées, clair/sombre selon Windows) ; aperçus hors écran dans `target\apercus\`
  (tests `icons::apercu_icones`, `toast::apercu_bulles`, `dialogs::apercu_dialogues`).
- **Tray** : clic gauche relâché → `AppEvent::TrayClick`. Le menu est mis à jour sur place et n'est
  reconstruit que si la liste des micros ou la présence de « Réessayer le GPU » change ; l'ancien menu reste
  vivant une génération. Les coches sont réappliquées à chaque `set_menu_state` (muda inverse la coche au
  clic même si l'App refuse le changement). `&` est doublé dans les libellés.
- **Bouton flottant** : `WM_MOUSEACTIVATE → MA_NOACTIVATE`, capture souris manuelle, seuil 4 px,
  `Moved` envoyé aussi si la capture est perdue en plein glisser. Taille = `float_size` × DPI du moniteur
  (`WM_DPICHANGED` géré). Position enregistrée ignorée si elle n'est plus sur un écran.
- **Bulles** : une à la fois, 2,5 s, au-dessus du bouton flottant s'il est visible, clic = fermeture.
- **Boucle** : réveils coalescés (un seul `WM_APP_WAKE` en file) ; un réveil ou un tick consommé par une
  boucle modale (menu ouvert, déplacement d'un dialogue) est mémorisé et traité au retour. Le tick 60 s
  est un `SetTimer` sur la fenêtre de messages.
- **Dialogues** : fenêtres simples centrées, police des messages Windows, Entrée = bouton par défaut,
  Échap = fermer. Ajout de mot : 1 à 5 mots, ≤ 60 caractères, espaces normalisés. Remplacements : liste,
  sélectionner une règle remplit les champs, Ajouter / Supprimer envoient `AddReplacement` /
  `RemoveReplacement` sans fermer (l'App rappelle `refresh_replacements`). Historique : texte en lecture
  seule (200 entrées), « Copier tout », « Ouvrir le dossier ». Raccourcis : validation par la fonction de
  l'App + refus de deux raccourcis identiques ; erreur affichée dans le dialogue, qui reste ouvert.
- `DialogResult::RemoveWord` n'a pas d'interface : le §4.5 ne prévoit pas de liste des mots. Le vocabulaire
  se corrige dans `vocabulaire.txt` (menu « Ouvrir le dossier des données »).

### Tests

- 33 tests unitaires (config 12, historique 5, icônes 5, tray 3, bouton 2, bulles 2, dialogues 4) :
  aller-retour TOML, champ manquant, fichier invalide renommé, valeurs corrigées, purge sur dates simulées,
  lignes corrompues, écritures concurrentes, info-bulles, priorité d'affichage, prémultiplication,
  identifiants de menu, validations des dialogues. Tous OK avec `scripts\build.ps1 -Test` (crate complet).
- `examples/demo_ui.rs` (mode automatique, ~8 s, se ferme seul) : lancé une fois. Vérifié par le programme :
  `WM_MOUSEACTIVATE` répond `MA_NOACTIVATE`, un clic simulé (messages postés, souris non bougée) produit
  exactement un `FloatEvent::Clicked`, les 6 états défilent sans erreur. Mode `--manuel` pour l'essai à la main.

### Non testé / limites

- **Rien n'a été vérifié visuellement** (pas de capture d'écran). Pendant la démo, `GetForegroundWindow`
  renvoyait 0 (session probablement verrouillée ou déconnectée) : la vérification « le focus ne bouge pas »
  n'a donc pas de valeur, et `tray-icon` a affiché « Error removing system tray icon » à la fermeture,
  ce qui laisse penser que l'icône n'a pas pu être posée dans cette session. À refaire session ouverte,
  en mode `--manuel` (Bloc-notes + clic sur le bouton).
- Dialogues, menu contextuel du bouton, glisser du bouton, multi-écrans et changement de DPI : codés,
  non testés à la main.
- Sans manifeste (Common Controls v6, PerMonitorV2, fourni par l'intégrateur), les contrôles ont l'aspect
  classique et le DPI est virtualisé.
- `examples/demo_ui.rs` inclut les modules par `#[path]` (pas de `lib.rs`) ; il se compile avec
  `cargo run --example demo_ui` dans le crate (ou dans un crate de vérification séparé, comme je l'ai fait).

## Agent 2 — engine-vocab (`src/engine.rs`, `src/vocab.rs`)

### Fichiers partagés touchés (ajouts seulement)

- `Cargo.toml` : **rien** (n'utilise que `crossbeam-channel`, `serde` déjà ajoutés, et `whisper-rs`).
- `src/types.rs` : **rien**.
- `src/main.rs` : `mod vocab;` ; option `--vocab` de la sous-commande `transcribe` (charge le vocabulaire de
  `%APPDATA%\Sooavoice`, prompt borné en jetons si `--prompt` absent, puis `engine::postprocess` :
  rejet « pas de parole », nettoyage, remplacements ; la sortie brute part sur stderr).
- Pas de `wer.rs` touché (laissé tel que le socle l'a écrit).

### Interfaces livrées (conformes au §4.3)

`engine::{GpuProbe, probe_gpu, EngineHandle (spawn, update_vocab, retry_gpu, force_cpu, shutdown),
OfflineEngine (load, transcribe)}` et `vocab::{AddOutcome, VocabStore, build_prompt, clean_transcript,
apply_replacements, join_with_previous}`. L'API du socle (`Engine`, `DecodeOptions`, `LoadRequest`,
`list_devices`, `models_dir`, `Backend`) est conservée pour la CLI.
Ajouts publics : `engine::{postprocess, fit_prompt_tokens, PROMPT_MAX_TOKENS, should_reject,
effective_audio_ctx, pad_min, default_cpu_threads, vram_needed_mb, SlowMonitor, Engine::fit_prompt,
Engine::transcribe_raw, OfflineEngine::{backend_state, model_path, load_time, effective_prompt}}`,
`vocab::{VocabStore::prompt_words, default_data_dir, sanitize_word, parse_word_list, parse_replacements}`.

### Écarts à ARCHITECTURE.md (à valider par l'intégrateur)

1. **Remplacements en TSV, pas en TOML** : `%APPDATA%\Sooavoice\remplacements.tsv`
   (`mal transcrit<TAB>bonne forme`, `#` = commentaire), parce que le fichier personnel existe déjà sous
   cette forme (agent vocabulaire, 131 entrées) et que `assets/remplacements-base.tsv` a le même format.
   Absent → créé avec la table générique embarquée. Les commentaires et fins de ligne (CRLF) sont conservés.
2. **Prompt sans « Glossaire : »** : `Terme1, Terme2, …, TermeN.` (format mesuré par l'agent vocabulaire).
   Ordre : `vocabulaire-prompt.txt` personnel, puis `assets/vocabulaire-prompt.txt` (embarqué), puis
   `vocabulaire.txt` personnel ; borné à `max_prompt_chars`, **puis** à 200 jetons par le moteur avec le
   tokenizer du modèle (`fit_prompt_tokens`) : whisper.cpp garde 224 jetons et coupe le DÉBUT, donc les
   termes prioritaires, si on dépasse. Avec les fichiers actuels : 485 caractères, 53 termes envoyés.
3. **`add_word`** écrit le terme à la fin de `vocabulaire.txt` **et en tête** de `vocabulaire-prompt.txt`
   (sinon un mot ajouté par le raccourci ne passerait jamais dans le prompt, déjà plein). Terme nettoyé
   (guillemets, point final, blancs), 64 caractères max, refus si vide. Même terme à la casse près :
   casse corrigée, résultat `Added`. `remove_word` le retire des deux listes.
4. **Sonde GPU par ggml** (cudaMemGetInfo via `ggml_backend_dev_memory`) au lieu de NVML : pas de
   dépendance `nvml-wrapper`. VRAM exigée = max(`min_free_vram_mb`, taille du modèle + 700 Mo).
5. Les listes génériques `assets/*.txt|tsv` sont **embarquées** (`include_str!`) : `assets/` doit être
   commité avec le code, sinon la compilation échoue.

### Comportement du moteur

- Un `WhisperContext` + un `WhisperState` par backend, chargés une fois, état réutilisé (pas de
  `create_state` par phrase). GPU : faisceau `gpu_beam_size`, 4 threads, flash attention si `flash_attn`,
  fenêtre d'encodeur complète. CPU : glouton, `cpu_threads` (0 = cœurs logiques - 1, max 8), fenêtre auto
  ≥ 512 trames (réglages mesurés par le socle). Segments < 1,1 s complétés par du silence.
- Démarrage : `Backend(Loading)` puis `Gpu{nom}` / `CpuFallback{raison}` / `Unavailable{raison}`.
  Raisons de repli : CPU demandé, GPU désactivé (config), marqueur de plantage, pas de GPU CUDA, VRAM
  insuffisante, échec d'init, échec de la phrase de chauffe (1 s de silence).
- Marqueur `%LOCALAPPDATA%\Sooavoice\gpu-en-cours` posé autour de chaque inférence GPU ; présent au
  démarrage → CPU une fois, avec la raison, et marqueur effacé.
- Erreur de `full()` sur GPU → modèle GPU libéré, CPU chargé, segment retranscrit. Médiane des 5 dernières
  inférences GPU > `gpu_slow_ms` → CPU (VRAM libérée). Retour GPU : `retry_gpu()` (émet `Loading` puis
  l'état final), ou automatique après 10 min sans segment si la VRAM le permet.
- Par segment : `Busy` → inférence → rejet si `no_speech > 0,6` et < 3 mots → `clean_transcript` →
  `apply_replacements` → `Transcript` sur `out`, sinon `Discarded{raison}` ; `Idle` si la file est vide.
  Ordre des segments conservé. Les commandes (vocabulaire, arrêt) passent avant le segment suivant.
- `OfflineEngine::transcribe` : segment jeté → `Transcript.text` vide (raw_text rempli).

### Vocabulaire

- Remplacements : mots entiers (lettres, chiffres, `'`, `’`, `-`, `_` = intérieur de mot), sans tenir
  compte de la casse, un blanc du motif accepte plusieurs blancs, plus longue règle d'abord, une seule passe.
- `clean_transcript` : `[…]` toujours retiré ; `(…)`/`*…*` seulement si annotation connue (rires,
  musique…) ; ♪ ; « … » de tête ; phrases « Amara.org », « Sous-titres réalisés par », « Sous-titrage
  Société Radio-Canada » ; phrases entières « Merci d'avoir regardé (cette vidéo) », « Abonnez-vous »… ;
  boucles (1 à 6 mots répétés ≥ 4 fois d'affilée) ; recopie du prompt (≥ 4 mots contigus du prompt).
  « Merci. » ou « Au revoir. » seuls sont gardés (vraies phrases de dictée).
- `join_with_previous` : espace si même fenêtre, < `join_window`, dernier caractère non blanc, et texte ne
  commençant pas par `, . ; : ! ? ) ] } » …`. `smart_case` : minuscule initiale après une phrase non
  terminée (sauf terme du vocabulaire, sigle, « I ») ; majuscule après `. ! ? …`.

### Tests

`cargo test --release` : 28 tests sans matériel dans `engine::` et `vocab::` (remplacements : casse,
accents, mots entiers, multi-mots, une passe, table de base ; prompt ; nettoyage ; jonction et casse ;
fichiers : création, ajout/retrait, correction de casse, CRLF et commentaires conservés ; fenêtre
d'encodeur ; règle de rejet ; détecteur GPU lent ; marqueur de plantage ; thread moteur sans modèle →
`Loading` puis `Unavailable`, arrêt propre). Tous passent (72/72 sur le dépôt au moment du test).
Test `#[ignore]` `engine_real_models` (vrais modèles) : passé — GPU 75 ms, CPU 357 ms sur une phrase de
3 s, texte exact.

### Mesures (RTX 5070 Ti, 105 phrases de synthèse, `bench`, modèle f16 + flash attention)

| Configuration | WER | Médiane | p90 |
|---|---|---|---|
| glouton, sans prompt | 1,05 % | 71 ms | 89 ms |
| glouton, prompt vocabulaire complet (53 termes, ≤ 200 jetons) | 1,53 % | 81 ms | 101 ms |
| faisceau 5, sans prompt | 0,86 % | 96 ms | 132 ms |
| faisceau 5, prompt vocabulaire complet | 1,34 % | 105 ms | 145 ms |

Sur ces phrases (presque sans termes du vocabulaire), le prompt long **coûte** ~0,5 point : « 9 heures »
→ « 9h », « Antananarivo » (coupé du prompt par le budget de jetons) plus mal reconnu. Il faut trancher
avec le banc de Florent sur `assets/banc/textes.txt` (riche en termes) : `--no-prompt` contre prompt.
« Sooatek » prononcé par les voix de synthèse sort « SOTEC / Sotec / Sotek » : ces formes ne sont **pas**
dans les tables de remplacements actuelles ; à ajouter (menu « Remplacements ») si la voix de Florent
les produit aussi.

### Non fait / non testé

- `examples/demo_engine.rs` : pas écrit (même raison que l'agent 1 : pas de `lib.rs`) ; la CLI
  `transcribe --vocab` en tient lieu.
- Bascule GPU → CPU **en cours de route** (erreur `full()`, GPU trop lent), retour automatique au GPU
  après 10 min : codés, non testés sur matériel (demande de saturer la VRAM pendant l'écoute).
- Le marqueur de plantage n'est testé qu'en unitaire (pas de vrai abort de ggml provoqué).
- Mesures d'inférence sur 2, 5 et 15 s d'audio séparément : non faites (les phrases du banc font 2,3 à 5,8 s).

## Intégrateur — `src/main.rs`, `src/app.rs`, `src/bench.rs`, `src/logging.rs`, `build.rs`

### Décisions d'intégration

- **`WM_APP_SECOND_INSTANCE`** : les agents 3 et 4 avaient deux valeurs (WM_APP + 0x51 et WM_APP + 2).
  Unifié sur **WM_APP + 2** (celle de `ui::msgloop`). Ajout de **`WM_APP_QUIT` = WM_APP + 3** :
  `sooavoice.exe quitter` le poste à la fenêtre `SooavoiceMsgWindow`, la boucle fait `PostQuitMessage`
  (arrêt propre, sans kill). Fonctionne dans la même session Windows seulement.
- **`types.rs`** : un seul ajout, `AppEvent::Notify { text, kind }` (bulle demandée par un thread de
  travail, ex. « aucun texte sélectionné » après Ctrl+Alt+M).
- **Écarts de l'agent 2 validés** : remplacements en TSV, prompt sans « Glossaire : », sonde GPU par ggml.
- **Manifeste** (`res/sooavoice.manifest`, Common Controls v6 + PerMonitorV2) intégré par `build.rs` via
  l'éditeur de liens MSVC (`/MANIFEST:EMBED /MANIFESTINPUT`), sans dépendance `embed-resource`.
  Pas d'icône d'exe (l'icône de notification est dessinée en code).
- **Journaux** : `tracing` + `tracing-appender` (quotidien, 7 fichiers). La feature `tracing_backend` de
  whisper-rs n'est **pas** activée : `install_logging_hooks()` jette les journaux de whisper.cpp
  (évite les ~90 lignes/s du VAD). Le texte dicté n'est jamais journalisé sauf `log_text = true`.
- **Sous-système Windows** (`windows_subsystem = "windows"`) : pas de console pour l'appli. Les
  sous-commandes réutilisent la sortie si elle est redirigée (pipe, fichier, WSL), sinon s'attachent à
  la console du terminal parent ; le banc interactif ouvre sa propre console (le terminal parent
  n'attend pas un exe fenêtré et lirait le clavier en même temps).
- **Pas de `examples/demo_audio.rs`, `demo_engine.rs`, `demo_win.rs`** : remplacés par les sous-commandes
  `bench --replay`, `transcribe --vocab`, `essai-saisie` (cachée) et `micros`.
- `INPUT_LOCK` (app.rs) : la frappe d'une phrase et le Ctrl+C de la capture de sélection ne
  s'entrelacent jamais.

### Thread de sortie (`app::deliver`)

Fenêtre au premier plan à l'instant de la frappe → `join_with_previous` → `inject_text` → historique →
`AppEvent::Output`. Journal : `latence_totale_ms` = pause détectée → fin de la frappe (critère < 1 s),
`transcription_ms`, `inference_ms`, application cible, résultat.

### Banc (`bench.rs`)

Session = dossier avec `session.json` (`items[] : index, reference, wav`) + WAV 16 kHz. `bench` (micro) en
écrit une ; `scripts/make-bench-tts.ps1` en fabrique une en voix de synthèse (3 phrases par fichier,
pauses de 900 ms) ; `bench --replay` la rejoue par `CaptureSource::WavFile` dans `AudioHandle`, donc par le
même VAD que l'appli. Fin d'un passage : `Stopped` reçu, autant de résultats (texte, jeté ou erreur)
que de `Busy`, file des segments vide, 600 ms de calme.

### Scripts d'essai dans la session de l'utilisateur

- `scripts/run-interactive.ps1 -Arguments '<sous-commande>'` : exécute l'exe dans la session 1 (tâche
  planifiée temporaire, fenêtre cachée), recopie la sortie, nettoie.
- `scripts/essai-appli.ps1` : lance l'appli, relève CPU / mémoire / VRAM au repos, l'arrête par
  `quitter`, affiche le journal de l'essai.

## « Sooaclean » / « Sooaclean full » — `src/erase.rs`, `src/voicecmd.rs`, `src/app.rs`

### Choix de sûreté

- **N'efface que ce que Sooavoice a tapé**, dans le contexte où il l'a tapé : même fenêtre, même
  contrôle avec le focus, aucune saisie réelle de l'utilisateur depuis (`userinput::strict_seq`,
  nouveau compteur qui compte AUSSI Ctrl+Z, Ctrl+←, Ctrl+V, Alt+Tab… : le compteur de la jonction
  `seq` les ignore exprès, ce qui serait dangereux ici), écoute non relancée (`epoch`).
  Crochets clavier/souris absents (session 0, refus) → rien n'est effacé.
- **Retour arrière comptés par groupe** (base + extensions) : chaque application efface au plus un
  groupe par Retour arrière, donc on n'efface jamais au-delà ; au pire il reste un fragment.
- **Pas de Ctrl+A + Suppr** ; repli Ctrl+Retour arrière seulement si `clean_fallback_ctrl_backspace`
  (faux par défaut), seulement pour « Sooaclean » (jamais « full »).
- `\n` / `\t` dans le texte tapé = frontière (VK_RETURN peut avoir envoyé une commande ou un
  formulaire ; retrait automatique des éditeurs).
- Phrase tapée en partie, collage non confirmé, « Sooa colle », saisie pendant la frappe ou
  pendant l'effacement → tampon vidé.
- Limite connue : la correction automatique (Word « ... » → « … ») change le texte sans que
  Sooavoice le voie ; non détectable sans lire le texte de la fenêtre (UI Automation, piste
  possible : vérifier la fin du texte avant d'effacer quand le contrôle l'expose).

### Sooaclean et le relais (fait, branche integration)

- Calcul commun : `sooavoice_proto::erase` (`plan`, `clusters`, `EraseScope`, `ContextBuffer<C>`
  générique : texte tapé dans un contexte, frontières `\n`/`\t`, borne de 10 000 caractères).
  `src/erase.rs` (Windows) n'ajoute que `TypingContext` et la jonction (`before`).
- Protocole : `{"type":"erase","id":…,"words":N}` et `{"type":"erase_all","id":…}`, champ
  facultatif `epoch` (aussi sur `text`) = numéro de mise en route de l'écoute du PC fixe ; réponse
  `done` avec `result: "erased"` (détail « 5 mots effacés ») ou `refused` (« rien à effacer : … »).
  Un relais ancien répond `error` « requête inconnue » → bulle « relais : … ».
- Relais : `inject::State { last, typed: ContextBuffer<EraseCtx { win, epoch }> }` sous un seul
  verrou (frappe et effacement jamais entrelacés). Contexte valable si même fenêtre active et
  aucune saisie depuis la fin de la dernière frappe (`no_input_since` : temps d'inactivité
  MIT-SCREEN-SAVER ≥ temps écoulé − 400 ms, nos propres frappes comptant comme saisies). Tampon vidé
  par « Sooa colle », presse-papiers seul (refus), échec, nouvelle écoute. Effacement :
  `xdotool key --clearmodifiers --delay 8 BackSpace…` par paquets de 10, fenêtre et inactivité
  vérifiées avant chaque paquet ; mêmes garde-fous que la frappe (`decide`).
- Windows : `app::run_clean_command`, écran distant → `RelayHub::send_erase` (budget 500 ms jusqu'à
  l'accusé, 8 s pour le résultat) ; `CleanDone::Remote` ; sans relais → `RemoteNoRelay`.

### Terminaux autorisés (`allow_terminals`)

- Windows : `inject::terminal_safe` (`\r\n`, `\n`, `\r`, `\t` → espace) appliqué dans
  `app::deliver` (le tampon de « Sooaclean » garde le texte réellement envoyé) et de nouveau dans
  `inject_into` ; collage par **Maj+Inser** (`shift_insert_combo`, Inser = touche étendue) dans un
  terminal, pour `paste` (mode auto) comme pour « Sooa colle » : seul raccourci commun à Windows
  Terminal, conhost, mintty et PuTTY. Tests : `jamais_d_entree_dans_un_terminal`,
  `collage_dans_un_terminal`.
- Relais : `inject::terminal_safe`, collage Ctrl+Maj+V.

### Relais : frappe seulement des caractères du clavier (`keymap.rs`)

Constat du portable (AZERTY, deux groupes XKB « fr » et « fr(oss) » ajoutés par Synergy
--sync-language) : `xdotool type` remappe un code de touche libre pour « ô » / « ✓ » et
l'application lit parfois l'ancienne table (« à cbté », « ✓ » perdu). `x11::active_group_keysyms`
lit le groupe XKB actif (`xkb GetState`) et la table cœur (`GetKeyboardMapping`, ordre
G1N1 G1N2 G2N1 G2N2 G1N3 G1N4 G2N3 G2N4) ; `keymap::Typable` = caractères des niveaux 1 à 4 de CE
groupe seulement. Un caractère absent (ou table illisible, plus de deux groupes) → collage
(xclip + Ctrl+V, presse-papiers texte sauvegardé puis remis après `paste_restore_delay_ms` si
personne n'y a écrit). `type_delay_ms` ≥ 8. Test : `azerty_tapable_ou_a_coller` (table AZERTY
standard), `groupe_actif_seulement`.

## Résumé de réunion — `resume` du crate `sooavoice-correcteur`, `src/meeting/{resume,redacteur}.rs`, `src/app/resume.rs`, `src/ui/principale/resume.rs`

- **Un mot à ne pas confondre** : « compte rendu » est la transcription ; « résumé » est ce que le modèle
  rédige.
- **Chaîne** (`redaction`) : morceaux coupés entre deux prises de parole (7 000 caractères au plus, 3 prises
  de parole reprises), relevé par morceau, gardien, relecture de chaque élément, puis synthèse. Les
  schémas JSON sont écrits en texte : l'ordre des champs compte (les passages avant la phrase, ce que
  disent les lignes avant le verdict).
- **Gardien** (`garde`) : passages existants ; nombres (chiffres ou lettres, avec l'unité), dates et noms
  propres dans les passages ou juste à côté ; personne nommée, ou qui dit « je » sans « pas » ni
  « besoin ». Sinon l'élément est retiré, ou la personne et l'échéance laissées vides. Une échéance doit être
  dans le bout de phrase qui parle de la tâche ou de celui qui s'engage. Deux intervenants de même prénom :
  le prénom seul ne prouve rien.
- **Annulations** : « on laisse tomber la fête » annule le traiteur sans le nommer. Les derniers retours en
  arrière de la réunion sont donc montrés à chaque relecture (`suites`).
- **Consignes sans exemple concret** : le modèle recopiait « Choix du fournisseur » comme sujet de la réunion.
- **Place** : une relecture ne dépasse jamais la taille d'un morceau (le serveur refuserait la demande) ; un
  morceau dont la réponse est trop longue est relu en deux.
- **Ce que le gardien ne voit pas** : le sens. Une proposition prise pour une décision n'est arrêtée que
  par la relecture du modèle.
- **Texte de la réunion = donnée** : lignes numérotées, signes de gabarit retirés, réponse contrainte, et
  phrases du genre « ignore les consignes » masquées (la phrase et l'ordre qui la suit, pas toute la prise de parole). Le gardien reste la vraie protection.
- **Serveur à part** du correcteur (contexte 8192, ou 4096 si la mémoire vive est juste), lancé pour un
  résumé et arrêté ensuite. Une dictée ou une correction coupe la requête, reprise après 1,5 s de calme.
  `ceder_la_carte` : le correcteur récupère la mémoire de la carte s'il en manque.
- **Le 4B seul, au besoin sur le processeur** : le 2B prend des propositions pour des décisions, et même
  limité aux sujets il écrit des phrases fausses. `Reglages::simple` ne sert qu'à le mesurer.
- **Écriture** : `resume.json` porte l'empreinte des noms et des textes résumés. Relue juste avant
  d'écrire : si elle a changé, tout est refait (3 essais), et rien n'est écrit sinon.
