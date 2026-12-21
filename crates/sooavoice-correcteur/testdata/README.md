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
