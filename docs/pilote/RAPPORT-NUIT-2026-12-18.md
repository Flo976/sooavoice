# Mode pilote : compte rendu de la nuit du 17 au 18 décembre 2026

## Ce qui marche ce matin

Sooavoice a maintenant **trois états** :

| État | Icône | Effet |
|---|---|---|
| Coupé | grise | micro éteint |
| Dictée | habituelle | ce que tu dis est tapé |
| **Pilote** | **violette** | ce que tu dis est envoyé à Freefall, qui pilote le PC |

- **Entrer et sortir du mode pilote** : `Ctrl+Alt+Maj+O`, ou le menu de l'icône. La dictée reste sur `Ctrl+Alt+Maj+Espace`.
- **Mots de contrôle** pendant une tâche :
  - « **Ajanony** » arrête tout, en moins d'une seconde ; les touches restées enfoncées sont relâchées.
  - « **Eny** » répond oui quand Freefall demande une confirmation, « **Tsia** » répond non.
- **Commandes rapides**, exécutées par Sooavoice lui-même sans passer par le modèle, en environ 0,1 s :
  - « défile », « ferme la fenêtre », « ouvre X », « ferme X » ;
  - « ouvre X et … » : Sooavoice ouvre X lui-même, puis confie la suite à Freefall.
- **Confirmations automatiques** pour les actions bénignes. Sooavoice te demande toujours confirmation dans :
  - les messageries et les terminaux ;
  - un document existant, alors qu'un nouveau document est accepté d'office ;
  - Entrée dans la recherche du menu Démarrer ou dans l'Explorateur ;
  - la boîte Exécuter, sauf pour `shell:`.
- **Démarrage automatique** : à l'ouverture de session, la tâche planifiée `\Sooavoice\Magnitude` démarre Magnitude, charge le modèle, le réchauffe et le recharge s'il disparaît. Sooavoice démarre comme avant.
  - Le modèle ne se décharge plus quand il est inactif.
  - La tâche écrit son état dans `%LOCALAPPDATA%\Sooavoice\pilote\status.json`.
  - Le mode pilote attend que le modèle soit prêt.

Mode d'emploi complet : `docs/UTILISATION.md` § 7 bis. Scripts de démarrage : `scripts/pilote/LISEZMOI.md`.

## Le modèle est-il le bon ? Oui : Qwen4-35B-A3B, réglé

Banc d'essai sur le vrai bureau : 9 tâches, 2 passages chacune, avec les consignes que Sooavoice ajoute à chaque ordre.

| Modèle | Réussites | 1re action (médiane) | Commentaire |
|---|---|---|---|
| **Qwen4-35B-A3B NVFP4** (gardé) | **15/18** | 2,3 à 4,4 s | réglages indispensables : `coordinate_space = "norm1000"`, `reasoning_effort = "none"` |
| Holo4-35B-A3B Q4_K_M (spécialisé interfaces) | 12/18 | 4,6 s | clique et tape « à l'aveugle » (voir plus bas) |

Pourquoi Holo4 est écarté :
- Dès le 1er tour, il enchaîne jusqu'à 200 actions sans regarder l'écran : clics en grille, 200 appuis sur la flèche Haut.
- Deux fois, ses clics ont fait passer le focus sur ChatGPT puis sur WhatsApp. Le garde-fou du banc a arrêté Freefall immédiatement.
- **Une fois, il a lancé Star Wars Outlaws**, ainsi que Steam et Ubisoft Connect. Il a appuyé sur Win au lieu de Win+R, tapé dans la recherche, puis Entrée. J'ai tout refermé à 02 h 16.
  - Avec Sooavoice, cette Entrée dans la recherche du menu Démarrer t'aurait été demandée, car le banc tourne sans confirmations.
  - Les clics n'ont duré qu'une fraction de seconde, mais vérifie quand même que rien n'a été modifié dans WhatsApp ou ChatGPT.

Holo4 reste installé dans Magnitude, déchargé. Tu peux le supprimer pour récupérer 22 Go.

Dernière vérification à 02 h 20, avec Qwen4 rechargé par la tâche de démarrage : 4 tâches sur 4 réussies (calculatrice, Téléchargements, Wikipédia, météo), 1re action en environ 4,8 s.

## Limites connues

- **Micro** : pas d'essai avec ta voix en direct. Seulement des fichiers audio de synthèse, où Ajanony est reconnu 16 fois sur 18, Eny 10 sur 12 et Tsia 9 sur 12. À essayer en premier.
- **Fenêtres administrateur** : elles restent hors d'atteinte, car Windows bloque les clics simulés.
- **« Done » annoncé à tort** : environ 1 tâche sur 6. Le modèle dit parfois avoir fini sans que ce soit le cas.
- **Lenteur avec un jeu** : si un jeu ou un autre programme occupe la carte graphique, le modèle devient beaucoup plus lent (18 à 29 s par action pendant que le jeu tournait).
- **Parasite dans la calculatrice** : Qwen4 y a parfois tapé la balise `<tool_call>`.

## Où en est le code

- La branche `mode-pilote` se trouve dans le worktree `dev\sooavoice-pilote`.
  - Elle a 17 commits, n'est **pas fusionnée dans main** et n'a **pas été poussée**.
  - 305 tests passent. Une revue finale a trouvé 22 défauts, tous corrigés.
- Ton checkout principal `dev\sooavoice` n'a pas été touché : ton README modifié y est toujours.
- Correction de cette nuit :
  - Quand Magnitude évince le modèle, celui-ci reste dans l'état `Stopped`, et la tâche de démarrage attendait indéfiniment.
  - Elle le recharge maintenant (commit bb192d9), et ça a été vérifié en vrai.

## Revenir en arrière

- **Sooavoice** : l'ancien exécutable est dans `%LOCALAPPDATA%\Programs\Sooavoice-avant-pilote`, et les anciennes configurations dans `%APPDATA%\Sooavoice\config.toml.avant-*.bak`.
- **Démarrage automatique et réglages Magnitude** : `scripts\pilote\installer-pilote.ps1 -Desinstaller -RestaurerReglages`. Les sauvegardes Magnitude sont dans `~\.magnitude\config.json.avant-pilote-*.bak`.
- **Freefall** : `~\.config\freefall\config.toml`.
