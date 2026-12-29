# Correcteur automatique local : contrat

Date : 21/12/2026. Branche `correcteur`. Statut : **validé par l'utilisateur le 21/12/2026** (portée et délai : propositions acceptées).
Recherche complète et sources : [2026-12-21-correcteur-recherche.md](2026-12-21-correcteur-recherche.md).

## 1. But

Un mot malgache, dit seul entre deux pauses, corrige le texte que Sooavoice vient de taper :
noms mal transcrits (« cloud code » → « Claude Code », « Soavoice » → « Sooavoice ») et phrase
entière (orthographe, accords, ponctuation, hésitations, mots doublés). **Le sens ne change
jamais.** Tout tourne sur le PC, sans Internet ni Claude.

## 1 bis. Déclenchement : le mode « correction auto » (demandé le 21/12/2026)

- Un **petit carré dans un coin du bouton flottant** montre que le mode est actif. Un clic sur ce
  carré le coupe (le reste du bouton garde son clic actuel) ; une case du menu (clic droit, icône
  de notification) l'allume ou le coupe. Mode éteint, rien n'est dessiné dans le coin et tout le
  bouton garde son clic (après relecture I3 : un clic pour couper le micro ne doit jamais allumer
  un mode non demandé). L'état est gardé dans `config.toml`.
- Mode actif : **après X secondes de silence** qui suivent une phrase tapée, Sooavoice corrige ce
  qu'il a tapé depuis la dernière correction (les phrases pas encore corrigées), pas plus.
- La minuterie repart à chaque nouvelle parole. Si l'utilisateur reparle, tape ou clique pendant
  le calcul, la correction est abandonnée sans rien écrire (le tampon de « Fafao » le détecte déjà).
- Une phrase déjà corrigée n'est jamais recorrigée.
- Le silence est mesuré par le détecteur de voix existant (`src/vad.rs`), qui découpe déjà les
  phrases sur les pauses.
- Réalisé (`src/correction_auto.rs`, branché dans `app::output_loop`) : silence 2 s par défaut,
  `[correcteur] delai_silence_s` (1 à 10) et `correction_auto` ; carré bleu (`accent_text`) cerné
  de blanc dans le coin bas-droit, absent quand le mode est éteint ; zone de clic = coin bas-droit
  (au-delà de 62 % en largeur et 60 % en hauteur), active seulement quand le carré est dessiné
  (`icons::clic_sur_le_carre`). Une parole sans phrase fait repartir l'attente,
  une frappe ou un clic l'arrête jusqu'à la phrase suivante. Rien n'est dit ni gardé dans
  l'historique quand rien n'est corrigé.
- Après relecture (21/12/2026), pour « Amboary » comme pour le mode auto : un ordre du pilote
  (phrase confiée, touche du pilote, fin d'ordre ou de tâche) invalide le tampon ; le tampon garde
  la langue de chaque segment et la correction s'arrête à la première phrase malgache en remontant ;
  champ de mot de passe (`ES_PASSWORD`, UI Automation `IsPassword`), champ dont `IsPassword` ne
  se lit pas (refus annoncé à part, sans marque « corrigé ») et curseur Synergy sur une autre
  machine : refus, vérifiés à la demande puis de nouveau sous `INPUT_LOCK`
  avant d'écrire ; une phrase que le modèle n'a pas jugée (délai, erreur, modèle absent) n'est
  jamais marquée « corrigé » ni annoncée « Corrigé » / « rien à corriger ».
- Gestes des sous-commandes du pilote (`pilote-souris`, `pilote-ui`, `pilote-ordre`) : un préavis
  par le canal (requête `geste`, vers l'application en service quel que soit son programme)
  invalide le tampon jusqu'à la fin dite à la sortie, une fin par préavis accepté. Préavis refusé
  (écriture en cours, canal pas encore ouvert, application d'avant le préavis) : rien ne part.
  Limites : une sous-commande tuée sans dire sa fin laisse le tampon invalide 15 s (`DUREE_MAX_GESTE`) ;
  un ordre long (tâche de Freefall, `--lire` de ChatGPT) renouvelle son préavis toutes les 5 s ;
  pendant un geste en cours, l'application compte un renouvellement sans attendre le verrou des
  saisies (il n'est pas refusé), le premier préavis seul l'attend ; une fin en erreur n'empêche
  pas les suivantes ; les outils du navigateur de Claude ne préviennent pas.

## 2. La garantie du sens (exigence principale)

Le modèle propose, **un gardien écrit en Rust décide**. Le modèle n'est jamais cru sur parole.

1. Le gardien aligne mot à mot le texte d'origine et la proposition, et range chaque écart dans
   un type d'édition. **Tout écart hors de la liste blanche fait refuser la phrase entière**, qui
   reste telle quelle (jamais de correction à moitié).
2. Liste blanche :

| Type | Permis | Refusé |
|---|---|---|
| Casse | majuscule/minuscule | sur un nom propre, hors vocabulaire ; majuscule initiale mise à un mot seul hors tête de phrase (« vite » → « Vite », « signal » → « Signal »), sauf sigle ou casse marquée du vocabulaire (« GitHub », « PHP », « Windows 11 ») |
| Ponctuation | , ; : . … ! | ajouter ou retirer un « ? » |
| Accents | même mot sans accents | a/à, ou/où, sur/sûr : liste fermée seulement |
| Finale | accords (é/er/ez/ait…, s/x/e/nt) sur le même radical | changement de temps qui s'entend |
| Élision, trait d'union | « l'ami », « est-ce » | « peut être » ↔ « peut-être » |
| Hésitation | retirer euh, heu, hum, ben, bah | retirer bon, bien, alors ; « Ben » prénom (« Ben arrive », « j'ai appelé ben ») ; hum, hm, ben, bah, beh qui sont des noms : après un titre (« M. Bah »), un déterminant (« un hum ») ou une préposition (« chez Ben »), avec une majuscule hors tête de phrase, « Bah » en tête devant un verbe (« Bah arrive ») ; plus généralement ces cinq-là hors tête de proposition (« un léger hum », « chaque hum », « il a dit bah ») ; une hésitation seule dans sa phrase (« Bah. », « Hum ! ») ; rien ajouter |
| Doublon | retirer un mot-outil court répété à côté et suivi d'un mot (« le le serveur »), ou une suite répétée qui en contient un (« je vais je vais ») | tout autre mot répété (« son son. », « très très fort », « kif kif », « mora mora »), « nous nous », « vous vous », « est est », « elle elle », « elles elles », « lui lui » (« La zone Est est fermée », « Pour elle elle a tout fait ») ; trois copies et plus (« la la la ») ; une copie à majuscule hors tête de phrase (« La La Land ») |
| Vocabulaire | vers une paire de `remplacements.tsv` (exacte ; une paire de base seulement si un mot de gauche est inconnu du dictionnaire et si elle ne change pas que la casse) ; sinon seulement les mêmes lettres (§ 2.5) : un mot seul inconnu du dictionnaire, sans forme de nom propre possible, vers une forme de base (« rgpd » → « RGPD », « github » → « GitHub ») ; vers une forme **de l'utilisateur**, un mot seul, ou plusieurs mots collés aux mêmes lettres accents compris dont l'un est inconnu du dictionnaire et aucun un prénom écrit en minuscules | tout à-peu-près, depuis un mot ou plusieurs, vers toute forme (« cloud code » → « Claude Code », « Soa cette » → « Sooacette », « malo gâche » → « malgache ») ; plusieurs mots vers une forme de base, dictionnaire ou non (« son net » → « Sonnet », « sup à base » → « Supabase », « hugging face » → « Hugging Face ») ; un mot qui peut être un nom propre vers une forme de base (« cuda » → « CUDA ») ; depuis un mot déjà du vocabulaire ; de vrais mots français vers une forme de l'utilisateur (« mal caché » → « Malgache », « ma botte » → « Mayotte »), en tête de phrase comme ailleurs |
| Négation | ajouter « ne/n' » devant pas, jamais, rien, plus, aucun | retirer une négation |

3. Invariants vérifiés en second filet, indépendamment de l'alignement : mêmes nombres (chiffres
   et lettres), mêmes négations, mêmes noms propres hors vocabulaire, mêmes dates, heures,
   unités et montants, mêmes pronoms sujets et connecteurs (mais, donc, ou, si…). Plafond :
   au plus max(2, un quart des mots) éditions et 20 % de lettres changées.
4. Des paires piégées en tests unitaires doivent toutes être refusées (« ne viens pas » →
   « viens », « 12 mars » → « 13 mars », « Paul » → « Pierre », « viens ? » → « viens. »…).
5. **Vrais mots et vocabulaire de base** (contre-relecture du 21/12/2026). Chaque forme du
   vocabulaire garde son origine : de l'utilisateur (`vocabulaire.txt`, `vocabulaire-prompt.txt`,
   paires de `remplacements.tsv` qu'il a ajoutées) ou de base (listes livrées, paires de la table
   de base). Le rapprochement approximatif, le collage et la remise en casse vers une forme de
   base ne partent jamais d'une suite de mots qui sont tous de vrais mots français. Le dictionnaire
   est celui de Windows (ISpellChecker, fr-FR), branché par l'appli derrière le trait
   `Dictionnaire` du crate ; les mots courants, les élisions et les nombres comptent d'office comme
   français, et un mot que le dictionnaire ne sait pas juger aussi. La règle porte sur les mots
   dictés, jamais sur la forme visée (le dictionnaire connaît « Claude », « Malgache »). Sans
   dictionnaire, plusieurs mots ne vont jamais vers une forme de base ; un mot seul garde ses
   règles (mêmes lettres accents compris, casse marquée). Les formes de l'utilisateur suivent leurs propres règles (§ 2.6). Les paires de la table de base le sont : une paire de casse seule (« claude code » →
   « Claude Code ») suit les règles de la casse, une paire dont un mot de gauche est connu du
   dictionnaire n'est pas appliquée ; sans dictionnaire, la table livrée est tenue à cette règle
   par ses tests, et les paires de vrais mots (`assets/remplacements-base-vrais-mots.tsv` : « soit
   voix », « IA acte »…) ne sont jamais données au correcteur, même copiées dans
   `remplacements.tsv` (la dictée, elle, les applique). Pour le dictionnaire, un mot tout en
   capitales est vérifié en minuscules, une lettre seule hors des mots courants et un sigle à
   chiffres (« W2V ») sont inconnus. Test de propriété : 381 phrases ordinaires inventées
   (`crates/sooavoice-correcteur/testdata/phrases-ordinaires.txt`) croisées avec tout
   `assets/vocabulaire-base.txt` et la table de base : la passe les rend intactes, et le gardien
   refuse chaque candidat qui remplace ou recase une fenêtre de 1 à 3 de leurs mots par une forme
   de base proche, sans dictionnaire et avec un dictionnaire qui connaît tous leurs mots. Deux
   autres tests de classe : une hésitation qui peut être un nom et une répétition qui porte le
   sens ne sont jamais retirées.

6. **Voie prudente** (troisième relecture du 21/12/2026). Un mot inconnu du dictionnaire n'est
   jamais une preuve de faute : c'est le plus souvent un nom. Windows ne connaît pas les noms
   malgaches (« Soa », « Hery », « Rakoto »), ni la plupart des prénoms écrits en minuscules
   (« claudia », « malo »), que la dictée produit en mettant en minuscule le premier mot d'un
   morceau qui continue une phrase. D'où, dans la passe et au gardien, pour le texte du modèle
   aussi : (a) vers une forme de base, plus aucun rapprochement approximatif ni collage de
   plusieurs mots, dictionnaire ou non ; restent les paires exactes de la table (hors vrais mots)
   et un mot seul aux mêmes lettres, accents compris, inconnu du dictionnaire, qui n'a pas la
   forme d'un nom propre possible ou dont la forme est à casse mêlée. **Forme d'un nom propre
   possible** (dans le doute, oui) : lettres seules avec au moins une voyelle, tout en minuscules
   ou la seule initiale en capitale, en tête de phrase comme ailleurs ; ne l'ont pas un mot à
   chiffre ou à signe, un sigle sans voyelle (« rgpd »), un mot à plusieurs capitales
   (« GITHUB »). **Casse mêlée** : une capitale après la première lettre d'un mot qui a aussi des
   minuscules (« GitHub », « JavaScript ») ; aucun nom de personne ou de lieu de la base ne s'écrit
   ainsi, alors qu'un sigle tout en capitales (« CUDA », « YOLO ») est trop proche de prénoms
   (« Ada », « Eva »). (b) Vers une forme de l'utilisateur : collage de plusieurs mots seulement
   aux mêmes lettres, accents compris, avec un dictionnaire, si l'un d'eux est inconnu et
   qu'aucun n'est un prénom connu du dictionnaire avec sa seule majuscule (« claude ») ; jamais
   sans dictionnaire ; aucun à-peu-près (le mot seul mal transcrit a sa voie sûre : la paire
   exacte). (c) « à » et les lettres seules françaises (à, a, y, ô, ù, ç) comptent comme françaises.
   (d) Le test de propriété est rejoué avec 24 prénoms et noms (français et malgaches), en tête de
   phrase, au milieu, en minuscules et en suite de morceau, devant des suites dont le collage
   approche une forme, avec un dictionnaire factice fidèle à Windows et un vocabulaire de
   l'utilisateur fait de mots français (« Sonnet », « Malgache », « Mayotte »…) ; un test ignoré
   par défaut le rejoue contre le dictionnaire réel du poste (`src/win/orthographe.rs`). Le
   vérificateur d'orthographe est borné (300 ms par mot ; 300 ms de réponses lentes sur 2 s) :
   au-delà, il est mis de côté 60 s et le correcteur travaille en mode coupé, comme sans
   dictionnaire. **Perdu, assumé** : les noms de produits dictés en plusieurs mots (« hugging
   face », « claude code », « google drive ») et les à-peu-près (« cloud code ») ne se corrigent
   plus sans paire exacte dans `remplacements.tsv` ; un nom ajouté au vocabulaire personnel ne
   se rapproche plus « toujours ».

7. **Quatrième relecture** (même classe, même voie). Au gardien, une remise dans la casse d'une
   forme du vocabulaire (« CUDA », « SEO », « Signal »), autre que la seule majuscule de tête d'un
   mot en minuscules, suit les règles de la passe, en tête de phrase et sur un mot déjà capitalisé
   aussi (« Cuda est une tante. » → « CUDA », « Mme Seo » → « Mme SEO » : refusés). Un mot tout en
   capitales ne prend pas la casse d'une forme qui n'est pas à casse mêlée (« ATTENTION AU SIGNAL »
   → « ATTENTION AU Signal » : refusé). En mode coupé (sans dictionnaire ou vérificateur en pause),
   un mot seul vers une forme de l'utilisateur suit les règles d'un mot seul vers la base : mêmes
   lettres accents compris, pas de forme de nom propre possible sauf casse mêlée (« Marché » →
   « Marche », « nvidia » → « NVIDIA » : refusés). Une réponse manquante du dictionnaire sur la forme
   capitalisée compte comme un prénom connu (côté sûr). Une hésitation qui suit une conjonction de
   coordination en fin de proposition reste. **Limite écrite** : deux prénoms dictés sans virgule
   dont le collage est un nom de l'utilisateur (« lova soa » → « Lovasoa ») sont collés si l'un est
   inconnu du dictionnaire ; c'est la règle (b), et le cas est ambigu sans virgule.

Conséquence assumée : le correcteur laissera passer des fautes plutôt que de risquer le sens.

## 3. La chaîne

1. **Passe sans modèle** (toujours, même sans modèle installé) : `remplacements.tsv`,
   rapprochement approximatif vers les mots du vocabulaire (depuis plusieurs mots seulement),
   hésitations et doublons de mots-outils.
2. **Modèle local**, phrase par phrase, température 0, raisonnement coupé, sortie bornée, délai
   maximal. S'il dépasse, la phrase reste inchangée.
3. **Gardien** (§2).
4. **Écriture** : Sooavoice efface seulement la fin qui change et retape, avec la même règle que
   « Fafao » : il ne touche qu'au texte qu'il a tapé lui-même, dans le même champ, sans frappe ni
   clic de l'utilisateur entre-temps. Sinon il ne fait rien et le dit.
5. Le calcul se fait à part, sans bloquer la dictée des phrases suivantes.

Moteur : `llama-server` (llama.cpp officiel) lancé en arrière-plan par Sooavoice, comme les
autres processus qu'il gère. Il ne peut pas être lié dans le même exécutable que Whisper.

## 4. Choix du modèle selon la machine (à confirmer par la mesure)

| Machine | Modèle proposé | Fichier | Délai visé par phrase |
|---|---|---|---|
| Processeur seul | passe sans modèle ; option Qwen3.5-2B | 1,3 Go | 1,2-2 s |
| Circuit intégré AMD/Intel (Vulkan) | Qwen3.5-2B ou Ministral-3-3B | 1,3 / 2,2 Go | ~1 s / ~1,5 s |
| NVIDIA ≤ 8 Go | Qwen3.5-4B | 2,7 Go | ~0,5 s |
| NVIDIA ≥ 12 Go | Ministral-3-8B ou Qwen3.5-9B | 5,2 / 5,7 Go | ~0,8 s |

Tous sous licence Apache-2.0 (vérifiée sur les fiches Hugging Face), donc redistribuables.
Écartés : Gemma 3 et Llama 3.2 (licences et accès contrôlé), LFM (plafond de chiffre
d'affaires), modèles de correction dédiés (pas de licence claire ou trop de corrections abusives).
Délais estimés d'après des mesures publiées, **pas encore mesurés ici**.

## 5. Mesure

Un banc intégré (sous-commande, comme le banc de transcription) :
- phrases dictées réelles de l'utilisateur, **restant sur le PC, hors dépôt**, plus ~100 phrases
  piégées (chiffres, dates, négations, noms, questions, phrases déjà justes) qui, elles, peuvent
  entrer dans le dépôt ;
- mesures : taux de sens modifié (automatique par les invariants, et relu à la main), précision
  des corrections, part des phrases justes laissées intactes, part des phrases refusées, délai
  médian et pire cas par machine.
- seuils proposés : **0 sens modifié sur au moins 300 phrases**, précision ≥ 90 %, phrases
  justes intactes ≥ 98 %.

## 6. Points à valider

| Point | Proposition |
|---|---|
| Mode auto : valeur de X | **validé : 2 s par défaut**, réglable de 1 à 10 s |
| Mode auto : garder aussi un mot vocal ? | **validé : oui**, le mot corrige à la demande, mode allumé ou non |
| Mot malgache | **validé : Amboary** (« répare-le », « am-bou-ari »). Première graphie relevée en dictée : « Amboarny », à mettre dans les formes connues ; le reste au mode apprentissage |
| Portée | ce que Sooavoice a tapé dans le champ depuis la dernière frappe ou clic de l'utilisateur, au plus les 3 dernières phrases |
| Remplacement | **validé :** direct, puis une notification montre l'écart avec « Annuler » (qui retape l'original) |
| Délai | médiane ≤ 1,5 s, pire cas ≤ 3 s ; abandon au-delà de 4 s (2 s sur NVIDIA) |
| Installation | **validé :** llama-server dans l'installateur (~30 Mo) ; modèle téléchargé à la demande (case dans l'installateur, hash vérifié) |

## 6 bis. Écarts après la mesure 2 (point final : validé le 21/12/2026)

- **Point final** : quand la phrase n'a pas de ponctuation de fin et que le modèle en ajoute une, le
  gardien retire ce point et juge le reste, au lieu de refuser toute la phrase. Le point n'est
  jamais ajouté (une phrase sans point peut être une question dite à l'intonation). Cela s'écarte
  de « jamais de correction à moitié », mais c'est la cause de 366 refus sur 659 dans la dictée
  réelle.
- **« Bah », « ben »** : d'abord sortis des hésitations par prudence, ils y sont remis par décision
  de l'utilisateur (21/12/2026). « Ben » prénom reste protégé : il ne part que devant un pronom
  sujet (sauf « nous », « vous », aussi compléments : « Ben vous appelle »), « oui », « non »,
  « si », « voilà », « alors », « bon » ; avec une majuscule, en tête de phrase seulement (« Ben je
  crois ») ; en minuscules, en tête de proposition seulement (« ben oui », « et ben je »). « son »
  et « ton », aussi des noms, ne sont pas des bégaiements (« son son de guitare »).
- **Relecture du 21/12/2026** : sans dictionnaire français, un mot seul n'est plus jamais rapproché
  à peu près d'une forme du vocabulaire (« conférence » devenait « Confluence », « matrice »
  « Maurice ») ; la casse du vocabulaire n'est plus imposée à un mot seul qui ne gagnerait qu'une
  majuscule initiale (« vite », « signal », « composer », « Claude code ») ; un mot répété n'est
  retiré que s'il est un mot-outil court suivi d'un mot. Un mot seul mal transcrit se corrige par
  une paire de `remplacements.tsv` (« rust → Rust », « soavoice → Sooavoice »).

## 7. Hors de cette version

Correction d'une sélection ou d'un texte que Sooavoice n'a pas tapé ; reformulation ; relais du
téléphone ; contrôle par un second modèle de « similarité de sens » (faible sur les négations).

## 8. Ce qui reste à vérifier

Débits réels sur Radeon 880M (seulement 780M publié) ; temps de premier chargement Vulkan ;
coexistence Whisper + correcteur sur un circuit intégré ; sens exact des mots malgaches par un
locuteur ; transcription réelle du mot par Whisper (banc d'apprentissage).
