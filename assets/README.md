# Vocabulaire, remplacements et textes de test

Ce dossier contient la partie **générique** (publiable) du vocabulaire de Sooavoice. Tout ce qui
nomme un client, un collaborateur ou un contact vit **hors du dépôt**, dans `%APPDATA%\Sooavoice\`
(et `%LOCALAPPDATA%\Sooavoice\` pour les textes de test personnels et l'historique).
Les textes de test génériques ne reprennent aucun fait réel (montants, incidents, accès) : ils
sont inventés.

## Fichiers

| Fichier | Rôle | Où |
|---|---|---|
| `assets/vocabulaire-base.txt` | Liste complète générique : Sooatek et ses produits, technologies, outils, IA, réglementation, sigles, lieux de Madagascar (221 termes) | dépôt |
| `assets/vocabulaire-prompt.txt` | Version courte priorisée de la liste générique, pour le prompt Whisper (32 termes, ~117 jetons) | dépôt |
| `assets/remplacements-base.tsv` | Remplacements génériques sûrs (82 entrées), modèle de la table personnelle | dépôt |
| `assets/banc/textes.txt` | Textes de test sans nom de client (55 lignes, ~1 380 mots) | dépôt |
| `vocabulaire.txt` | Liste personnelle : équipe, clients, partenaires, contacts (95 termes) | `%APPDATA%\Sooavoice\` |
| `vocabulaire-prompt.txt` | Version courte personnelle pour le prompt (24 termes, ~93 jetons) | `%APPDATA%\Sooavoice\` |
| `remplacements.tsv` | Table de remplacements utilisée (générique + personnelle, 131 entrées) | `%APPDATA%\Sooavoice\` |
| `banc-perso.txt` | Textes de test avec les vrais noms (55 lignes, ~1 430 mots) | `%LOCALAPPDATA%\Sooavoice\` |

Format commun des `.txt` : un terme (ou une phrase de test) par ligne, encodage UTF-8 ;
les lignes vides et celles qui commencent par `#` sont ignorées. **L'ordre compte** : du plus
prioritaire au moins prioritaire.

## Stratégie : prompt court + remplacements pour le reste

Whisper ne tient compte que d'environ **220 jetons** de contexte (`initial_prompt`, la moitié de
la fenêtre de 448 jetons du décodeur). Au-delà, le début du prompt est tronqué. Injecter les
300 termes ne marche donc pas : la plupart seraient perdus et un prompt trop long dégrade la
transcription (hallucinations, répétitions).

1. **Prompt court** : l'application construit le prompt avec la version courte personnelle
   puis la version courte générique, termes séparés par `, ` et terminé par un point, par exemple :
   `<prénoms et clients>, …, Sooatek, PHP2Shell, Symfony, …, Antananarivo, Ariary.`
   Mesuré avec le tokenizer Whisper (celui de `openai/whisper-medium`, même découpage BPE que
   large-v3-turbo) : 93 + 117 = **211 jetons**. Si l'utilisateur allonge les listes, couper
   par la fin de chaque fichier pour rester sous ~200 jetons (garder une marge).
   Le prompt sert aussi de modèle de style : une liste propre avec majuscules et ponctuation
   pousse Whisper à écrire `Next.js` ou `NIS2` sous cette forme.
2. **Les listes complètes** (`vocabulaire-base.txt` + `vocabulaire.txt`) ne sont pas envoyées
   telles quelles. Elles servent de référence pour l'utilisateur, pour enrichir le prompt court
   (choisir ce qui y monte), et pour le raccourci « ajouter la sélection » qui y ajoute les mots.
   Piste v2 : choisir dynamiquement les termes du prompt selon l'application active ou les
   dernières phrases.
3. **Remplacements** après transcription, pour les déformations récurrentes (`soatek` → `Sooatek`).
   C'est le filet de sécurité pour tout ce qui n'est pas dans le prompt.

## Règles de la table de remplacements

Format : `mal transcrit<TAB>bonne forme`, une entrée par ligne, `#` pour les commentaires.

- correspondance sur **mots entiers** (lettres, chiffres, apostrophe et tiret sont « dans le mot »,
  sauf après une élision : `l'`, `d'`, `qu'`… : « l'api platform » → « l'API Platform ») ;
- colonne de gauche comparée **sans tenir compte de la casse** ; la bonne forme est écrite telle quelle,
  avec une majuscule initiale si le mot remplacé en avait une et la forme est en minuscules
  (« Bug » en début de phrase → « Bogue ») ;
- un espace à gauche accepte un ou plusieurs blancs ;
- **plus longue correspondance d'abord**, en une seule passe (pas de remplacement en cascade).

On n'y met que des remplacements **sûrs** : jamais un mot français courant à gauche. Ont été
volontairement écartés, faute de pouvoir distinguer le sens : `symphonie` → Symfony (musique),
`super base` → Supabase (« une super base de données »), `Cloud Code` → Claude Code
(produit Google réel), ainsi que les noms de clients homonymes d'expressions courantes.
Ces cas se règlent par le prompt, ou se rajoutent depuis le menu si l'usage montre qu'ils sont sûrs.

À vérifier à l'usage : les variantes phonétiques ont été écrites par anticipation, **aucune n'a
encore été observée** dans une vraie sortie Whisper. Le banc dira lesquelles servent.

## Textes de test (banc WER)

`assets/banc/textes.txt` et `%LOCALAPPDATA%\Sooavoice\banc-perso.txt` : 55 lignes chacun (e-mails
clients, messages Google Chat, notes de projet, tickets, devis), soit environ 10 minutes de
lecture. Les deux suivent la même trame ; la version personnelle contient les noms de clients et
de l'équipe (148 occurrences de termes des listes, 89 termes distincts), la version générique en
contient 86 occurrences (64 termes distincts), sans aucun nom de client ni de personne.

Mode d'emploi : lire chaque ligne d'un trait, faire une pause entre deux lignes ; le banc aligne
la transcription sur la référence ligne par ligne puis calcule le WER global.

Le banc (`sooavoice.exe bench`) calcule trois WER (voir `src/wer.rs`) ; le verdict < 5 % porte sur
le WER « chiffres rapprochés », qui suit la normalisation ci-dessous. Normalisation (des deux côtés) :

- minuscules, apostrophes typographiques `’` ramenées à `'`, puis `'` et `-` remplacés par un espace ;
- ponctuation supprimée sauf à l'intérieur des nombres et des noms techniques (`Next.js`, `8.3`) ;
- espaces supprimés à l'intérieur des nombres (`145 000` → `145000`), `%` → `pour cent`,
  `€` → `euros` ;
- les heures sont écrites en toutes lettres dans les références (`15 heures`) pour éviter
  l'ambiguïté `15h` / `15 h` / `15 heures` ;
- calculer aussi, à part, le taux d'erreur sur les seuls noms propres des listes : c'est lui qui
  mesure l'apport du prompt et des remplacements.
