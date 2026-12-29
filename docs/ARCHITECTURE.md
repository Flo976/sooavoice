# Sooavoice — architecture du MVP (dictée)

Document de référence pour les quatre agents qui codent en parallèle et pour l'intégrateur.
Date : 1er novembre 2026. Toolchain cible : `stable-x86_64-pc-windows-msvc`, **rustc 1.89**, édition 2024.

> **Statut de ce document.** Rien n'a encore été compilé avec ces choix. Les versions de crates
> ont été relevées sur l'API crates.io le 01/11/2026 ; les API de `whisper-rs 0.16.0`, `whisper-rs-sys 0.15.0`
> (whisper.cpp 1.8.3), `cpal 0.18.2`, `tray-icon 0.24.2`, `global-hotkey 0.9.0` et `voice_activity_detector 0.2.1`
> ont été vérifiées dans leurs sources. Les latences citées sont des **estimations à mesurer**, pas des mesures.

> **Écarts après la revue de code (1er novembre 2026, soir).** Ce document décrit la conception
> initiale ; le code fait foi. Principaux changements :
> - `InjectOutcome` : `Typed`, `Pasted`, `NotTyped(NotTyped)` (raison, caractères déjà tapés,
>   texte laissé ou non dans le presse-papiers) ; refus de taper dans la barre des tâches, dans les
>   fenêtres de Sooavoice, dans un menu ouvert, sur le bureau sécurisé, ou si l'élévation de la
>   cible est illisible ; arrêt propre entre deux paquets (modificateur enfoncé, fenêtre changée).
> - Collage : rendu différé (`WM_RENDERFORMAT`) = preuve de lecture avant toute restauration.
> - `AudioEvent::Warning` (erreurs passagères, limitées en fréquence) distinct de `Error` (fatal).
> - Verrouillage de session (`WTSRegisterSessionNotification`) et fermeture de session
>   (`WM_ENDSESSION`) sur une fenêtre cachée de premier niveau (`win/session.rs`) ; segments en
>   cours jetés via `vad::discard_all_pending`.
> - Processus surveillant (`supervisor.rs`) : relance après un `abort()` de ggml-cuda ; marqueur
>   GPU par PID ; cuBLAS chargé en différé (`/DELAYLOAD`).
> - Fin de segment inachevée (`vocab::soften_unfinished_end`), coupe forcée sur micro-pause,
>   hallucinations « faibles » filtrées seulement sur segment suspect.
> - Jonction : même contrôle focalisé et aucune frappe / aucun clic de l'utilisateur depuis
>   (`win/userinput.rs`, crochets bas niveau qui ne font que compter).
> - Historique et `banc-perso.txt` dans `%LOCALAPPDATA%`.

---

## 1. Vue d'ensemble

```
             thread OS cpal (WASAPI partagé)
                      │  Vec<f32> entrelacé, fréquence native (souvent 48 kHz)
                      ▼  crossbeam bounded(64), try_send (jamais bloquant)
  ┌──────────── thread "sv-audio" (audio.rs + vad.rs) ─────────────┐
  │ mixage mono → rééchantillonnage 16 kHz (rubato) → Silero VAD   │
  │ → Segmenter (pause ≥ 500 ms ou durée max 18 s)                 │
  └────────────────────────────────────────────────────────────────┘
                      │ SpeechSegment  (crossbeam bounded(16))
                      ▼
  ┌──────────── thread "sv-engine" (engine.rs + vocab.rs) ─────────┐
  │ WhisperContext + WhisperState chargés UNE fois, réutilisés     │
  │ full() fr, initial_prompt = vocabulaire → nettoyage            │
  │ → remplacements → Transcript                                   │
  └────────────────────────────────────────────────────────────────┘
                      │ Transcript  (crossbeam unbounded)
                      ▼
  ┌──────────── thread "sv-output" (app.rs, appelle win/ + history)┐
  │ fenêtre au premier plan À CET INSTANT → jonction (espace)      │
  │ → injection SendInput Unicode → historique JSONL               │
  └────────────────────────────────────────────────────────────────┘
                      │ AppEvent::Output / Engine / Audio
                      ▼  crossbeam unbounded + réveil PostMessageW(WM_APP)
  ┌──────────── thread principal (ui/ + win/hotkeys + app.rs) ─────┐
  │ boucle de messages Win32 UNIQUE : tray-icon, menus muda,       │
  │ global-hotkey, bouton flottant, toasts, dialogues              │
  │ App = machine à états, seule propriétaire de Config/Vocab      │
  └────────────────────────────────────────────────────────────────┘
```

Principes :

- **Une seule boucle d'événements** : la boucle `GetMessageW` du thread principal. Pas de winit, pas d'eframe.
  `tray-icon`, `muda` et `global-hotkey` créent des fenêtres cachées sur le thread qui les instancie et
  n'ont besoin que d'une pompe de messages Win32 sur ce thread.
- **Les threads de travail ne touchent jamais à l'UI** : ils envoient des `AppEvent` via `EventSink`, qui pousse
  dans un canal puis réveille la boucle principale par `PostMessageW(hwnd_msg, WM_APP_WAKE)`.
- **Le chemin critique de latence ne passe pas par le thread UI** : audio → moteur → sortie sont reliés
  directement par canaux. L'UI n'est informée qu'après coup.
- **Pas de tokio.** Threads OS + `crossbeam-channel` (`select!` dans le moteur).

## 2. Choix techniques argumentés

### 2.1 Capture micro : `cpal 0.18.2` (WASAPI partagé)

- Retenu plutôt que `wasapi 0.26` : API multiplateforme stable, gère WASAPI partagé, énumération,
  configuration par défaut, et **la capture loopback** (flux d'entrée construit sur un périphérique de
  sortie — voir `cpal/src/host/wasapi/mod.rs`), ce qui sert la v2 réunion sans changer de crate.
  `wasapi` reste l'option de repli si on a besoin d'`IAudioClient3` (petits buffers) ou des
  notifications `IMMNotificationClient` natives.
- Format : on ouvre le périphérique avec `default_input_config()` (en pratique 48 kHz, f32, 1 ou 2 canaux) ;
  si le format d'échantillon n'est pas f32, conversion i16/u16 → f32 dans le callback.
  API 0.18 : `build_input_stream(config, data_cb, error_cb, timeout: Option<Duration>)`,
  `device.id()` (identifiant stable) et `device.description()` (nom affichable).
- Callback : mixage mono = moyenne des canaux, envoi d'un `Vec<f32>` par `try_send` (compteur de pertes si
  le canal est plein, jamais de blocage).
- **Rééchantillonnage vers 16 kHz : `rubato 0.16.2`** (déjà dans `Cargo.toml`, API `FftFixedIn`, MSRV 1.61)
  sur le thread `sv-audio`, jamais dans le callback. 48 kHz → 16 kHz est un rapport entier 3:1 :
  `FftFixedIn::<f32>::new(48_000, 16_000, 480, 2, 1)`. Si la fréquence native est déjà 16 kHz, pas de
  rééchantillonnage. (rubato 5.0.1 existe, API `audioadapter` différente ; migration non nécessaire au MVP.)
- Sélection du périphérique : `None` = périphérique par défaut de Windows (suivi dynamiquement, voir
  ci-dessous), `Some(DeviceId)` = périphérique choisi (page Dictée). La liste est
  rafraîchie à chaque ouverture du menu.
- **Micro débranché** (trois signaux, n'importe lequel suffit) :
  1. `error_callback` reçoit une erreur de type `ErrorKind::DeviceNotAvailable` ;
  2. aucun callback de données depuis 2 s alors que le flux est censé tourner (certains pilotes ne
     signalent rien) ;
  3. en mode « défaut », l'identifiant de `default_input_device()` change (vérifié toutes les 3 s pendant
     l'écoute) → on reconstruit le flux sur le nouveau périphérique par défaut, sans erreur.
  Cas 1 et 2 → `AudioEvent::DeviceLost`, l'icône passe en erreur, un toast « Micro débranché » s'affiche,
  et le thread audio retente l'ouverture toutes les 2 s tant que l'écoute est active. Le segment en cours
  est vidé (flush) avant.
- Accès refusé par la confidentialité Windows (échec de création du flux) → message explicite :
  « Accès au micro refusé : Paramètres > Confidentialité > Microphone > Autoriser les applications de bureau ».
- Écoute coupée = **flux détruit** (le micro est libéré, l'indicateur de confidentialité Windows s'éteint).
  Coût : ~100-300 ms à la réactivation (estimation), acceptable.

### 2.2 VAD : Silero via le VAD intégré de whisper.cpp (`whisper-rs::WhisperVadContext`)

Comparaison :

| | VAD whisper.cpp (`whisper_rs::WhisperVadContext`) | `voice_activity_detector 0.2.1` (ort) |
|---|---|---|
| Modèle | Silero v6.2.0 au format ggml (`ggml-silero-v6.2.0.bin`, 885 Ko, déjà dans `scripts/fetch-models.ps1`) | Silero v5 ONNX embarqué |
| Dépendances en plus | aucune (déjà lié via whisper-rs) | `ort =2.0.0-rc.10` + ONNX Runtime (binaire téléchargé au build) ; dernière version août 2025 |
| Streaming | **non natif** : `detect_speech()` réinitialise l'état LSTM à chaque appel (vérifié dans `whisper.cpp` 1.8.3 : `ggml_backend_buffer_clear(vctx->buffer, 0)`) | oui : `predict(chunk)` conserve l'état |
| Simplicité d'intégration | moyenne (fenêtre glissante à écrire) | bonne |

**Décision** : VAD de whisper.cpp, sur CPU (`WhisperVadContextParams::set_use_gpu(false)`, 1 thread),
derrière un trait `SpeechProb` pour pouvoir brancher `voice_activity_detector` si les mesures déçoivent.
Raison : pas de seconde pile d'inférence (ONNX Runtime) ni de risque de conflit de CRT/DLL dans le même
processus que ggml/CUDA, et même modèle Silero plus récent.

Adaptation au streaming (fenêtre glissante) : Silero travaille par trames de 512 échantillons (32 ms) à 16 kHz.
À chaque nouvelle trame, on appelle `detect_speech()` sur les **K dernières trames** (K = 16 → 0,5 s de
contexte pour « chauffer » le LSTM) et on retient `probabilities().last()`. Coût : K passes par trame,
soit ~500 passes/s ; à mesurer au lot 1 (objectif < 3 % d'un cœur). Si trop cher : K = 8, ou évaluation
toutes les 2 trames, ou bascule sur `voice_activity_detector`.
`whisper-rs` déclare `unsafe impl Send` pour `WhisperVadContext` ; on le crée de toute façon sur `sv-audio`.

Paramètres (machine à états maison dans `Segmenter`, inspirée de `silero-vad` `get_speech_timestamps`) :

| Paramètre | Défaut | Rôle |
|---|---|---|
| `threshold` | 0.50 | probabilité ≥ seuil → parole |
| `neg_threshold` | 0.35 | probabilité < seuil bas → silence (hystérésis) |
| `min_speech_ms` | 250 | segment plus court → ignoré (clics, toux) |
| `min_silence_ms` | 500 | pause qui clôt une phrase |
| `max_segment_ms` | 18 000 | coupe forcée ; on coupe au **point de plus faible probabilité des 2 dernières secondes** plutôt qu'au milieu d'un mot |
| `pre_pad_ms` | 200 | audio conservé avant le début détecté (anneau) |
| `post_pad_ms` | 150 | audio conservé après la fin (pris dans le silence déjà écoulé, sans attente supplémentaire) |

Le segment émis porte `speech_end_at` (instant du dernier échantillon voisé) et `detected_at` (instant où les
500 ms de silence sont atteintes = « pause détectée », point de départ du critère < 1 s).
Les segments de moins de 1 s sont complétés par des zéros jusqu'à 1,1 s dans le moteur (whisper.cpp
dégrade sous 1 s).

### 2.3 Moteur : `whisper-rs 0.16.0` (whisper.cpp 1.8.3), feature `cuda`

- Modèle GPU : `ggml-large-v3-turbo.bin` (f16, 1,6 Go) ; variantes `q8_0` (874 Mo) et `q5_0` (574 Mo)
  disponibles via `fetch-models.ps1 -Candidates`, à départager au banc (WER contre VRAM occupée — Florent
  utilise aussi ComfyUI sur la même carte). Modèle CPU de secours : `ggml-small-q5_1.bin`.
  Emplacement : `%LOCALAPPDATA%\Sooavoice\models\` (jamais dans le dépôt).
- Compilation CUDA : `scripts/env.ps1` pose déjà `CMAKE_CUDA_ARCHITECTURES=120` ; `whisper-rs-sys`
  transmet à CMake toute variable d'environnement `CMAKE_*`, `GGML_*` et `WHISPER_*` (vérifié dans son
  `build.rs`), ce qui limite la compilation à sm_120. Liaison : `cudart`, `cublas`, `cuda` (dynamique) →
  l'exe dépend de `cudart64_13.dll`, `cublas64_13.dll`, `cublasLt64_13.dll` (dans `CUDA\v13.1\bin\x64` ou
  `bin`). **Risque** : si ces DLL sont absentes du PATH, le processus ne démarre pas du tout (pas de
  bascule CPU possible). Parade : `scripts/build.ps1` copie ces DLL à côté de `sooavoice.exe` dans
  `target\release\`.
- Chargement unique : `WhisperContext::new_with_params(path, params)` avec `use_gpu(true)`,
  `flash_attn(true)`, `gpu_device(0)` ; **un seul `WhisperState`** créé par `create_state()` et réutilisé
  pour chaque segment (`state.full(params, &samples)`).
- `FullParams` par segment :
  `set_language(Some("fr"))`, `set_translate(false)`, `set_no_context(true)` (pas de report d'un segment à
  l'autre : évite les dérives), `set_single_segment(true)`, `set_no_timestamps(true)`,
  `set_suppress_blank(true)`, `set_suppress_nst(true)`, `set_temperature(0.0)`,
  `set_initial_prompt(&vocab.prompt)` si non vide, `set_n_threads(4)` sur GPU / `n_threads` du CPU sur CPU,
  impressions désactivées (`set_print_*` à false).
  Stratégie : `BeamSearch { beam_size: 5, patience: -1.0 }` sur GPU, `Greedy { best_of: 1 }` sur CPU.
  Le choix greedy/beam sur GPU est **à trancher au banc** (WER contre latence), réglable dans la config.
- Journalisation de whisper.cpp redirigée vers `tracing` : feature `tracing_backend` +
  `whisper_rs::install_logging_hooks()` au démarrage.
- Note de performance : whisper.cpp encode toujours une fenêtre de 30 s, quelle que soit la durée du segment ;
  le coût de l'encodeur est donc fixe par segment. `audio_ctx` réduit est un levier possible mais dégrade la
  précision : **désactivé** par défaut, à essayer au banc seulement si la latence GPU dépasse le budget.

Budget de latence visé (fin de pause → texte affiché, **estimations**) : file ~0 ms + inférence turbo GPU
pour 2-8 s d'audio 150-400 ms + post-traitement < 1 ms + injection 10-80 ms ⇒ ~0,2-0,5 s.
Sur CPU (`small-q5_1`) : probablement 1-3 s, le critère < 1 s n'est **pas** visé en mode secours.

### 2.4 Bascule GPU → CPU et indicateurs

Au démarrage (et sur « Réessayer la carte graphique ») :

1. Sonde NVML (`nvml-wrapper 0.13`, charge `nvml.dll` dynamiquement, aucun plantage si absent) :
   VRAM libre ≥ `min_free_vram_mb` (défaut 3000 pour f16, 2000 pour q8_0) ? Sinon → CPU, raison
   « VRAM insuffisante (x Mo libres) ».
2. `WhisperContext::new_with_params(.., use_gpu=true)` ; échec → CPU, raison « échec init CUDA ».
3. Segment de chauffe (1 s de silence) transcrit ; échec → CPU.

En fonctionnement :

- erreur de `full()` sur GPU → rechargement en CPU immédiat et retranscription du segment ;
- « GPU trop occupé » : si la médiane des 5 dernières inférences GPU dépasse `gpu_slow_ms` (défaut 2000 ms)
  → bascule CPU (le modèle CPU est chargé paresseusement puis gardé en mémoire, ~200 Mo de RAM) ;
- retour au GPU : entrée de menu « Réessayer la carte graphique » + tentative automatique toutes les 10 min quand
  l'écoute est inactive et que la VRAM libre le permet.

Événement `EngineEvent::Backend(BackendState)` → icône : cadre ambre « CPU de secours » sur l'icône de
zone de notification et sur le bouton flottant, infobulle « processeur : <motif> » (`BackendState::motif`, en mots simples ; le motif technique va au journal),
bandeau de l'Accueil.

**Risque non couvert au MVP** : une erreur CUDA fatale *pendant* le calcul (ex. VRAM prise par un autre
programme en cours d'inférence) fait appeler `abort()` à ggml, ce qui tue le processus. Parade légère : le
moteur écrit un marqueur `%LOCALAPPDATA%\Sooavoice\gpu-en-cours` autour de chaque inférence GPU ; s'il est
présent au démarrage suivant, on démarre en CPU avec un message. Isolation dans un processus séparé :
reportée (v2 si le cas se présente).

### 2.5 Injection de texte : `SendInput` + `KEYEVENTF_UNICODE` via `windows 0.62.2`

- Retenu plutôt qu'`enigo 0.6.1` : on n'a besoin que d'un appel ; on garde le contrôle du découpage, des
  sauts de ligne, des modificateurs et du diagnostic UIPI, sans dépendance supplémentaire.
- Chaque unité UTF-16 (accents, `’`, `«`, emojis via paires de substitution) → `INPUT_KEYBOARD`
  `{ wVk: 0, wScan: unit, dwFlags: KEYEVENTF_UNICODE }` puis la même avec `KEYEVENTF_KEYUP`.
  `\n` → `VK_RETURN` (bas/haut) sans `KEYEVENTF_UNICODE` ; `\t` → `VK_TAB`. Whisper ne produit normalement
  pas de saut de ligne ; `\r` est supprimé.
- Envoi par paquets de `chunk_chars` = 64 caractères (un seul `SendInput` par paquet, donc non entrelacé
  avec la frappe de l'utilisateur), 2 ms entre paquets ; réglable si une appli perd des caractères.
- **Avant d'injecter** : attendre que Ctrl, Alt, Maj et Win soient relâchés (`GetAsyncKeyState`, jusqu'à
  `modifier_wait_ms` = 1500 ms). Sinon les caractères deviendraient des raccourcis. Si toujours enfoncés :
  pas d'injection, texte copié dans le presse-papiers + toast.
- **UIPI** : `SendInput` vers une fenêtre d'un processus élevé échoue **silencieusement** (ni valeur de retour
  ni `GetLastError`, cf. documentation Microsoft). On vérifie donc avant : PID de la fenêtre au premier plan
  (`GetWindowThreadProcessId`) → `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` → `TokenElevation`.
  Cible élevée et nous non → `InjectOutcome::BlockedElevated` : texte placé dans le presse-papiers (sans
  restauration) + toast « Fenêtre administrateur : texte copié, collez avec Ctrl+V ». Écran verrouillé /
  bureau sécurisé : `SendInput` renvoie 0 → `Failed`.
- Mode presse-papiers (`InjectMode::Clipboard`, ou `Auto` au-delà de `paste_threshold_chars` = 400) :
  sauvegarde → écriture → Ctrl+V simulé → **attente 300 ms** (l'appli lit le presse-papiers en asynchrone) →
  restauration seulement si `GetClipboardSequenceNumber()` n'a pas bougé depuis notre écriture. Défaut :
  `Unicode` (plus fiable, pas de course avec le presse-papiers).
- Espace entre phrases : voir `vocab::join_with_previous` (§4.3). Décidé par le thread de sortie, qui connaît la
  fenêtre cible au moment de l'injection.

### 2.6 Presse-papiers et capture de la sélection : `clipboard-win 5.4.3`

- `clipboard-win` plutôt qu'`arboard 3.7` : accès brut à tous les formats (`raw::get_vec`, `EnumFormats`),
  nécessaire pour une sauvegarde/restauration fidèle ; spécifique Windows, sans dépendance lourde.
- Sauvegarde : tous les formats basés sur HGLOBAL (texte, `CF_DIB`/`CF_DIBV5`, HTML, RTF, formats
  enregistrés) ; on ignore les formats à handle GDI (`CF_BITMAP`, `CF_ENHMETAFILE`, `CF_METAFILEPICT`,
  `CF_PALETTE`, `CF_OWNERDISPLAY`, `CF_DSP*`) — `CF_DIB` couvre les images. Taille max sauvegardée : 64 Mo.
- Chaque écriture de Sooavoice ajoute les formats `ExcludeClipboardContentFromMonitorProcessing` et
  `CanIncludeInClipboardHistory` = 0 pour que ni l'historique Win+V ni la synchro cloud ne gardent les
  dictées ou les sélections capturées.
- Capture de la sélection (raccourci « ajouter un mot ») :
  1. attendre le relâchement des modificateurs du raccourci (sinon Ctrl+C devient Ctrl+Alt+C) ;
  2. sauvegarder le presse-papiers, noter le numéro de séquence ;
  3. simuler Ctrl+C (`VK_CONTROL` bas, `C` bas/haut, `VK_CONTROL` haut) ;
  4. sonder le numéro de séquence jusqu'à 400 ms ; inchangé → `Ok(None)` (rien de sélectionné) ;
  5. lire `CF_UNICODETEXT`, restaurer la sauvegarde.
  Validation côté App : trim, 1 à 5 mots, ≤ 60 caractères, sinon toast « Sélection trop longue ».

### 2.7 Raccourcis globaux : `global-hotkey 0.9.0`

- `GlobalHotKeyManager::new()` sur le thread principal ; `HotKey::from_str("Ctrl+Alt+Space")` (syntaxe
  `Mod+Mod+Touche`, vérifiée dans `parse_hotkey`). Événements via `GlobalHotKeyEvent::set_event_handler`,
  on ne garde que `HotKeyState::Pressed`.
- Défauts : bascule écoute `Ctrl+Alt+Space`, ajout de la sélection au vocabulaire `Ctrl+Alt+M`.
- **Piège AZERTY** : sous Windows, Ctrl+Alt = AltGr. Un raccourci Ctrl+Alt+E volerait `€`, Ctrl+Alt+0 volerait
  `@`, etc. Le dialogue de configuration refuse les touches produisant un caractère AltGr sur la disposition
  active (test via `ToUnicodeEx` avec Ctrl+Alt) et affiche pourquoi.
- Échec d'enregistrement (raccourci déjà pris par une autre appli) → erreur affichée dans le dialogue / toast,
  l'ancien raccourci est conservé.

### 2.8 Zone de notification : `tray-icon 0.24.2` (menus `muda 0.19`, réexporté en `tray_icon::menu`)

- **Version contrainte par rustc 1.89** : `tray-icon 0.26` / `muda 0.21` exigent rustc 1.90. On prend 0.24.2
  et on utilise `tray_icon::menu::*` (pas de dépendance directe à `muda`, pour éviter deux versions).
- `TrayIconBuilder::new().with_icon(..).with_tooltip(..).with_menu(..).with_menu_on_left_click(false)` ;
  clic gauche (`TrayIconEvent::Click { button: Left, button_state: Up, .. }`) = bascule de l'écoute.
- Icônes générées en code (`Icon::from_rgba`, taille système), charte Sooatek : tuile aux coins arrondis portant le « s » du logo Sooatek en blanc (glyphe extrait de
  `assets/ui/wordmark-40`), dessinée à la taille système (`SM_CXSMICON`) : bleu nuit barré = coupé,
  ardoise barrée = modèle en chargement, vert = écoute, bleu Sooatek = transcription, rouge = erreur,
  cadre ambre = CPU de secours (cumulable).
- Menu clic droit : `tray::lignes(&MenuState)` décrit les lignes, un test les compte par situation.
  ```
  Réessayer la carte graphique | Réessayer la transcription   (seulement s'il y a lieu, hors réunion)
  ─────────
  Ouvrir Sooavoice                      (en gras)
  ─────────
  ☑ Micro coupé
  ☐ Dictée                              Ctrl+Alt+Espace      (grisé en réunion)
  ☐ Mode pilote                         Ctrl+Alt+Maj+O       (grisé en réunion)
  ─────────
  Démarrer une réunion                  Ctrl+Alt+Maj+R
    | Arrêter la réunion + Mettre en pause | Compte rendu en préparation… | Nommer les intervenants…
  Ajouter un mot…
  ─────────
  Réglages ▸                            (seulement si la grande fenêtre ne peut pas s'ouvrir)
  ─────────
  Quitter
  ```
  Les `MenuId` sont des chaînes fixes (`"toggle"`, `"add_word"`, `"device:<id>"`…) traduites en `MenuAction`
  par `ui::tray` via `MenuEvent::set_event_handler`.
- Pas de notifications système (tray-icon ne les gère pas sous Windows ; les toasts WinRT exigent un AUMID) :
  on utilise `ui::toast`, une petite fenêtre maison non activante.

### 2.9 Bouton flottant : fenêtre Win32 native (crate `windows`)

- Pas d'egui/eframe : `eframe 0.33.3` est la dernière version compatible rustc 1.89 (0.37 exige 1.95),
  apporte un rendu OpenGL/wgpu et une seconde boucle d'événements (winit), et rend `WS_EX_NOACTIVATE`
  difficile à garantir. Une fenêtre « layered » de 48×48 suffit.
- Création : `CreateWindowExW` avec `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED`,
  style `WS_POPUP`. Rendu : DIB 32 bits ARGB prémultiplié dessiné en Rust (tuile Sooatek « s » à l'état
  couleur, ombre douce), poussé par `UpdateLayeredWindow` (transparence par pixel, anti-crénelage maison).
- **Jamais de focus** : `WM_MOUSEACTIVATE` → `MA_NOACTIVATE` ; affichage par `ShowWindow(SW_SHOWNOACTIVATE)`
  et `SetWindowPos(.., SWP_NOACTIVATE)` uniquement ; pas de glisser par `HTCAPTION` (qui peut activer) :
  déplacement manuel (`WM_LBUTTONDOWN` + `SetCapture`, `WM_MOUSEMOVE`, `WM_LBUTTONUP` + `ReleaseCapture`).
  Seuil de 4 px : en dessous = clic (`FloatEvent::Clicked`), au-dessus = glisser (`FloatEvent::Moved` au
  relâchement, position sauvegardée dans la config).
- Clic droit → `FloatEvent::ContextMenu` : l'App affiche le menu du tray à cet endroit
  (`Menu::show_context_menu_for_hwnd`). **Limite connue** : un menu contextuel Win32 exige que sa fenêtre
  passe au premier plan ; le focus de l'appli cible est donc perdu après usage du menu (comme pour le menu
  du tray). Le clic gauche, lui, ne prend jamais le focus.
- DPI : processus `PerMonitorV2` (manifeste) ; taille 48 px × facteur DPI ; au démarrage, si la position
  sauvegardée n'est sur aucun écran (`MonitorFromPoint(.., MONITOR_DEFAULTTONULL)`), retour en bas à droite
  de l'écran principal.
- Masquable : Réglages, « Bouton flottant » ; l'état est persistant.

### 2.10 Dialogues (ajout de mot, remplacements, historique, raccourcis)

Fenêtres Win32 non modales créées sur le thread principal (contrôles `EDIT`, `LISTBOX`, `BUTTON`, police
système, Common Controls v6 via le manifeste). Elles prennent le focus, ce qui est voulu (l'utilisateur les
ouvre pour taper). La boucle principale appelle `IsDialogMessageW` pour chaque dialogue ouvert (Tab, Entrée,
Échap). Un seul exemplaire de chaque dialogue à la fois (réactivé s'il est déjà ouvert). Les résultats
repartent vers l'App en `AppEvent::Dialog(DialogResult)`.

- Ajouter un mot : un champ, OK/Annuler.
- Remplacements : liste « mal transcrit → bonne forme », deux champs + Ajouter, Supprimer la ligne choisie.
- Historique : lecture seule, 200 dernières entrées (date, heure, appli, texte), bouton « Copier »,
  bouton « Ouvrir le dossier ».
- Raccourcis : deux champs texte (`Ctrl+Alt+Space`), validés par `HotKey::from_str` + test AltGr.

### 2.11 Configuration, données, historique, logs, instance unique, démarrage auto

| Élément | Choix | Emplacement |
|---|---|---|
| Configuration | TOML (`toml 1.1.8`, `serde`), écriture atomique (fichier `.tmp` puis `MoveFileExW` remplaçant) ; champ manquant → défaut (`#[serde(default)]`) ; fichier illisible → renommé `config.toml.invalide-<date>` + défauts + toast | `%APPDATA%\Sooavoice\config.toml` |
| Vocabulaire | texte brut, un mot ou nom par ligne, `#` = commentaire (éditable à la main) | `%APPDATA%\Sooavoice\vocabulaire.txt` |
| Remplacements | TOML, `[[remplacement]] de = "soatek" vers = "Sooatek"` | `%APPDATA%\Sooavoice\remplacements.toml` |
| Historique | JSON Lines (`serde_json`), **un fichier par jour** ; purge = suppression des fichiers de plus de 30 jours au démarrage puis toutes les heures ; pas de SQLite (inutile pour ce volume et évite une dépendance C) | `%APPDATA%\Sooavoice\historique\AAAA-MM-JJ.jsonl` |
| Modèles | téléchargés par `scripts/fetch-models.ps1` | `%LOCALAPPDATA%\Sooavoice\models\` |
| Logs | `tracing` + `tracing-appender` rotation quotidienne, 7 fichiers max ; **le texte dicté n'est jamais journalisé** (seulement longueurs, latences, appli cible) sauf `log_text = true` | `%LOCALAPPDATA%\Sooavoice\logs\` |
| Enregistrements du banc | WAV + JSON par session de banc (seul cas où de l'audio est conservé, à la demande explicite) | `%LOCALAPPDATA%\Sooavoice\banc\<horodatage>\` |
| Instance unique | mutex nommé `Local\Sooavoice.Instance` (`CreateMutexW` + `ERROR_ALREADY_EXISTS`) ; la 2e instance poste `WM_APP_SECOND_INSTANCE` à la fenêtre de messages de la 1re (classe `SooavoiceMsgWindow`, `FindWindowExW(HWND_MESSAGE, ..)`) qui affiche un toast « Sooavoice tourne déjà », puis quitte | — |
| Démarrage avec Windows | valeur `Sooavoice` = `"C:\…\sooavoice.exe" --autostart` sous `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (`winreg 0.56`) ; « activé » = valeur présente ET non désactivée dans `HKCU\…\Explorer\StartupApproved\Run` (octet 0 ≠ 3, cas d'une désactivation via le Gestionnaire des tâches). Écoute toujours coupée au démarrage | registre utilisateur |

Les chemins viennent de `%APPDATA%` / `%LOCALAPPDATA%` (variables d'environnement, repli
`SHGetKnownFolderPath`). Aucun nom de client n'est jamais écrit dans le dépôt : tout ce qui est
personnel vit dans ces dossiers.

### 2.12 Commande vocale « Sooa colle » et écran Synergy (ajout après le MVP)

- `src/voicecmd.rs` (pur, testé) : un segment est la commande s'il ne contient qu'elle — au plus
  3 mots après normalisation (minuscules, sans accents ni ponctuation), forme compacte =
  <appel> + <verbe>, verbe ∈ {colle, colles, col, coll, cole, kolle…}, appel ∈ transcriptions
  connues de « Sooa » (sooa, soa, soua, swa, sowa…) ou à distance d'édition 1 d'entre elles s'il
  commence par « s », a 3 à 6 lettres et n'est pas un mot courant (soi, son, sous, sol…). Plus
  les variantes exactes de `[commands] paste_variants`. Refusé aussi si le segment est coupé de
  force ou suit un segment coupé de force (pas « après une pause »).
- `app::deliver` : avant toute frappe, `PasteCtx::is_command` ; si oui, `run_paste_command` —
  détection de l'écran, `inject::paste_shortcut` (Ctrl+V par `ctrl_combo`, codes VK et non
  `KEYEVENTF_UNICODE`, presse-papiers jamais touché), historique « [Sooa colle] → écran »,
  bulle `AppEvent::Notify` en cas d'échec ; la jonction de la phrase suivante est remise à zéro.
- `src/win/synergy.rs` : `active_screen() -> Detection { screen: ActiveScreen, source }`
  (`ActiveScreen { Local, Remote(nom) }` dans `types.rs`, réutilisable en v1.1). Signal principal :
  fenêtre `SynergyDesk` (classe « …Desk ») du processus `synergy-core.exe`, visible 1×1 au centre
  de l'écran principal ⇔ curseur sur une autre machine. Replis : journaux `synergy-daemon.log`
  (Program Files) et `synergy.log` (ProgramData), retenus s'ils sont écrits depuis le lancement du
  serveur (sinon le démarrage de Windows), ligne la plus récente gagnante ; puis curseur caché au
  centre. Nom distant : journal, sinon bord de sortie du curseur (thread `sv-screen`, une lecture
  de `GetCursorPos` toutes les 100 ms) croisé avec les liens de `synergy.conf`. Lecture seule des
  fichiers de Synergy.

### 2.13 Relais vers les autres machines de Synergy (ajout du 02/11/2026)

Constat (journal du 02/11/2026 06:13) : 4 phrases dictées curseur sur le portable sont arrivées
dans Windows Terminal sur le PC fixe. `app::deliver` ne regardait pas l'écran Synergy, et Synergy
ne relaie pas les frappes simulées. Correctifs :

- `app::deliver` appelle `synergy::active_screen()` avant toute frappe ; `route()` (pure, testée)
  → `Local` (frappe), `Relay(écran)` (relais appairé) ou `CopyOnly(écran)` (presse-papiers, phrases
  cumulées pour un même écran, bulle). Jamais de frappe locale si l'écran est distant ;
  `inject::paste_shortcut` refuse aussi un écran distant (« Sooa colle » passe par le relais).
- Garde des terminaux : `foreground::is_terminal` (exécutable ou classe de fenêtre),
  `inject::terminal_refusal`, `NotTypedReason::Terminal` ; `injection.allow_terminals = false`.
- Workspace Cargo : `crates/sooavoice-proto` (commun, std seulement : `code` secret 128 bits et
  code Crockford base 32 avec contrôle ; `crypto` HKDF-SHA256, HMAC-SHA256, ChaCha20-Poly1305,
  compteurs ; `msg` JSON lignes ; `net` client, serveur, découverte UDP) et
  `crates/sooavoice-relais` (binaire Linux : X11 par x11rb pour la fenêtre active, WM_CLASS,
  _NET_WM_PID et l'inactivité MIT-SCREEN-SAVER ; frappe `xdotool type --clearmodifiers` ;
  presse-papiers xclip ; verrouillage logind ; notifications notify-send ; secret en 0600).
- Poignée de main : hello (identifiant d'appairage public + nonce client) → server_hello (nonce
  relais, identité, HMAC) → auth (HMAC client). Clés de session HKDF(secret, nonces) par sens ;
  trames `{n, ct, mac}` : chiffré ChaCha20-Poly1305 puis HMAC-SHA256 ; compteur strict.
  Requêtes `text` (+ variante `joined` avec espace de jonction calculée par le PC fixe, choisie par
  le relais si son curseur n'a pas bougé), `paste`, `ping` ; réponses `ack` puis `done`.
- `src/relay.rs` (PC fixe) : `RelayHub` (une connexion par relais, renouvelée après 20 s
  d'inactivité, budget 500 ms jusqu'à l'accusé, rediscovery UDP si l'adresse a changé →
  `RelayEvent::AddressChanged` → config), DPAPI (`CryptProtectData`, entropie propre) pour
  `[[relays]] key`, `resolve_screen` (nom d'écran du relais : saisi, annoncé, suffixe myId, nom
  d'hôte), `spawn_pair_search` (dialogue « Appairer une machine Linux »).
- Historique : champ `dest` (« → écran X : envoyé au relais (tapé) » / « : copié »).

### 2.14 Commandes vocales « Sooaclean » / « Sooaclean full » (ajout après le MVP)

- `src/voicecmd.rs` : `CleanCommand::matches -> Option<CleanKind { Words, All }>` (même méthode
  que « Sooa colle », 4 mots au plus, verbe ∈ {clean, cline, clin, kleen…}, suffixe full ∈ {full,
  ful, foule, fool, foul}, « client » seulement avec un appel exact) ; `enum Command { Paste,
  Clean { words }, CleanAll }` sérialisable (`{"type":"clean","words":5}`) pour le relais.
- `src/erase.rs` (pur, testé) : `TypedBuffer` = texte exact tapé ou collé dans un
  `TypingContext { hwnd, focus, input_seq, epoch }` (`input_seq` = `userinput::strict_seq`, qui
  compte AUSSI les raccourcis Ctrl/Alt/Win ; `epoch` = numéro de mise en route de l'écoute).
  `plan(text, Words(n) | All)` → octets gardés, nombre de Retour arrière (un par groupe : base +
  marques combinantes, ZWJ, sélecteurs, couleurs de peau, drapeaux — jamais plus qu'une
  application n'efface), mots effacés.
- `app::deliver` : `CleanCtx::command` (vu pour chaque segment, suivi des coupes forcées), puis
  `run_clean_command` : écran Synergy distant → refus ; `inject::erase_guards` (mêmes refus que la
  dictée) ; tampon valable dans le contexte actuel, sinon refus (ou repli Ctrl+Retour arrière si
  configuré) ; `inject::send_backspaces` par paquets (fenêtre et modificateurs vérifiés entre
  deux) ; tampon tronqué et `LastInjection` recalculée (jonction de la phrase suivante). Après
  chaque phrase tapée, `CleanCtx::after_delivery` ajoute le texte envoyé au tampon (ou le vide si
  la phrase n'est pas passée entièrement ou si l'utilisateur a tapé pendant).
- Écran Synergy distant : `RelayHub::send_erase` → requêtes `erase` / `erase_all` du protocole ;
  le tampon vit côté Linux (`sooavoice-relais`, contexte = fenêtre X11 active + inactivité X11 +
  numéro d'écoute `epoch`), calcul commun `sooavoice_proto::erase` (voir NOTES-MODULES).

### 2.15 Terminaux autorisés et disposition du clavier du relais

- `injection.allow_terminals = true` (défaut false) : texte tapé dans les terminaux, jamais de
  touche Entrée (`inject::terminal_safe`), collage Maj+Inser (Ctrl+Maj+V côté relais).
- Relais : frappe `xdotool type` seulement si chaque caractère est dans le groupe XKB actif
  (`keymap.rs`), sinon collage avec restauration du presse-papiers.

### 2.16 Mode pilote (ajout du 17/12/2026, spec `docs/superpowers/specs/2026-12-17-mode-pilote-design.md`)

- **Trois états exclusifs** `types::Mode` : `Coupe`, `Dictee`, `Pilote` (`App::set_mode`, seul
  point d'entrée ; `after_toggle` / `after_pilot_toggle` testés). Raccourci `[pilot] hotkey`
  (défaut Ctrl+Alt+Maj+O, repli Ctrl+Alt+Maj+F8), menu à trois coches.
- **Marquage à la capture** : `vad::set_pilot_capture` (drapeau atomique) est lu par le
  `Segmenter` au **début** de la parole ; le segment puis le `Transcript` portent `pilot`. Une
  phrase commencée en pilote reste un ordre même si l'état change pendant sa transcription.
- **Aiguillage** dans `app::deliver` : `t.pilot` → `PilotHandle::utterance` (jamais tapé) ;
  pendant une tâche du pilote, une phrase de dictée n'est pas tapée (historique « non tapée »).
- **Réponses à voix haute** (`voix.rs`, fil `sv-voix`) : le pilote émet `PilotEvent::Dire` /
  `Taire`, l'App filtre (`pilot/parole.rs`) et se tait en réunion ou session verrouillée. Le
  `Segmenter` est sourd tant que `voix::poignee().parle()` (sauf touche maintenue et réunion) ;
  `win/ptt.rs` coupe la voix avant la capture ; la voix attend `vad::user_speaking()`, 10 s au plus.
- **`src/pilot/`** : fil `sv-pilote` (boucle `select!`, tic 100 ms) qui possède la tâche.
  - `quick.rs` : ordres simples sur la phrase **entière** normalisée (touches `SendInput`, molette,
    `ShellExecuteW` pour « ouvre X », recherche du menu Démarrer en repli), sous `INPUT_LOCK`.
  - `freefall.rs` : enfant `python -I -B -X utf8 -m freefall.cli run --live --yes-live …`
    (`CREATE_NO_WINDOW`, stdio en tubes, fils de lecture UTF-8), découpe en lignes avec la
    question `[confirm] … [y/N]` sans fin de ligne, lecture de `result: <statut> …`, réponse `y`/`n`
    sur stdin. Codes : 0 / 1 / 2 (refus, motif sur stderr) / 130.
  - `magnitude.rs` : prêt = `status.json` du superviseur (s'il est frais) + `GET /health`
    (`Ready`) + `GET /inference/v1/models` non vide, HTTP/1.1 minimal en `std` ; sinon
    `schtasks /Run` de la tâche du superviseur (au plus toutes les 2 min).
  - `mod.rs` : `classify` (mots de contrôle `voicecmd::PilotWords` : Ajanony / Eny / Tsia, puis
    ordre simple, puis tâche), une tâche à la fois, arrêt = Échap ×2 puis `TerminateProcess`
    après `stop_grace_s`, réponse « n » d'office après `confirm_timeout_s` (avant les 60 s de
    Freefall), bulles et `PilotEvent` vers l'App (phase → icône violette, point ambre, cadre).
  - Trait `Desktop` : le vrai bureau, ou un enregistreur pour les tests / `pilote-essai
    --sans-action`. Tests de bout en bout avec `testdata/faux-freefall.ps1`.
- Sortie du mode pilote, verrouillage, erreur audio, moteur indisponible, réunion : la tâche est
  arrêtée. Limite : pas d'objet Job, un plantage de Sooavoice laisse Freefall finir seul sa tâche
  (bornée par `--max-turns`).

### 2.17 Mode pilote : cerveau Claude, constats et verrous (état du 18/12/2026)

Le § 2.16 décrit le premier pilote (Freefall seul). Depuis, `[pilot] cerveau = "claude"` est le
défaut, et cinq lots ont été fusionnés (canal, verrou, lecture, fenêtres, outils). Le code fait foi.

**Règle de conception : la confiance.** Rien n'est annoncé « fait » sur la foi d'un appel sans
erreur. Chaque action rend trois degrés : fait et constaté ; fait, non vérifié ; échec. Les types
portent ce degré (`quick::Effet { verifie, note }`, `arrange::Outcome { verified }`,
`PilotEvent::Resultat { ok, verifie, note }`), et il descend jusqu'au code de sortie des
sous-commandes et jusqu'à la consigne de Claude.

- **Aiguillage** (`pilot/mod.rs`, `classify_with` puis `to_claude`) : mot de contrôle ; ordre
  simple, rangement ou délégation à ChatGPT, exécutés par l'exe ; tout le reste, dont « ouvre
  <nom inconnu> » et les tournures de question, va à la conversation Claude. « Freefall, … » reste
  une tâche Freefall, sauf pour envoyer, payer ou supprimer.
- **Conversation Claude** (`pilot/claude.rs`) : une session Claude Code permanente dans Windows
  Terminal, dossier `%USERPROFILE%\ClaudePilote`, lancée avec `--dangerously-skip-permissions`,
  `--disallowedTools AskUserQuestion`, la consigne `pilot/consigne_claude.md` (jetons `{exe}` et
  `{pc_md}`) et un fichier de réglages (`reglages.json`) dans `%LOCALAPPDATA%\Sooavoice\pilote\claude`.
  Les demandes sont écrites dans sa console par un processus auxiliaire (`claude-ecrire`) ; un hook
  `Stop` (`claude-reponse`) dépose chaque réponse pour la bulle et la voix. Une conversation ouverte
  avant une mise à jour garde son ancienne consigne (`Session::perimee`, bulle). Le `CLAUDE.md` du
  dossier (`delegate::claude_md`) reprend l'essentiel de la consigne, qui l'emporte sur lui ; sa
  première ligne est un marqueur (version, empreinte FNV-1a du reste). `ensure_default_dir` le
  remplace tant qu'il est resté tel que Sooavoice l'a écrit (`md_a_remplacer` : marqueur dont
  l'empreinte est celle du texte et dont la version ne dépasse pas `MD_VERSION`, ou copie exacte d'un ancien texte généré, `MD_ANCIENNES_REGLES`) ;
  un fichier modifié par l'utilisateur n'est jamais réécrit. Les onglets « Claude, … » partent
  avec `reglages-verrou.json` (`delegate::wt_args`, `--settings`) : même hook `claude-verrou`,
  sans la consigne ni le hook `Stop` ; le `CLAUDE.md` n'y est qu'un rappel, et seulement dans le
  dossier par défaut.
- **Ouvertures constatées** (`pilot/quick.rs`) : après le lancement, `constate` compare les
  fenêtres d'avant et d'après (`Attendu::Programme` ou `Navigateur`), 5 s au plus. Fenêtre venue
  devant sans être reconnue : `Ok` non vérifié avec une note (`WINDOW_UNRECOGNISED`). Fenêtre
  reconnue par son titre seul et non par son exécutable : une preuve seulement si elle est
  nouvelle ou venue devant après l'ordre ; déjà ouverte et restée à sa place (titre changé ou
  non), `Ok` non vérifié après `UNRECOGNISED_WAIT`, sans activation (`note_non_reconnue` :
  `WINDOW_ALREADY_NAMED` devant, `WINDOW_BEHIND_NAMED` derrière). Le profil Chrome d'une fenêtre ne se
  lit pas (`PROFILE_UNVERIFIABLE`). « Ouvre X et … » : X est ouvert d'abord, puis Claude reçoit la
  phrase précédée d'une note entre crochets (`note_prefixe`, `note_prefixe_echec`).
- **Rangement constaté** (`pilot/arrange/`) : `plan_effect` relit chaque fenêtre après le placement
  (`SlotState`, tolérance `PLACE_TOLERANCE` = 8 px) ; l'annulation est relue aussi, et son message
  dit ce qu'elle ne défait pas (`win::Ajouts` : onglets détachés, programmes lancés). La fenêtre de
  la conversation du pilote est marquée (`mark_pilot_session`, sous-commande cachée
  `console-fenetre`) pour départager « le terminal ».
- **ChatGPT** (`pilot/chatgpt.rs`, `pilot/delegate.rs`) : écriture dans l'application par UI
  Automation, envoi prouvé deux fois (zone vidée, puis demande visible ou réponse commencée),
  lecture de la réponse (`read_reply_until`, 120 s au plus, fil `sv-lecture`) ; une fenêtre lue en
  partie (`MAX_NOEUDS`, `MAX_PROFONDEUR`) donne l'erreur `TROP_LONGUE`, jamais un texte ; le
  journal en garde la cause (champ `coupe` : nombre ou profondeur). Nouvelle
  conversation : le vide après Ctrl+Maj+O n'est une preuve que si des messages étaient reconnus
  avant (`messages_visibles`, `new_conversation`) ; sinon la demande part et la bulle porte la
  réserve (`delegate::reserve_chatgpt`). « … et lis-moi la
  réponse » (`delegate::read_aloud`) la fait lire en entier ; `pilote-ordre --lire` l'imprime pour
  Claude.
- **Voix** (`voix.rs`, `pilot/parole.rs`) : première ligne de la réponse (300 caractères) et
  question finale ; bloc `[lire]` … `[/lire]` dit en entier (`parole::dits`, `LECTURE_MAX` = 4000),
  comme la réponse de ChatGPT (`PilotEvent::Lire`). `parole::lecture` dit en dernière phrase que
  du code (lignes, ou morceau entre accents graves qui ne se prononce pas), un tableau ou une
  adresse web, avec ou sans protocole, a été retiré (`PARTIE_A_L_ECRAN`).
- **Outils pour Claude** (`pilot/outils/`) : `pilote-ecran` (état en texte, capture PNG),
  `pilote-ui` (UI Automation : lire, cliquer, écrire, attendre ; ni souris ni clavier simulés),
  `pilote-fichier` (recherche par le nom, ouverture constatée, terminaux écartés de la preuve).
  `pilote-ui cliquer` : témoin de 1,5 s avant le geste (`ATTENTE_TEMOIN`), et `constat` ne compte
  le contenu changé de la fenêtre que pour appuyer une autre preuve ; `cliquer` et `ecrire`
  refusent une fenêtre désignée à égalité (`Choisie::rivales`, code 2). Codes communs : 0 fait et
  constaté, 1 échec ou effet non constaté, 2 ambigu ou introuvable, 3 refusé. `pilote-ordre` : 0 parti (ligne
  « vérifié : oui|non »), 1 échec, 2 non reconnu ou nom inconnu ; le code vient de
  `PilotEvent::Resultat`, jamais du texte d'une bulle.
- **Canal local** (`pilot/canal.rs`) : tube nommé `\\.\pipe\sooavoice-pilote-<SID>-<session Windows>` servi par
  l'application (utilisateur courant seul, clients distants refusés, une ligne JSON par message).
  Requêtes : `essai` (phrase injectée dans le vrai pilote, événements renvoyés), `accord`, `connu`,
  `memoire_ecrire` / `memoire_lire`, `outil`, `reponse`. `pilote-essai` s'en sert pour passer par la
  voie réelle (codes 0, 1, 3 délai, 4 application absente) ; `--local`, `--faux` et `--sans-action`
  gardent un pilote propre à la commande (`Origine::Local`).
- **Accord vocal** (`Worker::accord_demande`, `accord_tick`, `accord_phrase`) : la voix est tue, la
  question est dite mot pour mot (`PilotEvent::QuestionAccord`), et un oui ne
  compte que venu du micro, touche maintenue ou phrase entière du mode pilote, parole commencée
  après le début réel de la question. Refus sans question possible (`muet` : réunion, session
  verrouillée, voix coupée, aucune touche), pilote pris (`occupe`), sans réponse (`delai`), autre
  phrase dite. Un oui d'`Origine::Essai` ne vaut jamais accord.
- **Verrous** (`pilot/verrou.rs`) : `classer(outil, entrée, contexte)` rend `Libre`, `Accord`
  (paiement, suppression définitive, envoi à un destinataire non confirmé) ou `Refus { motif }` ;
  `noter` suit les onglets du navigateur d'un appel à l'autre. Fonctions pures, sans effet.
  Elles sont appelées par la sous-commande `claude-verrou` (`pilot/verrou_hook.rs`), hook
  `PreToolUse` de tous les outils (et `PostToolUse` / `PostToolUseFailure` des outils du
  navigateur) posé par `claude::settings_json` pour la conversation permanente et par
  `claude::reglages_du_verrou` pour les onglets « Claude, … ». Libre : sortie 0 sans rien écrire
  (une dizaine de millisecondes). Accord : demandé à l'application par le canal ; seul un oui
  réel laisse passer. Refus, erreur interne, entrée illisible, application absente quand un
  accord est requis : l'appel est refusé, motif précédé de « Verrou Sooavoice : ». Le hook lit
  le disque (scripts lancés, fichiers vidés, liens) et relève le programme au premier plan ; le
  client du canal vérifie que le tube est servi par le même exe. Le test
  `lancement_de_la_session` lie la consigne aux réglages.
  Les limites du classement (analyse lexicale, listes de formes connues, Freefall non vu) sont en
  tête de `verrou.rs`. `pilote-ui cliquer` a son propre verrou (`outils::geste_verrouille_dans`),
  qui demande l'accord par le même canal (`outils::demander_accord`).
- **Mesure des délais** : une ligne `pilote : phrase traitée` par phrase (`Worker::traitee`) :
  décision, origine, `detection_ms`, `transcription_ms`, `attente_ms`, `action_ms`, `total_ms`.
  Jamais le texte des demandes, des questions ni des réponses dans le journal.

Non vérifié sur un vrai bureau à la date de ce texte : la capture et le parcours UI Automation des
outils, la lecture de la fenêtre de ChatGPT, le processus `console-fenetre`, la détection du début
et de la fin de la question d'un accord sur la vraie voix. Les rapports des lots le détaillent.

### 2.18 Ce que l'application mobile exigera

- Un canal d'accord à distance : le oui d'un verrou ne peut plus venir du micro du PC.
- Les questions et les réponses hors de la voix locale (texte, ou voix du téléphone).
- La reprise d'une demande sans écran : état et résultat lisibles sans voir le bureau.
- L'état « session verrouillée » : ce qui reste possible, ce qui est refusé, et le dire.
- Un journal consultable de ce qui a été fait et de ce qui a été vérifié.

### 2.19 Mode pilote : la souris de Claude (état du 21/12/2026, spec `docs/superpowers/specs/2026-12-21-pilote-souris-voix-design.md`)

`pilote-souris` donne à Claude un vrai geste de souris (clic, double clic, clic droit, survol,
défilement) sous le même verrou que `pilote-ui cliquer`. Le contrat, ses lots et leurs écarts font
foi ; ce paragraphe en donne la carte. Phase 2 (ordres vocaux directs, moteur sans impression,
trait `Bureau`) : pas commencée.

- **Gestes** (`src/win/souris.rs`) : `geste(x, y, Geste, remettre_curseur) -> Result<Envoye, String>`,
  un seul `SendInput` par geste (déplacement absolu sur le bureau virtuel, appui, relâchement ;
  double clic en un lot ; bouton secondaire selon `SM_SWAPBUTTON`), `Molette(n)` bornée à −15..=15.
  `Envoye` remet le curseur à sa destruction (même sur une erreur ou un panic) ou par
  `remettre()` après le constat ; relâchement renvoyé si le lot part en partie. Mutex
  `Local\sooavoice-souris` (`MUTEX_SOURIS`, `Verrou`) pris par `geste` et par la commande.
  `pilote-ui pointer` passe par `geste_sans_verrou` (comportement inchangé).
- **Commande** (`src/pilot/outils/souris/`) : `mod.rs` (arguments `SourisArgs`, contrôles dans
  l'ordre du contrat, sortie `Sortie` imprimée à la fin : fenêtre, cible, ligne `geste :`, détails,
  `ligne_durees`), `cherche.rs` (correspondance par nom, visibilité, ordre de lecture,
  `contexte_plat`, `texte_voisin`, pur), `surete.rs` (refus propres à la souris, verrou des
  gestes, `question_sans_nom`, calme, constat limité, pur), `lecture.rs` (lecture à plat en vue
  brute avec surgissantes, chaîne sous le point par `RawViewWalker`, voisinage), `defile.rs`
  (choix de la zone, constat du défilement, pur), `capture.rs` (fiche, conversion image → écran,
  validité dans le temps, grille d'empreintes, réduction à deux bornes, pur).
- **Captures numérotées** (`src/pilot/outils/reperes.rs`, `pilote-ecran --reperes --fenetre`) :
  lecture à plat, points qui touchent vraiment chaque élément (`Session::touche`), dessin pur des
  cadres, numéros et règle, fiche `ecran-<horodatage>.json` à côté du PNG dans
  `%TEMP%\sooavoice-pilote-ecran`, empreinte SHA-256 de la fiche et instant du dernier geste par
  fenêtre dans `%LOCALAPPDATA%\Sooavoice\pilote\captures` (protégé par le verrou).
- **Verrou** (`verrou.rs`, `verrou_hook.rs`) : `pilote-souris` écrit en clair passe libre (le
  jugement est dans l'outil) ; `verrou_hook::oublier_les_onglets` vide l'état des onglets de Chrome
  de toutes les conversations avant et après tout geste de `pilote-souris`, `pilote-ui cliquer`,
  `pointer` et `ecrire` (et, en secours, le hook l'oublie pour toute commande qui les contient) ;
  `ACTIVATIONS_DU_PILOTE` refuse un geste aveugle enchaîné dans le même appel ; fiches `.json`
  réservées ; `MOTIF_AVEUGLE` renvoie vers `pilote-souris`.
- **Accord** : `outils::question` reçoit le verbe, `demander_accord` son `resume` ; élément sans
  nom en contexte sensible : `surete::question_sans_nom(programme, texte_voisin)`, construite par
  Sooavoice seul. Même chemin que `pilote-ui` (canal, un accord à la fois).
- **Freefall** : l'application pose `freefall.temoin` (`freefall::Temoin`) dans
  `%LOCALAPPDATA%\Sooavoice\pilote` pendant une tâche ; `pilote-souris` refuse tant qu'il est vivant.
- **Mesure** : dernière ligne de chaque sortie (`ligne_durees` : lecture, premier plan, geste,
  constat, total, en ms) ; `scripts\mesure-souris.ps1` en tire médiane et 95e centile
  (`docs/MESURES.md`). Rien au journal.

Non vérifié sur un vrai bureau à la date de ce texte : tout geste réel (clic, double clic, clic
droit, survol, molette), une question d'accord réelle, `pilote-ecran --reperes`, la précision du
pointage de Claude sur une capture (essai 4 du contrat). Seules des lectures à blanc
(`--sans-action`) ont tourné.

### 2.20 Mode malgache (ajout du 21/12/2026, spec `docs/superpowers/specs/2026-12-21-mode-malgache-design.md`)

Réglage « Langue de la dictée » : la DICTÉE (et elle seule) passe par le modèle w2v-BERT
malgache (`src/malgache.rs`, sherpa-onnx 2.0.4, CPU), sans relancer. Points à respecter lors d'une
fusion (`coach-en-direct` réécrit `enum Cmd`, `apply` et `run_job` ; `souris-voix` et
`pilote-0.1.3` touchent `app.rs`) :

- **Choix explicite du moteur par l'appelant** : chaque appel à `Core::transcribe` passe une
  `engine::Voie`. Seule la dictée prend `Voie::Dictee` (malgache si le mode est actif) ; les
  segments de réunion et du pilote (`seg.meeting || seg.pilot`), la passe finale des réunions,
  `OfflineEngine` et le banc passent `Voie::Whisper`. Un nouvel appel à `transcribe` doit
  choisir sa voie ; en cas de doute, `Voie::Whisper`.
- **Emplacement à part** : `Core::mg` (`Option<malgache::Malagasy>`), distinct de `cpu` (le
  repli du Whisper français). Chargé au premier passage en malgache, gardé en mémoire ensuite.
- **Bascule** : `Cmd::SetDictationMode(bool)` (sur le modèle de `SetSlowMs`), réponse
  `EngineEvent::DictationMode { malagasy, error }` ; un échec de chargement ramène
  `[engine] dictation_language` à "fr" (`malgache::MenuSwitch`). Au démarrage, le moteur charge
  le malgache tout seul si le réglage vaut "mg".
- **Drapeau `Transcript::malagasy`** : vrai pour un segment transcrit par le modèle malgache. Les
  commandes vocales (`voicecmd::*::matches_in(texte, malagasy)`) prennent alors les mots français
  « Colle », « Efface », « Efface tout », « Envoie » et coupent Apetaho, Fafao, Alefa ; le pilote
  ne reçoit de ces segments que « Ajanony » dit seul pendant une tâche (forme exacte,
  `PilotHandle::is_stop_word` : un arrêt, jamais un oui) ; Eny et Tsia sont du malgache
  ordinaire et ne lui vont jamais. La casse « intelligente » française est coupée ; la jonction
  d'une phrase coupée de force (pas de point, pas de majuscule à la suite) se fait dans
  `malgache::postprocess`. **Toute nouvelle branche de `app::deliver` qui oriente un segment
  vers le pilote doit tester `t.malagasy`** : l'exclure, ou n'y laisser passer que l'arrêt
  exact, comme la branche « tâche en cours ».
- **Réglage et arrêt brutal** : pendant un chargement du modèle malgache (menu ou démarrage),
  `App::save_config` écrit `dictation_language = "fr"` ; "mg" n'est écrit qu'à la réponse
  `DictationMode` réussie. Un arrêt du processus pendant le chargement ne se répète donc pas à
  chaque relance.
- **Sûreté de sherpa** : il termine le processus sur un modèle invalide ou une DLL d'une autre
  version. `Malagasy::load` vérifie taille et SHA-256 des fichiers, appelle `sherpa_status`,
  puis compare `sherpa_onnx::version()` à `malgache::SHERPA_VERSION` avant tout appel.

### 2.21 Correcteur « Amboary » et correction auto (ajout du 21/12/2026, spec `docs/superpowers/specs/2026-12-21-correcteur-design.md`)

- **Crate `crates/sooavoice-correcteur`** (pur, sauf `llama`) : `garde` (le gardien du sens :
  alignement mot à mot, liste blanche des éditions, invariants nombres / négations / noms / dates /
  pronoms / « ? », point final ajouté retiré), `passe` (passe sans modèle : remplacements,
  vocabulaire, hésitations, doublons), `phrases` (découpe et recollage à l'identique), `llama`
  (`Client::lancer` / `distant`, `corriger_texte`). Banc `banc-correcteur` et jeu
  `testdata/pieges.tsv` : [`docs/MESURES-correcteur.md`](MESURES-correcteur.md).
- **`src/correct.rs`**, fil `sv-correct` (à part de `sv-output`) : palier selon la sonde de
  `engine` (NVIDIA dédiée → Qwen3.5-4B sur la carte, llama-server Vulkan, délai 2 s ; sinon
  Qwen3.5-2B sur le processeur, llama-server CPU, 4 s), lancement à la demande sur 127.0.0.1 dans
  un job Windows KILL_ON_JOB_CLOSE, chauffe, arrêt après inactivité, repli sur la passe seule
  (modèle absent ou abîmé, serveur en panne, trop lent), annulation, coexistence avec Whisper
  (pas de requête pendant une transcription quand le calcul est partagé). **Intégrité** : avant
  le premier chargement, taille puis SHA-256 contre `empreinte_connue` (mêmes valeurs que
  `fetch-models.ps1`, vérifié par un test), mémorisés dans `<modèle>.verifie` avec la taille
  et la date (`verifier_modele`, `memo_valide`) ; un fichier refusé n'est pas recalculé tant
  qu'il ne change pas.
- **`src/reecriture.rs`** : écart minimal (fin effacée par Retour arrière puis retapée), mêmes
  garde-fous que `erase` (même champ, aucune saisie depuis), annulation, reprise d'un échec à
  mi-chemin. **`src/correction_auto.rs`** : minuterie de silence (temps injecté), branchée dans
  `app::output_loop` ; carré du coin du bouton flottant (`ui::float`) et case du menu.
- **Livraison** : llama.cpp b13559 officiel, archives Vulkan et CPU vérifiées par SHA-256 et
  réduites à `llama-server.exe` et ses DLL par `scripts/paquet-llama.ps1` (appelé par
  `package.ps1`), dans `llama\vulkan` et `llama\cpu` des deux installateurs (~25 Mo
  compressés). Modèle à la demande : tâche `correcteur` de l'installateur (décochée),
  raccourci « Sooavoice - télécharger le correcteur », `fetch-models.ps1 -Correcteur
  auto|2B|4B [-CorrecteurSeul]`, `SOOAVOICE_CORRECTEUR` pour `install.ps1`. Licences :
  llama.cpp MIT (`installer/LICENCE-llama.cpp.txt`), Qwen3.5 Apache 2.0
  (`installer/LICENCES-TIERS.txt`).

## 3. Arborescence et répartition

```
Cargo.toml                 intégrateur (lot 0) — les agents n'y touchent pas
build.rs                   intégrateur — manifeste + icône de l'exe (embed-resource)
res/sooavoice.manifest     intégrateur — PerMonitorV2, Common Controls v6, asInvoker
res/sooavoice.rc           intégrateur
assets/banc/textes.txt     intégrateur — textes de test (sans nom de client)
src/main.rs                intégrateur
src/app.rs                 intégrateur
src/bench.rs               intégrateur (lot 5)
src/logging.rs             intégrateur
src/types.rs               intégrateur (lot 0, GELÉ ; modification = demande à l'intégrateur)
src/audio.rs               agent 1
src/vad.rs                 agent 1
src/engine.rs              agent 2
src/vocab.rs               agent 2
src/wer.rs                 agent 2
src/win/mod.rs             agent 3
src/win/foreground.rs      agent 3
src/win/inject.rs          agent 3
src/win/clipboard.rs       agent 3
src/win/selection.rs       agent 3
src/win/hotkeys.rs         agent 3
src/win/autostart.rs       agent 3
src/win/instance.rs        agent 3
src/win/synergy.rs         ajout « Sooa colle » — écran Synergy actif
src/voicecmd.rs            ajout « Sooa colle » / « Sooaclean » — reconnaissance des commandes
src/erase.rs               ajout « Sooaclean » — tampon de ce qui a été tapé, calcul de l'effacement
src/correct.rs             correcteur — fil sv-correct, palier, llama-server, intégrité du modèle
src/reecriture.rs          correcteur — réécriture sûre dans le champ et « Annuler »
src/apercu.rs              frappe en direct — lien audio → moteur → sortie : rythme, demandes périmées
src/en_direct.rs           frappe en direct — mots sûrs, correction de la fin, garde-fous (logique pure)
src/correction_auto.rs     correcteur — minuterie du mode « correction auto »
crates/sooavoice-correcteur correcteur — gardien du sens, passe sans modèle, client llama-server
scripts/paquet-llama.ps1   correcteur — llama-server dans le paquet (archives vérifiées)
src/voix.rs                mode pilote — réponses à voix haute (Supertonic-3, secours SAPI)
src/pilot/mod.rs           mode pilote — fil du pilote, classement des phrases, tâche Freefall
src/pilot/quick.rs         mode pilote — ordres simples (touches, molette, « ouvre X »)
src/pilot/freefall.rs      mode pilote — processus Freefall et lecture de sa sortie
src/pilot/claude.rs        mode pilote — conversation Claude permanente, reprise des tâches de Freefall
src/pilot/parole.rs        mode pilote — ce qui est dit à voix haute d'une réponse de Claude, bloc [lire]
src/pilot/consigne_claude.md  mode pilote — consigne de la conversation Claude (jetons {exe}, {pc_md})
src/pilot/delegate.rs      mode pilote — « Claude, … » / « ChatGPT, … », CLAUDE.md du dossier ClaudePilote
src/pilot/chatgpt.rs       mode pilote — application ChatGPT : envoi prouvé, lecture de la réponse
src/pilot/arrange/         mode pilote — rangement des fenêtres et onglets, effet relu
src/pilot/kb/              mode pilote — base de connaissance du PC, PC.md
src/pilot/confirm.rs       mode pilote — politique des confirmations de Freefall
src/pilot/canal.rs         mode pilote — tube nommé local : essai par la voie réelle, accord vocal
src/pilot/verrou.rs        mode pilote — classement pur des appels d'outil de Claude (verrous)
src/pilot/outils/          mode pilote — pilote-ecran, pilote-ui, pilote-fichier, pilote-souris (outils de Claude)
src/pilot/outils/reperes.rs  mode pilote — pilote-ecran --reperes : capture numérotée et sa fiche
src/pilot/outils/souris/   mode pilote — pilote-souris : visée, sûreté, lecture sous le point, défilement, captures
src/win/souris.rs          mode pilote — gestes de souris par SendInput, retour du curseur, mutex
scripts/mesure-souris.ps1  mode pilote — médiane et 95e centile des durées de pilote-souris
src/pilot/magnitude.rs     mode pilote — modèle prêt ? (HTTP minimal), relance du superviseur
src/malgache.rs            mode malgache — modèle w2v-bert (sherpa-onnx), empreintes, rejet du bruit, commandes françaises, case du menu
testdata/faux-freefall.ps1 mode pilote — faux Freefall des tests et de `pilote-essai --faux`
src/app/page.rs            grande fenêtre — demandes de la page appliquées par App, état affiché
src/app/fin.rs             fin de réunion : mots à vérifier, dernière étape, listes en attente
src/app/recherche.rs       recherche dans les réunions, côté App (questions passées au fil, réponses données à la page)
src/meeting/recherche/     recherche dans les réunions : mots et racines, lecture de la question, index en mémoire, fil à part
src/app/rapport.rs         « Signaler un problème » : demandes de la page et bouton de la bulle
src/rapport/               rapport de problème — listes blanches (journal, réglages), minidumps lus par morceaux, zip
src/app/reglages.rs        réglages appliqués à chaud (menu et grande fenêtre), raccourcis, remplacements risqués
src/ui/principale/         grande fenêtre — fenêtre Win32, navigateur WebView2, pont validé, état envoyé
assets/interface/          grande fenêtre — page servie depuis la mémoire (HTML, CSS, JavaScript)
src/ui/mod.rs              agent 4
src/ui/msgloop.rs          agent 4
src/ui/icons.rs            agent 4
src/ui/tray.rs             agent 4
src/ui/float.rs            agent 4
src/ui/toast.rs            agent 4
src/ui/dialogs.rs          agent 4
src/config.rs              agent 4
src/history.rs             agent 4
examples/demo_audio.rs     agent 1   (exemples de mise au point : un fichier par agent, pas de conflit)
examples/demo_engine.rs    agent 2
examples/demo_win.rs       agent 3
examples/demo_ui.rs        agent 4
```

Règles de parallélisme :

1. **Lot 0 (intégrateur, avant tout le monde)** : `Cargo.toml` complet (§7), `src/types.rs` exactement comme
   au §4.1, et des **squelettes** de tous les modules contenant les signatures publiques du §4 avec
   `todo!()` dans les corps, `main.rs` déclarant tous les modules. Le tout compile (`cargo check`).
2. Chaque agent ne modifie **que ses fichiers**. Besoin d'une dépendance ou d'un changement dans `types.rs` :
   demander à l'intégrateur (un seul commit qui touche ces fichiers).
3. Les signatures publiques du §4 sont un contrat : un agent peut ajouter des éléments privés ou des
   fonctions publiques supplémentaires, mais ne change pas celles listées.
4. Les modules ne dépendent entre eux que via `types.rs`, sauf exceptions explicites : `engine` utilise
   `vocab` (même agent) ; `audio` utilise `vad` (même agent) ; `ui::dialogs` et `ui::tray` n'utilisent que
   `types` ; seul `app.rs` assemble tout.
5. Chaque agent livre des tests unitaires de ses parties pures (segmenter, remplacements, jonction, WER,
   config, purge d'historique, conversion UTF-16 → INPUT, parsing de raccourcis…) et un `examples/demo_*.rs`.
6. Compilation et tests **sur Windows** via `scripts/build.ps1` (cargo.exe MSVC), pas de cargo Linux.

## 4. Interfaces Rust

### 4.1 `src/types.rs` (gelé au lot 0)

```rust
//! Types partagés entre tous les modules. Toute modification passe par l'intégrateur.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Fréquence d'échantillonnage attendue par Whisper et Silero.
pub const SAMPLE_RATE: u32 = 16_000;

// ---------------------------------------------------------------- audio

/// Identifiant stable d'un périphérique d'entrée (chaîne de `cpal::DeviceId`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDeviceInfo {
    pub id: DeviceId,
    pub name: String,
    pub is_default: bool,
}

/// Source de capture. `Loopback` est réservé à la v2 (réunion) et non implémenté au MVP.
#[derive(Debug, Clone, PartialEq)]
pub enum CaptureSource {
    /// `None` = périphérique par défaut de Windows, suivi s'il change.
    Microphone(Option<DeviceId>),
    /// Rejoue un WAV (banc `--replay`) ; `realtime` = au rythme réel pour mesurer la latence.
    WavFile { path: PathBuf, realtime: bool },
    /// v2 : capture de la sortie audio (WASAPI loopback). Non implémenté au MVP.
    Loopback(Option<DeviceId>),
}

/// Origine d'un segment (la v2 distinguera « moi » et « les autres »).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioOrigin {
    Microphone,
    Loopback,
}

/// Segment de parole découpé par le VAD, mono 16 kHz f32 dans [-1, 1].
#[derive(Debug, Clone)]
pub struct SpeechSegment {
    /// Croissant, unique pour la durée du processus.
    pub id: u64,
    pub samples: Vec<f32>,
    pub origin: AudioOrigin,
    /// Instant du dernier échantillon voisé.
    pub speech_end_at: Instant,
    /// Instant où la pause a été confirmée (min_silence atteint) ou la coupe forcée faite.
    /// Point de départ du critère de latence < 1 s.
    pub detected_at: Instant,
    /// Vrai si coupé par `max_segment_ms` et non par une pause.
    pub forced_cut: bool,
}

#[derive(Debug, Clone)]
pub enum AudioEvent {
    /// Flux ouvert sur ce périphérique.
    Started(InputDeviceInfo),
    /// Écoute arrêtée normalement.
    Stopped,
    /// Micro débranché / plus de données ; le thread audio retente seul.
    DeviceLost { reason: String },
    /// Échec d'ouverture (accès refusé, format…), pas de nouvelle tentative automatique.
    Error(String),
    /// Début / fin de parole détectés (pour l'animation du bouton, facultatif).
    Speech(bool),
}

// ---------------------------------------------------------------- moteur

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    Gpu,
    Cpu,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackendState {
    Loading,
    Gpu { device_name: String },
    CpuFallback { reason: String },
    Unavailable { reason: String },
}

/// Résultat final d'un segment, après nettoyage et remplacements, SANS espace de jonction.
#[derive(Debug, Clone)]
pub struct Transcript {
    pub segment_id: u64,
    pub origin: AudioOrigin,
    /// Texte final à taper.
    pub text: String,
    /// Sortie brute de Whisper (banc, débogage).
    pub raw_text: String,
    pub speech_end_at: Instant,
    pub detected_at: Instant,
    pub transcribed_at: Instant,
    pub audio_ms: u32,
    pub inference_ms: u32,
    pub backend: BackendKind,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Backend(BackendState),
    /// Un segment est en cours de transcription.
    Busy { segment_id: u64 },
    /// File vide.
    Idle,
    /// Segment jeté (vide, hallucination, trop court) — pour le banc et les logs.
    Discarded { segment_id: u64, reason: String },
    Error(String),
}

/// Vocabulaire compilé, partagé en lecture par le moteur.
#[derive(Debug, Clone, Default)]
pub struct VocabSnapshot {
    /// Texte passé à `set_initial_prompt` (vide = pas de prompt).
    pub prompt: String,
    pub words: Vec<String>,
    pub replacements: Vec<Replacement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replacement {
    /// Forme mal transcrite, comparée sans tenir compte de la casse, sur mots entiers.
    #[serde(rename = "de")]
    pub from: String,
    /// Bonne forme, insérée telle quelle.
    #[serde(rename = "vers")]
    pub to: String,
}

// ---------------------------------------------------------------- sortie / Windows

/// Fenêtre au premier plan au moment de l'injection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    /// HWND en entier (HWND n'est pas Send).
    pub hwnd: isize,
    pub pid: u32,
    /// Nom de l'exécutable, ex. "WINWORD.EXE" ; "" si inconnu.
    pub process_name: String,
    /// `Some(true)` si le processus cible est élevé (admin), `None` si indéterminable.
    pub elevated: Option<bool>,
}

/// Dernière injection réussie, pour décider de l'espace / de la majuscule de la suivante.
#[derive(Debug, Clone)]
pub struct LastInjection {
    pub hwnd: isize,
    pub at: Instant,
    pub last_char: Option<char>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectOutcome {
    /// Tapé par SendInput Unicode.
    Typed { utf16_units: usize },
    /// Collé via le presse-papiers.
    Pasted,
    /// Cible élevée (UIPI) : texte laissé dans le presse-papiers.
    BlockedElevated,
    /// Modificateurs toujours enfoncés : texte laissé dans le presse-papiers.
    ModifiersHeld,
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum OutputEvent {
    Injected {
        segment_id: u64,
        app: String,
        outcome: InjectOutcome,
        /// detected_at → fin de l'injection : le critère « < 1 s ».
        latency_ms: u32,
    },
}

// ---------------------------------------------------------------- historique

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Horodatage local ISO 8601 avec fuseau.
    pub at: chrono::DateTime<chrono::Local>,
    /// Exécutable cible, ex. "chrome.exe".
    pub app: String,
    pub text: String,
    /// Vrai si le texte a bien été tapé/collé (faux : bloqué, laissé dans le presse-papiers).
    pub delivered: bool,
    pub latency_ms: u32,
    pub backend: BackendKind,
}

// ---------------------------------------------------------------- UI / événements

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenState {
    Off,
    Listening,
    Transcribing,
}

/// État affiché par l'icône et le bouton flottant.
/// Priorité d'affichage : erreur > transcription > écoute > coupé ; CPU de secours = cadre ambre en plus.
#[derive(Debug, Clone, PartialEq)]
pub struct UiStatus {
    pub listen: ListenState,
    pub backend: BackendState,
    pub error: Option<String>,
}

/// Contenu dynamique du menu (reconstruit par `Tray::set_menu_state`).
#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    pub listening: bool,
    pub float_visible: bool,
    pub autostart: bool,
    pub devices: Vec<InputDeviceInfo>,
    /// `None` = « Par défaut ».
    pub selected_device: Option<DeviceId>,
    pub hotkey_toggle: String,
    pub backend: BackendState,
    /// La grande fenêtre ne peut pas s'ouvrir : sous-menu « Réglages ».
    pub sans_fenetre: bool,
    /// …
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    ToggleListening,
    AddSelectionToVocab,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    ToggleListening,
    AddWord,
    Replacements,
    History,
    Hotkeys,
    ToggleFloat,
    ToggleAutostart,
    SelectDevice(Option<DeviceId>),
    RetryGpu,
    OpenDataDir,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatEvent {
    Clicked,
    /// Fin d'un glisser : nouvelle position (coin haut-gauche, pixels écran).
    Moved { x: i32, y: i32 },
    ContextMenu { x: i32, y: i32 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum DialogResult {
    AddWord(String),
    RemoveWord(String),
    AddReplacement(Replacement),
    RemoveReplacement { from: String },
    SetHotkeys(HotkeySettings),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Warning,
    Error,
}

/// Tous les événements reçus par l'App sur le thread principal.
#[derive(Debug, Clone)]
pub enum AppEvent {
    Hotkey(HotkeyAction),
    Menu(MenuAction),
    /// Clic gauche sur l'icône de notification.
    TrayClick,
    Float(FloatEvent),
    Audio(AudioEvent),
    Engine(EngineEvent),
    Output(OutputEvent),
    Dialog(DialogResult),
    /// Une 2e instance a été lancée.
    SecondInstance,
    /// Tick d'entretien (purge historique, retour GPU), toutes les 60 s.
    Housekeeping,
}

/// Envoi d'événements vers le thread principal + réveil de sa boucle de messages.
#[derive(Clone)]
pub struct EventSink {
    tx: crossbeam_channel::Sender<AppEvent>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl EventSink {
    pub fn new(tx: crossbeam_channel::Sender<AppEvent>, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self { tx, wake }
    }
    /// Non bloquant ; ignore silencieusement si l'App est arrêtée.
    pub fn send(&self, ev: AppEvent) {
        if self.tx.send(ev).is_ok() {
            (self.wake)();
        }
    }
    /// Pour les tests et le banc : sink sans réveil.
    pub fn detached(tx: crossbeam_channel::Sender<AppEvent>) -> Self {
        Self::new(tx, Arc::new(|| {}))
    }
}

// ---------------------------------------------------------------- réglages (config.toml)

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    pub toggle: String,        // "Ctrl+Alt+Space"
    pub add_selection: String, // "Ctrl+Alt+M"
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// `None` = périphérique par défaut.
    pub device: Option<DeviceId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VadSettings {
    pub threshold: f32,       // 0.50
    pub neg_threshold: f32,   // 0.35
    pub min_speech_ms: u32,   // 250
    pub min_silence_ms: u32,  // 500
    pub max_segment_ms: u32,  // 18_000
    pub pre_pad_ms: u32,      // 200
    pub post_pad_ms: u32,     // 150
    pub context_frames: u32,  // 16 (fenêtre glissante Silero, trames de 32 ms)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineSettings {
    /// Chemins relatifs = relatifs au dossier des modèles.
    pub gpu_model: PathBuf,       // "ggml-large-v3-turbo.bin"
    pub cpu_model: PathBuf,       // "ggml-small-q5_1.bin"
    pub vad_model: PathBuf,       // "ggml-silero-v6.2.0.bin"
    pub prefer_gpu: bool,         // true
    pub min_free_vram_mb: u32,    // 3000
    pub gpu_slow_ms: u32,         // 2000
    pub language: String,         // "fr"
    pub gpu_beam_size: u32,       // 5 (1 = greedy)
    pub cpu_threads: u32,         // 0 = nombre de cœurs physiques - 1
    pub flash_attn: bool,         // true
    pub use_prompt: bool,         // true
    pub max_prompt_chars: u32,    // 600
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectMode {
    Unicode,
    Clipboard,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InjectionSettings {
    pub mode: InjectMode,             // Unicode
    pub paste_threshold_chars: u32,   // 400 (mode Auto)
    pub chunk_chars: u32,             // 64
    pub chunk_delay_ms: u32,          // 2
    pub modifier_wait_ms: u32,        // 1500
    pub paste_restore_delay_ms: u32,  // 300
    /// Fenêtre de temps pendant laquelle une phrase suivante dans la même fenêtre est jointe par une espace.
    pub join_window_s: u32,           // 120
    /// "keep" = casse de Whisper ; "smart" = minuscule initiale si la phrase précédente ne finit pas par . ! ? …
    pub continuation_case: String,    // "keep"
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    pub float_visible: bool,              // true
    pub float_pos: Option<(i32, i32)>,    // None = bas droite
    pub float_size: u32,                  // 48 (px à 100 %)
    pub apercu_direct: bool,              // false
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    pub enabled: bool,        // true
    pub retention_days: u32,  // 30
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogSettings {
    pub level: String,   // "info"
    pub log_text: bool,  // false
}

// Les `impl Default` de ces structures (valeurs en commentaire ci-dessus) sont écrites au lot 0
// dans ce fichier.

/// Délai utilitaire.
pub fn ms(v: u32) -> Duration {
    Duration::from_millis(v as u64)
}
```

### 4.2 Agent 1 — `src/audio.rs`, `src/vad.rs`

```rust
// ---------------- src/vad.rs
use crate::types::{SpeechSegment, VadSettings, AudioOrigin};
use std::path::Path;
use std::time::Instant;

/// Nombre d'échantillons d'une trame Silero à 16 kHz.
pub const FRAME_SAMPLES: usize = 512;

/// Probabilité de parole trame par trame (implémentation remplaçable).
pub trait SpeechProb: Send {
    /// Une trame de exactement `FRAME_SAMPLES` échantillons → probabilité [0, 1].
    fn push_frame(&mut self, frame: &[f32]) -> anyhow::Result<f32>;
    fn reset(&mut self);
}

/// Silero ggml via `whisper_rs::WhisperVadContext`, sur CPU, fenêtre glissante de `context_frames` trames.
pub struct WhisperSileroVad { /* privé */ }
impl WhisperSileroVad {
    pub fn new(model_path: &Path, context_frames: usize) -> anyhow::Result<Self>;
}
impl SpeechProb for WhisperSileroVad { /* … */ }

/// Machine à états de découpage en phrases (pure, testable sans modèle avec un SpeechProb factice).
pub struct Segmenter { /* privé */ }
impl Segmenter {
    pub fn new(cfg: VadSettings, prob: Box<dyn SpeechProb>, origin: AudioOrigin) -> Self;
    /// Échantillons 16 kHz mono, longueur quelconque ; `now` = instant de capture du dernier échantillon.
    /// Renvoie 0..n segments terminés (pause ≥ min_silence ou coupe forcée).
    pub fn push(&mut self, samples: &[f32], now: Instant) -> anyhow::Result<Vec<SpeechSegment>>;
    /// Termine la parole en cours (arrêt de l'écoute) ; None si rien d'utile.
    pub fn flush(&mut self, now: Instant) -> Option<SpeechSegment>;
    pub fn reset(&mut self);
    pub fn set_config(&mut self, cfg: VadSettings);
    /// Vrai si une parole est en cours (pour AudioEvent::Speech).
    pub fn in_speech(&self) -> bool;
}

// ---------------- src/audio.rs
use crate::types::{CaptureSource, DeviceId, EventSink, InputDeviceInfo, SpeechSegment, VadSettings};
use crossbeam_channel::Sender;
use std::path::PathBuf;

/// Énumère les micros (rapide, appelable depuis le thread UI à l'ouverture du menu).
pub fn list_input_devices() -> anyhow::Result<Vec<InputDeviceInfo>>;

/// Thread "sv-audio" : capture → mono → 16 kHz → Segmenter → `segments`.
/// Émet AppEvent::Audio(..) via `events`. Au repos, aucun flux n'est ouvert.
pub struct AudioHandle { /* privé : Sender<cmd>, JoinHandle */ }

impl AudioHandle {
    pub fn spawn(
        vad_model: PathBuf,
        vad: VadSettings,
        segments: Sender<SpeechSegment>,
        events: EventSink,
        /// Copie de l'audio 16 kHz mono (banc uniquement : enregistrement WAV). None en usage normal.
        tap: Option<Sender<Vec<f32>>>,
    ) -> anyhow::Result<Self>;
    /// Ouvre le flux (ou rejoue le WAV). Idempotent.
    pub fn start(&self, source: CaptureSource);
    /// Ferme le flux après `flush()` du segment en cours (la dernière phrase n'est pas perdue).
    pub fn stop(&self);
    pub fn set_vad(&self, vad: VadSettings);
    /// Arrête le thread et attend sa fin.
    pub fn shutdown(self);
}
```

Livrables de l'agent 1 : tests du `Segmenter` avec un `SpeechProb` scripté (pause de 500 ms, coupe forcée à
18 s au minimum de probabilité, segment trop court ignoré, pré/post-marge, flush) ; `examples/demo_audio.rs`
qui affiche les segments détectés au micro (durée, latence de détection) et les écrit en WAV dans un dossier
temporaire hors dépôt ; mesure du coût CPU du VAD à fenêtre glissante (K = 8 et 16).

### 4.3 Agent 2 — `src/engine.rs`, `src/vocab.rs`, `src/wer.rs`

```rust
// ---------------- src/engine.rs
use crate::types::{EngineSettings, EventSink, SpeechSegment, Transcript, VocabSnapshot};
use crossbeam_channel::{Receiver, Sender};
use std::path::PathBuf;
use std::sync::Arc;

/// Résultat de la sonde GPU (NVML).
#[derive(Debug, Clone)]
pub struct GpuProbe {
    pub name: String,
    pub free_mb: u64,
    pub total_mb: u64,
}
/// None si pas de GPU NVIDIA / pilote / nvml.dll.
pub fn probe_gpu() -> Option<GpuProbe>;

/// Thread "sv-engine". Charge le modèle (GPU puis repli CPU, §2.4) au démarrage du thread,
/// sans bloquer l'appelant ; émet EngineEvent::Backend(Loading) puis Gpu/CpuFallback/Unavailable.
pub struct EngineHandle { /* privé */ }

impl EngineHandle {
    pub fn spawn(
        settings: EngineSettings,
        models_dir: PathBuf,
        vocab: Arc<VocabSnapshot>,
        segments: Receiver<SpeechSegment>,
        out: Sender<Transcript>,
        events: EventSink,
    ) -> anyhow::Result<Self>;
    /// Pris en compte à partir du segment suivant.
    pub fn update_vocab(&self, vocab: Arc<VocabSnapshot>);
    /// Nouvelle tentative GPU (menu « Réessayer la carte graphique »).
    pub fn retry_gpu(&self);
    /// Forcer le CPU (banc `--cpu`).
    pub fn force_cpu(&self, on: bool);
    pub fn shutdown(self);
}

/// Transcription synchrone d'un tampon (banc, tests) ; crée son propre contexte.
pub struct OfflineEngine { /* privé */ }
impl OfflineEngine {
    pub fn load(settings: &EngineSettings, models_dir: &std::path::Path, force_cpu: bool) -> anyhow::Result<Self>;
    pub fn transcribe(&mut self, samples_16k: &[f32], vocab: &VocabSnapshot) -> anyhow::Result<Transcript>;
}

// ---------------- src/vocab.rs
use crate::types::{LastInjection, Replacement, VocabSnapshot};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Eq)]
pub enum AddOutcome { Added, AlreadyPresent }

/// Lecture/écriture de vocabulaire.txt et remplacements.toml dans le dossier des données.
pub struct VocabStore { /* privé */ }
impl VocabStore {
    /// Fichiers absents → créés vides avec un commentaire d'en-tête.
    pub fn load(data_dir: &Path) -> anyhow::Result<Self>;
    pub fn words(&self) -> &[String];
    pub fn replacements(&self) -> &[Replacement];
    pub fn add_word(&mut self, word: &str) -> anyhow::Result<AddOutcome>;
    pub fn remove_word(&mut self, word: &str) -> anyhow::Result<bool>;
    /// Remplace une règle existante de même `from` (insensible à la casse).
    pub fn add_replacement(&mut self, r: Replacement) -> anyhow::Result<()>;
    pub fn remove_replacement(&mut self, from: &str) -> anyhow::Result<bool>;
    pub fn snapshot(&self, use_prompt: bool, max_prompt_chars: usize) -> Arc<VocabSnapshot>;
}

/// "Glossaire : Sooatek, Velonova, …." tronqué proprement à `max_chars` (mots entiers).
pub fn build_prompt(words: &[String], max_chars: usize) -> String;

/// Nettoyage de la sortie brute : trim, suppression des balises [Musique] (rires) ♪, des "..." de tête,
/// des hallucinations connues ("Sous-titres réalisés par la communauté d'Amara.org", "Merci d'avoir regardé"…),
/// et du texte qui ne fait que recopier le prompt. None = segment à jeter.
pub fn clean_transcript(raw: &str, prompt: &str) -> Option<String>;

/// Remplacements sur mots entiers, insensibles à la casse, frontières Unicode (regex `(?i)\b…\b`
/// compilée une fois par snapshot — mise en cache interne autorisée).
pub fn apply_replacements(text: &str, rules: &[Replacement]) -> String;

/// Préfixe d'espace (et casse si `smart_case`) selon l'injection précédente :
/// même fenêtre, moins de `join_window`, dernier caractère non blanc → " " devant,
/// sauf si `text` commence par , . ; : ! ? ) » …
pub fn join_with_previous(
    text: &str,
    prev: Option<&LastInjection>,
    target_hwnd: isize,
    now: Instant,
    join_window: Duration,
    smart_case: bool,
    vocab_words: &[String],
) -> String;

// ---------------- src/wer.rs
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WerCounts { pub substitutions: usize, pub deletions: usize, pub insertions: usize, pub ref_words: usize }
impl WerCounts {
    pub fn wer(&self) -> f64;                       // (S + D + I) / N
    pub fn add(&mut self, other: &WerCounts);
}
/// NFC, minuscules, ’ → ', apostrophes et tirets → espace (« l'homme » → « l homme », des deux côtés),
/// ponctuation et symboles Unicode retirés, espaces fusionnés.
pub fn normalize(text: &str) -> Vec<String>;
/// Alignement de Levenshtein sur les mots normalisés.
pub fn compare(reference: &str, hypothesis: &str) -> WerCounts;
/// Intervalle de confiance à 95 % du WER corpus par bootstrap sur les phrases (graine fixe).
pub fn bootstrap_ci(per_sentence: &[WerCounts], iterations: usize) -> (f64, f64);
```

Comportement du thread moteur : `crossbeam::select!` sur les segments et les commandes ; pour chaque segment
`Busy` → `full()` → `clean_transcript` → `apply_replacements` → `Transcript` sur `out` (ou `Discarded`) →
`Idle` si la file est vide. Si plusieurs segments attendent, ils sont traités dans l'ordre (jamais fusionnés,
l'ordre de frappe doit suivre l'ordre de parole). Rejet si `no_speech_probability() > 0.6` et texte < 3 mots.

Livrables de l'agent 2 : tests des remplacements (casse, accents, mots entiers, « soatek » → « Sooatek »),
de `clean_transcript`, de `join_with_previous`, de `normalize`/`compare` (cas d'école S/D/I) ;
`examples/demo_engine.rs` qui transcrit un WAV 16 kHz et affiche texte, `inference_ms`, backend ;
mesure GPU de l'inférence turbo f16 / q8_0, greedy / beam 5, sur 2, 5 et 15 s d'audio.

### 4.4 Agent 3 — `src/win/*.rs`

```rust
// ---------------- src/win/mod.rs
pub mod autostart;
pub mod clipboard;
pub mod foreground;
pub mod hotkeys;
pub mod inject;
pub mod instance;
pub mod selection;

// ---------------- src/win/foreground.rs
use crate::types::WindowInfo;
/// Fenêtre au premier plan maintenant (GetForegroundWindow + processus + élévation).
pub fn foreground_window() -> Option<WindowInfo>;
/// Vrai si Sooavoice lui-même tourne élevé.
pub fn current_process_elevated() -> bool;
/// Attend le relâchement de Ctrl, Alt, Maj, Win ; false si toujours enfoncés après `timeout`.
pub fn wait_modifiers_released(timeout: std::time::Duration) -> bool;

// ---------------- src/win/inject.rs
use crate::types::{InjectOutcome, InjectionSettings};
/// Tape `text` dans la fenêtre au premier plan (bloquant, à appeler depuis "sv-output").
/// Gère : attente des modificateurs, détection UIPI, découpage, \n → VK_RETURN, mode presse-papiers.
pub fn inject_text(text: &str, settings: &InjectionSettings) -> InjectOutcome;
/// Conversion pure texte → séquence INPUT (testable sans envoyer).
pub fn build_inputs(text: &str) -> Vec<windows::Win32::UI::Input::KeyboardAndMouse::INPUT>;

// ---------------- src/win/clipboard.rs
/// Contenu sauvegardé (formats HGLOBAL) + numéro de séquence au moment de la sauvegarde.
pub struct ClipboardBackup { /* privé */ }
pub fn backup() -> anyhow::Result<ClipboardBackup>;
/// Restaure si personne n'a écrit depuis `written_seq` (sinon ne touche à rien et renvoie Ok(false)).
pub fn restore(backup: ClipboardBackup, written_seq: Option<u32>) -> anyhow::Result<bool>;
/// Écrit du texte, exclu de l'historique Win+V ; renvoie le numéro de séquence obtenu.
pub fn set_text_private(text: &str) -> anyhow::Result<u32>;
pub fn get_text() -> anyhow::Result<Option<String>>;
pub fn sequence_number() -> u32;

// ---------------- src/win/selection.rs
/// Copie la sélection de la fenêtre active par Ctrl+C simulé, puis restaure le presse-papiers.
/// Ok(None) si rien n'est sélectionné (le presse-papiers n'a pas changé dans `timeout`).
pub fn capture_selection(timeout: std::time::Duration) -> anyhow::Result<Option<String>>;

// ---------------- src/win/hotkeys.rs
use crate::types::{EventSink, HotkeyAction, HotkeySettings};
#[derive(Debug, thiserror::Error)]
pub enum HotkeyError {
    #[error("raccourci invalide : {0}")]
    Parse(String),
    #[error("ce raccourci produit un caractère AltGr sur ce clavier ({0})")]
    AltGrConflict(String),
    #[error("raccourci déjà utilisé par une autre application : {0}")]
    AlreadyRegistered(String),
}
/// À créer et utiliser sur le thread principal uniquement.
pub struct Hotkeys { /* privé : GlobalHotKeyManager, map id → action */ }
impl Hotkeys {
    /// Installe le gestionnaire GlobalHotKeyEvent → sink.send(AppEvent::Hotkey(..)) (Pressed seulement).
    pub fn new(sink: EventSink) -> anyhow::Result<Self>;
    /// Remplace les deux raccourcis ; en cas d'échec, les précédents restent actifs.
    pub fn apply(&mut self, settings: &HotkeySettings) -> Result<(), HotkeyError>;
    /// Validation sans enregistrement (dialogue).
    pub fn validate(spec: &str) -> Result<(), HotkeyError>;
}
/// Affichage lisible : "Ctrl+Alt+Espace".
pub fn display_hotkey(spec: &str) -> String;

// ---------------- src/win/autostart.rs
pub fn is_enabled() -> anyhow::Result<bool>;
/// Écrit/supprime HKCU\…\Run\Sooavoice = "\"<exe>\" --autostart".
pub fn set_enabled(on: bool) -> anyhow::Result<()>;

// ---------------- src/win/instance.rs
pub struct SingleInstance { /* HANDLE du mutex, libéré au Drop */ }
/// Some = on est la première instance. None = une autre tourne déjà (on lui a signalé notre lancement).
pub fn acquire() -> anyhow::Result<Option<SingleInstance>>;
```

Livrables de l'agent 3 : tests de `build_inputs` (accents, `’`, emoji en paire de substitution, `\n`),
de `validate` ; `examples/demo_win.rs` : compte à rebours de 3 s puis tape un texte d'essai dans la fenêtre
active, et une option de capture de la sélection. **Matrice de test manuelle** à remplir (tapé correctement /
caractères perdus / accents) : Bloc-notes, Word, Outlook, Chrome (Gmail, Google Docs), VS Code, Windows
Terminal, Teams, une appli lancée en administrateur (attendu : `BlockedElevated`).
Ces tests ouvrent des fenêtres : les refermer après usage (l'utilisateur peut être connecté à distance).

### 4.5 Agent 4 — `src/ui/*.rs`, `src/config.rs`, `src/history.rs`

```rust
// ---------------- src/ui/mod.rs
pub mod dialogs;
pub mod float;
pub mod icons;
pub mod msgloop;
pub mod toast;
pub mod tray;

// ---------------- src/ui/msgloop.rs
use std::sync::Arc;
/// Fenêtre de messages cachée (HWND_MESSAGE, classe "SooavoiceMsgWindow") du thread principal.
pub struct MsgWindow { /* hwnd privé */ }
impl MsgWindow {
    pub fn create() -> anyhow::Result<Self>;
    /// Fonction de réveil thread-safe (PostMessageW WM_APP_WAKE) pour `EventSink::new`.
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync>;
    /// Appelé quand une 2e instance signale son lancement (WM_APP_SECOND_INSTANCE).
    pub fn on_second_instance(&self, f: Box<dyn Fn()>);
}
/// Pompe GetMessageW jusqu'à `quit()` ; appelle `on_wake` à chaque WM_APP_WAKE et `on_tick` toutes les 60 s ;
/// gère IsDialogMessageW pour les dialogues ouverts. Renvoie le code de sortie.
pub fn run(on_wake: &mut dyn FnMut(), on_tick: &mut dyn FnMut()) -> i32;
/// PostQuitMessage.
pub fn quit();

// ---------------- src/ui/icons.rs
use crate::types::UiStatus;
/// RGBA 32×32 pour tray_icon::Icon::from_rgba.
pub fn tray_rgba(status: &UiStatus) -> (Vec<u8>, u32, u32);
/// BGRA prémultiplié size×size pour UpdateLayeredWindow ; `pressed` = retour visuel au clic,
/// `meeting` = réunion en cours (point rouge).
pub fn float_bgra(status: &UiStatus, size: u32, pressed: bool, meeting: bool) -> Vec<u8>;
/// Infobulle : « Sooavoice — écoute (carte graphique) », « Sooavoice — coupé (processeur : …) »…
pub fn tooltip(status: &UiStatus) -> String;

// ---------------- src/ui/tray.rs
use crate::types::{EventSink, MenuState, UiStatus};
pub struct Tray { /* TrayIcon + menu + ids */ }
impl Tray {
    /// Installe MenuEvent::set_event_handler et TrayIconEvent::set_event_handler → sink.
    pub fn new(status: &UiStatus, menu: &MenuState, sink: EventSink) -> anyhow::Result<Self>;
    pub fn set_status(&mut self, status: &UiStatus);
    pub fn set_menu_state(&mut self, menu: &MenuState);
    /// Affiche le menu à une position écran (clic droit sur le bouton flottant).
    pub fn show_menu_at(&self, owner_hwnd: isize, x: i32, y: i32);
}

// ---------------- src/ui/float.rs
use crate::types::{EventSink, UiStatus};
pub struct FloatButton { /* hwnd privé */ }
impl FloatButton {
    /// Fenêtre WS_EX_NOACTIVATE|TOPMOST|TOOLWINDOW|LAYERED ; `pos` None = bas droite de l'écran principal.
    pub fn create(pos: Option<(i32, i32)>, size: u32, status: &UiStatus, sink: EventSink) -> anyhow::Result<Self>;
    pub fn set_status(&mut self, status: &UiStatus);
    /// Réunion en cours, pause comprise : point rouge (`App::refresh_ui`).
    pub fn set_meeting(&mut self, on: bool);
    pub fn set_visible(&mut self, visible: bool);
    pub fn position(&self) -> (i32, i32);
    pub fn hwnd(&self) -> isize;
}

// ---------------- src/ui/toast.rs
use crate::types::ToastKind;
/// Petite bulle non activante, topmost, près du bouton flottant (ou en bas à droite), 2,5 s.
/// Une seule à la fois (la nouvelle remplace l'ancienne). Thread principal uniquement.
pub fn show(text: &str, kind: ToastKind);

// ---------------- src/ui/dialogs.rs
use crate::types::{EventSink, HistoryEntry, HotkeySettings, Replacement};
/// Tous non modaux, thread principal, un exemplaire max (réactivé s'il existe), résultats via sink.
pub fn open_add_word(prefill: Option<&str>, sink: EventSink);
pub fn open_replacements(rules: &[Replacement], sink: EventSink);
/// Rafraîchit la liste si le dialogue est ouvert (après ajout/suppression).
pub fn refresh_replacements(rules: &[Replacement]);
pub fn open_history(entries: &[HistoryEntry]);
/// `validate` : fonction de validation fournie par l'App (win::hotkeys::Hotkeys::validate).
pub fn open_hotkeys(current: &HotkeySettings, validate: fn(&str) -> Result<(), String>, sink: EventSink);

// ---------------- src/config.rs
use crate::types::*;
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub hotkeys: HotkeySettings,
    pub audio: AudioSettings,
    pub vad: VadSettings,
    pub engine: EngineSettings,
    pub injection: InjectionSettings,
    pub ui: UiSettings,
    pub history: HistorySettings,
    pub log: LogSettings,
}
/// %APPDATA%\Sooavoice (créé si absent).
pub fn data_dir() -> anyhow::Result<PathBuf>;
/// %LOCALAPPDATA%\Sooavoice\models
pub fn models_dir() -> anyhow::Result<PathBuf>;
/// %LOCALAPPDATA%\Sooavoice\logs
pub fn logs_dir() -> anyhow::Result<PathBuf>;
/// %LOCALAPPDATA%\Sooavoice\banc
pub fn bench_dir() -> anyhow::Result<PathBuf>;
impl Config {
    /// Jamais d'échec bloquant : défauts + avertissements (fichier invalide renommé).
    pub fn load_or_default(path: &Path) -> (Config, Vec<String>);
    /// Écriture atomique.
    pub fn save(&self, path: &Path) -> anyhow::Result<()>;
}

// ---------------- src/history.rs
use crate::types::HistoryEntry;
use std::path::Path;
/// Send + Sync (verrou interne) : append depuis "sv-output", lecture depuis le thread principal.
pub struct History { /* privé */ }
impl History {
    pub fn open(data_dir: &Path, retention_days: u32) -> anyhow::Result<Self>;
    /// Ajoute une ligne au fichier du jour.
    pub fn append(&self, entry: &HistoryEntry) -> anyhow::Result<()>;
    /// Supprime les fichiers de plus de `retention_days` ; renvoie le nombre supprimé.
    pub fn purge(&self) -> anyhow::Result<usize>;
    /// Les `max` entrées les plus récentes, de la plus récente à la plus ancienne.
    pub fn recent(&self, max: usize) -> anyhow::Result<Vec<HistoryEntry>>;
}
```

Livrables de l'agent 4 : tests de config (aller-retour TOML, champ manquant, fichier invalide), de l'historique
(append, purge sur dates simulées, lignes corrompues ignorées), de `tooltip` ; `examples/demo_ui.rs` qui monte
tray + bouton flottant + toasts avec des états simulés, vérifie **à la main** que le clic sur le bouton ne vole
pas le focus (taper dans le Bloc-notes, cliquer le bouton, continuer à taper) puis se ferme proprement.

### 4.6 Intégrateur — `src/main.rs`, `src/app.rs`, `src/logging.rs`, `src/bench.rs`

```rust
// ---------------- src/main.rs
#![windows_subsystem = "windows"]
mod app; mod audio; mod bench; mod config; mod engine; mod history; mod logging;
mod types; mod vad; mod vocab; mod wer; mod ui; mod win;
// Arguments : (aucun) | --autostart | bench [--replay DIR] [--textes PATH] [--cpu] [--no-prompt]
//            [--beam N] [--model FICHIER] | --version
// bench : AttachConsole(ATTACH_PARENT_PROCESS), sinon AllocConsole.
fn main() -> std::process::ExitCode;

// ---------------- src/logging.rs
/// Fichier tournant quotidien (7 fichiers) ; le garde doit vivre jusqu'à la fin de main.
pub fn init(logs_dir: &std::path::Path, level: &str, console: bool) -> anyhow::Result<tracing_appender::non_blocking::WorkerGuard>;

// ---------------- src/app.rs
pub fn run(autostart: bool) -> anyhow::Result<i32>;
```

Séquence de `app::run` :

1. `win::instance::acquire()` → None : quitter (code 0).
2. Config, logs, `whisper_rs::install_logging_hooks()`, DPI awareness (manifeste), `History::open` + `purge`.
3. `MsgWindow::create()`, canal `AppEvent`, `EventSink::new(tx, msgwin.waker())`.
4. `VocabStore::load`, snapshot ; canaux `segments = bounded(16)`, `transcripts = unbounded()`.
5. `EngineHandle::spawn` (charge le modèle en arrière-plan), `AudioHandle::spawn` (inactif).
6. Thread `sv-output` : pour chaque `Transcript` → `foreground_window()` → `join_with_previous` →
   `inject_text` → `History::append` → `AppEvent::Output`. Garde `LastInjection` en local.
7. `Hotkeys::new` + `apply`, `Tray::new`, `FloatButton::create` (si visible).
8. `msgloop::run(on_wake = vider le canal et appliquer chaque événement à l'état, on_tick = Housekeeping)`.
9. À la sortie : `audio.stop()`, sauvegarde de la config (position du bouton), `shutdown()` dans l'ordre
   audio → moteur → sortie.

Machine à états de l'écoute : `Off` ⇄ `Listening` par raccourci, clic gauche tray, clic du bouton, menu.
`Listening` → `Transcribing` sur `EngineEvent::Busy`, retour sur `Idle`. L'écoute peut démarrer pendant le
chargement du modèle : les segments attendent dans la file (bornée à 16 ; au-delà le plus ancien est perdu
et signalé). Couper l'écoute ne jette pas le segment en cours : il est vidé puis transcrit et tapé.
« Ajouter un mot » (raccourci) : `capture_selection(400 ms)` exécuté hors du thread principal (thread
ponctuel), résultat renvoyé par `AppEvent::Dialog(DialogResult::AddWord(..))` ; validation, `add_word`,
`engine.update_vocab(store.snapshot(..))`, toast « Ajouté : X ».

## 5. Banc de mesure : `sooavoice.exe bench`

But : vérifier les deux critères (< 1 s, < 5 % WER) sur ~10 min de lecture (≈ 1 300-1 500 mots,
≈ 100 phrases) avec **exactement** le même pipeline que l'appli (même VAD, même moteur, mêmes réglages).

- `assets/banc/textes.txt` : une phrase ou un court paragraphe par ligne, `#` = commentaire. Sans nom de
  client. Éviter les nombres en chiffres (Whisper écrit « 10 » pour « dix » : faux écart) ; le banc signale
  les lignes contenant des chiffres. Inclure les mots du vocabulaire générique (Sooatek) pour mesurer l'effet
  du prompt.
- Déroulé, console :
  `[12/100] <phrase>` → Entrée pour démarrer, lire à voix naturelle (les pauses découpent comme en usage
  réel), Entrée pour finir ; `r` = recommencer, `s` = passer, `q` = arrêter et produire le rapport.
  L'hypothèse de la phrase = concaténation des `Transcript` de ses segments (jointure par espace).
- Enregistrement : WAV 16 kHz mono par phrase (via `tap`) + JSON (référence, hypothèse brute et finale,
  segments, latences) dans `%LOCALAPPDATA%\Sooavoice\banc\<AAAA-MM-JJ_HHhMM>\`. Jamais dans le dépôt.
- `--replay DIR` : rejoue les WAV enregistrés par la même chaîne (source `WavFile { realtime: true }` pour une
  latence réaliste) ; permet de comparer modèles (`--model`), beam (`--beam 1|5`), prompt (`--no-prompt`), CPU
  (`--cpu`) **sans relire** — c'est l'outil pour trancher les choix « à mesurer » de ce document.
- Mesures :
  - WER corpus = Σ(S + D + I) / Σ N (pas la moyenne des WER par phrase), après `wer::normalize` des deux côtés ;
    on affiche aussi le WER brut (non normalisé) pour mémoire, sans en faire le critère ;
    intervalle de confiance à 95 % par bootstrap sur les phrases ;
  - latence par segment `transcribed_at − detected_at` : médiane, p95, max ; part d'attente en file ;
    nombre de segments, de coupes forcées, de segments jetés ;
  - latence d'injection : non mesurable sans fenêtre cible dans le banc → mesurée en usage réel
    (`OutputEvent::Injected.latency_ms`, enregistrée dans l'historique et les logs) ;
  - contexte : modèle, backend, beam, prompt, versions, VRAM.
- Rapport : console + `rapport.md` et `rapport.json` dans le dossier de la session ; les 10 phrases les plus
  fautives avec référence / hypothèse alignées.

## 6. Mode réunion (implémenté le 2 novembre 2026)

La conception initiale (deux `AudioHandle`, origine micro / loopback, diarisation sherpa-onnx)
a été suivie ; ce qui a été réellement fait :

- **Capture** : `CaptureSource::Loopback(None)` = flux d'entrée cpal sur la sortie par défaut
  (WASAPI loopback). WASAPI ne livre rien quand rien ne joue : `audio.rs` injecte du silence au-delà
  de 300 ms (découpage et enregistrement continuent) et élague le bloc réel qui chevauche ce
  silence. Changement de sortie par défaut : réouverture + `AudioEvent::OutputChanged`.
  `AudioHandle::spawn_with(AudioOptions)` : origine, marqueur `meeting` sur les segments, copie
  horodatée (`TapChunk`) pour l'enregistrement, événements emballés en `AppEvent::MeetingAudio`.
- **Pas de `TranscriptSink`** : `SpeechSegment.meeting` / `Transcript.meeting` suffisent ; le thread
  de sortie envoie ces phrases à l'App (`AppEvent::MeetingLive`), jamais à la frappe ni à
  l'historique. La piste système passe par un thread d'étiquetage en direct (empreinte CAM++ +
  regroupement en ligne + voix mémorisées) avant le moteur.
- **Enregistrement temporaire** (`meeting/recorder.rs`) : deux WAV 16 kHz alignés sur l'horloge,
  pauses exclues et notées dans une `Timeline` (conversion temps de piste → horloge).
- **Passe finale** (`meeting/final_pass.rs`) sur le **modèle déjà chargé** : `EngineHandle::job_sender`
  → `Cmd::Job` exécuté par le thread moteur, les phrases de dictée en attente passant avant chaque
  morceau ; faisceau propre, pas de bascule « GPU trop occupé » pendant la tâche, annulation à
  l'arrêt. Diarisation sherpa-onnx (CPU) lancée en premier, en parallèle du VAD et de la
  transcription micro ; morceaux d'un seul intervenant ≤ 25 s.
- **sherpa-onnx** : crate officiel `sherpa-onnx 2.0.4` (2.0.1 jusqu'au mode malgache, qui a besoin de
  `OfflineW2vBertCtcModelConfig` ; mêmes DLL livrées, onnxruntime 1.28.2), variante DLL (l'archive statique est en
  /MT, incompatible avec whisper.cpp en /MD), `/DELAYLOAD`, onnxruntime chargé par chemin complet
  avant sherpa (`diarize::sherpa_status`).
- **Empreintes** (`meeting/voiceprint.rs`) : DPAPI utilisateur + entropie applicative, un fichier
  par personne, appariement cosinus un-pour-un avec seuil.
- **Interface** : `ui/meeting_window.rs` (aucun contrôle enfant, `WS_EX_NOACTIVATE` ; barre de
  défilement dessinée), `ui/forms.rs` (EDIT natifs + boutons `BS_OWNERDRAW` dans une fenêtre enfant qui
  défile seule : les boutons du bas restent visibles sur un petit écran), `ui/paint.rs` et `ui/theme.rs`
  (charte : couleurs claires et sombres vérifiées en contraste AA par test).
- **Formes lissées** : GDI crénelle les arrondis. `paint` calcule l'opacité de chaque pixel d'après sa
  distance à la forme et pose une petite image par `AlphaBlend` (coins, points, icônes) ; les parties
  droites restent des `FillRect`. Les lignes sont coupées par `paint::couper_lignes`, la même fonction
  servant à mesurer et à dessiner. Changement de thème : `WM_THEMECHANGED` posté aux fenêtres ouvertes.
- **Grande fenêtre** (`ui/principale/`, `app/page.rs`) : une fenêtre Win32 et un contrôle WebView2,
  créés à l'ouverture et détruits à la fermeture. Le fil principal est en COM STA pour lui ; ses
  rappels n'empruntent jamais `App`, ils envoient `AppEvent::Principale`. La page est servie depuis
  la mémoire (`WebResourceRequested`, origine `.invalid`, CSP sans réseau) ; toute autre navigation
  est refusée. `pont.rs` valide chaque message (longueur, type, valeur, numéro croissant) ; la page
  envoie une valeur voulue, `App` répond par l'état réel puis le résultat. La fenêtre n'est pas
  inscrite aux dialogues (`IsDialogMessage` prendrait Tab et Échap à la page). La page appartient au
  processus msedgewebview2.exe : `userinput` reconnaît ses clics par la fenêtre racine, et
  `foreground::CHAMP_DE_PAGE` (la fenêtre dont un champ de texte a le curseur) permet d'y dicter.
  La page signale aussi chaque changement de champ et chaque clic dans un champ : `TargetDetails::focus`
  en tient compte (`CURSEUR_DE_PAGE`), donc rien n'est joint ni effacé d'un champ à l'autre.
  - *Fin de réunion* (`Genre::Fin`) : la même page et le même pont dans une petite fenêtre, dont les
    messages arrivent en `AppEvent::Fin`. Voir § 6.2.
  - *Historique* : `History::append` prévient l'App (`AppEvent::HistoriqueAjout`), quelle que soit
    l'origine de la phrase ; l'Accueil et la page Historique sont alors relus.
  - *Listes* (`donnees.rs`) : vocabulaire, historique, réunions, voix et compte rendu ne sont pas dans
    l'état ; ils partent à part, quand la page les montre ou quand ils changent. Réunions et comptes
    rendus sont lus sur un autre fil ; la page les désigne par un nom de dossier, jamais un chemin.
  - *Recherche dans les réunions* (`meeting/recherche/`) : la page envoie `chercher_reunions` avec un
    numéro ; le fil « sv-recherche » répond par `donnees("recherche_reunions")`, la page ignore les
    numéros dépassés. L'index (positions des mots, texte) reste en mémoire le temps de la fenêtre ; il
    regarde le dossier quand la liste est montrée ou change, et au plus toutes les 3 s pendant une
    recherche, puis ne relit que les fichiers dont la date ou la taille a changé. Mesure
    (`mesure_500_reunions`, 500 réunions fabriquées de 8 400 mots, PC de développement) : première
    lecture 0,4 à 1,6 s, recherche 1 à 4 ms le plus souvent, 27 ms au pire. SQLite n'apporterait rien.
  - *Réglages à chaud* (`app/reglages.rs`) : une fonction par réglage, commune au menu et à la page.
    Le fil de sortie relit `[injection]` avant chaque texte. Seuls `confirmations`, `cerveau` et
    `connaissance` attendent le prochain démarrage : le fil du pilote les copie à sa création.
  - *Saisie d'un raccourci* : l'état est dans `App` (`page::Suivi`), pas dans la page. Les raccourcis
    globaux et la touche du pilote sont rendus à Windows pendant la saisie, et repris quelle que soit
    sa fin (validée, annulée, page rechargée, fenêtre quittée, fermée ou en panne).
    `Hotkeys::set_all` change tout ou rien : l'ancien raccourci reste actif en cas d'échec.
  - *Remplacement risqué* (mot courant du dictionnaire de Windows, commande vocale, règle déjà
    présente) : refusé une première fois avec la raison, accepté si la même demande revient. Le
    dialogue natif passe par le même contrôle (`Evenement::Controle` sans numéro de demande).

### 6.1 Diarisation réelle (2 novembre 2026, après la première vraie réunion)

Première vraie visio (Google Meet, 54 min, **un seul** interlocuteur distant) : 50 intervenants.
Cause : `FastClustering` de sherpa-onnx 2.0.1 (`csrc/fast-clustering.cc`) normalise les
empreintes des paires (fenêtre de 10 s, intervenant local), calcule la **distance** cosinus
1 − cos, fait un regroupement hiérarchique à **lien complet** (fastcluster
`HCLUST_METHOD_COMPLETE`) et coupe l'arbre à `threshold` (`cutree_cdist` ; `num_clusters > 0` :
`cutree_k`, le seuil est ignoré). Défaut de sherpa : 0,5 (exemples Python : 0,5, « plus petit =
plus de groupes ») ; aucune valeur propre à CAM++. Avec le lien complet, aucune paire d'un groupe
ne doit dépasser la distance seuil : sur ~1 300 fenêtres d'une vraie voix compressée, il y a
toujours une paire trop éloignée, et la voix est émiettée. Sur voix dégradée, sherpa forme aussi
des groupes qui mélangent deux personnes (deux voix féminines).

Ce qui est fait maintenant (`meeting/regroup.rs`, `final_pass::Grouping`) :

- sherpa sert à **découper** (zones d'un seul intervenant) ; chaque morceau transcrit (≥ 1 s)
  reçoit sa propre empreinte CAM++ ;
- **auto** : regroupement hiérarchique des morceaux à lien **moyen** pondéré par la durée,
  arrêté sous `merge_similarity` (0,65, calibré) ; nombre de voix = groupes ≥
  `min_group_seconds` (20 s), plus les groupes plus courts (≥ 5 % de la parole et ≥ 6 s) dont la
  similarité moyenne avec chaque voix déjà comptée est < 0,5 ; puis attribution comme pour N fixé, sans les
  passes de réaffectation ;
  enfin `regroup::merge_known` réunit les groupes dont le centre est à ≥ 0,80 de la même voix
  mémorisée ;
- **N fixé** (`remote_speakers`, fenêtre réunion, ou « Ils étaient N ») : `num_clusters = N`
  passé à sherpa si connu avant l'arrêt ; même regroupement des morceaux poursuivi jusqu'à N
  grands groupes (≥ `min_group_seconds`, abaissé à 2 % de la parole, 3 s au moins, quand le nombre
  vient de l'utilisateur), les petits rattachés au groupe le plus proche
  (absorption), puis 5 passes de réaffectation de chaque morceau au centroïde le plus proche ;
  les morceaux sans empreinte suivent le groupe majoritaire de leur groupe sherpa ;
- `FinalOutput::regroup(n)` refait tout cela sur les empreintes gardées en mémoire (quelques
  millisecondes) et reconstruit intervenants, segments, extraits, empreintes moyennes ;
- **fusion par nom** (`meeting/naming.rs`) : homonymes (`voiceprint::name_key`) fondus dans le
  premier, une empreinte par personne (moyenne des groupes consentis pondérée par la durée) ;
  doublons déjà sur disque fusionnés par `VoiceprintStore::list` (appelé au démarrage).

Calibration : `scripts\make-reunion-degradee.ps1` + `reunion-fichier --diarisation-seule
--balayage …`, résultats dans docs/MESURES.md.

### 6.2 Mots à vérifier (`meeting/mots.rs`, `app/fin.rs`)

Conception : docs/superpowers/specs/2026-12-29-interface-design.md, partie 6.

- `App::apply_naming` écrit le compte rendu puis `chercher_mots` lance le fil `sv-mots` ; le résultat
  revient en `AppEvent::MotsTrouves`.
- `app::fin::Parcours` est l'étape vue par la page, sans fenêtre : liste ouverte et mots déjà traités,
  dernière étape, réunions en attente. L'essai `parcours_des_mots` le pilote avec une vraie page hors
  écran. Une seule liste est ouverte à la fois ; la fenêtre de fin et Vocabulaire > À vérifier montrent
  la même.
- Noms validés par le bouton (`NamingResult::suite`) : la fenêtre de fin s'ouvre à la place de l'écran
  des noms (« recherche », « mots », « fini »). Écran fermé autrement : une bulle « Vérifier »
  (`AppEvent::VoirMots`). WebView2 absent, ou nouvelle réunion commencée : la liste est remise à plus
  tard. Fermer la fenêtre qui la montre aussi.
- Les réunions en attente sont relues sur le disque hors du fil principal (`Evenement::Restes`) ; le
  compteur de la liste ouverte suit chaque action. Le compte rendu arrive coupé autour des mots douteux
  (`mots::souligner`).
- `mots::Verification` porte tout l'état (liste, son, délai), sans interface : c'est elle qui est testée.
  Elle ne compte pas dans `MeetingState::finishing` : rien n'est bloqué.
- Un passage est désigné par `output::Place` (segment, rang parmi les écritures identiques), stable
  quand d'autres mots du segment sont corrigés.
- `output::corriger` écrit le Markdown avant le JSON : si la seconde écriture échoue, un nouvel essai
  retrouve le mot.
- Le dictionnaire de Windows est lu par `orthographe::Patient`, hors de la borne de la dictée.
- Probabilité par mot de Whisper (`WhisperToken::token_probability`) : déjà calculée par whisper.cpp,
  donc sans coût, mais pas encore lue. `PieceTranscriber` ne rend que du texte nettoyé, à réaligner, et
  aucun seuil ne peut être choisi sans réunions d'essai annotées (lot 8).

### 6.3 Icône et identité de l'exe

`res/sooavoice.ico` (16 à 256 px, rendu de `ui::icons::app_rgba`, régénéré par le test
`genere_icone_exe`, vérifié par `icone_exe_a_jour`) est compilée par `build.rs` (`.rc` généré
dans OUT_DIR, `rc.exe` du Windows SDK) en ressource ICON 1 + VERSIONINFO, liée à l'exe ; le
manifeste reste passé à l'éditeur de liens (`/MANIFESTINPUT`), donc un seul RT_MANIFEST. Les
classes de fenêtre chargent cette ressource (`paint::exe_hicon`, tailles système). Au démarrage
en mode appli, `SetCurrentProcessExplicitAppUserModelID("Sooatek.Sooavoice")` (surveillant
compris, qui ne crée aucune fenêtre).

### 6.4 Mise à jour en un clic (`src/maj/`, `app/maj.rs`)

`maj::suivi` tient l'état, sans fenêtre, réseau ni horloge ; `app/maj.rs` le relie à l'App (`tic_maj`
chaque minute, `installer_maj` à chaque `refresh_ui`). Réseau, disque et relais vivent sur des fils à
part et répondent par `AppEvent::Maj`, avec un numéro d'opération : la réponse d'une opération annulée
est ignorée.

- **Rien du réseau n'est cru.** De la réponse de GitHub on garde le numéro (`X.Y.Z` strict), la taille
  et les nouveautés en texte brut. Nom et adresse de l'installateur sont refaits par `publication`.
  WinHTTP sans cookie, sans identification, redirections suivies à la main : `github.com/Flo976/sooavoice`
  puis les dépôts de fichiers de GitHub, et rien d'autre. L'empreinte vient du même endroit que le
  fichier : elle protège d'un fichier abîmé ou remplacé en route, pas d'un compte GitHub volé
  (l'installateur n'est pas signé).
- **Le fichier vérifié est le fichier lancé.** Dossier neuf au nom tiré au hasard ; fichier rouvert sans
  partage en écriture, puis SHA-256 calculé sur cette poignée, gardée jusqu'à ce que le relais ait la
  sienne, elle-même gardée jusqu'à la fin de l'installateur. En administrateur, le dossier est dans
  `ProgramData` (demandé à Windows, pas aux variables d'environnement), réservé à SYSTEM et aux
  administrateurs : un programme normal ne peut ni y poser une DLL, ni le remplacer.
- **Relais** (`sooavoice.exe maj-relais <installateur> <exe>`, traité avant tout le reste de `main`) :
  l'installateur arrête tout ce qui tourne depuis le dossier d'installation, donc le relais est une copie
  de l'exe rangée à côté de lui, avec les bibliothèques Visual C++. Dialogue par tubes : `pret`,
  `installer`, `fini <code>`, `vu`. Un tube fermé avant `installer` annule ; après, l'application est
  relancée, installation réussie ou non, avec `--apres-maj=<code>` (**à garder d'une version à l'autre** :
  c'est l'ancienne version qui le passe à la nouvelle).
- **Droits.** Relais, installateur et application relancée héritent du jeton de l'application. C'est
  nécessaire : `StopRunning` filtre par chemin, et Windows cache à un programme normal le chemin d'un
  programme en administrateur, qui ne serait donc pas arrêté.
- **Options** : toutes les tâches de l'assistant sont décochées. Une tâche décochée ne retire rien :
  l'icône du bureau et le démarrage avec Windows restent dans l'état voulu par l'utilisateur. Le test
  `options_de_l_installateur` échoue si `sooavoice.iss` gagne une tâche.

## 7. Dépendances Cargo (compatibles rustc 1.89)

Relevé crates.io du 01/11/2026. Les versions les plus récentes de `tray-icon` (0.26.1), `muda` (0.21.2),
`eframe/egui` (0.37) et `parking_lot` (0.13) exigent rustc ≥ 1.90 ou 1.95 : écartées ou figées plus bas.
Passer à une toolchain plus récente (`rustup update stable`) permettrait `tray-icon 0.26` sans autre changement
d'architecture.

```toml
[package]
name = "sooavoice"
version = "0.1.0"
edition = "2024"
rust-version = "1.89"
publish = false

[features]
default = ["cuda"]
cuda = ["whisper-rs/cuda"]

[dependencies]
# Transcription + VAD Silero (whisper.cpp 1.8.3 embarqué)
whisper-rs = { version = "0.16.0", features = ["tracing_backend"] }
nvml-wrapper = "0.13.0"              # sonde VRAM, nvml.dll chargée dynamiquement

# Audio
cpal = "0.18.2"                      # WASAPI partagé (+ loopback pour la v2)
rubato = "0.16.2"                    # rééchantillonnage → 16 kHz
hound = "3.5.1"                      # WAV (banc, exemples)

# Concurrence
crossbeam-channel = "0.5.17"

# Windows
windows = { version = "0.62.2", features = [
  "Win32_Foundation",
  "Win32_Graphics_Gdi",
  "Win32_Security",
  "Win32_System_Console",
  "Win32_System_DataExchange",
  "Win32_System_LibraryLoader",
  "Win32_System_Memory",
  "Win32_System_Ole",
  "Win32_System_Threading",
  "Win32_UI_HiDpi",
  "Win32_UI_Input_KeyboardAndMouse",
  "Win32_UI_Shell",
  "Win32_UI_WindowsAndMessaging",
  "Win32_UI_Controls",
] }
clipboard-win = "5.4.3"
global-hotkey = "0.9.0"
tray-icon = "0.24.2"                 # menus via tray_icon::menu (muda 0.19) ; 0.26 exige rustc 1.90
winreg = "0.56.0"

# Données, config, logs
serde = { version = "1.0.229", features = ["derive"] }
serde_json = "1.0.154"
toml = "1.1.8"
chrono = { version = "0.4.45", features = ["serde", "clock"] }
regex = "1.13.1"
unicode-normalization = "0.1.26"     # WER : NFC
tracing = "0.1.44"
tracing-subscriber = { version = "0.3.23", features = ["env-filter", "fmt"] }
tracing-appender = "0.2.5"
anyhow = "1.0.104"
thiserror = "2.0.21"

[build-dependencies]
embed-resource = "3.0.12"            # manifeste (PerMonitorV2, Common Controls v6) + icône de l'exe

[profile.release]
debug = false
lto = "thin"
codegen-units = 1
```

Écartées et pourquoi : `enigo` (inutile pour une seule fonction SendInput), `arboard` (pas d'accès à tous les
formats pour la restauration), `voice_activity_detector`/`ort` (seconde pile d'inférence ; repli possible),
`wasapi` (cpal suffit), `eframe`/`egui`/`winit`/`tao` (seconde boucle d'événements, MSRV, risque de vol de focus),
`rusqlite` (JSONL suffit), `directories` (ajoute un sous-dossier `config` non voulu), `single-instance`
(non maintenu depuis 2021, un mutex nommé suffit), `auto-launch` (deux lignes de registre), tokio.

## 8. Points à mesurer et risques (récapitulatif honnête)

| Sujet | Statut | Comment trancher |
|---|---|---|
| Compilation whisper-rs 0.16 + CUDA 13.1 + MSVC 14.44, sm_120 | non testé | lot 0 / sonde de l'agent qui initialise le dépôt |
| DLL CUDA à côté de l'exe | à faire dans `build.ps1` | lancer l'exe hors de l'environnement de build |
| Coût CPU du VAD à fenêtre glissante | estimé (~500 passes/s) | `demo_audio`, K = 8 / 16 |
| Latence turbo GPU, greedy vs beam 5, f16 vs q8_0 | estimée 150-400 ms | banc `--replay` |
| WER < 5 % en français lu | inconnu | banc sur 10 min de Florent |
| Effet du prompt de vocabulaire (gain sur les noms propres, hallucinations sur segments courts) | inconnu | banc avec / sans `--no-prompt` |
| Ponctuation finale et majuscule de Whisper quand une pause coupe une phrase en deux | problème attendu | `continuation_case = "smart"` à évaluer en usage |
| Caractères perdus par certaines applis avec SendInput Unicode | à tester | matrice de l'agent 3 |
| Abandon (abort) de ggml sur erreur CUDA en cours de calcul | non couvert | marqueur de crash ; isolation en processus en v2 si nécessaire |
| Menu contextuel du bouton flottant qui prend le focus | limite acceptée | documentée |
| Latence CPU de secours > 1 s | attendu | mode dégradé signalé |
