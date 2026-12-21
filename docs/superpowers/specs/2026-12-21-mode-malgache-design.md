# Mode malgache dans Sooavoice : contrat

Écrit le 21/12/2026, branche `mode-malgache` (arbre `dev/sooavoice-malgache`, parti de `main` 9c10a4a).
Statut : **validé par l'utilisateur le 21/12/2026** (D1 à D5).

## 1. Réponse à la question : oui, ça peut tourner sur ce PC

Modèle retenu : **`Flo976/w2v-bert-malagasy`** (w2v-BERT 2.0 CTC, 606 M paramètres, CC-BY-4.0),
révision Hugging Face `fbd26491a5b1320a3f2f55aa33d7eba209133bb7`.

- Déjà présent dans WSL (Ubuntu-24.04) : `~/milo-stt/models/mg-court-best/model.safetensors`, identique
  octet pour octet au fichier publié (SHA-256 `274fa482…5502e`, vérifié le 21/12/2026). Rien à télécharger.
- Justesse mesurée par l'utilisateur (banc `~/milo-stt`, locuteurs jamais vus, phrases de 2 à 8 s, régime de la dictée) :

| Modèle | WER phrases 2-8 s | WER extraits longs |
|---|---|---|
| **w2v-bert-malagasy** (glouton) | **14,3 %** | 12,0 % |
| w2v-bert-malagasy int8 ONNX (1 500 phrases) | 14,4 % (écart non significatif) | non mesuré |
| whisper-malagasy-medium (obsolète, AGPL) | 21,5 % | 13,1 % |
| Whisper actuel forcé en malgache | non mesuré | non mesuré |

- Vitesse publiée (int8, ce même processeur Core Ultra 7 265K, sans GPU) : 0,49 à 0,63 s par phrase de 5 s,
  1,6 Go de mémoire. À remesurer dans Sooavoice.
- Écartés : le Whisper malgache (moins juste, hallucine, AGPL, déclaré obsolète, conversion ggml incomplète :
  il manque `vocab.json` et `added_tokens.json`) ; KenLM et le modèle de ponctuation (version 2, voir §7).

## 2. Conversion nécessaire

Le moteur de Sooavoice ne lit que Whisper (whisper.cpp). Le w2v-BERT passera par **sherpa-onnx**, déjà présent
pour les réunions (même `onnxruntime.dll`, extracteur de caractéristiques intégré : rien à réécrire en Rust).

- **sherpa-onnx 2.0.1 → 2.0.4** : seule version dont le crate Rust connaît `OfflineW2vBertCtcModelConfig`.
  Effet de bord : diarisation et voix de synthèse à retester.
- **Réexport** : le `model.onnx` int8 publié n'a pas le format que sherpa exige (métadonnée `model_type`,
  entrées `input_features`/`input_lengths`, sortie en log-probabilités). Sherpa le refuse **en terminant le
  processus**. Il faut le réexporter depuis le fp32 avec `sherpa-onnx/scripts/w2v-bert/export_onnx.py`, dans WSL,
  avec un environnement Python à part (pip : onnx, onnxruntime ; le `.venv` de milo-stt n'est pas modifié).
  Résultat attendu : `model.int8.onnx` (~600 Mo) et `tokens.txt`.
  **Obtenu (21/12/2026)** : `model.int8.onnx` de **876 165 252 octets** (876 Mo : la quantification
  de sherpa ne touche que les MatMul), SHA-256 `a34ddffc…6cc8625`, et `tokens.txt` (220 octets,
  SHA-256 `08ab7fea…f0ee46`) ; empreintes complètes figées dans `malgache.rs`.
- **Coût en qualité** : la quantification de sherpa (uint8, MatMul seulement) diffère de celle publiée
  (int8 par canal). Elle n'est **pas mesurée en malgache**. Contrôle obligatoire : 200 phrases du test court
  passées dans l'export et dans `infer_int8.py` ; écart de WER toléré 0,5 point, sinon on garde le fp32
  réexporté (2,4 Go, plus lent) ou on quantifie autrement.
  **Fait le 21/12/2026** (docs/MESURES.md, « Contrôle de la quantification ») : écart de +0,42 point avec la
  normalisation des mesures Python (15,70 % contre 15,28 %), +0,61 point avec `wer::normalize` (15,19 % contre
  14,58 %), non significatif (11 phrases meilleures, 17 moins bonnes). **À trancher par l'utilisateur** : l'export
  int8 de sherpa est gardé en attendant.

## 3. Ce que l'utilisateur voit

- Menu de l'icône : case **« Dictée en malgache »**. Cochée, la dictée passe en malgache tout de suite, sans
  relancer. Décochée, retour au français. L'état est gardé dans `config.toml`.
- Premier passage : bulle « Chargement du modèle malgache… » (quelques secondes), puis le modèle reste en mémoire.
- Le texte sort en minuscules, sans accents (le vocabulaire du modèle n'en a pas) ; Sooavoice ajoute la majuscule
  initiale et le point final.
- Le pilote et les réunions restent en français, quel que soit le mode.

## 4. Architecture (changements localisés)

- **`src/malgache.rs`** (nouveau) : chargement du modèle sherpa, contrôle SHA-256 **avant** le chargement
  (sinon un fichier abîmé ferme Sooavoice), transcription, rejet du bruit (proportion de « blank » CTC, puisque
  ce modèle n'a pas d'indice `no_speech`), post-traitement propre au malgache.
- **`src/engine.rs`** : un emplacement à part `mg` dans `Core` (pas l'emplacement `cpu`, qui sert de repli
  au Whisper français) ; le moteur est choisi **par l'appelant**, explicitement : seule la dictée peut prendre
  le malgache ; la passe finale des réunions, le pilote et le banc forcent Whisper. Nouvelle commande
  `Cmd::SetDictationMode` sur le modèle de `SetSlowMs`. En malgache, `postprocess` saute le nettoyage
  français (`clean_transcript_ex`, `soften_unfinished_end`) et le prompt.
- **`src/types.rs` / `src/config.rs`** : un champ dans `EngineSettings` (pas dans `Config`, que la branche
  coach réécrit) ; ajout en fin de liste dans `MenuState` / `MenuAction`.
- **`src/ui/tray.rs` / `src/app.rs`** : une case sur le modèle de « Qualité d'abord » (`ToggleQualityFirst`),
  quelques lignes, la logique restant dans `malgache.rs`.
- **`bench` / `bench-fichiers`** : option `--moteur malgache`, et normalisation sans la règle française des nombres.
- **Licences** : attribution w2v-bert (Flo976, badrex, facebook/w2v-bert-2.0) dans `installer/LICENCES-TIERS.txt`.

## 5. Décisions à valider

| # | Décision | Proposition |
|---|---|---|
| D1 | Modèle | **Validé le 21/12/2026.** w2v-bert-malagasy, réexporté int8 pour sherpa 2.0.4 |
| D2 | Commandes vocales en mode malgache | **Validé le 21/12/2026** : les commandes malgaches (Apetaho, Fafao, Fafao daholo, Alefa, et Eny/Tsia du pilote) sont coupées en mode malgache, et **remplacées par des commandes en français** : « Colle » (coller), « Efface » (effacer), « Efface tout », « Envoie » (Entrée, avec la pause avant et après) — validés le 21/12/2026, qui ne risquent pas d'apparaître dans une phrase malgache. Mêmes règles qu'aujourd'hui : segment isolé, pause pour « Entrée ». Le modèle malgache écrira ces mots français à sa façon : leurs formes sont apprises par le mode apprentissage existant (`apprendre.rs`), avec des variantes propres au mode malgache. |
| D3 | Vocabulaire et remplacements | **Validé le 21/12/2026.** Pas de vocabulaire (ce modèle n'a pas de prompt). Remplacements gardés (noms propres, Madagascar). Casse « intelligente » française coupée. |
| D4 | Bascule | **Validé le 21/12/2026.** Entrée de menu seule ; raccourci plus tard si besoin. Pas de mot vocal (il serait dicté par erreur). |
| D5 | Où vit le modèle | **Validé le 21/12/2026.** Pour ce PC : copié depuis WSL dans `%LOCALAPPDATA%\Sooavoice\models\w2v-bert-malagasy-int8\` (`model.int8.onnx`, `tokens.txt`), empreinte figée dans le code. *Écart à la proposition validée* (dossier prévu : `w2v-bert-malagasy\`) : le suffixe `-int8` distingue cet export d'un éventuel export fp32 (§2), qui n'aurait ni la même taille ni la même empreinte ; taille réelle 876 Mo au lieu des ~600 Mo annoncés. Pas dans l'installateur (+600 Mo pour un mode optionnel). Pour d'autres PC : publier l'export sur Hugging Face, **seulement si l'utilisateur le demande**. |

## 6. Mesures sur ce PC

1. **Délai par phrase** : médiane, p95, max, sur 2, 4 et 8 fils ; phrases courtes et segments jusqu'à 18 s
   (`max_segment_ms` par défaut ; l'int8 n'a jamais été mesuré au-delà de 8 s).
2. **Mémoire** : pic du processus, mode français seul puis avec le modèle malgache chargé.
3. **Justesse (WER)** : (a) 200 phrases du test court de `badrex/malagasy-speech-full`, déjà dans WSL ;
   (b) phrases que l'utilisateur dicte ou fournit (fichiers audio + texte de référence).
4. **Comparaison** : même corpus avec le Whisper actuel forcé en `mg`.
5. **Non-régression** : dictée française et commandes inchangées en mode français ; réunions après la montée de sherpa.

Seuils proposés : délai médian ≤ 1,5 s ; WER au moins 5 points meilleur que le Whisper forcé en `mg`.

## 7. Hors périmètre (version 2)

KenLM (−1,1 point avec la v1 ; sherpa demande un graphe HLG, pas le `.bin`), modèle de ponctuation
(1,1 Go, CC-BY-SA-4.0), raccourci clavier, publication Hugging Face, préfixe d'appel pour des commandes en malgache.

## 8. Risques

- Montée de sherpa : changement des DLL livrées ; réunions à retester.
- Qualité de l'export sherpa non mesurée (contrôle du §2).
- Bruit : sans `no_speech`, le rejet du bruit est à régler et à mesurer.
- Fusion : la branche `coach-en-direct` réécrit `enum Cmd` et `apply` ; `souris-voix` et `pilote-0.1.3` touchent
  `app.rs` près de `on_menu`. Ajouts en fin de liste, logique dans `malgache.rs`. Résumé pour qui fusionne :
  `docs/ARCHITECTURE.md` §2.17.
  - **À faire à la fusion de `souris-voix` / `pilote-0.1.3`** : ces branches ajoutent dans `app::deliver`, avant la
    branche « tâche du pilote en cours », une branche « accord vocal en attente »
    (`p.accord_ouvert_avant(..) && p.mot_d_accord(&t.text)`, soit Eny/Tsia/Ajanony). Lui ajouter `&& !t.malagasy`
    (sinon un « Eny. » dicté en malgache part au pilote comme un accord, contraire à D2), et un cas
    `Transcript { malagasy: true, .. }` « Eny. » dans son test.
  - Toute nouvelle commande ou tout nouvel appel à `Core::transcribe` doit choisir sa `engine::Voie` (réunions,
    pilote, passe finale : `Voie::Whisper`).
- Provenance : le jeu d'entraînement `badrex/malagasy-speech-full` ne déclare pas de licence.
