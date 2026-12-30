//! Titre de la réunion, déduit du titre de la fenêtre de visio au démarrage.
//!
//! Heuristiques (titre de fenêtre + exécutable) :
//! - navigateurs (Chrome, Edge, Firefox, Brave, Opera, Vivaldi) : suffixe du navigateur et du
//!   profil retirés, puis préfixe de l'appli web (« Meet – », « Zoom », « Teams »…) ;
//! - Teams : « Sujet | Réunion | Microsoft Teams » → « Sujet » ;
//! - Zoom, WhatsApp, Webex, Skype, Discord, Slack : titre de la fenêtre s'il est parlant, sinon
//!   « Réunion Zoom », « Appel WhatsApp »…
//!
//! La fenêtre au premier plan est essayée d'abord ; sinon, la première fenêtre de visio visible
//! dans l'ordre d'empilement. À défaut : « Réunion ».

/// Titre par défaut.
pub const DEFAULT_TITLE: &str = "Réunion";

const BROWSERS: &[&str] =
    &["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe"];

/// Suffixes de navigateurs (après « - », « – » ou « — »).
const BROWSER_SUFFIXES: &[&str] =
    &["google chrome", "microsoft edge", "mozilla firefox", "firefox", "brave", "opera", "vivaldi", "chromium", "arc"];

/// Applications de visio de bureau : exécutable (minuscules) → libellé par défaut.
const DESKTOP_APPS: &[(&str, &str)] = &[
    ("ms-teams.exe", "Réunion Teams"),
    ("teams.exe", "Réunion Teams"),
    ("zoom.exe", "Réunion Zoom"),
    ("whatsapp.exe", "Appel WhatsApp"),
    ("whatsapp.root.exe", "Appel WhatsApp"),
    ("webexmta.exe", "Réunion Webex"),
    ("ciscocollabhost.exe", "Réunion Webex"),
    ("skype.exe", "Appel Skype"),
    ("discord.exe", "Appel Discord"),
    ("slack.exe", "Appel Slack"),
];

/// Mots qui ne disent rien de la réunion (titres génériques des applis).
const GENERIC: &[&str] = &[
    "microsoft teams",
    "teams",
    "réunion",
    "reunion",
    "meeting",
    "calendrier",
    "calendar",
    "conversation",
    "conversation instantanée",
    "chat",
    "converser",
    "activité",
    "activity",
    "zoom",
    "zoom meeting",
    "zoom workplace",
    "réunion zoom",
    "whatsapp",
    "webex",
    "skype",
    "discord",
    "slack",
    "appel",
    "call",
    "nouvel onglet",
    "new tab",
    "google meet",
    "meet",
];

/// Résultat d'une analyse de fenêtre : `None` si ce n'est pas une visio.
pub fn title_from_window(window_title: &str, process: &str) -> Option<String> {
    let proc_l = process.to_lowercase();
    let raw = window_title.replace(['\u{200b}', '\u{200e}', '\u{200f}'], "");
    let raw = raw.trim();
    if BROWSERS.contains(&proc_l.as_str()) {
        return title_from_browser(raw);
    }
    let (_, default) = DESKTOP_APPS.iter().find(|(exe, _)| *exe == proc_l)?;
    if proc_l.contains("teams") {
        let parts: Vec<&str> = raw.split('|').map(str::trim).filter(|p| !p.is_empty()).collect();
        let useful = parts.iter().find(|p| !is_generic(p));
        return Some(useful.map(|s| s.to_string()).unwrap_or_else(|| default.to_string()));
    }
    let cleaned = strip_suffix_words(raw, &["zoom", "zoom workplace", "whatsapp", "webex", "skype", "discord", "slack"]);
    if cleaned.is_empty() || is_generic(&cleaned) {
        Some(default.to_string())
    } else {
        Some(cleaned)
    }
}

fn title_from_browser(raw: &str) -> Option<String> {
    // « Meet - abc - Profil 1 - Microsoft Edge » : on retire le navigateur puis le profil.
    let mut parts: Vec<&str> = split_dashes(raw);
    if parts.len() > 1 && BROWSER_SUFFIXES.contains(&parts.last().map(|p| p.to_lowercase()).unwrap_or_default().as_str()) {
        parts.pop();
    }
    while parts.len() > 1 && is_profile(parts.last().copied().unwrap_or("")) {
        parts.pop();
    }
    // Edge : « … et 3 pages de plus »
    let mut body = parts.join(" - ");
    if let Some(i) = body.find(" et ").filter(|_| body.contains("page")) {
        let tail = &body[i..];
        if tail.contains("page") && tail.contains("de plus") {
            body.truncate(i);
        }
    }
    let lower = body.to_lowercase();
    // Google Meet : « Meet – Sujet », « Meet - abc-defg-hij », « Meet »
    for prefix in ["meet - ", "meet – ", "meet — ", "meet: ", "google meet - "] {
        if lower.starts_with(prefix) {
            let rest = body[prefix.len()..].trim();
            return Some(if rest.is_empty() { "Google Meet".into() } else if is_meet_code(rest) { format!("Meet {rest}") } else { rest.to_string() });
        }
    }
    if lower == "meet" || lower == "google meet" {
        return Some("Google Meet".into());
    }
    // Teams dans le navigateur : « Sujet | Microsoft Teams »
    if lower.contains("microsoft teams") {
        let parts: Vec<&str> = body.split('|').map(str::trim).filter(|p| !p.is_empty()).collect();
        let useful = parts.iter().find(|p| !is_generic(p));
        return Some(useful.map(|s| s.to_string()).unwrap_or_else(|| "Réunion Teams".into()));
    }
    // Zoom dans le navigateur
    if lower.contains("zoom") && (lower.contains("meeting") || lower.contains("réunion") || lower.starts_with("zoom")) {
        return Some("Réunion Zoom".into());
    }
    if lower.contains("whatsapp") {
        return Some("Appel WhatsApp".into());
    }
    if lower.contains("jitsi") || lower.contains("whereby") || lower.contains("webex") {
        let cleaned = strip_suffix_words(&body, &["jitsi meet", "whereby", "webex"]);
        return Some(if cleaned.is_empty() { "Réunion".into() } else { cleaned });
    }
    None
}

/// Découpe sur « - », « – », « — » entourés d'espaces.
fn split_dashes(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = s;
    loop {
        let found = [" - ", " – ", " — "].iter().filter_map(|d| rest.find(d).map(|i| (i, d.len()))).min();
        match found {
            Some((i, len)) => {
                parts.push(rest[..i].trim());
                rest = &rest[i + len..];
            }
            None => {
                parts.push(rest.trim());
                break;
            }
        }
    }
    parts
}

fn is_profile(p: &str) -> bool {
    let l = p.to_lowercase();
    l.starts_with("profil") || l.starts_with("profile") || l == "personnel" || l == "personal" || l == "travail" || l == "work" || l.starts_with("inprivate") || l.starts_with("navigation privée")
}

fn is_generic(p: &str) -> bool {
    let l = p.trim().to_lowercase();
    l.is_empty() || GENERIC.contains(&l.as_str())
}

/// Code de réunion Meet : « abc-defg-hij ».
fn is_meet_code(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 3 && parts.iter().all(|p| (3..=4).contains(&p.len()) && p.chars().all(|c| c.is_ascii_lowercase()))
}

fn strip_suffix_words(raw: &str, words: &[&str]) -> String {
    let mut parts = split_dashes(raw);
    while parts.len() > 1 && words.contains(&parts.last().map(|p| p.to_lowercase()).unwrap_or_default().as_str()) {
        parts.pop();
    }
    let s = parts.join(" - ");
    let s = s.trim();
    if words.contains(&s.to_lowercase().as_str()) { String::new() } else { s.to_string() }
}

// ======================================================================= Windows

/// Titre de la réunion à partir des fenêtres ouvertes (premier plan d'abord), ou `DEFAULT_TITLE`.
#[cfg(windows)]
pub fn detect_meeting_title() -> String {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible};
    use windows::core::BOOL;

    fn analyse(hwnd: HWND) -> Option<String> {
        // SAFETY : appels de lecture sur un HWND fourni par Windows.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return None;
            }
            let title = window_text(hwnd);
            if title.trim().is_empty() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                return None;
            }
            let proc_name = crate::win::foreground::process_name_of(pid);
            title_from_window(&title, &proc_name)
        }
    }

    // SAFETY : GetForegroundWindow sans effet de bord.
    let fg = unsafe { GetForegroundWindow() };
    if !fg.is_invalid()
        && let Some(t) = analyse(fg)
    {
        return t;
    }
    unsafe extern "system" fn each(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY : `lp` pointe sur l'Option locale de detect_meeting_title, vivante pendant EnumWindows.
        let slot = unsafe { &mut *(lp.0 as *mut Option<String>) };
        if let Some(t) = analyse(hwnd) {
            *slot = Some(t);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut found: Option<String> = None;
    // SAFETY : rappel synchrone ; `found` vit pendant l'appel.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    found.unwrap_or_else(|| DEFAULT_TITLE.to_string())
}

// ========================================================================= Linux

/// Programmes de Linux (classe de la fenêtre ou nom du processus, en minuscules) et leur nom sous Windows :
/// les règles ci-dessus sont les mêmes partout.
#[cfg(target_os = "linux")]
const PROGRAMMES: &[(&str, &str)] = &[
    ("chrome", "chrome.exe"),
    ("google-chrome", "chrome.exe"),
    ("google-chrome-beta", "chrome.exe"),
    ("google-chrome-unstable", "chrome.exe"),
    ("chromium", "chrome.exe"),
    ("chromium-browser", "chrome.exe"),
    ("chromium-browse", "chrome.exe"), // coupé par le noyau
    ("org.chromium.chromium", "chrome.exe"),
    ("msedge", "msedge.exe"),
    ("microsoft-edge", "msedge.exe"),
    ("firefox", "firefox.exe"),
    ("firefox-bin", "firefox.exe"),
    ("firefox-esr", "firefox.exe"),
    ("firefox_firefox", "firefox.exe"), // paquet snap
    ("org.mozilla.firefox", "firefox.exe"),
    ("librewolf", "firefox.exe"),
    ("brave", "brave.exe"),
    ("brave-browser", "brave.exe"),
    ("opera", "opera.exe"),
    ("vivaldi-bin", "vivaldi.exe"),
    ("vivaldi-stable", "vivaldi.exe"),
    ("teams", "teams.exe"),
    ("teams-for-linux", "teams.exe"),
    ("microsoft teams - preview", "teams.exe"),
    ("zoom", "zoom.exe"),
    ("zoom.real", "zoom.exe"),
    ("ciscocollabhost", "ciscocollabhost.exe"),
    ("webex", "ciscocollabhost.exe"),
    ("skype", "skype.exe"),
    ("skypeforlinux", "skype.exe"),
    ("discord", "discord.exe"),
    ("slack", "slack.exe"),
    ("zapzap", "whatsapp.exe"),
    ("whatsapp-for-linux", "whatsapp.exe"),
    ("whatsapp-desktop", "whatsapp.exe"),
];

/// Comme [`title_from_window`], pour une fenêtre de Linux.
#[cfg(target_os = "linux")]
fn titre_linux(titre: &str, classe: &str, processus: &str) -> Option<String> {
    let exe = [classe, processus].iter().find_map(|n| PROGRAMMES.iter().find(|(p, _)| n.eq_ignore_ascii_case(p))).map(|p| p.1)?;
    // Accueil de Zoom, « Zoom - Free account » : le compte n'est pas un sujet.
    let compte = exe == "zoom.exe" && titre.to_lowercase().starts_with("zoom") && titre.to_lowercase().trim_end().ends_with("account");
    title_from_window(if compte { "Zoom" } else { titre }, exe)
}

/// Titre de la réunion à partir des fenêtres ouvertes (premier plan d'abord), ou `DEFAULT_TITLE`. Hors de
/// X11, les titres ne sont pas lisibles.
#[cfg(target_os = "linux")]
pub fn detect_meeting_title() -> String {
    let fenetres = sooavoice_linux::fenetres::titres();
    let autres = fenetres.iter().filter(|f| f.pid != std::process::id());
    let mut titres = autres.filter_map(|f| titre_linux(&f.titre, &f.classe, &crate::win::foreground::process_name_of(f.pid)));
    titres.next().unwrap_or_else(|| DEFAULT_TITLE.to_string())
}

/// Titres des autres applications illisibles sans autorisation : titre par défaut.
#[cfg(target_os = "macos")]
pub fn detect_meeting_title() -> String {
    DEFAULT_TITLE.to_string()
}

#[cfg(windows)]
fn window_text(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};
    // SAFETY : tampon local de la taille demandée.
    unsafe {
        let n = GetWindowTextLengthW(hwnd);
        if n <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; n as usize + 1];
        let got = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..got.max(0) as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_meet_dans_chrome_et_edge() {
        assert_eq!(title_from_window("Meet – Point hebdo produit - Google Chrome", "chrome.exe").as_deref(), Some("Point hebdo produit"));
        assert_eq!(title_from_window("Meet - abc-defg-hij - Google Chrome", "chrome.exe").as_deref(), Some("Meet abc-defg-hij"));
        assert_eq!(
            title_from_window("Meet - Revue de sprint et 3 pages de plus - Profil 1 - Microsoft\u{200b} Edge", "msedge.exe").as_deref(),
            Some("Revue de sprint")
        );
        assert_eq!(title_from_window("Meet - Google Chrome", "chrome.exe").as_deref(), Some("Google Meet"));
        assert_eq!(title_from_window("Google Meet — Mozilla Firefox", "firefox.exe").as_deref(), Some("Google Meet"));
    }

    #[test]
    fn navigateur_sans_visio() {
        assert_eq!(title_from_window("Boîte de réception - Gmail - Google Chrome", "chrome.exe"), None);
        assert_eq!(title_from_window("Nouvel onglet - Google Chrome", "chrome.exe"), None);
    }

    #[test]
    fn teams_bureau_et_web() {
        assert_eq!(title_from_window("Point budget | Réunion | Microsoft Teams", "ms-teams.exe").as_deref(), Some("Point budget"));
        assert_eq!(title_from_window("Réunion | Microsoft Teams", "ms-teams.exe").as_deref(), Some("Réunion Teams"));
        assert_eq!(title_from_window("Microsoft Teams", "ms-teams.exe").as_deref(), Some("Réunion Teams"));
        assert_eq!(
            title_from_window("Comité technique | Microsoft Teams - Google Chrome", "chrome.exe").as_deref(),
            Some("Comité technique")
        );
    }

    #[test]
    fn autres_applis() {
        assert_eq!(title_from_window("Zoom Meeting", "Zoom.exe").as_deref(), Some("Réunion Zoom"));
        assert_eq!(title_from_window("Réunion Zoom", "Zoom.exe").as_deref(), Some("Réunion Zoom"));
        assert_eq!(title_from_window("WhatsApp", "WhatsApp.exe").as_deref(), Some("Appel WhatsApp"));
        assert_eq!(title_from_window("Atelier client - Zoom", "zoom.exe").as_deref(), Some("Atelier client"));
        assert_eq!(title_from_window("Document1 - Word", "WINWORD.EXE"), None);
        assert_eq!(title_from_window("WhatsApp - Google Chrome", "chrome.exe").as_deref(), Some("Appel WhatsApp"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fenetres_de_linux() {
        let t = |titre, classe, processus| titre_linux(titre, classe, processus);
        for (titre, classe, processus, voulu) in [
            ("Meet – Point hebdo produit - Google Chrome", "Google-chrome", "chrome", "Point hebdo produit"),
            ("Meet - abc-defg-hij - Chromium", "Chromium", "chromium", "Meet abc-defg-hij"),
            ("Google Meet — Mozilla Firefox", "firefox", "firefox-bin", "Google Meet"),
            ("Meet – Revue — Mozilla Firefox", "Navigator", "firefox-esr", "Revue"),
            ("Comité technique | Microsoft Teams - Personnel - Microsoft\u{200b} Edge", "Microsoft-edge", "msedge", "Comité technique"),
            ("Point budget | Microsoft Teams", "teams-for-linux", "teams-for-linux", "Point budget"),
            ("Zoom Meeting", "zoom", "zoom", "Réunion Zoom"),
            ("Zoom - Free account", "zoom", "zoom", "Réunion Zoom"),
            ("Atelier client - Zoom", "zoom", "", "Atelier client"),
            ("Slack", "Slack", "slack", "Appel Slack"),
        ] {
            assert_eq!(t(titre, classe, processus).as_deref(), Some(voulu), "{titre}");
        }
        assert_eq!(t("Boîte de réception - Gmail - Google Chrome", "Google-chrome", "chrome"), None);
        assert_eq!(t("Zoom Meeting", "Gedit", "gedit"), None);
        assert_eq!(t("Meet – Sujet", "", ""), None);
    }

    #[test]
    fn decoupe_tirets() {
        assert_eq!(split_dashes("a - b – c — d"), vec!["a", "b", "c", "d"]);
        assert_eq!(split_dashes("pré-production"), vec!["pré-production"]);
        assert!(is_meet_code("abc-defg-hij"));
        assert!(!is_meet_code("pré-prod-ok"));
    }
}
