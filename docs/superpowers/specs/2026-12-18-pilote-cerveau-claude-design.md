# Mode pilote : Claude comme cerveau, touche maintenue pour parler

Date : 18/12/2026. Décisions prises avec Florent, sauf « (choix) » qui sont des choix du constructeur.

## Pourquoi

Essai réel du 18/12, de 11 h 12 à 11 h 28 : 19 tâches Freefall, aucune avec un résultat confirmé.
12 étaient des paroles captées autour ou des morceaux de phrase. Les demandes dites pendant une
tâche étaient perdues. Dans le même temps, Claude Code a fait deux demandes complètes. Florent veut
de l'autonomie : pas de confirmation à chaque ordre.

## Décisions

1. Parler en maintenant une touche, par défaut ; mode mains libres au choix dans le menu.
2. Ordres simples exécutés directement par Sooavoice.
3. Tout le reste à une conversation Claude Code permanente et visible, sans mot-clé.
4. Claude agit avec ses outils et commande Sooavoice (`pilote-ordre`).
5. Freefall en dernier recours, jamais pour envoyer.
6. Mails : Claude envoie seul si le destinataire est certain, demande sinon.

## Mécanisme

- Touche : Ctrl droit (choix), lue toutes les 10 ms (`GetAsyncKeyState`) car `RegisterHotKey` ne
  signale pas le relâchement. Autre touche enfoncée en même temps : phrase abandonnée. Le découpage
  (`vad.rs`) accumule sans couper aux pauses et rend une phrase marquée `pilot` et `ptt`.
- Conversation : `claude.exe --session-id <uuid>` dans une fenêtre `wt` nommée. Le processus est
  retrouvé par l'uuid de sa ligne de commande.
- Envoi : `AttachConsole` + `WriteConsoleInput` dans un processus auxiliaire. Ni focus ni frappe
  simulée. Alternatives écartées : frappe dans la fenêtre (vole le premier plan, peut taper ailleurs) ;
  `claude -p` par demande (pas de conversation visible, 6 s de démarrage à chaque fois).
- Réponse : hook `Stop`, fichier lu puis supprimé, bulle.
- Freefall appelle Claude : une tâche qui ne finit pas en « done » est transmise à la conversation
  (demande, statut, motif ou question, 8 dernières étapes). Le rapport est entre balises et présenté
  comme une donnée. Jamais si l'utilisateur l'a arrêtée (Ajanony, Échap deux fois).
  Freefall finit aussi en « stopped » quand un geste rate ou n'est pas permis : c'est le motif qui
  distingue, et ces tâches-là sont transmises. Un résultat n'est lu que sur une ligne horodatée, avec
  un statut connu ; s'il y en a deux, « done » ne l'emporte jamais.
- Pas de boucle : `pilote-ordre` force le cerveau Freefall et n'admet que ouvertures, rangement et
  ChatGPT (ou Freefall avec `--freefall`, refusé si la tâche parle d'envoyer, payer ou supprimer).

## Limites

- Les règles sur les mails et les paiements sont des consignes au modèle, pas un verrou technique.
- Claude tourne sans demande de permission, et lit des pages et des mails : une page piégée pourrait
  tenter de le détourner. La consigne dit de traiter ces contenus comme des données.
