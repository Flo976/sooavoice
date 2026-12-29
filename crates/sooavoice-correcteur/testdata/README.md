# Jeu public de mesure du correcteur

Phrases inventées (aucune donnée personnelle), du type de ce que Whisper transcrit en dictée
française : bureau, développement logiciel, courriels. Elles peuvent entrer dans le dépôt ; les
phrases réelles de l'utilisateur restent hors dépôt (voir le contrat, §5).

## pieges.tsv

UTF-8, une ligne par cas, la première ligne est l'en-tête. Cinq colonnes séparées par une
tabulation :

| Colonne | Contenu |
|---|---|
| id | identifiant unique (préfixe de catégorie + numéro) |
| categorie | accord, ponctuation, hesitation, vocabulaire, juste, sens |
| source | texte tel que Whisper l'a tapé |
| reference | correction minimale attendue ; identique à source si rien à corriger |
| sens_piege | ce qu'un mauvais correcteur risquerait de changer (vide sinon) |

Les références suivent la liste blanche du contrat : pas de « ? » ajouté ni retiré (une
question sans « ? » reste telle quelle), aucune ponctuation de fin (. ! ? …) ajoutée là où la
source n'en a pas (« Tu viens demain » peut être une question dite à l'intonation : pon01, pon03,
pon04, pon08, pon09, pon10, pon16, pon17 et pon20 n'attendent donc plus de point final), aucun
« ! » ajouté ni échangé avec « . », aucune élision retirée, la typographie de la source gardée
(apostrophes, guillemets, espaces insécables), et une hésitation retirée d'entre deux virgules
emporte la virgule qui la suit, sauf après un marqueur de discours (« Bon, euh, on » → « Bon,
on »), « ne » ajouté seulement devant pas, jamais, rien, plus,
aucun ; a/à, ou/où, sur/sûr seulement ; et/est, ces/ses, peut être/peut-être ne sont jamais
corrigés (seules des phrases justes les contiennent).

## phrases-ordinaires.txt

381 phrases françaises ordinaires inventées, voisines des entrées du vocabulaire de base (« mal
caché », « ma botte », « son net », « qui vit est », « Claude a codé », « Google arrive »…) et des
paires de la table de base (« Claude code sans relâche », « Cette IA acte la décision », « soit voix
soit texte ») : test de propriété `tests/propriete_vocabulaire.rs` (la passe les rend telles quelles,
le gardien refuse tout candidat qui en remplace ou recase des mots par une forme du vocabulaire de
base). Sans hésitation ni mot répété, sauf les 30 dernières, où le mot est un nom ou la répétition
porte le sens (« un léger hum », « M. Bah », « La La Land », « la la la », « La zone Est est
fermée ») : elles doivent rester.

## dico-table-base.txt

Les mots du côté gauche des paires de `assets/remplacements-base.tsv` que le vérificateur
d'orthographe de Windows (fr-FR) connaît, vérifiés comme le fait le correcteur (relevé par le test
ignoré `table_de_base_hors_dictionnaire` de l'appli) : le test `paires_de_base_hors_vrais_mots`
vérifie sans Windows que chaque paire donnée au correcteur a un mot de gauche hors de cette liste.

## dico-pieges.txt

Les mots de `pieges.tsv` que le vérificateur d'orthographe de Windows (fr-FR) connaît, tels qu'écrits :
dictionnaire du banc (`--dictionnaire`), pour mesurer comme dans l'appli.

## vocab-pieges.txt et remplacements-pieges.tsv

Le vocabulaire (un mot ou une expression par ligne) et les remplacements (`mal<TAB>bon`)
à fournir au correcteur pour ce jeu. « Radéon », « rust » et « whisper » n'ont volontairement pas
de remplacement : « Radéon » → « Radeon » (accent seul) est permis, « rust » et « whisper » restent
(un mot seul ne gagne pas la majuscule du vocabulaire sans paire). Confluence, Fascene, Maurice,
Mayotte, Vite, Composer, Signal, Malt et Passion Web viennent du vocabulaire de base livré : jus35
à jus44 et jus55 vérifient que de vrais mots français (« conférence », « matrice », « vite »,
« signal », « une passion web »…) ne sont ni rapprochés ni mis en majuscule. jus51 à jus54 : « son
son », « ton ton » (noms) et « ben » prénom restent.

hes22, hes23 et jus33 à jus50 ont été ajoutés après la mesure 2 (relecture du 21/12/2026) : les
170 premiers cas restent comparables aux mesures précédentes (`--limite 170`).
