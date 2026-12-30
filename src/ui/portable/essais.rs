//! Essais des pages de Linux dans de vraies fenêtres. À lancer dans le bac (`scripts/linux/bac.sh`), avec un
//! gestionnaire de fenêtres. Captures dans `$SOOAVOICE_APERCUS`, sinon `target/apercus`.
//!
//! Un seul essai : GTK reste lié au fil qui l'a ouvert.

use super::etat::tests::exemple;
use super::etat::{Etat, Saisie};
use super::pont::{Action, Demande, donnees};
use super::{Evenement, Fenetre, Genre};
use crate::types::{AppEvent, EventSink, MenuAction};
use crate::ui::commun::{FormResult, LiveSpeaker, MeetingUiAction, NamingData, NamingSpeaker, Phase};
use crate::ui::meeting_window::MeetingWindow;
use crate::ui::tray::{Tray, tests::state as menu};
use crate::ui::{forms, msgloop, theme};
use crate::win::foreground::CHAMP_DE_PAGE;
use crossbeam_channel::Receiver;
use serde_json::{Value, json};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wry::WebView;

const PAGES: [&str; 6] = ["accueil", "dictee", "reunions", "vocabulaire", "historique", "reglages"];
const TAILLES: [(i32, i32); 2] = [super::cadre::TAILLE, super::cadre::MINIMUM];

fn pump(ms: u64) {
    msgloop::dans(Duration::from_millis(ms), msgloop::quit);
    assert_eq!(msgloop::run(&mut || {}, &mut || {}), 0);
}

fn attendre<T>(quoi: &str, f: impl Fn() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(r) = f() {
            return r;
        }
        assert!(t.elapsed() < Duration::from_secs(20), "{quoi} : trop long");
        pump(20);
    }
}

/// Exécute dans la page ; rend le résultat.
fn js(v: &WebView, code: &str) -> Value {
    let r: Arc<Mutex<Option<String>>> = Arc::default();
    let r2 = r.clone();
    v.evaluate_script_with_callback(code, move |t| *r2.lock().unwrap() = Some(t)).unwrap();
    let t = attendre(code, || r.lock().unwrap().take());
    serde_json::from_str(&t).unwrap_or(Value::Null)
}

/// Éléments plus larges que leur place, ou qui sortent de la page (même mesure que sous Windows).
fn debordements(v: &WebView) -> Value {
    js(
        v,
        "(() => { const r = []; const max = document.documentElement.clientWidth; \
         for (const e of document.querySelectorAll('body, .nav, .nav *, .haut *, .bande, .page, .page *, .ff *, dialog, dialog *')) { \
           if (e.closest('svg') || e.closest('.fl') || e.closest('.haut h1') || !e.getClientRects().length) continue; \
           const b = e.getBoundingClientRect(); \
           const coupe = e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline' && !['INPUT','SELECT'].includes(e.nodeName); \
           if (coupe || b.right > max + 1 || b.left < -1) r.push(e.nodeName + '.' + e.className + ' ' + e.textContent.slice(0, 40)); \
         } return r; })()",
    )
}

fn capturer(id: isize, nom: &str) {
    capturer_quoi(&id.to_string(), nom);
}

/// `quoi` : numéro d'une fenêtre, ou `root` pour tout l'écran.
fn capturer_quoi(quoi: &str, nom: &str) {
    let d = std::env::var_os("SOOAVOICE_APERCUS").map_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/target/apercus").into(), std::path::PathBuf::from);
    std::fs::create_dir_all(&d).unwrap();
    pump(120);
    let ok = Command::new("import").arg("-window").arg(quoi).arg(d.join(format!("{nom}.png"))).status().unwrap().success();
    assert!(ok, "capture {nom}");
}

/// Tue les processus des pages, comme un plantage. Seulement ceux de cet essai.
fn tuer_les_pages() {
    let ok = Command::new("pkill").args(["-9", "-P", &std::process::id().to_string(), "WebKitWebProces"]).status().unwrap().success();
    assert!(ok, "aucune page à tuer");
    pump(100);
}

struct Recus(Receiver<AppEvent>);

impl Recus {
    fn nouveau() -> (EventSink, Self) {
        let (tx, rx) = crossbeam_channel::unbounded();
        (EventSink::detached(tx), Self(rx))
    }
    fn prochain<T>(&self, quoi: &str, f: impl Fn(AppEvent) -> Option<T>) -> T {
        attendre(quoi, || self.0.try_iter().find_map(&f))
    }
    fn demande(&self) -> Demande {
        self.prochain("demande", |e| match e {
            AppEvent::Principale(Evenement::Demande { quoi, .. }) => Some(quoi),
            _ => None,
        })
    }
    fn formulaire(&self) -> FormResult {
        self.prochain("formulaire", |e| if let AppEvent::Form(f) = e { Some(f) } else { None })
    }
    fn reunion(&self) -> MeetingUiAction {
        self.prochain("action de la réunion", |e| match e {
            AppEvent::MeetingUi(a) if !matches!(a, MeetingUiAction::Placed(..)) => Some(a),
            _ => None,
        })
    }
    fn prete(&self) {
        self.prochain("page prête", |e| matches!(e, AppEvent::Principale(Evenement::Prete) | AppEvent::Fin(Evenement::Prete)).then_some(()));
    }
}

fn listes(f: &Fenetre, long: &str) {
    let ou = |t: &str| if long.is_empty() { t.to_string() } else { long.to_string() };
    f.donner(&donnees("vocabulaire", &json!({ "mots": ["Ambohimanga", "Tsiory", "Novalys", ou("Kerguelen")], "remplacements": [["mésonlune", "Maisonlune"], ["i copa", ou("Ikopa")]] })));
    f.donner(&donnees("historique", &json!([{ "cle": "4", "jour": "Aujourd'hui", "heure": "14:32", "texte": ou("Bonjour Tsiory, je vous envoie le devis."), "ou": "Outlook" }])));
    f.donner(&donnees("reunions", &json!([{ "dossier": "a", "titre": ou("Point hebdo produit"), "detail": "Aujourd'hui, 14:03, 42 min, 3 personnes" }])));
    f.donner(&donnees("voix", &json!([{ "id": "v1", "nom": ou("Tsiory"), "detail": "4 réunions, dernière : hier" }])));
    pump(80);
}

fn ouvrir(genre: Genre, taille: (i32, i32), e: &Etat) -> (Fenetre, Recus) {
    theme::force_dark(Some(e.sombre));
    let (sink, recus) = Recus::nouveau();
    let f = Fenetre::ouvrir(genre, Some((20, 30, taille.0, taille.1)), std::path::Path::new(""), sink).unwrap();
    recus.prete();
    f.montrer(e);
    js(f.vue(), "document.fonts.ready.then(() => 0); 0");
    pump(500);
    (f, recus)
}

fn sans_debordement(v: &WebView, nom: &str) {
    assert_eq!(debordements(v), json!([]), "débordement : {nom}");
}

#[test]
#[ignore = "ouvre des fenêtres : à lancer dans scripts/linux/bac.sh"]
fn pages_de_linux() {
    let _boucle = msgloop::MsgWindow::create().unwrap();
    pages();
    fermeture_et_place();
    page_tuee();
    qui_parlait();
    reunion_en_direct();
    menu_de_l_icone();
    theme::force_dark(None);
}

/// Six rubriques (pas de mode pilote ici), deux thèmes, deux tailles, plis ouverts, textes démesurés.
fn pages() {
    let long = "Un nom de matériel ou une phrase très longue sans fin ".repeat(4) + &"mot-sans-espace".repeat(12);
    for sombre in [false, true] {
        let e = Etat { sombre, apparence: if sombre { "sombre" } else { "clair" }, ..exemple() };
        for t in TAILLES {
            let (f, _r) = ouvrir(Genre::Principale, t, &e);
            let v = f.vue();
            assert_eq!(js(v, "[innerWidth, innerHeight]"), json!([t.0, t.1]));
            assert_eq!(js(v, "[...document.querySelectorAll('.it')].map((x) => x.firstChild.nextSibling.textContent)"), json!(["Accueil", "Dictée", "Réunions", "Vocabulaire", "Historique", "Réglages"]));
            assert_eq!(js(v, "aller('pilote'); page"), json!("accueil"), "le mode pilote n'a pas de page");
            for p in PAGES {
                js(v, &format!("aller('{p}'); 0"));
                listes(&f, "");
                let nom = format!("{p}-{}x{}-{}", t.0, t.1, e.apparence);
                sans_debordement(v, &nom);
                capturer(f.id(), &nom);
                js(v, "document.querySelectorAll('details').forEach((d) => (d.open = true)); document.getElementById('page').scrollTop = 1e6; 0");
                pump(150);
                sans_debordement(v, &format!("{nom}-bas"));
                capturer(f.id(), &format!("{nom}-bas"));
                let texte = js(v, "document.getElementById('page').textContent").as_str().unwrap().to_lowercase();
                for absent in ["mode pilote", "powershell", "ordinateur linux", "windows", "avec ma voix", "horloge"] {
                    assert!(!texte.contains(absent), "{p} : « {absent} »");
                }
                listes(&f, &long);
                sans_debordement(v, &format!("{nom}-long"));
            }
        }
    }
    // Rien ne sort de la page, et elle ne va nulle part.
    let e = exemple();
    let (f, r) = ouvrir(Genre::Principale, TAILLES[0], &e);
    let v = f.vue();
    js(v, "window.sorti = 'attente'; fetch('https://exemple.invalid/').then(() => (sorti = 'oui'), () => (sorti = 'non')); 0");
    attendre("requête", || (js(v, "sorti") == json!("non")).then_some(()));
    js(v, "location.href = 'https://exemple.invalid/'; 0");
    pump(300);
    assert_eq!(js(v, "[location.href, !!window.open('https://exemple.invalid/')]"), json!(["sooavoice://localhost/", false]));
    assert_eq!(js(v, "document.body.setAttribute('onclick', 'window.intrus = 1'); document.body.click(); window.intrus || 0"), json!(0), "script en ligne bloqué");
    // Raccourci : le chiffre d'un clavier AZERTY, dont la touche écrit « & », et les touches des autres familles.
    f.montrer(&Etat { saisie: Some(Saisie { quoi: "dictee", touches: String::new(), erreur: String::new() }), ..e.clone() });
    r.0.try_iter().for_each(drop);
    for (key, code, voulu) in [("&", "Digit1", "Ctrl+Alt+1"), ("a", "KeyQ", "Ctrl+Alt+A"), ("F5", "F5", "Ctrl+Alt+F5"), (" ", "Space", "Ctrl+Alt+Space"), ("7", "Numpad7", "Ctrl+Alt+Num7"), ("Dead", "BracketLeft", "")] {
        js(v, &format!("document.getElementById('dialogue').dispatchEvent(new KeyboardEvent('keydown', {{ key: {key:?}, code: {code:?}, ctrlKey: true, altKey: true, bubbles: true }})); 0"));
        let Demande::Agir(Action::Touches(t)) = r.demande() else { panic!("touches attendues") };
        let lu = crate::win::hotkeys::depuis_touches(t).unwrap_or_default();
        assert_eq!(lu, voulu, "{code}");
        js(v, "attente.clear(); 0");
    }
    f.montrer(&e);
    // Entrée dans la recherche, avec la vraie touche : le réglage trouvé est montré, pas changé.
    js(v, "champQ.focus(); champQ.value = 'bouton flottant'; champQ.dispatchEvent(new Event('input')); 0");
    pump(200);
    r.0.try_iter().for_each(drop);
    assert!(Command::new("xdotool").args(["key", "Return"]).status().unwrap().success());
    attendre("réglage trouvé", || (js(v, "[page, document.activeElement.getAttribute('role')]") == json!(["reglages", "switch"])).then_some(()));
    pump(300);
    assert!(!r.0.try_iter().any(|e| matches!(e, AppEvent::Principale(Evenement::Demande { .. }))), "réglage basculé par Entrée");
    // « Ajouter un mot » avec une sélection : le champ est prêt, et la dictée peut y écrire.
    super::aller_a("vocabulaire", "Mots", Some("Kervadec"), None);
    pump(200);
    assert_eq!(js(v, "[page, onglet, document.activeElement.value]"), json!(["vocabulaire", "mots", "Kervadec"]));
    assert_eq!(CHAMP_DE_PAGE.load(Ordering::Relaxed), f.id());
    // Même demande, fenêtre fermée : elle s'ouvre, puis y va.
    drop(f);
    assert_eq!(CHAMP_DE_PAGE.load(Ordering::Relaxed), 0);
    let (sink, r) = Recus::nouveau();
    super::aller_a("reunions", "Voix mémorisées", None, Some(&sink));
    r.prochain("ouverture demandée", |e| matches!(e, AppEvent::Menu(MenuAction::OuvrirFenetre)).then_some(()));
    let (f, _r) = ouvrir(Genre::Principale, TAILLES[0], &e);
    assert_eq!(js(f.vue(), "[page, document.querySelector('[data-pli=voix]').open]"), json!(["reunions", true]));
}

/// La place ne dérive pas d'une ouverture à l'autre ; la croix prévient l'App, qui décide.
fn fermeture_et_place() {
    let e = exemple();
    let mut place = (60, 80, 1000, 700);
    for _ in 0..3 {
        let (sink, r) = Recus::nouveau();
        let f = Fenetre::ouvrir(Genre::Principale, Some(place), std::path::Path::new(""), sink).unwrap();
        r.prete();
        f.montrer(&e);
        pump(400);
        assert_eq!(f.place(), (60, 80, 1000, 700));
        place = f.place();
        fermer_par_la_croix(f.id());
        r.prochain("croix", |e| matches!(e, AppEvent::Principale(Evenement::Fermee)).then_some(()));
    }
}

fn fermer_par_la_croix(id: isize) {
    let ok = Command::new("wmctrl").args(["-i", "-c", &format!("0x{id:x}")]).status().unwrap().success();
    assert!(ok, "gestionnaire de fenêtres absent ?");
}

/// Une page tuée se relance une fois, seule ; la seconde fois, l'App est prévenue.
fn page_tuee() {
    let e = exemple();
    let (f, r) = ouvrir(Genre::Principale, TAILLES[0], &e);
    tuer_les_pages();
    r.prete();
    f.montrer(&e);
    pump(200);
    assert_eq!(js(f.vue(), "document.querySelectorAll('.it').length"), json!(6));
    capturer(f.id(), "page-relancee");
    tuer_les_pages();
    r.prochain("panne", |e| matches!(e, AppEvent::Principale(Evenement::Panne(_))).then_some(()));
}

fn personne(i: usize, nom: &str, empreinte: bool, extrait: &str) -> NamingSpeaker {
    NamingSpeaker {
        id: format!("s{i}"),
        label: format!("Intervenant {i}"),
        color_index: i,
        name: nom.into(),
        matched: (!nom.is_empty()).then(|| (nom.into(), 0.8)),
        best_score: None,
        has_embedding: empreinte,
        excerpt: extrait.into(),
        can_listen: true,
        speech_seconds: 540.0 / i as f64,
    }
}

/// « Qui parlait ? » : aller-retour, regroupement, page tuée deux fois sans rien perdre, croix.
fn qui_parlait() {
    let d = NamingData {
        title: "Point hebdo produit".into(),
        summary: "52 min · 3 intervenants".into(),
        speakers: vec![
            personne(1, "Marc", true, "Pour le développement, on a pris un peu de retard sur le formulaire de contact."),
            personne(2, "", true, "J'ai fait trois propositions de bannières. Je les présente en fin de semaine, avec deux variantes."),
            personne(3, "", false, "Oui."),
        ],
        remote: None,
        can_regroup: true,
    };
    for sombre in [false, true] {
        let theme_ = if sombre { "sombre" } else { "clair" };
        theme::force_dark(Some(sombre));
        let (sink, r) = Recus::nouveau();
        forms::open_naming(&d, sink);
        let vue = || forms::essai().expect("écran ouvert");
        let id = || vue().id();
        attendre("page des noms", || vue().prete().then_some(()));
        attendre("noms", || (js(vue().vue(), "document.querySelectorAll('.qui').length") == json!(3)).then_some(()));
        sans_debordement(vue().vue(), "noms");
        capturer(id(), &format!("noms-{theme_}"));
        assert_eq!(js(vue().vue(), "[...document.querySelectorAll('.chk input')].map((x) => x.checked)"), json!([false, false]), "jamais coché d'avance");
        let taper = |rang: usize, texte: &str| {
            js(vue().vue(), &format!("{{ const c = document.querySelectorAll('.page .f')[{rang}]; c.value = {texte:?}; c.dispatchEvent(new Event('input', {{ bubbles: true }})); }} 0"));
        };
        taper(0, "Point budget");
        taper(2, "Léa");
        js(vue().vue(), "document.querySelectorAll('.chk input')[1].click(); 0");
        js(vue().vue(), "document.querySelectorAll('.qui button')[1].click(); 0");
        assert_eq!(r.formulaire(), FormResult::Listen("s2".into()));
        // Page tuée : relancée seule, avec ce qui était tapé.
        let tape = || js(vue().vue(), "[...document.querySelectorAll('.page .f, .chk input')].map((x) => (x.type === 'checkbox' ? x.checked : x.value))");
        let voulu = json!(["Point budget", "Marc", false, "Léa", true, ""]);
        assert_eq!(tape(), voulu);
        tuer_les_pages();
        attendre("page relancée", || vue().prete().then_some(()));
        attendre("saisie retrouvée", || (tape() == voulu).then_some(()));
        // Tuée encore : la fenêtre se ferme, l'App le dit, « Nommer les intervenants » la rouvre remplie.
        tuer_les_pages();
        r.prochain("avis", |e| matches!(e, AppEvent::Notify { .. }).then_some(()));
        pump(50);
        assert!(forms::montrer_nommage());
        attendre("écran rouvert", || vue().prete().then_some(()));
        attendre("saisie gardée", || (tape() == voulu).then_some(()));
        if sombre {
            // La croix garde tout, sans ouvrir la suite.
            fermer_par_la_croix(id());
            let FormResult::Named(n) = r.formulaire() else { panic!("noms attendus") };
            assert_eq!((n.title.as_str(), n.suite, n.entries[1].clone()), ("Point budget", None, ("s2".into(), "Léa".into(), true)));
        } else {
            js(vue().vue(), "document.querySelectorAll('[name=distance]')[1].click(); 0");
            assert_eq!(r.formulaire(), FormResult::Regroup { remote: Some(1), title: "Point budget".into() });
            let un = NamingData { title: "Point budget".into(), speakers: vec![d.speakers[1].clone()], remote: Some(1), ..d.clone() };
            forms::open_naming(&un, EventSink::detached(crossbeam_channel::unbounded().0));
            pump(300);
            attendre("regroupement", || (tape() == json!(["Point budget", "", false])).then_some(()));
            taper(1, "Léa");
            pump(50);
            js(vue().vue(), "document.querySelector('#bas .pr').click(); 0");
            let FormResult::Named(n) = r.formulaire() else { panic!("noms attendus") };
            assert_eq!(n.entries, [("s2".into(), "Léa".into(), false)]);
            assert!(n.suite.is_some(), "la suite s'ouvre à la même place");
        }
        pump(100);
        assert!(!forms::montrer_nommage(), "l'écran est fermé");
    }
}

/// Réunion en direct : texte, pause, titre, réduction, page tuée, fin.
fn reunion_en_direct() {
    let a = |m: u32, s: u32| chrono::Local::now().date_naive().and_hms_opt(14, m, s).unwrap().and_local_timezone(chrono::Local).unwrap();
    let qui = |index: usize| LiveSpeaker { index, label: if index == 0 { "Moi".into() } else { format!("Intervenant {index}") } };
    for sombre in [false, true] {
        let theme_ = if sombre { "sombre" } else { "clair" };
        theme::force_dark(Some(sombre));
        let (sink, r) = Recus::nouveau();
        let w = MeetingWindow::create("Point hebdo produit", None, true, sink).unwrap();
        let vue = || w.essai().expect("fenêtre ouverte");
        let id = || vue().id();
        attendre("page de la réunion", || vue().prete().then_some(()));
        attendre("réunion", || (js(vue().vue(), "!!document.getElementById('chrono')") == json!(true)).then_some(()));
        capturer(id(), &format!("reunion-vide-{theme_}"));
        w.push_entry(a(3, 0), qui(0), "Bonjour à tous. On fait le point sur la page d'accueil.");
        w.push_entry(a(3, 8), qui(0), "Qui commence ?");
        for i in 1..9 {
            w.push_entry(a(4 + i as u32, 0), qui(i), "J'ai fait trois propositions de bannières. Je les présente en fin de semaine, avec deux variantes de couleurs.");
        }
        w.push_pause_start("14:20");
        w.push_notice("Le son de l'ordinateur ne donne rien depuis deux minutes.");
        w.push_pause_end("14:25");
        w.relabel(2, "Léa");
        pump(200);
        assert_eq!(js(vue().vue(), "[rouleau.children.length, rouleau.children[0].textContent, rouleau.children[2].querySelector('b').textContent]"), json!([11, "14:03MoiBonjour à tous. On fait le point sur la page d'accueil. Qui commence ?", "Léa"]));
        assert_eq!(js(vue().vue(), "[enBas(), document.querySelectorAll('.fil .btn').length]"), json!([true, 0]), "la dernière phrase est visible");
        sans_debordement(vue().vue(), "réunion");
        capturer(id(), &format!("reunion-{theme_}"));
        // Remonté dans le texte : une nouvelle phrase ne le fait pas bouger.
        js(vue().vue(), "rouleau.scrollTop = 0; 0");
        pump(200);
        w.push_entry(a(30, 0), qui(0), "On continue.");
        pump(100);
        assert_eq!(js(vue().vue(), "[rouleau.scrollTop, document.querySelector('.fil .btn').textContent]"), json!([0, "Revenir au direct"]));
        capturer(id(), &format!("reunion-remontee-{theme_}"));
        js(vue().vue(), "document.querySelector('.fil .btn').click(); 0");
        pump(100);
        assert_eq!(js(vue().vue(), "enBas()"), json!(true));
        let clic = |nom: &str| js(vue().vue(), &format!("[...document.querySelectorAll('button')].find((b) => (b.textContent || b.title) === {nom:?} || b.title === {nom:?}).click(); 0"));
        clic("Pause");
        assert_eq!(r.reunion(), MeetingUiAction::Pause);
        w.set_phase(Phase::Paused);
        pump(100);
        clic("Reprendre");
        assert_eq!(r.reunion(), MeetingUiAction::Resume);
        capturer(id(), &format!("reunion-pause-{theme_}"));
        js(vue().vue(), "document.querySelectorAll('[name=distance]')[2].click(); 0");
        assert_eq!(r.reunion(), MeetingUiAction::Remote(Some(2)));
        // Titre : la fenêtre prend le clavier le temps de la saisie, puis le rend.
        clic("Renommer");
        assert_eq!(r.reunion(), MeetingUiAction::EditTitle);
        let (s2, _) = Recus::nouveau();
        forms::open_title("Point hebdo produit", s2);
        pump(300);
        assert_eq!(js(vue().vue(), "document.activeElement.value"), json!("Point hebdo produit"));
        capturer(id(), &format!("reunion-titre-{theme_}"));
        js(vue().vue(), "document.activeElement.value = 'Point budget'; document.querySelector('dialog .pr').click(); 0");
        assert_eq!(r.formulaire(), FormResult::Title("Point budget".into()));
        w.set_title("Point budget");
        pump(200);
        assert_eq!(js(vue().vue(), "[document.getElementById('dialogue').open, document.querySelector('.haut h1').textContent]"), json!([false, "Point budget"]));
        // La croix réduit : rien n'est envoyé, et l'App la ramène.
        fermer_par_la_croix(id());
        pump(400);
        assert!(r.0.try_iter().all(|e| !matches!(e, AppEvent::MeetingUi(MeetingUiAction::Closed))), "la réunion n'est pas fermée");
        assert!(etat_x(id()).contains("Iconic"), "{}", etat_x(id()));
        w.show();
        pump(400);
        assert!(etat_x(id()).contains("Normal"), "{}", etat_x(id()));
        // Page tuée deux fois : tout le texte revient.
        let lignes = || js(vue().vue(), "rouleau.querySelectorAll('.dire, .coupure, .avis').length");
        tuer_les_pages();
        attendre("page relancée", || vue().prete().then_some(()));
        attendre("réunion relancée", || (lignes() == json!(12)).then_some(()));
        tuer_les_pages();
        r.prochain("avis", |e| matches!(e, AppEvent::Notify { .. }).then_some(()));
        pump(50);
        assert!(w.essai().is_none());
        w.push_entry(a(40, 0), qui(1), "Pendant ce temps, la réunion continue.");
        w.show();
        attendre("page rouverte", || vue().prete().then_some(()));
        attendre("réunion rouverte", || (lignes() == json!(13)).then_some(()));
        for (p, nom) in [(Phase::Finalizing("transcription, 40 %".into()), "preparation"), (Phase::Naming, "noms"), (Phase::Failed("disque plein".into()), "echec"), (Phase::Done("/home/exemple/Documents/Sooavoice/Réunions/2026-12-29 Point budget".into()), "fini")] {
            w.set_phase(p);
            pump(150);
            sans_debordement(vue().vue(), nom);
            capturer(id(), &format!("reunion-{nom}-{theme_}"));
        }
        clic("Ouvrir le dossier");
        assert_eq!(r.reunion(), MeetingUiAction::OpenFolder);
        clic("Fermer");
        assert_eq!(r.reunion(), MeetingUiAction::Closed);
    }
}

fn etat_x(id: isize) -> String {
    let s = Command::new("xprop").args(["-id", &id.to_string(), "WM_STATE"]).output().unwrap();
    String::from_utf8_lossy(&s.stdout).into_owned()
}

/// Clic droit sur une fenêtre de Sooavoice (le bouton flottant) : le menu s'ouvre sous la souris, reste
/// ouvert quand le bouton se relève, et répond au clavier.
fn menu_de_l_icone() {
    let xdotool = |a: &[&str]| assert!(Command::new("xdotool").args(a).status().unwrap().success());
    let (sink, r) = Recus::nouveau();
    let etat = crate::types::UiStatus { listen: crate::types::ListenState::Off, backend: crate::types::BackendState::Loading, error: None, pilot: None, correction_auto: false, reunion: None };
    let t = Tray::new(&etat, &menu(), sink).unwrap();
    let _dessous = ouvrir(Genre::Principale, TAILLES[0], &exemple());
    // libdbusmenu cache le menu une fois, juste après l'avoir donné à l'icône.
    pump(1500);
    xdotool(&["mousemove", "700", "700", "mousedown", "3"]);
    pump(100);
    t.show_menu_at(0, 700, 700);
    pump(100);
    xdotool(&["mouseup", "3"]);
    pump(500);
    capturer_quoi("root", "menu");
    // Flèche bas, puis Entrée : la première ligne.
    xdotool(&["key", "Down", "Return"]);
    r.prochain("première ligne", |e| matches!(e, AppEvent::Menu(MenuAction::OuvrirFenetre)).then_some(()));
}
