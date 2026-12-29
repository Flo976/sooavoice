//! Essais de la page : fichiers servis (toujours), et vraie fenêtre hors écran (ignorés, à la demande).

use super::etat::tests::exemple;
use super::etat::{Etat, Reunion};
use super::pont::{Demande, Reglage};
use super::webview::{Navigateur, ORIGINE, fichier, version};
use super::{Evenement, Fenetre};
use crate::types::{AppEvent, EventSink};
use crate::ui::meeting_window::tests::{apercu_dir, pump};
use crate::ui::paint;
use crossbeam_channel::Receiver;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
use webview2_com::{CapturePreviewCompletedHandler, ExecuteScriptCompletedHandler};
use windows::core::HSTRING;

const PAGES: [&str; 7] = ["accueil", "dictee", "reunions", "vocabulaire", "historique", "pilote", "reglages"];
const TAILLES: [(i32, i32); 2] = [super::fenetre::TAILLE, super::fenetre::MINIMUM];

fn texte(nom: &str) -> String {
    String::from_utf8(fichier(nom, false).unwrap().0).unwrap()
}

/// La page ne nomme aucune adresse extérieure, et tout ce qu'elle demande est servi.
#[test]
fn page_sans_ressource_externe() {
    let (html, css, js) = (texte(""), texte("app.css"), texte("app.js"));
    for (nom, t) in [("index.html", &html), ("app.css", &css), ("app.js", &js)] {
        let t = t.replace("http://www.w3.org/2000/svg", "");
        assert!(!t.contains("://") && !t.contains("src=\"//") && !t.contains("url(//"), "{nom} : adresse extérieure");
    }
    let mut demandes: Vec<&str> = Vec::new();
    for (t, avant, apres) in [(&html, "src=\"", '"'), (&html, "href=\"", '"'), (&css, "url(", ')')] {
        demandes.extend(t.split(avant).skip(1).filter_map(|s| s.split(apres).next()).filter(|s| !s.starts_with('#')));
    }
    assert_eq!(demandes.len(), 5, "{demandes:?}");
    for d in demandes {
        assert!(fichier(d, false).is_some(), "{d} n'est pas servi");
    }
    assert!(fichier("../config.toml", false).is_none() && fichier("app.js?x", false).is_none());
}

/// Le texte dicté ne devient jamais du HTML, et la page n'a ni script ni style écrits en ligne (la
/// CSP les bloquerait).
#[test]
fn page_sans_html_construit() {
    let js = texte("app.js");
    for interdit in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "DOMParser", "eval(", "new Function", "createContextualFragment"] {
        assert!(!js.contains(interdit), "{interdit}");
    }
    let html = texte("");
    assert!(!html.contains("<style") && !html.contains("style=") && !html.contains("onclick="));
    assert_eq!(html.matches("<script").count(), 1);
}

#[test]
fn page_ouverte_dans_le_bon_theme() {
    assert!(texte("").contains("data-theme=\"clair\""));
    assert!(String::from_utf8(fichier("", true).unwrap().0).unwrap().contains("data-theme=\"sombre\""));
}

/// Sans WebView2 (ici : un dossier vide à la place du navigateur), l'absence est reconnue avant
/// d'ouvrir quoi que ce soit, et l'App garde ses dialogues.
#[test]
fn absence_de_webview2_reconnue() {
    let vide = std::env::temp_dir().join(format!("sooavoice-sans-webview2-{}", std::process::id()));
    std::fs::create_dir_all(&vide).unwrap();
    let d = HSTRING::from(vide.as_path());
    assert_eq!(version(windows::core::PCWSTR(d.as_ptr())), None);
    let _ = std::fs::remove_dir_all(&vide);
}

// ---------------------------------------------------------------- vraie fenêtre, hors écran

/// Un essai à la fois : `CHAMP_DE_PAGE` est commun au processus.
static UN_SEUL: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Essai {
    fenetre: Option<Fenetre>,
    recus: Receiver<AppEvent>,
    dossier: PathBuf,
}

impl Essai {
    fn ouvrir(nom: &str, taille: (i32, i32), e: &Etat) -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        paint::OFFSCREEN.with(|o| o.set(true));
        // SAFETY : COM de ce fil d'essai.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        crate::ui::theme::force_dark(Some(e.sombre));
        let (tx, recus) = crossbeam_channel::unbounded();
        let dossier = std::env::temp_dir().join(format!("sooavoice-essai-{nom}-{}", std::process::id()));
        let fenetre = Fenetre::ouvrir(Some((0, 0, taille.0, taille.1)), &dossier, EventSink::detached(tx)).unwrap();
        let s = Self { fenetre: Some(fenetre), recus, dossier };
        s.attendre("page prête", || s.nav().est_prete());
        s.montrer(e);
        s
    }
    fn fenetre(&self) -> &Fenetre {
        self.fenetre.as_ref().unwrap()
    }
    fn nav(&self) -> &Navigateur {
        self.fenetre().essai().1
    }
    fn attendre(&self, quoi: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(20), "{quoi} : trop long ; reçu {:?}", self.recus.try_iter().collect::<Vec<_>>());
            pump(20);
        }
    }
    fn montrer(&self, e: &Etat) {
        self.fenetre().montrer(e);
        self.js("document.fonts.ready.then(() => 0)");
        pump(150);
    }
    /// Exécute dans la page ; rend le résultat (JSON).
    fn js(&self, code: &str) -> serde_json::Value {
        let r: Rc<RefCell<Option<String>>> = Rc::default();
        let r2 = r.clone();
        let suite = ExecuteScriptCompletedHandler::create(Box::new(move |e, v| {
            *r2.borrow_mut() = Some(e.map(|()| v).unwrap());
            Ok(())
        }));
        // SAFETY : page vivante sur ce fil.
        unsafe { self.nav().page().ExecuteScript(&HSTRING::from(code), &suite).unwrap() };
        self.attendre("script", || r.borrow().is_some());
        let v = r.borrow_mut().take().unwrap();
        serde_json::from_str(&v).unwrap()
    }
    fn capturer(&self, chemin: &Path) {
        use windows::Win32::System::Com::STGC_DEFAULT;
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
        let fini = Rc::new(std::cell::Cell::new(false));
        let f2 = fini.clone();
        // SAFETY : page vivante sur ce fil ; flux gardé par le rappel jusqu'à la fin.
        unsafe {
            let flux = SHCreateStreamOnFileEx(&HSTRING::from(chemin), 0x1001, 0x80, true, None).unwrap();
            let s = flux.clone();
            let suite = CapturePreviewCompletedHandler::create(Box::new(move |e| {
                e.unwrap();
                s.Commit(STGC_DEFAULT).unwrap();
                f2.set(true);
                Ok(())
            }));
            self.nav().page().CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &flux, &suite).unwrap();
        }
        self.attendre("capture", || fini.get());
    }
    /// Éléments plus larges que leur place, ou qui sortent de la page.
    fn debordements(&self) -> serde_json::Value {
        self.js(
            "(() => { const r = []; const max = document.documentElement.clientWidth; \
             for (const e of document.querySelectorAll('body, .nav, .nav *, .page, .page *')) { \
               if (e.closest('svg') || e.closest('.fl') || !e.getClientRects().length) continue; \
               const b = e.getBoundingClientRect(); \
               const coupe = e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline' && !['INPUT','SELECT'].includes(e.nodeName); \
               if (coupe || b.right > max + 1 || b.left < -1) r.push(e.nodeName + '.' + e.className + ' ' + e.textContent.slice(0, 40)); \
             } return r; })()",
        )
    }
}

impl Drop for Essai {
    fn drop(&mut self) {
        self.fenetre = None;
        crate::ui::theme::force_dark(None);
        // Le navigateur rend ses fichiers un peu après sa fermeture.
        for _ in 0..40 {
            if std::fs::remove_dir_all(&self.dossier).is_ok() {
                break;
            }
            pump(100);
        }
    }
}

/// Chaque page, en clair et en sombre, à 1160x760 et 900x600, dans target\apercus\principale-*.png,
/// et aucun débordement horizontal, plis ouverts compris.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn apercu_principale() {
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let mut fautes = Vec::new();
    for sombre in [false, true] {
        let e = Etat { sombre, apparence: if sombre { "sombre" } else { "clair" }, ..exemple() };
        for (l, h) in TAILLES {
            let f = Essai::ouvrir("apercu", (l, h), &e);
            let mut photo = |nom: &str| {
                let nom = format!("principale-{nom}-{l}x{h}-{}", if sombre { "sombre" } else { "clair" });
                let d = f.debordements();
                if d != serde_json::json!([]) {
                    fautes.push(format!("{nom} : {d}"));
                }
                f.capturer(&apercu_dir().join(nom + ".png"));
            };
            for p in PAGES {
                f.js(&format!("aller('{p}')"));
                pump(120);
                photo(p);
            }
            // Bas des Réglages, plis ouverts.
            f.js("document.querySelectorAll('details').forEach((d) => (d.open = true)); document.getElementById('page').scrollTop = 1e6");
            pump(250);
            photo("reglages-plis");
            f.js("aller('accueil'); champQ.value = 'carte'; dessiner()");
            pump(120);
            photo("recherche");
            f.js("champQ.value = ''; dessiner()");
            let long = "Un nom de matériel ou une phrase très longue sans fin ".repeat(4) + &"mot-sans-espace".repeat(12);
            let situations = [
                ("panne", Etat { mode: "coupe", moteur: (&crate::types::BackendState::Unavailable { reason: "modèle introuvable".into() }).into(), ..e.clone() }),
                ("secours", Etat { moteur: (&crate::types::BackendState::CpuFallback { reason: "carte graphique trop lente".into() }).into(), ..e.clone() }),
                ("reunion", Etat { mode: "coupe", reunion: Reunion { etat: "en_cours", titre: long.clone() }, ..e.clone() }),
                (
                    "textes-longs",
                    Etat {
                        erreur: Some(long.clone()),
                        dictees: e.dictees.iter().map(|d| super::etat::Dictee { texte: long.clone(), ..d.clone() }).collect(),
                        ..e.clone()
                    },
                ),
            ];
            for (nom, s) in situations {
                f.montrer(&s);
                photo(nom);
            }
        }
    }
    assert!(fautes.is_empty(), "débordements :\n{}", fautes.join("\n"));
}

/// Vraie page : une demande arrive validée, la réponse s'affiche, un refus ramène l'état réel, le
/// texte en cours de saisie survit à un changement d'état, rien n'est demandé à l'extérieur, et la
/// fermeture arrête le navigateur.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn page_aller_retour() {
    use windows::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId};
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let mut e = exemple();
    let f = Essai::ouvrir("retour", TAILLES[0], &e);
    let demande = |f: &Essai| {
        let mut r = None;
        for _ in 0..200 {
            r = f.recus.try_iter().find_map(|x| match x {
                AppEvent::Principale(Evenement::Demande { id, quoi }) => Some((id, quoi)),
                _ => None,
            });
            if r.is_some() {
                break;
            }
            pump(20);
        }
        r.expect("aucune demande reçue")
    };

    // Valeur voulue, une seule fois malgré le double clic.
    f.js("{ const b = document.querySelector('.quick .sw'); b.click(); b.click(); }");
    let (id, quoi) = demande(&f);
    assert_eq!(quoi, Demande::Regler(Reglage::CorrectionAuto(false)));
    pump(200);
    assert!(f.recus.try_iter().next().is_none(), "le deuxième clic est parti aussi");
    // La page n'a rien changé d'elle-même.
    let coche = || f.js("document.querySelector('.quick .sw').getAttribute('aria-checked')");
    assert_eq!(coche(), "true");
    e.correction_auto = false;
    f.montrer(&e);
    f.fenetre().repondre(id, true, "Enregistré");
    pump(200);
    assert_eq!(coche(), "false");
    assert_eq!(f.js("document.getElementById('dit').textContent"), "Enregistré");

    // Refus : le choix cliqué revient à l'état réel.
    f.js("document.querySelector('.modes input[value=pilote]').click()");
    let (id, _) = demande(&f);
    f.fenetre().repondre(id, false, "Impossible pour le moment.");
    pump(200);
    assert_eq!(f.js("document.querySelector('.modes input:checked').value"), "dictee");

    // Texte en cours de saisie gardé, et champ signalé à l'application (dictée permise).
    f.js("{ const c = document.querySelector('[data-mot]'); c.focus(); c.value = 'Kergu'; signalerChamp(); }");
    pump(200);
    assert!(crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed));
    e.mode = "coupe";
    f.montrer(&e);
    assert_eq!(f.js("document.activeElement.value"), "Kergu");
    assert_eq!(f.js("document.querySelector('.hero h1').textContent"), "Micro coupé");

    // Recherche : le résultat ouvre sa page, déplie son bloc et prend le clavier.
    f.js("champQ.value = 'linux'; dessiner(); document.querySelector('.res').click()");
    assert_eq!(f.js("[document.querySelector('.ph h1').textContent, document.querySelector('[data-pli=rares]').open, document.activeElement.textContent]"),
        serde_json::json!(["Réglages", true, "Associer un autre…"]));
    pump(100);
    assert!(!crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed), "le curseur n'est plus dans un champ");
    f.js("aller('accueil')");

    // Du HTML dans une dictée reste du texte.
    e.dictees[0].texte = "<img src=x onerror=alert(1)><b>gras</b>".into();
    f.montrer(&e);
    assert_eq!(f.js("document.querySelector('.line .l').textContent"), e.dictees[0].texte.as_str());
    assert_eq!(f.js("document.querySelectorAll('.line img, .line b').length"), 0);

    // Tout vient de l'application ; le reste est bloqué par la CSP.
    let ailleurs = f.js(&format!("performance.getEntriesByType('resource').map((r) => r.name).filter((n) => !n.startsWith('{ORIGINE}'))"));
    assert_eq!(ailleurs, serde_json::json!([]));
    f.js("window.bloque = 0; document.addEventListener('securitypolicyviolation', () => (window.bloque += 1)); fetch('https://ailleurs.invalid/').catch(() => 0); 0");
    pump(300);
    assert_eq!(f.js("window.bloque"), 1);

    // La page appartient au processus du navigateur, mais ses clics sont à nous.
    let (hwnd, nav) = f.fenetre().essai();
    unsafe extern "system" fn une(h: HWND, l: LPARAM) -> windows::core::BOOL {
        // SAFETY : `l` pointe sur le vecteur ci-dessous.
        unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut enfants: Vec<HWND> = Vec::new();
    let mut pid = 0u32;
    // SAFETY : énumération synchrone ; page vivante.
    unsafe {
        let _ = EnumChildWindows(Some(hwnd), Some(une), LPARAM(&mut enfants as *mut _ as isize));
        nav.page().BrowserProcessId(&mut pid).unwrap();
    }
    let etrangers: Vec<_> = enfants
        .iter()
        .filter(|h| {
            let mut p = 0;
            // SAFETY : lecture.
            unsafe { GetWindowThreadProcessId(**h, Some(&mut p)) };
            p != std::process::id()
        })
        .collect();
    assert!(!etrangers.is_empty(), "la page devrait appartenir à msedgewebview2.exe");
    assert!(etrangers.iter().all(|h| crate::win::userinput::tests::a_nous(**h)));

    // Fermer arrête le navigateur et oublie le champ actif.
    // SAFETY : processus vivant, simple attente.
    let p = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap() };
    drop(f);
    assert!(!crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed));
    // SAFETY : handle valide, fermé ensuite.
    unsafe {
        assert_eq!(WaitForSingleObject(p, 10_000), WAIT_OBJECT_0, "le navigateur tourne encore");
        let _ = windows::Win32::Foundation::CloseHandle(p);
    }
}

/// Fermée pendant que le navigateur se crée : aucun plantage, aucune panne annoncée.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn fermeture_pendant_la_creation() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    paint::OFFSCREEN.with(|o| o.set(true));
    // SAFETY : COM de ce fil d'essai.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
    let dossier = std::env::temp_dir().join(format!("sooavoice-essai-fermeture-{}", std::process::id()));
    // Dossier impossible (un fichier à sa place) : erreur rendue, l'App se rabat sur ses dialogues.
    let fichier = std::env::temp_dir().join(format!("sooavoice-essai-fichier-{}", std::process::id()));
    std::fs::write(&fichier, "x").unwrap();
    assert!(Fenetre::ouvrir(None, &fichier, EventSink::detached(crossbeam_channel::unbounded().0)).is_err());
    let _ = std::fs::remove_file(&fichier);
    for attente in [0, 60, 200] {
        let (tx, recus) = crossbeam_channel::unbounded();
        let t = Instant::now();
        let f = Fenetre::ouvrir(None, &dossier, EventSink::detached(tx)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "l'ouverture ne doit pas attendre le navigateur");
        pump(attente);
        drop(f);
        pump(1500);
        let pannes: Vec<_> = recus.try_iter().filter(|e| matches!(e, AppEvent::Principale(Evenement::Panne(_)))).collect();
        assert!(pannes.is_empty(), "{pannes:?}");
    }
    let _ = std::fs::remove_dir_all(&dossier);
}
