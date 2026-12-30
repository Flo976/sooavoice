# Sooavoice sous Linux

Dictée vocale locale : vous parlez, chaque phrase est tapée au curseur. Tout reste sur le PC.

## Ce qu'il faut

- Ubuntu 22.04, Debian 12 ou plus récents, 64 bits (x86_64) ; processeur avec AVX2 (depuis 2014 environ).
- De préférence, une session **X11** (Xorg). À l'écran de connexion, la roue dentée propose « Ubuntu sur Xorg » sous
  Ubuntu 22.04 et 24.04. À partir d'Ubuntu 25.10, GNOME n'a plus de session X11 : prenez un autre bureau (Xfce, ou
  Plasma avec le paquet `plasma-session-x11`), ou restez sous Wayland, avec moins de fonctions (voir « Limites »).
- PipeWire ou PulseAudio, déjà présents sur ces systèmes, et un microphone.
- Conseillé : une carte graphique avec un pilote Vulkan. Sans elle, le processeur fait le travail, plus lentement.

## Installer

**Avec le paquet `.deb`**, pour tous les comptes du PC (les bibliothèques nécessaires suivent) :

```bash
sudo apt install ./Sooavoice-<version>-linux-x86_64.deb
```

**Avec l'archive `.tar.gz`**, dans votre dossier personnel, sans droits d'administration :

```bash
tar xzf Sooavoice-<version>-linux-x86_64.tar.gz
./Sooavoice-<version>-linux-x86_64/installer.sh
```

Le script dit quelles bibliothèques manquent, s'il en manque. Choisissez l'un des deux, pas les deux.

Pour vérifier un fichier téléchargé : `sha256sum -c Sooavoice-<version>-linux-x86_64.deb.sha256`

## Télécharger les modèles

Ils ne sont pas dans les paquets. Dans un terminal, une seule fois :

```bash
sooavoice modeles
```

La commande télécharge 1,9 Go pour la dictée et les réunions, puis propose le correcteur (1,3 Go ou 2,7 Go), qui
sert aussi aux résumés de réunion. Chaque fichier est vérifié. Un téléchargement coupé reprend où il en était :
relancez la même commande. Commande introuvable après l'archive `.tar.gz` : `~/.local/bin/sooavoice modeles`.

## Utiliser

1. Ouvrez **Sooavoice** depuis le menu des applications.
2. Placez le curseur où écrire, puis **Ctrl+Alt+Espace** : l'écoute est active. Parlez ; la phrase s'écrit à la pause.
3. **Ctrl+Alt+Maj+R** démarre et arrête une réunion (micro et son de l'ordinateur).

Les réglages, l'historique et le démarrage avec la session sont dans la fenêtre de Sooavoice. Si l'icône près de
l'horloge n'apparaît pas (GNOME sans l'extension AppIndicator), rouvrez Sooavoice depuis le menu : sa fenêtre revient.

## Limites

- **Wayland** : dictée seule, à titre d'essai. Il faut autoriser la frappe et lier soi-même un raccourci ; « Fafao » et
  « Amboary » n'y marchent pas. À lire avant : [WAYLAND.md](WAYLAND.md), aussi dans le dossier du programme.
- Absents sous Linux : mode pilote, lecture à voix haute, touche à maintenir pour parler.
- Mémoriser la voix des intervenants demande un trousseau (GNOME Keyring ou KWallet). Sans lui, rien n'est gardé.
- « Amboary » corrige seulement dans les applications dont le texte se lit par l'accessibilité.
- Une nouvelle version est annoncée, pas installée : le bouton ouvre la page de téléchargement.
- Essayé avec des voix de synthèse, sur un écran virtuel. Vulkan sur une vraie carte et les vrais micros
  n'ont pas encore été essayés sous Linux.

## Mettre à jour, retirer

Mettre à jour : quittez Sooavoice, installez le nouveau paquet de la même façon, puis relancez-le.

Retirer :

```bash
sudo apt remove sooavoice                       # paquet .deb
~/.local/opt/sooavoice/desinstaller.sh          # archive .tar.gz
```

Vos données restent, à supprimer vous-même si vous n'en voulez plus :

| Dossier | Contenu |
|---|---|
| `~/.config/Sooavoice` | réglages |
| `~/.local/share/Sooavoice` | modèles, historique, journaux |
| `~/Documents/Sooavoice` | réunions, rapports de problème |

Après `apt remove`, supprimez aussi `~/.config/autostart/sooavoice.desktop` si le démarrage avec la session était activé.

## Fabriquer les paquets

`scripts/linux/construire-paquets.sh SORTIE` les compile dans un conteneur Docker Ubuntu 22.04, puis les contrôle.
`scripts/linux/essai-installation.sh PAQUET.deb IMAGE` les installe dans un conteneur jetable, et
`scripts/linux/essai-complet.sh PAQUET.tar.gz CAPTURES` joue une dictée et une réunion entières avec le programme installé.
