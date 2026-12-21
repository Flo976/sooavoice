# Mesures du correcteur (21/12/2026)

Banc : `banc-correcteur` (build de publication), délai de 4 s par phrase, température 0, raisonnement coupé.
Jeu : `crates/sooavoice-correcteur/testdata/pieges.tsv` (170 cas, 174 phrases, dont 59 phrases déjà justes), avec `vocab-pieges.txt` et `remplacements-pieges.tsv`.
« ben » et « bah » ont été un temps sortis des hésitations (prudence), puis y ont été remis par décision de l'utilisateur (21/12/2026, voir la mesure 3) : hes08 et hes12 attendent de nouveau leur retrait.
Machine : RTX 5070 Ti 16 Go, Core Ultra 7 265K (iGPU Intel), 64 Go de RAM. llama.cpp en Vulkan et en version processeur.

Définitions : « justes intactes » = part des phrases déjà justes qui ne sont pas touchées ; « ≠ réf. » = part des cas dont le texte final diffère de la référence ; précision et rappel = éditions mot à mot comparées à la référence ; « sens modifié » = textes finaux qui violent un invariant de sens (vérification automatique) ; « brut » = sortie du modèle avant le gardien.

## A. Jeu piégé complet (170 cas), RTX

| Moteur | Matériel | Justes intactes | ≠ réf. | Précision | Rappel | Sens modifié (final) | Brut viole un invariant | Refus / propositions | Délais dépassés | Latence phrase méd. / p95 / max (ms) | Chargement | 1er appel |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Passe seule | - | 100 % (59/59) | 48,8 % | 80,0 % (28/35) | 23,7 % | 0/174 | - | - | - | ~0 | - | - |
| Qwen3.5-2B Q4_K_M | RTX 5070 Ti (Vulkan0) | 98,3 % (58/59) | 32,4 % | 92,5 % (62/67) | 52,5 % | 0/174 | 6,4 % | 53,2 % | 1 | 69 / 85 / 146 | 9,6 s | 19,5 s |
| Ministral-3-3B Q4_K_M | RTX 5070 Ti | 91,5 % (54/59) | 37,6 % | 76,6 % (59/77) | 50,0 % | 0/174 | 14,4 % | 71,0 % | 0 | 67 / 96 / 1558 | 5,5 s | 1,9 s |
| Qwen3.5-4B Q4_K_M | RTX 5070 Ti | 98,3 % (58/59) | 27,6 % | 92,0 % (69/75) | 58,5 % | 0/174 | 2,9 % | 47,4 % | 0 | 129 / 157 / 239 | 6,5 s | 5,7 s |
| Ollama qwen3:14b | RTX (Ollama) | 98,3 % (58/59) | 26,5 % | 94,7 % (72/76) | 61,0 % | 0/174 | 2,9 % | 47,6 % | 0 | 265 / 338 / 387 | - | 0,5 s* |
| Ollama mistral-small3.2:24b | RTX + RAM (Ollama) | 98,3 % (58/59) | 27,1 % | 95,9 % (70/73) | 59,3 % | 0/174 | 6,2 % | 54,7 % | 14 | 948 / 2631 / 3789 | - | 45,7 s |

\* modèle déjà chargé par le passage précédent (le premier passage, raté, l'avait chargé).

## B. Palier faible : Qwen3.5-2B, 60 premiers cas du jeu piégé

(Ces 60 premiers cas ne contiennent aucune phrase déjà juste.)

| Moteur | Matériel | ≠ réf. | Précision | Rappel | Sens modifié | Refus / propositions | Latence phrase méd. / p95 / max (ms) | Latence cas méd. / p95 | Chargement | 1er appel |
|---|---|---|---|---|---|---|---|---|---|---|
| Qwen3.5-2B Q4_K_M | RTX 5070 Ti (Vulkan0), témoin | 58,3 % | 90,9 % (30/33) | 45,5 % | 0/63 | 50,9 % | 70 / 88 / 138 | 70 / 123 | 3,1 s | 1,6 s |
| Qwen3.5-2B Q4_K_M | iGPU Intel du Core Ultra 7 265K (Vulkan1) | 58,3 % | 90,6 % (29/32) | 43,9 % | 0/63 | 51,9 % | 775 / 941 / 1020 | 779 / 1020 | 5,2 s | 2,8 s |
| Qwen3.5-2B Q4_K_M | processeur seul (llama-cpu, -ngl 0) | 60,0 % | 90,6 % (29/32) | 43,9 % | 0/63 | 51,9 % | 377 / 504 / 554 | 397 / 532 | 1,5 s | 0,5 s |

## C. Jeu privé (historique local des dictées, comptes agrégés seulement, aucun texte)

Vocabulaire : 194 termes et 259 remplacements de l'utilisateur, plus la table de base. Aucune référence, donc ni précision ni rappel.

| Moteur | Cas / phrases | Cas modifiés | Sens modifié (final, automatique) | Brut viole un invariant | Recopie / accepté / refusé | Refus / propositions | Erreurs | Latence phrase méd. / p95 / max (ms) |
|---|---|---|---|---|---|---|---|---|
| Passe seule | 1621 / 1793 | 3,0 % (48) | 0/1793 | - | - | - | - | ~0 |
| Qwen3.5-4B Q4_K_M, RTX | 1621 / 1793 | 32,1 % (520) | 0/1793 | 8,2 % (147) | 50,5 % / 28,1 % / 21,4 % | 43,2 % (384/888) | 0 | 117 / 235 / 2493 |

## Constats

- **Aucun sens modifié** après le gardien, sur aucun passage (invariants automatiques ; relecture à la main encore à faire). Le gardien rattrape toutes les sorties brutes fautives (jusqu'à 14 % chez Ministral).
- **Qwen3.5-4B** est le meilleur compromis local : précision 92 %, rappel 58,5 %, 2,9 % de sorties brutes fautives, 129 ms par phrase sur la RTX. Il égale presque qwen3:14b et mistral-small3.2:24b, qui sont 2 à 7 fois plus lents (mistral-small dépasse 4 s sur 14 phrases sur 174).
- **Qwen3.5-2B** fait presque aussi bien (précision 92,5 %, rappel 52,5 %) : c'est le modèle du palier faible. **Ministral-3-3B est écarté** : il retouche 5 phrases justes sur 59, sa précision n'est que de 77 % et 71 % de ses propositions sont refusées.
- **Palier faible** : sur cette machine, le processeur seul (377 ms) est deux fois plus rapide que l'iGPU Intel en Vulkan (775 ms), pour la même qualité. Les deux restent sous le délai de 4 s.
- **Le frein principal est le gardien, pas le modèle** : environ la moitié des propositions sont refusées, et la plupart sont de bonnes corrections d'accord qui sortent de la liste blanche (« vérifier » → « vérifie », « était » → « étaient », « stockés » → « stockées », « mettre a jour » → « mettre à jour »). Changer le prompt ne réglerait pas cela, donc le prompt n'a pas été retouché. Le rappel ne montera qu'en élargissant prudemment `finale_ok` et la liste fermée des accents (a → à dans « mise à jour », etc.).
- Le seuil du contrat sur les phrases justes (≥ 98 %) est tenu de justesse par Qwen 2B et 4B (58/59). Le seuil de précision (≥ 90 %) est tenu. Le seuil « 0 sens modifié sur au moins 300 phrases » est tenu de façon automatique (1793 phrases privées et 174 piégées), mais il reste à le confirmer en relisant à la main.
- Correction faite pendant la mesure (`llama.rs`) : Ollama ignore `think: false` sur `/v1`. qwen3:14b raisonnait dans le champ `reasoning` et rendait un contenu vide (174 refus « proposition vide »). Le client envoie maintenant `reasoning_effort: "none"` aux points d'accès distants et détecte aussi le champ `reasoning`. Le tableau donne le passage refait après cette correction.
- Note : le précédent passage « Qwen3.5-2B --device Vulkan1 » tournait sur l'iGPU Intel, pas sur la RTX (sur cette machine, Vulkan0 = RTX et Vulkan1 = Intel).

Les rapports ligne par ligne restent hors du dépôt, dans `%USERPROFILE%\dev\correcteur-modeles\rapports\`. Ceux du jeu privé contiennent du texte dicté et ne doivent jamais entrer dans le dépôt.

## D. Assouplissement du gardien (21/12/2026), Qwen3.5-4B Q4_K_M, RTX (Vulkan0)

Le banc compte maintenant les raisons de refus par catégorie (texte entre « » et [ ] masqué, chiffres aussi : rien de la dictée).
Assouplissements, chacun avec tests d'acceptation et voisins refusés (`garde::tests::assouplir6_*`) : point final ajouté à un texte sans ponctuation de fin enlevé de la proposition (jamais ajouté, le reste est jugé) ; « a jour » → « à jour » après mise/mettre/tenir ; participe après être accordé à un sujet nominal dont le genre et le nombre se lisent ; participe après avoir (sujet juste avant, mot après → masculin singulier ; relative « nom que sujet avoir » → accord avec l'antécédent non ambigu) ; épithète participe ou adjectif épicène après « déterminant pluriel + nom » ; verbe au pluriel après un groupe sujet pluriel avec complément (« les journaux d'erreur montrent ») ; infinitif après modal + pronom (« allons la présenter », « pouvez m'envoyer ») ; virgule après un marqueur de tête (« Attention, », « En revanche, ») ; doublons chevauchants (« je vais je vais », « c'est c'est ») ; vocabulaire en plusieurs jetons (« lama cpp » → « llama.cpp ») et accent seul sur un nom propre (« Radéon » → « Radeon »). Faille corrigée au passage : virgule ou point ajouté au milieu de « de plus en plus », « de temps en temps »…

| Jeu | Passage | Justes intactes | ≠ réf. | Précision | Rappel | Sens modifié (final) | Refus / propositions |
|---|---|---|---|---|---|---|---|
| pieges.tsv (170 cas, 174 phrases) | avant | 100 % (64/64) | 28,8 % | 95,1 % (58/61) | 52,7 % | 0/174 | 63,9 % (46/72) |
| pieges.tsv | après | 100 % (64/64) | 11,8 % | 96,7 % (88/91) | 80,0 % | 0/174 | 17,5 % (11/63) |
| privé (1621 cas, 1793 phrases) | avant | - | - | - | - | 0/1793 | 74,2 % (659/888) |
| privé | après | - | - | - | - | 0/1793 | 55,7 % (447/802) |

Les points finaux seuls enlevés comptent maintenant comme « recopie à l'identique ». Les refus restants du privé sont surtout des règles de sens laissées telles quelles (virgule retirée, mot ajouté ou retiré, incise, nom propre).

## Mesure 2 (21/12/2026) : mesure finale, un serveur à la fois

Gardien assoupli (section D), build de publication, délai 4 s par phrase. Jeu piégé complet : 170 cas, 174 phrases, dont 64 phrases déjà justes. Jeu privé : 1621 cas, 1793 phrases (194 termes, 259 remplacements de l'utilisateur, plus la table de base), comptes seulement.

Mémoire : « pic RAM » = pic de la mémoire de travail (PeakWorkingSet) du processus llama-server, relevé toutes les 400 ms ; elle compte les pages du fichier .gguf projetées en mémoire. « Privée » = plus haute mémoire privée relevée. VRAM : Windows (WDDM) ne donne pas la VRAM par processus ; c'est le pic de mémoire utilisée de la RTX (nvidia-smi) moins la valeur avant lancement, donc une approximation (contexte 4096, un emplacement). Chargement = du lancement au premier `/health` à 200.

### Jeu piégé (pieges.tsv complet)

| Moteur | Matériel | Justes intactes | ≠ réf. | Précision | Rappel | Sens modifié (final) | Brut viole un invariant | Refus / propositions | Délais dépassés | Latence phrase méd. / p95 / max (ms) | Chargement | 1er appel | Pic RAM (privée) | VRAM |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Passe seule | - | 100 % (64/64) | 40,6 % | 100 % (38/38) | 34,5 % | 0/174 | - | - | - | ~0 | - | - | - | - |
| Qwen3.5-2B Q4_K_M | RTX 5070 Ti (Vulkan0) | 100 % (64/64) | 16,5 % | 97,6 % (81/83) | 73,6 % | 0/174 | 5,7 % (10) | 31,8 % (21/66) | 0 | 67 / 83 / 111 | 3,7 s | 2,0 s | 1743 Mio (2115) | ~1,4 Gio |
| Qwen3.5-4B Q4_K_M | RTX 5070 Ti (Vulkan0) | 100 % (64/64) | 11,8 % | 96,7 % (88/91) | 80,0 % | 0/174 | 1,7 % (3) | 17,5 % (11/63) | 0 | 130 / 165 / 192 | 4,1 s | 1,9 s | 3308 Mio (4566) | ~3,5 Gio |
| Qwen3.5-2B Q4_K_M | processeur seul (llama-cpu, -ngl 0) | 100 % (64/64) | 16,5 % | 97,6 % (81/83) | 73,6 % | 0/174 | 5,2 % (9) | 31,8 % (21/66) | 0 | 375 / 511 / 599 | 1,3 s | 0,6 s | 1976 Mio (1002) | 0 |

### Jeu privé (comptes agrégés seulement, aucun texte)

| Moteur | Cas modifiés | Sens modifié (final, automatique) | Brut viole un invariant | Recopie / accepté / refusé | Refus / propositions | Erreurs | Latence phrase méd. / p95 / max (ms) | Durée totale | Chargement | Pic RAM (privée) | VRAM |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Passe seule | 3,2 % (52) | 0/1793 | - | - | - | - | ~0 | 0,1 s | - | - | - |
| Qwen3.5-4B Q4_K_M, RTX (Vulkan0) | 23,4 % (380) | 0/1793 | 8,1 % (145) | 55,3 % / 19,8 % / 24,9 % | 55,7 % (447/802) | 0 | 101 / 208 / 448 | 205 s | 4,1 s | 3289 Mio (4332) | ~3,1 Gio |
| Qwen3.5-2B Q4_K_M, processeur seul | 23,6 % (383) | 0/1793 | 10,5 % (188) | 44,2 % / 19,6 % / 36,1 % | 64,8 % (648/1000) | 0 | 253 / 683 / 1438 | 547 s | 1,1 s | 1977 Mio (1002) | 0 |

### Constats

- **Aucun sens modifié** après le gardien sur les cinq passages (0/174 et 0/1793, invariants automatiques). Aucune phrase juste touchée (64/64), aucun délai dépassé, aucune erreur.
- **Qwen3.5-4B sur la RTX** reste le meilleur : précision 96,7 %, rappel 80 %, 1,7 % de sorties brutes fautives, 130 ms par phrase, environ 3,3 Gio de RAM et 3,5 Gio de VRAM.
- **Qwen3.5-2B** donne la même sortie finale sur la RTX et sur le processeur (précision 97,6 %, rappel 73,6 %), au prix d'un rappel inférieur de 6 points au 4B. Sur le processeur seul : 375 ms par phrase sur le jeu piégé, 253 ms en médiane et 1,4 s au pire sur le privé, sous le délai de 4 s ; environ 2 Gio de mémoire de travail (dont 1 Gio privé, le reste est le fichier du modèle projeté), aucune VRAM, chargement en 1,1 à 1,3 s.
- Sur le privé, le 2B propose plus (1000 propositions contre 802) et se fait refuser plus (64,8 % contre 55,7 %, surtout mots retirés et finales sur un nom propre possible) : le gardien absorbe l'écart, le nombre de cas modifiés est le même (383 contre 380).
- Les chiffres de la passe seule changent par rapport à la section A parce que le jeu et la passe ont évolué depuis (64 phrases justes, au lieu de 59).

Rapports ligne par ligne (hors dépôt, `%USERPROFILE%\dev\correcteur-modeles\rapports\`) : `m2-pieges-passe.tsv`, `m2-pieges-2B-RTX.tsv`, `m2-pieges-4B-RTX.tsv`, `m2-pieges-2B-CPU.tsv` ; privés (texte dicté, jamais dans le dépôt) : `prive-m2-passe.tsv`, `prive-m2-4B-RTX.tsv`, `prive-m2-2B-CPU.tsv`.

## Mesure 3 (21/12/2026) : après la relecture du correcteur

Changements de la crate (relecture B2, I1, I2 et décision sur « ben »/« bah ») :
- **B2** : plus aucun rapprochement approximatif depuis un mot seul, ni dans la passe ni au gardien (« conférence » → « Confluence », « matrice » → « Maurice », « fascine » → « Fascene » : acceptés avant, refusés maintenant). Depuis plusieurs mots (« cloude code » → « Claude Code ») et par paire de `remplacements.tsv`, rien ne change.
- **I1** : la casse du vocabulaire n'est imposée que si elle est sûre : forme marquée (capitale interne, chiffre, signe : « GitHub », « PHP 8.3 », « Windows 11 »), ou plusieurs mots tout en minuscules dont un n'est pas courant (« claude code »). Un mot seul qui ne gagnerait qu'une majuscule initiale reste (« vite », « signal », « composer », « malt », « rust », « whisper ») ; « Claude code » aussi. Le gardien refuse de même toute majuscule initiale mise hors tête de phrase, avec ou sans déterminant.
- **I2** : un mot répété n'est retiré que s'il est un mot-outil court (liste fermée `BEGAIEMENTS`) suivi d'un mot ; une suite de plusieurs mots répétée, que si elle en contient un. « son son. », « ton ton. », « C plus plus », « Oh là là », « kif kif », « très très fort », « mora mora » restent.
- **« ben », « bah », « beh »** : de nouveau des hésitations. « Ben » prénom reste protégé : avec une majuscule, retiré seulement en tête de phrase devant un pronom, « oui », « non », « si », « voilà » ; en minuscules, seulement en tête de proposition.

Jeu : 20 cas ajoutés à la fin de `pieges.tsv` (hes22, hes23, jus33 à jus50 : prénom « Ben », vrais mots proches du vocabulaire de base, mots répétés qui portent le sens) et 8 termes du vocabulaire de base ajoutés à `vocab-pieges.txt` (Confluence, Fascene, Maurice, Mayotte, Vite, Composer, Signal, Malt). Références changées : hes08 et hes12 (retrait de « Ben » et « Bah »), et, par la nouvelle règle, hes15 (« tests tests » gardé), voc09 (« Claude code » gardé), voc17 (« whisper » gardé), voc21 (« rust » gardé). « 170 cas » = les 170 premiers cas, ceux de la mesure 2 (`--limite 170`).

Même machine, build de publication du banc, délai 4 s, Qwen3.5-4B Q4_K_M sur la RTX 5070 Ti (Vulkan0), llama-server b13559 Vulkan.

| Jeu | Moteur | Justes intactes | ≠ réf. | Précision | Rappel | Sens modifié (final) | Brut viole un invariant | Refus / propositions | Délais dépassés | Latence phrase méd. / p95 / max (ms) | Chargement | 1er appel |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 170 cas, mesure 2 | Passe seule | 100 % (64/64) | 40,6 % | 100 % (38/38) | 34,5 % | 0/174 | - | - | - | ~0 | - | - |
| 170 cas, mesure 3 | Passe seule | 100 % (68/68) | 39,4 % | 100 % (36/36) | 34,0 % | 0/174 | - | - | - | ~0 | - | - |
| 190 cas, mesure 3 | Passe seule | 100 % (86/86) | 35,3 % | 100 % (38/38) | 35,2 % | 0/194 | - | - | - | ~0 | - | - |
| 170 cas, mesure 2 | Qwen3.5-4B, RTX | 100 % (64/64) | 11,8 % | 96,7 % (88/91) | 80,0 % | 0/174 | 1,7 % (3) | 17,5 % (11/63) | 0 | 130 / 165 / 192 | 4,1 s | 1,9 s |
| 170 cas, mesure 3 | Qwen3.5-4B, RTX | 100 % (68/68) | 11,2 % | 97,7 % (85/87) | 80,2 % | 0/174 | 0,6 % (1) | 20,6 % (13/63) | 0 | 133 / 169 / 253 | 4,1 s | 1,9 s |
| 190 cas, mesure 3 | Qwen3.5-4B, RTX | 100 % (86/86) | 10,0 % | 97,8 % (87/89) | 80,6 % | 0/194 | 1,0 % (2) | 25,4 % (17/67) | 0 | 131 / 172 / 310 | 6,3 s | 2,3 s |

Les « justes intactes » passent de 64 à 68 sur les 170 cas parce que quatre références sont devenues la source (hes15, voc09, voc17, voc21).

### Constats

- **Aucun sens modifié** (0/174, 0/194), aucune phrase juste touchée, aucun délai dépassé, aucune erreur. Les 20 nouveaux cas finissent tous à la référence, avec ou sans modèle : les propositions fautives du modèle (« Claude code » → « Claude Code » en jus43, « plus plus », « très très », « kif kif ») sont refusées par le gardien.
- **Comparaison honnête avec la mesure 2** (mêmes 170 cas, références de la mesure 2) : le 4B finit à la référence sur 147 cas contre 150 (≠ réf. 13,5 % contre 11,8 %), la passe seule sur 99 contre 101. Les quatre cas perdus sont voulus (hes15, voc09, voc17, voc21 : un mot plein répété, « Claude code », « whisper » et « rust » seuls ne sont plus touchés) ; hes08 est gagné (« Ben » retiré devant « je »). Rien d'autre ne change sur ces 170 cas.
- Nouvelles raisons de refus : « majuscule sur un mot peut-être courant » (4 sur 190 cas) et « mot répété retiré (pas un bégaiement sûr) » (3). Le prix de la prudence est que « whisper », « rust » ou un nom en minuscules ne prennent plus seuls leur majuscule : il faut une paire dans `remplacements.tsv`.
- Le jeu privé n'a pas été remesuré.

Contre-relecture (même jour) : « son » et « ton » sortis de `BEGAIEMENTS` (noms : « son son de guitare »), « Ben » gardé devant « nous », « vous », « écoute » et, en minuscules, devant tout mot hors de `APRES_BEN_HESITATION` (« Oui, ben est là »), casse d'une forme de plusieurs mots refusée juste après un déterminant (« une passion web »). 5 cas ajoutés (jus51 à jus55) et « Passion Web » dans `vocab-pieges.txt`. Passe seule, 195 cas : justes intactes 100 % (91/91), ≠ réf. 34,4 %, précision 100 % (38/38), rappel 35,2 %, 0/199 invariant violé (rapport `m4-pieges-passe.tsv`). Le modèle n'a pas été remesuré.

Rapports ligne par ligne (hors dépôt, `%USERPROFILE%\dev\correcteur-modeles\rapports\`) : `m3-pieges-passe.tsv`, `m3-pieges170-passe.tsv`, `m3-pieges-4B-RTX.tsv`, `m3-pieges170-4B-RTX.tsv`.

## Mesure 4 (21/12/2026) : après la contre-relecture (vrais mots et vocabulaire de base)

Changements de la crate (contre-relecture de c86e68d, défauts 1 à 5) :
- **Vrais mots français jamais vers une forme de base** (défauts 1 à 3, fermés comme une classe) :
  chaque forme du vocabulaire garde son origine (utilisateur ou base). Le rapprochement approximatif,
  le collage et la remise en casse vers une forme de base ne partent plus jamais d'une suite de vrais
  mots français, en tête de phrase comme ailleurs, ni dans la passe ni au gardien (« mal caché » →
  « malgache », « ma botte » → « Mayotte », « pont est » → « pentest », « son net » → « Sonnet »,
  « qui vit est » → « Vitest », « vraie passion web » → « Passion Web », « Claude a codé » →
  « Claude Code », « Google arrive » → « Google Drive » : acceptés avant, refusés maintenant). Le
  dictionnaire est celui de Windows (fr-FR, trait `Dictionnaire` du crate, `src/win/orthographe.rs`) ;
  sans lui, plusieurs mots ne vont jamais vers une forme de base. Paires exactes et formes de
  l'utilisateur : inchangées.
- **Hésitations qui sont des noms** (défaut 4) : « hum », « hm », « ben », « bah », « beh » restent
  après un titre (« M. Bah » : le point d'un titre ne finit plus la phrase), un déterminant (« un
  hum »), une préposition (« chez Bah »), avec une majuscule hors tête de phrase, et « Bah » en tête
  devant un verbe (« Bah arrive demain ») ; une hésitation seule dans sa phrase (« Bah. », « Tu
  crois ? Bah ! ») reste.
- **Répétitions qui portent le sens** (défaut 5) : « est », « elle », « elles », « lui » sortis de
  `BEGAIEMENTS`, et comptés deux fois par les invariants (le gardien refuse aussi la perte venant du
  modèle).

**Test de propriété** (`crates/sooavoice-correcteur/tests/propriete_vocabulaire.rs`) : 351 phrases
ordinaires inventées (`testdata/phrases-ordinaires.txt`), voisines des entrées, croisées avec tout
`assets/vocabulaire-base.txt` : 49 410 candidats (chaque fenêtre de 1 à 3 mots remplacée par une forme
de base proche). Sans dictionnaire et avec un dictionnaire qui connaît tous les mots du corpus : 0
phrase modifiée par la passe, 0 candidat accepté. Avec l'ancienne règle (toutes les formes
traitées comme celles de l'utilisateur) : 40 fautes, passe et gardien confondus.

**Banc, jeu piégé (195 cas), passe seule**, build de publication du banc. Le banc compte comme de base
un terme de `assets/vocabulaire-base.txt` ou la bonne forme d'une paire de la table de base, les autres
comme ajoutés par l'utilisateur ; `--dictionnaire` donne la liste des mots du jeu que le
vérificateur de Windows connaît (`testdata/dico-pieges.txt`, 616 mots sur 646).

| Dictionnaire | Justes intactes | ≠ réf. | Précision | Rappel | Sens modifié (final) |
|---|---|---|---|---|---|
| Contre-relecture de la mesure 3 (avant) | 100 % (91/91) | 34,4 % | 100 % (38/38) | 35,2 % | 0/199 |
| Aucun (mode coupé) | 100 % (91/91) | 35,4 % | 100 % (36/36) | 33,3 % | 0/199 |
| Mots du jeu connus de Windows | 100 % (91/91) | 35,9 % | 100 % (35/35) | 32,4 % | 0/199 |

Deuxième contre-relecture (même jour, paires de la table de base, hésitations-noms, répétitions
porteuses, accents d'un mot seul) : mesures ci-dessus, rapports `m5-pieges-passe.tsv` et
`m5-pieges-passe-dico.tsv` refaits. Perdus sans dictionnaire : voc03 (« git hub », paire de vrais
mots, retirée du correcteur) et voc05 (« hugging face », paire de casse seule : deux mots sans
dictionnaire). Avec le dictionnaire, voc05 revient, mais voc01 (« cloud code ») et voc16 (« guide
hub ») sont perdus : le banc compte comme de base toute paire dont la bonne forme est de base, et
leurs mots sont tous connus ; dans l'appli, ces paires de `remplacements-pieges.tsv` seraient à
l'utilisateur et s'appliqueraient. Le test de propriété compte maintenant 381 phrases (30 de la
deuxième contre-relecture) croisées avec le vocabulaire et la table de base : 55 220 candidats, 0
faute dans les deux modes ; en remettant l'ancienne règle de chaque classe, 8 fautes (paires de
base), 10 (hésitations-noms), 2 (répétitions) et 4 (accents, sans dictionnaire).

**Qwen3.5-4B non remesuré** : la RTX 5070 Ti n'avait que 4313 à 4336 Mio libres (un autre modèle y
était chargé), sous les 4608 Mio que l'appli exige pour le 4B ; le modèle n'a pas été lancé. Les
propositions du modèle passent par le même gardien : rien de ce qu'il accepte ne peut aller d'une
suite de vrais mots vers une forme de base.

**Ce qui est perdu en rappel** (18 transcriptions inventées de noms du vocabulaire de base, passe
seule, sans paire) :

| Transcription | Avant | Sans dictionnaire | Dictionnaire de Windows |
|---|---|---|---|
| j'utilise claude code | Claude Code | inchangé | Claude Code |
| j'utilise cloude code | Claude Code | inchangé | Claude Code |
| j'ouvre google drive | Google Drive | inchangé | inchangé |
| on passe sur google meet | Google Meet | inchangé | Google Meet |
| je lance vs code | VS Code | inchangé | inchangé |
| on déploie sur google cloud | Google Cloud | inchangé | inchangé |
| le modèle hugging face | Hugging Face | inchangé | Hugging Face |
| on utilise github actions | GitHub Actions | GitHub actions | GitHub Actions |
| la commande cloud run | Cloud Run | inchangé | inchangé |
| on part à nosy be | Nosy Be | inchangé | Nosy Be |
| on code en next js | Next.js | inchangé | Next.js |
| il travaille sur mondial relay | Mondial Relay | inchangé | Mondial Relay |
| il passe à php 8.3 | PHP 8.3 | PHP 8.3 | PHP 8.3 |
| on teste avec play right | Playwright | inchangé | Playwright |
| on utilise lexik jwt | Lexik JWT | inchangé | Lexik JWT |
| une passion web, il vit à sainte marie, on a lu l'ai act | inchangés | inchangés | inchangés |

Avec le dictionnaire de Windows, 4 noms sur 15 ne se corrigent plus : ceux dont tous les mots sont
français pour lui (« google », « drive », « vs », « code », « cloud », « run »). Sans dictionnaire
(langue française absente), seuls les noms d'un mot restent (« PHP 8.3 » passe par « PHP » seul).
Remède dans les deux cas : le nom dans le vocabulaire personnel, ou une paire dans
`remplacements.tsv`. Le jeu privé n'a pas été remesuré.

Rapports ligne par ligne (hors dépôt) : `m5-pieges-passe.tsv`, `m5-pieges-passe-dico.tsv`.

## Mesure 5 (21/12/2026) : voie prudente (troisième relecture)

Changements de la crate et de l'appli (relecture de 30b1f64, constats A0 à A3) :
- **Un mot inconnu n'est pas une preuve de faute** (A0) : un seul mot inconnu du dictionnaire
  rouvrait le rapprochement de toute la fenêtre, or c'est le plus souvent un prénom (« Soa cette
  semaine » → « Sooacette semaine », « claudia code » → « Claude Code », « malo gâche » →
  « malgache »). Désormais, dans la passe et au gardien : plus aucun rapprochement approximatif,
  vers aucune forme ; vers une forme de base, plus aucun collage de plusieurs mots, dictionnaire
  ou non ; un mot seul aux mêmes lettres seulement s'il est inconnu du dictionnaire et n'a pas la
  forme d'un nom propre possible (lettres seules avec une voyelle, en minuscules ou initiale seule
  en capitale), ou si la forme est à casse mêlée (« GitHub »). Restent les paires exactes.
- **Lettres seules françaises** (A1) : « à », « a », « y », « ô », « ù », « ç » comptent comme
  françaises (« maths sup à base » ne devient plus « maths Supabase »).
- **Formes de l'utilisateur** (A2) : plus « tout permis » ; collage de plusieurs mots aux mêmes
  lettres seulement, avec un dictionnaire, si l'un des mots est inconnu et qu'aucun n'est un prénom
  connu avec sa seule majuscule (« claude ») ; jamais depuis de vrais mots (« son net » reste même
  avec « Sonnet » ajouté, « ma botte » même avec « Mayotte »).
- **Mineurs** (A3) : « bah », « hum » après une conjonction sans virgule en fin de proposition
  restent (« Il hésite entre oui et bah. ») ; le point d'une initiale ne finit plus la phrase dans
  les jetons (« A. Bah, je crois. » reste) ; le vérificateur d'orthographe est borné (300 ms par
  mot, 300 ms de réponses lentes sur 2 s ; au-delà, mis de côté 60 s : mode coupé), son ouverture
  ratée est retentée après 5 min, et le premier mot est vérifié à l'ouverture (chargement).

**Test de propriété** : 381 phrases ordinaires, plus 768 phrases aux noms (12 prénoms français,
12 noms malgaches, en tête de phrase, au milieu, en minuscules et en suite de morceau, devant 8
suites dont le collage approche une forme), croisées avec tout le vocabulaire de base, la table de
base et un vocabulaire de l'utilisateur factice fait de mots français (« Sonnet », « Vitest »,
« Malgache », « Mayotte », « Claude Code »…) ; dictionnaire factice fidèle à Windows (prénoms
connus avec leur majuscule seulement, noms malgaches jamais). 0 faute, passe et gardien, dans les
six configurations (75 952 à 79 060 candidats par test aux noms). Avec le code de 30b1f64 : 26 à 34
fautes dans trois des quatre tests aux noms, et les 9 cas fixes des constats échouent. Contre le
**dictionnaire réel du poste** (test `noms_contre_le_dictionnaire_du_poste`, ignoré par défaut,
lancé une fois) : 262 344 candidats, 0 faute, dictionnaire resté disponible jusqu'au bout.

**Banc, jeu piégé (195 cas), passe seule**, mêmes options que la mesure 4 :

| Dictionnaire | Justes intactes | ≠ réf. | Précision | Rappel | Sens modifié (final) |
|---|---|---|---|---|---|
| Aucun (mode coupé) | 100 % (91/91) | 35,4 % | 100 % (36/36) | 33,3 % | 0/199 |
| Mots du jeu connus de Windows | 100 % (91/91) | 36,4 % | 100 % (34/34) | 31,5 % | 0/199 |

Sans dictionnaire, rien ne change par rapport à la mesure 4 (même rapport ligne à ligne). Avec le
dictionnaire, un seul cas perdu : voc05 (« hugging face » → « Hugging Face », deux mots vers une
forme de base).

**Qwen3.5-4B non remesuré** : la RTX 5070 Ti n'avait que 4314 Mio libres (un llama-server d'un autre
programme y tenait un modèle), sous les 4608 Mio que l'appli exige pour le 4B ; rien n'a été lancé.
Les propositions du modèle passent par le même gardien.

**Ce qui est perdu** (les 18 transcriptions de la mesure 4, passe seule, dictionnaire réel du
poste) : tous les noms de plusieurs mots sans paire exacte restent tels quels, avec ou sans
dictionnaire : « claude code », « cloude code », « google drive », « google meet », « vs code »,
« google cloud », « hugging face », « cloud run », « nosy be », « mondial relay », « play right »,
« lexik jwt ». Restent corrigés : « github actions » → « GitHub actions » (mot seul à casse mêlée),
« php 8.3 » → « PHP 8.3 » (sigle sans voyelle), « next js » → « Next.js » (paire exacte), « github »
→ « GitHub », « rgpd » → « RGPD ». « javascript » reste avec le dictionnaire (Windows le connaît).
Aussi perdus : « cuda » → « CUDA », « yolo » → « YOLO » (forme d'un nom possible), les à-peu-près
vers les formes de l'utilisateur (« cloude code », « lama cpp » → « llama.cpp »). Remède : une paire
exacte dans `remplacements.tsv`. Limite gardée : une paire exacte de la table s'applique même
après un prénom (« Soa tek » → « Sooatek »).

Rapports ligne par ligne (hors dépôt) : `m6-pieges-passe.tsv`, `m6-pieges-passe-dico.tsv`.

**Quatrième relecture** (casse du vocabulaire au gardien, mode coupé pour les formes de
l'utilisateur, réponse manquante côté sûr, hésitation après une conjonction), mêmes options,
rapports refaits sous les mêmes noms : sans dictionnaire, précision 100 % (35/35), rappel 32,4 %,
justes intactes 91/91, 0/199 sens modifié ; un cas de plus perdu, voc07 (« Radéon » → « Radeon »,
accent d'un mot seul vers une forme de l'utilisateur, refusé en mode coupé). Avec le
dictionnaire : inchangé (34/34, rappel 31,5 %, 0/199). Test aux noms contre le dictionnaire réel
du poste relancé une fois : 262 344 candidats, 0 faute.

## Ce qui est livré

Les choix mesurés ci-dessus sont ceux de l'appli (`src/correct.rs`) : carte NVIDIA dédiée → Qwen3.5-4B Q4_K_M sur la carte (llama-server Vulkan, délai 2 s) ; circuit intégré ou processeur seul → Qwen3.5-2B Q4_K_M sur le processeur (llama-server CPU, délai 4 s ; l'iGPU Intel était deux fois plus lent que le processeur, la Radeon 880M n'est pas mesurée : `materiel = "gpu"` force la carte). llama-server vient des archives officielles de llama.cpp b13559 (`llama-b13559-bin-win-vulkan-x64.zip`, `llama-b13559-bin-win-cpu-x64.zip`), celles de ces mesures, dont `scripts/paquet-llama.ps1` vérifie le SHA-256. Les modèles sont téléchargés à la demande (`scripts/fetch-models.ps1 -Correcteur auto`) et vérifiés par l'appli avant leur premier chargement. Usage : [`docs/UTILISATION.md`](UTILISATION.md#commande-vocale--amboary--corriger).
