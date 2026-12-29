# Sooavoice — mesures de l'intégration

Mesures du 1er novembre 2026 sur le PC de Florent : RTX 5070 Ti (16 Go, pilote 616.56),
Intel Core Ultra 7 265K (20 cœurs logiques), Windows 11, build release (CUDA 13.1, sm_120).
Réglages par défaut sauf mention : turbo f16 + flash attention, faisceau 5, prompt de vocabulaire
(53 termes, 200 jetons au plus), VAD Silero K = 16, pause 500 ms.

**Limite principale : aucune mesure n'a été faite avec la voix de Florent.** Tout ce qui suit vient
de voix de synthèse Windows. Le critère « < 5 % de WER sur ~10 min lues par Florent » reste à
vérifier avec `sooavoice.exe bench` (voir UTILISATION.md § 6).

## Résumé de réunion (30 décembre 2026)

RTX 5070 Ti, llama-server Vulkan (contexte 8192), Qwen3.5 Q4_K_M. 25 réunions **inventées**
(`testdata/resume`, environ 7 400 mots) : 38 décisions, 59 actions, 22 questions, 33 points attendus.
Le 2B et les durées sur le processeur ont été mesurés sur les 13 premières, avant la relecture du code.
Carte et processeur partagés avec d'autres travaux : durées à ± 50 %.

```
sooavoice.exe bench-resume testdata\resume [--modele 2b] [--cpu] [--detail]
```

| Mesure | 4B, carte, 25 réunions | 2B, carte, 13 réunions (résumé et points seulement) |
|---|---|---|
| Décisions trouvées | 29 sur 38 | non demandées |
| Actions trouvées (avec la bonne personne) | 40 sur 59 (38) | non demandées |
| Échéances | 29 sur 53 | non demandées |
| Questions ouvertes | 11 sur 22 | non demandées |
| Points abordés | 28 sur 33 | 12 sur 33 |
| **Décisions et actions fausses** | **0** (1 tâche vraie rangée dans les décisions) | non demandées |
| Phrases fausses repérées | 0 | 4 |
| Durée totale | 292 s | 132 s |

- **Le 2B n'est pas retenu.** Il écrit « On prend Novalys », choix abandonné ensuite, ou « a réservé une
  chambre ». Il prend aussi des propositions pour des décisions.
- **Un quart des décisions, un tiers des tâches et près de la moitié des échéances manquent** (4B). C'est le prix du gardien et de la relecture : dans
  le doute, l'élément est retiré. L'interface dit « à relire ».
- **Ce que vaut ce zéro.** Le gardien a été réglé sur ces mêmes réunions. Au premier passage sur des
  réunions jamais vues : `reserve-*`, 1 action et 2 phrases fausses ; `neuve-*` et `inedite-*`, aucune
  décision ni action fausse (2 réunions chacune). Des réunions pièges écrites par un relecteur
  (`piege-*`, 9 réunions) ont montré un choix annulé plus tard gardé comme décision, une tâche au mauvais
  objet et des sujets recopiés des consignes : corrigés. Trois autres, écrites après (`vue-*`) : rien de faux. Le compteur reconnaît des mots : une relecture à l'œil a
  trouvé 2 erreurs qu'il ne voyait pas (une échéance, une décision inversée), corrigées depuis. **Une vraie
  réunion, avec des erreurs de transcription, n'a pas été mesurée.**
- **Une question déjà répondue** peut rester dans « Questions ouvertes » (vu une fois).

| Durée, 4B | Carte | Processeur |
|---|---|---|
| `courte` | 10 s | 77 s (526 s pendant des compilations) |
| `longue` (environ 2 000 mots) | 42 s | 419 s |
| 12 036 mots bout à bout, petit contexte (4096) | 256 s | non mesuré |
| 14 256 mots bout à bout, soit environ 1 h 30 | 225 s | non mesuré (sans doute près d'une heure) |

Mémoire de llama-server : jusqu'à 10 Go avec ses réglages d'origine, à cause de sa copie des anciennes
requêtes. Copie éteinte pour le résumé (`--cache-ram 0`) : 3,5 Go sur la carte, 4,6 Go sur le processeur.
Deux fois avant ce réglage, le serveur s'est arrêté en route, cause inconnue ; l'application le relance.

## Aperçu en direct : maquette (28 décembre 2026)

RTX 5070 Ti, turbo f16 + flash attention, voix de synthèse au rythme réel, une passe gloutonne toutes
les 600 ms sur toute la phrase en cours. **Petit échantillon** : 6 phrases courtes et une phrase
continue de 25 s (coupée en deux). Ni vraie voix, ni bruit, ni Radeon / Arc.

| Mesure | Phrases courtes | Phrase continue |
|---|---|---|
| Premiers mots après le début de la parole | 682-705 ms | 655-694 ms |
| Une passe : médiane / p95 / max | 77 / 96 / 97 ms | 97 / 182 / 189 ms |
| Mots changés à la passe suivante | 9 sur 472 (1,9 %) | 9 sur 993 (0,9 %) |
| … dernier mot mis à part | 1 sur 424 (0,2 %) | 0 sur 953 |
| Phrase finale, médiane (sans aperçu : 147 ms) | 129 ms | — |
| GPU moyen (sans aperçu : 9 %) | 15 % | 17 % |

Dans la maquette, une passe en cours a retardé d'environ 0,1 s la phrase finale coupée à 18 s ;
l'application interrompt cette passe.

**Application réelle** (audio, VAD, moteur ; `chaine_reelle_avec_et_sans_apercu`, 3 phrases, une seule
série) : 23 aperçus ; phrases finales en 249, 222 et 263 ms avec aperçu, 262, 238 et 217 ms sans ; même
texte. Une passe s'arrête 1 à 18 ms après la fin de la phrase.

Carte saturée par un autre programme : avant la suspension automatique, des phrases finales étaient
retardées jusqu'à 0,8 s. Avec elle, l'aperçu devient rare ; les délais varient trop dans ce cas, même
sans aperçu, pour chiffrer le retard restant.

**Frappe en direct** (remplace la bulle le même jour ; voix de synthèse, champ simulé, 88 % de charge
par un autre programme) : premiers mots 1,2 s après le début de la phrase ; phrases de 96 et 100
caractères : 88 et 94 déjà tapés à la pause, aucun effacé ; phrases finales en 813 et 641 ms avec,
619 et 511 ms sans ; même texte. Seuil de suspension porté de 300 à 800 ms : à 300 ms, elle s'arrêtait
après la première phrase sous cette charge. Vraie voix non mesurée.

## Mode pilote : délais (18 décembre 2026)

**Aucune mesure n'a encore été faite** sur le pilote fusionné (cerveau Claude, ouvertures et
rangement vérifiés, verrous, outils) : ni avec la voix, ni sur le vrai bureau. Seuls les tests
unitaires ont tourné. Ce qui est en place pour mesurer :

- une ligne « pilote : phrase traitée » par phrase dans `sooavoice.log` : `detection_ms` (fin de la
  parole → fin détectée), `transcription_ms`, `attente_ms`, `action_ms`, `total_ms`, avec la
  décision et l'origine (`micro`, `essai`, `local`) ;
- « pilote : ordre simple exécuté » : `execution_ms` (lancement) et `fenetre_ms` (attente de la
  fenêtre, 5 s au plus) ;
- « pilote : accord » : `attente_ms` entre la demande et le verdict ;
- `sooavoice.exe pilote-essai "<phrase>" --touche` : durée de chaque événement et délai jusqu'à la
  réponse de Claude, par la voie réelle (UTILISATION.md § 7 bis, « Essai sans micro »).

À mesurer en premier : le délai entre la fin de la parole et le premier effet visible d'un ordre
simple ; le délai jusqu'à la première parole de Claude ; le coût de la vérification d'une ouverture
et d'un rangement ; la durée d'un accord vocal (question dite, réponse, verdict).

## Mode pilote : souris de Claude, `pilote-souris` (21 décembre 2026)

**Aucun vrai geste n'a encore été mesuré** : ni clic, ni double clic, ni clic droit, ni survol, ni
molette, ni question d'accord. Les chiffres du contrat (`docs/superpowers/specs/2026-12-21-pilote-souris-voix-design.md`,
« Rapidité » : ≈ 1,3 s par clic par nom, 95e centile ≤ 2,5 s ; `survol` ≈ 1,0 s ; `defiler`
≈ 0,6 s, revu à ≈ 1 s au lot 4 ; `pilote-ecran --reperes` ≤ 600 ms) sont des **objectifs**, pas
des mesures.

### Ce qui a été mesuré : essais à blanc (`--sans-action`)

Le 21/12/2026, PC de Florent (Windows 11, un écran 2560×1440), **build de mise au point non
optimisé** (`cargo build --no-default-features`, profil `dev`) : les durées d'un build `release`
devraient être plus courtes, elles restent à mesurer. Fenêtre active : Chrome sur une page de
résultats de recherche (nombre d'éléments lus en vue brute non relevé). `--sans-action` lit la fenêtre, la cible,
l'élément sous le point (une lecture, sans l'attente de 400 ms) et le voisinage, juge, et
s'arrête : ni premier plan, ni geste, ni constat (leurs durées valent 0). 20 appels par ligne,
par `scripts\mesure-souris.ps1` :

| Commande | lecture (médiane / 95e c.) | total de la commande | processus entier |
|---|---|---|---|
| `pilote-souris clic active "Retour" --sans-action` (bouton de la barre d'outils) | 36 / 40 ms | 168 / 184 ms | 182 / 205 ms |
| `pilote-souris defiler active --crans 3 --sans-action` (document de la page, `ScrollPattern`) | 37 / 40 ms | 58 / 62 ms | 71 / 78 ms |

- « lecture » : lecture à plat et recherche de la cible par son nom (contrôle 4) ; objectif
  ≤ 100 ms : tenu ici, sur une page déjà éveillée.
- « total » : du début de la commande à sa dernière ligne ; « processus entier » : temps vu de
  l'extérieur (lancement compris, ≈ 14 ms de plus). Pour `clic`, l'écart entre lecture et total
  (≈ 130 ms) comprend la lecture sous le point et celle du voisinage (jusqu'à 20 000 noms lus) pour
  le verrou ; elles n'ont pas été chronométrées à part.
- Un nom **absent** dans un navigateur coûte 2,6 à 2,8 s de lecture (12 appels, même page) : la page est
  relue pendant 2 s (`REVEIL_NAVIGATEUR`), au cas où le navigateur se réveille, avant le code 2.
- Pas mesuré : le premier appel dans un navigateur endormi (le contrat l'estime à 2 s au plus).

### Méthode (à suivre pour les vrais gestes)

```powershell
# à blanc (défaut : --sans-action ajouté, rien ne bouge)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\mesure-souris.ps1 -Exe target\release\sooavoice.exe -N 20 clic active "Retour"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\mesure-souris.ps1 -Exe target\release\sooavoice.exe -N 20 defiler active --crans 3
# vrais gestes : seulement sur la page ou la fenêtre d'essai, Florent prévenu
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\mesure-souris.ps1 -Exe target\release\sooavoice.exe -N 20 -Reel clic <fenêtre d'essai> "<bouton>"
```

Les options du script (`-Exe`, `-N`, `-Reel`, `-Montrer`) s'écrivent en entier **avant** le geste ;
tout le reste est transmis à `pilote-souris`, et une option du script écrite après le geste (ou
abrégée, « -R ») est refusée, jamais prise pour `-Reel`. `--sans-action` n'est ajouté que s'il
manque ; `-Montrer` imprime la commande qui serait lancée, sans rien lancer.

Le script lance N fois la commande, lit la dernière ligne de chaque sortie
(`durées : lecture … ms, premier plan … ms, geste … ms, constat … ms, total … ms`, que des
nombres, jamais de nom) et le temps du processus entier, puis imprime médiane, 95e centile, minimum
et maximum de chaque durée, et les codes de sortie. Le format de la ligne est lié au script par le
test `ligne_des_durees_lue_par_la_mesure`.

À mesurer ensuite, dans l'ordre du contrat (« Essais réels ») :

1. lecture seule sur Chrome, Edge, l'Explorateur, les Paramètres : `pilote-ecran --reperes`
   (durée de la recherche des points, nombre d'éléments en vue brute et en vue contrôle,
   lisibilité des chiffres) et `pilote-souris … --sans-action`, en build `release` ;
2. fenêtre Win32 d'essai : gestes reçus au bon point, curseur remis, molette avec et sans
   « défiler les fenêtres inactives », réglage des seuils de pixels (écart moyen ≤ 6, bloc ≤ 24) ;
3. page d'essai locale dans Edge à profil temporaire : icônes sans nom, menus, listes, canevas,
   bouton « Envoyer » (code 3 attendu sans le oui de Florent) ;
4. précision du pointage de Claude (`claude -p`, 20 cibles, `--numero` et `--point`) et
   confirmation du niveau d'image standard (1 568 px de côté) ;
5. durées des vrais gestes (20 par geste, médiane et 95e centile) : premier plan, deux lectures à
   400 ms, geste, constat (400 ms, puis 1 s si rien n'est vu) ;
6. une vraie tâche du mode pilote avec Florent.

## Mode malgache : moteur seul (21 décembre 2026)

`sooavoice.exe bench-fichiers <refs.tsv> --moteur malgache [--threads N]`, build release sans CUDA
(`--no-default-features` : le moteur malgache tourne sur CPU dans tous les cas), sherpa-onnx 2.0.4,
modèle `w2v-bert-malagasy-int8` (export sherpa int8). Corpus : 200 phrases courtes du test de
`badrex/malagasy-speech-full` (978 s, locuteurs jamais vus). Texte mesuré = texte final de la
dictée (rejet du bruit et post-traitement compris). Mémoire : pic de l'ensemble de travail du
processus, relevé de l'extérieur toutes les 200 ms.

| Corpus | Fils | WER `wer::normalize` | WER mots/espaces | Médiane | p95 | Max | Pic mémoire |
|---|---|---|---|---|---|---|---|
| 200 phrases (moy. 4,9 s) | 8 | 15,19 % (273/1797) | 15,70 % | 343 ms | 436 ms | 552 ms | 1,10 Go |
| 200 phrases | 4 | 15,19 % | 15,70 % | 530 ms | 638 ms | 763 ms | 1,10 Go |
| 200 phrases | 2 | 15,19 % | 15,70 % | 918 ms | 1 100 ms | 1 293 ms | 1,10 Go |
| 43 segments de 15 à 18 s (phrases mises bout à bout, 0,3 s de silence) | 8 | 18,91 % | 19,93 % | 1 980 ms | 2 241 ms | 2 483 ms | 1,98 Go |

- Référence Python (WSL, même modèle) : 15,4 % sur 958 phrases, 0,36 s par phrase de 4,8 s sur
  8 fils, 0,65 s sur 4 : l'extraction de caractéristiques et le décodage de sherpa sont conformes.
- Relancé après le contrôle de version de la DLL (`malgache::SHERPA_VERSION`) : mêmes résultats
  (15,19 %, 273/1797 ; 15,70 %, 261/1662 ; 0 jetée), médiane 337 ms, p95 417 ms, max 576 ms sur 8 fils.

**Contrôle de la quantification (contrat § 2)** : les mêmes 200 phrases passées dans
`infer_int8.py` (int8 publié par canal, `hf_release/w2v-bert-malagasy-onnx-int8/model.onnx`,
onnxruntime 1.32.0, glouton, 8 fils, WSL), WER recalculé avec les deux normalisations du banc :

| Export | WER `wer::normalize` | WER mots/espaces (comme jiwer) | Médiane |
|---|---|---|---|
| int8 publié (`infer_int8.py`) | 14,58 % (262/1797) | 15,28 % (254/1662) | 364 ms |
| export sherpa (`bench-fichiers --moteur malgache`) | 15,19 % (273/1797) | 15,70 % (261/1662) | 337 ms |
| **écart** | **+0,61 point** | **+0,42 point** | |

Phrase par phrase : l'export sherpa fait mieux sur 11 phrases, moins bien sur 17 (172 égales) :
écart non significatif (test du signe, p ≈ 0,34). Au seuil du contrat (0,5 point), le contrôle
**passe** avec la normalisation des mesures Python (jiwer, celle du tableau du § 1 du contrat) et
**dépasse** de 0,11 point avec `wer::normalize` (qui coupe aussi aux tirets et apostrophes).
Sur les 958 phrases du jeu court l'écart n'est que de 0,04 point : l'export int8 de sherpa
(876 Mo) est gardé (décision : § « Quantification de l'export sherpa : décision » plus bas).
- Chargement : 1,6 à 1,75 s, dont 0,32 s de vérification SHA-256 (876 Mo).
- Rejet du bruit (`malgache::reject_reason`) : débit des sorties brutes sur les 200 phrases,
  min 3,6 lettres/s, 1er centile 4,2, médiane 9,7 ; seuil 2,0 lettres/s sous 3 mots : aucune
  phrase jetée. Silence et bruit blanc faible (2 s) : sortie vide (test ignoré
  `malgache_vrai_modele`). **Non mesuré** : souffle, clics, toux, bruit de fond réels.
- Segments longs : délai médian au-dessus du seuil de 1,5 s du contrat, WER en hausse (jonctions
  artificielles entre locuteurs différents : la hausse réelle est sans doute plus faible).
- Comment : fichiers WAV 16 kHz mono et texte de référence normalisé (`refs.tsv`), passés un par un
  dans `malgache::Malagasy` (pas de micro, pas de VAD) ; délai = transcription seule, chargement
  exclu. Mémoire : processus `bench-fichiers` seul (sans Whisper chargé).
- **Non mesuré** (contrat § 6) : WER de phrases dictées par l'utilisateur (`sooavoice.exe bench
  --moteur malgache --textes <phrases malgaches>`, ou `--replay <session>`, existe mais n'a pas
  tourné : il faut le micro) ; mémoire de l'appli
  complète (Whisper + modèle malgache) ; build CUDA ; délai et rejet du bruit en dictée réelle au
  micro (l'appli n'a pas été lancée) ; passe finale des réunions AVEC transcription sous 2.0.4
  (seule la diarisation est remesurée, ci-dessous) ; voix de synthèse : seulement au travers du
  test `malgache_commandes_tts`, pas d'écoute.

**Réunions après la montée de sherpa-onnx 2.0.1 → 2.0.4** (contrat § 2, § 6.5) : jeu dégradé
(§ « Jeu d'essai dégradé » ci-dessous), `reunion-fichier --diarisation-seule --seuil-diarisation
0.6 --seuil-fusion 0.65`, build release CPU de la branche, empreintes vides. Comparé aux chiffres
2.0.1 du tableau « Exactitude d'attribution » (mode auto, 0,65) :

| Réunion | Intervenants 2.0.1 → 2.0.4 | Juste (système) 2.0.1 → 2.0.4 |
|---|---|---|
| d1-julie, d1-paul, d1-hortense | 1, 1, 1 → 1, 1, 1 | 100 % → 100 % |
| d1-julie-forte / d1-paul-forte | 2 / 2 → 2 / 2 | 58,2 / 60,1 % → 58,5 / 57,8 % |
| d2-julie-hortense | 2 → 2 | 99,5 % → 99,5 % |
| d2-julie-paul | 2 → 2 | 100 % → 100 % |
| d2-julie-paul-forte | 3 → 3 | 82,2 % → 82,2 % |
| d3-a / d3-b | 3 / 3 → 3 / 3 | 100 % → 100 % |
| d3-a-forte | 4 → 4 | 89,6 % → 93,0 % |

Même nombre d'intervenants sur les 11 jeux ; l'attribution ne bouge que sur les variantes fortes
(−2,3 à +3,4 points). Pas de régression de la diarisation. Durée : 13 à 38 s de diarisation
pour 10 à 30 min d'audio.
- Case du menu « Dictée en malgache » (bascule, bulles, retour au français sur échec) : vérifiée
  par les tests unitaires (`malgache::tests::case_du_menu_*`, `ui::tray::tests`), pas à l'écran.

## Mode malgache : commandes vocales françaises (21 décembre 2026)

En mode malgache, Apetaho, Fafao, Fafao daholo et Alefa sont coupés et remplacés par « Colle »,
« Efface », « Efface tout », « Envoie » (contrat, D2). Formes connues : `malgache.rs` (`COLLE`,
`EFFACE`, `EFFACE_TOUT`, `ENVOIE`).

**Formes relevées** (test ignoré `malgache_commandes_tts`, rien n'est joué) : chaque commande
synthétisée par Supertonic (F1 à M5) et la voix de Windows, vitesses 0,8 / 1 / 1,25, 0,3 s de
silence de part et d'autre, passée dans le vrai modèle malgache. Supertonic n'est pas déterministe :
trois passages de 130 synthèses. Formes les plus fréquentes : « kaola », « kala » (Colle) ;
« efasa », « efa sa », « efa asa », « efa » (Efface) ; « efa stoa », « efa sydoa », « efa sitoa »
(Efface tout) ; « aovoa », « avoa », « avoay », « avoahy » (Envoie).

**Contrôle sur du malgache** (corpus de WSL `milo-stt/lm/v2/corpus`, fréquences sur 50 millions
de mots de lorenzo, wiki, train et cc100) : sont exclues les formes qui sont des mots malgaches
(« kala », « kalo », « kaly » : chanson, repas ; « efa » : déjà ; « avoay » : fais sortir ;
« avoaka »), celles qui s'écrivent comme une suite de mots courants (« ao voa » = « aovoa »,
« efa toa » = « efatoa ») et les voisins à une lettre fréquents. Test ignoré
`commandes_francaises_corpus_malgache` (`SOOAVOICE_TEST_REFS_MG`), chaque morceau de 1 à 4 mots
de chaque phrase passé aux reconnaisseurs :

| Corpus | Phrases | Morceaux | Commandes reconnues |
|---|---|---|---|
| corpus-mg/refs.tsv (test de badrex, dictée) | 200 | 5 451 | 0 |
| train.txt (transcriptions) | 28 048 | 3,5 M | 0 |
| bible.txt | 21 442 | 1,8 M | 0 |
| lorenzo.txt (presse, forums) | 138 454 | 31,9 M | 61, toutes du français cité (« envoy », « en voie », « envoi ») |
| wiki.txt | 109 245 | 65,1 M | 11 : « envoy » ×5, « kolle » ×3, « en voie », « envoie », « envoies » |

Une tolérance d'une lettre sur des formes de 5 lettres prenait encore des mots rares (« kaoba »,
« efana », « angoa », « raona »…, 1 à 3 fois sur 32 M) : elle ne vaut qu'à partir de 6 lettres (7
pour Efface tout), sur un seul mot (ou derrière « efa s », « efa z » pour Efface tout).

**Taux de reconnaissance** des voix de synthèse (dernier passage, formes fixées sur les deux
premiers) : Colle 16/33, Efface 16/33, Efface tout 17/33, Envoie 13/32 ; aucune synthèse prise pour
une autre commande. Prudent par construction : une commande ratée est tapée comme texte (visible,
effaçable). **Non mesuré** : la voix de l'utilisateur ; le mode apprentissage
(`apprendre-commandes` en mode malgache) range ses formes dans `colle_variants`,
`efface_variants`, `efface_tout_variants`, `envoie_variants`, avec un avertissement si une forme
n'est faite que de malgache courant (« kala », « efa asa »).

## Diarisation réelle (2 novembre 2026, après la première vraie réunion)

**Le cas réel** : 02/11/2026 08:09-09:03, Google Meet, 54 min, **un seul** interlocuteur
distant (Marc). Passe finale : `morceaux=509 intervenants=50` ; trois gros groupes (513, 453,
586 s), un de 47 s, un de 21 s, ~45 de 0,6 à 10 s. Plusieurs groupes nommés « Marc » sont restés
8 identifiants distincts dans le fichier (corrigé à la main ; audio non conservé, donc pas de
recalibrage sur ce cas précis).

**Cause** : sherpa-onnx 2.0.1 regroupe les empreintes des fenêtres de 10 s par lien **complet**
sur la distance cosinus (`FastClustering`, `HCLUST_METHOD_COMPLETE` + `cutree_cdist`) ; le seuil
`threshold` est une **distance** (1 − similarité) maximale entre deux fenêtres d'un même groupe
(défaut de sherpa et de ses exemples : 0,5 ; rien de propre à CAM++ ; nous étions à 0,6). Sur
~1 300 fenêtres d'une vraie voix compressée par Meet, il existe toujours une paire plus éloignée
que le seuil : la voix est émiettée. Le réglage avait été choisi sur des voix de synthèse propres,
presque identiques d'une phrase à l'autre. Les noms identiques n'étaient pas fusionnés.

### Jeu d'essai dégradé

`scripts\make-reunion-degradee.ps1` : voix de synthèse (Julie, Paul, Hortense) dont **chaque
tour** change de débit (0,85-1,2), de hauteur (±12 %), de volume (−10 à +3 dB) et de
« coloration » (formants ±6 %, passe-haut 80-300 Hz, passe-bas 3,4-7,5 kHz, égaliseur ±8 dB,
écho de pièce un tour sur trois) ; piste système avec bruit rose léger, puis **Opus** voip
aller-retour (ffmpeg). Variante « forte » (`-Coloration 1.7`) : formants ±10 %, égaliseur
±14 dB, passe-bas jusqu'à 2,8 kHz, Opus 12-16 kbit/s.

| Réunion | Durée | Distants (temps de parole) | Opus | Coloration |
|---|---|---|---|---|
| d1-julie | 20 min | Julie 10,9 min | 16 kbit/s | normale |
| d1-paul | 30 min | Paul 16,2 min | 24 | normale |
| d1-hortense | 10 min | Hortense 5,8 min | 16 | normale |
| d2-julie-paul | 20 min | Julie 5,8, Paul 5,6 min | 16 | normale |
| d2-julie-hortense | 15 min | Julie 4,5, Hortense 4,7 min (deux voix féminines) | 24 | normale |
| d3-a | 30 min | Julie 6,0, Paul 5,8, Hortense 5,3 min | 16 | normale |
| d3-b | 10 min | Paul 2,1, Julie 1,7, Hortense 2,3 min | 24 | normale |
| d1-julie-forte, d1-paul-forte | 20 / 30 min | comme ci-dessus | 12 / 16 | forte |
| d2-julie-paul-forte, d3-a-forte | 20 / 30 min | comme ci-dessus | 12 / 16 | forte |

(« Moi » au micro dans toutes : 3 à 10,5 min.) Mesure : `reunion-fichier --diarisation-seule
--balayage …` (même code que la passe finale, sans transcription), « juste » = part du temps de
parole des distants attribuée au bon intervenant (appariement un-pour-un).

**Réalisme** : même dégradée, la synthèse reste plus stable qu'une vraie voix. Sherpa seul (seuil
0,6) émiette d1-julie en 2 groupes (normale) ou 4 (forte), pas en 50. Sans coloration par tour,
il ne l'émiettait qu'au seuil 0,3. Les réglages choisis doivent donc tenir sur la variante forte.

### Avant : sherpa seul, puis fusion des centroïdes de sherpa

Sherpa seul, nombre de groupes sur la piste système selon son seuil (distance) :

| Seuil sherpa | d1-julie | d1-paul | d1-julie-forte | d2-julie-hortense | d2-julie-paul-forte | d3-a | d3-a-forte |
|---|---|---|---|---|---|---|---|
| 0,5 | 3 | 6 | 6 | 10 | 15 | 13 | 18 |
| 0,6 (ancien défaut) | 2 | 3 | 4 | 8 | 9 | 10 | 13 |
| 0,7 | 2 | 3 | 3 | 4 | — | 6 | — |

Pire : sur d2-julie-hortense (deux voix féminines), les groupes de sherpa **mélangent** les deux
personnes (50 % juste au seuil 0,5 sans aucun regroupement). Fusionner les **centroïdes** de ces
groupes (premier essai de ce correctif) les réunit tous en un seul intervenant dès que le seuil de
fusion permet de recoller une voix émiettée : 1 intervenant sur d2-julie-hortense, 2 sur d3-b
(3 voix), à tous les seuils de 0,3 à 0,55. Approche abandonnée.

### Après : regroupement des morceaux (défauts retenus)

Chaque morceau transcrit (≥ 1 s) a son empreinte CAM++ ; regroupement hiérarchique à lien moyen
pondéré par la durée, arrêté sous `merge_similarity` ; nombre de voix = groupes d'au moins
`min_group_seconds` ; puis attribution comme pour N fixé (même regroupement jusqu'à N, petits
groupes rattachés, 5 passes de réaffectation au centroïde le plus proche). Balayage au seuil
sherpa 0,6 (`calibration-v3.jsonl`, hors dépôt) ; le seuil sherpa (0,5 / 0,6 / 0,7) ne change
**plus rien** au résultat (sherpa ne sert qu'à couper la parole aux changements de voix) :
`cluster_threshold` reste à 0,6.

Intervenants trouvés en mode **auto** selon `merge_similarity` (`min_group_seconds` 10, 20 ou
30 s : même résultat) :

| `merge_similarity` | d1-julie | d1-paul | d1-hortense | d1-julie-F | d1-paul-F | d2-j-h | d2-j-p | d2-j-p-F | d3-a | d3-a-F | d3-b | Critère tenu |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| attendu | 1 | 1 | 1 | 1 | 1 | 2 | 2 | 2 | 3 | 3 | 3 | |
| 0,50 | 1 | 1 | 1 | 1 | 1 | **1** | 2 | 2 | **2** | **2** | **2** | 7/11 |
| 0,55 | 1 | 1 | 1 | 1 | 1 | **1** | 2 | 2 | **2** | 4 | **2** | 7/11 |
| 0,60 | 1 | 1 | 1 | 2 | 1 | **1** | 2 | 3 | **2** | 4 | **2** | 6/11 |
| 0,62 | 1 | 1 | 1 | 2 | 1 | 2 | 2 | 3 | **2** | 4 | 3 | 8/11 |
| **0,65 (défaut)** | **1** | **1** | **1** | **2** | **2** | **2** | **2** | 3 | **3** | 4 | **3** | **9/11** |
| 0,70 | 1 | 1 | 1 | 2 | 2 | 2 | 2 | 5 | 3 | 6 | 3 | 9/11 (mais 5-6 sur les fortes) |
| 0,75 | 1 | 1 | 2 | 2 | 3 | 3 | 2 | 6 | 4 | 8 | 4 | 5/11 |
| 0,80 | 1 | 2 | 2 | 4 | 4 | 3 | 3 | 7 | 5 | 10 | 6 | 3/11 |

Critère : à 1 interlocuteur, au plus 2 groupes ; à 2-3, le nombre exact. Les colonnes « -F »
sont les variantes fortes. À **0,65** : 1 interlocuteur → 1 groupe sur les jeux normaux, 2 sur
les forts (jamais plus) ; 2-3 interlocuteurs → nombre exact sur les 4 jeux normaux ; un groupe de
trop sur les 2 jeux forts à plusieurs voix (corrigeable par « Ils étaient N »). Au-dessous, deux
voix sont fondues (0,62 : d3-a → 2) ; au-dessus, les voix colorées s'émiettent.

Exactitude d'attribution (piste système, défauts) :

| Réunion | Auto (0,65) | N fixé = N réel | N = 1 |
|---|---|---|---|
| d1-julie, d1-paul, d1-hortense | 100 % (1 groupe) | 100 % | 100 % |
| d1-julie-forte / d1-paul-forte | 58,2 / 60,1 % (2 groupes) | 100 % | 100 % |
| d2-julie-paul | 100 % | 100 % | — |
| d2-julie-hortense | 99,5 % | 99,5 % | — |
| d2-julie-paul-forte | 82,2 % (3 groupes) | 100 % | — |
| d3-a / d3-b | 100 % / 100 % | 100 % / 100 % | — |
| d3-a-forte | 89,6 % (4 groupes) | 74,6 % | — |

**Passe finale complète** (`reunion-fichier`, transcription comprise, défauts, GPU) :

| Réunion | Groupes sherpa → intervenants | Juste (système) | WER | Durée |
|---|---|---|---|---|
| d3-b (10 min, 3 voix) | 6 → **3** | 100 % | 3,02 % | 18,7 s |
| d2-julie-paul (20 min, 2 voix) | 4 → **2** | 100 % | 1,97 % | 36,0 s |
| d1-julie-forte (20 min, 1 voix) | 4 → 2 | 58,2 % | 3,28 % | 34,6 s |
| d1-julie-forte, `--interlocuteurs 1` | 1 → **1** | 100 % | — | — |
| d1-julie-forte, `--memoriser "s1=Julie,s2=julie "` | 2 → **1** (fusion par nom) | 100 % | — | — |

Le dernier cas écrit **une** empreinte (moyenne pondérée de s1 et s2). Les empreintes par morceau
coûtent ~3 s pour 20 min ; refaire le regroupement (« Ils étaient N ») : quelques millisecondes.

**Ce qui reste incertain** : la vraie voix de Marc via Meet variait bien plus que la variante
forte (50 groupes contre 4 au même seuil sherpa). Si une vraie réunion à un interlocuteur donne
encore 2 groupes ou plus, cliquer **1** dans la fenêtre réunion (ou « Ils étaient 1 ») règle le
cas, et les scores affichés à l'écran de nommage diront s'il faut baisser `merge_similarity`.

### Qui parle : cause des erreurs et corrections (29 décembre 2026)

**Constat** : réunion n° 2 (2 min 09 s, 4 voix distantes), 65,8 % du temps au bon intervenant, alors
que le texte est bon. Avant l'arrivée de `min_group_seconds`, la même réunion donnait 100 %.

**Cause : le nombre de voix, pas les empreintes.** Les quatre voix parlent 26, 23, 19 et 17 s ;
deux sont sous les 20 s de `min_group_seconds`, donc rattachées à une autre. Avec « 4 » imposé, la
même réunion donne 100 %. Écartés par la mesure : frontières et tours courts (chaque morceau attribué
au mieux donnerait 100 %), calcul et référence (100 % de parole couverte ; le calcul, réécrit à part,
redonne les mêmes chiffres). Même constat sur les autres essais : nombre connu, 98 % en moyenne ;
en automatique, 87 à 93 %.

**Méthode.** Trois voix ne suffisaient pas : 62 réunions fabriquées avec les 10 voix Supertonic et
les 3 voix françaises de Windows (3 à 60 min, 1 à 4 distants, voix rare ; son propre, canal fixe par
personne, coloration par tour normale ou forte ; Opus 12-16 kbit/s). Deux lots fixés avant toute
mesure, avec des voix différentes : **réglage** (F1-F3, M1-M3, Julie ; plus les anciennes d1, d2, d3
et la n° 2) et **contrôle** (F4, F5, M4, M5, Hortense, Paul). Les longues réunions sont aussi
coupées en extraits de 2 à 12 min (504 et 652 ; une voix y compte à partir de 3 s de parole), qui ne
sont pas indépendants entre eux. Seuils figés avant d'ouvrir le lot de contrôle ; seul l'arrêt de la
réaffectation (point 4) a été confirmé après. Balayages faits hors de l'appli sur les empreintes
exportées, puis cinq réunions revérifiées avec `reunion-fichier` : mêmes chiffres. Le programme qui
fabrique ces réunions n'est pas dans le dépôt.

**Gardé**

1. *Voix courte mais nettement différente* : sous `min_group_seconds`, un groupe compte s'il tient au
   moins 5 % de la parole (6 s au moins) et si sa similarité moyenne avec chaque voix déjà comptée
   est < 0,5. Au-delà de 400 s de parole distante, rien ne change.
2. *Nombre imposé* : une voix garde sa place dès 2 % de la parole (3 s au moins), au lieu de 20 s.
3. *Voix mémorisées* (automatique seulement) : deux groupes à ≥ 0,80 de la même empreinte sont la même
   personne. À ce seuil, sur le lot de réglage, 0,1 % des comparaisons confondent deux voix
   (13 % au seuil de nommage de 0,6). Vérifié avec le vrai programme : d1-paul-forte, 61,2 → 100 %
   après mémorisation de Paul dans une autre réunion.
4. *Plus de réaffectation finale en automatique* : elle ne changeait que les réunions où une voix est
   comptée en trop, et chaque fois en moins bien (11 cas sur 11). Gardée pour le nombre imposé.

| Lot de contrôle, temps au bon intervenant (piste système) | Avant | Après | Après, voix toutes mémorisées |
|---|---|---|---|
| Réunions entières (32), automatique | 93,2 % | 93,8 % | 95,9 % |
| Extraits de 2 à 12 min (652), automatique | 91,4 % | **94,7 %** | 96,8 % |
| — dont 1 voix, son propre, fixe ou normal (195) | 99,8 % | 99,8 % | 99,8 % |
| — dont 1 voix, coloration forte (104) | 82,5 % | 82,8 % | 92,9 % |
| — dont 2 voix, propre, fixe ou normal (187) | 95,0 % | 98,5 % | 98,6 % |
| — dont 3 voix, propre, fixe ou normal (55) | 86,6 % | 98,9 % | 98,9 % |
| — dont 4 voix, propre, fixe ou normal (53) | 84,3 % | 96,0 % | 96,9 % |
| Extraits, nombre imposé juste | 97,4 % | 98,6 % | — |
| Réunions où une voix ne garde que 8 à 30 s (177), nombre imposé juste | 91,5 % | 96,9 % | — |

Lot de réglage : extraits 91,6 → 93,5 % (94,4 % avec les voix mémorisées) ; nombre imposé
95,2 → 96,9 %. Réunion n° 2 : 65,8 → **83,9 %** (3 voix sur 4 : Julie et Hortense, similarité 0,62,
restent confondues ; « Ils étaient 4 » donne 100 %).

**Le gain est dans les réunions courtes à plusieurs.** Sur les réunions entières, le nombre de voix
trouvé est juste aussi souvent qu'avant (23 sur 32).

**Une seule personne à distance** : aucune réunion entière n'est découpée plus qu'avant, dont trois
d'une heure (une voix trouvée). Sur les 299 extraits à une voix du contrôle, un seul de plus est
découpé (coloration forte). Au total 113 extraits du contrôle s'améliorent, 9 se dégradent, surtout en
coloration forte. À 2 voix en coloration forte, le nombre imposé perd un peu (97,2 → 95,2 %).

**Essayé, non gardé**

| Essai (lot de réglage, en partie fabriqué à ce moment-là) | Résultat |
|---|---|
| `min_group_seconds` abaissé sans condition de différence | plus de découpages d'une seule voix (47 → 59 % des extraits forts) |
| `merge_similarity` 0,55 à 0,62 | une seule voix mieux tenue, mais deux voix proches fondues (extraits à 2 voix : 93 → 83 à 91 %) |
| similarité corrigée de la dispersion de chaque groupe | même échange : une même voix colorée (0,73-0,76) et deux voix proches (jusqu'à 0,81) se recouvrent |
| réattribution au centre le plus proche, calculé sans le morceau lui-même | rien de net |
| k-moyennes à plusieurs départs | coupe la voix dominante au lieu de garder la voix rare |
| ERes2Net base (mêmes morceaux) | sépare un peu moins bien que CAM++, pas de gain au meilleur seuil |
| WeSpeaker ResNet34 (mêmes morceaux) | nettement moins bon, même avec le nombre connu (94 % contre 99 %) |

**Ce que seules de vraies voix diront** : si les éclats d'une vraie voix (rire, toux, autre micro)
restent au-dessus de 0,5 avec le reste ; quels scores une vraie personne obtient d'une réunion à
l'autre face au seuil de 0,80 ; si deux collègues qui se ressemblent passent sous 0,65. Le cas le plus
sûr reste d'indiquer le nombre de personnes. Une réunion longue avec une voix rare n'est pas
améliorée en automatique (la voix reste rattachée), seulement avec le nombre imposé.

### Commandes vocales : « Sooa » en tête du prompt (2 novembre 2026)

36 commandes synthétisées (Julie, Paul, Hortense × débits 0,9 et 1,15 × « Soua colle », « Soua
clean », « Soua clean full », « Soua valide », « Soi a colle », « Soi a valide »), transcrites par
large-v3-turbo (GPU) avec trois prompts, puis passées aux reconnaisseurs (test
`voicecmd::tests::mesure_commandes_transcrites`, données hors dépôt `testdata\commandes`) :

| Prompt | Reconnues | Transcriptions en « Soit / Sois / Soi… » |
|---|---|---|
| aucun | 33/36 | 33/36 |
| vocabulaire seul (avant) | 31/36 | 33/36 |
| **« Sooa colle, Sooa clean, Sooa valide, Sooavoice » + vocabulaire (après)** | **36/36** | 23/36 |

Les reconnaissances comptent les nouvelles formes « Soit … » (« Soit clean. », « Soit à colle. »,
« Sois avalide. ») ; sans elles, l'ancien reconnaisseur ne reconnaissait presque aucune de ces
transcriptions. Le prompt fait écrire « Sooa » / « Soa » plus souvent ; il reste 23 « Soi… »,
que la règle « Soit » rattrape.

### Commandes vocales : mots-clés malgaches en tête du prompt (2 novembre 2026)

Les commandes deviennent « Apetaho », « Fafao », « Fafao daholo », « Alefa ». Aucune voix
malgache de synthèse : 48 lectures par les voix françaises de Windows (Hortense, Julie, Paul ×
débits 0,9 et 1,15 × graphies phonétiques « Apétaou », « Apétaho », « Fafaou », « Fafao »,
« Fafaou daoulou », « Fafao daholo », « Aléf », « Aléfa »), transcrites par large-v3-turbo (GPU,
faisceau 5, post-traitement de l'appli), puis passées aux reconnaisseurs (test
`voicecmd::tests::mesure_mots_malgaches_transcrits`, données hors dépôt
`testdata\commandes-mg`, fabriquées par `scripts\make-commandes-mg.ps1`) :

| Prompt | Reconnues |
|---|---|
| aucun | 22/48 (« A bientôt. », « Allez, fin. », « Fafauda ou l'eau. »…) |
| ancien (« Sooa colle, Sooa clean, Sooa valide, Sooavoice, Sooatek » + vocabulaire) | 33/48 (« API TAU », « Fafaudaulu. », « FFU. »…) |
| **« Apetaho, Fafao, Fafao daholo, Alefa, Sooavoice, Sooatek » + vocabulaire** | **46/48** |

Avec le nouveau prompt, Whisper écrit presque toujours la forme du prompt (« Apetao. »,
« Fafao daholo. », « Alefa. ») ; « Aléf » donne « Alif » ou « A.L.I.F. » (acceptés). Les 2
échecs sont « Fafa. » (Paul), refusé exprès : « fa fa » se normalise pareil. Limites : voix de
synthèse lisant des graphies françaises, pas la prononciation malgache de Florent — d'où le
mode apprentissage (`sooavoice.exe apprendre-commandes`) ; effet du prompt sur les faux positifs
(phrases françaises transcrites en mots malgaches) non mesuré.

## Mode réunion (2 novembre 2026)

Même PC (RTX 5070 Ti, Core Ultra 7 265K), build release. Carte graphique **partagée** pendant
les mesures (instance de dictée de Florent, Premiere Pro, DJI Studio ouverts). Réglages par
défaut : large-v3-turbo f16 + flash attention, passe finale en **glouton** (`final_beam_size = 1`),
diarisation sherpa-onnx 2.0.1 sur CPU (pyannote segmentation 3.0, empreintes 3D-Speaker CAM++
zh/en « advanced », seuil de regroupement 0,6, pas 0,25, 4 threads), reconnaissance des voix ≥ 0,6.

**Limite principale : tout vient de voix de synthèse Windows** (Hortense, Julie, Paul ; « Moi » =
Paul plus grave par SSML ; voix inconnue = Zira, anglaise, qui lit du français). Il n'y a que trois
voix fr-FR sur ce PC. Aucune vraie visio, aucune vraie voix : les critères de Florent (< 10 % de
WER sur un extrait relu, bon intervenant > 90 % du temps, < 3 min pour 1 h) restent à vérifier
sur 2-3 vraies réunions.

### Réunions synthétiques

`scripts\make-reunion-tts.ps1` : dialogue versionné (`testdata\reunion\dialogue-N.txt`, texte
inventé), un WAV par tour, montage en deux pistes (`sooavoice.exe reunion-montage`) avec 250 à
900 ms entre les tours et un chevauchement de 400 ms ; référence exacte (bornes de parole des
clips). Rejeu : `sooavoice.exe reunion-fichier` (même code que la passe finale de l'appli) ;
tout l'essai : `scripts\essai-reunion.ps1 [-Heure]`.

| Réunion | Durée | Piste système | Intervenants trouvés | WER | Bon intervenant (temps) | Passe finale |
|---|---|---|---|---|---|---|
| n° 1 | 5 min 13 s, 50 tours, 753 mots | 3 voix | **3 / 3** | **1,73 %** (glouton) · 2,12 % (faisceau 5) | **99,6 %** | 10,8 s (glouton) · 12,2 s (faisceau 5) |
| n° 2, après mémorisation des 3 voix de la n° 1 | 2 min 09 s, 21 tours | 3 voix connues + Zira | **4 / 4** | 15,2 % (Zira lit le français avec l'accent anglais) | **100 %** ; noms justes pour les 3 voix connues | 5,7 s |
| n° 1 répétée 12 fois | **62 min**, 600 tours, 9 036 mots | 3 voix | 4 (un 4e de 0,3 s : « Oui. ») | **1,81 %** (glouton) · 1,80 % (faisceau 5) | **99,4 %** | **116,7 s** (glouton) · 137,1 et 136,4 s (faisceau 5) |

« Bon intervenant » = part du temps de parole de référence attribuée au bon intervenant (micro
compris), après appariement des étiquettes ; la parole couverte par un segment est de 100 %.

**Empreintes (réunion n° 2)** : Paul 0,981, Hortense 0,981, Julie 0,975 → reconnus et nommés ;
Zira 0,432 → « Intervenant 1 » (seuil 0,6). Attention : des voix de synthèse sont très stables
d'une phrase à l'autre ; de vraies voix (micros, pièces, humeur différents) donneront des scores
plus bas et plus proches les uns des autres. Le seuil de 0,6 est à revoir avec les scores affichés
à l'écran de nommage des premières vraies réunions.

**Durée pour 1 h (62 min d'audio)**, glouton : VAD des deux pistes 30 s, diarisation 78 s (en
parallèle du VAD et de la transcription micro), transcription 53 s, empreintes 1,6 s → **117 s**
(critère < 3 min tenu avec ~60 s de marge). En faisceau 5 : 137 s (deux mesures à 1 s près). Un
3e passage en faisceau 5, pendant que la carte servait à d'autres logiciels, a pris **209 s**
(transcription 152 s au lieu de 80 s) : sur une carte occupée, le critère peut sauter. D'où le
glouton par défaut, qui a donné le même WER sur ces voix.

**Réglages comparés** (réunion n° 1, 5 min) :

| Modèle d'empreinte | Seuil | Intervenants (3 attendus) | Bon intervenant |
|---|---|---|---|
| 3D-Speaker ERes2Net base | 0,6 / 0,75 / 0,9 | 4 / 3 / 2 | 88 % / 90,5 % / 71 % |
| WeSpeaker ResNet34 (VoxCeleb) | 0,6 / 0,75 / 0,9 | 2 / 2 / 1 | 71 % / 71 % / 51 % |
| **3D-Speaker CAM++ zh/en** | 0,6 / 0,75 | **3 / 3** | **≈ 99 %** |

Pas de segmentation 0,1 / 0,25 / 0,5 : diarisation 15,8 / 6,9 / 3,8 s pour 5 min, même exactitude
à 0,1 et 0,25, un intervenant de trop à 0,5 → 0,25. Seuil 0,7 : Julie et Hortense fusionnées dans
la réunion n° 2 ; 0,5–0,65 : correct partout → 0,6.

### Chaîne de l'appli et capture réelle

- **Réunion rejouée par la chaîne de l'appli** (test `meeting::session::tests::reunion_rejouee_…`,
  ~2 min 20) : les deux pistes de la réunion n° 2 rejouées au rythme réel par deux threads audio
  « réunion » → étiquetage en direct → moteur GPU → routage ; puis enregistrement temporaire,
  passe finale par une **tâche du thread moteur** (modèle déjà chargé), suppression de l'audio
  temporaire. 34 phrases en direct (10 au micro), **aucune passée par la frappe**, 130,1 s
  enregistrées pour 129 s de réunion, passe finale 5,7 s, bon intervenant 100 %. En direct, 5
  intervenants provisoires pour 4 réels (une phrase courte isolée ouvre un intervenant) : c'est
  l'affichage provisoire, la passe finale fait foi.
- **Capture loopback réelle** (`audio::tests::loopback_capte_un_son_joue`, dans la session de
  Florent) : 1,2 s d'un son de 1 234 Hz à −34 dBFS joué sur la sortie par défaut (« Haut-parleurs
  (K66) ») → capté (énergie à 1 234 Hz nette, nulle avant la lecture) ; 3,8 s de piste continue
  pour 4,2 s écoulées (silence injecté quand rien ne joue).
- **Interface** : aperçus de la fenêtre réunion et de l'écran de nommage, clair et sombre, rendus
  hors écran et vérifiés à l'œil (`apercu_*`) ; écran de nommage piloté par messages (nom saisi,
  case cochée, validation → résultat attendu).
- **Tests** : 163 tests unitaires verts (dont fusion des pistes, marqueurs de pause, format md/json,
  appariement des empreintes, chiffrement DPAPI aller-retour, titre de visio, alignement de
  l'enregistrement, contrastes AA de la charte), + les tests ignorés ci-dessus lancés à part.

### Non testé (à faire par Florent)

- **Une vraie visio** (Meet, Teams, Zoom, WhatsApp) : ni le titre réel des fenêtres, ni la capture
  pendant un appel, ni de vraies voix, ni la diarisation sur des voix humaines et du son compressé.
- **L'appli complète** (menu, raccourcis Ctrl+Alt+Maj+R / P, fenêtre réunion à l'écran, nommage
  cliqué, écoute d'un extrait, liste des empreintes) : impossible sans fermer l'instance de Florent
  (instance unique) ; seuls les composants l'ont été, séparément.
- Pause / reprise en conditions réelles (la logique d'enregistrement l'est par test unitaire),
  changement de sortie audio pendant une réunion, micro débranché pendant une réunion.
- Réunion de plus d'une heure en usage réel (mémoire, VRAM, fenêtre avec des centaines de lignes).
- Retour de la dictée pendant la passe finale (codé : les phrases dictées passent avant chaque
  morceau ; non exercé).

## 0. Après les corrections de la revue (1er novembre, 19 h – 20 h)

Mêmes WAV que ci-dessous, binaire corrigé. Le WER du verdict est désormais le WER « chiffres
rapprochés » (« neuf heures » = « 9h ») ; le WER normalisé simple et le WER avec ponctuation et
casse sont donnés à côté. Latence du banc = pause détectée → texte **prêt** (frappe exclue) ;
jusqu'au texte **tapé**, voir `essai-saisie`.

| Essai | WER verdict (IC 95 %) | WER simple | WER ponctuation + casse | Latence médiane / p95 / max |
|---|---|---|---|---|
| `banc-tts`, 36 fichiers, 105 phrases, rythme réel | **0,77 %** (0,29–1,29) | 1,25 % | 1,73 % | 121 / 352 / 633 ms |
| `banc-tts`, 6 fichiers, **après 30 min d'inactivité du GPU** (`--attente 1800`) | 0,63 % | 0,63 % | — | 153 / 365 / **522 ms** (1re phrase) |
| `banc-tts`, 12 fichiers, **pendant qu'une 2e instance transcrit en boucle** (charge GPU intermittente : elle passe la moitié du temps à charger son modèle) | 0,86 % | — | — | 122 / 319 / 679 ms |
| `banc-long` (nouveau), 12 fichiers : phrase continue de 25 s × 2 voix, 5 phrases avec une hésitation de 700 ms × 2 voix | 3,33 % (1,83–5,77) | 3,33 % | **6,16 %** (13,04 % avant le correctif) | 161 / 467 / 565 ms |

- **Phrase continue de 25 s** (`banc-long` 1 et 7) : coupe forcée à 18 s, tombée entre deux mots
  dans les deux voix (« …de surveiller les journaux | pendant toute la matinée… ») ; point de la
  1re moitié retiré, suite en minuscule : texte final identique à la référence à 2 erreurs près
  (« pré-production » écrit avec un tiret). Avant le correctif, la coupe tombait sur la trame la
  plus faible, sans chercher de micro-pause.
- **Hésitations** : Whisper finit le 1er morceau par « . », « ... » ou « ? » (« Je pense que... »,
  « Il faut envoyer le devis à ? »). Après correctif, 7 cas sur 10 donnent la phrase exacte
  (« Je pense que nous devrions relancer le client demain matin. »). Restent : « vient de là ?
  Configuration… » (Whisper entend « là », mot qui peut finir une phrase), « l'équipe... Tout le
  monde » (« équipe » aussi). C'est la limite connue : seuls les mots-outils déclenchent le retrait.
- **Après 30 min d'inactivité** : la 1re phrase sort en 522 ms (réveil de la carte), les suivantes
  comme d'habitude. Le critère < 1 s tient, avec ~450 ms de marge.
- **Essai de saisie (texte tapé)** : `essai-saisie banc-tts\013.wav` : 3 phrases tapées en 133,
  120 et 321 ms après la pause, texte reçu identique, espaces de jonction correctes ;
  `essai-saisie banc-long\002.wav` (hésitation) : tapé « Je pense que nous devrions relancer le
  client demain matin. » à l'identique (121 et 128 ms). Mode collage (`--collage`, en CPU) :
  3 phrases `Pasted` avec preuve de lecture (rendu différé), texte identique, ~900 ms (CPU).
  Deux autres essais ont échoué sans rien taper ailleurs : quelqu'un utilisait le PC (Chrome au
  premier plan) et la garde de l'essai a refusé de taper.
- **Surveillant** (`scripts\essai-appli.ps1 -Plantage 8`) : arrêt brutal simulé (marqueur GPU puis
  `abort()`, code 0xC0000409) → appli relancée par le surveillant en 4 s, démarrée en CPU de
  secours (« arrêté pendant une transcription GPU »), puis arrêt propre par `quitter` (code 0).
  Le surveillant pèse 10 à 12 Mo.
- **Appli en mode normal** : migration de la configuration faite (`continuation_case` → `smart`),
  repli du raccourci d'ajout **enregistré** dans `config.toml` (Ctrl+Alt+Maj+M) ; arrêt propre en
  25 ms à 4 s (moteur encore en chargement). Au repos en GPU : 459 Mo de mémoire, +2 154 Mo de
  VRAM ; CPU moyen 7,8 % d'un cœur **sur une fenêtre qui inclut encore le chargement du modèle**
  (mesure du repos seul non refaite ; 0,00 % mesuré avant les corrections).
- **Chargement du modèle GPU** : 1,2 s à 18 h – 19 h 08, puis **20 à 27 s** ensuite, pour la
  version corrigée **comme pour l'ancienne** (recompilée pour vérifier : 25 s) ; lecture du fichier
  seule 1,5 s. Cause extérieure non identifiée (la carte était utilisée par ailleurs : jusqu'à
  8,4 Go de VRAM occupés et 24 % d'utilisation sans Sooavoice). Une phrase dictée pendant le
  chargement attend la fin du chargement.
- **Tests** : 127 tests unitaires verts ; tests dans la session de Florent (fenêtres < 1 s) :
  frappe Unicode et collage avec preuve de lecture (`injection_reelle`), capture de la sélection,
  aller-retour du presse-papiers, **bouton flottant visible dès sa création** (nouveau test).

Non testé après les corrections : verrouillage réel de la session (Win+L) et fermeture de session
(rien ne doit être provoqué sur le PC de Florent pendant qu'il l'utilise) ; vraie dictée au micro ;
menus et clics réels ; collage dans de vraies applications (Word, Teams, Bureau à distance).

## 1. Chaîne complète sur fichier (VAD → moteur), avant les corrections

Session `testdata\banc-tts` fabriquée par `scripts\make-bench-tts.ps1` : 12 groupes de 3 phrases
de `testdata\phrases.txt`, chacun lu d'un trait avec 900 ms de pause entre les phrases, par 3 voix
(SAPI Hortense 16 kHz, OneCore Julie et Paul 24 kHz) : 36 fichiers, 105 phrases, 1 044 mots.
Rejeu par `sooavoice.exe bench --replay` : le WAV passe par `AudioHandle` (rééchantillonnage,
Silero, `Segmenter`) puis `EngineHandle`, exactement comme le micro dans l'appli.
**Au rythme réel**, sauf mention « rapide ».

Latence = pause détectée (500 ms de silence confirmés) → texte prêt (nettoyé, remplacements faits).

| Réglage | Rythme | WER (IC 95 %) | Latence médiane | p95 | max | Inférence médiane |
|---|---|---|---|---|---|---|
| **GPU, faisceau 5, prompt (défaut)** | réel | **1,25 %** (0,48–2,22) | **241 ms** | **363 ms** | 735 ms | 235 ms |
| GPU, faisceau 1, prompt | réel | 1,25 % (0,48–2,22) | 193 ms | 314 ms | 336 ms | 186 ms |
| GPU, faisceau 5, sans prompt | réel | 0,86 % (0,38–1,42) | 213 ms | 330 ms | 374 ms | 209 ms |
| GPU, faisceau 5, sans prompt | rapide | 0,86 % | — | — | — | 82 ms |
| GPU, faisceau 1, sans prompt | rapide | 0,86 % | — | — | — | 60 ms |
| CPU small-q5_1 (secours), 12 fichiers Hortense | réel | 5,17 % (2,05–8,75) sur 348 mots | 538 ms | 606 ms | 944 ms | 531 ms |

- **Découpage** : 105 segments pour 105 phrases dans tous les cas, aucun segment jeté, aucune coupe
  parasite : chaque pause de 900 ms coupe, aucune ne manque.
- **Critère < 1 s** : tenu par 100 % des segments sur GPU (max 735 ms) et aussi sur CPU (max 944 ms,
  de justesse).
- **Inférence plus lente au rythme réel qu'enchaînée** (≈ 200 ms contre 60-80 ms) : entre deux
  phrases, la carte redescend en fréquence de repos. C'est la situation réelle de la dictée.
- **Erreurs restantes** (13 avec prompt) : « neuf heures précises » → « 9h précise » (3 erreurs ×
  2 voix), « Sooatek » → « SOTEC / Sotec » (3 voix), « bogue » → « BOC / box / bug ». Sans prompt :
  9 erreurs (« 9h » apparaît moins). Sur ces phrases, qui n'ont presque aucun terme du vocabulaire,
  le prompt coûte ~0,4 point ; son intérêt (noms propres) ne se mesurera qu'avec les textes de
  `assets\banc\textes.txt` lus par Florent : comparer `bench --replay <session>` avec et sans
  `--no-prompt`.
- **Faisceau 5 contre glouton** : même WER ici, 50 ms de plus en médiane. Les deux tiennent le
  budget ; le défaut reste 5 en attendant le banc de Florent.
- **« Sooatek »** : la voix de synthèse le prononce « Sotec » ; aucune règle de remplacement ne
  couvre encore « Sotec / SOTEC / Sotek ». À ajouter par le menu si la voix de Florent les produit.

## 2. Bout en bout jusqu'à la frappe (`essai-saisie`)

`sooavoice.exe essai-saisie testdata\banc-tts\013.wav` lancé dans la session de Florent par
`scripts\run-interactive.ps1` : le programme crée une zone de texte (EDIT Win32, ~14 s à l'écran,
fermée ensuite), rejoue le WAV au rythme réel (3 phrases, voix Julie, 24 kHz), et le thread de
sortie de l'appli (`app::deliver` : jonction, `SendInput` Unicode, même code que la dictée) tape
dans cette zone.

| Mesure | Résultat |
|---|---|
| Texte reçu par la fenêtre = texte envoyé (accents, apostrophes, ponctuation) | **oui**, à l'identique |
| WER contre la référence | 0 % (29 mots) |
| Pause détectée → texte **tapé** (3 segments) | 132, 307, 144 ms (médiane 144 ms) |
| Résultat de l'injection | `Typed` pour les 3 segments (53, 45 et 56 unités UTF-16) |

Tests complémentaires dans une zone de texte créée par le test (session de Florent, fenêtre
ouverte < 1 s) :

- `win::inject::tests::injection_reelle` : frappe Unicode de « Déjà l’été, « ça » 😀 c'est ‑ ok »
  (apostrophe typographique, guillemets, emoji, tiret insécable) et **collage** par presse-papiers
  de « Collé : Sooatek à Nosy Be » : tous deux reçus à l'identique. (Le test avait un défaut : le
  collage se faisait sur le thread de la fenêtre, qui lisait le presse-papiers après sa
  restauration ; corrigé, le collage tourne maintenant sur un autre thread comme en usage réel.)
- `win::selection::tests::capture_reelle` (nouveau) : sélection « Nosy Be Hell-Ville » copiée par
  Ctrl+C simulé, presse-papiers de l'utilisateur rendu intact ensuite.

## 3. Application en mode normal (`scripts\essai-appli.ps1`)

Lancée dans la session de Florent (tâche planifiée, comme un double-clic), 12 à 15 s au repos,
puis arrêtée par `sooavoice.exe quitter` (message `WM_APP_QUIT` à la fenêtre de l'appli, pas de
kill). Deux essais.

Journal du 2e essai (extrait) :

```
18:06:04.426 INFO démarrage de Sooavoice version="0.1.0" autostart=false
18:06:04.428 INFO vocabulaire chargé mots=321 remplacements=131 prompt_caracteres=600
18:06:04.459 INFO raccourcis enregistrés bascule=Ctrl+Alt+Espace ajout=Ctrl+Alt+Maj+M
18:06:04.459 WARN Raccourci déjà pris par une autre application : Ctrl+Alt+Espace / Ctrl+Alt+Maj+M utilisés pour cette session (…)
18:06:04.470 INFO icône de notification créée
18:06:04.471 INFO prêt (écoute coupée)
18:06:05.673 INFO modèle chargé sur GPU gpu=NVIDIA GeForce RTX 5070 Ti
18:06:17.043 INFO arrêt demandé
18:06:17.066 INFO arrêt propre code=0
```

- Démarrage jusqu'à « prêt » : 45 ms ; modèle GPU chargé 1,2 s plus tard.
- **Ctrl+Alt+M est déjà pris par une autre application sur ce PC** : au 1er essai, l'échec
  annulait aussi Ctrl+Alt+Espace (enregistrement tout-ou-rien). Corrigé : repli automatique
  pour le seul raccourci en conflit (Ctrl+Alt+Maj+M), annoncé par une bulle, et depuis la revue
  enregistré dans la configuration.
- Arrêt propre en ~25 ms après la demande, code de sortie 0.
- Aucun avertissement ni erreur dans le journal en dehors du conflit de raccourci.

## 4. Ressources

| Situation | CPU (en % d'un cœur) | Mémoire | VRAM |
|---|---|---|---|
| Appli au repos, écoute coupée, modèle GPU chargé | **0,00 %** (moyenne et max sur 10 s) | 460 Mo (ensemble de travail) | **+2 154 Mo** (1 542 → 3 696 Mo utilisés sur la carte) |
| Rejeu au rythme réel, GPU (≈ écoute + transcription continues) | médiane 4,4 %, moyenne 8,2 % | 529 Mo max | +2 153 Mo (1 412 → 3 565 Mo) |
| Rejeu au rythme réel, CPU de secours | médiane 4 %, moyenne 87 %, pic 475 % (≈ 5 cœurs pendant une phrase) | 701 Mo max | 0 |

Le moteur annonce ~1,9-2,0 Go de VRAM libre en moins après chargement (sonde ggml). Le VAD Silero
seul coûte 1,5 à 2,9 % d'un cœur (mesure de l'agent audio) ; il ne tourne que pendant l'écoute.
La mémoire « privée » du processus affiche ~3,2 Go (réservations du pilote CUDA), sans effet sur
l'ensemble de travail.

## 5. Ce qui n'a pas été mesuré ni testé

- **La voix de Florent** : ni WER ni latence. C'est le prochain pas (`sooavoice.exe bench`, ~10 min).
- **Le micro réel dans l'appli** : l'ouverture du micro a été testée par l'agent audio (3 s, casque
  G733), mais pas une vraie dictée de bout en bout (parler → texte tapé) : il faut quelqu'un qui parle.
- **Raccourcis globaux et clics** pendant l'essai de l'appli : enregistrés, mais personne n'a appuyé
  dessus ; bascule d'écoute, bouton flottant, menus et dialogues non exercés à la main.
- **Vrais logiciels cibles** (Word, Outlook, Chrome/Gmail/Docs, VS Code, Terminal, Teams, appli
  administrateur) : seule une zone EDIT Win32 a été testée.
- Vraie erreur CUDA en pleine écoute (simulée seulement, voir § 0), retour automatique au GPU,
  micro débranché, changement de micro par défaut, accès au micro refusé : codés, non provoqués.
- VRAM, CPU et mémoire sur plusieurs heures d'écoute active : non mesurés.
- Démarrage avec Windows : la clé Run n'a pas été touchée (tests sur une clé de test seulement).
- Contrôle visuel (icône, bouton, bulles, DPI, plusieurs écrans) : non fait.

## 6. Reproduire

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\make-bench-tts.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\make-bench-long.ps1
.\target\release\sooavoice.exe bench --replay testdata\banc-long                 # coupe forcée, hésitations
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --limite 6 --attente 1800
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\essai-appli.ps1 -Seconds 40 -Plantage 8
.\target\release\sooavoice.exe bench --replay testdata\banc-tts                  # défaut
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --beam 1
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --no-prompt
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --cpu --limite 12
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-interactive.ps1 -Arguments 'essai-saisie testdata\banc-tts\013.wav'
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\essai-appli.ps1 -Seconds 15
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\test-interactive.ps1 -Filter injection_reelle -IncludeIgnored -NoCapture
```

Chaque rejeu écrit `rapport.md` et `rapport.json` dans `testdata\banc-tts\rejeu-<date>-<réglages>\`.


### Comparaison : Whisper actuel forcé en malgache (21/12/2026)

Mêmes 200 phrases (`corpus-mg/refs.tsv`, test court de `badrex/malagasy-speech-full`), même normalisation
(`wer::normalize`), `bench-fichiers --moteur whisper-mg --cpu --model ggml-large-v3-turbo-q8_0.bin --threads 8`
(build sans CUDA : le délai n'est pas celui du GPU, la justesse si).

| Moteur | WER | Délai médian |
|---|---|---|
| w2v-bert malgache (int8, sherpa, 8 fils) | **15,19 %** | 337 ms |
| Whisper large-v3-turbo q8_0 forcé en `mg` (CPU) | 114,52 % (2058 erreurs / 1797 mots) | 1 432 ms |

Whisper invente une orthographe phonétique (« Apoog tel samnyaf aytana… » pour « boky telo samihafa ahitana… ») :
inutilisable comme moteur malgache.

### Quantification de l'export sherpa : décision

Sur 958 phrases courtes (Python, WSL, appariées) : export sherpa int8 15,44 %, int8 publié 15,41 %, fp32 15,11 % ;
écart sherpa − publié d'environ +0,03 point (15,44 − 15,41 ; le calcul apparié d'origine donnait
+0,04, sans doute un effet d'arrondi), IC95 [−0,33 ; +0,42]. Sur 200 phrases : +0,42 à +0,61 point selon la normalisation,
non significatif (11 phrases meilleures, 17 moins bonnes). L'échantillon de 958 est le plus fiable : l'export int8
est gardé (seuil du contrat : 0,5 point).
