# Aperçu en direct — plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans. Steps use `- [ ]`.

**Goal:** montrer la phrase en cours de dictée dans une bulle, sans rien changer à la phrase finale.

**Architecture:** `apercu::Apercu` (partagé, `Arc`) relie le thread audio, qui propose l'audio de la
phrase en cours, au thread moteur, qui le transcrit et émet `EngineEvent::Apercu`. Un numéro de phrase
augmente à chaque phrase close : il périme les demandes et interrompt la passe en cours.
`ui::apercu` dessine la bulle.

**Tech Stack:** Rust 2024, whisper-rs 0.16, Win32 (crate windows 0.62), crossbeam.

**Spec:** `docs/superpowers/specs/2026-12-28-apercu-direct-design.md`

## Global Constraints

- Intervalle 600 ms ; suspension de 10 s après une passe de plus de 300 ms. Extinction seule : 3 s.
- `apercu_direct` = false par défaut. Libellé du menu : « Aperçu en direct ».
- Jamais de texte provisoire dans le journal. Aucune nouvelle dépendance.
- `set_abort_callback_safe` de whisper-rs 0.16 est incorrecte (pointeur relu sous un autre type) :
  rappel C écrit à la main.

## Review Focus

1. Parole continue au-delà de 18 s : la bulle de la suite ne doit pas être effacée par la frappe du
   début → `App` compare les numéros de phrase (tâche 4, `apercu_a_retirer`).
2. Phrase finale pendant une passe : interrompue, texte final identique (tâche 2, test réel).
3. Réglage éteint pendant une passe : rien ne s'affiche ensuite (tâche 1).
4. Toux (phrase jetée sans segment) : la passe en cours est périmée (tâche 3).
5. Mot plus large que la bulle : pas de boucle ni de ligne vide (tâche 4).

### Task 1: `src/apercu.rs`
**Produces:** `Apercu::new(actif: bool) -> Apercu` (Clone) ; `set_actif(bool)`, `actif()`,
`phrase() -> u64`, `phrase_close()`, `proposer(debut: Instant, now: Instant, f: impl FnOnce() -> Vec<f32>) -> bool`,
`demandes() -> Receiver<Demande>`, `perimee(&Demande) -> bool`, `finie(Duration, complete: bool)` ;
`Demande { phrase: u64, samples: Vec<f32> }`.
- [ ] Tests : pas avant 600 ms ; une seule demande à la fois ; suspension ; phrase close ou réglage éteint → périmée ; éteint → rien.
- [ ] Code, tests verts.

### Task 2: moteur (`src/engine.rs`, `src/types.rs`)
**Produces:** `EngineHandle::brancher_apercu(Apercu)`, `EngineEvent::Apercu { phrase: u64, text: String }`,
`Core::apercu(&mut self, &Demande, &VocabSnapshot, &Apercu) -> Option<String>`.
- [ ] Glouton, interruption par `perimee`, ni bascule CPU ni `SlowMonitor` ; ignoré hors GPU, en malgache, à distance, ou si une phrase finale attend.
- [ ] Test réel (`--ignored`) : interruption rapide, puis transcription finale identique.

### Task 3: audio (`src/vad.rs`, `src/audio.rs`)
**Produces:** `Segmenter::en_cours() -> Option<(Instant, &[Frame])>` réduit à `apercu_debut() -> Option<Instant>` et
`apercu_samples() -> Vec<f32>` ; `AudioOptions.apercu: Option<Apercu>`.
- [ ] Tests : rien au repos, en pilote, touche tenue, en réunion ; échantillons = marge avant + parole.
- [ ] `feed` propose ; phrase finie, jetée ou arrêt → `phrase_close()`.

### Task 4: bulle, réglage, menu, App
**Produces:** `ui::apercu::{montrer(&str), fermer()}`, `mise_en_lignes(&[&str], impl Fn(&str)->i32, i32) -> (Vec<String>, bool)`,
`UiSettings.apercu_direct`, `MenuState.apercu_direct`, `MenuAction::ToggleApercu`, `apercu_a_retirer(montree: u64, courante: u64) -> bool`.
- [ ] Tests de mise en lignes, menu, configuration, règle de retrait ; capture PNG hors écran.
- [ ] Documentation : UTILISATION, ARCHITECTURE, MESURES.

### Task 5: vérification
- [ ] Suite complète, essais réels sur GPU, build CUDA, relecture indépendante de la branche.
