# Aperçu en direct de la dictée — conception

Validée par Florent le 28 décembre 2026.

> **Remplacée le jour même.** Après installation, Florent a demandé que le texte s'écrive dans la
> fenêtre concernée, pas dans une bulle : l'approche 2 est retenue et la bulle supprimée. Restent
> valables ici : le rythme, la suspension, l'interruption et le hors périmètre. Le risque de
> l'approche 2 est tenu ainsi (`src/en_direct.rs`) : dernier mot retenu ; rien n'est effacé que
> Sooavoice n'ait tapé, dans le même champ, sans saisie de l'utilisateur depuis ; champ relu avant
> d'effacer quand il est lisible (pas dans un terminal) ; au moindre doute, la suite est ajoutée sans
> correction ; début à partir de quatre mots reconnus, pour les commandes vocales ; presse-papiers
> jamais touché par un texte provisoire.

**But.** Voir ses mots s'afficher pendant qu'on parle, sans attendre la pause. Le texte tapé au
curseur ne change pas : même transcription finale, même frappe.

## Approches

1. **Bulle provisoire, frappe finale inchangée (retenue).** La phrase en cours est retranscrite
   toutes les 600 ms et montrée près du bouton flottant. Coût : la carte travaille pendant la parole.
2. **Frappe directe des mots au curseur.** Écartée : Whisper change souvent son dernier mot, il
   faudrait effacer et retaper dans l'application de l'utilisateur, au risque d'abîmer son texte.
3. **Autre modèle, à flux continu.** Écartée : second modèle en mémoire vidéo, et un aperçu qui ne
   ressemblerait pas au texte final.

## Mesures de la maquette (jetable, hors dépôt)

RTX 5070 Ti, voix de synthèse au rythme réel, 8 phrases : premiers mots à ~0,7 s ; passe de 77 ms
(médiane, phrases courtes), 189 ms au pire à 18 s ; 1 à 2 % de mots changés d'une passe à l'autre,
presque toujours le dernier ; GPU 15-17 % contre 9 % ; une passe en cours a retardé une phrase
finale de ~0,1 s. Ni la vraie voix de Florent, ni Radeon / Arc n'ont été mesurés.

## Comportement

- Réglage `[ui] apercu_direct` (**false** par défaut), case « Aperçu en direct » du menu, effet immédiat.
- Bulle : deux lignes au plus, fin de la phrase toujours visible, « … » si le début est masqué,
  dernier mot en gris. Jamais le focus, clics transparents, au-dessus du bouton flottant.
- Elle disparaît quand la phrase est tapée, jetée ou en erreur, au verrouillage, quand le réglage
  est éteint, et d'elle-même après 3 s sans nouvelle passe.
- La phrase finale passe toujours avant : une passe en cours est interrompue à la fin de la phrase.
- Aucune passe ne commence pendant un silence.
- Carte lente ou occupée : après une passe de plus de 300 ms, l'aperçu est suspendu 10 s, puis deux fois
  plus longtemps à chaque nouvel essai trop lent (320 s au plus). (Ajouts après essai avec une carte occupée à 100 % par un
  autre programme : des phrases finales étaient retardées jusqu'à 0,8 s.)
- Une passe en échec est ignorée ; elle ne fait jamais basculer la dictée sur le processeur et ne
  compte pas dans la surveillance « GPU trop lent ».

## Confidentialité

Bulle exclue des captures et partages d'écran ; si Windows refuse l'exclusion, elle n'est pas
affichée. Texte provisoire ni journalisé, ni mis dans l'historique.

## Hors périmètre

Pas d'aperçu : sur processeur, en malgache, quand un autre PC transcrit (dictée distante réglée), en
mode pilote, en réunion.
