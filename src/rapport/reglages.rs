//! Réglages montrés dans un rapport de problème : liste blanche. Une clé absente d'ici ne sort pas, même
//! son nom ; une valeur ne sort que si elle est un nombre, vrai ou faux, ou un choix connu.

use crate::config::Config;
use std::path::Path;
use toml::{Table, Value};

/// Comment montrer la valeur d'une clé.
#[derive(Clone, Copy)]
enum Forme {
    /// Nombre, vrai ou faux.
    Simple,
    Choix(&'static [&'static str]),
    Raccourci,
    /// Fichier de modèle : son nom s'il est livré avec Sooavoice.
    Modele,
    /// Texte ou liste : rempli ou non, sans son contenu.
    Presence,
}
use Forme::*;

const CLES: &[(&str, &[(&str, Forme)])] = &[
    ("", &[("version", Simple)]),
    ("hotkeys", &[("toggle", Raccourci), ("add_selection", Raccourci)]),
    ("audio", &[("device", Presence)]),
    (
        "vad",
        &[
            ("threshold", Simple), ("neg_threshold", Simple), ("min_speech_ms", Simple), ("min_silence_ms", Simple),
            ("max_segment_ms", Simple), ("pre_pad_ms", Simple), ("post_pad_ms", Simple), ("context_frames", Simple),
        ],
    ),
    (
        "engine",
        &[
            ("gpu_model", Modele), ("cpu_model", Modele), ("vad_model", Modele), ("prefer_gpu", Simple), ("min_free_vram_mb", Simple),
            ("gpu_slow_ms", Simple), ("language", Choix(&["fr"])), ("dictation_language", Choix(&["fr", "mg"])), ("gpu_beam_size", Simple),
            ("cpu_threads", Simple), ("flash_attn", Simple), ("use_prompt", Simple), ("max_prompt_chars", Simple),
        ],
    ),
    (
        "injection",
        &[
            ("mode", Choix(&["unicode", "clipboard", "auto"])), ("paste_threshold_chars", Simple), ("chunk_chars", Simple),
            ("chunk_delay_ms", Simple), ("modifier_wait_ms", Simple), ("paste_restore_delay_ms", Simple), ("join_window_s", Simple),
            ("continuation_case", Choix(&["smart", "keep"])), ("allow_terminals", Simple),
        ],
    ),
    (
        "ui",
        &[
            ("apparence", Choix(&["clair", "sombre", "windows"])), ("float_visible", Simple), ("float_size", Simple), ("apercu_direct", Simple),
        ],
    ),
    ("history", &[("enabled", Simple), ("retention_days", Simple)]),
    (
        "commands",
        &[
            ("paste_enabled", Simple), ("paste_remote", Simple), ("legacy_sooa", Simple), ("clean_enabled", Simple),
            ("clean_all_enabled", Simple), ("clean_words", Simple), ("clean_fallback_ctrl_backspace", Simple), ("enter_enabled", Simple),
            ("enter_min_pause_ms", Simple), ("enter_accept_soit", Simple), ("correct_enabled", Simple),
        ],
    ),
    ("log", &[("level", Choix(&["error", "warn", "info", "debug", "trace"])), ("log_text", Simple)]),
    ("maj", &[("chercher", Simple)]),
    (
        "meeting",
        &[
            ("hotkey_toggle", Raccourci), ("hotkey_pause", Raccourci), ("always_on_top", Simple), ("output_dir", Presence),
            ("segmentation_model", Modele), ("embedding_model", Modele), ("cluster_threshold", Simple), ("merge_similarity", Simple),
            ("min_group_seconds", Simple), ("remote_speakers", Simple), ("segmentation_step", Simple), ("voiceprint_threshold", Simple),
            ("live_threshold", Simple), ("diarization_threads", Simple), ("final_beam_size", Simple), ("verifier_mots", Simple),
            ("resumer", Simple),
        ],
    ),
    (
        "pilot",
        &[
            ("ecoute", Choix(&["touche", "mains_libres"])), ("cerveau", Choix(&["claude", "freefall"])), ("voix", Simple),
            ("voix_nom", Choix(&crate::voix::VOIX)), ("voix_vitesse", Simple), ("hotkey", Raccourci), ("quick_commands", Simple),
            ("confirmations", Choix(&["voix", "jamais", "toujours"])), ("max_turns", Simple), ("check_model", Simple), ("warm_up", Simple),
            ("stop_grace_s", Simple), ("confirm_timeout_s", Simple), ("task_timeout_s", Simple), ("connaissance", Simple),
            ("seuil_correspondance", Simple), ("repli_menu_demarrer", Simple), ("sites_visites_min", Simple), ("sites_jours", Simple),
            ("rescan_minutes", Simple),
        ],
    ),
    (
        "correcteur",
        &[
            ("materiel", Choix(&["auto", "gpu", "cpu", "sans-modele"])), ("modele", Presence), ("carte", Presence), ("arret_minutes", Simple),
            ("delai_ms", Simple), ("dossier_llama", Presence), ("correction_auto", Simple), ("delai_silence_s", Simple),
        ],
    ),
];

/// Lignes du rapport, lues dans `config.toml` tel qu'il est (jamais corrigé ni renommé).
pub fn lire(fichier: &Path) -> Vec<String> {
    let texte = match std::fs::read_to_string(fichier) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return vec!["config.toml absent : réglages d'origine.".into()],
        Err(_) => return vec!["config.toml illisible.".into()],
    };
    decrire(&texte)
}

pub fn decrire(texte: &str) -> Vec<String> {
    let texte = texte.strip_prefix('\u{feff}').unwrap_or(texte);
    // L'erreur de lecture citerait la ligne fautive.
    let Ok(t) = texte.parse::<Table>() else { return vec!["config.toml invalide (contenu non montré).".into()] };
    let origine = match Value::try_from(Config::default()) {
        Ok(Value::Table(t)) => t,
        _ => Table::new(),
    };
    let mut l = Vec::new();
    for (section, cles) in CLES {
        let (Some(valeurs), d) = (table(&t, section), table(&origine, section)) else { continue };
        for (cle, forme) in *cles {
            let Some(v) = valeurs.get(*cle) else { continue };
            let point = if section.is_empty() { "" } else { "." };
            let change = !d.and_then(|d| d.get(*cle)).is_some_and(|o| pareil(o, v));
            // Une valeur absente à l'origine (micro, dossier) se voit déjà.
            let marque = if change && !matches!(forme, Presence) { "   (modifié)" } else { "" };
            l.push(format!("{section}{point}{cle} = {}{marque}", montrer(v, *forme)));
        }
    }
    let relais = t.get("relays").and_then(Value::as_array).map_or(0, Vec::len);
    l.push(format!("ordinateurs Linux associés : {relais}"));
    l
}

fn table<'a>(t: &'a Table, section: &str) -> Option<&'a Table> {
    if section.is_empty() { Some(t) } else { t.get(section)?.as_table() }
}

fn pareil(a: &Value, b: &Value) -> bool {
    match (reel(a), reel(b)) {
        // `f32` relu en `f64`.
        (Some(a), Some(b)) => (a - b).abs() < 1e-5,
        _ => a == b,
    }
}

fn reel(v: &Value) -> Option<f64> {
    v.as_float().or_else(|| v.as_integer().map(|n| n as f64))
}

const AUTRE: &str = "(autre valeur, non montrée)";

fn montrer(v: &Value, forme: Forme) -> String {
    match forme {
        Simple => match v {
            Value::Boolean(b) => if *b { "oui" } else { "non" }.into(),
            Value::Integer(n) if n.unsigned_abs() < 10_000_000 => n.to_string(),
            Value::Float(x) if x.abs() < 1e7 => ((x * 1e4).round() / 1e4).to_string(),
            _ => AUTRE.into(),
        },
        Choix(c) => c.iter().find(|c| v.as_str() == Some(**c)).map_or(AUTRE.into(), |c| c.to_string()),
        Raccourci => match v.as_str() {
            Some("") => "aucun".into(),
            Some(s) if raccourci(s) => s.into(),
            _ => AUTRE.into(),
        },
        Modele => {
            super::modeles::NOMS.iter().find(|(n, _)| v.as_str() == Some(*n)).map_or("modèle personnel (nom non montré)".into(), |(n, _)| n.to_string())
        }
        Presence => match v {
            Value::String(s) if s.is_empty() => "d'origine".into(),
            Value::Array(a) if a.is_empty() => "d'origine".into(),
            _ => "choisi (non montré)".into(),
        },
    }
}

/// « Ctrl+Alt+Space » : des touches, et rien d'autre.
fn raccourci(s: &str) -> bool {
    const TOUCHES: &[&str] = &[
        "Ctrl", "Control", "Alt", "Shift", "Super", "Win", "Space", "Enter", "Tab", "Escape", "Esc", "Backspace", "Delete", "Insert", "Home", "End",
        "PageUp", "PageDown", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Up", "Down", "Left", "Right", "Pause", "ScrollLock", "PrintScreen",
    ];
    let touche = |t: &str| {
        let nu = t.strip_prefix("Key").or_else(|| t.strip_prefix("Digit")).or_else(|| t.strip_prefix("Numpad")).unwrap_or(t);
        let f = t.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n));
        TOUCHES.iter().any(|x| x.eq_ignore_ascii_case(t)) || f || (nu.len() == 1 && nu.bytes().all(|b| b.is_ascii_alphanumeric()))
    };
    let l: Vec<&str> = s.split('+').collect();
    (2..=5).contains(&l.len()) && l.iter().all(|t| touche(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reglages_d_origine_tous_montres() {
        let c = Config { relays: vec![Default::default()], ..Default::default() };
        let l = decrire(&c.to_toml_string().unwrap());
        assert!(l.iter().all(|l| !l.contains("(modifié)") && !l.contains(AUTRE) && !l.contains("personnel")), "{l:#?}");
        assert!(l.contains(&"hotkeys.toggle = Ctrl+Alt+Space".to_string()) && l.contains(&"vad.neg_threshold = 0.35".to_string()), "{l:#?}");
        assert!(l.contains(&"ordinateurs Linux associés : 1".to_string()));
        // Chaque clé de la liste existe : une faute de frappe la ferait disparaître sans bruit.
        let v = Value::try_from(Config::default()).unwrap();
        for (section, cles) in CLES {
            for (cle, _) in *cles {
                // Absentes tant qu'elles ne sont pas remplies.
                if ["device", "output_dir"].contains(cle) {
                    continue;
                }
                assert!(table(v.as_table().unwrap(), section).unwrap().contains_key(*cle), "{section}.{cle}");
            }
        }
    }

    #[test]
    fn valeurs_changees_ou_etranges() {
        let l = decrire(
            "[engine]\nprefer_gpu = false\ngpu_model = 'D:\\secret\\m.bin'\nlanguage = 'secret'\ncpu_threads = 'secret'\ninconnu = 'secret'\n\
             [hotkeys]\ntoggle = 'secret+a'\n[secret]\nsecret = 1\n[pilot]\nmax_turns = 33612345678\nconsignes = 'secret'\nhotkey = 'Ctrl+Alt+F9'",
        );
        let t = l.join("\n");
        assert!(!t.contains("secret") && !t.contains("336") && !t.contains("consignes"), "{t}");
        assert!(t.contains("engine.prefer_gpu = non   (modifié)") && t.contains("pilot.hotkey = Ctrl+Alt+F9   (modifié)"), "{t}");
        assert_eq!(decrire("mot de passe secret = = 3"), ["config.toml invalide (contenu non montré)."]);
    }
}
