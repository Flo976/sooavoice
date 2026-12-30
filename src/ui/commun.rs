//! Ce que toutes les interfaces partagent : données échangées avec l'App, contrôles de saisie et textes.
//! Aucun appel au système. Les modules `dialogs`, `forms` et `meeting_window` réexportent ce qui les
//! concerne : les chemins habituels restent valables.

use crate::types::{HistoryEntry, HotkeySettings, Replacement};

// ------------------------------------------------------------------ dialogues

/// Nombre maximal d'entrées affichées dans l'historique.
pub const HISTORY_MAX: usize = 200;
/// Longueur maximale d'un mot ou nom ajouté au vocabulaire.
pub const WORD_MAX_CHARS: usize = 60;
/// Nombre maximal de mots d'une entrée de vocabulaire.
pub const WORD_MAX_WORDS: usize = 5;

/// Fonction de validation d'un raccourci fournie par l'App.
pub type HotkeyValidator = fn(&str) -> Result<(), String>;

/// Nettoie et valide un mot ou nom propre à ajouter au vocabulaire.
pub fn validate_word(input: &str) -> Result<String, String> {
    let word = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if word.is_empty() {
        return Err("Saisissez un mot ou un nom.".into());
    }
    if word.chars().count() > WORD_MAX_CHARS {
        return Err(format!("Trop long : {WORD_MAX_CHARS} caractères au maximum."));
    }
    if word.split(' ').count() > WORD_MAX_WORDS {
        return Err(format!("Trop de mots : {WORD_MAX_WORDS} au maximum."));
    }
    Ok(word)
}

/// Nettoie et valide une règle de remplacement.
pub fn validate_replacement(from: &str, to: &str, existing: &[Replacement]) -> Result<Replacement, String> {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (from, to) = (norm(from), norm(to));
    if from.is_empty() || to.is_empty() {
        return Err("Remplissez les deux champs.".into());
    }
    if from == to {
        return Err("Les deux formes sont identiques.".into());
    }
    if from.chars().count() > 100 || to.chars().count() > 100 {
        return Err("Trop long : 100 caractères au maximum.".into());
    }
    if existing.iter().any(|r| r.from.to_lowercase() == from.to_lowercase() && r.to == to) {
        return Err("Cette règle existe déjà.".into());
    }
    Ok(Replacement { from, to })
}

/// Valide les deux raccourcis avec la fonction fournie par l'App, et vérifie qu'ils diffèrent.
pub fn validate_hotkeys(
    toggle: &str,
    add_selection: &str,
    validate: fn(&str) -> Result<(), String>,
) -> Result<HotkeySettings, String> {
    let (toggle, add_selection) = (toggle.trim().to_string(), add_selection.trim().to_string());
    validate(&toggle).map_err(|e| format!("Écoute : {e}"))?;
    validate(&add_selection).map_err(|e| format!("Ajout de la sélection : {e}"))?;
    let canon = |s: &str| {
        let mut parts: Vec<String> = s.split('+').map(|p| p.trim().to_lowercase()).collect();
        let key = parts.pop().unwrap_or_default();
        parts.sort();
        parts.push(key);
        parts.join("+")
    };
    if canon(&toggle) == canon(&add_selection) {
        return Err("Les deux raccourcis doivent être différents.".into());
    }
    Ok(HotkeySettings { toggle, add_selection })
}

/// Libellé d'une règle dans la liste.
pub fn replacement_line(r: &Replacement) -> String {
    format!("{}  →  {}", r.from, r.to)
}

/// Ligne d'historique : « 01/11/2026 17:23  WINWORD.EXE  texte », ou pour une autre machine
/// « 02/11/2026 06:13  → écran ubuntu-2823a28e : copié  texte ».
pub fn history_line(e: &HistoryEntry) -> String {
    let text = e.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(dest) = e.dest.as_deref().filter(|d| !d.trim().is_empty()) {
        return format!("{}  {}  {}", e.at.format("%d/%m/%Y %H:%M"), dest.trim(), text);
    }
    let app = if e.app.trim().is_empty() { "?" } else { e.app.trim() };
    let flag = match (e.delivered, e.in_clipboard) {
        (true, _) => "",
        (false, true) => "  [non tapé, laissé dans le presse-papiers]",
        (false, false) => "  [non tapé]",
    };
    format!("{}  {}  {}{}", e.at.format("%d/%m/%Y %H:%M"), app, text, flag)
}

/// Texte complet de l'historique (lignes Windows `\r\n`), au plus `HISTORY_MAX` entrées.
pub fn history_text(entries: &[HistoryEntry]) -> String {
    if entries.is_empty() {
        return "Aucune dictée dans l'historique.".into();
    }
    entries.iter().take(HISTORY_MAX).map(history_line).collect::<Vec<_>>().join("\r\n")
}

// ------------------------------------------------------------------ fin de réunion

/// Un intervenant à nommer.
#[derive(Debug, Clone, PartialEq)]
pub struct NamingSpeaker {
    pub id: String,
    /// « Intervenant 2 ».
    pub label: String,
    /// Couleur de l'intervenant (1, 2, 3…).
    pub color_index: usize,
    /// Nom proposé (voix reconnue) ou vide.
    pub name: String,
    /// Voix reconnue (nom, score).
    pub matched: Option<(String, f32)>,
    /// Meilleur score obtenu (même sous le seuil).
    pub best_score: Option<f32>,
    /// Empreinte calculée (sinon la case de mémorisation est désactivée).
    pub has_embedding: bool,
    pub excerpt: String,
    /// Extrait audio disponible (avant suppression de l'audio temporaire).
    pub can_listen: bool,
    /// Temps de parole attribué (secondes).
    pub speech_seconds: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamingData {
    pub title: String,
    /// « 52 min · 3 intervenants ».
    pub summary: String,
    pub speakers: Vec<NamingSpeaker>,
    /// Nombre d'interlocuteurs distants imposé pour le regroupement affiché (None = automatique).
    pub remote: Option<usize>,
    /// Le regroupement peut être refait (« Ils étaient N »).
    pub can_regroup: bool,
}

/// Nombres de personnes à distance proposés à l'écran de nommage (en plus d'« Auto »).
pub const REGROUP_CHOICES: [usize; 4] = [1, 2, 3, 4];

/// Résultat du nommage : (id, nom saisi, consentement à la mémorisation).
#[derive(Debug, Clone, PartialEq)]
pub struct NamingResult {
    pub title: String,
    pub entries: Vec<(String, String, bool)>,
    /// Place de l'écran validé par son bouton : la suite s'ouvre là. None : écran fermé (croix, Échap),
    /// l'utilisateur a voulu en rester là.
    pub suite: Option<(i32, i32, i32, i32)>,
}

/// Ligne de la liste des empreintes.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceprintRow {
    pub id: String,
    pub name: String,
    pub detail: String,
}

/// Résultats des formulaires, envoyés à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum FormResult {
    Named(NamingResult),
    Title(String),
    /// Écouter l'extrait de cet intervenant.
    Listen(String),
    DeleteVoiceprint { id: String, name: String },
    /// « Personnes à distance » (None = revenir au regroupement automatique), avec le titre déjà saisi.
    Regroup { remote: Option<usize>, title: String },
}

// ------------------------------------------------------------------ fenêtre de la réunion

/// Intervenant affiché : 0 = moi, 1… = autres.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSpeaker {
    pub index: usize,
    pub label: String,
}

/// Étape de la réunion vue par la fenêtre.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Recording,
    Paused,
    /// Passe finale en cours (texte d'avancement).
    Finalizing(String),
    /// Écran de nommage ouvert.
    Naming,
    /// Transcription enregistrée dans ce dossier.
    Done(std::path::PathBuf),
    Failed(String),
}

/// Actions de la fenêtre, envoyées à l'App.
#[derive(Debug, Clone, PartialEq)]
pub enum MeetingUiAction {
    Pause,
    Resume,
    Stop,
    EditTitle,
    TogglePin,
    OpenFolder,
    /// Fenêtre fermée après la réunion.
    Closed,
    /// Position et taille (pixels écran) à retenir.
    Placed(i32, i32, i32, i32),
    /// Nombre d'interlocuteurs distants annoncé (None = automatique).
    Remote(Option<usize>),
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::types::BackendKind;
    use chrono::{Local, TimeZone};

    #[test]
    fn word_validation() {
        assert_eq!(validate_word("  Sooatek \t"), Ok("Sooatek".into()));
        assert_eq!(validate_word("Jean   Dupont\r\n"), Ok("Jean Dupont".into()));
        assert!(validate_word("   ").is_err());
        assert!(validate_word(&"a".repeat(61)).is_err());
        assert!(validate_word("un deux trois quatre cinq six").is_err());
        assert_eq!(validate_word("l’Île-Sainte-Marie"), Ok("l’Île-Sainte-Marie".into()));
    }

    #[test]
    fn replacement_validation() {
        let existing = vec![Replacement { from: "soatek".into(), to: "Sooatek".into() }];
        assert_eq!(
            validate_replacement(" so a tek ", "Sooatek", &[]),
            Ok(Replacement { from: "so a tek".into(), to: "Sooatek".into() })
        );
        assert!(validate_replacement("", "x", &[]).is_err());
        assert!(validate_replacement("x", "  ", &[]).is_err());
        assert!(validate_replacement("abc", "abc", &[]).is_err());
        assert!(validate_replacement("SOATEK", "Sooatek", &existing).is_err());
        // Même forme fautive, nouvelle cible : autorisé (l'App remplace la règle).
        assert!(validate_replacement("soatek", "SOOATEK", &existing).is_ok());
    }

    pub(in crate::ui) fn ok_validator(s: &str) -> Result<(), String> {
        if s.contains('+') { Ok(()) } else { Err("invalide".into()) }
    }

    #[test]
    fn hotkey_validation() {
        assert_eq!(
            validate_hotkeys(" Ctrl+Alt+Space ", "Ctrl+Alt+M", ok_validator),
            Ok(HotkeySettings { toggle: "Ctrl+Alt+Space".into(), add_selection: "Ctrl+Alt+M".into() })
        );
        assert!(validate_hotkeys("Space", "Ctrl+Alt+M", ok_validator).unwrap_err().starts_with("Écoute"));
        assert!(validate_hotkeys("Ctrl+Alt+M", "M", ok_validator).unwrap_err().starts_with("Ajout"));
        assert!(validate_hotkeys("Ctrl+Alt+M", "alt+ctrl+m", ok_validator).is_err());
    }

    #[test]
    fn history_lines() {
        let e = HistoryEntry {
            at: Local.with_ymd_and_hms(2026, 11, 1, 17, 5, 0).single().unwrap(),
            app: "WINWORD.EXE".into(),
            text: "Bonjour,\nc’est un essai.".into(),
            delivered: true,
            in_clipboard: false,
            latency_ms: 300,
            backend: BackendKind::Gpu,
            dest: None,
        };
        assert_eq!(history_line(&e), "01/11/2026 17:05  WINWORD.EXE  Bonjour, c’est un essai.");
        let mut e2 = e.clone();
        e2.delivered = false;
        e2.app = String::new();
        assert!(history_line(&e2).contains("?  Bonjour"));
        assert!(history_line(&e2).ends_with("[non tapé]"));
        e2.in_clipboard = true;
        assert!(history_line(&e2).ends_with("[non tapé, laissé dans le presse-papiers]"));
        let mut e3 = e2.clone();
        e3.dest = Some("→ écran ubuntu-2823a28e : copié".into());
        assert_eq!(history_line(&e3), "01/11/2026 17:05  → écran ubuntu-2823a28e : copié  Bonjour, c’est un essai.");
        assert_eq!(history_text(&[]), "Aucune dictée dans l'historique.");
        let many = vec![e; HISTORY_MAX + 10];
        assert_eq!(history_text(&many).split("\r\n").count(), HISTORY_MAX);
    }
}
