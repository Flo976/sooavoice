# Mode pilote : démarrage automatique de Magnitude

Ce dossier contient ce qui garde le modèle local (Magnitude) prêt pour le mode pilote de
Sooavoice. Voir la conception : `docs/superpowers/specs/2026-12-17-mode-pilote-design.md`, §4.6.

## Ce qui démarre à l'ouverture de session

| Quoi | Comment | Délai |
|---|---|---|
| Sooavoice | valeur `HKCU\...\Run\Sooavoice` (inchangée) | immédiat, prend sa VRAM (Whisper) d'abord |
| Superviseur Magnitude | tâche planifiée `\Sooavoice\Magnitude` | +15 s |
| Freefall | **rien** : Sooavoice lance un `freefall.cli run` par ordre | — |

La tâche `\Sooavoice\Magnitude` (utilisateur courant, `Interactive`, `RunLevel Limited`, sans
admin, priorité 4 = normale, relance toutes les minutes en cas d'échec, sans limite de durée,
`IgnoreNew`) exécute :

```
conhost.exe --headless powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "%LOCALAPPDATA%\Sooavoice\pilote\magnitude-superviseur.ps1"
```

`conhost --headless` : aucune fenêtre de console (ni Windows Terminal). Le superviseur, en boucle
toutes les 30 s :

1. vérifie `GET http://127.0.0.1:10100/health` ; si le service ne répond pas et qu'aucun
   `magnitude-service.exe` ne tourne, lance `magnitude serve` (chemin stable
   `%LOCALAPPDATA%\Programs\Magnitude CLI\magnitude.exe`) ;
2. lit le modèle voulu dans `modele.txt` et sa résidence dans `magnitude models list --json` ;
   ne lance `models load` que si la résidence est `Idle`, `Unloaded` ou absente (jamais s'il est
   déjà `Ready` ou en cours de chargement) ; un modèle pas encore installé donne `model-missing` ;
3. attend `Ready` (15 min max ; à froid ≈ 3 min), envoie une requête de réchauffage (1 jeton,
   `reasoning_effort: none`) ;
4. écrit `status.json`.

Il n'arrête jamais Magnitude et ne décharge jamais de modèle. Une seule instance tourne à la fois
(mutex `Local\SooavoiceMagnitudeSuperviseur`).

Si l'enregistrement de la tâche était refusé, l'installateur se replie sur une valeur
`HKCU\...\Run\SooavoiceMagnitude` qui lance la même commande (sans relance automatique).
Sur ce PC (17/12/2026) la tâche s'est enregistrée sans admin : le repli n'est pas utilisé.

## Fichiers (`%LOCALAPPDATA%\Sooavoice\pilote\`)

- `magnitude-superviseur.ps1` : copie installée du script (modifier la source ici puis relancer l'installateur).
- `modele.txt` : modèle à charger (première ligne non vide et non commentée).
- `status.json` : état courant, UTF-8 sans BOM, par exemple
  `{"magnitude":"ready","modele":"hf:...","residence":"Ready","detail":"","maj":"2026-12-17T22:20:00+03:00","pid_superviseur":1234}`.
  Valeurs de `magnitude` : `starting`, `loading`, `ready`, `service-down`, `model-missing`, `model-failed`.
  Si `maj` a plus de ~1 min, le superviseur ne tourne plus.
- `magnitude-superviseur.log` : journal (rotation à 2 Mo vers `.log.1`).

## Vérifier l'état

```powershell
Get-Content "$env:LOCALAPPDATA\Sooavoice\pilote\status.json"
Get-Content "$env:LOCALAPPDATA\Sooavoice\pilote\magnitude-superviseur.log" -Tail 20
Get-ScheduledTask -TaskPath \Sooavoice\ | Get-ScheduledTaskInfo
& "$env:LOCALAPPDATA\Programs\Magnitude CLI\magnitude.exe" status
Invoke-RestMethod http://127.0.0.1:10100/health
```

Journaux Magnitude : `%USERPROFILE%\.magnitude\logs\service.log` et `inference.log`.

Relancer le superviseur : `Start-ScheduledTask -TaskPath \Sooavoice\ -TaskName Magnitude`
(sans effet s'il tourne déjà). Pour le redémarrer vraiment, arrêter d'abord son processus
`powershell.exe` (ligne de commande contenant `magnitude-superviseur.ps1`) ; cela n'arrête pas
Magnitude.

## Changer de modèle (par exemple Qwen4 → Holo4)

1. Le modèle doit être installé : `magnitude models list --json` → `acquisitionState._tag == "Installed"`.
2. Mettre son identifiant en première ligne utile de `%LOCALAPPDATA%\Sooavoice\pilote\modele.txt` :
   - Qwen4 : `hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf`
   - Holo4 : `hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf`
3. Le superviseur le voit en moins de 30 s : il charge le nouveau modèle (Magnitude n'en garde
   qu'un actif) puis le réchauffe.
4. Penser à la config Freefall (`%USERPROFILE%\.config\freefall\config.toml`) : `model` et,
   pour Holo4, `coordinate_space = "norm1000"`.

## Réglages Magnitude posés par l'installateur

- `"modelIdleTimeoutMinutes": null` dans `%USERPROFILE%\.magnitude\config.json` : plus de
  déchargement après 1 h d'inactivité (pris en compte au prochain démarrage de `serve`).
  Sauvegarde avant modification : `config.json.avant-pilote-<date>.bak`.
- `magnitude memory set --vram-reserve 3G` : garde 3 Go de VRAM libres pour Whisper quel que
  soit l'ordre de démarrage. **Attention : cette commande décharge le modèle actif** (limite
  appliquée à chaud) ; le superviseur le recharge. L'installateur ne la relance pas si la
  réserve est déjà de 3 Go.

## Installer / désinstaller

```powershell
# installer (ou mettre à jour le superviseur) puis démarrer la tâche
powershell -ExecutionPolicy Bypass -File scripts\pilote\installer-pilote.ps1
# installer sans démarrer
powershell -ExecutionPolicy Bypass -File scripts\pilote\installer-pilote.ps1 -SansDemarrer
# désinstaller : supprime la tâche (et le repli Run), arrête le superviseur, retire le script
powershell -ExecutionPolicy Bypass -File scripts\pilote\installer-pilote.ps1 -Desinstaller
# ... et remettre les réglages Magnitude par défaut (vram-reserve auto, délai d'inactivité 60 min)
powershell -ExecutionPolicy Bypass -File scripts\pilote\installer-pilote.ps1 -Desinstaller -RestaurerReglages
```

La désinstallation n'arrête pas Magnitude ; `modele.txt` et les journaux sont conservés.

## Freefall

Le « cerveau » ouvert par `freefall.cmd` (fenêtres « Freefall brain », `freefall.cli serve`)
ne sert pas au pilote et ne démarre pas automatiquement (aucune clé Run, raccourci de démarrage,
tâche ni service Freefall).
