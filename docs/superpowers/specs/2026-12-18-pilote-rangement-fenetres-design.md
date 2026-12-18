# Mode pilote : rangement des fenêtres et onglets à la voix

Date : 18/12/2026. Décisions prises avec Florent, sauf « (choix) » qui sont des choix du constructeur.

## Intention

Florent ouvre beaucoup d'applications et d'onglets en même temps. À la voix, il veut :
- voir correctement tout ce qui est lancé ;
- réorganiser l'écran pour que ce soit lisible ;
- accéder vite à une fenêtre ou à un onglet.

Matériel : un seul écran de 2560×1440, zone de travail 2560×1392 sans la barre des tâches.
Le code doit fonctionner avec plusieurs écrans : utiliser l'écran de la fenêtre active.

## Fonctions

1. **Mosaïque automatique**
   - Phrases : « range l'écran », « organise les fenêtres », « mosaïque » (choix).
   - Disposition « principale + pile » : la fenêtre active occupe environ 60 % de la largeur à
     gauche, toute la hauteur. Les 3 fenêtres les plus récentes (ordre Z) se partagent la droite
     en hauteur.
   - Les autres fenêtres « utiles » sont réduites.
   - Avec 1 seule fenêtre : agrandie. Avec 2 : 60/40.
2. **Disposition nommée**
   - Phrases : « mets X et Y côte à côte », « X, Y et Z en colonnes », « mets X à gauche et Y à
     droite » (choix).
   - Seules les fenêtres nommées sont placées : colonnes égales, ou gauche/droite. Les autres
     fenêtres utiles sont réduites.
   - X désigne une fenêtre par son programme, son titre, ou un onglet de navigateur.
     Correspondance floue sans accents, avec appui sur la base de connaissance du PC
     (`src/pilot/kb`, ou le module équivalent livré juste avant) pour les noms d'applis et les
     sites.
   - X introuvable : bulle « X introuvable » ; on ne place rien de faux.
3. **Onglets**
   - « Va sur l'onglet X » : trouve l'onglet dans toutes les fenêtres Chrome et Edge et l'affiche.
     UI Automation de préférence (éléments TabItem, SelectionItemPattern) ; sinon la recherche
     d'onglets de Chrome (Ctrl+Maj+A, nom, Entrée).
   - Disposition nommée avec un onglet : l'onglet est d'abord **détaché dans sa propre fenêtre**
     par « Déplacer l'onglet vers une nouvelle fenêtre » de Chrome (menu contextuel de l'onglet
     via UIA), puis placé.
   - **Jamais** fermer puis rouvrir l'onglet : l'état de la page (formulaire, connexion, vidéo)
     doit être conservé.
4. **Annuler**
   - « Annule le rangement » / « remets comme avant » : restaure position, taille et état
     (agrandi, réduit, normal) de chaque fenêtre touchée par le dernier rangement.
   - L'état est mémorisé avant chaque rangement, sur un seul niveau.

## Fenêtres « utiles » (choix)

Une fenêtre est retenue si elle est :
- visible et non cloakée (DWMWA_CLOAKED : bureaux virtuels, applis UWP suspendues) ;
- de premier niveau, sans propriétaire ;
- sans WS_EX_TOOLWINDOW, avec un titre non vide ;
- d'une taille au moins égale à 200×150.

Sont exclues : la barre des tâches, le bureau (Progman/WorkerW), la bulle et les fenêtres de
Sooavoice, le menu Démarrer et la recherche, les fenêtres déjà réduites (sauf pour une
disposition nommée, qui les restaure).

## Contraintes

- **Fenêtres administrateur**
  - Une fenêtre élevée (UIPI) peut refuser SetWindowPos : on l'ignore, sans erreur bloquante, et
    on le signale dans la bulle.
- **Placement**
  - Placement exact : compenser les bordures invisibles de Windows 10/11
    (DWMWA_EXTENDED_FRAME_BOUNDS contre GetWindowRect), sinon des marges apparaissent.
  - Une fenêtre agrandie est d'abord restaurée (ShowWindow SW_RESTORE), puis placée.
  - SetWindowPos avec SWP_NOZORDER|SWP_NOACTIVATE, sauf pour la fenêtre principale, qui est
    activée à la fin.
  - DPI : le processus Sooavoice doit être « per-monitor DPI aware » ; le vérifier et travailler
    en pixels physiques.
- **Robustesse**
  - Aucune frappe envoyée à une fenêtre non voulue.
  - Aucun panic dans le fil du pilote.
  - Tout doit rester rapide : moins de 300 ms pour une mosaïque, sans modèle.
- **Intégration**
  - Ce sont des ordres rapides (`src/pilot/quick.rs` / `mod.rs`), sans Freefall, reconnus sur la
    phrase entière comme les autres.
  - Dans le flux de décision : après les mots-clés de délégation, avant Freefall.
  - `pilote-essai --sans-action` affiche le plan calculé : fenêtre → rectangle.
- **Tests**
  - Fonctions pures : calcul des rectangles (1 à 8 fenêtres, plusieurs tailles d'écran), filtre
    des fenêtres utiles (sur des descriptions fictives), analyse des phrases, correspondance des
    noms.
  - Les tests qui touchent les vraies fenêtres sont `#[ignore]`.
- **Documentation** : `docs/UTILISATION.md` § 7 bis.

## Non-objectifs

- Pas de gestionnaire de fenêtres permanent (pas de tuilage automatique à chaque ouverture).
- Pas de bureaux virtuels.
- Pas de Firefox pour les onglets.
