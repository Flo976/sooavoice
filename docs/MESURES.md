# Sooavoice — mesures de l'intégration

Mesures du 1er novembre 2026 sur le PC de Florent : RTX 5070 Ti (16 Go, pilote 616.56),
Intel Core Ultra 7 265K (20 cœurs logiques), Windows 11, build release (CUDA 13.1, sm_120).
Réglages par défaut sauf mention : turbo f16 + flash attention, faisceau 5, prompt de vocabulaire
(53 termes, 200 jetons au plus), VAD Silero K = 16, pause 500 ms.

**Limite principale : aucune mesure n'a été faite avec la voix de Florent.** Tout ce qui suit vient
de voix de synthèse Windows. Le critère « < 5 % de WER sur ~10 min lues par Florent » reste à
vérifier avec `sooavoice.exe bench` (voir UTILISATION.md § 6).

## 1. Chaîne complète sur fichier (VAD → moteur)

Session `testdata\banc-tts` fabriquée par `scripts\make-bench-tts.ps1` : 12 groupes de 3 phrases
de `testdata\phrases.txt`, chacun lu d'un trait avec 900 ms de pause entre les phrases, par 3 voix
(SAPI Hortense 16 kHz, OneCore Julie et Paul 24 kHz) : 36 fichiers, 105 phrases, 1 044 mots.
Rejeu par `sooavoice.exe bench --replay` : le WAV passe par `AudioHandle` (rééchantillonnage,
Silero, `Segmenter`) puis `EngineHandle`, exactement comme le micro dans l'appli.
**Au rythme réel**, sauf mention « rapide ».

Latence = pause détectée (500 ms de silence confirmés) → texte prêt (nettoyé, remplacements faits).

| Réglage | Rythme | WER (IC 95 %) | Latence médiane | p95 | max | Inférence médiane |
|---|---|---|---|---|---|---|
| **GPU, faisceau 5, prompt (défaut)** | réel | **1,25 %** (0,48–2,22) | **241 ms** | **363 ms** | 735 ms | 235 ms |
| GPU, faisceau 1, prompt | réel | 1,25 % (0,48–2,22) | 193 ms | 314 ms | 336 ms | 186 ms |
| GPU, faisceau 5, sans prompt | réel | 0,86 % (0,38–1,42) | 213 ms | 330 ms | 374 ms | 209 ms |
| GPU, faisceau 5, sans prompt | rapide | 0,86 % | — | — | — | 82 ms |
| GPU, faisceau 1, sans prompt | rapide | 0,86 % | — | — | — | 60 ms |
| CPU small-q5_1 (secours), 12 fichiers Hortense | réel | 5,17 % (2,05–8,75) sur 348 mots | 538 ms | 606 ms | 944 ms | 531 ms |

- **Découpage** : 105 segments pour 105 phrases dans tous les cas, aucun segment jeté, aucune coupe
  parasite : chaque pause de 900 ms coupe, aucune ne manque.
- **Critère < 1 s** : tenu par 100 % des segments sur GPU (max 735 ms) et aussi sur CPU (max 944 ms,
  de justesse).
- **Inférence plus lente au rythme réel qu'enchaînée** (≈ 200 ms contre 60-80 ms) : entre deux
  phrases, la carte redescend en fréquence de repos. C'est la situation réelle de la dictée.
- **Erreurs restantes** (13 avec prompt) : « neuf heures précises » → « 9h précise » (3 erreurs ×
  2 voix), « Sooatek » → « SOTEC / Sotec » (3 voix), « bogue » → « BOC / box / bug ». Sans prompt :
  9 erreurs (« 9h » apparaît moins). Sur ces phrases, qui n'ont presque aucun terme du vocabulaire,
  le prompt coûte ~0,4 point ; son intérêt (noms propres) ne se mesurera qu'avec les textes de
  `assets\banc\textes.txt` lus par Florent : comparer `bench --replay <session>` avec et sans
  `--no-prompt`.
- **Faisceau 5 contre glouton** : même WER ici, 50 ms de plus en médiane. Les deux tiennent le
  budget ; le défaut reste 5 en attendant le banc de Florent.
- **« Sooatek »** : la voix de synthèse le prononce « Sotec » ; aucune règle de remplacement ne
  couvre encore « Sotec / SOTEC / Sotek ». À ajouter par le menu si la voix de Florent les produit.

## 2. Bout en bout jusqu'à la frappe (`essai-saisie`)

`sooavoice.exe essai-saisie testdata\banc-tts\013.wav` lancé dans la session de Florent par
`scripts\run-interactive.ps1` : le programme crée une zone de texte (EDIT Win32, ~14 s à l'écran,
fermée ensuite), rejoue le WAV au rythme réel (3 phrases, voix Julie, 24 kHz), et le thread de
sortie de l'appli (`app::deliver` : jonction, `SendInput` Unicode, même code que la dictée) tape
dans cette zone.

| Mesure | Résultat |
|---|---|
| Texte reçu par la fenêtre = texte envoyé (accents, apostrophes, ponctuation) | **oui**, à l'identique |
| WER contre la référence | 0 % (29 mots) |
| Pause détectée → texte **tapé** (3 segments) | 132, 307, 144 ms (médiane 144 ms) |
| Résultat de l'injection | `Typed` pour les 3 segments (53, 45 et 56 unités UTF-16) |

Tests complémentaires dans une zone de texte créée par le test (session de Florent, fenêtre
ouverte < 1 s) :

- `win::inject::tests::injection_reelle` : frappe Unicode de « Déjà l’été, « ça » 😀 c'est ‑ ok »
  (apostrophe typographique, guillemets, emoji, tiret insécable) et **collage** par presse-papiers
  de « Collé : Sooatek à Nosy Be » : tous deux reçus à l'identique. (Le test avait un défaut : le
  collage se faisait sur le thread de la fenêtre, qui lisait le presse-papiers après sa
  restauration ; corrigé, le collage tourne maintenant sur un autre thread comme en usage réel.)
- `win::selection::tests::capture_reelle` (nouveau) : sélection « Nosy Be Hell-Ville » copiée par
  Ctrl+C simulé, presse-papiers de l'utilisateur rendu intact ensuite.

## 3. Application en mode normal (`scripts\essai-appli.ps1`)

Lancée dans la session de Florent (tâche planifiée, comme un double-clic), 12 à 15 s au repos,
puis arrêtée par `sooavoice.exe quitter` (message `WM_APP_QUIT` à la fenêtre de l'appli, pas de
kill). Deux essais.

Journal du 2e essai (extrait) :

```
18:06:04.426 INFO démarrage de Sooavoice version="0.1.0" autostart=false
18:06:04.428 INFO vocabulaire chargé mots=321 remplacements=131 prompt_caracteres=600
18:06:04.459 INFO raccourcis enregistrés bascule=Ctrl+Alt+Espace ajout=Ctrl+Alt+Maj+M
18:06:04.459 WARN Raccourci déjà pris par une autre application : Ctrl+Alt+Espace / Ctrl+Alt+Maj+M utilisés pour cette session (…)
18:06:04.470 INFO icône de notification créée
18:06:04.471 INFO prêt (écoute coupée)
18:06:05.673 INFO modèle chargé sur GPU gpu=NVIDIA GeForce RTX 5070 Ti
18:06:17.043 INFO arrêt demandé
18:06:17.066 INFO arrêt propre code=0
```

- Démarrage jusqu'à « prêt » : 45 ms ; modèle GPU chargé 1,2 s plus tard.
- **Ctrl+Alt+M est déjà pris par une autre application sur ce PC** : au 1er essai, l'échec
  annulait aussi Ctrl+Alt+Espace (enregistrement tout-ou-rien). Corrigé : repli automatique
  pour le seul raccourci en conflit (Ctrl+Alt+Maj+M), annoncé par une bulle.
- Arrêt propre en ~25 ms après la demande, code de sortie 0.
- Aucun avertissement ni erreur dans le journal en dehors du conflit de raccourci.

## 4. Ressources

| Situation | CPU (en % d'un cœur) | Mémoire | VRAM |
|---|---|---|---|
| Appli au repos, écoute coupée, modèle GPU chargé | **0,00 %** (moyenne et max sur 10 s) | 460 Mo (ensemble de travail) | **+2 154 Mo** (1 542 → 3 696 Mo utilisés sur la carte) |
| Rejeu au rythme réel, GPU (≈ écoute + transcription continues) | médiane 4,4 %, moyenne 8,2 % | 529 Mo max | +2 153 Mo (1 412 → 3 565 Mo) |
| Rejeu au rythme réel, CPU de secours | médiane 4 %, moyenne 87 %, pic 475 % (≈ 5 cœurs pendant une phrase) | 701 Mo max | 0 |

Le moteur annonce ~1,9-2,0 Go de VRAM libre en moins après chargement (sonde ggml). Le VAD Silero
seul coûte 1,5 à 2,9 % d'un cœur (mesure de l'agent audio) ; il ne tourne que pendant l'écoute.
La mémoire « privée » du processus affiche ~3,2 Go (réservations du pilote CUDA), sans effet sur
l'ensemble de travail.

## 5. Ce qui n'a pas été mesuré ni testé

- **La voix de Florent** : ni WER ni latence. C'est le prochain pas (`sooavoice.exe bench`, ~10 min).
- **Le micro réel dans l'appli** : l'ouverture du micro a été testée par l'agent audio (3 s, casque
  G733), mais pas une vraie dictée de bout en bout (parler → texte tapé) : il faut quelqu'un qui parle.
- **Raccourcis globaux et clics** pendant l'essai de l'appli : enregistrés, mais personne n'a appuyé
  dessus ; bascule d'écoute, bouton flottant, menus et dialogues non exercés à la main.
- **Vrais logiciels cibles** (Word, Outlook, Chrome/Gmail/Docs, VS Code, Terminal, Teams, appli
  administrateur) : seule une zone EDIT Win32 a été testée.
- Bascule GPU → CPU en pleine écoute, retour automatique au GPU, micro débranché, changement de
  micro par défaut, accès au micro refusé : codés, non provoqués.
- Démarrage avec Windows : la clé Run n'a pas été touchée (tests sur une clé de test seulement).
- Contrôle visuel (icône, bouton, bulles, DPI, plusieurs écrans) : non fait.

## 6. Reproduire

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\make-bench-tts.ps1
.\target\release\sooavoice.exe bench --replay testdata\banc-tts                  # défaut
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --beam 1
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --no-prompt
.\target\release\sooavoice.exe bench --replay testdata\banc-tts --cpu --limite 12
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-interactive.ps1 -Arguments 'essai-saisie testdata\banc-tts\013.wav'
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\essai-appli.ps1 -Seconds 15
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\test-interactive.ps1 -Filter injection_reelle -IncludeIgnored -NoCapture
```

Chaque rejeu écrit `rapport.md` et `rapport.json` dans `testdata\banc-tts\rejeu-<date>-<réglages>\`.
