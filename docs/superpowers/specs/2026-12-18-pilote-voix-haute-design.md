# Mode pilote : réponses à voix haute

Date : 18/12/2026. Suite de `2026-12-18-pilote-cerveau-claude-design.md`.

## Besoin

Le pilote parle à l'utilisateur : une question ou un résultat de Claude est dit dans les
haut-parleurs du PC, sans avoir à regarder l'écran. Le mobile viendra plus tard : rien n'est
construit pour lui, mais la synthèse et la lecture sont séparées (`voix.rs`).

## Voix

- Supertonic-3 par sherpa-onnx, sur CPU, 2 threads (Whisper garde la carte graphique). Secours ou
  choix « Windows » : SAPI.
- Fil `sv-voix` : un texte est découpé en phrases, la première sort dès qu'elle est prête (environ
  0,7 s). Sortie par défaut, fermée 2 s après la fin (un flux ouvert empêche la mise en veille).
- Une seule voix par processus, sa poignée est globale (`voix::poignee`) : `couper` et `parle` sont
  des atomiques, appelés par la touche et par le micro sans passer par un message.

## Ce qui est dit

| Dit | Pas dit |
|---|---|
| réponse de Claude : première ligne utile, plus la question finale | la suite de la réponse, « Ignoré. » |
| confirmation demandée par Freefall | confirmation accordée d'office |
| échec ou refus d'un ordre ; tâche Freefall non finie (« Claude prend la suite ») | succès d'un ordre simple, tâche arrêtée par l'utilisateur, phrase trop courte en mains libres |
| | bulles de service (« demande envoyée ») |

Au plus 300 caractères, sans Markdown, adresse, chemin ni code (`pilot/parole.rs`). Le pilote émet
`PilotEvent::Dire` avec le texte entier ; l'App filtre et décide.

## Micro et voix

- `parle` est vrai avant le premier son et jusqu'à 300 ms après le dernier. Pendant ce temps le
  découpeur tient toute trame pour du silence et vide sa marge avant. Exceptions : touche
  maintenue, réunion. Si la sortie audio n'appelle plus depuis 500 ms (débranchée, fil mort), `parle`
  redevient faux : le micro n'est jamais sourd derrière une voix muette.
- Touche enfoncée : la voix est coupée et sa file vidée avant que la capture commence.
- Utilisateur en train de parler (`vad::user_speaking` : parole en cours ou touche tenue) : le fil de
  la voix attend, 10 s au plus depuis la demande, puis abandonne. Le micro est rendu sourd, puis la
  parole vérifiée une seconde fois : une parole commencée entre les deux passe d'abord.
- Réunion en cours ou session verrouillée : rien n'est dit, et ce qui était en cours est coupé.

## Écarté

- Annulation d'écho (parler par-dessus la voix sans toucher le clavier) : la touche suffit.
- Dire aussi les succès des ordres simples : l'écran les montre. Une tâche Freefall finie est dite « Freefall pense avoir fini » : il n'a pas vérifié.

## Limites

- Une phrase dictée pendant que la voix parle est perdue.
- Le motif d'une confirmation de Freefall est en anglais, lu avec l'accent français.
- Les niveaux ne sont pas égalisés : la voix de Windows sort environ 5 dB plus fort que F1.
