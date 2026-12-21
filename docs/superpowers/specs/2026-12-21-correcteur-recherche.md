# Correcteur : recherche et lecture du code (21/12/2026)

Produit par une recherche multi-agents puis contre-vérifié. [V] vérifié sur la source, [E] estimé, [S] source secondaire.

# Synthèse : correcteur automatique local pour Sooavoice

Chemins relatifs à `C:/Users/Florent Didelot/dev/sooavoice-correcteur/`. Cette synthèse reprend les lectures et recherches fournies. Les contre-vérifications priment sur elles. Je n'ai rien relu, rien lancé et rien modifié. Notation : [V] vérifié sur la source citée, [E] estimé, [S] source secondaire.

## 1. Ce que le code existant offre et où s'y accrocher

### Commandes vocales (`src/voicecmd.rs`, 1587 lignes)

**Règle « dit seul entre deux pauses »**
- `short_segment` (voicecmd.rs:292-300) applique des plafonds de taille : malgache simple à 3 mots et 14 caractères compacts (voicecmd.rs:286-289), « Fafao daholo » à 4 mots et 22 caractères.
- Un segment coupé de force n'est jamais une commande, pas plus que celui qui le suit (app.rs:135-138, 240-243).

**Correspondance approximative**
- `Keyword::accepts` (voicecmd.rs:133-148) : forme connue, sinon refus si la forme est dans `excluded`, sinon une lettre d'écart (Levenshtein, voicecmd.rs:743-757) si la même initiale est respectée et la longueur va de `fuzzy_min_chars` à 12.
- Constantes : APETAHO, FAFAO, DAHOLO, ALEFA (voicecmd.rs:152-196), AJANONY, ENY, TSIA (voicecmd.rs:200-240).
- `FRENCH_GUARD` (voicecmd.rs:508-516) et `french_risk` (voicecmd.rs:520-533) servent à l'apprentissage.

**Points d'accroche pour la nouvelle commande**
- Ajouter `Command::Correct` dans l'enum (voicecmd.rs:56-65). L'enum est sérialisable par serde, donc transportable par le relais.
- Ajouter une `const <MOT>: Keyword` après voicecmd.rs:194.
- Ajouter un reconnaisseur `CorrectCommand` sur le modèle de `PasteCommand::matches` (voicecmd.rs:342-347), avec `prep_variants` (voicecmd.rs:303-308).
- Dans `app.rs`, le reconnaisseur doit être évalué **à la ligne 360**, comme `clean_cmd`. Cela le place avant la sortie anticipée d'Apetaho et d'Alefa (app.rs:361-385), sinon le suivi des coupes forcées est faussé. Les branches du pilote (app.rs:303-358) sortent avant toute reconnaissance de commande.
- Collisions non testées aujourd'hui : ni `what()` (voicecmd.rs:1326-1341) ni `Matchers` (apprendre.rs:101-125) ne couvrent Ajanony, Eny et Tsia. Il faut les ajouter.

**Autres fichiers à toucher**
- `types.rs` : `CommandSettings` (types.rs:852-896) et son `Default` (types.rs:1414-1423), plus `MenuAction` (types.rs:618-628).
- `config.rs` : nettoyage des variantes (config.rs:357-361) et test (config.rs:796-815).
- `apprendre.rs` :
  - l'enum `Keyword` et `ALL` (apprendre.rs:29-37 ; `ALL` passe de `[Keyword; 4]` à 5) ;
  - les `match` de `name`, `action`, `pronunciation`, `meaning`, `field`, `limits`, `variants_mut` (apprendre.rs:39-97) ;
  - `Matchers` (apprendre.rs:101-125).
- `vocab.rs` : `COMMAND_PROMPT` (vocab.rs:33) et le test (vocab.rs:1211). Attention : `PILOT_PROMPT` exclut volontairement Eny (vocab.rs:34-39), parce qu'un mot présent dans le prompt peut être recopié sur un bruit. Ce risque est à mesurer.
- Menus : app.rs:2067-2095, ui/tray.rs:74-78, 588-592.
- Documentation : README.md:262-265, docs/UTILISATION.md:183-189.

### Tampon de ce que Sooavoice a tapé

**Structure**
- `CleanCtx.typed: Mutex<TypedBuffer>` (app.rs:201).
- `TypedBuffer` (erase.rs:34-40) enveloppe `ContextBuffer` (crates/sooavoice-proto/src/erase.rs:21-24).
- C'est **une seule `String`, sans frontière de phrase ni de segment**, bornée à 10 000 caractères (proto erase.rs:16). Un `\n` ou un `\t` la vide.

**Invalidation** dès que l'un de ces éléments change :
- `hwnd`, `focus`, `epoch` ;
- `strict_seq` : toute frappe ou clic réel (userinput.rs:156-181 ; `CleanCtx::context`, app.rs:254-256) ;
- une livraison ratée (app.rs:269-276) ;
- Apetaho ou Alefa (app.rs:376-379).

**Fonctions réutilisables**
- `text_in` (erase.rs:49), `record` (erase.rs:56), `truncate` (erase.rs:70).
- `plan` et `clusters` (proto erase.rs:115-149, 206-236).
- `erase_guards` (inject.rs:191-209), `send_backspaces` (inject.rs:227-261), `inject_into` (inject.rs:41-81).
- `run_clean_command` sert de modèle complet (app.rs:771-912 ; cœur à 811-853 ; journal à 892-906).

**Contrainte corrigée par la contre-vérification**
- `deliver()` prend `INPUT_LOCK` dès app.rs:296, et `output_loop` traite les phrases une par une (app.rs:280-286).
- L'inférence doit donc tourner **dans un thread à part**. Ce thread reprend `INPUT_LOCK` au moment d'écrire et revérifie que le contexte et `text_in` n'ont pas changé.
- `INPUT_LOCK` est aussi pris par `capture_selection` (app.rs:1918) et par le pilote.
- Pour mettre `*last` à jour, garder `seq()` pour la jonction (app.rs:441, 840) et `strict_seq` pour le tampon.

**Relecture de l'écran : elle existe** (contre-vérification)
- UI Automation `ValuePattern` (src/pilot/chatgpt.rs:8-62, avec `same_text` l.27), activée par la feature `Win32_UI_Accessibility` (Cargo.toml:34).
- Capture de la sélection par Ctrl+C (src/win/selection.rs:20).

### Vocabulaire

**Fichiers** : `vocabulaire.txt`, `vocabulaire-prompt.txt` et `remplacements.tsv` dans `%APPDATA%\Sooavoice\` (vocab.rs:5-8).

**Instantané `VocabSnapshot`** (types.rs:165-170) : il contient `words`, `replacements` et `prompt`. Il est déjà diffusé au thread de sortie par `App::push_vocab` (app.rs:2371-2380).

**`apply_replacements`** (vocab.rs:783-836)
- Correspondance exacte, insensible à la casse, sur mots entiers, en une seule passe, la règle la plus longue gagnant.
- Aucune correspondance floue.

**Les deux exemples aujourd'hui**
- « cloud code » : aucune règle. Il existe seulement `claude code` et `clode code` → Claude Code (assets/remplacements-base.tsv:70-71).
- « Soavoice » : aucune règle. Il existe `soit voice`, `sois voice`, `soi voice`, `soit voix` (l.12-16).

**Fonctions privées utiles au gardien** : `soft()` (vocab.rs:492), `plain_words()` (vocab.rs:499), `split_sentences()` (vocab.rs:543), `key()` (vocab.rs:167).

**Nettoyage déjà fait** par `clean_transcript_ex` (vocab.rs:626-670) et `postprocess` (engine.rs:928-946) : annotations, hallucinations, boucles répétées 4 fois ou plus (`collapse_loops`, vocab.rs:563).

**Ce qui manque** : hésitations, mots doublés isolés, orthographe et accords.

### Mesure de l'écart entre deux textes (`src/wer.rs`)
- `normalize_numbers` (wer.rs:83) et `punct_tokens` (wer.rs:143) sont réutilisables.
- `word_errors` (wer.rs:184) ne rend que le compte. Il faut y ajouter le retour arrière pour obtenir l'alignement.

### Moteur et matériel

**Un binaire par famille de carte**
- Feature `cuda` par défaut, `vulkan` en remplacement (Cargo.toml:15-20).
- Choix à l'installation par `Win32_VideoController` (install.ps1:31-37).

**Détection**
- `list_devices`, `integrated_gpu` et `probe_gpu` (engine.rs:102-188).
- Mémoire vidéo exigée : max(taille du modèle + 700 Mio, 3000 Mo) (engine.rs:446-448).
- Le circuit intégré est dispensé de cette condition en Vulkan (engine.rs:465-468).
- Piège : `integrated_gpu` classe « Arc » comme carte dédiée (engine.rs:156). Les iGPU « Intel(R) Arc(TM) Graphics » ne passent donc en intégrés que si ggml les déclare de type IGPU (engine.rs:131).

**Chauffe et bascule**
- Chauffe chronométrée sur 1 s de silence (engine.rs:724-749).
- `SlowMonitor` (engine.rs:539-565).

**ggml est lié en statique** par whisper-rs 0.16 (Cargo.toml:24). Lier `llama-cpp-2` dans le même exe provoque des symboles en double (LNK2005) [V]. D'où le choix d'un sous-processus.

**ONNX est déjà présent** : sherpa-onnx 2.0.1 en DLL différée (Cargo.toml:44-47). Ajouter `ort` ou ONNX Runtime GenAI risque un conflit de version.

### Modèle de langue existant

**Magnitude** : un service externe sur 127.0.0.1:10100, installé à la main, pas par l'installateur.
- Modèle Qwen4-35B-A3B NVFP4, qui demande une grosse carte NVIDIA.
- Ne garde qu'un modèle actif à la fois : y charger un correcteur déchargerait Freefall.
- **Inadapté au correcteur.**

**À réutiliser** : le client HTTP écrit à la main, `request` (src/pilot/magnitude.rs:137, à rendre `pub(crate)`) et `dechunk` (magnitude.rs:172), le faux serveur `serve_rec` (magnitude.rs:232) et le motif `check` / `warm_up` (magnitude.rs:34-122 ; pilot/mod.rs:1046-1090).

**Modèles distants** : le pilote lance aussi Claude Code (src/pilot/claude.rs:1-14) et ChatGPT Desktop (src/pilot/chatgpt.rs:1-4). Ils sont hors sujet, puisque le correcteur doit rester local.

### Installation

**Poids des installateurs** : 528 Mo pour la variante CUDA, à cause de cuBLAS (environ 500 Mo), et 15 Mo pour la variante Vulkan (README.md:61-64). Aucun modèle n'est inclus (installer/sooavoice.iss:4-5).

**Modèles** téléchargés par `scripts/fetch-models.ps1` :
- manifeste : nom, URL, taille, SHA-256 (fetch-models.ps1:28-38) ;
- reprise avec `curl -C -` (fetch-models.ps1:65-75), vérification (fetch-models.ps1:58-62) ;
- groupe optionnel `-Candidates` (fetch-models.ps1:45-54) ;
- dossier `models_dir()` (config.rs:163-165).

**Côté Rust** : pas de client HTTP, pas de vérification par hash. Le code teste seulement que le fichier existe (engine.rs:420-421). `sha2` n'est présent que dans Cargo.lock, sans être une dépendance directe.

## 2. Modèles candidats

### Modèles de langue généralistes

Tailles en Go décimaux [V]. Vitesses [E], pour environ 300 à 400 jetons de prompt et 40 de sortie, serveur déjà chargé.

| Modèle | Q4_K_M / Q8_0 | Français | iGPU 780M/880M | CPU 8 cœurs | NVIDIA | Licence |
|---|---|---|---|---|---|---|
| Qwen3.5-0.8B | 0,53 / 0,81 | trop faible [E] | <0,6 s | ~0,8 s | <0,3 s | Apache-2.0 |
| Luth-1.7B-Instruct (réglage fin français de Qwen3) | non vérifié | +3,1 ifeval-fr, +21 mmlu-fr par rapport à Qwen3-1.7B [V] | ~1 s | ~1,5-2 s | <0,4 s | Apache-2.0 [V, contre-vérification] |
| **Qwen3.5-2B** | 1,28 / 2,01 | MMMLU 56,9 ; français non cité explicitement | ~0,85-1,1 s | ~1,2-2 s | ~0,3 s | Apache-2.0 |
| **Ministral-3-3B-2512** | 2,15 (Q4) | français officiel ; température conseillée < 0,1 | ~1,5 s | ~2-3 s | ~0,4 s | Apache-2.0 |
| SmolLM3-3B | 1,92 / 3,28 | 6 langues dont le français | ~1,4 s | ~2-3 s | ~0,4 s | Apache-2.0 |
| **Qwen3.5-4B** | 2,74 / 4,48 | MMMLU 76,1 ; raisonnement à couper | ~1,8-2,4 s (24,8 t/s mesurés sur 780M [S]) | ~2,4-4,5 s | ~0,5 s | Apache-2.0 |
| Gemma 4 E2B | 3,11 / 5,05 | MMMLU 67,4 | ~1,5-2 s | ~2-3 s | ~0,4 s | Apache-2.0 |
| Gemma 4 E4B | 4,98 / 8,19 | MMMLU 76,6 | ~3 s | ~5 s | ~0,6 s | Apache-2.0 |
| **Ministral-3-8B-2512** | 5,20 / 9,03 | Mistral, français officiel | ~4 s | ~6-8 s | ~0,6-0,8 s | Apache-2.0 |
| Qwen3.5-9B | 5,68 / 9,53 | CARTE 72,8 [S] | ~4,5 s | ~7-9 s | ~0,7-0,9 s | Apache-2.0 |
| Gemma 4 12B | 7,12 / 12,67 | MMMLU 83,4 | trop lent | trop lent | ~1 s | Apache-2.0 |
| Mistral Small 3.2 24B | 14,33 (Q4) | en tête de l'Arena français [S] | non | non | ≥16 Go ; ~1,5 s | Apache-2.0 |

**À écarter**
- Gemma 3 et 3n, Llama 3.2 : licences contraignantes et dépôts à accès contrôlé manuel, ce qui gêne un téléchargement automatique.
- LFM2.5 : usage commercial gratuit seulement sous 10 M$ de chiffre d'affaires annuel.
- Granite : faible en français. Le Q4_K_M de H-Tiny fait 4,23 Go, pas 3,96.
- Lucie, Salamandra : réglage d'instructions faible ou centré sur d'autres langues.

**Mémoire** : le fichier, plus un cache KV d'environ 0,2 à 0,5 Go pour 1 à 2 K de contexte [E]. Sur un iGPU, tout sort de la RAM du PC, en plus de Whisper turbo (environ 2,15 Go, docs/MESURES.md:415-419).

### Recommandation par palier matériel

**CPU seul**
- Par défaut : règles et vocabulaire déterministes, sans modèle.
- Modèle en option : Qwen3.5-2B Q4_K_M, ou Luth-1.7B si le banc le confirme.
- Q4_K_M pour la vitesse. Coût visé ≤ 2 s.

**iGPU (Radeon 780M/880M, Intel Arc intégré) en Vulkan**
- Par défaut : Qwen3.5-2B, ou Ministral-3-3B s'il est meilleur au banc en français.
- Qwen3.5-4B en option « Priorité à la qualité ».

**NVIDIA**
- Carte de 8 Go ou moins : Qwen3.5-4B. Whisper prend environ 2 Go et le seuil de 3 Go libres reste exigé.
- Carte de 12 Go ou plus : Ministral-3-8B ou Qwen3.5-9B.

**Commun à tous les paliers** : température 0, raisonnement désactivé, sortie bornée.

### Options dédiées

**Modèles seq2seq de correction (GEC)**
- MinatoKun (mBARThez avec LoRA) : CC BY-SA, F0,5 0,821, mais il modifie environ 14 % des textes corrects et n'est pas fait pour l'oral.
- fdemelo T5 : MIT, orthographe et ponctuation seulement, sans métrique.
- Polo et MoguMogu : aucune licence, donc non redistribuables.
- Aucun n'est publié en ONNX ni en GGUF. Il faudrait les convertir et ajouter un moteur (ort, candle, CTranslate2).
- **Pas de V1.**

**Ponctuation** : Horizon-Labs, Apache-2.0, ONNX int8 de 268 Mo, environ 140 M paramètres. Mais Whisper ponctue déjà aussi bien (F1 0,796 contre 0,778), et ce modèle perd la casse d'origine. **Inutile.**

**Règles**
- Grammalecte : GPL, en Python. LanguageTool : Java. Les deux sont réservés au banc, comme oracle.
- grammaria (Rust, règles françaises de LanguageTool) : licence non affichée, à évaluer.
- spellbook avec les dictionnaires Hunspell de Dicollecte (MPL 2.0) : possible pour l'orthographe.
- nlprule : pas de français.

**Hésitations et doublons** : par règles en Rust, sans modèle.

## 3. Architecture pour garantir le sens

**Moteur** : `llama-server` (llama.cpp officiel) en sous-processus résident.
- Écoute sur 127.0.0.1, port choisi au lancement, placé dans un job Windows `KILL_ON_JOB_CLOSE` sur le modèle de freefall.rs:289-342.
- Un binaire par variante : CPU 27,7 Mo, Vulkan 31,1 Mo, CUDA 13.5 à 239,7 Mo plus cudart 426 Mo (build b13559 [V]).
- Pour CUDA, mieux vaut compiler llama-server avec la même chaîne CUDA 13.1 (scripts/env.ps1:34-50) afin de réutiliser `cublas64_13.dll`. La compatibilité des archives CUDA 13.5 avec ces DLL n'est pas vérifiée.
- Figer une build testée : la 780M a régressé de 10 à 19 % en lecture du prompt entre deux builds (issue #33625 [V]).

**Chaîne, dans un thread `sv-correct` séparé de `sv-output`**

0. **Capture**, sous le mutex du tampon, brièvement : `tctx = cc.context(hwnd, focus)`, `orig = buf.text_in(&tctx)`, découpé en phrases (logique de `split_sentences`, vocab.rs:543). Refuser si `orig` contient des extensions, ZWJ, drapeaux ou paires de substitution (exposer `is_extender` et `is_regional_indicator`, proto erase.rs:190-202). Relecture UI Automation facultative pour vérifier que le champ se termine par `orig` (motif de chatgpt.rs:53-62). Sans UIA, le tampon est la seule référence.
1. **Passe déterministe**
   - `apply_replacements` avec la table de l'utilisateur.
   - Nouveaux remplacements flous vers `snapshot.words` : clé phonétique simplifiée ou Levenshtein ≤ 40 % des lettres, au plus 3 mots, jamais depuis un mot qui est lui-même du vocabulaire. Cela couvre « cloud code » → « Claude Code » et « Soavoice » → « Sooavoice ».
   - Suppression des hésitations et des doublons.
   - Ajouter en dur `cloud code → Claude Code` et `soavoice → Sooavoice` dans assets/remplacements-base.tsv : ce sont des bigrammes ou des mots non français, conformes à l'en-tête du TSV.
2. **Modèle**
   - Une phrase à la fois, précédée d'une consigne de correction minimale qui fait partie du prompt système en cache (`cache_prompt`, `--keep`).
   - Température 0, raisonnement coupé, `n_predict` ≤ 1,5 × la longueur de la source.
   - Grammaire GBNF de forme seulement : une ligne, longueur bornée par `x{0,N}`.
   - Délai maximal (voir §6). Au-delà, la phrase reste inchangée.
3. **Gardien en Rust**, un module pur et testé
   - Découpe source et candidat avec `punct_tokens`, en coupant aussi sur les apostrophes.
   - Aligne par Levenshtein avec retour arrière, puis regroupe les écarts en éditions.
   - Type chaque édition et **refuse tout ce qui n'est pas dans la liste blanche**.
   - Vérifie ensuite les invariants, en second filet indépendant de l'alignement.
4. **Repli par phrase** : une seule édition refusée ou un invariant violé, et toute la phrase garde son texte d'origine. Il n'y a jamais d'accord appliqué à moitié.
5. **Écriture**, sous `INPUT_LOCK`
   - Refaire `erase_guards`, vérifier que `cc.context() == tctx` et que `text_in == orig`.
   - Calculer le plus long préfixe commun sur une frontière de groupe, faire `send_backspaces(clusters(suffixe_orig))`, puis `inject_into(suffixe_corrigé)`.
   - Mettre le tampon à jour par `truncate` puis `record`, seulement si le contexte n'a pas changé (comme app.rs:839-844). Sinon `clear()` et `*last = None`.
6. **Journal et annulation** : garder `orig` et la correction pour l'annulation, et journaliser via `History::append` (history.rs:53).

### Éditions permises (liste blanche, tout le reste est refusé)

| Type | Règle | Exclusions |
|---|---|---|
| CASSE | égal après passage en minuscules | sauf jetons d'entités (voir invariants) hors édition VOCAB |
| PONCT | ajout, retrait ou remplacement de `, ; : . … !` | `?` ajouté ou retiré : refusé |
| ACCENT | égal sans diacritiques (table fixe) | a/à, ou/où, sur/sûr admis car homophones, mais comptés à part et désactivables (V1 prudente : liste fermée) |
| FINALE | même radical (préfixe ≥ longueur − 4, au moins 3 lettres), finales dans {é, ée, és, ées, er, ez, ai, ais, ait, aient} ou {∅, e, s, es, x, nt, ent} | changement de temps non homophone |
| ÉLISION / TRAIT D'UNION | égal sans séparateurs | liste noire : peut être / peut-être, etc. |
| HÉSITATION | suppression seule de {euh, heu, euhm, hum, hmm, ben, bah} | jamais bon, bien, alors ; jamais d'insertion |
| DOUBLON | suppression d'un jeton identique à son voisin | nous nous, vous vous, que que, etc. |
| VOCAB | cible = entrée de `words()` ou de `replacements()`, au plus 3 mots, source proche | source qui est déjà un mot du vocabulaire |
| NE | insertion de ne/n' seulement si pas, jamais, rien, plus, personne ou aucun suit | jamais de suppression |

### Invariants (calculés sur la source S et le résultat R, égalité obligatoire)
1. Multiensemble des nombres après `normalize_numbers` (wer.rs:83), avec un/une = 1.
2. Comptes des négations : pas, jamais, rien, personne, aucun(e), plus, sans, ni, non, guère.
3. Entités inchangées hors VOCAB : majuscule hors début de phrase, chiffres, `@`, `://`, CamelCase, sigles.
4. Mois, jours, heures et unités, devises.
5. Multiensembles des pronoms sujets, des connecteurs (mais, donc, ou, et, si, car) et des quantifieurs.
6. Plafonds [E, à calibrer] :
   - nombre d'éditions ≤ max(2, ⌈0,25 × mots⌉) ;
   - distance en lettres ≤ 20 % de la source ;
   - aucune ligne ajoutée ;
   - ni guillemets, ni markdown, ni préambule ajoutés.
7. Paires adverses en tests unitaires `#[cfg(test)]`, toutes refusées : « ne viens pas » → « viens », « 12 mars » → « 13 mars », « Paul » → « Pierre », « viens ? » → « viens. », « peut être » → « peut-être », « nous nous voyons » → « nous voyons ».

Le contrôle sémantique par NLI ou embeddings est écarté en V1 : ces modèles sont faibles sur la négation [V] et ajoutent de la latence. Ils restent utiles comme outil du banc.

## 4. Protocole de mesure

**Une sous-commande de banc**, sur le modèle de `src/bench.rs` et `apprendre.rs`, avec un rapport Markdown dans `%LOCALAPPDATA%\Sooavoice\banc\`.

**Jeu de phrases**
- 300 à 500 phrases dictées réelles, prises dans l'historique (`History::recent`, history.rs:92) avec l'accord des testeurs.
- Environ 100 phrases piégées : chiffres, dates, négations, noms, « nous nous », « peut être », questions, phrases déjà correctes.

**Annotation** : deux annotateurs écrivent chacun une correction minimale de référence et typent les éditions. Accord κ ≥ 0,6, puis arbitrage.

**Métriques**
- Précision, rappel et F0,5 des éditions, par type, à la façon d'ERRANT, en réutilisant l'extraction du gardien.
- Sens modifié :
  - (a) automatique : part des sorties brutes qui violent un invariant, puis part après le gardien, qui doit être nulle par construction ;
  - (b) humain, à l'aveugle : une modification est comptée dès qu'un annotateur répond « changé » ou « doute ».
- Taux de non-intervention sur les phrases déjà correctes.
- Taux d'aggravation (faute introduite).
- Taux de repli par phrase.
- Latence médiane et p95, par palier.
- Temps de transcription pendant et après la correction, sur iGPU.

**Seuils [E, à décider]**
- Sens modifié après gardien : 0 sur n ≥ 300. La borne haute à 95 % vaut alors environ 1 % (règle de trois). Viser 1000 phrases pour 0,3 %.
- Précision des éditions ≥ 0,90.
- Non-intervention ≥ 98 %.
- Rappel d'environ 0,5 acceptable en V1.
- Latence p95 dans le délai fixé au §6.

**Comparaisons** : Grammalecte comme oracle hors produit. Chaque modèle et chaque palier passent sur le même jeu.

## 5. Délais estimés [E]

| Palier | Modèle | Correction d'une phrase (cache chaud) | Premier appel |
|---|---|---|---|
| NVIDIA milieu de gamme | 4B Q4 | ~0,45-0,5 s | +1-3 s de chargement |
| NVIDIA ≥ 12 Go | 8B Q4 | ~0,7-0,9 s | idem |
| Radeon 780M/880M, Vulkan | 2B Q4 | ~0,85-1,1 s | +1-3 s, plus la compilation des pipelines Vulkan au premier lancement |
| Radeon 780M/880M, Vulkan | 4B Q4 | ~1,8-2,4 s | idem |
| Intel Arc 140V | 2B Q4 | ~0,85-1 s | idem |
| CPU 8 cœurs | 1,5-2B Q4 | ~1,2-2 s | +1-3 s |
| CPU 8 cœurs | 3-4B Q4 | ~2,4-4,5 s | idem |

Ajouter environ 50 ms d'aller-retour HTTP et environ 50 ms pour le gardien. La génération domine le délai : passer à une sortie en liste d'éditions (option B, grammaire dynamique) pourrait diviser ce poste par 2 à 4. C'est à garder pour une V2.

**Effet sur la Radeon 880M (≈ 2,1 s par phrase de transcription)**
- La correction se lance à la commande. Elle ne s'ajoute pas à chaque phrase dictée.
- Mais Whisper et le modèle partagent la puce et la RAM. Il faut les sérialiser : mettre en file la transcription des segments suivants, ou suspendre la correction si une transcription est en cours.
- Avec un 2B, une correction de 1 à 3 phrases devrait prendre 1 à 3 s. Avec un 4B, 2 à 7 s.
- Prévoir 1,5 à 3 Go de RAM de plus.
- Il faut une chauffe chronométrée du modèle, comme engine.rs:735-749, et un repli automatique vers un modèle plus petit ou vers la passe déterministe seule.
- Les 2,1 s du testeur restent ambigus : GPU ou CPU, inférence seule ou latence totale (voir contre-vérification).

## 6. Propositions pour les points non décidés

### Mots malgaches candidats
Le sens et la grammaire sont à confirmer par un locuteur. Les transcriptions doivent être validées au banc (voicecmd.rs:1491-1518, `testdata/commandes-mg`).

1. **Ahitsio** (« redresse-le, corrige-le », de *hitsy*, droit ; *manitsy* = corriger).
   - Prononciation « a-i-tsiou », h presque muet.
   - 7 lettres, `fuzzy_min_chars` 6.
   - Distance > 1 de toutes les formes d'Apetaho, Alefa et Ajanony d'après le code, mais c'est la 4e commande en « a ».
   - Risques en français : « ah, ciao », « aïe tsio ». Les mettre en `excluded` ou dans `FRENCH_GUARD` si le banc les produit.
   - **Premier choix**, pour son sens exact.
2. **Amboary** (« répare-le », de *amboatra*).
   - Prononciation « am-bou-ari ».
   - Très loin des autres mots-clés, même avec l'initiale « a ».
   - Risques : « en bois rit », « Ambroise ».
3. **Hatsarao** (« améliore-le », de *tsara*, bon).
   - Prononciation « a-tsa-raou ».
   - L'initiale h est nouvelle, mais Whisper la laissera probablement tomber (« atsarao »). Il faudrait alors lister les deux initiales dans `forms`.
   - Risque : « à ça rao ».

Pour les trois mots :
- éviter tout dérivé de *ova* (« changer »), contraire à l'esprit « le sens ne change pas » ;
- ajouter un test de non-collision avec `PilotWords`.

### Portée de la correction
- **Par défaut : le tampon courant**, c'est-à-dire tout ce que Sooavoice a tapé depuis la dernière action de l'utilisateur dans ce champ. Il est déjà invalidé par toute frappe ou tout clic.
- Plafond d'environ 3 phrases ou 600 caractères, en commençant par la fin.
- Il faut ajouter à `TypedBuffer` un vecteur d'offsets par segment, pour découper proprement et ne réécrire qu'à partir de la première phrase modifiée.

### Remplacement direct ou aperçu, et annulation
- **Remplacement direct**, en ne réécrivant que le suffixe modifié, suivi d'une notification qui montre l'écart, avec un bouton Annuler.
- L'annulation retape `orig` par le même mécanisme, tant que le contexte n'a pas changé.
- Ne pas passer par le presse-papiers pour conserver l'original, car son contenu serait écrasé.
- Aperçu ou confirmation seulement en option, ou au-delà de N éditions.
- Documenter que Ctrl+Z dans l'application cible verra des dizaines d'actions séparées.

### Délai acceptable
- Viser une médiane ≤ 1,5 s et un p95 ≤ 3 s.
- Délai maximal : 4 s sur iGPU ou CPU, 2 s sur NVIDIA. Au-delà, rien n'est modifié et une notification « correction abandonnée » s'affiche.
- Retour visuel immédiat (son ou icône) dès que la commande est reconnue.

### Embarqué ou téléchargé à la demande
- **Moteur embarqué** dans l'installateur : llama-server en CPU ou Vulkan, environ 30 Mo ; en CUDA, recompilé contre le cuBLAS déjà livré.
- **Modèle à la demande** :
  - entrée `-Correcteur` dans fetch-models.ps1, avec une révision Hugging Face figée et un SHA-256 ;
  - case décochée dans `[Tasks]` de l'installateur (installer/sooavoice.iss:46-49, 99-113) ;
  - variable `SOOAVOICE_SANS_CORRECTEUR` dans install.ps1 ;
  - mettre à jour le total « 1,9 Go » aux 5 endroits où il apparaît ;
  - côté Rust : un réglage `correcteur_model`, un SHA-256 recalculé avant le premier chargement (ajouter `sha2` en dépendance directe), et une notification qui renvoie vers fetch-models.ps1 si le modèle manque.
- La passe déterministe (vocabulaire, hésitations, doublons) fonctionne même sans modèle.

## 7. Risques et inconnues

**Risques**
- **Écran différent du tampon.** La correction automatique de l'application cible (Word, Outlook) rend le tampon faux, et les Retour arrière peuvent effacer du texte de l'utilisateur. UIA réduit ce risque là où il est disponible.
- **Échec à mi-chemin.** Si l'effacement réussit mais que le retapage est interrompu, `type_unicode` met le reste au presse-papiers (inject.rs:492-496). Il faut une récupération de `orig`.
- **Popups d'autocomplétion, IME, relais distant.** Le relais demande une nouvelle commande de protocole, car son tampon est séparé.
- **Concurrence sur l'iGPU** entre Whisper et le modèle : la mémoire partagée peut aller jusqu'à la saturation de la RAM.
- **Modèles** : Qwen3.5 a le raisonnement actif par défaut selon sa fiche, avec des boucles signalées sur le 2B. Les grammaires GBNF ont des lenteurs connues avec les formes très optionnelles. Pas de mesure publique de sur-correction en français.
- **Prompt de Whisper** : ajouter le mot au `COMMAND_PROMPT` peut le faire recopier sur un bruit.
- **Détection des iGPU Intel « Arc »** (engine.rs:156) : le mauvais palier pourrait être choisi.
- **Unités mélangées** dans les sources : Go et Gio.

**Non vérifié**
- Aucun débit mesuré sur la 880M elle-même. Les chiffres viennent de la 780M (une seule source [S]).
- Scores CARTE, Arena et IFEval [S].
- Tailles GGUF de Luth.
- Nombre de paramètres de MinatoKun.
- Scores F1 d'Horizon.
- Compatibilité des DLL cudart et cuBLAS entre CUDA 13.1 et 13.5.
- API GBNF de `llama-cpp-2`.
- Licence de Qwen4 et de Mistral Small 4.
- Temps de chargement réel et compilation Vulkan à froid.
- Sens et usage des mots malgaches proposés.
- Origine des 2,1 s du testeur.
- grammaria : licence et qualité.

**À mesurer en premier sur la machine du testeur**
- `llama-bench -p 400 -n 40` avec Qwen3.5-2B et 4B.
- Temps de chargement et de première compilation Vulkan.
- Coût de la grammaire par rapport à une génération libre.
- Temps de transcription pendant qu'une correction tourne.