//! Essais du bouton flottant et des bulles dans de vraies fenêtres. À lancer dans le bac
//! (`scripts/linux/bac.sh`), avec un gestionnaire de fenêtres : la fenêtre du dessous est `xev`, un autre
//! programme, qui écrit chaque touche et chaque clic qu'il reçoit. Captures dans `$SOOAVOICE_APERCUS`.
//!
//! Un seul essai : GTK reste lié au fil qui l'a ouvert.

use super::*;
use crate::types::{BackendState, ListenState, MenuAction, ToastAction, ToastKind};
use crate::ui::tray::{Tray, tests::state as menu};
use crate::ui::{msgloop, toast};
use crossbeam_channel::{Receiver, unbounded};
use gtk::glib::translate::ToGlibPtr;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn pump(ms: u64) {
    msgloop::dans(Duration::from_millis(ms), msgloop::quit);
    assert_eq!(msgloop::run(&mut || {}, &mut || {}), 0);
}

fn attendre(quoi: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(20), "{quoi} : trop long");
        pump(20);
    }
}

fn sortie(prog: &str, a: &[&str]) -> String {
    let s = Command::new(prog).args(a).output().unwrap();
    assert!(s.status.success(), "{prog} {a:?} : {}", String::from_utf8_lossy(&s.stderr));
    String::from_utf8_lossy(&s.stdout).trim().to_string()
}

/// Pixels par point.
fn echelle() -> i32 {
    std::env::var("GDK_SCALE").ok().and_then(|e| e.parse().ok()).unwrap_or(1)
}

/// Souris, en points, puis d'autres ordres de xdotool.
fn souris((x, y): (i32, i32), suite: &[&str]) {
    let (x, y) = ((x * echelle()).to_string(), (y * echelle()).to_string());
    let mut a = vec!["mousemove", x.as_str(), y.as_str()];
    a.extend(suite);
    sortie("xdotool", &a);
    pump(150);
}

fn capturer(nom: &str) {
    let d = std::env::var("SOOAVOICE_APERCUS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/target/apercus").into());
    std::fs::create_dir_all(&d).unwrap();
    pump(150);
    let suffixe = if echelle() == 1 { String::new() } else { format!("-x{}", echelle()) };
    sortie("import", &["-window", "root", &format!("{d}/{nom}{suffixe}.png")]);
}

/// Fenêtre d'un autre programme, et ce qu'elle a reçu.
struct Dessous {
    processus: Child,
    id: String,
    recu: std::path::PathBuf,
}

impl Dessous {
    fn ouvrir() -> Self {
        let recu = std::env::temp_dir().join(format!("xev-{}", std::process::id()));
        let e = echelle();
        // Sans tampon : chaque évènement est lisible aussitôt.
        let processus = Command::new("stdbuf")
            .args(["-oL", "xev", "-name", "Dessous", "-geometry", &format!("{}x{}+{}+{}", 900 * e, 700 * e, 100 * e, 60 * e), "-event", "keyboard", "-event", "button"])
            .stdout(std::fs::File::create(&recu).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        attendre("xev", || Command::new("xdotool").args(["search", "--name", "^Dessous$"]).output().unwrap().status.success());
        let id = sortie("xdotool", &["search", "--name", "^Dessous$"]);
        sortie("xdotool", &["windowactivate", "--sync", &id]);
        Self { processus, id, recu }
    }

    fn recus(&self, quoi: &str) -> usize {
        std::fs::read_to_string(&self.recu).unwrap().matches(quoi).count()
    }

    /// Toujours active, et les touches y arrivent.
    fn garde_le_clavier(&self, quand: &str) {
        assert_eq!(sortie("xdotool", &["getactivewindow"]), self.id, "{quand} : fenêtre active changée");
        let avant = self.recus("KeyPress");
        sortie("xdotool", &["key", "a"]);
        attendre(quand, || self.recus("KeyPress") > avant);
    }
}

impl Drop for Dessous {
    fn drop(&mut self) {
        let _ = self.processus.kill();
        let _ = self.processus.wait();
        let _ = std::fs::remove_file(&self.recu);
    }
}

/// Place et taille lues par un autre programme, en points.
fn cadre_x11(id: isize) -> Cadre {
    let s = sortie("xwininfo", &["-id", &id.to_string()]);
    let n = |cle: &str| -> i32 { s.lines().find_map(|l| l.trim().strip_prefix(cle)).unwrap().trim().parse().unwrap() };
    let (x, y, e) = (n("Absolute upper-left X:"), n("Absolute upper-left Y:"), echelle());
    let (l, h) = (n("Width:"), n("Height:"));
    assert_eq!((x % e, y % e, l % e, h % e), (0, 0, 0, 0));
    (x / e, y / e, (x + l) / e, (y + h) / e)
}

struct Recus(Receiver<AppEvent>);

impl Recus {
    fn nouveau() -> (EventSink, Self) {
        let (tx, rx) = unbounded();
        (EventSink::detached(tx), Self(rx))
    }

    fn bouton(&self) -> Vec<FloatEvent> {
        self.0.try_iter().filter_map(|e| if let AppEvent::Float(f) = e { Some(f) } else { None }).collect()
    }
}

fn etat(listen: ListenState, backend: BackendState, error: Option<&str>, auto: bool) -> UiStatus {
    UiStatus { listen, backend, error: error.map(Into::into), pilot: None, correction_auto: auto, reunion: None }
}

fn gpu() -> BackendState {
    BackendState::Gpu { device_name: String::new() }
}

#[test]
#[ignore = "ouvre des fenêtres : à lancer dans scripts/linux/bac.sh"]
fn bouton_et_bulles_de_linux() {
    let _boucle = msgloop::MsgWindow::create().unwrap();
    // Comme dans l'application, où le menu de l'icône écrit avant la première bulle.
    assert!(gtk::Label::new(None).create_pango_layout(Some("Sooavoice")).pixel_size().0 > 0);
    let d = Dessous::ouvrir();
    bouton(&d);
    bulles(&d);
    menu_du_bouton(&d);
    transparence();
    theme::force_dark(None);
}

fn bouton(d: &Dessous) {
    let (sink, r) = Recus::nouveau();
    let ecoute = etat(ListenState::Listening, gpu(), None, true);
    let mut b = FloatButton::create(Some((500, 400)), 48, &ecoute, sink).unwrap();
    assert!(cadre_affiche().is_none(), "créé caché");
    b.set_visible(true);
    pump(200);
    assert_eq!((b.position(), cadre_x11(b.hwnd()), cadre_affiche()), ((500, 400), (500, 400, 548, 448), Some((500, 400, 548, 448))));
    capturer("bouton-ecoute");
    d.garde_le_clavier("bouton affiché");

    // Clics : le centre, puis le carré.
    souris((520, 420), &["click", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::Clicked]);
    d.garde_le_clavier("clic");
    souris((538, 437), &["click", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::ToggleCorrectionAuto]);
    souris((520, 420), &["click", "--repeat", "2", "--delay", "60", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::Clicked, FloatEvent::Clicked], "double-clic");
    souris((520, 420), &["click", "3"]);
    assert_eq!(r.bouton(), [FloatEvent::ContextMenu { x: 520, y: 420 }]);
    // Hors de la tuile, le clic va à la fenêtre dessous.
    let avant = d.recus("ButtonPress");
    souris((500, 400), &["click", "1"]);
    attendre("clic dans le coin vide", || d.recus("ButtonPress") > avant);
    assert_eq!(r.bouton(), []);

    // Toujours devant : fenêtre ramenée, puis en plein écran.
    sortie("xdotool", &["windowraise", &d.id, "windowactivate", "--sync", &d.id]);
    souris((520, 420), &["click", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::Clicked], "fenêtre ramenée devant");
    sortie("wmctrl", &["-i", "-r", &d.id, "-b", "add,fullscreen"]);
    pump(400);
    capturer("bouton-plein-ecran");
    souris((520, 420), &["click", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::Clicked], "plein écran");
    sortie("wmctrl", &["-i", "-r", &d.id, "-b", "remove,fullscreen"]);
    pump(300);

    // Glisser, au-delà du bord aussi.
    souris((520, 420), &["mousedown", "1"]);
    capturer("bouton-enfonce");
    for p in [(521, 421), (560, 440), (900, 300)] {
        souris(p, &[]);
    }
    assert_eq!(r.bouton(), [], "place envoyée à la fin seulement");
    souris((901, 300), &["mouseup", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::Moved { x: 881, y: 280 }]);
    assert_eq!((b.position(), cadre_x11(b.hwnd())), ((881, 280), (881, 280, 929, 328)));
    d.garde_le_clavier("glisser");
    // Caché pendant un glisser : la place est gardée, sans clic.
    souris((901, 300), &["mousedown", "1", "mousemove", &(1001 * echelle()).to_string(), &(300 * echelle()).to_string()]);
    b.set_visible(false);
    souris((1001, 300), &["mouseup", "1"]);
    assert_eq!(r.bouton(), [FloatEvent::Moved { x: 981, y: 280 }]);
    assert!(cadre_affiche().is_none());
    b.set_visible(true);
    pump(200);
    assert_eq!(cadre_x11(b.hwnd()), (981, 280, 1029, 328), "même place après avoir été caché");
    drop(b);
    assert!(cadre_affiche().is_none());

    // Chaque état, et les trois tailles des réglages.
    let etats = [
        ("charge", etat(ListenState::Off, BackendState::Loading, None, false), false),
        ("coupe", etat(ListenState::Off, gpu(), None, false), false),
        ("ecoute", etat(ListenState::Listening, gpu(), None, false), false),
        ("transcrit", etat(ListenState::Transcribing, gpu(), None, true), false),
        ("secours", etat(ListenState::Listening, BackendState::CpuFallback { reason: "essai".into() }, None, true), false),
        ("reunion", etat(ListenState::Off, gpu(), None, false), true),
        ("erreur", etat(ListenState::Off, gpu(), Some("essai"), false), false),
    ];
    let mut tous = Vec::new();
    for (j, taille) in [32, 48, 72].into_iter().enumerate() {
        for (i, (_, e, reunion)) in etats.iter().enumerate() {
            let place = (150 + 110 * i as i32, 120 + 110 * j as i32);
            let mut b = FloatButton::create(Some(place), taille, &etats[0].1, Recus::nouveau().0).unwrap();
            b.set_visible(true);
            b.set_status(e);
            b.set_meeting(*reunion);
            let t = taille as i32;
            pump(30);
            assert_eq!(cadre_x11(b.hwnd()), (place.0, place.1, place.0 + t, place.1 + t));
            tous.push(b);
        }
    }
    capturer("bouton-etats");
    drop(tous);
    // Place d'un écran débranché, ou aucune : en bas à droite.
    let (_, _, droite, bas) = travail(None);
    for p in [None, Some((90_000, 10)), Some((-500, -500))] {
        let b = FloatButton::create(p, 48, &ecoute, Recus::nouveau().0).unwrap();
        assert_eq!(b.position(), (droite - 72, bas - 72));
    }
}

fn bulles(d: &Dessous) {
    let ecoute = etat(ListenState::Listening, gpu(), None, false);
    let (_, _, droite, bas) = travail(None);
    let ici = || toast::essai().expect("bulle affichée").1;
    let mut b = FloatButton::create(None, 48, &ecoute, Recus::nouveau().0).unwrap();
    let chemin = "Dossier illisible : /home/quelquun/Documents/Sooavoice/Reunions/2026-12-29_Point_hebdo_produit_et_suivi";
    let cas = [
        ("info", "Écoute activée.", ToastKind::Info),
        ("attention", "Transcription ralentie, le processeur est utilisé : la carte graphique n'a pas assez de mémoire libre.", ToastKind::Warning),
        ("chemin", chemin, ToastKind::Warning),
        ("erreur", "Écoute impossible : micro débranché.", ToastKind::Error),
    ];
    let mut places = Vec::new();
    for sombre in [false, true] {
        theme::force_dark(Some(sombre));
        let t = if sombre { "sombre" } else { "clair" };
        for (nom, texte, genre) in cas {
            toast::show(texte, genre);
            let (id, c) = toast::essai().unwrap();
            pump(150);
            assert_eq!(cadre_x11(id), c);
            let police = toast::fenetre().unwrap().pango_context().load_font(&gtk::pango::FontDescription::from_string("Sooa Inter")).unwrap();
            assert_eq!(police.describe().family().as_deref(), Some("Sooa Inter"));
            assert_eq!((droite - c.2, bas - c.3), (8, 8), "sans bouton : dans le coin");
            capturer(&format!("bulle-{nom}-{t}"));
            places.push((c.2 - c.0, c.3 - c.1));
        }
    }
    assert!(places.iter().all(|(l, _)| *l <= 320 + 14 + 44), "{places:?}");
    // Une ligne : 21 points de texte, deux bords de 12.
    assert_eq!(places[0].1, 45);
    d.garde_le_clavier("bulle affichée");

    // Au-dessus du bouton ; toujours devant les autres fenêtres.
    b.set_visible(true);
    let fait = Arc::new(AtomicUsize::new(0));
    let f = fait.clone();
    let annuler = ToastAction { label: "Annuler".into(), run: Arc::new(move || _ = f.fetch_add(1, Ordering::Relaxed)) };
    let corrige = "Phrase corrigée : « Je vous envoie les devis corrigés dans la journée. »";
    toast::show_action(corrige, ToastKind::Info, annuler.clone());
    pump(100);
    let c = ici();
    let bouton = cadre_affiche().unwrap();
    assert_eq!((c.2, c.3), (bouton.2, bouton.1 - 8));
    capturer("bulle-bouton");
    sortie("xdotool", &["windowraise", &d.id]);
    // Sur « Annuler » : l'action, une fois.
    souris((c.0 + 30, c.3 - 25), &["click", "1"]);
    assert_eq!((fait.load(Ordering::Relaxed), toast::essai()), (1, None));
    d.garde_le_clavier("clic sur « Annuler »");
    // Ailleurs, ou du bouton droit : fermée seulement.
    for (p, n) in [((c.0 + 30, c.1 + 15), "1"), ((c.0 + 30, c.3 - 25), "3")] {
        toast::show_action(corrige, ToastKind::Info, annuler.clone());
        pump(100);
        souris(p, &["click", n]);
        assert_eq!((fait.load(Ordering::Relaxed), toast::essai()), (1, None));
    }

    // Une autre bulle passe devant la question, qui revient ensuite.
    toast::set_sticky(Some(("Exécuter cette commande ?", ToastKind::Warning)));
    let question = ici();
    toast::show("Écoute activée.", ToastKind::Info);
    let t = Instant::now();
    assert_ne!(ici(), question);
    attendre("retour de la question", || toast::essai().is_some_and(|b| b.1 == question));
    assert!((2_400..4_000).contains(&t.elapsed().as_millis()), "{:?}", t.elapsed());
    toast::set_sticky(None);
    assert_eq!(toast::essai(), None);
    // La minuterie d'une bulle remplacée ne ferme pas la suivante.
    toast::show("Écoute activée.", ToastKind::Info);
    pump(1_500);
    toast::show("Écoute coupée.", ToastKind::Info);
    pump(1_600);
    assert!(toast::essai().is_some());
    toast::close();

    // Traversée par les clics, et sans croix.
    toast::set_click_through(true);
    b.set_visible(false);
    drop(b);
    let mut b = FloatButton::create(Some((700, 500)), 48, &ecoute, Recus::nouveau().0).unwrap();
    b.set_visible(true);
    toast::show("Tâche en cours : les clics passent dessous.", ToastKind::Info);
    let avant = d.recus("ButtonPress");
    let c = ici();
    souris((c.0 + 20, c.1 + 20), &["click", "1"]);
    attendre("clic au travers", || d.recus("ButtonPress") > avant);
    assert!(toast::essai().is_some());
    capturer("bulle-traversee");
    toast::set_click_through(false);
    toast::close();

    // Texte du bureau à 150 % : le bouton et la bulle grandissent ensemble.
    let reglages = gtk::Settings::default().unwrap();
    let avant = reglages.gtk_xft_dpi();
    reglages.set_gtk_xft_dpi(144 * 1024);
    b.set_visible(true);
    toast::show_action(corrige, ToastKind::Error, annuler);
    pump(100);
    assert_eq!(cadre_x11(b.hwnd()), (700, 500, 772, 572));
    capturer("bulle-150");
    toast::close();
    reglages.set_gtk_xft_dpi(avant);
}

/// Clic droit sur le bouton : le menu s'ouvre et reste, même si l'état change au même moment et pendant.
fn menu_du_bouton(d: &Dessous) {
    theme::force_dark(Some(false));
    let ecoute = etat(ListenState::Off, gpu(), None, false);
    let (sink, r) = Recus::nouveau();
    let mut b = FloatButton::create(Some((700, 500)), 48, &ecoute, sink.clone()).unwrap();
    b.set_visible(true);
    let mut m = menu();
    let mut t = Tray::new(&ecoute, &m, sink).unwrap();
    pump(1_500);
    for tour in 0..3 {
        souris((720, 520), &["click", "3"]);
        let [FloatEvent::ContextMenu { x, y }] = r.bouton()[..] else { panic!("clic droit") };
        // Ce que fait l'App : l'état du menu, puis le menu.
        m.meeting.active = tour == 1;
        t.set_menu_state(&m);
        t.show_menu_at(b.hwnd(), x, y);
        pump(700);
        m.meeting.naming = tour == 2;
        m.meeting.paused = tour == 1;
        t.set_menu_state(&m);
        pump(700);
        capturer(&format!("bouton-menu-{tour}"));
        sortie("xdotool", &["key", "Down", "Return"]);
        let ouvre = || r.0.try_iter().any(|e| matches!(e, AppEvent::Menu(MenuAction::OuvrirFenetre)));
        attendre(&format!("première ligne du menu, tour {tour}"), ouvre);
        pump(200);
        d.garde_le_clavier("menu refermé");
    }
}

/// Avec un gestionnaire de composition. Il n'y en a pas dans le bac : cet essai se déclare à sa place, et
/// lit l'image de la fenêtre, transparence comprise.
fn transparence() {
    let ecoute = etat(ListenState::Listening, gpu(), None, true);
    let mut b = FloatButton::create(Some((700, 500)), 48, &ecoute, Recus::nouveau().0).unwrap();
    b.set_visible(true);
    pump(100);
    let forme = |id: isize| sortie("xwininfo", &["-shape", "-id", &id.to_string()]);
    assert!(!forme(b.hwnd()).contains("No window shape defined"), "sans composition : découpée");
    let faux = gtk::Invisible::new();
    faux.realize();
    let atome = gdk::Atom::intern("_NET_WM_CM_S0");
    let f = faux.window().unwrap();
    // SAFETY : fenêtre réalisée, atome valide.
    let pris = unsafe { gdk::ffi::gdk_selection_owner_set(f.to_glib_none().0, atome.to_glib_none().0, 0, 1) };
    assert_ne!(pris, 0);
    attendre("composition vue", || ecran().unwrap().is_composited());
    pump(200);
    assert!(forme(b.hwnd()).contains("No window shape defined"), "avec composition : entière");
    toast::show("Écoute activée.", ToastKind::Info);
    pump(200);
    let d = std::env::var("SOOAVOICE_APERCUS").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/target/apercus").into());
    for (f, nom) in [(b.bouton.petite.fen.clone(), "bouton"), (toast::fenetre().unwrap(), "bulle")] {
        let (l, h) = f.size();
        let image = f.window().unwrap().pixbuf(0, 0, l, h).unwrap();
        let alpha = |x: usize, y: usize| {
            let o = image.read_pixel_bytes();
            o[y * echelle() as usize * image.rowstride() as usize + x * echelle() as usize * 4 + 3]
        };
        assert!(image.has_alpha() && alpha(0, 0) < 40 && alpha(l as usize / 2, h as usize / 2) == 255, "{nom}");
        image.savev(format!("{d}/transparent-{nom}-x{}.png", echelle()), "png", &[]).unwrap();
    }
    toast::close();
}
