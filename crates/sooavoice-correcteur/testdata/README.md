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
à fournir au correcteur pour ce jeu. « Radéon » et « rust » n'ont volontairement pas de
remplacement : ils testent le rapprochement approximatif vers le vocabulaire.
