# Mode pilote : base de connaissance du PC et délégation à Claude / ChatGPT

Date : 18/12/2026. Décisions prises avec Florent (séance de questions), sauf « (choix du constructeur) ».

## Intention

Le mode pilote (Sooavoice → ordres simples ou Freefall) doit :
1. **savoir ce que contient CE PC** (applications, sites fréquents, profils Chrome, dossiers) pour
   ouvrir juste du premier coup (« ouvre Vinted », « ouvre Affinity », « ouvre Malt ») sans
   recherche Windows à l'aveugle (cette nuit, Holo4 a lancé Star Wars Outlaws par la recherche
   Windows) ; base auto-alimentée, différente d'une machine à l'autre ;
2. **déléguer à Claude Code ou ChatGPT** ce que Freefall ne sait pas faire (questions, tâches de
   fond sur fichiers/commandes), sur mot-clé explicite.

## Objectifs

### A. Base de connaissance (« scanner »)

- **Sources**
  - Applications installées : raccourcis `.lnk` du menu Démarrer (utilisateur + commun), applis
    du Store / UWP (équivalent `Get-StartApps` : AppUserModelID → nom), `App Paths` du registre.
  - Sites : historique Chrome (tous les profils de `%LOCALAPPDATA%\Google\Chrome\User Data`,
    noms lus dans `Local State` → `profile.info_cache` : `name`, `shortcut_name`, `gaia_name`…) et
    Edge. Le fichier `History` (SQLite) est verrouillé par le navigateur : le copier d'abord dans
    un dossier temporaire (avec `-wal` s'il existe) et lire la copie en lecture seule.
  - Dossiers et fichiers : dossiers épinglés / accès rapide de l'Explorateur, récents Windows
    (`%APPDATA%\Microsoft\Windows\Recent\*.lnk`), projets dans `%USERPROFILE%\dev\*`.
  - Apprentissage du pilote (voir plus bas).
- **Vie privée**
  - Sites : seulement les **domaines** (plus le titre le plus fréquent) visités **≥ 5 fois sur 90
    jours** ; jamais d'URL complète, jamais de chemin ni de paramètres.
  - Liste noire modifiable (config), avec par défaut des motifs banques, santé, sites adultes.
  - La navigation privée n'est jamais lue (elle n'est pas dans `History` ; ne rien chercher
    d'autre).
  - Rien ne quitte le PC.
- **Stockage**
  - SQLite dans `%LOCALAPPDATA%\Sooavoice\connaissance\pc.sqlite`.
  - Export Markdown régénéré à chaque mise à jour : `%LOCALAPPDATA%\Sooavoice\connaissance\PC.md`,
    lisible par Claude. Contenu : applications, top sites avec profil, profils Chrome, dossiers,
    alias.
- **Mise à jour**
  - Surveillance en direct des dossiers du menu Démarrer (`ReadDirectoryChangesW` ou crate
    `notify`) : une application installée devient lançable en quelques secondes.
  - Scan complet au démarrage de Sooavoice et toutes les 30 min (historique, récents, Store,
    projets).
  - Le scan tourne dans un fil à part, ne bloque jamais l'audio ni le pilote, et rien ne fait
    planter Sooavoice (`catch_unwind`, erreurs journalisées).
- **Résolution de « ouvre X »** : l'ordre de résolution des ordres rapides devient :
  1. raccourcis existants ;
  2. alias appris ;
  3. table intégrée (applications, sites connus) ;
  4. base de connaissance, avec correspondance floue tolérante aux transcriptions (sans accents,
     « Malte » ~ « Malt », distance d'édition faible, préfixes) et score = fréquence + succès ;
  5. adresse (« malt.fr ») ;
  6. **inconnu → recherche Google** dans le profil par défaut.

  La recherche du menu Démarrer n'est plus le repli par défaut (choix du constructeur : la garder
  seulement si un réglage la réactive).
- **Profils Chrome**
  - Un site connu s'ouvre dans le profil Chrome où il est **le plus visité**
    (`chrome.exe --profile-directory="Profile 5" https://…`). Edge : navigateur par défaut.
  - Profil nommé à la voix : « ouvre Chrome avec le profil Dexyu », « ouvre Supabase avec le
    profil Travail ».
  - Noms reconnus d'office : `name`, `shortcut_name` et nom du compte, plus les domaines nettoyés
    (« dexyu.com » → « dexyu »).
  - Doublon (2× sooatek.com) : le profil le plus utilisé l'emporte.
  - Alias de profils ajoutables (« développeur » → Profile 5).
- **« … et connecte-toi sur Supabase »**
  - Sooavoice ouvre Chrome dans le bon profil sur le site (base de connaissance), puis confie la
    suite à Freefall.
  - Une consigne ajoutée à Freefall pour ces tâches lui dit : cliquer « Se connecter » / « Continuer
    avec Google », s'appuyer sur la saisie automatique de Chrome, **ne jamais taper de mot de
    passe** ; si un mot de passe ou un code 2FA est demandé, s'arrêter avec `ask` / `done` et
    laisser Florent faire.
- **Apprentissage**
  - « Retiens : mon CRM, c'est app.sooatek.com » (et variantes « retiens que X c'est Y ») ajoute un
    alias. Y est une adresse, une appli ou un dossier de la base, ou un profil (« retiens :
    développeur, c'est le profil Dexyu »).
  - « Oublie X » supprime l'alias.
  - Chaque ouverture réussie par un ordre rapide augmente le score de la cible.
  - Un ordre raté n'apprend rien ; rien n'est appris en silence d'une recherche Google.
  - Bulle de confirmation : « Retenu : mon CRM → app.sooatek.com ».

### B. Délégation sur mot-clé

- **Mot-clé en tête de phrase**
  - « Claude, … », « demande à Claude … » → Claude Code.
  - « ChatGPT, … », « demande à ChatGPT … » → ChatGPT Desktop.
  - Variantes de transcription à prévoir : « Clode », « Claud », « Chat GPT », « chatte GPT »…
  - Sans mot-clé, rien ne change.
- **Claude**
  - Nouvel onglet Windows Terminal (`wt.exe -w 0 nt -d <dossier> claude
    --dangerously-skip-permissions "<demande>"`), visible.
  - Florent a choisi « tout autorisé » en connaissance du risque.
- **ChatGPT**
  - Ouvre ou focalise ChatGPT Desktop, nouvelle conversation, colle la demande, Entrée.
  - Par le presse-papiers + Ctrl+V, avec sauvegarde et restauration du presse-papiers, ou par
    frappe Unicode (`inject`).
- **Continuité**
  - Si la fenêtre au premier plan est un terminal où tourne Claude Code (titre ou processus), ou
    l'appli ChatGPT, la demande y est **tapée et envoyée** dans la conversation en cours.
  - Sinon, nouvelle conversation.
  - Le garde-fou « terminal » du pilote ne doit pas bloquer ce cas voulu.
- **Dossier de travail de Claude**
  - Nommé à la voix : « Claude, dans Sooavoice, … », « Claude, dans le dossier Factures, … ».
  - Résolu par la base de connaissance (projets `dev\*`, dossiers fréquents).
  - Sinon dossier dédié `%USERPROFILE%\ClaudePilote`, créé au besoin avec un `CLAUDE.md` qui
    explique qu'il est lancé à la voix depuis Sooavoice et pointe vers `PC.md` (applications,
    sites, profils, dossiers de ce PC).
- **Garde-fous** (choix du constructeur)
  - Jamais de délégation pendant qu'une tâche Freefall tourne ; elle est d'abord arrêtée,
    comme pour un nouvel ordre.
  - La demande est passée en argument sans interprétation par un shell : échappement correct
    pour `wt` et `claude`.
  - Journal sans texte de la demande (même politique de rédaction que le reste du pilote).

## Non-objectifs

- Pas de Claude en arrière-plan (`claude -p`) ni de réponse lue à voix haute.
- Pas d'aiguillage automatique Freefall ↔ Claude.
- Pas de saisie de mots de passe, pas de gestionnaire de mots de passe.
- Pas de synchronisation de la base entre machines.

## Anti-objectifs (échec même si « ça marche »)

- Une URL complète, un historique de banque ou de santé dans la base ou dans `PC.md`.
- Un scan qui gèle Sooavoice ou fait planter la dictée.
- Un « ouvre X » qui lance une autre application que X.

## Contraintes

- Rust edition 2024, crate `sooavoice` existante ; modules du pilote dans `src/pilot/`.
- SQLite : `rusqlite` avec la fonction `bundled`.
- Configuration : section `[pilot]` de `%APPDATA%\Sooavoice\config.toml`, nettoyée comme les
  autres listes (`clean_names`).
- Tests unitaires purs pour la correspondance floue, les phrases d'apprentissage, les mots-clés,
  les profils, l'échappement et le filtrage de vie privée.
- Tous les tests existants passent : `scripts/env.ps1` puis `cargo test --release --bin
  sooavoice`, 306 tests au départ.
- Commits en français, sans push.
- Documentation utilisateur dans `docs/UTILISATION.md` § 7 bis.

## Ce qui reste au constructeur

- Le schéma SQL, le découpage en modules et l'algorithme de score flou.
- La façon d'énumérer les applis du Store.
- Les motifs exacts de la liste noire.
- La détection d'une fenêtre « Claude Code » dans un terminal.
