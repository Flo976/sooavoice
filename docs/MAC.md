# Sooavoice sur Mac (préversion)

Dictée vocale locale : vous parlez, chaque phrase est tapée au curseur. Tout reste sur le Mac.

**Préversion** : personne n'a encore dicté avec elle sur un vrai Mac. Votre retour est utile (dernière partie).

## Ce qu'il faut

- Un Mac avec une puce Apple (M1 ou plus récente), macOS 14.6 ou plus récent. Pas de Mac Intel.
- 8 Go de mémoire, 5 Go libres sur le disque, un microphone.

## Installer

1. Ouvrez `Sooavoice-<version>-macos-arm64.dmg` et glissez **Sooavoice** sur **Applications**.
2. Ouvrez Sooavoice depuis **Applications**. macOS refuse : l'application n'est pas notariée par Apple. Cliquez sur
   **Terminé** (pas sur « Placer dans la corbeille »).
3. Dans **Réglages Système › Confidentialité et sécurité**, descendez jusqu'à **Sécurité** : à côté de la ligne qui
   nomme Sooavoice, cliquez sur **Ouvrir quand même**, puis confirmez avec votre mot de passe.

C'est à faire une fois par version. Ne le faites que pour un fichier venu de la page officielle du projet. Pour le
vérifier, dans le Terminal : `shasum -a 256 -c Sooavoice-<version>-macos-arm64.dmg.sha256`

## Télécharger les modèles

Ils ne sont pas dans l'application. Dans le Terminal, une seule fois :

```bash
/Applications/Sooavoice.app/Contents/MacOS/sooavoice modeles
```

La commande télécharge 1,9 Go pour la dictée et les réunions, puis propose le correcteur (1,3 Go ou 2,7 Go), qui sert
aussi aux résumés de réunion. Un téléchargement coupé reprend où il en était. Rouvrez ensuite Sooavoice.

## Autorisations

macOS les demande ; elles se règlent dans **Réglages Système › Confidentialité et sécurité**.

| Autorisation | Sert à | Sans elle |
|---|---|---|
| Microphone | vous entendre | rien n'est transcrit |
| Accessibilité | écrire dans l'application active, lire le champ à corriger | le texte reste dans le presse-papiers |
| Surveillance de l'entrée | savoir si vous avez tapé entre-temps | « Fafao » (effacer) et la frappe en direct sont refusés |
| Enregistrement du son du système | entendre les autres en réunion | seule votre voix est transcrite |

Les réunions et les rapports vont dans `~/Sooavoice`, dans votre dossier personnel. Si vous choisissez un dossier dans
Documents, macOS demande aussi un accord pour y écrire.

La première réunion fait apparaître la demande pour le son du système : répondez-y, sinon les autres ne sont pas
enregistrés. Après un changement, quittez puis rouvrez Sooavoice. **Après une nouvelle version**, macOS peut oublier ces accords
alors que la case semble cochée : retirez Sooavoice de la liste avec le bouton « − », puis ajoutez-la de nouveau.

## Utiliser

1. Placez le curseur où écrire, puis **Ctrl+Option+Espace** : l'écoute est active. Parlez ; la phrase s'écrit à la pause.
2. **Ctrl+Option+Maj+R** démarre et arrête une réunion.
3. Le bouton flottant fait comme le raccourci ; un clic droit ouvre le menu.

## Limites

- Absents sur Mac : mode pilote, lecture à voix haute, touche à maintenir pour parler, relance après un plantage.
- Une application lente peut coller l'ancien contenu du presse-papiers : macOS ne dit pas quand elle l'a lu.
- Rien ne s'écrit quand une application protège la saisie (mot de passe, « Saisie clavier sécurisée » du Terminal).
- Dans l'application, « Alt » désigne la touche Option.
- Une nouvelle version est annoncée, pas installée : le bouton ouvre la page de téléchargement.

## Essai de dix minutes

Pour une personne qui prête son Mac. Notez pour chaque ligne : oui, non, ou ce qui s'est passé.

1. L'application s'ouvre par la voie décrite plus haut. Combien d'étapes, quels messages ? Combien de secondes avant
   la première fenêtre, puis à l'ouverture suivante ?
2. Ouvrez TextEdit, un document vide. **Ctrl+Option+Espace**, puis dites : « Bonjour, ceci est un essai. » La phrase
   s'écrit-elle ? En combien de secondes après la pause ?
3. Dites une phrase avec des accents : « L'été dernier, la forêt était très sèche. » Est-elle exacte ?
4. Dites « Fafao ». Les cinq derniers mots s'effacent-ils ?
5. Cliquez dans le texte, puis sur le bouton flottant. Le curseur reste-t-il dans TextEdit ?
6. Clic droit sur le bouton : le menu s'ouvre-t-il ? Glissez le bouton ailleurs : y reste-t-il ?
7. Lancez une vidéo qui parle, puis **Ctrl+Option+Maj+R**. Parlez aussi. Arrêtez après une minute : le compte rendu
   contient-il votre voix et celle de la vidéo ? Est-il bien dans `~/Sooavoice/Réunions` ?
8. Pendant une seconde réunion, choisissez **Quitter** dans le menu du bouton : une question doit s'afficher. Sans y
   répondre, demandez la fermeture de la session (menu Pomme). La session se ferme-t-elle ? Au retour, la réunion est-elle proposée ?
9. Clavier français : les raccourcis marchent-ils avec les touches écrites ici ?
10. Créez un rapport, sans texte dicté ni son, et joignez-le à vos réponses :
    `/Applications/Sooavoice.app/Contents/MacOS/sooavoice rapport`

Pour tout retirer :

1. Dans les réglages de Sooavoice, coupez l'ouverture avec la session, puis quittez et mettez l'application à la corbeille.
2. Supprimez `~/Library/Application Support/Sooavoice` (modèles, réglages, historique) et, si vous n'en voulez plus,
   `~/Sooavoice` (réunions, rapports).
3. Dans **Trousseaux d'accès**, supprimez l'élément `com.sooatek.sooavoice` (clé des voix mémorisées), s'il existe.
4. Dans **Confidentialité et sécurité**, retirez Sooavoice de chaque liste d'autorisations avec le bouton « − ».

## Fabriquer le paquet

Sur un Mac avec Xcode et Rust 1.89 :

```bash
cargo build --release --locked --no-default-features --features metal
scripts/mac/paquet.sh target/release SORTIE
```

Le flux `.github/workflows/mac.yml` fait de même sur une machine de GitHub, puis lance
`scripts/mac/essai-complet.sh`. Cette machine n'a ni vrai micro ni vraie carte graphique : la dictée à la voix, la
vitesse sur Metal et le son du système en réunion restent à essayer sur un vrai Mac.
