//! Journal nettoyé pour un rapport de problème.
//!
//! Liste blanche (`messages.txt`) : une ligne n'est jamais recopiée. Elle est reconnue, puis réécrite avec
//! le texte fixe de la liste ; seuls sortent en plus des nombres, oui ou non, et les mots de [`MOTS`]. Une
//! ligne inconnue ne laisse que son heure et son niveau.

use crate::types::BackendState;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::LazyLock;

/// Lignes gardées, les plus récentes.
const LIGNES_MAX: usize = 400;
/// Lu à la fin de chaque fichier.
const LU_MAX: u64 = 512 * 1024;
const FICHIERS: usize = 3;

const MASQUE: &str = "(masqué)";
const DETAIL: &str = "(détail masqué)";

/// Suivi du numéro d'une erreur du système.
const ERREUR: &str = if cfg!(windows) { "erreur Windows" } else { "erreur du système" };

/// Fils nommés par le code.
const FILS: &[&str] = &[
    "main", "sv-annuler", "sv-appairage", "sv-audio", "sv-canal", "sv-canal-claude", "sv-canal-client", "sv-canal-garde",
    "sv-canal-lecture", "sv-canal-veille", "sv-claude", "sv-connaissance", "sv-connaissance-lecture", "sv-controle",
    "sv-copie", "sv-correct", "sv-distant", "sv-dossier", "sv-empreintes", "sv-engine", "sv-input", "sv-lecture", "sv-maj", "sv-maj-relais", "sv-maj-restes",
    "sv-mots", "sv-orthographe", "sv-output", "sv-pilote", "sv-pilote-erreurs", "sv-pilote-prechauffage",
    "sv-pilote-sortie", "sv-preavis-ordre", "sv-rapport", "sv-reunion-etiq", "sv-reunion-fin", "sv-reunion-rec", "sv-recherche", "sv-resume",
    "sv-resume-perime",
    "sv-screen", "sv-selection", "sv-touche", "sv-verrou-garde", "sv-voix",
    // Linux et Mac
    #[cfg(not(windows))]
    "sv-capacites",
    #[cfg(not(windows))]
    "sv-economiseur",
    #[cfg(not(windows))]
    "sv-extrait",
    #[cfg(not(windows))]
    "sv-gardien",
    #[cfg(not(windows))]
    "sv-instance",
    #[cfg(not(windows))]
    "sv-ouvrir",
    #[cfg(not(windows))]
    "sv-session",
    #[cfg(not(windows))]
    "sv-signaux",
    #[cfg(not(windows))]
    "sv-theme",
    #[cfg(not(windows))]
    "sv-trousseau",
    #[cfg(not(windows))]
    "sv-verrou",
    #[cfg(not(windows))]
    "sv-voix-liste",
];

/// Valeurs de texte qui peuvent sortir, écrites par le code. « # » : un nombre. Une valeur composée
/// (« non tapé : …; … ») est lue morceau par morceau.
const MOTS: &[&str] = &[
    // calcul
    "Gpu", "Cpu", "Distant", "carte NVIDIA", "carte graphique", "processeur", "sans modèle",
    // état d'écoute
    "micro coupé", "dictée", "mode pilote", "touche", "mains_libres",
    // segments jetés
    "pas de parole (no_speech = #)", "vide après nettoyage", "hallucination connue", "recopie du prompt",
    // frappe
    "tapé (# unités)", "collé", "# car. tapés", "presse-papiers : oui", "presse-papiers : non", "Ctrl+V envoyé", "Entrée envoyée",
    "inchangé", "tapé, champ relu différent", "# mots, # caractères, # Retour arrière", "repli Ctrl+Retour arrière ×#",
    "# Retour arrière, # caractères tapés", "# Retour arrière, # caractères tapés (saisie pendant)",
    "fenêtre administrateur", "fenêtre protégée (droits illisibles)", "touche Ctrl, Alt, Maj ou Win enfoncée",
    "aucune fenêtre active", "la fenêtre active est celle de Sooavoice (menu ou icône)",
    "la fenêtre active est la barre des tâches ou le bureau", "un menu est ouvert",
    "écran verrouillé ou fenêtre de sécurité Windows", "collage non confirmé par l'application",
    #[cfg(not(windows))]
    crate::sys::textes::ECRAN_VERROUILLE,
    #[cfg(not(windows))]
    crate::sys::textes::TOUCHE_ENFONCEE,
    #[cfg(target_os = "macos")]
    "la fenêtre active est le Dock ou le bureau",
    "non", "oui", "fin ajoutée sans correction", "commencée dans une autre fenêtre", "correction interrompue",
    "« soit » non accepté (enter_accept_soit = false)", "pause insuffisante avant (# ms)", "pause insuffisante après (# ms)",
    "pause insuffisante, phrase précédente inachevée (# ms)", "smart", "keep",
    // autre écran
    "Synergy absent", "journal Synergy", "fenêtre SynergyDesk", "curseur caché au centre", "curseur sur Windows",
    // pilote
    "micro", "essai", "local", "controle", "quick", "apprend", "delegue", "arrange", "session", "tache", "court", "vide",
    "aucune réponse", "réponse inachevée", "connexion demandée", "abandon", "conversation trop longue", "fenêtre illisible", "autre",
    "sortie du mode pilote", "session verrouillée", "arrêt de Sooavoice",
];

/// Débuts de valeurs composées.
const DEBUTS: &[&str] = &["non tapé : ", "refusé : ", "non écrit : ", "interrompu : ", "frappe interrompue, original retapé : "];

struct Entree {
    /// Morceaux fixes, séparés par des nombres.
    morceaux: Vec<&'static str>,
    /// Ce qui suit le texte fixe est masqué.
    suite: Suite,
    /// Champ, et s'il est toujours masqué.
    champs: Vec<(&'static str, bool)>,
    longueur: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Suite {
    Rien,
    Masquee,
    Motif,
}

static LISTE: LazyLock<Vec<Entree>> = LazyLock::new(|| {
    let mut l: Vec<Entree> = include_str!("messages.txt").lines().filter(|l| !l.starts_with("# ") && !l.trim().is_empty()).map(entree).collect();
    // Le texte fixe le plus long d'abord : « audio : » ne prend pas la place d'un message plus précis.
    l.sort_by_key(|e| std::cmp::Reverse(e.longueur));
    l
});

fn entree(ligne: &'static str) -> Entree {
    let (texte, champs) = ligne.split_once(" | ").unwrap_or((ligne, ""));
    let (texte, suite) = match (texte.strip_suffix("*motif"), texte.strip_suffix('*')) {
        (Some(t), _) => (t, Suite::Motif),
        (_, Some(t)) => (t, Suite::Masquee),
        _ => (texte, Suite::Rien),
    };
    Entree {
        morceaux: texte.split('#').collect(),
        suite,
        champs: champs.split_whitespace().map(|c| c.strip_prefix('-').map_or((c, false), |c| (c, true))).collect(),
        longueur: texte.len(),
    }
}

/// Nombre en tête de `s` : ce nombre et la suite.
fn nombre_en_tete(s: &str) -> Option<(&str, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    ((1..=10).contains(&n) && !numero(&s[..n])).then(|| s.split_at(n))
}

/// Le code n'écrit jamais de zéro devant un nombre : c'est un numéro (de téléphone, par exemple).
fn numero(s: &str) -> bool {
    s.len() > 1 && s.starts_with('0')
}

impl Entree {
    /// Le message réécrit, et ce qui le suit dans la ligne.
    fn lire<'a>(&self, message: &'a str) -> Option<(String, &'a str)> {
        let mut reste = message.strip_prefix(self.morceaux[0])?;
        let mut ecrit = self.morceaux[0].to_string();
        for m in &self.morceaux[1..] {
            let (n, suite) = nombre_en_tete(reste)?;
            ecrit.push_str(n);
            ecrit.push_str(m);
            reste = suite.strip_prefix(m)?;
        }
        // Un message sans suite prévue est suivi de la fin de la ligne ou de champs, de rien d'autre.
        let champ = reste.strip_prefix(' ').is_some_and(|r| r.split_once('=').is_some_and(|(n, _)| nom_de_champ(n)));
        (self.suite != Suite::Rien || reste.is_empty() || champ).then_some((ecrit, reste))
    }

    fn ecrire(&self, mut ecrit: String, reste: &str) -> String {
        match self.suite {
            Suite::Rien => ecrit.push_str(&champs(&self.champs, reste)),
            Suite::Motif => ecrit.push_str(&motif(reste)),
            Suite::Masquee => {
                ecrit.truncate(ecrit.trim_end_matches([' ', '(']).len());
                ecrit.push(' ');
                ecrit.push_str(&detail(reste));
            }
        }
        ecrit
    }
}

fn nom_de_champ(n: &str) -> bool {
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Cause d'un passage au processeur, parmi les phrases toutes faites de [`BackendState::motif`].
pub fn motif(raison: &str) -> String {
    if raison.contains("ne répond pas") {
        return "l'autre ordinateur ne répond pas".into();
    }
    BackendState::CpuFallback { reason: raison.into() }.motif()
}

/// Un détail ne laisse sortir que ses codes d'erreur du système.
fn detail(texte: &str) -> String {
    let mut codes: Vec<String> = Vec::new();
    for mot in texte.split(|c: char| !c.is_ascii_alphanumeric()) {
        if code_windows(mot) && !codes.iter().any(|c| c == mot) && codes.len() < 3 {
            codes.push(mot.into());
        }
    }
    for suite in texte.split("(os error ").skip(1) {
        if let Some((n, _)) = suite.split_once(')')
            && n.len() <= 5
            && n.bytes().all(|b| b.is_ascii_digit())
            && !n.is_empty()
            && codes.len() < 4
        {
            codes.push(format!("{ERREUR} {n}"));
        }
    }
    if codes.is_empty() { DETAIL.into() } else { format!("(détail masqué ; {})", codes.join(", ")) }
}

/// HRESULT ou NTSTATUS d'échec : « 0x », puis 8 chiffres dont le premier est 8 ou C.
fn code_windows(mot: &str) -> bool {
    let Some(h) = mot.strip_prefix("0x") else { return false };
    h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit()) && matches!(h.as_bytes()[0], b'8' | b'c' | b'C')
}

/// Linux : 128 + le signal, ou 101, écrit par `app::run` comme un code de Windows (« 0x00000086 »).
fn code_de_sortie(mot: &str) -> bool {
    !cfg!(windows) && mot.strip_prefix("0x000000").is_some_and(|h| h.len() == 2 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Champs d'une ligne : dans l'ordre de la liste, certains pouvant manquer (valeur absente).
fn champs(connus: &[(&'static str, bool)], reste: &str) -> String {
    let mut ecrit = String::new();
    let mut reste = reste;
    let mut rang = 0;
    while let Some((nom, apres)) = reste.strip_prefix(' ').and_then(|r| r.split_once('=')) {
        let Some(i) = connus[rang..].iter().position(|(n, _)| *n == nom) else { break };
        let (nom, toujours) = connus[rang + i];
        rang += i + 1;
        let (valeur, suite) = couper(apres, &connus[rang..]);
        let v = if toujours { None } else { valeur_sure(valeur) };
        ecrit.push_str(&format!(" {nom}={}", v.as_deref().unwrap_or(MASQUE)));
        // Dans une valeur masquée, un « = » peut imiter un champ : la suite n'est plus sûre.
        if v.is_none() && !valeur.starts_with('"') && valeur.contains('=') {
            ecrit.push_str(" …");
            return ecrit;
        }
        reste = suite;
    }
    if !reste.is_empty() {
        ecrit.push_str(" …");
    }
    ecrit
}

/// Sépare une valeur de la suite. Entre guillemets, elle va jusqu'au guillemet fermant ; sinon jusqu'au
/// prochain champ connu, qui est le dernier de ce nom dans la ligne.
fn couper<'a>(s: &'a str, suivants: &[(&'static str, bool)]) -> (&'a str, &'a str) {
    if let Some(r) = s.strip_prefix('"') {
        let mut echappe = false;
        for (i, c) in r.char_indices() {
            match c {
                _ if echappe => echappe = false,
                '\\' => echappe = true,
                '"' => return s.split_at(i + 2),
                _ => {}
            }
        }
        return (s, "");
    }
    let fin = suivants.iter().filter_map(|(n, _)| s.rfind(&format!(" {n}="))).min().unwrap_or(s.len());
    s.split_at(fin)
}

fn valeur_sure(v: &str) -> Option<String> {
    let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(v);
    let nu = v.strip_prefix("Some(").and_then(|v| v.strip_suffix(')')).unwrap_or(v);
    if matches!(nu, "true" | "false" | "None") || nombre(nu) || code_windows(nu) || code_de_sortie(nu) || mot_connu(v) {
        return Some(v.into());
    }
    let (debut, corps) = DEBUTS.iter().find_map(|d| v.strip_prefix(d).map(|c| (*d, c)))?;
    let morceaux: Vec<&str> = corps.split(" ; ").map(|m| if mot_connu(m) { m } else { MASQUE }).collect();
    Some(format!("{debut}{}", morceaux.join(" ; ")))
}

/// Entier ou décimal court, ou numéro de version à trois nombres : jamais une adresse (quatre nombres).
fn nombre(v: &str) -> bool {
    let v = v.strip_prefix('-').unwrap_or(v);
    let parts: Vec<&str> = v.split('.').collect();
    let chiffres = v.len() - (parts.len() - 1);
    // `f32` écrit par `f64` : beaucoup de décimales, mais un seul point.
    let max = if parts.len() == 2 && parts[0].len() <= 7 { 20 } else { 10 };
    parts.len() <= 3 && chiffres <= max && !numero(parts[0]) && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Compare à [`MOTS`], chaque nombre remplacé par « # ».
fn mot_connu(v: &str) -> bool {
    if v.len() > 200 {
        return false;
    }
    let mut modele = String::new();
    let mut nombre_en_cours = String::new();
    for c in v.chars().chain(['\0']) {
        if c.is_ascii_digit() || (c == '.' && !nombre_en_cours.is_empty() && !nombre_en_cours.contains('.')) {
            nombre_en_cours.push(c);
            continue;
        }
        if !nombre_en_cours.is_empty() {
            if nombre_en_cours.trim_end_matches('.').len() > 8 {
                return false;
            }
            modele.push('#');
            modele.push_str(if nombre_en_cours.ends_with('.') { "." } else { "" });
            nombre_en_cours.clear();
        }
        if c != '\0' {
            modele.push(c);
        }
    }
    MOTS.contains(&modele.as_str())
}

/// « AAAA-MM-JJ HH:MM:SS.mmm » : rien d'autre que des chiffres à leur place.
fn horodatage(s: &str) -> Option<(&str, &str)> {
    const MODELE: &[u8] = b"0000-00-00 00:00:00.000";
    let ok = s.len() > MODELE.len()
        && s.bytes().zip(MODELE).all(|(c, m)| if *m == b'0' { c.is_ascii_digit() } else { c == *m });
    ok.then(|| s.split_at(MODELE.len()))
}

/// Une ligne nettoyée ; None si elle ne commence pas comme une ligne du journal (suite d'un texte).
pub fn nettoyer(ligne: &str) -> Option<String> {
    let (heure, reste) = horodatage(ligne)?;
    let reste = reste.trim_start();
    let niveau = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"].into_iter().find(|n| reste.starts_with(&format!("{n} ")))?;
    let reste = reste[niveau.len()..].trim_start();
    let (fil, message) = reste.split_once(' ').unwrap_or((reste, ""));
    let fil = if FILS.contains(&fil) { format!(" {fil}") } else { String::new() };
    let connu = LISTE.iter().find_map(|e| e.lire(message).map(|(ecrit, suite)| e.ecrire(ecrit, suite)));
    Some(match connu {
        Some(m) => format!("{heure} {niveau}{fil} {m}"),
        None => format!("{heure} {niveau} (ligne masquée)"),
    })
}

/// Texte nettoyé : chaque suite de lignes sans heure (texte à plusieurs lignes) devient une seule marque.
pub fn nettoyer_texte(texte: &str) -> Vec<String> {
    let mut l: Vec<String> = Vec::new();
    for ligne in texte.lines().filter(|l| !l.trim().is_empty()) {
        match nettoyer(ligne) {
            Some(n) => l.push(n),
            None if l.last().is_some_and(|d| d == SUITE) => {}
            None => l.push(SUITE.into()),
        }
    }
    l
}
const SUITE: &str = "    (suite masquée)";

/// Dernières lignes du journal, nettoyées. Une erreur de lecture est dite sans chemin.
pub fn recent(dossier: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dossier) else { return vec!["Aucun journal.".into()] };
    // Un fichier par jour, daté dans son nom : l'ordre des noms est celui des jours.
    let mut fichiers: Vec<_> = rd
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("sooavoice.") && n.ends_with(".log")))
        .map(|e| e.path())
        .collect();
    fichiers.sort();
    let mut lignes = Vec::new();
    for f in fichiers.iter().rev().take(FICHIERS).rev() {
        match fin_du_fichier(f) {
            Ok(t) => lignes.extend(nettoyer_texte(&t)),
            Err(_) => lignes.push("(un fichier du journal n'a pas pu être lu)".into()),
        }
    }
    if lignes.is_empty() {
        return vec!["Aucun journal.".into()];
    }
    lignes.drain(..lignes.len().saturating_sub(LIGNES_MAX));
    lignes
}

fn fin_du_fichier(f: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(f)?;
    let taille = f.metadata()?.len();
    let debut = taille.saturating_sub(LU_MAX);
    f.seek(SeekFrom::Start(debut))?;
    let mut b = Vec::new();
    f.take(LU_MAX).read_to_end(&mut b)?;
    let t = String::from_utf8_lossy(&b).into_owned();
    // Première ligne coupée : oubliée.
    Ok(if debut > 0 { t.split_once('\n').map_or(String::new(), |(_, r)| r.into()) } else { t })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(message: &str) -> String {
        nettoyer(&format!("2026-12-29 18:00:00.123  INFO       sv-output {message}")).unwrap()["2026-12-29 18:00:00.123 INFO ".len()..].to_string()
    }

    /// Vraies lignes de `tracing` : le format du journal est bien celui qui est lu ici.
    #[test]
    fn format_du_vrai_journal() {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-format-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (abonne, garde) = crate::logging::abonne_de_fichier(&d, "info").unwrap();
        tracing::subscriber::with_default(abonne, || {
            let (ecran, e) = ("ecran-secret segment=12", "C:\\Users\\Secret");
            tracing::info!(segment = 7u64, ecran = %ecran, detection = "journal Synergy", chars = 12usize, latence_totale_ms = 300u32, resultat = %"relais : secret", "phrase pour une autre machine");
            tracing::warn!(code = format!("0x{:08X}", 0xC0000409u32), "relancé par le surveillant après un arrêt brutal");
            tracing::warn!("historique : {e} (os error 5)");
            tracing::info!(segment = 3u64, "texte : {}", "secret dicté\nsur deux lignes secret");
        });
        drop(garde);
        let l = recent(&d);
        let _ = std::fs::remove_dir_all(&d);
        let t = l.join("\n");
        assert!(!t.to_lowercase().contains("secret"), "{t}");
        assert_eq!(l.len(), 5, "{t}");
        assert!(l[0].contains(" phrase pour une autre machine segment=7 ecran=(masqué) …"), "{t}");
        assert!(l[1].contains("WARN") && l[1].ends_with(r"relancé par le surveillant après un arrêt brutal code=0xC0000409"), "{t}");
        assert!(l[2].ends_with(&format!("historique : (détail masqué ; {ERREUR} 5)")), "{t}");
        assert!(l[3].ends_with("INFO (ligne masquée)") && l[4] == SUITE, "{t}");
    }

    #[test]
    fn champs_connus() {
        assert_eq!(
            n("phrase livrée segment=4 chars=31 audio_ms=2100 inference_ms=180 transcription_ms=190 latence_totale_ms=240 backend=Gpu resultat=tapé (31 unités) en_direct=\"non\""),
            "sv-output phrase livrée segment=4 chars=31 audio_ms=2100 inference_ms=180 transcription_ms=190 latence_totale_ms=240 backend=Gpu resultat=tapé (31 unités) en_direct=non"
        );
        // Nom d'une application, mot dicté : jamais.
        let t = n("phrase livrée segment=4 resultat=non tapé : la fenêtre active est un terminal (tresorerie.exe) : rien n'y est tapé ; 0 car. tapés ; presse-papiers : oui en_direct=\"non\"");
        assert!(t.contains("resultat=non tapé : (masqué) ; 0 car. tapés ; presse-papiers : oui en_direct=non"), "{t}");
        let t = n("commande Entrée ignorée (pause insuffisante) segment=4 motif=pause insuffisante, phrase précédente finie par « avec » (300 ms)");
        assert!(t.ends_with("segment=4 motif=(masqué)"), "{t}");
        assert_eq!(n("segment jeté segment=2 audio_ms=700 motif=pas de parole (no_speech = 0.93)"), "sv-output segment jeté segment=2 audio_ms=700 motif=pas de parole (no_speech = 0.93)");
        assert_eq!(n("historique : 3 fichier(s) de plus de 30 jours supprimé(s)"), "sv-output historique : 3 fichier(s) de plus de 30 jours supprimé(s)");
    }

    #[cfg(not(windows))]
    #[test]
    fn lignes_de_linux_et_mac() {
        assert_eq!(n("relancé par le surveillant après un arrêt brutal code=0x00000086"), "sv-output relancé par le surveillant après un arrêt brutal code=0x00000086");
        assert_eq!(n("ouverture refusée par « xdg-open » (exit status: 3)"), "sv-output ouverture refusée par « (détail masqué)");
        assert_eq!(n("lecture des capacités : secret (os error 2)"), "sv-output lecture des capacités : (détail masqué ; erreur du système 2)");
        let t = n("suivi de la session : secret");
        assert!(t.starts_with("sv-output suivi de la session : (détail masqué"), "{t}");
        assert!(nettoyer("2026-12-29 18:00:00.123  INFO sv-session écoute activée").unwrap().contains(" sv-session "));
        assert!(!code_de_sortie("0x0000008") && !code_de_sortie("0x00001086") && !code_de_sortie("0x000000zz"));
    }

    /// Champ ajouté au code, ou champ sensible rendu numérique : masqué.
    #[test]
    fn champs_inconnus_masques() {
        assert_eq!(n("écoute activée titre=secret"), "sv-output écoute activée …");
        assert_eq!(n("relais appairé ecran=12 adresse=192.168.1.20 port=47310"), "sv-output relais appairé ecran=(masqué) adresse=(masqué) port=(masqué)");
        assert_eq!(n("vocabulaire chargé mots=0612345678901 remplacements=192.168.1.20 prompt_caracteres=5"), "sv-output vocabulaire chargé mots=(masqué) remplacements=(masqué) prompt_caracteres=5");
    }

    #[test]
    fn messages_masques() {
        assert_eq!(nettoyer("2026-12-29 18:00:00.123  INFO sv-output écoute activée par Secret").unwrap(), "2026-12-29 18:00:00.123 INFO (ligne masquée)");
        assert_eq!(nettoyer("2026-12-29 18:00:00.123  INFO fil-secret écoute activée").unwrap(), "2026-12-29 18:00:00.123 INFO écoute activée");
        assert_eq!(nettoyer("2026-12-29 18:00:00.123  INFO").as_deref(), None);
        assert_eq!(nettoyer("Secret sans heure"), None);
        assert_eq!(n("mode CPU de secours : VRAM insuffisante (812 Mo libres) secret"), "sv-output mode CPU de secours : la carte graphique n'a pas assez de mémoire libre");
        assert_eq!(n("mode CPU de secours : pc-secret ne répond pas, transcription sur ce PC"), "sv-output mode CPU de secours : l'autre ordinateur ne répond pas");
        assert_eq!(n("micro perdu : Casque de Secret, 0x88890004"), "sv-output micro perdu : (détail masqué ; 0x88890004)");
    }

    #[test]
    fn nombres() {
        for ok in ["0", "-1", "12.5", "1.1.2", "1.100000023841858"] {
            assert!(nombre(ok), "{ok}");
        }
        for non in ["", "-", "0612345678", "192.168.1.20", "33612345678", "1.", ".5", "12a", "1e5", "06.12.345678901"] {
            assert!(!nombre(non), "{non}");
        }
    }

    /// Chaque message de la liste existe toujours dans le code : une faute de frappe, ou un message
    /// renommé, masquerait la ligne sans que personne ne le voie.
    #[test]
    fn liste_a_jour() {
        fn lire(d: &Path, t: &mut String) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() && !p.ends_with("rapport") {
                    lire(&p, t);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    t.push_str(&std::fs::read_to_string(&p).unwrap());
                }
            }
        }
        let mut code = String::new();
        lire(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut code);
        // Chaînes coupées par « \ » en fin de ligne.
        let code: String = code.replace("\r\n", "\n").split("\\\n").map(str::trim_start).collect();
        let mut absents = Vec::new();
        for e in LISTE.iter() {
            for m in &e.morceaux {
                let m = ["correction auto : ", "commande « Amboary » : "].iter().find_map(|p| m.strip_prefix(p)).unwrap_or(m);
                if !code.contains(m) {
                    absents.push(m.to_string());
                }
            }
        }
        assert!(LISTE.len() > 300);
        assert!(absents.is_empty(), "messages absents du code : {absents:#?}");
    }
}
