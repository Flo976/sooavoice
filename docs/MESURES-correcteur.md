# Mesures du correcteur (21/12/2026)

Banc : `banc-correcteur` (build de publication), délai de 4 s par phrase, température 0, raisonnement coupé.
Jeu : `crates/sooavoice-correcteur/testdata/pieges.tsv` (170 cas, 174 phrases, dont 59 phrases déjà justes), avec `vocab-pieges.txt` et `remplacements-pieges.tsv`.
Depuis ces mesures, « ben » et « bah » ne sont plus des hésitations (décision de prudence) : hes08 et hes12 attendent désormais la phrase inchangée. Les chiffres ci-dessous datent d'avant ce changement.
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

## Ce qui est livré

Les choix mesurés ci-dessus sont ceux de l'appli (`src/correct.rs`) : carte NVIDIA dédiée → Qwen3.5-4B Q4_K_M sur la carte (llama-server Vulkan, délai 2 s) ; circuit intégré ou processeur seul → Qwen3.5-2B Q4_K_M sur le processeur (llama-server CPU, délai 4 s ; l'iGPU Intel était deux fois plus lent que le processeur, la Radeon 880M n'est pas mesurée : `materiel = "gpu"` force la carte). llama-server vient des archives officielles de llama.cpp b13559 (`llama-b13559-bin-win-vulkan-x64.zip`, `llama-b13559-bin-win-cpu-x64.zip`), celles de ces mesures, dont `scripts/paquet-llama.ps1` vérifie le SHA-256. Les modèles sont téléchargés à la demande (`scripts/fetch-models.ps1 -Correcteur auto`) et vérifiés par l'appli avant leur premier chargement. Usage : [`docs/UTILISATION.md`](UTILISATION.md#commande-vocale--amboary--corriger).
