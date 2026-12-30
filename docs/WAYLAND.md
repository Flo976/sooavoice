# Sooavoice sous Wayland (GNOME, KDE)

Sous Wayland, un programme ne voit ni les autres fenêtres, ni ce que vous tapez, et ne peut pas prendre de
raccourci global. Sooavoice dicte, mais fait moins de choses que sous X11.

## Mise en route

1. **Autorisation de taper.** Au premier lancement, votre bureau demande si Sooavoice peut contrôler le
   clavier. Acceptez, et cochez la case qui permet de s'en souvenir s'il y en a une : la question ne revient
   alors plus. En cas de refus, chaque phrase va au presse-papiers ; la question revient cinq minutes plus
   tard au plus tôt, à la phrase suivante, ou au prochain lancement.
2. **Raccourci.** Dans les réglages de votre bureau, liez une combinaison à la commande `sooavoice basculer`.
   Elle démarre et arrête la dictée.
   - GNOME : Paramètres, Clavier, Voir et personnaliser les raccourcis, Raccourcis personnalisés.
   - KDE : Configuration du système, Raccourcis, Ajouter une commande.

   Le bouton flottant fait la même chose d'un clic.

GNOME a besoin du paquet `xdg-desktop-portal-gnome`, KDE de `xdg-desktop-portal-kde` ; ils sont installés
d'office avec ces bureaux. XWayland est nécessaire aussi (le bouton et les bulles passent par lui).

## Ce qui change

| | Sous Wayland |
|---|---|
| Dictée | oui, au clavier. Collée par Ctrl+V si la phrase dépasse 400 caractères, si Verr. Maj est allumé, ou si un caractère manque à votre clavier (€, œ…) ou à l'une de vos dispositions (les accents, si « us » en fait partie) |
| Dictée dans un terminal | une phrase tapée y arrive, sans jamais être validée ; une phrase à coller n'y arrive pas, elle reste au presse-papiers |
| Fin de ligne, tabulation dictées | remplacées par une espace |
| « Apetaho » (coller) | oui |
| « Alefa » (Entrée) | seulement si « Dicter aussi dans les fenêtres de commande » est activé (Dictée, Réglages rares), car la fenêtre peut être un terminal |
| « Fafao », « Fafao daholo », « Amboary », correction automatique | non : Sooavoice ne sait pas où est le curseur, donc n'efface jamais rien |
| Écrire pendant que je parle | non |
| Ajouter la sélection au vocabulaire | non : passez par la page Vocabulaire |
| Autres raccourcis (réunion, pause) | non : passez par la fenêtre de Sooavoice |
| Titre d'une réunion | titre par défaut |

**Pendant que la phrase s'écrit, ne changez pas de fenêtre et ne tenez ni Ctrl, ni Alt, ni Super.** Sooavoice ne
voit ni l'un ni l'autre : la suite du texte irait dans la nouvelle fenêtre, ou y déclencherait des raccourcis.
Une phrase de cent caractères s'écrit en deux secondes environ.

**Une phrase collée est supposée lue par votre application**, sans certitude. Si celle-ci n'accepte pas Ctrl+V et
qu'un gestionnaire de presse-papiers lit au même moment, Sooavoice croit la phrase collée et remet l'ancien
contenu. La phrase reste dans l'historique.

L'espace entre deux phrases n'est mise que si vous n'avez touché ni au clavier ni à la souris depuis la
première.

## Si rien ne s'écrit

La bulle dit pourquoi, et la phrase est dans le presse-papiers. Le plus courant :

- *votre bureau demande si Sooavoice peut taper* : sa fenêtre attend une réponse, parfois derrière les autres ;
- *portail RemoteDesktop absent* : paquet manquant, ou bureau qui ne permet pas la frappe (Sway, Hyprland…) ;
- *collage non confirmé* : l'application n'a pas lu le presse-papiers ; collez vous-même.

Pour retirer l'autorisation : supprimez `~/.config/Sooavoice/portail.token`, Sooavoice étant arrêté.

## Vérifié, et non vérifié

Vérifié sans écran, avec Mutter 46.2 (le moteur de GNOME) et un faux portail : frappe, collage, presse-papiers
rendu, refus, bouton, bulles, pages. Avec KWin 5.27 (celui de KDE) : presse-papiers, bouton, bulles et pages,
mais pas l'arrivée du texte. Avec Sway 1.9 : presse-papiers, bouton, bulles, pages ; la frappe n'y est pas possible.

**Non vérifié**, faute d'un vrai bureau : la fenêtre d'autorisation de GNOME et de KDE et sa mémorisation, la
frappe par le portail de KDE, les raccourcis liés dans les réglages, l'icône de notification, l'échelle
d'affichage fractionnaire, les applications courantes, Plasma 6 et les versions plus récentes de GNOME.
