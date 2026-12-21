# Mode pilote : une vraie souris pour Claude

Date : 21/12/2026. Branche `souris-voix`, partie de `origin/main` 7246f58 (version 0.1.4, mode
pilote complet). Ce contrat remplace la version du matin, qui décrivait une souris dirigée par la
voix sans Claude (copie de l'ancienne version, hors du dépôt :
`AppData\Local\Temp\claude\s\546973316613\scratchpad\pilote-souris-voix-design.ancien.md`).
Révisé le même jour après quatre relectures (verrou, coordonnées, faisabilité, usage par Claude),
puis mis à jour avec les décisions de Florent du 21/12/2026 (section de fin).

**Décision de Florent (21/12/2026) : « Claude d'abord ».** Quand Claude pilote le PC (cerveau du
mode pilote, consigne `src/pilot/consigne_claude.md`), il doit pouvoir se servir vraiment de la
souris : clic, double clic, clic droit, défilement, sur un élément nommé ou sur un point vu sur une
capture, sous le même verrou qu'aujourd'hui. Cet outil remplace Freefall pour les éléments sans
nom. Les ordres vocaux directs (« clique sur X », numéros, grille) viennent ensuite sur le même
moteur : ils forment la **phase 2**, résumée à la fin.

Décidé par Florent : une v1 petite, rapide et sûre ; le défilement vocal actuel (« défile »,
« descends ») ne change pas. Ses autres décisions sont dans « Décisions de l'utilisateur
(21/12/2026) », à la fin. Les choix du constructeur sont marqués « (choix) ».

## Intention

Aujourd'hui, Claude agit dans une fenêtre avec `pilote-ui` : il lit les éléments, les actionne
par leur motif d'accessibilité (sans souris), écrit dans un champ, et ne fait un vrai clic que pour
placer le curseur dans un champ (`pointer`). Quand un élément n'a pas de nom, n'a pas de motif
d'action, ou ne réagit qu'à la souris (double clic, clic droit, menu au survol, défilement d'une
zone, liste déroulante d'une page web), il ne lui reste que Freefall : lent (plusieurs secondes par
étape), peu fiable, et le verrou ne voit pas ce qu'il clique.

La v1 donne à Claude un outil `pilote-souris` :
- il désigne la cible par son **nom** (comme `pilote-ui cliquer`), par un **numéro de capture**
  (dessiné sur une capture `pilote-ecran --reperes`), ou par un **point** de cette capture ;
- l'outil **lit l'élément réellement sous le point** juste avant le geste, et le juge par le même
  verrou des gestes que `pilote-ui cliquer` : envoi, paiement, suppression définitive demandent
  un oui à voix haute ; un élément sans nom dans une fenêtre ou un dialogue sensible demande
  aussi un oui, par une question que Sooavoice construit lui-même (le programme et le texte
  voisin qu'il lit, jamais une description venue de Claude) ; sans oui, code 3 et Claude n'essaie
  aucun autre moyen ;
- il fait le geste par `SendInput` (vrai geste de souris), puis **dit ce qui a changé**
  (« constaté » ou « effet non constaté ») et si le geste est parti, avec les codes de sortie de
  `pilote-ui`.

Ce que Florent remarquera : quand Claude clique à la souris, la fenêtre visée passe au premier plan
(même s'il travaillait dans une autre) et le curseur bouge un instant puis revient. C'est
inévitable pour un vrai clic ; Claude préfère donc le clic sans souris, qui ne déplace rien.

## Ce que fait la version 1

En bref, pour Florent :

| Claude veut… | Il fait | Ce que vous voyez |
|---|---|---|
| actionner un bouton qui a un nom | `pilote-ui cliquer`, comme aujourd'hui (sans souris) | rien ne bouge, la fenêtre peut rester derrière |
| agir dans une page Chrome où son extension est présente | les outils claude-in-chrome, comme aujourd'hui | rien de nouveau |
| cliquer sur un élément qui ne réagit qu'à la souris | `pilote-souris clic` sur son nom | la fenêtre passe devant, le curseur va et revient |
| cliquer sur une icône sans nom | capture numérotée, puis `pilote-souris clic --numero 12` | idem |
| cliquer sur un dessin, une image, un canevas immobile | capture, puis `--point` | idem |
| ouvrir un menu par clic droit et y choisir une entrée | `pilote-souris droit`, puis `clic` sur l'entrée par son nom | idem |
| choisir dans une liste déroulante | `cliquer` (ou `pilote-souris clic`) pour l'ouvrir, puis l'option par son nom | idem |
| double-cliquer, survoler | `pilote-souris double`, `survol` | idem |
| faire défiler une zone | `pilote-souris defiler --crans 3` | la zone défile, souvent sans que la fenêtre passe devant |
| cliquer sur Envoyer, Payer, Supprimer définitivement | `pilote-souris clic` | Sooavoice vous demande d'abord à voix haute ; sans oui, rien |
| cliquer sur un élément sans nom dans un navigateur, une messagerie, un dialogue de paiement ou de suppression | `pilote-souris clic` | Sooavoice vous demande d'abord à voix haute, en nommant le programme et le texte lu à côté ; sans oui, rien, et Claude n'essaie pas autrement |
| jouer, viser dans une vidéo ou une carte animée | hors version 1 | rien |

Hors version 1 :
- **glisser-déposer** : deux points à juger, et un dépôt dans la corbeille, un dossier partagé ou
  une messagerie est une suppression ou un envoi que le verrou ne lirait pas. Prévu plus tard, avec
  la source et la destination lues et jugées ;
- **jeux, vidéos, cartes et toute zone animée** : la zone change entre la capture et le geste, le
  contrôle de pixels refuse à chaque fois (voir « Validité dans le temps ») ; les cartes demandent
  en plus de glisser ;
- clic du milieu, défilement horizontal, Ctrl+clic ou Maj+clic, appui long ;
- captures de tout le bureau ou d'un écran utilisées pour viser (seulement `--fenetre`) ;
- défilement « jusqu'à l'élément » : Claude défile par crans et relance ;
- les ordres vocaux directs : phase 2.

## Forme de l'outil

### Ce que le verrou lit aujourd'hui

Lu dans `src/pilot/verrou.rs` et `verrou_hook.rs` :
- `classer` ne juge pas les sous-commandes de l'exe : lancer l'exe de Sooavoice écrit en clair est
  libre (`exe_pilote`, `verrou.rs:2621`) ; seules les sous-commandes réservées à l'application
  sont refusées (`SOUS_COMMANDES_RESERVEES`, `:1786`, motif `MOTIF_RESERVE`). Le test
  `verrou.rs:6743` vérifie que `pilote-ui cliquer chrome "Exporter"` passe libre, même avec Chrome
  au premier plan. Un chemin rangé dans une variable est refusé (`MOTIF_CODE`) : sans gêne, puisque
  le jugement se fait dans l'outil ;
- **le jugement se fait dans l'outil** : `pilote-ui cliquer` applique `geste_verrouille_dans` sur
  l'élément trouvé et demande l'accord lui-même (`ui.rs:1158-1172` → `outils::demander_accord`,
  `outils/mod.rs:529` → `verrou_hook::accord_vocal`, par le canal, un accord à la fois grâce au
  témoin du hook). `pointer` ne passe pas par le verrou (`ui.rs:1300-1303`) : ses garde-fous
  (champ seulement, jamais un mot de passe, élément sous le point) le remplacent ;
- les frappes et clics simulés par une commande sont reconnus par des mots (`GESTES_AVEUGLES`,
  `:1789` : sendinput, mouse_event, setcursorpos, pyautogui…) et refusés devant un navigateur ou
  une messagerie, ou quand la commande amène elle-même une fenêtre devant (`ACTIVATIONS`, `:1822` ;
  `aveugle`, `:2904-2910` ; motif `MOTIF_AVEUGLE`, qui renvoie vers `pilote-ui`) ;
- Freefall n'est pas jugé par le verrou (`verrou.rs:6740-6742`) : `pilote-ordre --freefall` ne
  refuse que des mots de l'étape (`consigne_claude.md:109`), pas ce qu'il clique ;
- l'état des onglets de Chrome (pages lues, références, page « incertaine ») n'est lu et écrit
  par le hook **que pour les outils du navigateur** : pour Bash ou PowerShell, les onglets ne sont
  pas lus (`Onglets::default()`, `verrou_hook.rs:380`), `engager` ne sert qu'au navigateur
  (`:396-404`), et `classer` ne rend qu'un verdict, sans effet de bord. Aucun geste fait par script
  ou par `pilote-ui` dans Chrome ne change aujourd'hui l'état des onglets : c'est déjà un trou, que
  la souris agrandirait.

Deux faits sur cet état décident de la règle du point 2 ci-dessous :
- un clic par référence dont l'étiquette est connue ne regarde jamais `incertaine`
  (`verrou.rs:4727`, `:4746-4760`) : les références de l'ancienne page restent valables, elles ne
  sont vidées que si l'hôte observé change (`:3840-3842`). Marquer « incertaine » ne suffit donc
  pas : si `pilote-souris` fait passer un onglet noté chatgpt.com sur Gmail, une ancienne référence
  « Envoyer » serait encore jugée « site d'assistant », donc libre ;
- seule une **observation** (capture d'écran de l'onglet, `tabs_context_mcp`) remet un onglet en
  état connu ; `read_page`, `find`, `get_page_text` sont des lectures de contenu, qui n'y suffisent
  pas (`verrou.rs:4221`, `:4226-4227`, `:3934`).

Le verrou ne voit pas l'écran : il ne peut pas savoir ce qu'il y a sous un point. Le jugement d'un
clic de souris doit donc rester **dans l'outil**, comme pour `cliquer`.

### Recommandation : une sous-commande à part, `pilote-souris`

(choix) Une nouvelle sous-commande plutôt qu'une action de plus dans `pilote-ui` :
- `pilote-ui` garde sa promesse écrite en tête de `ui.rs` et dans la consigne : sans souris, sans
  clavier simulé, sans prendre le premier plan (sauf `pointer`). Claude sait d'un mot quel outil
  dérange l'écran de Florent ;
- elle partage avec `pilote-ui` la désignation des fenêtres (`fenetre()`, `choisir_fenetre`), les
  noms de rôles, les codes de sortie et le verrou des gestes.

`pilote-ui pointer` reste tel quel en v1 (comportement, consigne et tests inchangés).

### Ce que le verrou doit gagner

1. **Libre, et testé** : `"<exe>" pilote-souris …` avec le chemin en toutes lettres passe libre,
   devant un navigateur comme ailleurs (test à côté de `verrou.rs:6743`). Rien à coder (`exe_pilote`),
   mais le test fige la règle. Le nom ne contient aucun mot de `GESTES_AVEUGLES` (test).
2. **Onglets de Chrome oubliés après tout geste hors du navigateur.** Pas seulement
   « incertains » : **oubliés**, comme `oublier` sans `tabId` (`verrou.rs:3926-3927`). Avec
   `ONGLET_INCONNU_REFUSE = true` (`verrou_hook.rs:67`), tout geste suivant dans le navigateur est
   alors refusé avec `MOTIF_ONGLET` jusqu'à un `tabs_context_mcp` ou une capture de l'onglet. C'est
   un chemin neuf, à chiffrer comme un lot à part (lot 2) :
   - (a) **dans l'outil** : `pilote-souris` (tout geste, survol et défilement compris), et aussi
     `pilote-ui cliquer`, `pointer`, `ecrire`, oublient les onglets **de toutes les sessions** dans
     le fichier d'état, juste avant le geste, par une fonction partagée de `verrou_hook.rs`
     (même fichier, même attente du verrou de fichier). Cela marche quelle que soit la façon dont
     l'outil est lancé (script `.py` ou `.ps1`, `cmd /c`, `Start-Process`). Si l'écriture échoue :
     rien n'est fait, code 1 « état du navigateur non mis à jour » ;
   - (b) **en secours, dans le hook** : en `PreToolUse`, toute commande (et tout script lu) qui
     nomme `pilote-ordre` ou `pilote-souris`, ou qui lance un vrai geste de `pilote-ui`, fait
     oublier les onglets de la session, dans les branches Libre et Accordé. Seule dispense :
     `pilote-ui lire` ou `attendre` (le mot qui suit `pilote-ui` dans la même commande ;
     `commandes()` : un `#` hors guillemets termine la commande, une alternative `if`/`else` ou
     une sous-commande dans une variable font un geste). Pour `pilote-ordre` et `pilote-souris`,
     c'est exactement 0a4bf15 : la simple mention suffit (`verrou_hook::TOUJOURS_GESTE`), `--sans-action`
     compris. La dispense de `--sans-action` essayée entre-temps a été retirée après relecture : un
     `--sans-action` que le hook lit peut ne pas arriver au programme (sous Windows PowerShell 5.1,
     un `"` dans une chaîne entre apostrophes, `'ouvre l"été' --sans-action`, recolle l'option au
     texte de l'ordre ; un relais `relais.cmd` peut laisser tomber un argument ; une liste peut être
     modifiée ensuite), et `pilote-ordre` n'oublie pas lui-même les onglets : le hook est sa seule
     protection. Une simple mention (`grep pilote-ordre`, un message de commit) fait oublier les
     onglets sans refus, comme avant. **Limite, identique à 0a4bf15** : un nom que le shell recompose
     (`pilote-or''dre`, `pilote-or\dre`, `pilote-or`dre` sous PowerShell, `'pilote-'+'ordre'`) n'est
     pas vu : il faut l'écrire exprès ; le « oui » vocal n'est pas contourné, seuls des onglets restent
     tenus pour connus. S'il ne peut pas écrire, l'appel est refusé, comme `panne()` (`verrou_hook.rs:401`) ;
   - tests : `pilote-souris` puis clic par référence étiquetée « Envoyer » → `MOTIF_ONGLET` ;
     après `tabs_context_mcp` → jugé à nouveau ; `read_page` seul ne suffit pas ; même chose
     après `pilote-ui cliquer` et `pilote-ordre --freefall` ; écriture impossible → refus.
3. **Enchaînement dans un même appel** : ajouter `pilote-souris`, `pilote-ui pointer` et
   `--freefall` à `ACTIVATIONS` (aucune cible lisible) : une commande qui les accompagne d'un geste
   aveugle est refusée (`MOTIF_AVEUGLE`). Exemple à tester, terminal devant :
   `"{exe}" pilote-souris clic "Rapports" "Rechercher" ; python -c "import pyautogui; pyautogui.press('enter')"`.
   Le trou existe déjà avec `pointer` ; la souris l'étend à tous les clics.
4. **Fiches des captures réservées à Sooavoice** : la fiche `ecran-….json` (voir plus bas) est
   rangée parmi les fichiers du verrou, interdits à la conversation en lecture comme en écriture
   (comme `verrou-accord.temoin`, `verrou_hook.rs:703` et `:1785`). Claude n'en a pas besoin : il
   lit le PNG et la liste en texte. Le PNG et le dossier restent libres (le test
   `verrou.rs:6568` reste vrai). Ce n'est qu'une défense de plus : l'outil n'accepte qu'une fiche de
   son dossier (voir « Conversion »), et la sûreté repose sur l'élément relu au moment du geste.
5. **`MOTIF_AVEUGLE`** nomme aussi `pilote-souris` parmi les gestes vérifiables (test
   `verrou.rs:6712` étendu). Ce motif refuse les gestes **simulés par script** (`pyautogui`,
   `SendInput` écrit par Claude…) et renvoie vers `pilote-ui` ou `pilote-souris` ; il ne dit
   pas qu'un élément sans nom est refusé : c'est `pilote-souris` qui en demande l'accord (voir
   « Accord pour un élément sans nom »). Le test vérifie l'absence de « sans nom » dans le motif.

## La commande

```
"{exe}" pilote-souris <geste> <fenêtre> "<nom>" [--role <rôle>] [--sans-action]
"{exe}" pilote-souris <geste> <fenêtre> --capture <image> --numero <k> [--sans-action]
"{exe}" pilote-souris <geste> <fenêtre> --capture <image> --point <x>,<y> [--sans-action]
"{exe}" pilote-souris defiler <fenêtre> [cible, sous l'une des trois formes] --crans <n>
```

- `<geste>` : `clic`, `double`, `droit`, `survol`, `defiler`.
- `<fenêtre>` : comme `pilote-ui` (« active », un programme, des mots du titre). Plusieurs à
  égalité : code 2 « ambigu », comme `cliquer`. Avec `--capture`, la fenêtre est le `hwnd` de la
  fiche ; le nom donné doit seulement lui correspondre (sinon code 2 « pas la fenêtre de la
  capture »). Deux fenêtres Chrome ne gênent donc pas.
- Une seule façon de viser par appel : nom, numéro de capture, ou point (clap :
  `conflicts_with`). Pas de `--n` en v1 (voir « Cible par nom »).
- `defiler` : la cible est facultative, et prend l'une des trois formes ci-dessus (`"<nom>"` d'une
  zone, `--capture … --numero k`, `--capture … --point x,y`). Sans cible : le document de la page
  (navigateur) ou le centre de la zone visible de la fenêtre.
- `--crans <n>` : de −15 à 15, sans zéro ; négatif = vers le haut.
- `--sans-action` : essai à blanc. Décrit la fenêtre, la cible, le point, l'élément sous le point et
  le verdict du verrou (« demanderait l'accord », avec la question qui serait posée pour un élément
  sans nom, ou « refusé »), sans geste, sans premier plan, sans accord demandé. Code 0 si le geste
  serait permis. Utile à Claude avant un geste délicat.
- Pas d'option pour garder le curseur sur la cible : il est toujours remis en place après le
  geste, sauf `survol` (décision de Florent, voir « Les gestes »).
- Pas d'option `--force` ni de moyen de passer le verrou.

### Cible par nom

- **Lecture rapide** : une seule lecture à plat `FindAllBuildCache(TreeScope_Descendants, condition,
  cache)` depuis `ElementFromHandle(hwnd)`, filtre de cache en **vue brute** (`RawViewCondition`,
  comme `chatgpt.rs:755-756`) pour garder les `div` cliquables des pages web, propriétés en cache
  (`Name`, `ControlType`, `BoundingRectangle`, `IsOffscreen`, `IsEnabled`, `IsPassword`,
  `ProcessId`, motifs disponibles).
- **Condition** : seulement sur le nom et le rôle. « Nom contient » un morceau de la demande **replié
  des deux côtés** : la demande sans accents (`normalize`), puis ce morceau sous chacune des formes
  accentuées qu'un nom peut porter (« reer », « réer »…, 50 au plus), réunies par « ou »
  (`CreatePropertyConditionEx`, `IgnoreCase | MatchSubstring` : UIA tient compte des accents,
  `normalize` non ; « Creer » trouve « Créer » et l'inverse). Si ce pré-filtre ne trouve rien, ou si
  `CreatePropertyConditionEx` échoue (Windows ancien), nouvelle lecture à plat sans condition de
  nom. **Pas de filtre « actionnable »** : on vise justement des éléments sans motif d'action
  (`div`, texte cliquable). Les actionnables passent ensuite devant, comme `candidats`
  (`ui.rs:386-388`).
- **Fenêtres surgissantes** : la lecture (par nom comme pour `--reperes`) lit aussi les fenêtres de
  premier niveau visibles **du même processus** qui recouvrent la fenêtre ou la touchent (menu
  Win32 `#32768`, menus et listes de Chrome, liste déroulante native), trouvées par
  `EnumWindows`, filtrées par pid et par style popup. Sans cela, après `droit`, les entrées du
  menu ne seraient ni trouvées ni numérotées. Limite écrite : dans une application du Store, le
  menu n'appartient pas au processus du cadre (`ApplicationFrameHost`) ; il n'est pas lu (code 2
  « introuvable », conseil : capture et `--point` si la fenêtre n'est pas sensible).
- **Session UIA bornée**, réservée à la souris (`Session::ouvrir_bornee()`) : `CUIAutomation8` +
  `IUIAutomation2`, `SetTransactionTimeout(1200)`, `SetConnectionTimeout(1000)`. Les parcours de
  `pilote-ui` gardent leur session et leurs 4 s.
- **Réveil d'un navigateur** : une page vide au premier appel (l'accessibilité de Chrome s'active
  à la première lecture) est relue pendant 2 s au plus, comme `lire_arbre` (`ui.rs:945-956`), avant
  de répondre « introuvable ».
- **Correspondance** : la règle de `candidats` (sans accents ni casse, exact d'abord puis
  « contient »), avec en plus les **mots entiers** (« ok » ne trouve plus « bookmark »). Pas de
  correspondance floue pour Claude : il lit les noms, il ne les entend pas.
- **Filtre de visibilité** (pur) : au moins 4×4 px, centre dans la zone visible de la fenêtre
  (`DWMWA_EXTENDED_FRAME_BOUNDS`) ou d'une de ses surgissantes, et dans un écran ; dans un
  navigateur, centre dans le `Document` ou la barre du navigateur ; éléments de Sooavoice exclus.
- **Un seul candidat** : geste. **Plusieurs** : code 2, rien n'est fait, la liste des candidats
  (rôle, nom, porteur nommé, centre « écran (x, y) ») et le conseil « précise par `--role`, ou
  `pilote-ecran --reperes` puis `--numero k` ». (Les repères `#n` de `pilote-ui lire` sont des rangs
  d'un autre parcours, en vue contrôle : un `div` trouvé en vue brute peut ne pas y être, et le
  refaire coûte jusqu'à 4 s.)
- **Aucun visible, mais un élément de ce nom existe hors de la vue** (seconde passe sans le filtre
  `IsOffscreen`) : code 2 « hors de la vue : `pilote-souris defiler <fenêtre> --crans 3` puis
  relance ». **Aucun du tout** : code 2 « introuvable », conseil : `pilote-ui lire` ou
  `pilote-ecran --reperes`.
- Élément grisé : code 1, rien n'est fait.

### Cible par point : numéros de capture d'abord (recommandé)

Deux façons de désigner un point ont été pesées :

| | Coordonnées lues sur la capture | Numéros dessinés sur la capture |
|---|---|---|
| Ce que Claude dit | `--point 812,344` | `--numero 12` |
| Précision | celle de l'œil du modèle, sur l'image telle qu'il la reçoit | l'élément entier : pas d'erreur de quelques pixels |
| Vérification avant le geste | pixels inchangés autour du point, puis ce qu'il y a sous le point | l'élément relu doit être celui du numéro (nom, rôle, rectangle) |
| Éléments sans nom | oui | oui s'ils sont lus par l'accessibilité (icône sans nom d'un bouton), non pour un dessin |

**Recommandation (choix)** : les deux, dans cet ordre.
1. `pilote-ecran --reperes --fenetre <fenêtre>` : capture de la fenêtre (et de ses surgissantes)
   où chaque élément **visible** de la lecture à plat, non décoratif, porte un **numéro de
   capture**, noté `[12]` (jamais `#12`, réservé aux repères de `pilote-ui lire`).
   - Étiquette (pastille jaune, chiffre noir) posée **hors du cadre** de l'élément, au-dessus,
     sinon à gauche, reliée par un trait court, sans chevauchement entre étiquettes ; cadre fin
     autour de l'élément. Une icône de 16 px reste visible.
   - Ordre de lecture (haut en bas, puis gauche à droite), 150 au plus. Au-delà : « trop
     d'éléments, numérotés en partie » ; **priorité aux éléments sans nom et petits**, puis aux
     actionnables, puis aux autres (les éléments nommés se visent par leur nom).
   - Pour chaque élément, l'outil cherche un **point qui le touche vraiment** : le centre, puis
     quelques points de son rectangle, chacun vérifié par `ElementFromPoint` et la règle du
     contrôle 7 (l'élément ou un descendant inerte). Ce point est gardé dans la fiche et visé par
     `--numero`. Un élément sans un tel point n'est pas numéroté (pour une carte qui contient un
     bouton, le centre tombe souvent sur le bouton).
   - La sortie liste aussi les numéros en texte, avec le porteur nommé ou le texte voisin le plus
     proche : `[12] Bouton « » près de « Rechercher », (812, 344) dans l'image`,
     `[13] Lien « Exporter »`. Claude peut choisir sur le texte.
2. `--point x,y`, en pixels de l'image, pour ce qui n'a pas d'élément (dessin, image, canevas
   immobile). La capture `--reperes` porte en plus une **règle** discrète (graduation tous les
   100 pixels de l'image, chiffres sur les bords). La sortie rappelle « coordonnées en pixels de
   cette image (W×H) ». Un point hors de l'image : code 2.

Les numéros sont dessinés dans l'image (`ecran::Image`, pur, chiffres en petite police tracée à la
main), pas par une surcouche à l'écran : Florent ne voit rien.

### Conversion image → pixels physiques

Pour chaque capture `--reperes`, `pilote-ecran` écrit à côté du PNG une **fiche**
`ecran-<horodatage>.json` : identifiant (le nom du fichier), instant, `hwnd`, `pid`, programme,
titre, rectangle de la fenêtre, **zone de l'image** en pixels physiques, taille de l'image avant et
après réduction, **méthode de capture** (`ecran`, `dessin`, `ecran-repli`), écran et DPI, DPI de la
fenêtre et son mode (voir ci-dessous), surgissantes lues, liste des numéros (rectangle, point visé,
rôle, nom, identifiant d'exécution UIA quand il existe), et une **grille d'empreintes** de l'image
physique **non réduite et non annotée** (luminance moyenne par bloc de 16×16 px physiques, sur
toute l'image).

- **Zone** : `(visible.left, visible.top, largeur et hauteur de l'image avant réduction)`, et non
  `visible_rect` : `rogner` borne la découpe à l'image (`ecran.rs:181-185`, `:460-462`), qui peut
  être plus petite que la zone visible.
- **Calcul** (pur, testé) : `X = zone.left + floor((xi + 0,5) × zone.largeur / image.largeur)`, de
  même pour Y. Sans réduction, X = left + xi ; avec une origine négative, l'erreur ne change pas
  de sens (`floor`, pas `round`).
- **Réduction** : aujourd'hui seul le plus grand côté est borné (`taille_reduite`,
  `ecran.rs:141-148`, `COTE_MAX = 2560`). Or le modèle peut aussi réduire une image trop grosse en
  **nombre de pixels** : d'après la documentation des images de l'API (niveau « haute
  résolution » des modèles récents : côté ≤ 2 576 px et ⌈l/28⌉×⌈h/28⌉ ≤ 4 784 cases ; niveau
  standard : 1 568 px, environ 1,15 Mpx), une fenêtre de 2560×1600 serait encore réduite, et les
  coordonnées lues par Claude décalées. Pour `--reperes` : `taille_reduite(w, h, cote_max,
  cases_max)`, avec les deux bornes du maillon le plus strict de la chaîne (outil `Read` de
  `claude -p`, puis l'API). Valeurs à revérifier dans la documentation au moment de construire, à
  confirmer par l'essai 4 (qui vérifie aussi que `Read` ne réduit pas une seconde fois) ; le
  niveau reste un réglage, car le cerveau ne force aucun modèle (pas de `--model` dans
  `src/pilot/claude.rs`).
- **Multi-écrans** : tout est en coordonnées du bureau virtuel (origine négative possible, comme le
  test `pointer_calculs`). Sous PerMonitorV2, les pixels physiques restent continus d'un écran à
  l'autre.
- **DPI du processus** : `pilote-ecran` et `pilote-souris` sont déjà PerMonitorV2 par le manifeste
  (`res/sooavoice.manifest:16`). Si ce n'est pas le cas, `pilote-ecran --reperes` refuse (code 1)
  et `pilote-souris --numero/--point` aussi : des tailles fausses enverraient le clic ailleurs.
- **DPI de la fenêtre** : une application sans DPI ou « DPI système », sur un écran à plus de
  100 %, est agrandie par DWM à l'affichage, mais son dessin par `PrintWindow` reste à sa taille
  logique, alors que les rectangles UIA sont physiques. `--reperes` lit
  `GetAwarenessFromDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd))` et `GetDpiForWindow` :
  si la fenêtre n'est pas PerMonitor et que l'échelle n'est pas 100 %, pas de `PrintWindow` :
  capture de l'écran si la fenêtre est devant, sinon fiche marquée `point_interdit` (`--point`
  refusé, code 1 « fenêtre mise à l'échelle par Windows : passe-la devant et refais la capture »).
  Décision pure, testée. (Non mesurable ici : un seul écran.)
- **Fiche acceptée** : chemin rendu canonique, dans `dossier_captures()` (`ecran.rs:421-423`), nom
  `ecran-<horodatage>.png` et sa fiche sœur ; sinon code 2. Une capture sans fiche (faite sans
  `--reperes`) : code 2 « capture sans fiche : refais `pilote-ecran --reperes --fenetre
  <fenêtre>` ». Une capture d'écran ou du bureau : même réponse (v1).
- **Purge** : `purger` (`ecran.rs:246`) supprime aussi les `ecran-*.json` du même âge ; une fiche
  sans son PNG est refusée.

### Validité dans le temps

Avant tout geste par numéro ou par point, **avant la mise au premier plan** (contrôle 4) :
- **âge** : capture de plus de 60 s (choix) : code 1 « capture trop ancienne : refais
  `pilote-ecran --reperes` » ;
- **fiche consommée** : un geste fait depuis la capture dans cette fenêtre (code 0 ou « effet non
  constaté ») la rend caduque. L'outil écrit l'instant du dernier geste par fenêtre à côté des
  fiches et le compare à l'instant de la fiche ; sinon code 1 « un geste a eu lieu depuis la
  capture : refais-la ». (Sinon, après « Archiver » sur la ligne 1, la ligne 2 qui remonte au même
  endroit, même nom, même rôle, et pour une liste Win32 même identifiant UIA, serait touchée.) Un
  `defiler` consomme aussi la fiche ;
- **même fenêtre** : `hwnd` et `pid` de la fiche encore vivants ; sinon code 1 ;
- **fenêtre immobile** : rectangle et zone inchangés (à 2 px près) ; sinon code 1 « la fenêtre a
  bougé depuis la capture » ;
- **contenu inchangé** :
  - par numéro : l'élément relu au point gardé satisfait la règle du contrôle 7 pour l'élément de
    la fiche (même rôle, même nom, rectangle à 8 px près, même identifiant d'exécution UIA s'il
    existe) ; sinon code 1 « la page a changé à cet endroit » ;
  - par point : recapture **par la même méthode que la fiche**, avant la mise au premier plan, de
    la zone de blocs 16×16 qui couvre 64×64 px physiques autour du point ; comparaison bloc par
    bloc à la grille de la fiche (seuil (choix) : écart moyen de luminance ≤ 6 sur 255 et aucun
    bloc au-delà de 24, à régler par l'essai 2) ; sinon code 1 « la zone a changé depuis la
    capture ». Après la mise au premier plan, le changement de rendu (barre de titre, focus) ne
    compte pas : c'est le contrôle 7 qui garde ;
- dans tous ces cas, rien n'est fait, la sortie dit « geste : non fait » et quoi refaire.

## Les gestes

Nouveau `src/win/souris.rs`, tiré de `ui.rs::clic_souris` (`ui.rs:1254-1298`) et rendu général :
`geste(x, y, Geste, remettre_curseur) -> Result<Envoye, String>`.
- **Un seul `SendInput`** par geste : déplacement absolu (`MOVE | ABSOLUTE | VIRTUALDESK`,
  `absolu`), puis appui et relâchement ; le **double clic** envoie deux paires dans le même lot
  (bien sous `GetDoubleClickTime`) ; le **clic droit** prend le bouton secondaire, `SM_SWAPBUTTON`
  respecté (`bouton_principal`) ; le **survol** n'envoie que le déplacement et attend 400 ms (choix)
  que le menu ou l'infobulle apparaisse.
- **Défilement** : d'abord sans souris, par `ScrollPattern` de la zone (accessibilité,
  `UIA_ScrollVerticalScrollPercentPropertyId` présent dans `windows` 0.62.2), qui ne dérange rien.
  Sinon la molette (`MOUSEEVENTF_WHEEL`, n × 120) : elle ne va à la fenêtre sous le curseur que si
  « Faire défiler les fenêtres inactives » est activé (`HKCU\Control Panel\Desktop\MouseWheelRouting`) ;
  si le réglage suit le focus, la fenêtre est d'abord mise au premier plan.
- Relâchement renvoyé si le lot part en partie (comme aujourd'hui) ; curseur vérifié à ±2 px
  après le geste.
- **Curseur remis** où il était, **après le constat** (et non 60 ms après le clic : un menu web
  qui se ferme quand la souris le quitte serait fermé avant d'être vu), toujours (décision de
  Florent), sauf `survol` (le curseur reste pour que le menu reste ouvert, la sortie le dit).
- **Premier plan** : clic, double clic, clic droit et survol commencent par mettre la fenêtre au
  premier plan (`arrange::win::activate`, comme `pointer` ; beaucoup de fenêtres inactives
  n'affichent pas leurs menus au survol), puis vérifient qu'elle y est. `activate` peut envoyer
  elle-même une frappe (`arrange/win.rs:327-338`), qui remet `GetLastInputInfo` à zéro : le
  contrôle 3 se fait avant, et n'est pas refait après.
- **Une souris à la fois** : un mutex nommé `Local\sooavoice-souris` (`CreateMutexW`) est pris par
  chaque geste de `pilote-souris` (Claude Code peut lancer deux appels en parallèle ; `INPUT_LOCK`,
  `inject.rs:21`, ne vaut que dans l'application). Pris par un autre : code 1 « une autre commande
  souris est en cours ». Limite écrite : une frappe de dictée pourrait se glisser au même instant
  (rare : Claude travaille pendant que Florent attend).

## Sûreté

### Contrôles, dans l'ordre

1. **Fenêtre** : choisie comme `pilote-ui` (`fenetre(sel, pour_agir = true)`). Fenêtres de
   Sooavoice : code 3 (`ui.rs:982-984`). Fenêtre administrateur alors que l'outil ne l'est pas :
   code 1 (Windows jetterait le clic sans le dire).
2. **Session** : bureau d'entrée normal (`input_desktop_is_default`), sinon code 1 « session
   verrouillée ou bureau sécurisé ». Souris sur un autre PC (Synergy) : code 1. Freefall en cours
   (témoin de l'application, voir plus bas) ou autre commande souris (mutex) : code 1.
3. **Florent se sert de la souris ou du clavier** : aucun bouton de souris enfoncé, Ctrl, Alt,
   Maj, Win relâchés (attente de 1,5 s au plus, `wait_modifiers_released`) ; et (décision de
   Florent) aucune saisie de Florent depuis 1 s (`GetLastInputInfo`), attente de 3 s au plus,
   puis renoncement. Sinon code 1 « l'utilisateur se sert de la souris : rien n'a été fait ».
4. **Cible** résolue en point physique (nom, numéro ou point), contrôles de validité de la capture
   (pixels comparés ici, avant le premier plan).
5. **Premier plan** (clic, double, droit, survol) : fenêtre mise devant, puis
   `foreground_hwnd() == hwnd`. Si une autre fenêtre est devant (dialogue surgi, notification,
   autre programme) : code 1 « la fenêtre au premier plan n'est pas celle visée », rien n'est
   cliqué.
6. **Le point est à cette fenêtre** : `GetAncestor(WindowFromPoint(p), GA_ROOT)` est `hwnd`, ou une
   surgissante lue du même processus. Sinon (bulle de Sooavoice, barre des tâches, notification,
   fenêtre toujours au-dessus d'un autre programme) : code 1 « quelque chose cache l'élément ».
7. **Lecture de l'élément sous le point** : `ElementFromPoint`, puis ses parents par
   `RawViewWalker` (10 au plus). Pour une cible par nom ou numéro : l'élément sous le point doit
   être la cible ou un de ses descendants inertes (`est_sous_le_point`, `ui.rs:867`, paramétré par
   le marcheur et le nombre de niveaux) ; sinon code 1 « quelque chose cache l'élément ». Pour la
   souris, les descendants inertes comprennent aussi **Image (50006)** et **Custom (50025)**, s'ils
   n'ont aucun motif d'action (aujourd'hui seulement Texte, Groupe, Volet, `ui.rs:1234-1236` :
   l'icône `<svg>` d'un bouton serait refusée). Aucun secours par `Invoke`. Deux lectures
   concordantes à 400 ms d'écart, la seconde juste avant le geste : une page qui bouge fait
   abandonner. Ces deux lectures servent aussi de témoins (voir « Constat »).
8. **Mot de passe** : élément sous le point (ou son champ porteur) `IsPassword` : code 3,
   définitif, comme `pointer` et `ecrire`.
9. **Refus propres à la souris** (ci-dessous), puis **verrou des gestes** sur l'élément **relu**,
   jamais sur le nom donné par Claude, ou, pour un élément sans nom en contexte sensible,
   **accord pour un élément sans nom** (ci-dessous). Accord si besoin.
10. **Après un oui** : contrôles 5 à 7 refaits (premier plan, point, élément, rectangle à 8 px
    près) ; s'ils ont bougé : code 1 « la page a changé pendant la question, rien n'a été fait ».
11. Onglets oubliés (verrou, point 2), geste, constat.

### Ce que juge le verrou des gestes

`outils::geste_verrouille_dans(nom, programme, porteurs, cadre)` (`outils/mod.rs:499`), sans
changement de ses listes :
- **nom** : celui de l'élément sous le point ;
- **porteurs** : l'élément lui-même et ses parents **actionnables** (lien, bouton, élément de
  liste avec motif d'action) : un texte « 12,90 € » dans un lien « Payer » est un paiement ;
- **cadre** : titre de la fenêtre, noms des simples ancêtres (document, groupe, barre), et noms
  du voisinage lus à plat dans le plus proche ancêtre fenêtre ou dialogue : **les 80 plus proches
  du point, tous rôles confondus (textes, champs, cases, options, mais aussi boutons, liens, menus,
  nœuds), sans limite de distance**, jugés par `categorie_du_cadre` (`cherche::contexte_plat`,
  pur). C'est exactement le cadre de 0a4bf15, rétabli après contre-relecture : la version
  intermédiaire (rayon de 600 px, boutons, liens, menus et nœuds écartés, lexique plus strict au
  loin) laissait partir sans question des cas que 0a4bf15 verrouillait (« Cette action est
  irréversible » ou « Pay with card » à plus de 600 px, bouton « Supprimer définitivement » à 80 px
  d'un « OK », étape de paiement dont les mots graves sont sur des boutons ou des liens). Le test
  `cadre_sur_ensemble_de_0a4bf15` garde une copie de l'ancien calcul comme oracle et affirme, sur
  quelques dizaines de milliers de voisinages construits (rôles × distances × textes graves ou
  anodins × nombre de voisins jusqu'à 120), « verrouillé à 0a4bf15 ⇒ verrouillé maintenant ».
  Le lexique de `categorie_du_cadre` et la décision de `geste_verrouille_dans` sont ceux de
  0a4bf15, à l'identique, sauf le trou fermé en v1 (« Trou fermé en v1 » ci-dessous ; règle de
  l'utilisateur : ni question en moins, ni question en plus sans son accord). Les mots ajoutés
  entre-temps (« paiements », « payments », « cryptogramme », « CVV », « CVC », « numéro de la
  carte », « n° de carte ») ont été retirés : ils changeaient des décisions de 0a4bf15 ; ils sont
  proposés à l'utilisateur (section suivante). La lecture séparée paiement / suppression
  (`graves_du_cadre`) est rétablie, avec le lexique de 0a4bf15 tel quel, pour fermer ce seul
  trou. `ui::contexte_de` (`pilote-ui cliquer`) est
  celui de 0a4bf15 : borné par la structure (la plus grande boîte de 80 éléments au plus qui
  contient l'élément), textes et en-têtes seulement, 60 au plus, dans l'ordre de l'arbre (la
  correction « textes graves hors du plafond » n'existait pas à 0a4bf15 : retirée, proposée).
  **Oracles d'égalité** (`outils/oracle_0a4bf15.rs`, tests seulement) : copies telles quelles du
  code de 0a4bf15 (lexique et section du verrou de `outils/mod.rs`, `contexte_de` de `ui.rs`,
  `contexte_plat` et `contexte_d_un_point` de `souris/cherche.rs`) ; trois tests affirment, sur des
  cas générés par boucles, décision actuelle == décision de 0a4bf15 (catégorie et question, cadre
  et porteurs), pas seulement l'inclusion, **sauf exactement le trou fermé** (`ecart_admis` : la
  seule différence admise est 0a4bf15 libre et maintenant « suppression définitive », pour un verbe
  de suppression, dans un cadre où un mot de paiement masque, à 0a4bf15, une suppression définitive
  de son lexique ; toute autre différence fait échouer) : `verrou_egal_a_0a4bf15` (noms × porteurs × programmes
  × cadres d'un ou deux textes), `contexte_de_pilote_ui_egal_a_0a4bf15` (rôles × textes × nombre de
  voisins jusqu'à 85 × position), `cadre_pilote_souris_egal_a_0a4bf15` (distances × textes ×
  nombre de voisins jusqu'à 120 × chaînes sous le point). Preuve par mutation faite : le code de
  dd7c8d8 remis à la place les fait échouer.
- **Trou fermé en v1 (suppression définitive sans accord)** — règle de l'utilisateur : une
  suppression définitive ne part jamais sans son oui. À 0a4bf15, un seul mot de paiement dans le
  cadre faisait juger tout le cadre « paiement », et un verbe de suppression qui n'est pas un mot
  de confirmation (« Supprimer », « Delete », « Remove », « Effacer », « Vider ») y était libre.
  Scénario exact (`trou_de_0a4bf15_paiement_libere_une_suppression_definitive`, sur la copie de
  0a4bf15) : cadre [« Paiement – Paramètres », « Supprimer définitivement cette carte ? »], geste
  « Supprimer » dans chrome.exe → aucune question à 0a4bf15 (`pilote-ui cliquer chrome
  "Supprimer"` ou `pilote-souris clic chrome "Supprimer"`) ; de même « Delete » dans [« Payment
  settings », « Delete your account »]. Correction : `graves_du_cadre` lit, avec le lexique de
  0a4bf15 à l'identique, la présence d'un paiement et celle d'une suppression définitive
  séparément ; dans `geste_verrouille_dans`, un verbe de suppression est verrouillé
  (« c'est une suppression définitive ») si le cadre dit une suppression définitive, même s'il dit
  aussi un paiement. Rien d'autre ne change : un mot de confirmation (« OK », « Confirmer », « Oui,
  supprimer ») sous un paiement reste « c'est un paiement », « Supprimer » sous un paiement seul
  reste libre, `categorie_du_cadre` rend ce qu'elle rendait à 0a4bf15. Test :
  `paiement_ne_libere_plus_une_suppression_definitive`. Preuves par mutation : correction retirée,
  ce test et les trois oracles échouent ; correction élargie (« OK » d'un cadre mixte jugé
  suppression, « Supprimer » verrouillé sous un paiement seul, « OK » verrouillé sans cadre),
  les oracles échouent (« écart non admis »).
- **Trous fermés en v1 (variable de la commande détournée, correction G)** — la commande est
  lancée par la conversation, qui peut changer ses variables d'environnement
  (`LOCALAPPDATA=C:\vide "<exe>" pilote-souris …`, `APPDATA=C:\vide …`). Si la commande ne lisait que
  le dossier de sa variable, comme `config::local_data_dir` et `config::config_path` : (trou 7) le
  témoin Freefall de l'application n'était pas vu, la souris agissait pendant Freefall ; (trou 8)
  une configuration vide faisait oublier `toujours_demander_apps` et `titres_messagerie`, un clic
  sans nom dans une fenêtre sensible de l'utilisateur partait sans question. Correction
  (`souris/mod.rs` : `dossier_connu`, `dossier_de_la_variable`, `dossiers_a_lire`, `freefall_dans`,
  `unir_reglages`) : `freefall_en_cours` et `reglages_sensibles` lisent le dossier connu de Windows
  (`SHGetKnownFolderPath`, LocalAppData et RoamingAppData : celui de l'application) puis celui de la
  variable s'il diffère, et réunissent les deux (un témoin vivant suffit ; les fenêtres sensibles
  sont l'union, casse ignorée ; aucun dossier sûr : Freefall tenu pour en cours). Rien ne
  rétrécit : la variable non détournée vaut le dossier connu (un seul dossier lu, décisions de
  0a4bf15) ; une question en plus n'arrive que si la commande détourne la variable vers une
  configuration qui ajoute des fenêtres sensibles. Test : `dossiers_de_l_utilisateur_fiables`.
- **Proposition hors v1** : voir « Proposition à soumettre à l'utilisateur (hors v1) » ci-dessous.

Il s'applique à `clic` et `double` (l'accord pour un élément sans nom, à `clic` seul : un
double clic sans nom en contexte sensible est refusé). `droit`, `survol` et `defiler` ne valident rien (ils ouvrent un menu, montrent ou font défiler) : pas d'accord, sauf
les refus ci-dessous ; le clic suivant dans le menu est jugé.

« Supprimer » seul n'est pas verrouillé, comme pour `pilote-ui cliquer` (la corbeille reste) :
(choix) la souris de Claude suit exactement le même verrou que `cliquer`, pour que Claude n'ait
pas deux règles. (La question « un oui pour Supprimer tout court » passe en phase 2, pour la voix.)

### Proposition à soumettre à l'utilisateur (hors v1)

Rien de ce qui suit n'est dans la v1 : le verrou rend exactement les décisions de 0a4bf15
(oracles d'égalité ci-dessus), hormis les trous fermés en v1 (« paiement + suppression », et les
variables détournées par la commande, trous 7 et 8 ci-dessous). Chaque point est à proposer à l'utilisateur ; s'il l'accepte, le
test d'oracle est remplacé par la liste des cas changés qu'il aura validée. Règle de l'utilisateur :
entre une question en trop et un clic grave sans question, la question en trop gagne.

1. **Réduire les questions en trop** (confort, pas de sûreté). Scénario : page de boutique dont le
   pied de page dit « Paiement sécurisé » ; `pilote-souris clic chrome "OK"` sur le bandeau de
   cookies demande « c'est un paiement, d'après ce qui l'entoure » (le cadre de `pilote-souris`
   prend les 80 noms les plus proches, tous rôles, sans limite de distance) ; de même un « OK »
   près de « Résultat définitif des élections ». Toute réduction (rayon, rôles écartés, lexique
   plus strict au loin) retire aussi des cas graves verrouillés : à décider cas par cas.
2. **Élargir `contexte_de` de `pilote-ui` aux rôles Champ, Case, Option, Onglet, Élément.**
   Les deux à la fois. Sûreté : un dialogue où seule une case dit la gravité (case « Je comprends
   que cette suppression est définitive », puis « OK ») : à 0a4bf15, `pilote-ui cliquer … "OK"`
   part sans question : **vrai trou**. Une option seule (« Carte bancaire » sélectionnée, puis
   « Continuer ») : le plus souvent du confort en moins (« Continuer » mène d'habitude à l'étape de
   paiement, jugée à son tour), un vrai trou si ce « Continuer » règle. Confort en moins : un dialogue de préférences aux onglets « Général »,
   « Paiement », « Compte » et un « OK » demanderait « c'est un paiement » ; de même un élément de
   liste « Reçu de paiement.pdf », ou une case NON cochée « Supprimer définitivement les fichiers ».
   (`pilote-souris` prend déjà tous les rôles.)
3. **Mots ajoutés au lexique du cadre** : « paiements », « payments », « cryptogramme », « cvv »,
   « cvc », « numéro de la carte », « n° de carte », « no de carte ». Sûreté : un formulaire de
   carte qui ne dit ni « paiement », ni « carte bancaire », ni « card number » (« Numéro de la
   carte », « Cryptogramme », « Date d'expiration », bouton « Valider » qui règle la commande) part
   sans question à 0a4bf15 : **vrai trou possible** (si la page ne porte aucun autre mot de
   paiement). Confort en moins : un menu ou un titre « Paiements et abonnements », « Payments »
   fait demander « c'est un paiement » pour tout « OK », « Continuer », « Valider » d'un filtre ou
   d'une bannière.
4. **Trous de 0a4bf15 trouvés** (gardés tels quels en v1, sauf le premier et les trous 7 et 8) :
   - **Paiement + suppression dans le même cadre** : **fermé en v1 (suppression définitive sans
     accord)**, voir « Trou fermé en v1 » ci-dessus. Scénario : cadre [« Paiement – Paramètres »,
     « Supprimer définitivement cette carte ? »], geste « Supprimer » : libre à 0a4bf15, verrouillé
     maintenant (« c'est une suppression définitive »).
   - **Plafond de 60 textes de `pilote-ui`** : **vrai trou**. Le cadre ne garde que les 60
     premiers textes de la boîte, dans l'ordre de l'arbre. Scénario : dialogue web « Supprimer
     75 fichiers » qui liste les noms de fichiers (textes) puis « Ces éléments seront supprimés
     définitivement. » et « OK » : l'avertissement est éjecté, `pilote-ui cliquer … "OK"` part sans
     question (figé dans `contexte_de_pilote_ui_egal_a_0a4bf15`). Correctif proposé : les textes
     graves entrent tous, hors du plafond (aucune question en plus : ils ne font entrer que des
     textes graves que le plafond coupait).
   - **Boîte de 80 éléments de `pilote-ui`** : **vrai trou possible**. Dans un dialogue de plus de
     80 éléments, la boîte est le plus grand ancêtre de 80 éléments au plus (le pied du dialogue,
     par exemple) : un avertissement placé ailleurs dans le dialogue n'est pas lu, seul le nom du
     dialogue (s'il en a un) entre au cadre. Scénario : grande fenêtre modale sans nom, texte
     « Cette action est irréversible » en tête, bouton « Confirmer » dans un pied de 10 éléments.
   - **Élément visé par `pilote-ui` dont seule la case ou l'option dit la gravité** : voir le point 2.
   - **Nom recomposé par le shell** (hook, `pilote-or''dre`) : trou indirect, pas un clic grave sans
     question (le « oui » vocal reste demandé par les outils) ; seuls des onglets de Chrome restent
     tenus pour connus après un vrai ordre. Demande d'écrire le nom exprès.
   - **Trou 7, témoin Freefall par `%LOCALAPPDATA%` détourné** : **fermé en v1**, voir « Trous fermés
     en v1 (variable de la commande détournée) » ci-dessus. Scénario : `LOCALAPPDATA=C:\vide` devant
     la commande pendant Freefall : le témoin n'était pas lu, le geste partait.
   - **Trou 8, réglages sensibles par `%APPDATA%` détourné** : **fermé en v1**, même section.
     Scénario : `APPDATA=C:\vide`, programme de `toujours_demander_apps`, clic sans nom : parti
     sans question ; maintenant les réglages de l'utilisateur sont lus aussi.

### Accord pour un élément sans nom (décision de Florent)

Si ni l'élément sous le point ni aucun porteur n'a de nom (avec un nom vide,
`geste_verrouille_dans` rend `None` avant de regarder le cadre, `outils/mod.rs:509-513`), le geste
`clic` **demande un oui à voix haute** quand :
  - la fenêtre est sensible : **union** de `premier_plan_sensible(exe)` (`PROGRAMMES_SENSIBLES` du
    verrou, `verrou.rs:1842-1852` : navigateurs, `msedgewebview2`, messageries, Signal, Beeper,
    applications du Store ; programme inconnu = sensible), de `toujours_demander_apps` et de
    `titres_messagerie` (réglages, `types.rs:1124`, `config.rs:396` : l'outil charge la
    configuration par `Config::load_or_default`, dans le dossier connu de Windows et dans celui de
    `%APPDATA%` s'il diffère, réunis : voir « Trous fermés en v1 ») ;
  - ou `categorie_du_cadre(cadre)` rend une catégorie (dialogue de paiement ou de suppression
    définitive, dans n'importe quel programme).

Hors de ces cas (dessin, programme métier connu et non sensible), le clic part sans question.

**La question est construite par Sooavoice seul**, à partir de ce qu'il lit au moment du geste,
jamais d'un texte venu de Claude (aucun argument de `pilote-souris` ne porte de description ; le
nom ou le texte de la fiche de capture n'est pas repris non plus) :
- le **programme** : nom de l'exécutable de la fenêtre, sans « .exe » (choix) ;
- le **texte voisin** : le nom de l'élément nommé le plus proche du point (texte, lien, bouton,
  en-tête), pris dans le voisinage relu à plat du contrôle 7 (plus proche ancêtre fenêtre ou
  dialogue), à 200 px physiques au plus (choix), coupé à 60 caractères ; s'il n'y en a pas :
  « aucun texte lisible autour ». Fonction pure `texte_voisin`, testée.

Question, mot pour mot : « Je dois cliquer sur un élément sans nom dans <programme>, près de
« <texte voisin> ». D'accord ? », ou « … dans <programme>, aucun texte lisible autour.
D'accord ? ». Même chemin que l'accord du verrou (voir « Accord vocal »), `resume` « élément sans
nom (pilote-souris) ». Après un oui : contrôle 10, comme pour un élément verrouillé. Limite écrite :
dans une page web, le texte voisin est celui de la page ; la question dit seulement où est
l'élément, pas ce qu'il fait, et c'est à Florent de juger.

Non, pas d'accord, silence ou délai dépassé : code 3, sortie mot pour mot : « refusé : accord non
donné pour un élément sans nom ; rien n'a été fait. Ne le fais par aucun autre moyen, ni par
Freefall, ni par clic par référence, ni par script, et dis-le à l'utilisateur. »

### Refus propres à la souris (code 3)

- **Double clic sur un élément verrouillé ou sans nom en contexte sensible** : « refusé : fais un
  clic simple ; rien n'a été fait », sans question (un seul oui ne doit pas couvrir deux clics).
- **Ouvrir ou lancer depuis l'Explorateur ou le bureau** (`explorer.exe`) : double clic, et clic
  sur une entrée de menu « Ouvrir », « Exécuter en tant qu'administrateur », « Open », « Run as… ».
  C'est une cohérence avec `pilote-fichier ouvrir` (qui refuse programmes et scripts), pas une
  protection de plus que Bash : Claude passe par `pilote-fichier ouvrir`. Limite écrite : le
  réglage « un seul clic pour ouvrir » n'est pas vu.
- **Clic droit qui collerait** : refusé dans un terminal (`foreground::is_terminal` : console,
  PuTTY…) ; et dans un éditeur connu (`Code.exe`, Cursor, JetBrains) ou sur un élément nommé
  « Terminal… », quand le presse-papiers contient un texte avec un saut de ligne. Le terminal
  intégré d'un éditeur n'est pas reconnu par `is_terminal` (`foreground.rs:61-62`), et un collage
  de plusieurs lignes y exécute des commandes que le hook ne voit pas. Limite écrite pour les
  autres programmes.
- **Accord non donné** : comme `cliquer` (`ui.rs:1163-1170`) ; pour un élément sans nom, la sortie
  ci-dessus.

Sortie de tous les autres codes 3, mot pour mot : « refusé : <motif> ; rien n'a été fait, ne le
fais par aucun autre moyen. »

### Freefall en cours (code 1)

Deux souris à la fois se contrediraient. Freefall tourne dans l'application
(`pilot/mod.rs:2206`) et peut être lancé par la voix sans `pilote-ordre` : c'est donc
**l'application** qui pose un témoin `work_dir\freefall.temoin` (son numéro de processus et celui
de la tâche) pendant que Freefall tourne, et l'enlève à la fin. La souris refuse tant qu'il est
vivant (code 1 : il suffit d'attendre).

### Accord vocal

Exactement le chemin de `pilote-ui cliquer` : `demander_accord` → `verrou_hook::accord_vocal` →
canal → l'application dit la question et attend un oui venu du micro. Un accord à la fois (témoin
du hook, `verrou_hook.rs:227-238`). Changements de `outils/mod.rs` : `question()` reçoit le verbe
du geste (aujourd'hui « Je dois cliquer sur » en dur, `:458`), `demander_accord` reçoit son
`resume` (aujourd'hui « (pilote-ui) » en dur, `:530`) : « geste de souris verrouillé
(pilote-souris) ». Pour un élément jugé par son porteur, la question dit le nom du porteur ; jamais
« « » ». Pour un élément sans nom, `question()` n'est pas appelée avec un nom vide : une fonction
pure à part, `question_sans_nom(programme, texte_voisin)`, rend la question décrite plus haut.
(Le double clic verrouillé ou sans nom étant refusé, le verbe sera « cliquer » ; le paramètre sert
à la phase 2.)

### Ce qui part ailleurs

L'outil ne parle à personne d'autre que l'application (canal, pour l'accord). Il n'écrit rien au
journal (règle des outils, `outils/mod.rs:13`) : la sortie, lue par Claude, porte les noms.

## Constat et sortie

Comme `pilote-ui cliquer`, la fonction pure `ui::constat` (`ui.rs:519`) sur des `Instantane` faits
à partir de la lecture à plat. Mais **limité** à ce qui coûte peu : l'élément visé (état, présence,
focus), les fenêtres du programme (surgissantes comprises), le titre, et la zone de pixels du point.
Pas de relecture de tout l'arbre.

Règle du témoin (`ui.rs:47-50` : un témoin plus court que l'observation fait passer un contenu qui
change lentement pour stable) :
- **témoins** : les deux lectures concordantes du contrôle 7, à 400 ms d'écart ;
- **premier regard**, 400 ms après le geste : toutes les preuves ;
- **second regard**, à 1 s, si rien n'est vu : seulement les preuves que rien d'autre ne produit
  (état ou disparition de l'élément, fenêtre du même programme apparue, focus). Jamais le contenu,
  le titre ou les pixels.

Preuves (code 0) selon le geste :
- `clic`, `double` : état ou disparition de l'élément, titre ou contenu s'ils ne bougeaient pas
  entre les témoins, fenêtre du même programme apparue, focus passé dans l'élément ; pour un point
  sans élément nommé : la zone de pixels du point a changé alors qu'elle était stable entre les
  témoins ;
- `droit` : une surgissante du même processus est apparue ; la sortie **liste ses entrées** (rôle,
  nom, 30 au plus, format de `pilote-ui lire`) ;
- `survol` : le curseur est au point ; ce qui est apparu est listé de même (30 au plus) ;
- `defiler` : la position (`ScrollPattern`) a changé, ou les éléments de la zone se sont déplacés.
  Sortie : `défilement : 40 % → 65 %`, `fin atteinte : oui/non`, et les éléments nommés entrés
  dans la vue (30 au plus).

Sinon « effet non constaté », avec les mêmes phrases que `cliquer` (« Le geste a pu agir quand
même : vérifier avant de recommencer. »).

Chaque sortie porte une ligne fixe, juste après la cible : `geste : non fait (<raison>)` ou
`geste : fait`. Elle sépare les deux sortes de code 1 : « non fait » se corrige et se relance sans
risque ; « fait » avec « effet non constaté » se relit avant de recommencer (une case cochée puis
décochée, un article ajouté deux fois).

Codes, identiques à `pilote-ui` : **0** fait et constaté ; **1** non fait (capture périmée ou
consommée, fenêtre bougée, premier plan pris par une autre fenêtre, point recouvert, Florent sur la
souris, Freefall ou autre souris en cours…) ou fait mais effet non constaté ; **2** ambigu,
introuvable, hors de la vue, capture sans fiche (candidats listés, rien n'a été fait) ; **3**
refusé (accord non donné, y compris pour un élément sans nom en fenêtre ou dialogue sensible, mot
de passe, double clic verrouillé ou sans nom en contexte sensible, ouvrir depuis l'Explorateur,
clic droit qui collerait, fenêtre de Sooavoice).

Exemple de sortie :

```
fenêtre : chrome.exe « Rapports - Mon outil »
cible : numéro de capture [12] de ecran-20261221-101502-118.png, (812, 344) dans l'image, écran (1834, 402)
geste : fait
sous le point : Image « » dans Bouton « » dans Lien « Exporter le rapport »
détail : fenêtre mise au premier plan, curseur remis en place
constaté :
  nouvelle fenêtre du programme : « Exporter le rapport »
durées : lecture 41 ms, premier plan 180 ms, geste 3 ms, constat 420 ms, total 1290 ms
```

## Changements de la consigne de Claude

Dans `src/pilot/consigne_claude.md`, texte proposé.

**Section « Paiement, suppression définitive, envoi incertain »**, puce des moyens permis :

> Fais ces gestes par un moyen que le verrou sait lire : un connecteur, un clic par référence dans
> Chrome (outils claude-in-chrome), une commande écrite en clair, `pilote-ui cliquer` ou
> `pilote-souris` (qui demandent l'accord eux-mêmes). Jamais par un script écrit puis lancé dans
> le même appel, par des frappes ou des clics simulés hors de ces outils, ni par Freefall :
> l'accord ne pourrait pas y être contrôlé. Si aucun moyen permis n'existe, dis-le.

**Section « Voir et agir dans une fenêtre »**, après « Cliquer sans souris » :

> - Choisir son geste. Dans Chrome avec ton extension : les outils claude-in-chrome (clic par
>   référence, double clic, clic droit, défilement) ; `pilote-souris` seulement pour un navigateur
>   sans l'extension ou hors de la page. Ailleurs : d'abord `pilote-ui cliquer` (sans souris,
>   l'utilisateur n'est pas dérangé). Prends `pilote-souris` quand `cliquer` ne peut pas (élément
>   sans motif d'action ; « effet non constaté » et, après relecture, l'état n'a pas changé), pour
>   un double clic, un clic droit, un survol, un défilement, et pour un élément sans nom.
> - Geste de souris sur un élément nommé : `"{exe}" pilote-souris <geste> <fenêtre> "<nom>"
>   [--role Bouton]`. Gestes : `clic`, `double`, `droit`, `survol`, `defiler --crans <n>` (négatif :
>   vers le haut). C'est un vrai geste : la fenêtre passe au premier plan et le curseur revient où
>   il était. `--sans-action` montre la cible et le verdict sans rien faire.
> - Menu et liste : après `droit`, la sortie liste les entrées du menu ; choisis-en une par
>   `pilote-souris clic <même fenêtre> "<entrée>"`. Une liste déroulante : ouvre-la par `cliquer`
>   (ou `pilote-souris clic`), puis choisis l'option par son nom dans la même fenêtre.
> - Élément sans nom : `"{exe}" pilote-ecran --reperes --fenetre <fenêtre>` donne une image où
>   chaque élément lisible porte un numéro de capture `[k]`, listé aussi en texte (ce n'est pas le
>   repère `#n` de `lire`). Désigne-le par `pilote-souris <geste> <fenêtre> --capture <image>
>   --numero <k>`. Pour un endroit sans numéro (dessin, image), `--point <x>,<y>` en pixels de cette
>   image. Une capture ne vaut que 60 secondes, tant que la fenêtre n'a pas bougé, et pour un seul
>   geste : après un geste ou un `defiler`, refais la capture.
> - Lis la ligne « geste : ». « non fait » (code 1) : corrige ce que dit la sortie et relance.
>   « fait » avec « effet non constaté » : le geste a pu agir, relis la fenêtre avant de
>   recommencer. « constaté » prouve que le geste a agi, pas que le but est atteint.
> - Sooavoice juge l'élément réellement sous le point : un envoi, un paiement ou une suppression
>   définitive demandent l'accord à voix haute. Un élément sans nom dans un navigateur, une
>   messagerie ou un dialogue de paiement ou de suppression aussi : Sooavoice pose lui-même la
>   question (programme et texte voisin qu'il lit) ; n'annonce pas, ne décris pas l'élément à sa
>   place. Tout code 3 (dont un non ou pas de réponse) : rien n'a été fait, ne le fais par aucun
>   autre moyen, ni par Freefall, ni par clic par référence, ni par script ; dis-le à
>   l'utilisateur. Jamais un champ mot de passe.
>   Pour ouvrir un fichier, `pilote-fichier ouvrir`, pas un double clic dans l'Explorateur.
> - Après un geste de souris ou de `pilote-ui` dans Chrome, fais une capture d'écran de l'onglet ou
>   `tabs_context_mcp`, puis relis-le (`find` ou `read_page`) avant tout clic par référence.
> - Jeux, vidéos et zones animées : la souris ne vise pas une zone qui bouge (code 1 à chaque fois).

**Section « Freefall »**, première phrase : « … seulement quand ni `pilote-ui` ni `pilote-souris`
ne peuvent agir (fenêtre illisible et rien de visible à désigner sur une capture, suite de gestes
dans un programme qui ne se laisse pas lire). **Jamais après un code 3 de `pilote-souris` ou de
`pilote-ui` sur le même élément.** »

Tests : `claude.rs:984` cherche aussi « pilote-souris », « --reperes », « ni par Freefall »,
« texte voisin » et « tabs_context_mcp » dans la consigne, et l'absence de « sans nom » suivi de
« est refusé » ; le test `ui.rs:1724` (texte de `pointer`) reste vrai.

## Rapidité

Pas de délai de voix ici (c'est la phase 2). Délais visés **par appel de l'outil**, de son
lancement à son code de sortie, sans accord, pour `clic` par nom :

| Étape | Visé (médiane) |
|---|---|
| démarrage du processus, configuration, choix de la fenêtre | ≤ 100 ms |
| lecture à plat par nom (ou fiche + contrôle de pixels) | ≤ 100 ms (premier appel dans un navigateur endormi : jusqu'à 2 s, à mesurer) |
| premier plan (`activate` et attente de stabilité) | 100 à 300 ms |
| deux lectures concordantes du point, qui servent aussi de témoins | 400 ms (attente fixe) + 2 × ≤ 30 ms |
| geste | ≤ 10 ms |
| constat (premier regard) | 400 ms, puis un second regard à 1 s si rien n'est vu |
| **total** | **≈ 1,3 s** (95e centile ≤ 2,5 s) |

`survol` ≈ 1,0 s sans le constat long ; `defiler` par `ScrollPattern` ≈ 0,6 s.
`pilote-ecran --reperes` (capture, lecture à plat, recherche des points, dessin, fiche) : visé
≤ 600 ms. `pilote-ui cliquer` attend aujourd'hui 1,5 s + 0,6 s (+ 0,9 s) en plus de deux parcours
complets : la souris doit être plus rapide que lui sur le même bouton. Le temps du modèle entre
deux appels (plusieurs secondes) reste le plus gros : un geste par appel, et une sortie de `droit`
et de `survol` qui liste ce qui est apparu, évitent un aller-retour.

Mesure : la dernière ligne « durées : lecture, premier plan, geste, constat, total » de chaque
sortie (en millisecondes, jamais de nom). Un essai (`#[ignore]`) fait 20 gestes sur la page
d'essai et rapporte médiane et 95e centile ; les chiffres réels vont dans `docs/MESURES.md`. Aucun
chiffre n'est encore mesuré : ceux du tableau sont des objectifs.

## Architecture

v1 petite : pas de refonte de `ui.rs`, pas de trait `Bureau` (ils servent à la phase 2, qui doit
agir sans rien imprimer).

- `mod uia` (`ui.rs:598`) reste en place, rendu visible dans `outils` (`pub(super)`) ; il gagne
  `Session::ouvrir_bornee()`, la lecture à plat en vue brute avec ses surgissantes, un
  `RawViewWalker`, et `est_sous_le_point` paramétré par le marcheur, le nombre de niveaux et la
  liste des inertes (4, `ControlViewWalker` et la liste actuelle pour `pilote-ui` : inchangé).
- `fenetre()` (`ui.rs:961-995`) est appelée telle quelle : elle imprime et rend un code, comme la
  nouvelle commande.
- `src/win/souris.rs` : `geste`, `absolu`, `bouton_principal`, tirés de `clic_souris` ; `pointer`
  les appelle (`geste_sans_verrou`) avec le retour du curseur.
- `src/pilot/outils/souris/` : `mod.rs` (la sous-commande : arguments, sortie, codes),
  `cherche.rs` (visibilité, correspondance par nom, ordre de lecture, `contexte_plat`, pur),
  `surete.rs` (refus propres à la souris, puis `geste_verrouille_dans`, pur), `capture.rs` (fiche,
  conversion, validité, grille d'empreintes, pur).
- `ecran.rs` gagne `--reperes` (lecture à plat, points visés, dessin des numéros et de la règle,
  fiche, `taille_reduite` à deux bornes, purge des fiches).
- `main.rs` : `Cmd::PiloteSouris` à côté de `PiloteUi` (`main.rs:114`, `:505`).
- Modifiés aussi : `outils/mod.rs` (arguments clap, `question` avec le verbe, `demander_accord`
  avec son `resume`), `verrou.rs` et `verrou_hook.rs` (« Ce que le verrou doit gagner »),
  `pilot/mod.rs` (témoin Freefall posé par l'application), `consigne_claude.md`,
  `docs/UTILISATION.md`, `docs/MESURES.md`.
- COM : `Com::init` en multifil (`arrange/tabs.rs:33-38`) convient à un client UI Automation sans
  fenêtre. Aucune caisse ni fonctionnalité `windows` nouvelle (`Win32_UI_Accessibility`,
  `Win32_UI_Input_KeyboardAndMouse`, `Win32_Graphics_Gdi`, `Win32_Graphics_Dwm`,
  `Win32_UI_HiDpi`, `Win32_System_Threading` sont déjà dans `Cargo.toml`).

## Lots de construction

Chacun testé seul, suite complète verte à la fin de chaque lot, un commit par lot.

1. **Gestes** : `src/win/souris.rs` (clic, double, droit, survol, molette, retour du curseur
   toujours sauf survol, relâchement de secours, mutex) ; tests purs de `absolu` et des boutons ; `pointer`
   l'appelle ; `pilote-ui` inchangé.
   - Fait : `geste(x, y, Geste, remettre_curseur) -> Result<Envoye, String>`. Avec
     `remettre_curseur` vrai, le curseur revient 60 ms après le geste (`pointer`, comme avant) ;
     faux, il revient par `Envoye::remettre()` après le constat, ou à la destruction de `Envoye`
     (même sur une erreur ou un panic). `Geste::Molette(n)` : n positif vers le bas, borné à
     −15..=15 sans zéro dans `souris.rs` même. Le `ScrollPattern`, le réglage
     `MouseWheelRouting` et le premier plan restent à l'appelant (lots 3 et 4).
   - Mutex : `Local\sooavoice-souris` est pris **par `geste` lui-même** (mutex Windows récursif :
     `pilote-souris` pourra le prendre pour toute la commande par `souris::Verrou`, et `geste` le
     reprendra sans se bloquer) et tenu jusqu'au retour du curseur. `geste` refuse aussi quand
     une touche Ctrl, Alt, Maj ou Win est enfoncée (le clic deviendrait un Ctrl+clic ou un
     Maj+clic, hors v1). Une attente du mutex en échec est dite « mutex de la souris
     indisponible », pas « commande en cours ».
   - `pilote-ui pointer` appelle `geste_sans_verrou` : ni mutex, ni contrôle des touches, donc
     exactement son comportement d'avant (messages compris). Le protéger aussi par le mutex est
     une question laissée à Florent (changement visible de `pilote-ui`).
   - Sur un refus de Windows, le curseur est remis, survol compris. `Envoye::curseur_laisse()` ne
     vaut vrai que pour un survol.
2. **Verrou** : oubli des onglets (fonction partagée + secours du hook), `ACTIVATIONS`, test
   « libre », fiches réservées, `MOTIF_AVEUGLE` ; tests dans `verrou.rs` et `verrou_hook.rs`. Avant
   tout geste réel de Claude.
   - Fait (a) : `verrou_hook::oublier_les_onglets()` vide l'état des onglets de toutes les
     conversations (même fichier, même attente de 3 s que le hook ; fichier absent : rien à
     écrire, rien créé). `outils::oublier_les_onglets()` l'appelle et, en échec, écrit « échec :
     état du navigateur non mis à jour (…) ; rien n'a été fait » (code 1). `pilote-ui cliquer`
     (juste avant `actionner`), `pointer` (juste avant le clic) et `ecrire` (juste avant
     l'écriture) l'appellent ; `pilote-souris` l'appellera (lot 3). Ils oublient **de nouveau
     après le constat** (`outils::oublier_les_onglets_apres`) : un `tabs_context_mcp` lancé en
     parallèle, arrivé entre le premier oubli et la fin de la navigation, aurait noté l'ancienne
     page. Un échec de ce second oubli est dit (« attention : … relève les onglets ») sans
     changer le code de sortie, puisque le geste a eu lieu. Limite : une navigation plus lente
     que le constat (au-delà de quelques centaines de millisecondes) et un relevé fait entre la
     fin du constat et son arrivée laissent encore l'ancien hôte noté.
   - Fait (b) : en `PreToolUse`, une commande (`command`, `cmd`, `script`) ou un script lu pour
     le classement (le disque du classement est observé au passage) qui lance un vrai geste de
     `pilote-souris`, `pilote-ui` ou `pilote-ordre` (`verrou_hook::lance_le_pilote` : seules les
     lectures de `pilote-ui` exclues, comme au point 2(b) ; toute mention de `pilote-ordre` ou de
     `pilote-souris`, `--sans-action` compris, comme à 0a4bf15) fait oublier les
     onglets de la conversation, dans les branches
     Libre et Accordé, avant l'engagement ; écriture impossible : `panne()`. Un appel refusé
     n'oublie rien (rien ne part).
   - Fait : `ACTIVATIONS_DU_PILOTE` (`pilote-souris`, `pilote-ordre` sous toute forme :
     Freefall, « ouvre <site> », rangement des fenêtres) et `active_par_le_pilote`, qui ajoute
     `pilote-ui` avec `pointer` et `pilote-fichier` avec `ouvrir` (la page s'ouvre devant,
     souvent dans le navigateur), à part d'`ACTIVATIONS` pour qu'aucune cible lisible (`Get-Process`,
     `AppActivate('…')`) ne les excuse ; vu dans la commande entière et transmis aux scripts et
     sous-commandes qu'elle lance (`… pilote-souris … && python frappe.py` est refusé).
     `pilote-ui cliquer` reste hors de la liste (il ne prend pas le premier plan).
   - Fait : fiches réservées par le motif `ecran-*.json` sous `%TEMP%\sooavoice-pilote-ecran`
     (`ecran::FICHES`), pour chaque forme du dossier temporaire ; un joker de la commande qui peut
     couvrir une fiche (`*`, `ecran-2*`, `*.js?n`) est refusé (croisement de deux motifs) ; du
     code qui nomme le dossier et « .json » aussi. Le dossier lui-même, désigné en entier, est
     traité comme une fiche sauf pour le lister (`ls`, `Get-ChildItem`, `Glob`) : y copier,
     y déplacer, y extraire (`cp`, `mv`, `Copy-Item`, `tar -C`, `unzip -d`) ou y chercher
     (`grep -r`, `rg`, `Grep`) est refusé, et un listage du dossier en tête d'un tube ne peut
     être suivi que d'un tri ou d'un filtre des noms (`Get-ChildItem … | Get-Content`,
     `ls … | xargs cat` refusés). Un joker de plus de 128 caractères (étoiles fusionnées
     d'abord) est tenu pour couvrir tout nom. PNG, dossier listé et `ls` du dossier : libres.
     Limite : une recherche récursive lancée d'un dossier parent (`grep -r x "$TEMP"`) lit les
     fiches, comme elle lirait les autres fichiers du verrou depuis un parent non protégé. D'où,
     **au lot 5** (choix) : `pilote-ecran --reperes` garde l'empreinte SHA-256 de chaque fiche
     dans `%LOCALAPPDATA%\Sooavoice\pilote` (protégé), et `pilote-souris --capture` refuse
     (code 2) une fiche dont l'empreinte manque ou diffère : une fiche écrite par la conversation
     ne sert à rien.
   - Fait : `MOTIF_AVEUGLE` nomme `pilote-souris` (« seul dans son appel »), sans « sans nom ».
     Il renvoie vers une sous-commande qui n'existe qu'à partir du lot 3 : **les lots 2 et 3 se
     valident et se livrent ensemble** (jamais le lot 2 seul), sinon Claude, refusé, suivrait le
     motif et prendrait une erreur de clap (code 2).
   - Écart : le contrat dit qu'une lecture de contenu (`read_page`, `find`) ne remet pas un onglet
     en état connu. Ce n'était vrai que pour `incertaine` : sur un onglet oublié ou jamais vu, une
     telle lecture créait l'onglet avec un hôte vide, et un clic par référence sur un lien neutre
     y passait libre (« Envoyer » y demandait l'accord). Choix le plus sûr, conforme au contrat :
     une réponse d'un outil de contenu (`read_page`, `find`, `get_page_text`…) ne situe jamais
     un onglet oublié ou jamais vu, même si elle porte un « Tab Context » (le texte de la page
     peut imiter la ligne d'un site d'assistant, et rien de plus strict ne serait gardé) ; elle
     peut seulement durcir un onglet déjà connu. `noter` ne retient les références que d'un
     onglet déjà connu. Testé (`geste_hors_du_navigateur_oublie_les_onglets`) : vrai contexte,
     contexte imité par la page, les deux laissent l'onglet oublié.
   - Écart (outillage) : la commande de test imposée ne passe pas `--` à cargo (PowerShell
     `-File` le prend pour lui) ; le filtre s'écrit sans `--` (`… --bins verrou`).
   - Limite : un geste de Sooavoice écrit seulement dans un script (`bash clic.sh`) et une frappe
     simulée écrite hors de ce script, dans le même appel, ne sont pas rapprochés par le verrou
     (la frappe est jugée sur le premier plan relevé avant la commande, comme avant). Le geste et
     la frappe écrits dans la commande, ou la frappe dans un script qu'elle lance, sont refusés.
3. **`pilote-souris clic|double|droit` par nom** : lecture à plat bornée avec surgissantes,
   correspondance, contrôles de sûreté (dont 1 s de calme, renoncement à 3 s), refus propres,
   verrou des gestes et accord, accord pour un élément sans nom (`texte_voisin`,
   `question_sans_nom`), constat,
   ligne « geste : », `--sans-action`, témoin Freefall de l'application ; essais réels 1 à 3 ;
   consigne pour ces gestes.
   - Fait : `src/pilot/outils/souris/` (`mod.rs` sous-commande, sortie et codes ; `cherche.rs`
     correspondance, visibilité, ordre de lecture, `contexte_plat`, `texte_voisin` ; `surete.rs`
     refus propres, verrou, `question_sans_nom`, calme, premier plan, point, constat limité ;
     `lecture.rs` lecture à plat en vue brute avec surgissantes, chaîne sous le point par
     `RawViewWalker` (10 niveaux), voisinage), `Session::ouvrir_bornee` dans `ui.rs`,
     `Cmd::PiloteSouris`, `question` avec son verbe, `demander_accord` avec son `resume`,
     témoin `freefall.temoin` (`freefall::Temoin`, posé au lancement de la tâche, enlevé à la
     destruction de la tâche, donc aussi après un arrêt ou une panique rattrapée), consigne des
     gestes `clic`, `double`, `droit`. Essai réel fait : seulement `--sans-action` (lecture) ; les
     essais réels 1 à 3 qui cliquent restent à faire avec Florent.
   - Écart (relecture du lot 3) : la cible désignée par son nom ne compte parmi les porteurs que
     si elle est actionnable ou d'un rôle porteur (bouton, lien, élément, option, onglet, menu,
     nœud, case). Un conteneur nommé (document, groupe, volet) ne prête pas son nom à l'icône sans
     nom de son centre : son nom va au cadre, et l'élément est jugé « sans nom ».
   - Écart : catégorie dite au canal pour un élément sans nom : celle du dialogue
     (`categorie_du_cadre`), sinon « envoi » (le canal n'en connaît que trois).
   - Écart : le contrôle 3 (calme) est fait juste avant la mise au premier plan, après la
     lecture de la cible (qui peut durer 2 s dans un navigateur endormi) : plus près du geste.
     La mise au premier plan est sautée si la fenêtre, ou une de ses surgissantes, est déjà
     devant : l'activer fermerait le menu ouvert par `droit`.
   - Écart : fenêtre réduite (`que_faire_si_reduite`). Seuls `clic`, `double` et `droit` par le
     nom l'affichent (sans l'activer), pour la lire : après un contrôle 3 avancé (le calme, refait
     ensuite avant la mise au premier plan), et jamais pour une fenêtre sensible
     (`toujours_demander_apps`, `titres_messagerie` : code 1, l'utilisateur l'affiche), ni pour
     `survol`, `defiler`, un essai à blanc ou une capture. Si le geste n'a pas lieu (code 1, 2 ou
     3 : refus, ambiguïté, accord non donné, échec avant l'envoi), elle est réduite de nouveau à la
     sortie (« fenêtre réduite de nouveau ») : les lignes « Rien n'a été fait » restent vraies.
     Le premier plan d'avant l'affichage est retenu ; après la remise en réduction
     (SW_SHOWMINNOACTIVE, qui ne passe pas l'activation à une autre fenêtre), s'il est resté à la
     fenêtre réduite (activée par le contrôle 5) ou à aucune, il est rendu à la fenêtre d'avant
     par `arrange::win::activate` (une fenêtre prise entre-temps par l'utilisateur n'est pas
     reprise), puis relu : « rendue comme avant » seulement s'il est celui d'avant ; sinon la sortie
     dit qu'elle a encore le premier plan (le clavier peut aller à la fenêtre réduite) ou qu'il est
     ailleurs ; si le premier plan d'avant n'a pas pu être lu, rien n'est rendu et la sortie le dit.
     En dernier recours, `arrange::win::activate` émet une frappe synthétique d'une touche sans
     affectation (0xE8, `SendInput`) pour obtenir le droit de prendre le premier plan : elle peut
     donc partir sur un chemin qui dit « Rien n'a été fait » (aucune application connue n'y réagit ;
     ce n'est pas un geste sur la fenêtre visée). **À vérifier en réel** : la sémantique de SW_SHOWMINNOACTIVE sur une fenêtre active,
     et le retour du focus clavier. Le placement est lu avant l'affichage : une fenêtre réduite depuis
     l'état agrandi, affichée en taille normale par SW_SHOWNOACTIVATE (aucun affichage agrandi
     n'existe sans activation), le dit ; remise en réduction, elle reçoit
     `WPF_RESTORETOMAXIMIZED` (SetWindowPlacement) pour se rouvrir agrandie, puis son placement est
     relu (`arrange::win::Reduction`) : « elle se rouvrira agrandie » et « rendue comme avant » ne
     sont dits que si le placement relu le dit ; sinon « attention : … se rouvrira en taille
     normale » (ou placement illisible). L'affichage ne le promet pas d'avance. Une fenêtre qui n'a
     pas pu être affichée (ou pas retrouvée ensuite) ne reçoit jamais « affichée le temps de la
     lecture » : la sortie dit « fenêtre toujours réduite : elle n'a pas pu être affichée pour la
     lecture ». Si le geste part, elle reste en taille normale (à vérifier en réel aussi). Sur des homonymes, le conseil ne renvoie
     plus directement à `pilote-ecran --reperes` (qui refuse une fenêtre réduite) : il dit de la
     faire afficher d'abord par l'utilisateur.
   - Écart : constat par les pixels (`--point` sans nom) : aucune preuve par les pixels dès qu'une
     infobulle est à l'écran dans le témoin, l'instantané d'avant ou celui d'après
     (`ui::infobulle_en_jeu`) : apparue, ou déjà là et fermée par le clic ou son délai. Une
     surgissante dont la racine est un volet, une fenêtre ou un élément personnalisé avec une
     infobulle en enfant direct est tenue pour une infobulle (`ui::type_d_infobulle`). Une
     surgissante dont le type UI Automation est illisible (`type_de_fenetre` en échec : délai,
     fenêtre fugace) est dite « fenêtre surgissante inconnue » et n'est jamais une preuve, à
     l'apparition comme à la fermeture (`souris::surgissante_vue`) : dans le doute, pas de preuve.
     Une fenêtre titrée du programme actionné (hors la fenêtre visée) a aussi son type lu : une
     infobulle portée par une fenêtre titrée (WinUI « PopupHost », Qt, Java) n'est pas une preuve
     (`souris::titree_infobulle`). Type illisible pour une fenêtre titrée : jugée par sa classe
     seule, comme avant ; ce n'est pas un trou de sûreté (une preuve en trop rend « constaté », ne
     fait aucun geste et n'ouvre aucun verrou), alors que tenir pour infobulle un vrai dialogue au
     type illisible rendrait « sans effet » et pousserait à refaire un geste déjà fait.
     Les pixels d'après sont capturés avant la liste des fenêtres de l'instantané d'après : une
     infobulle qui change la zone est déjà dans cette liste.
   - Écart : `fenetre()` de `ui.rs` n'est pas appelée telle quelle : `pilote-souris` en a sa copie
     (mêmes contrôles) pour imprimer les textes de refus mot pour mot et la ligne « geste : »
     juste après la cible ; la sortie entière est imprimée à la fin de la commande.
   - Écart : voisinage du cadre et du texte voisin : les noms visibles lus à plat sous le plus
     proche ancêtre fenêtre (sinon toute la fenêtre), tous lus (20 000 au plus) puis triés par
     distance, dont les 80 plus proches du point, tous rôles, sans limite de distance (le cadre de
     0a4bf15, rétabli), vont au cadre. Lecture en échec ou trop grande :
     code 1, aucun geste (le verrou ne juge pas sur un voisinage vide ou coupé).
   - Écart : la dernière lecture du point (premier plan, point, élément, rectangle exact, à 8 px
     après un oui) est faite après l'instantané d'avant, l'oubli des onglets et une nouvelle
     lecture du témoin Freefall : rien ne sépare plus la lecture jugée du geste. Un geste que
     Windows ne prend qu'en partie après un appui de bouton est dit « geste : fait (en partie) »,
     code 1. Le témoin Freefall est posé avant le lancement de la tâche ; il est cherché dans le
     dossier connu de Windows et dans celui de `%LOCALAPPDATA%` s'il diffère (un vivant suffit) ;
     aucun dossier trouvé : tenu pour « Freefall en cours ».
   - Écart : `--sans-action` rend 0 quand le geste demanderait l'accord (il serait permis après un
     oui), 3 s'il serait refusé. Sans premier plan, si la fenêtre est recouverte au point, le
     verdict est donné sur la cible seule et la sortie le dit.
   - Écart : presse-papiers illisible, ou texte qui contient un saut de ligne même final, pour le
     clic droit dans un éditeur : tenu pour « plusieurs lignes » (une ligne finie par un saut de
     ligne s'exécute aussi dans un terminal). Témoin Freefall illisible : vivant pendant 10 min ;
     processus du témoin inaccessible : vivant.
   - Pas fait en lot 3 : le filtre « centre dans le `Document` ou la barre » d'un navigateur (seuls
     la fenêtre, ses surgissantes et l'écran comptent) ; `est_sous_le_point` paramétré (la souris
     lit sa propre chaîne, `pilote-ui` est inchangé) ; la zone de pixels du constat (lot 6) ;
     `survol`, `defiler`, `--capture`, `--numero`, `--point` et leur consigne (lots 4 à 6) : le
     conseil « hors de la vue » renvoie pour l'instant à un défilement par un autre moyen ;
     `docs/UTILISATION.md` et `docs/MESURES.md` (lot 7).
   - Limite : `GetLastInputInfo` compte aussi les saisies injectées par d'autres programmes (dictée
     de Sooavoice comprise) : elles retardent ou font renoncer au geste, jamais l'inverse.
4. **`survol` et `defiler`** : `ScrollPattern` d'abord, molette selon le réglage, sorties
   « défilement » et « apparus ».
   - Fait : `GesteSouris::Survol` et `Defiler`, `--crans` (`SourisArgs`, nom devenu facultatif ;
     `valider` : nom exigé sauf pour `defiler`, `--crans` pour `defiler` seul, de −15 à 15 sans zéro,
     sinon code 2). `survol` suit le chemin de `clic` (fenêtre, session, calme, premier plan,
     point, deux lectures concordantes, onglets oubliés, dernière lecture) sans verdict à valider
     (`surete::juger` : libre, sauf mot de passe) ; le curseur reste sur l'élément, la sortie le
     dit ; preuve : le curseur sur le point ; « apparu : » liste les entrées des menus du programme
     apparus et les éléments nommés nouveaux de la fenêtre (lecture entière avant et après), 30 au
     plus. `defiler` (`souris/defile.rs`, pur, et `defiler` dans `souris/mod.rs`) : zones lues par
     une lecture à plat conditionnée sur `IsScrollPatternAvailable` (courte quelle que soit la
     page), zone choisie par `choisir_zone`, `ScrollPattern` d'abord (`Session::faire_defiler`, 3
     petits pas par cran (choix), sans souris ni premier plan), sinon la molette au point
     (`win::souris::geste`, `Molette(n)`), avec premier plan si `MouseWheelRouting` n'est pas 2
     (« sous le curseur ») ou est illisible (choix), point à la fenêtre et dernière lecture du point
     juste avant le geste, curseur remis après le constat. Sortie : `zone :`, `défilement : 40 % →
     65 %`, `fin atteinte : oui/non` (« inconnue » sans position lisible), `entrés dans la vue :`
     (30 au plus), `constaté :`. Le conseil « hors de la vue » renvoie maintenant à
     `pilote-souris defiler <fenêtre> --crans 3`. Consigne : `survol`, `defiler`. Essai réel fait :
     seulement `defiler … --sans-action` (lecture, Chrome : Document trouvé, position lue).
   - Écart : la zone d'une cible nommée est choisie par la géométrie, pas par les ancêtres : la
     plus petite zone qui défile verticalement et contient le centre de la cible (elle-même si elle
     défile). Sans cible : dans un navigateur le plus grand document, sinon la plus petite zone qui
     contient le centre de la partie visible de la fenêtre. Une zone compte si elle touche la vue
     (une liste plus haute que la fenêtre a son centre hors de la vue). Aucune : la molette.
   - Écart (sûreté) : la molette n'est jamais envoyée quand, entre l'élément sous le point et la
     cible comprise (toute la chaîne sans cible), se trouve une liste déroulante (50003), un champ
     numérique (50016) ou un curseur de réglage (50015) : la molette y changerait la valeur au lieu
     de faire défiler (une option de livraison, une quantité). Code 1 « geste : non fait », conseil :
     désigner la zone par son nom. Si la cible nommée n'est pas sous le point : code 1 « quelque
     chose cache la zone ». Le défilement par `ScrollPattern` ne touche aucune valeur.
   - Écart : le contrôle 3 (1 s de calme, renoncement à 3 s) vaut aussi pour le défilement par
     l'accessibilité, qui ne touche pas à la souris : la page bougerait sous les yeux de
     l'utilisateur pendant qu'il s'en sert (choix le plus sûr, décision de Florent appliquée à tous
     les gestes). Survol sur un champ mot de passe : code 3, comme `clic` (contrôle 8).
     `defiler` ne fait pas ce contrôle (ni par l'accessibilité ni par la molette) : il ne valide
     rien et ne change aucune valeur, la molette sur un champ mot de passe ne fait que défiler.
   - Écart : zone déjà au bout dans le sens demandé (position ≥ 99,5 % vers le bas, ≤ 0,5 % vers le
     haut) : rien n'est fait, `geste : non fait (fin atteinte)`, code 1. `ScrollPattern` refusé dès
     le premier pas : la molette est essayée à la place (rien n'avait bougé) ; arrêté après
     quelques pas : `geste : fait (en partie)`, code 1.
   - Écart (constat) : témoin = éléments nommés de la zone et position `ScrollPattern`, lus juste
     après le calme ; « avant » = relecture des éléments au moins 400 ms après le témoin (règle du
     témoin), puis position relue juste avant le geste (zone arrivée au bout pendant le calme :
     `geste : non fait (fin atteinte)`). Le défilement vise donc ≈ 1 s, et non 0,6 s. Preuves au
     premier regard (400 ms) : position changée d'au moins 0,5 %, si elle ne bougeait pas déjà
     entre le témoin et « avant » ; éléments nommés uniques et immobiles entre témoin et « avant »
     qui ont bougé ; ou, zone immobile avant le geste, éléments entrés dans la vue (liste
     virtuelle). Position lisible et inchangée : les éléments entrés ne prouvent rien (une heure
     « il y a 2 min » devenue « 3 min »), et, par l'accessibilité, les éléments déplacés non plus
     (la zone lue est celle qui a reçu l'ordre) ; par la molette, ils comptent encore (une liste
     intérieure a pu défiler sans changer la position de la zone). Second regard (à 1 s) : la
     position seule, jamais le contenu.
   - Écart : `--sans-action` de `defiler` dit la zone, la position, le moyen (accessibilité ou
     molette, et si la fenêtre passerait devant) ; code 0, ou 1 si la molette, seul moyen (aucune
     zone accessible), tomberait sur une valeur. Avec une zone accessible : code 0, et la sortie
     dit aussi ce que la molette toucherait si l'accessibilité refusait dès le premier pas
     (« si la molette servait : … », valeur sous le point comprise).
   - Pas fait en lot 4 : `survol` et `defiler` par `--capture`/`--numero`/`--point` (lots 5 et 6) ;
     la consommation de la fiche de capture par un geste ou un `defiler` (lot 5) ; les essais réels
     qui défilent ou survolent (essai 2 : molette avec et sans « défiler les fenêtres inactives »,
     page d'essai : menu au survol) restent à faire avec Florent ; le nombre de pas par cran est à
     régler par l'essai ; `docs/UTILISATION.md` et `docs/MESURES.md` (lot 7).
   - Écart (outillage) : comme au lot 2, le filtre de tests s'écrit sans `--` (`… --bins souris`).
5. **`pilote-ecran --reperes` et `--numero`** : points visés, étiquettes hors du cadre, fiche,
   validité, fiche consommée, DPI de la fenêtre, purge.
   - Fait : `src/pilot/outils/reperes.rs` (`--reperes`, qui exige `--fenetre` : capture, lecture à
     plat en vue brute avec surgissantes, points qui touchent vraiment l'élément par
     `Session::touche`, dessin pur des cadres, traits et étiquettes, liste en texte, fiche) et
     `src/pilot/outils/souris/capture.rs` (pur : fiche `Fiche`/`Numero` en JSON, version 1,
     `image_vers_ecran`/`ecran_vers_image`, `decider_methode`, `charger_fiche`, empreinte SHA-256,
     instants des gestes, `validite`, `rang_du_numero`, `numerotables`, `points_d_essai`,
     `numeroter`, `placer_etiquettes`, chiffres 3×5). `pilote-souris <geste> <fenêtre> --capture
     <image> --numero <k>` pour `clic`, `double`, `droit`, `survol` et `defiler` (zone désignée par
     son numéro, molette au point gardé), `--sans-action` compris ; ensuite le chemin de la cible par
     nom (calme, premier plan, deux lectures concordantes, verrou, accord, dernière lecture). Purge
     des `ecran-*.json` et des empreintes au même âge que les PNG. Consigne : « Élément sans nom ».
     Lectures UI Automation ajoutées dans `lecture.rs` : `touche`, `chaine_au_point`,
     `identifiant` (`GetRuntimeId`).
   - Écart : l'empreinte SHA-256 de chaque fiche **et** l'instant du dernier geste par fenêtre sont
     gardés dans `%LOCALAPPDATA%\Sooavoice\pilote\captures` (protégé par le verrou, test dans
     `verrou.rs`), pas « à côté des fiches » : dans `%TEMP%`, la conversation pourrait effacer
     l'instant d'un geste et rendre valable une fiche consommée. L'instant est noté **juste avant**
     tout geste de `pilote-souris` dans la fenêtre (par nom compris, survol et `defiler` compris),
     pas après : un geste tenté consomme aussi la fiche ; écriture impossible : code 1, aucun geste.
   - Écart : l'échelle de l'écran est lue par `GetDpiForMonitor` (DPI effectif) et non par
     `GetDpiForWindow`, qui rend 96 pour une fenêtre sans DPI quelle que soit l'échelle. Fenêtre non
     PerMonitor sur un écran mis à l'échelle et pas au premier plan : capture de sa zone à l'écran
     (méthode `ecran-repli`), fiche marquée `point_interdit` ; les parties recouvertes n'ont pas de
     numéro (leur point ne touche pas l'élément). Le refus de `--point` lui-même vient au lot 6.
   - Écart : la zone de l'image est la partie visible de la fenêtre ; les éléments d'une
     surgissante qui en déborde ne sont numérotés que dans la zone (les entrées d'un menu se visent
     par leur nom).
   - Écart : par numéro, l'élément est relu au point gardé **avant** le premier plan (contrat) ; si
     une autre fenêtre couvre ce point à ce moment : code 1 « quelque chose cache l'élément », rien
     n'est fait (l'élément n'est jamais jugé sur ce qui le recouvre). Ensuite, mêmes contrôles 5 à
     10 que par nom, sur l'élément relu (jamais sur le nom de la fiche).
   - Écart : la fenêtre dite doit correspondre à celle de la fiche par `choisir_fenetre` appliqué à
     elle seule : « active » ne lui correspond que si elle est au premier plan (sinon code 2 « pas
     la fenêtre de la capture »). `--role` est refusé avec `--capture` (clap), `--numero 0` aussi.
   - Écart (choix) : `--reperes` prend le mutex de la souris (pas de capture pendant un geste :
     code 1) ; recherche des points bornée à 4 s (au-delà : « numérotés en partie ») ; ne sont pas
     numérotés le document, la fenêtre, le décor, un conteneur de plus du quart de la zone, un texte,
     une image ou un élément personnalisé sans motif d'action contenu dans un actionnable numéroté
     (on vise le porteur), un second élément au même rectangle, et un élément dont l'étiquette ne
     trouve aucune place (les autres sont alors renumérotés) ; « petit » = 48 px de côté au plus.
     Chaque ligne de la liste donne aussi le point dans l'image, élément nommé compris.
   - Écart (relecture du lot 5) : méthode « écran » aussi quand un menu ou une liste de la fenêtre
     tient le premier plan ; avec le dessin (`PrintWindow`), les entrées des surgissantes ne sont pas
     numérotées (elles ne sont pas dans l'image ; la sortie le dit). `pilote-ui cliquer`, `pointer` et
     `ecrire` notent aussi l'instant du geste (captures de la fenêtre consommées ; échec : code 1,
     rien n'est fait). La validité de la capture est relue après l'attente du calme. Ordre de
     lecture par rangées (haut à 8 px au plus du premier élément de la rangée). Une étiquette évite
     d'abord les autres cadres (sauf ceux qui contiennent le sien), et n'en couvre un qu'en dernier
     recours. Un inerte contenu dans un actionnable ne s'efface que si celui-ci reçoit un numéro.
     Le dossier des empreintes et des gestes est pris par `SHGetKnownFolderPath` (LocalAppData), pas
     par `%LOCALAPPDATA%` : une commande lancée avec d'autres variables ne le déplace pas.
   - Pas fait en lot 5 : la règle graduée, la grille d'empreintes, la comparaison de pixels et la
     réduction à deux bornes (lot 6, avec `--point` ; l'image est réduite comme avant, côté de
     2560 px) ; essais réels : aucun (`pilote-ecran --reperes` écrit dans `%TEMP%` et dans
     `%LOCALAPPDATA%\Sooavoice`, hors de l'arbre de travail permis à ce lot) : l'essai 1
     (`--reperes` et `--numero … --sans-action` sur des fenêtres ouvertes, durée de la recherche
     des points, lisibilité des chiffres) reste à faire ; `docs/UTILISATION.md`, `docs/MESURES.md`
     (lot 7).
6. **`--point`** : grille d'empreintes, même méthode de capture, réduction à deux bornes ; essai de
   précision 4.
   - Fait : `pilote-souris <geste> <fenêtre> --capture <image> --point <x>,<y>` pour `clic`,
     `double`, `droit`, `survol` et `defiler` (zone sous le point, molette au point), `--sans-action`
     compris (`SourisArgs::point`, groupe clap « visee » : `--numero` ou `--point`, un seul ; `x,y`
     mal écrit ou hors de l'image : code 2). Fiche en version 2 avec sa `Grille` (luminance moyenne
     0,299 R + 0,587 V + 0,114 B par bloc de 16×16 px de l'image physique non réduite et non annotée,
     en hexadécimal ; une fiche du lot 5 est refusée). Avant le premier plan, et de nouveau après le
     calme : âge, fiche consommée, fenêtre, puis la zone de blocs qui couvre 64×64 px autour du point
     est recapturée par la méthode de la fiche (`PrintWindow` rogné comme à la capture, ou l'écran) et
     comparée (écart moyen ≤ 6, aucun bloc > 24) ; sinon code 1 « la zone a changé depuis la capture ».
     Fiche `point_interdit` : code 1 « fenêtre mise à l'échelle par Windows : passe-la devant et refais
     la capture ». La cible est ce que Windows voit au point (`chaine_au_point`), point à la fenêtre
     exigé (code 1 sinon), puis le chemin du numéro (calme, premier plan, deux lectures concordantes,
     verrou, accord, dernière lecture, geste, constat). `--reperes` : image réduite par
     `ecran::taille_reduite_deux_bornes` (règle de référence de la documentation des images de
     l'API, côté arrondi à 28 px et cases de 28×28 px), règle bleue tous les 100 px de l'image sur les
     bords (valeurs en haut et à gauche, sous les numéros), ligne « point : … coordonnées en pixels de
     cette image (W×H) ». Consigne : `--point`. Tests purs : réduction (exemples de la
     documentation), grille, blocs alignés ou non, bord, seuils, zone changée, bruit, image rognée,
     capture refusée, point hors image, point interdit, conteneur sous le point, preuve par les
     pixels, règle, arguments.
   - Écart (choix le plus sûr) : niveau d'image **standard** (1 568 px de côté, 1 568 cases ; vérifié
     dans la documentation le 21/12/2026 : haute résolution 2 576 px et 4 784 cases pour les modèles
     4.7 et suivants). Le cerveau ne force aucun modèle : le maillon le plus strict est le niveau
     standard, et une image à sa taille n'est réduite ni par `Read` ni par l'API. Le niveau est une
     constante (`capture::NIVEAU`), pas un réglage de la configuration : à revoir après l'essai 4
     (lisibilité des numéros et précision à cette taille). L'image des captures sans `--reperes`
     garde sa réduction d'avant (côté de 2 560 px).
   - Écart : la table de la documentation donne 1269×952 pour 2000×1500, l'implémentation de
     référence (arrondi au pair) 1270×952 ; la nôtre suit la référence. Les deux tiennent dans les
     bornes, seule compte qu'aucune seconde réduction n'ait lieu.
   - Écart (sûreté) : pour un point, un conteneur vu sous le point (document, volet, groupe, fenêtre,
     élément personnalisé, barre, liste, arbre, tableau, sans motif d'action ni rôle porteur) ne prête
     pas son nom au geste (`cherche::contexte_d_un_point`) : son nom va au cadre et le geste est jugé
     « sans nom », donc demandé à voix haute dans un navigateur ou une messagerie (le nom d'une page
     n'est pas ce que fait un clic sur un canevas). Mot de passe : toute la chaîne lue sous le point
     compte (pas de cible désignée).
   - Écart (constat) : la preuve par les pixels ne vaut que pour un point où rien n'est nommé (ni
     l'élément vu, conteneur exclu, ni un porteur) : témoins pris à l'écran aux deux lectures
     concordantes, plus un relevé juste avant le geste (une question vocale peut s'intercaler) ; la
     zone doit être stable sur les trois, puis changée au premier regard ; jamais au second. Limite :
     un effet de survol (le curseur arrive sur le point) peut passer pour une preuve.
   - Pas fait : l'essai de précision 4 (`claude -p` sur 20 cibles) et le réglage des seuils de pixels
     (essai 2) : ils demandent `pilote-ecran --reperes`, qui écrit dans `%TEMP%` et
     `%LOCALAPPDATA%\Sooavoice`, hors de l'arbre de travail permis, et de vrais gestes ; aucun essai
     réel au lot 6. `docs/UTILISATION.md`, `docs/MESURES.md` (lot 7).
7. **Mesures et fin** : `docs/MESURES.md`, `docs/UTILISATION.md`, consigne complète, vraie tâche
   avec Florent (essai 6).
   - Fait : `docs/UTILISATION.md` (§ 7 bis : outils `pilote-ecran --reperes` et `pilote-souris` dans
     la table, nouvelle partie « La souris de Claude (`pilote-souris`) » : ce que Florent voit, calme
     de 1 s et renoncement à 3 s, trois visées, validité des captures, ce qui est jugé, question d'un
     élément sans nom mot pour mot, refus, défilement, sortie et codes, `--sans-action`, hors v1,
     état des essais ; codes, verrou, « Où sont les fichiers »), `docs/ARCHITECTURE.md` (§ 2.19 et
     arborescence), `docs/MESURES.md` (objectifs dits comme tels, mesures à blanc réelles, méthode,
     ordre des essais à faire), consigne complète (puce « Reprises de `pilote-souris` » : clic
     simple, une commande à la fois, capture à refaire, « fait (en partie) », clic droit refusé ;
     test `claude.rs` étendu), en-tête de `outils/mod.rs`. Tests purs : `ligne_durees` tirée de
     `Sortie::imprimer` (format figé, lu par le script), `documentation_de_la_souris` (le guide
     nomme gestes, visées, `--sans-action`, le mutex et cite la question de `question_sans_nom` ;
     l'architecture nomme les fichiers).
   - Écart : l'essai `#[ignore]` de 20 gestes sur la page d'essai (« Rapidité ») n'est pas écrit :
     la page `testdata/souris/essai.html` n'existe pas encore (essai 3) et aucun vrai geste n'est
     permis à ce lot. À la place, `scripts/mesure-souris.ps1` (choix) lance N fois une commande
     `pilote-souris`, lit la ligne « durées » et rend médiane et 95e centile ; `--sans-action` par
     défaut, vrais gestes seulement avec `-Reel`. L'exe étant une application fenêtrée, PowerShell
     n'attend sa fin que si sa sortie passe par un tube : le script l'y fait passer.
   - Écart : les seules mesures sont des essais à blanc (`--sans-action`, Chrome au premier plan, 20
     appels) sur un build `dev` non optimisé (commande de compilation imposée) ; `docs/MESURES.md` le
     dit. Constat de la mesure : un nom absent dans un navigateur coûte 2,6 à 2,8 s (relecture de
     `REVEIL_NAVIGATEUR`), à garder en tête pour la phase 2.
   - Pas fait : la vraie tâche avec Florent (essai 6), et tous les essais réels 1 à 5 (vrais gestes,
     `pilote-ecran --reperes` qui écrit hors de l'arbre de travail, précision du pointage) ; mesures
     en build `release`.

Phase 2 (moteur sans impression, trait `Bureau`, voix) : après la v1.

## Essais

### Tests purs (`cargo test --release --bin sooavoice`, aucune fenêtre touchée)

- **Arguments** : une seule visée par appel, `--crans` hors bornes ou nul, `--sans-action` avec
  chaque visée, `--capture` hors du dossier, mal nommée, sans fiche, d'un écran : code 2.
- **Conversion** : capture réduite par le côté et par le nombre de cases (2560×1600), sans
  réduction X = left + xi, `--fenetre` à origine décalée ou image rognée plus petite que la zone,
  origine négative, deux écrans d'échelles différentes, point hors image, fenêtre non PerMonitor
  à 150 % (décision).
- **Validité** : capture de 61 s, fiche consommée par un geste ou un `defiler`, fenêtre déplacée de
  3 px, `hwnd` disparu, numéro relu au nom ou au rôle changé, rectangle déplacé de 9 px, zone de
  pixels changée sur un point non aligné sur un bloc, même méthode de capture exigée.
- **Correspondance par nom** : exact, mots entiers (« ok » ≠ « bookmark »), « editer » trouve
  « Éditer » (repli sans condition), rôle, grisé, doublons (un lien et son texte), `div` sans
  motif trouvé, hors de la vue → code 2 « hors de la vue », plafond de 5 000 éléments, durée sous
  20 ms.
- **Points visés** : carte qui contient un bouton (point hors du bouton), élément sans point
  valable non numéroté, image dans un bouton acceptée comme inerte.
- **Sûreté** (bureau fictif) : « Envoyer » dans Outlook → accord ; dans ChatGPT → libre ; texte dans
  un lien « Payer » → accord par le porteur ; « Oui » d'un dialogue de suppression définitive →
  accord ; icône sans nom dans Chrome, Gmail, WhatsApp, et **dans chaque programme de
  `PROGRAMMES_SENSIBLES`** et un programme inconnu → accord pour un élément sans nom, refusé par
  le faux canal → code 3 ; icône sans nom dans un dialogue de suppression définitive de Paint →
  accord, refusé → code 3 ; icône sans nom dans Paint → geste sans question ; double clic sur
  une icône sans nom dans Chrome → code 3 « clic simple » ; question sans nom : programme sans
  « .exe », texte voisin le plus proche, coupé à 60 caractères, « aucun texte lisible autour »
  sans voisin à 200 px, jamais un texte des arguments ni de la fiche ; oui puis élément sans nom
  déplacé → code 1 ; double clic sur « Envoyer » → code 3 « clic simple » ; double clic et « Ouvrir » dans `explorer.exe` → code 3 ;
  clic droit dans un terminal → code 3, dans `Code.exe` avec un presse-papiers de deux lignes →
  code 3, d'une ligne → geste ; champ mot de passe → code 3 ; point sur la bulle de Sooavoice ou
  sur une autre fenêtre → code 1 ; fenêtre de Sooavoice → code 3 ; premier plan pris par un
  dialogue → code 1 ; oui puis élément déplacé → code 1 ; témoin Freefall vivant → code 1 ;
  question « Je dois cliquer sur … » jamais « « » », `resume` « pilote-souris » ; textes exacts
  de la sortie de refus pour un élément sans nom et de celle des autres codes 3 ; calme : saisie
  il y a 0,5 s → attente, saisies continues pendant 3 s → code 1 « l'utilisateur se sert de la
  souris ».
- **Constat** : cas de `constat_de_l_effet` repris avec des instantanés limités ; second regard
  qui refuse contenu et pixels ; menu apparu (`droit`) listé ; défilement vu par `ScrollPattern` ;
  ligne « geste : fait / non fait » dans chaque sortie.
- **Dessin des numéros** : chiffres lisibles, étiquette hors du cadre et dans l'image au bord,
  sans chevauchement, ordre de lecture, plafond de 150 avec priorité aux petits sans nom.
- **Verrou** : voir « Ce que le verrou doit gagner » (libre devant Chrome ; onglets oubliés après
  `pilote-souris`, `pilote-ui cliquer`, `pilote-ordre`, lancés en clair ou par un script ;
  `read_page` ne suffit pas ; enchaînement avec `pyautogui` refusé ; fiche `.json` refusée en
  lecture et en écriture, PNG libre ; `MOTIF_AVEUGLE` nomme `pilote-souris`).
- **Consigne** : les phrases nouvelles sont présentes (`claude.rs:984`).

### Essais réels (`scripts\test-interactive.ps1 -Filter souris -IncludeIgnored`)

Jamais sur les fenêtres de Florent sans le prévenir : un clic prend le premier plan et bouge le
curseur. On le prévient avant, à un moment où il ne travaille pas.

1. **Lecture seule** sur des fenêtres déjà ouvertes (Chrome, Edge, Explorateur, Paramètres) :
   `pilote-ecran --reperes` et `pilote-souris … --sans-action`. Nombre d'éléments en vue brute
   contre vue contrôle, durée de la lecture à plat, durée du premier appel dans un navigateur
   endormi. **Premier essai à faire.**
2. **Fenêtre Win32 d'essai créée par le test** : clic, double clic, clic droit, survol, molette
   reçus au bon point (la fenêtre compte ses messages) ; curseur remis ; point refusé quand une
   autre fenêtre de test la recouvre ; molette avec et sans « défiler les fenêtres inactives » ;
   réglage du seuil de pixels ; menu natif (menu contextuel Win32 de la fenêtre) : `droit` puis
   `clic` sur une entrée, par nom et par numéro.
3. **Page d'essai locale** `testdata/souris/essai.html` dans une fenêtre Edge à profil temporaire
   (`--user-data-dir` dans le dossier de travail) : boutons nommés, icônes `<svg>` sans nom, une
   carte avec un bouton, un `div` cliquable sans motif, double clic, menu HTML au clic droit, menu
   au survol qui se ferme quand la souris part, liste déroulante HTML et `<select>` natif, liste
   longue avec un bouton hors de la vue, canevas, bouton « Envoyer ». La page note chaque geste
   reçu. Le bouton « Envoyer » et une icône sans nom (Edge est un navigateur) doivent aboutir à une
   demande d'accord, la seconde avec le programme et le texte voisin de la page ; le oui ne peut
   venir que de la voix de Florent (un essai ne dit jamais oui) : sans lui, code 3 attendu, et la
   page ne note aucun geste.
4. **Précision du pointage de Claude** : sur des captures `--reperes` de la page d'essai, une
   session `claude -p` reçoit 20 cibles décrites en mots, répond par `--numero` ou `--point` ; on
   compte les cibles touchées, et la lisibilité des numéros à la taille réduite. Décide les deux
   bornes de réduction et vérifie que `Read` ne réduit pas l'image une seconde fois.
5. **Mesure** des durées (20 gestes, médiane et 95e centile) sur la page d'essai.
6. Une vraie tâche du mode pilote avec Florent, pour finir.

### Ce qui ne pourra pas être essayé ici

- Plusieurs écrans et des échelles différentes (un seul écran 2560×1440) : calculs seulement.
- Un oui à l'accord par essai automatique (refusé par conception).
- Fenêtres administrateur, Synergy, Firefox, applications du Store protégées.
- Le comportement exact du clic droit dans chaque terminal (Windows Terminal le règle par profil).
- Une fenêtre sans DPI par écran sur un écran à 150 % : décision testée en pur seulement.
- Les menus des applications du Store (limite écrite).

## Contraintes

- L'outil ne lance aucun processus, n'appelle aucun réseau ni modèle.
- Aucun geste si un contrôle de Sûreté échoue ; dans le doute, code 1 ou 3, jamais un geste.
- Aucun panic qui laisserait un bouton enfoncé : relâchement renvoyé si le lot part en partie.
- Commits en français, sans push ; jamais `git add -A`.
- Non-régression : toute la suite `cargo test --release --bin sooavoice` passe ; `pilote-ui` garde
  exactement son comportement.

## Phase 2 : ordres vocaux directs (résumé)

Sur le même moteur (tiré alors de `src/pilot/outils/souris/` en un moteur sans impression, `src/pilot/souris/`, avec un trait `Bureau`), sans Claude, pour une réponse en moins d'une seconde
après la fin de la phrase. Choix déjà faits dans l'ancienne version de ce contrat (copie indiquée
en tête), à reprendre tels quels :
- **phrases** : « clique sur X », « double-clique sur X », « clic droit sur X », « grille »,
  « annule », « clique ici » (« clique » seul : touche maintenue seulement) ; grammaire pure dans
  `souris/grammaire.rs`, placée dans `classify_with` après `delegate::parse` et avant
  `arrange::parse` ; rejets (enchaînement, touches après « appuie », positions dites en mots,
  verbe pas en tête) ;
- **plusieurs candidats ou nom mal compris** : pastilles numérotées 1 à 9 sur une surcouche
  (`src/ui/surcouche.rs`, fenêtre transparente aux clics, une par écran), choix par le numéro dit,
  correspondance floue (repli phonétique, distance d'édition) ; homophones en touche maintenue
  seulement ;
- **grille** 3×3 numérotée comme un téléphone, zooms successifs, clic au centre ;
- **fil `sv-souris`** (MTA, vit avec le pilote), compteur de demande relu avant le geste, accord
  par `PilotHandle::accord` (pas de blocage du pilote sur lui-même), réveil de l'accessibilité de
  Chrome au changement de premier plan, mesures T0 à T6 et ligne de journal `souris : geste`
  (objectif ≈ 0,85 s en mains libres, ≈ 0,5 s touche maintenue) ;
- **questions de la phase 2**, à poser alors : les mots exacts (et la liste des numéros, réglée
  par un essai au micro), un oui en plus pour « Supprimer » tout court et pour un double clic
  dans l'Explorateur, la forme des étiquettes, et « annule » quand rien n'est affiché.


## Décisions de l'utilisateur (21/12/2026)

Validées par Florent le 21/12/2026 ; elles remplacent les questions ouvertes de la version
précédente et sont reportées dans les sections citées.

1. **Version 1 petite, rapide et sûre ; défilement vocal inchangé** (« défile », « descends »).
2. **Claude d'abord** : `pilote-souris` est un outil pour Claude, sous le verrou ; la souris
   remplace Freefall pour les éléments sans nom. Les ordres vocaux directs forment la phase 2.
   La fenêtre passe devant pour un vrai clic (voir « Ce que Florent remarquera »).
3. **Élément sans nom dans un contexte sensible** (navigateur, messagerie, dialogue de paiement ou
   de suppression définitive, programme inconnu…) : **demander un oui à voix haute**, pas refuser.
   La question dit le programme et le texte voisin lus par Sooavoice lui-même (ou « aucun texte
   lisible autour »), jamais une description fournie par Claude (voir « Accord pour un élément
   sans nom »).
4. **Non, pas d'accord ou pas de réponse** : code 3 ; Claude n'essaie aucun autre moyen (ni
   Freefall, ni clic par référence, ni script) et le dit à Florent (consigne).
5. **Curseur remis à sa place** après le geste (sauf `survol`) ; pas d'option pour le garder.
6. **Florent se sert de la souris ou du clavier** : Claude attend 1 s de calme, renonce au bout
   de 3 s (code 1, contrôle 3).
7. **Jeux, vidéos, cartes et zones animées hors de la version 1.**
