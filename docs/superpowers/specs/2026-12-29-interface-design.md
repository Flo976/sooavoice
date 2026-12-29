# Sooavoice : nouvelle interface, conception

Maquette validée par Florent le 29/12/2026 : `maquette-interface/` (`app.js`, `style.css`, `page.html`).
Captures : `final-*.png`, même dossier. Sources : `final-src/` (`app.js`, `style.css`, `page.html` ; `assembler.py` assemble, `essai.py` vérifie, `finales.py` et `crit.py` capturent).
Code étudié au commit 99bf0e3. Tous les noms et textes de la maquette sont fictifs.

## 1. But

1. Clic droit : 6 lignes au lieu de 36.
2. Une grande fenêtre classique où chaque réglage a une seule place.
3. La charte claire de sooatek.com dans toutes les fenêtres : ni dégradé nuit, ni capitales techniques.
4. Après une réunion, une liste facultative de noms à corriger, que Sooavoice retient.
5. Le texte de la réunion ne passe plus sur l'en-tête : corrigé par 99bf0e3, à contrôler sur une vraie réunion.

### Choix entre les trois propositions

Notes sur 5, après examen des captures.

| | Facilité | Clarté | Sobriété | Fidélité au site | Faisabilité | Total |
|---|---|---|---|---|---|---|
| A, quatre pages | 4 | 4 | 4 | 4 | 4 | 20 |
| B, réglages classiques | 4 | 5 | 4 | 5 | 5 | **23** |
| C, contenu d'abord | 4 | 3 | 4 | 4 | 3 | 18 |

- **B sert de base** : c'est l'« interface classique » demandée, et chaque option s'y devine.
- **Repris de A** : accueil en deux colonnes avec phrase d'état, choix unique « Transcrire avec », suggestion visible sur les lignes repliées, une seule case « Retenir ces noms » pour toute la liste.
- **Repris de C** : lecture du compte rendu dans la fenêtre, mots douteux soulignés et cliquables, « Finir plus tard » distinct de « Tout ignorer ».
- **Changé** : 7 rubriques au lieu de 8 (Raccourcis rejoint Réglages), Réglages en bas de la navigation.
- **Corrigé par rapport au code** : la touche du pilote marche aussi en écoute permanente ; bouton en tuile carrée ; vraie forme de la commande Linux ; valeurs par défaut (5 mots, 30 jours, touche maintenue).

## 2. Clic droit

| Situation | Lignes |
|---|---|
| Au repos (6) | **Ouvrir Sooavoice** ; Dictée ; Mode pilote ; Démarrer une réunion ; Ajouter un mot… ; Quitter |
| Réunion en cours (7) | Dictée et Mode pilote grisés ; Arrêter la réunion ; Mettre en pause ou Reprendre |
| Carte graphique absente (7) | Réessayer la carte graphique, en tête |
| Transcription impossible (7) | Réessayer la transcription, en tête ; Démarrer une réunion grisé |
| Compte rendu en préparation (6) | « Compte rendu en préparation… » grisé, à la place de Démarrer une réunion |
| Noms pas encore validés (6) | « Nommer les intervenants… » à la même place : `finishing()` refuse une nouvelle réunion, et la ligne rouvre l'écran de nommage |

- Les raccourcis s'affichent à droite.
- Choisir le mode déjà coché coupe le micro : « Micro coupé » n'a plus sa ligne (question 1).
- L'état et l'erreur passent dans l'infobulle de l'icône et sur l'Accueil.
- Clic gauche (icône et bouton flottant), glisser et petit carré : inchangés.
- Quitter pendant une réunion demande confirmation et le dit clairement : le son est effacé et **aucun compte rendu n'est fait** (`confirm_quit_meeting`). Pendant le nommage, le texte est déjà écrit : seuls les noms sont perdus.
- Relancer Sooavoice depuis le menu Démarrer ouvre la grande fenêtre. Pas d'ouverture avec `--autostart`.

## 3. Grande fenêtre : la place de chaque fonction

Taille 1160 x 760, minimum 900 x 600, place retenue. Recherche par Ctrl+F dans tous les réglages.
« Rare » = bloc replié « Réglages rares » en bas de la page.

| Fonction actuelle | Nouvelle place |
|---|---|
| Ligne d'état, erreur du moteur | Accueil (phrase et bandeau), bas de la navigation, infobulle |
| Micro coupé, Dictée, Mode pilote | Accueil (trois choix), clic droit |
| Pilote mains libres | Mode pilote, « Quand écouter » |
| Réponses à voix haute, Voix | Mode pilote, « Réponses » |
| Rappel Ajanony, Eny, Tsia | Mode pilote, « Trois mots à retenir » |
| Démarrer, arrêter, pause | Accueil, Réunions, clic droit, fenêtre de réunion |
| Empreintes vocales | Réunions, « Voix mémorisées » (replié) |
| Ouvrir le dossier des réunions | Réunions, sous la liste |
| Dictée en malgache | Dictée, « Langue de la dictée » |
| Ajouter un mot | Clic droit, Accueil, Vocabulaire > Mots |
| Remplacements | Vocabulaire > Remplacements, et champ facultatif de « Ajouter un mot » |
| Historique | Historique ; les quatre derniers sur l'Accueil |
| Choix du micro | Dictée ; lien « Changer » sur l'Accueil |
| Raccourcis (les 2 actuels) | Réglages, « Raccourcis clavier » (replié) |
| Bouton flottant | Réglages, Apparence |
| Frappe en direct | Dictée, « Écrire pendant que je parle » |
| Démarrer avec Windows | Réglages, Démarrage |
| Utiliser le processeur, Priorité à la qualité | Réglages, rare : « Transcrire avec » (un seul choix à trois valeurs) |
| Réessayer le GPU | Bandeau d'Accueil, Réglages, clic droit, si besoin |
| Mots-clés et cinq commandes vocales | Dictée, tableau « Commandes vocales » |
| Nombre de mots de « Fafao » | Dictée, sous le tableau |
| Correction automatique et délai | Dictée ; interrupteur aussi sur l'Accueil |
| Apprendre les commandes vocales | Dictée, rare |
| Machine Linux | Réglages, rare |
| Dossier des données | Réglages, rare |
| « Soit valide » (ancien) | Retiré de l'interface ; `config.toml` toujours respecté |
| Quitter | Clic droit |

Réglages présents seulement dans `config.toml` et désormais visibles :

| Réglage | Place |
|---|---|
| `meeting.self_name` | Réunions |
| `meeting.output_dir`, `remote_speakers`, `always_on_top` | Réunions, rare |
| `meeting.hotkey_toggle`, `hotkey_pause`, `pilot.hotkey` | Réglages, Raccourcis clavier |
| `pilot.touche`, `pilot.voix_vitesse` | Mode pilote |
| `pilot.confirmations`, `cerveau`, `connaissance` | Mode pilote, rare |
| `history.enabled`, `retention_days` | Historique |
| `ui.float_size` | Réglages, Apparence |
| `injection.allow_terminals`, `continuation_case` | Dictée, rare |
| Dictée à distance (lecture seule) | Réglages, rare |
| **Nouveau** `ui.apparence` = clair, sombre ou windows | Réglages, Apparence |
| **Nouveau** `meeting.verifier_mots` = true | Réunions |

Règles :
- Un réglage prend effet tout de suite et affiche « Enregistré ». Sinon la page dit « Au prochain démarrage ».
- Un réglage indisponible dit pourquoi.
- Une valeur de `config.toml` absente des choix (`confirmations = "jamais"`, 45 jours…) est affichée telle quelle, jamais remplacée en silence.
- « Demander mon accord » ne concerne que Freefall. Avec Claude, Sooavoice demande toujours un « Eny » avant un paiement, une suppression définitive ou un envoi à un destinataire incertain (`pilot/verrou.rs`). La page le dit.
- Quatre états de moteur sont affichés : démarrage, carte graphique, processeur de secours, transcription impossible (`BackendState`), plus « transcrit par… » à distance.
- Les interrupteurs de la maquette montrent un exemple d'état. Les valeurs par défaut du code ne changent pas : frappe en direct et correction automatique restent coupées.

## 4. Fenêtre de réunion, fin de réunion, bulles

**Réunion en direct** (native, ne prend jamais le focus)
- En-tête fixe : titre, chronomètre, Pause, Arrêter, épingle. Le texte est dessiné dans sa seule zone.
- « Revenir au direct » apparaît si l'on remonte dans le texte. « Personnes à distance » est en bas et passe à la ligne à 320 px.

**Fin de réunion**, trois étapes
1. « Qui parlait ? » : titre, nombre de personnes, noms, écoute, accord pour mémoriser la voix. La case d'accord n'est **jamais cochée d'avance**, même pour une voix reconnue, car fermer valide, comme aujourd'hui.
2. « Mots à vérifier (facultatif) » : voir partie 6. Sautée s'il n'y a rien à vérifier ou si l'option est coupée.
3. « Terminé » : lire le compte rendu, ouvrir le dossier.

Taille 760 x 700, réduite à la hauteur de l'écran : le contenu défile, les boutons du bas restent toujours visibles.

**Bouton flottant** : code couleur inchangé. Seul ajout, un point rouge pendant une réunion : aujourd'hui rien n'y distingue une réunion enregistrée d'un micro coupé.

**Bulles** : fond blanc, filet fin, sans mention « SOOAVOICE » ni trait bleu. Un bouton au plus, comme `show_action` le permet.

## 5. Règles visuelles

| Jeton | Clair (défaut, valeurs du site) | Sombre (ardoise, au choix) |
|---|---|---|
| bg | #ffffff | #12151c |
| bg_subtle (navigation) | #f3f5f9 | #181c25 |
| surface | #ffffff | #1e232d |
| line | #e3e8f0 | #2c323e |
| line_strong | #8491aa | #6f7a8f |
| text / text_2 / text_3 | #0a1b3d / #334262 / #5a6680 | #eceff5 / #bac2d0 / #97a1b3 |
| accent_text | #1f56c4 | #7eaaff |
| accent_soft | #eaf1fe | #22304d |
| btn / btn_hover | #2a5fcc / #1f4fb5 | #2a5fcc / #3570e0 |
| ok / ok_bg | #14774f / #e8f6ef | #4fd39b / #14291f |
| warn / warn_bg | #8a4b00 / #fff4e0 | #f5c26b / #2b2212 |
| danger / danger_bg | #b42318 / #fdecea | #ff8a7a / #331c1c |
| focus | #3b82f6 | #7eaaff |
| logo | #3b82f6 | #3b82f6 |
| voix 1 / 2 / 3 | #0f766e / #7c3aed / #a3480b | #2dd4bf / #b79cff / #f5b25a |

- **Police** : Inter 400 et 600, repli Segoe UI. JetBrains Mono 500 pour les heures, le chronomètre, les raccourcis et la commande Linux seulement.
- **Tailles** : titre 22/28, groupe 14/21 à 600, corps 14/21, transcription 15/23, aide 13/19, heures 12/18.
- **Formes** : boutons et champs 36 px, rayon 8 ; cartes rayon 12, filet 1 px, sans ombre ; navigation 208 px ; interrupteur 40 x 22 ; marges 24 à 28.
- **Bleu** : action principale, page active, liens, cases, focus, « Moi », logo. Vert, ambre et rouge : états seulement.
- **Barre de titre** : fond `bg`, texte `text_2`. Aucun dégradé dans une fenêtre.
- **Accessibilité** : textes à 4,5:1 au moins, focus visible de 2 px, tout au clavier, un état n'est jamais dit par la couleur seule.

## 6. Parcours « Mots à vérifier »

### Données

| Signal | Disponible | Rôle |
|---|---|---|
| Majuscule hors début de phrase, ou mot absent du dictionnaire de Windows | oui | candidat |
| Plusieurs écritures proches dans la réunion | à calculer | doute |
| Proche d'un nom du vocabulaire, d'un intervenant ou du titre | à calculer | doute, et proposition |
| Probabilité donnée par Whisper pour chaque mot | non lue aujourd'hui (`src/engine.rs`) | doute, second temps |

Un mot est montré s'il est candidat **et** a au moins un doute. Un mot inconnu répété, sans proposition, est montré comme « nom inconnu ». Sont écartés les nombres, les mots de moins de 3 lettres, ceux déjà au vocabulaire et ceux marqués « C'est juste ». 12 lignes au plus.

Limite à accepter : un nom transformé en mot courant (« rose ») échappe le plus souvent à cette détection. D'où le champ « Un autre nom à retenir ». Le seuil reste à régler sur les réunions d'essai.

### Déroulé

1. Les noms sont validés, le compte rendu est écrit : rien ne peut plus être perdu.
2. Un seul mot est ouvert : phrase, Écouter, champ prérempli. Entrée corrige et passe au suivant.
3. Effet de chaque bouton :

| Bouton | Compte rendu | Appris |
|---|---|---|
| Corriger | mots entiers, casse respectée, toutes les occurrences. **Mot courant : seulement le passage montré** | bon nom au vocabulaire, si « Retenir ces noms » est coché. **Mot courant : rien** |
| C'est juste | inchangé | nom au vocabulaire si la case est cochée (jamais un mot courant) ; plus demandé tant que le nom n'est pas retiré du vocabulaire |
| Ignorer | inchangé | rien |
| Tout ignorer | inchangé pour les mots restants | rien, la liste est vidée |
| Finir plus tard | corrections déjà faites gardées | le reste attend dans Vocabulaire > À vérifier, sans écoute |

4. « Toujours remplacer…, même en dictée » : décoché d'avance, il crée une règle de remplacement.

### Garde-fous

- **Règle permanente refusée** si la forme entendue n'est faite que de mots français connus, a moins de 4 lettres, ou est un nom connu, un intervenant, une commande vocale française ou malgache, un mot du pilote (Ajanony, Eny, Tsia) ou l'une de leurs variantes apprises : `postprocess` remplace avant la reconnaissance des commandes, une telle règle les casserait. Sans réponse du dictionnaire : refus.
- **Vocabulaire aussi protégé** : ajouter « Roze » alors que « rose » est courant pousserait Whisper à écrire « Roze » en dictée, même sans règle. Donc, si la forme entendue ou la bonne forme (en minuscules) est un mot français courant, le nom n'est pas retenu d'office. L'utilisateur peut encore l'ajouter lui-même dans Vocabulaire.
- **Remplacements saisis à la main** (page Remplacements et champ facultatif de « Ajouter un mot ») : même contrôle, mais avertissement et seconde validation au lieu d'un refus. Aujourd'hui `validate_replacement` ne vérifie rien de tel.
- **Casse** : `add_word` réécrit sans prévenir la casse d'un mot existant. Depuis une réunion, ne jamais toucher un mot déjà présent.
- **Retour en arrière** : retirer un mot ou un remplacement dans Vocabulaire annule aussi la décision dans `apprentissage.tsv`.
- **Règle existante** de même forme : demander avant de la remplacer (`add_replacement` l'écrase sans prévenir).
- **Réutiliser `apply_replacements` est exclu** pour corriger un compte rendu : il ignore la casse.
- **Ordre** : corriger après « Ils étaient N », qui reconstruit le texte.
- **Compte rendu retouché à la main** : comparer le `.md` à `to_markdown()` de l'ancien JSON. S'il diffère, ne remplacer que les mots. Écrire sur place, sans `output::write`, qui renomme le dossier.
- **Vocabulaire** : environ 240 caractères personnels tiennent dans le contexte de Whisper avant de pousser dehors la liste livrée. Un nom revu remonte en tête : à écrire, `add_word` ne déplace pas un mot déjà présent. Tous restent dans `vocabulaire.txt`.
- **Son** : gardé jusqu'à la fin de l'étape, 30 minutes au plus, puis effacé. Démarrer une autre réunion, quitter ou fermer l'efface aussi. Passé le délai, la liste reste ouverte et « Écouter » devient « Son effacé ». `purge_temp` couvre déjà l'arrêt brutal.
- **Aucun blocage** : l'étape n'utilise pas `meeting.finished`, qui interdit une nouvelle réunion.
- **Journal** : des nombres, jamais un mot.

### Fichiers

- `mots-a-verifier.json` dans le dossier de la réunion, supprimé une fois la liste traitée.
- `%APPDATA%/Sooavoice/apprentissage.tsv` : forme entendue, bonne forme, nombre de réunions, date, décision. Il sert à dire « déjà corrigé après une autre réunion » et à ne pas redemander.

## 7. Choix technique

- **Grande fenêtre et étape des mots** : WebView2, page embarquée dans l'exécutable (HTML, CSS, JavaScript simple, sans outil de construction).
- **Restent natifs** : menu, bouton flottant, bulles, réunion en direct, écran de nommage. L'étape 1 de la maquette est donc l'écran natif recoloré ; l'étape 2 s'ouvre à la même place dans une fenêtre WebView2.
- **Repli** : sans WebView2, les dialogues actuels s'ouvrent, avec un sous-menu « Réglages ». Aucune fonction perdue.
- **Mesuré sur ce PC** (étude préalable) : ouverture 270 à 380 ms, environ 156 Mo tant que la fenêtre est ouverte, rien après fermeture. Fermer détruit la fenêtre.

```
src/ui/principale/mod.rs      ouvrir, amener devant, fermer, repli natif
src/ui/principale/fenetre.rs  classe SooavoiceMain, taille, DPI, focus
src/ui/principale/webview.rs  création, verrouillage, ressources, panne
src/ui/principale/pont.rs     messages page <-> application, validation
src/ui/principale/etat.rs     App -> état affiché
src/meeting/mots.rs           candidats, correction, règle permise
assets/interface/             index.html, app.css, app.js
```

Contrat :
- La page envoie une valeur voulue (`regler {cle, valeur}`), jamais une bascule. L'application répond par l'état réel.
- Le rappel WebView2 valide et envoie un `AppEvent`. Il ne touche jamais `App`.
- Les actions venues de la page n'appellent pas `restore_foreground_after_menu`, sinon la fenêtre passerait derrière.
- La page n'écrit jamais « mg » : elle affiche « Chargement… » jusqu'à la confirmation.
- **Capture d'un raccourci** : suspendre tous les raccourcis globaux et la touche du pilote pendant la saisie, puis les remettre, y compris si la fenêtre se ferme. Sinon Windows garde la combinaison : la page ne la reçoit pas et l'action part (dictée, réunion).
- **Dictée dans la page** : ajouter `SooavoiceMain` à `OWN_EDITABLE_CLASSES` (`win/foreground.rs`), seulement quand la page signale un champ actif.
- **Clics dans la page** : ils appartiennent au processus `msedgewebview2.exe`. `own_window_at` (`win/userinput.rs`) doit remonter à la fenêtre racine.
- **COM** : initialiser le fil principal en STA avant de créer WebView2 (aucun appel aujourd'hui). Création asynchrone, jamais d'attente dans `App::handle`.
- **Clavier** : ne pas passer cette fenêtre à `IsDialogMessageW` (`ui/msgloop.rs`). Fixer le fond et le thème de la page, sinon elle s'ouvre en noir quand Windows est sombre.
- Verrous : aucune navigation externe, CSP stricte, texte dicté inséré par `textContent`, outils de développement coupés, variables `WEBVIEW2_*` retirées avant création, dossiers de données séparés entre normal et administrateur.
- La maquette construit ses pages par `innerHTML` : **ne pas recopier son JavaScript tel quel**. Sa structure et son CSS sont réutilisables.

## 8. Tâches de construction

Chaque lot est livrable seul. Le menu actuel reste jusqu'au lot 7.

| Lot | Contenu | Fichiers | Vérification |
|---|---|---|---|
| 0. Preuve | Prototype jetable : version de `webview2-com` compatible avec windows 0.62.2, administrateur, focus, connexions réseau | hors dépôt | s'ouvre en normal et en administrateur ; aucune connexion sortante. Échec : grande fenêtre en Win32 |
| 1. Charte native | Clair par défaut, `ui.apparence`, sombre ardoise, en-têtes blancs, barre de titre, bulles, point rouge de réunion | `theme.rs`, `paint.rs`, `dialogs.rs`, `forms.rs`, `meeting_window.rs`, `toast.rs`, `icons.rs`, `types.rs` | tests de contraste étendus ; captures claires et sombres ; changement de thème fenêtres ouvertes |
| 2. Réunion en direct | Retour à la ligne des boutons, « Revenir au direct », heure de début stable, hauteurs gardées en mémoire | `meeting_window.rs` | captures à 320, 480 et 900 px, texte long défilé : rien au-dessus de la ligne d'en-tête |
| 3. Fenêtre et pont | Ouverture, repli, Accueil, Réglages ; seconde instance ouvre la fenêtre | `ui/principale/*`, `assets/interface/*`, `app.rs`, `msgloop.rs`, `win/foreground.rs`, `win/userinput.rs`, `Cargo.toml` | tests de `pont.rs` (inconnu, trop long, mauvais type, double envoi) et `etat.rs` ; capture hors écran de chaque page ; repli sans WebView2 |
| 4. Réglages à chaud | Raccourcis réunion et pilote, touche, historique, taille du bouton, terminaux, vitesse ; capture des touches | `app.rs`, `hotkeys`, `history.rs`, `ui/float.rs`, `ui/principale/*` | un test par réglage ; raccourci déjà pris par Sooavoice pressé pendant la saisie : rien ne se déclenche ; AltGr ; retour à l'ancien si échec (`set_extra` le retire aujourd'hui sans le remettre) |
| 5. Dictée, Vocabulaire, Historique, Mode pilote | Les quatre pages, recherche | `assets/interface/*`, `pont.rs`, `vocab.rs`, `history.rs` | débordement et contraste automatiques à 900, 1160 et 1600 px ; malgache refusé ou en échec |
| 6. Mots à vérifier | `mots.rs`, son différé, écoute courte, corrections, apprentissage, page Réunions | `meeting/mots.rs`, `meeting/output.rs`, `app.rs` (`apply_naming`), `ui/forms.rs` (texte sur l'effacement du son), `ui/dialogs.rs` (contrôle des remplacements), `vocab.rs`, `win/orthographe.rs`, correcteur (`garde.rs`), `docs/UTILISATION.md` (son effacé, § réunions) | noms fictifs : « Kervadeck » permis ; « rose » : un seul passage corrigé, ni règle ni vocabulaire ; « Fafao » et « Eny » refusés à gauche ; corpus de dictées courantes identique avant et après apprentissage ; fichier retouché préservé ; son effacé dans les cinq sorties ; nouvelle réunion possible |
| 7. Menu réduit | 6 lignes, textes des bulles et guide mis à jour | `tray.rs`, `app.rs`, `docs/UTILISATION.md`, `README.md`, `installer/avant.txt` | compte des lignes par situation ; chaque ligne du tableau 3 vérifiée dans la fenêtre |
| 8. Affinage | Probabilités de Whisper, réglage du seuil | `engine.rs`, `final_pass.rs`, `session.rs`, `eval.rs`, `mots.rs` | réunions d'essai avec référence : part des noms faux trouvés, nombre de fausses alertes |

À vérifier à la main avant livraison : lecteur d'écran, Tab et Échap, zoom 125 et 150 %, second écran, mode administrateur.

## 9. Hors périmètre

- Modèles, seuils, listes de variantes, `vad`, délais d'injection : restent dans `config.toml`.
- Réglage de la dictée à distance et du lancement administrateur.
- Modification du texte complet d'un compte rendu, renommage ou suppression d'une ancienne réunion.
- Écoute d'une réunion après effacement du son.
- Correction d'une ancienne dictée depuis l'historique.
- Retrait d'une machine Linux associée (impossible aujourd'hui aussi).
- Synchronisation ou envoi vers un service.

## 10. Décisions de Florent (29/12/2026) : elles priment sur le reste du document

1. **Clic droit : la ligne « Micro coupé » est GARDÉE**, avec sa coche, juste avant « Dictée ». Au repos le menu a donc **7 lignes** (8 dans les situations à une ligne de plus). Recliquer sur le mode déjà coché ne fait rien.
2. **Son des réunions gardé** jusqu'à la fin de la vérification des mots, 30 minutes au plus.
3. **Clair par défaut** même si Windows est en sombre ; sombre ardoise au choix ; « comme Windows » au choix.

Lot 0 fait le 29/12/2026 : `webview2-com 0.39.1` avec `windows 0.62.2`, page en mémoire (`WebResourceRequested`), CSP appliquée, message aller-retour, capture PNG, fermeture sans processus restant, en normal **et** en administrateur ; aucune connexion sortante relevée. Code : `C:/ProgramData/sooavoice-build/preuve/src/main.rs`.

## 11. État des vérifications de la maquette

- Contrôle automatique (`essai.py`) : chaque page, clair et sombre, 900 x 600 et 1160 x 760, sept situations. Aucun texte actif sous 4,5:1, aucun bouton sans nom. Seuls débordements signalés : les points de couleur qui dépassent exprès du bouton flottant.
- 29 contrôles d'interaction et de mise en page réussis.
- Relecture indépendante : chaque écran regardé à 1100 x 720 et 900 x 600, clair et sombre (`crit.py`).
- **Non vérifié** : lecteur d'écran, zoom de Windows, rendu réel dans WebView2 et en natif. Le son, les dossiers et l'association Linux sont simulés. Le contrôle des mots courants y est une courte liste, pas le dictionnaire.
