//! Vraie saisie dans de vraies fenêtres GTK, par le même chemin que la dictée. Ces essais tapent au clavier :
//! seulement dans le bac, un à la fois, par `crates/sooavoice-linux/essais/application.sh`, qui prépare le
//! bureau et le faux logind.

use std::io::{BufRead, BufReader, Lines, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use serde_json::{Value, json};

use super::*;
use crate::app::{CleanCtx, OutputCtx, PasteCtx, SharedVocab, deliver, taper_en_direct};
use crate::types::{AppEvent, AudioOrigin, BackendKind, CommandSettings, EventSink, HotkeyAction, LastInjection, OutputEvent, Transcript};
use crate::win::{Capacites, capacites, clipboard, hotkeys, selection, session, userinput};

#[path = "essais_wayland.rs"]
mod wayland;

// ------------------------------------------------------------------ outils

fn essais() -> String {
    std::env::var("SOOAVOICE_ESSAIS").expect("à lancer par essais/application.sh, dans le bac")
}

fn pause(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

#[track_caller]
fn jusqua(quoi: &str, mut f: impl FnMut() -> bool) {
    let fin = Instant::now() + Duration::from_secs(8);
    while !f() {
        assert!(Instant::now() < fin, "jamais vrai : {quoi}");
        pause(20);
    }
}

fn lancer(programme: &str, args: &[&str]) -> String {
    let s = Command::new(programme).args(args).output().unwrap_or_else(|e| panic!("{programme} : {e}"));
    assert!(s.status.success(), "{programme} {args:?} : {}", String::from_utf8_lossy(&s.stderr));
    String::from_utf8_lossy(&s.stdout).into_owned()
}

/// L'utilisateur : ses touches ne sont pas annoncées par la crate.
fn xdotool(args: &[&str]) {
    lancer("xdotool", args);
}

fn disposition() -> String {
    lancer("xkbcomp", &["-w0", ":99", "-"])
}

struct Script {
    enfant: Child,
    entree: ChildStdin,
    sortie: Lines<BufReader<ChildStdout>>,
}

impl Script {
    fn lancer(nom: &str, args: &[&str]) -> Self {
        let mut enfant = Command::new("python3")
            .arg(format!("{}/{nom}", essais()))
            .args(args)
            .env("GDK_BACKEND", if foreground::sous_wayland() { "wayland" } else { "x11" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (entree, sortie) = (enfant.stdin.take().unwrap(), BufReader::new(enfant.stdout.take().unwrap()).lines());
        Self { enfant, entree, sortie }
    }

    fn ecrire(&mut self, ligne: &str) {
        writeln!(self.entree, "{ligne}").unwrap();
    }

    fn lire(&mut self) -> String {
        self.sortie.next().unwrap().unwrap()
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = self.enfant.kill();
        let _ = self.enfant.wait();
    }
}

struct Zone(Script);

impl Zone {
    fn ouvrir(classe: &str, titre: &str) -> Self {
        let z = Self(Script::lancer("zone.py", &[classe, titre]));
        z.devant(titre);
        z
    }

    fn devant(&self, titre: &str) {
        let active = || Command::new("xdotool").args(["getactivewindow", "getwindowname"]).output().unwrap().stdout;
        jusqua(&format!("« {titre} » au premier plan"), || String::from_utf8_lossy(&active()).trim_end() == titre);
        // Le clavier suit l'annonce du bureau de quelques instants.
        jusqua("clavier à cette fenêtre", || foreground::foreground_window().is_some_and(|w| w.pid == self.0.enfant.id()));
    }

    fn dire(&mut self, commande: &str, arg: &str) -> Value {
        self.0.ecrire(&json!([commande, arg]).to_string());
        serde_json::from_str(&self.0.lire()).unwrap()
    }

    fn texte(&mut self) -> String {
        self.dire("texte", "").as_str().unwrap().to_owned()
    }

    /// Ce texte, et rien de plus ensuite.
    #[track_caller]
    fn attend(&mut self, voulu: &str) {
        let fin = Instant::now() + Duration::from_secs(4);
        while self.texte() != voulu {
            assert!(Instant::now() < fin, "voulu {voulu:?}\nlu    {:?}", self.texte());
            pause(20);
        }
        pause(100);
        assert_eq!(self.texte(), voulu);
    }

    fn vider(&mut self) {
        self.dire("mettre", "");
        self.dire("focus", "texte");
    }
}

/// Faux logind, le même pour tous les essais d'un lancement.
static LOGIND: Mutex<Option<Script>> = Mutex::new(None);

/// Écran connu et ouvert, clavier français, frappes suivies. Un seul essai à la fois.
fn bureau_pret() -> MutexGuard<'static, Option<Script>> {
    assert_eq!(std::env::var("BAC").as_deref(), Ok("1"), "seulement dans le bac");
    static JOURNAL: OnceLock<()> = OnceLock::new();
    JOURNAL.get_or_init(|| drop(tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).try_init()));
    let mut logind = LOGIND.lock().unwrap_or_else(|e| e.into_inner());
    if logind.is_none() {
        let mut l = Script::lancer("faux_logind.py", &[]);
        assert_eq!(l.lire(), "prêt");
        *logind = Some(l);
        drop(session::SessionWindow::create(Box::new(|_| {})).unwrap());
    }
    jusqua("écran ouvert", foreground::input_desktop_is_default);
    lancer("setxkbmap", &["-layout", "fr", "-variant", ""]);
    userinput::start();
    assert!(userinput::active());
    logind
}

fn reglages() -> InjectionSettings {
    InjectionSettings { modifier_wait_ms: 200, ..Default::default() }
}

/// Une dictée : le chemin de l'application, de la phrase transcrite à la fenêtre.
struct Dictee {
    ctx: OutputCtx,
    last: Option<LastInjection>,
    rx: Receiver<AppEvent>,
}

impl Dictee {
    fn nouvelle(injection: InjectionSettings, commandes: CommandSettings) -> Self {
        let (tx, rx) = unbounded();
        let ctx = OutputCtx {
            injection,
            history: None,
            vocab: SharedVocab::default(),
            log_text: false,
            events: EventSink::detached(tx),
            only_into: None,
            paste: Some(Arc::new(PasteCtx::new(&commandes, Arc::new(true.into())))),
            relays: None,
            remote_copy: Mutex::new(None),
            clean: Some(Arc::new(CleanCtx::for_tests(&commandes))),
            correct: None,
            pilot: None,
        };
        Self { ctx, last: None, rx }
    }

    /// Dite cinq secondes après la précédente, le tout dans le passé : les pauses qu'« Alefa » exige.
    fn transcription(texte: &str) -> Transcript {
        static DEPART: OnceLock<Instant> = OnceLock::new();
        static RANG: AtomicU32 = AtomicU32::new(0);
        let depart = *DEPART.get_or_init(|| Instant::now() - Duration::from_secs(1_000));
        let fin = depart + Duration::from_secs(5) * RANG.fetch_add(1, Ordering::Relaxed);
        Transcript {
            segment_id: 1,
            origin: AudioOrigin::Microphone,
            text: texte.into(),
            raw_text: texte.into(),
            speech_start_at: fin - Duration::from_millis(900),
            pause_before_ms: 10_000,
            speech_end_at: fin,
            detected_at: Instant::now(),
            transcribed_at: Instant::now(),
            audio_ms: 900,
            inference_ms: 50,
            backend: BackendKind::Cpu,
            forced_cut: false,
            meeting: false,
            pilot: false,
            ptt: false,
            malagasy: false,
        }
    }

    /// Résultat d'une phrase, ou bulle d'une commande.
    fn dire(&mut self, texte: &str) -> Result<InjectOutcome, String> {
        deliver(&Self::transcription(texte), &self.ctx, &mut self.last);
        let mut r = Err(String::new());
        while let Ok(e) = self.rx.try_recv() {
            match e {
                AppEvent::Output(OutputEvent::Injected { outcome, .. }) => r = Ok(outcome),
                AppEvent::Notify { text, .. } => r = Err(text),
                _ => {}
            }
        }
        r
    }

    #[track_caller]
    fn tapee(&mut self, texte: &str) {
        let r = self.dire(texte);
        assert!(r.as_ref().is_ok_and(InjectOutcome::delivered), "{texte} : {r:?}");
    }

    #[track_caller]
    fn refus(&mut self, texte: &str) -> NotTyped {
        match self.dire(texte) {
            Ok(InjectOutcome::NotTyped(n)) => n,
            r => panic!("{r:?}"),
        }
    }
}

fn presse_papiers_lu() -> Option<String> {
    clipboard::get_text().unwrap()
}

// ------------------------------------------------------------------ essais

#[test]
#[ignore = "bac : essais/application.sh"]
fn frappe_exacte_en_azerty() {
    let _l = bureau_pret();
    let avant = disposition();
    let mut z = Zone::ouvrir("Editeur", "Frappe");
    for t in ["déjà l'été ✓ €", "Où ça ? « Ici » — à Nosy Be, être, œuvre 😀 @ # { }", "une ligne\nune autre\tet voilà"] {
        z.vider();
        assert_eq!(inject_text(t, &reglages()), InjectOutcome::Typed { utf16_units: t.encode_utf16().count() });
        z.attend(t);
    }
    assert_eq!(disposition(), avant, "disposition du clavier changée");
    let w = foreground::foreground_window().unwrap();
    assert_eq!((w.pid, w.process_name.as_str()), (z.0.enfant.id(), "python3"));
    assert_eq!(foreground::target_details(&w).class, "Editeur");
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn dictee_jonction_et_effacement() {
    let _l = bureau_pret();
    let mut z = Zone::ouvrir("Editeur", "Effacement");
    let mut d = Dictee::nouvelle(reglages(), CommandSettings::default());
    d.tapee("Déjà l'été ✓ à Nosy Be.");
    d.tapee("Voici la suite de la phrase.");
    z.attend("Déjà l'été ✓ à Nosy Be. Voici la suite de la phrase.");
    assert_eq!(d.dire("Fafao."), Err(String::new()), "aucune bulle : effacé");
    z.attend("Déjà l'été ✓ à Nosy Be. Voici");
    // L'utilisateur tape : la suite ne lui efface rien.
    xdotool(&["key", "a"]);
    pause(100);
    let bulle = d.dire("Fafao daholo.").unwrap_err();
    assert!(bulle.contains("rien effacé"), "{bulle}");
    z.attend("Déjà l'été ✓ à Nosy Be. Voicia");
    // Une autre fenêtre ne perd rien non plus.
    z.vider();
    d.tapee("Pour la première fenêtre.");
    let mut autre = Zone::ouvrir("Editeur", "Autre");
    autre.dire("mettre", "à garder");
    assert!(d.dire("Fafao.").unwrap_err().contains("rien effacé"));
    autre.attend("à garder");
    z.attend("Pour la première fenêtre.");
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn frappe_en_direct() {
    let _l = bureau_pret();
    let mut z = Zone::ouvrir("Editeur", "En direct");
    let mut d = Dictee::nouvelle(reglages(), CommandSettings::default());
    let t = Dictee::transcription("Bonjour à tout le monde, ça va bien ?");
    let prise = t.speech_end_at - Duration::from_millis(100);
    for texte in ["bonjour à tous les gens", "bonjour à tout le monde sa va"] {
        taper_en_direct(&d.ctx, &mut d.last, 1, prise, texte, &|| true);
    }
    pause(100);
    assert!(z.texte().starts_with("bonjour à tout le monde"), "{}", z.texte());
    deliver(&t, &d.ctx, &mut d.last);
    z.attend("Bonjour à tout le monde, ça va bien ?");
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn terminal_et_fenetre_inconnue() {
    let _l = bureau_pret();
    let repli = CommandSettings { clean_fallback_ctrl_backspace: true, ..Default::default() };
    let permis = InjectionSettings { allow_terminals: true, ..reglages() };
    // Sans classe ni nom de processus : traitée comme un terminal.
    for (classe, titre, efface) in [("XTerm", "Faux terminal", true), ("", "Inconnue", false)] {
        let mut z = Zone::ouvrir(classe, titre);
        let mut d = Dictee::nouvelle(reglages(), CommandSettings::default());
        let n = d.refus("rm -rf /\n");
        assert!(matches!(n.reason, NotTypedReason::Terminal(_)) && n.in_clipboard, "{titre} : {n:?}");
        assert!(d.dire("Alefa").unwrap_err().contains("terminal"));
        z.attend("");
        // Autorisé : jamais de fin de ligne ni de tabulation, même par la frappe directe.
        let mut d = Dictee::nouvelle(permis.clone(), repli.clone());
        d.tapee("ls\nun\r\ndeux\ttrois");
        z.attend("ls un deux trois");
        let w = foreground::foreground_window().unwrap();
        let r = d.dire("Fafao.");
        if efface {
            assert_eq!(r, Err(String::new()));
            z.attend("");
        } else {
            assert!(r.unwrap_err().contains("fenêtre inconnue"));
            for ctrl in [false, true] {
                let e = send_backspaces(2, ctrl, w.hwnd, &permis).unwrap_err();
                assert!(e.0 == 0 && e.1.describe().contains("fenêtre inconnue"), "{e:?}");
            }
            z.attend("ls un deux trois");
        }
        z.vider();
        taper_provisoire("un\nfin\t", &permis, w.hwnd).unwrap();
        z.attend("un fin ");
    }
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn fenetres_refusees() {
    let _l = bureau_pret();
    let s = reglages();
    let mut z = Zone::ouvrir("org.remmina.Remmina", "Autre machine");
    let mut d = Dictee::nouvelle(s.clone(), CommandSettings::default());
    let n = d.refus("perdu");
    assert!(n.reason.describe().contains("bureau à distance"), "{n:?}");
    z.attend("");
    drop(z);
    let mut z = Zone::ouvrir("Editeur", "Menu");
    z.dire("menu", "");
    jusqua("menu ouvert", || sooavoice_linux::menu_ouvert() == Some(true));
    assert_eq!(d.refus("un").reason, NotTypedReason::MenuOpen);
    z.dire("fermer-menu", "");
    jusqua("menu fermé", || sooavoice_linux::menu_ouvert() == Some(false));
    // Le fond de l'écran.
    let id = foreground::foreground_window().unwrap().hwnd.to_string();
    lancer("xprop", &["-id", &id, "-f", "_NET_WM_WINDOW_TYPE", "32a", "-set", "_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_DESKTOP"]);
    assert_eq!(d.refus("un").reason, NotTypedReason::Shell);
    z.attend("");
    drop(z);
    jusqua("aucune fenêtre", || foreground::foreground_window().is_none());
    let n = d.refus("sans fenêtre");
    assert_eq!((n.reason, n.in_clipboard), (NotTypedReason::NoWindow, true));
    assert_eq!(presse_papiers_lu().as_deref(), Some("sans fenêtre"));
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn collage_lu_puis_presse_papiers_rendu() {
    let _l = bureau_pret();
    let mut z = Zone::ouvrir("Editeur", "Collage");
    let mut d = Dictee::nouvelle(InjectionSettings { mode: InjectMode::Clipboard, ..reglages() }, CommandSettings::default());
    z.dire("copier", "ancien é✓");
    assert_eq!(d.dire("Phrase « collée » ✓"), Ok(InjectOutcome::Pasted));
    z.attend("Phrase « collée » ✓");
    assert_eq!(presse_papiers_lu().as_deref(), Some("ancien é✓"));
    // « Apetaho » colle le contenu du moment.
    z.vider();
    assert_eq!(d.dire("Apetaho"), Err(String::new()));
    z.attend("ancien é✓");
    assert_eq!(d.dire("Alefa"), Err(String::new()));
    z.attend("ancien é✓\n");
    // Rien ne lit : pas de faux succès, et le texte reste.
    z.dire("focus", "bouton");
    let n = d.refus("personne");
    assert_eq!((n.reason, n.in_clipboard), (NotTypedReason::PasteUnconfirmed, true));
    assert_eq!(presse_papiers_lu().as_deref(), Some("personne"));
    // Ancien contenu illisible (l'application qui l'a copié est figée) : tapé, et pas perdu.
    z.vider();
    z.dire("copier", "à ne pas perdre");
    z.dire("dormir", "2.5");
    pause(100);
    assert!(matches!(d.dire("Tapée faute de mieux"), Ok(InjectOutcome::Typed { .. })));
    z.attend("Tapée faute de mieux");
    assert_eq!(presse_papiers_lu().as_deref(), Some("à ne pas perdre"));
    // Plus de touche libre pour « ê » : collé, même en mode frappe.
    let mut args = Vec::new();
    for ligne in lancer("xmodmap", &["-pke"]).lines().filter(|l| l.trim_end().ends_with('=')) {
        args.extend(["-e".to_owned(), format!("{} F20", ligne.trim_end())]);
    }
    lancer("xmodmap", &args.iter().map(String::as_str).collect::<Vec<_>>());
    z.vider();
    assert_eq!(inject_text("être ✓", &reglages()), InjectOutcome::Pasted);
    z.attend("être ✓");
    // Sauvegarde et restauration, avec leur numéro.
    let b = clipboard::backup().unwrap();
    let n = clipboard::set_text_private("de passage").unwrap();
    assert!(clipboard::restore(b, Some(n)).unwrap());
    assert_eq!(presse_papiers_lu().as_deref(), Some("à ne pas perdre"));
    let b = clipboard::backup().unwrap();
    let n = clipboard::set_text_private("un").unwrap();
    clipboard::set_text_private("deux").unwrap();
    assert!(!clipboard::restore(b, Some(n)).unwrap());
    assert_eq!(presse_papiers_lu().as_deref(), Some("deux"));
    let b = clipboard::backup().unwrap();
    clipboard::set_text_private("trois").unwrap();
    assert!(clipboard::restore(b, None).unwrap());
    assert_eq!(presse_papiers_lu().as_deref(), Some("deux"));
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn arrets_sans_rien_perdre() {
    let _l = bureau_pret();
    let avant = disposition();
    let mut z = Zone::ouvrir("Editeur", "Arrêts");
    let mut d = Dictee::nouvelle(reglages(), CommandSettings::default());
    xdotool(&["keydown", "ctrl"]);
    let n = d.refus("Ctrl tenu");
    xdotool(&["keyup", "ctrl"]);
    assert_eq!((n.reason, n.typed_chars, n.in_clipboard), (NotTypedReason::ModifiersHeld, 0, true));
    z.attend("");
    // Ctrl pris, puis fenêtre changée, au milieu d'une phrase.
    let long = "une phrase assez longue ✓ pour être interrompue en chemin, sans rien perdre. ".repeat(6);
    let long = long.trim_end();
    for changer in [false, true] {
        z.vider();
        let fil = std::thread::spawn(move || {
            pause(900);
            if changer {
                return Some(Zone::ouvrir("Editeur", "Devant"));
            }
            xdotool(&["keydown", "ctrl"]);
            None
        });
        let r = inject_text(long, &reglages());
        let autre = fil.join().unwrap();
        xdotool(&["keyup", "ctrl"]);
        let InjectOutcome::NotTyped(n) = r else { panic!("{r:?}") };
        eprintln!("arrêt après {} caractères sur {} : {}", n.typed_chars, n.total_chars, n.reason.describe());
        assert!(n.typed_chars > 5 && n.typed_chars < n.total_chars && n.in_clipboard);
        if let Some(mut a) = autre {
            assert!(n.reason.describe().contains("fenêtre active a changé"));
            a.attend("");
        } else {
            assert_eq!(n.reason, NotTypedReason::ModifiersHeld);
        }
        let tape: String = long.chars().take(n.typed_chars).collect();
        z.attend(&tape);
        assert_eq!(tape + &presse_papiers_lu().unwrap(), long, "le reste est au presse-papiers");
        assert_eq!(disposition(), avant, "disposition changée après une erreur");
    }
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn selection_et_champ() {
    let _l = bureau_pret();
    let mut z = Zone::ouvrir("Editeur", "Champ");
    let selection = || selection::capture_selection(Duration::from_millis(400)).unwrap();
    assert_eq!(selection(), None);
    z.dire("mettre", "Bonjour Sooatek , à bientôt");
    z.dire("surligner", "7 16");
    jusqua("mot surligné", || selection().as_deref() == Some("Sooatek"));
    z.dire("curseur", "15");
    jusqua("champ ordinaire", || crate::sys::champ::mot_de_passe(0) == Some(false));
    let Some(crate::reecriture::Champ::AvantCurseur { texte, selection }) = crate::sys::champ::lire(7) else { panic!("champ illisible") };
    assert_eq!((texte.as_str(), selection), ("Sooatek", false));
    z.dire("focus", "mdp");
    jusqua("mot de passe", || crate::sys::champ::mot_de_passe(0) == Some(true));
    assert!(crate::sys::champ::lire(7).is_none());
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn titre_de_la_reunion() {
    let _l = bureau_pret();
    let titre = crate::meeting::title::detect_meeting_title;
    assert_eq!(titre(), crate::meeting::title::DEFAULT_TITLE);
    let _meet = Zone::ouvrir("firefox", "Meet – Réunion d’équipe — Mozilla Firefox");
    assert_eq!(titre(), "Réunion d’équipe");
    // Derrière une autre fenêtre, puis derrière une autre réunion.
    let _devant = Zone::ouvrir("Editeur", "Notes");
    assert_eq!(titre(), "Réunion d’équipe");
    let _zoom = Zone::ouvrir("zoom", "Zoom Meeting");
    assert_eq!(titre(), "Réunion Zoom");
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn raccourci_global() {
    let _l = bureau_pret();
    let mut z = Zone::ouvrir("Editeur", "Raccourci");
    let (tx, rx) = unbounded();
    let mut h = hotkeys::Hotkeys::new(EventSink::detached(tx)).unwrap();
    h.apply_single(HotkeyAction::ToggleListening, "Ctrl+Alt+Espace").unwrap();
    pause(200);
    xdotool(&["key", "ctrl+alt+space"]);
    assert!(matches!(rx.recv_timeout(Duration::from_secs(3)), Ok(AppEvent::Hotkey(HotkeyAction::ToggleListening))));
    z.attend("");
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn capacites_reelles() {
    let _l = bureau_pret();
    let attendues = |icone| Capacites {
        fenetre_lisible: true,
        saisies_suivies: true,
        raccourcis_globaux: true,
        champ_lisible: true,
        icone_notification: icone,
    };
    jusqua("tout sauf l'icône", || capacites() == attendues(false));
    // Un bureau qui montre les icônes ; relu dix secondes plus tard au plus.
    let _zone = Script::lancer("nom_dbus.py", &["org.kde.StatusNotifierWatcher"]);
    let fin = Instant::now() + Duration::from_secs(15);
    while capacites() != attendues(true) {
        assert!(Instant::now() < fin, "{:?}", capacites());
        pause(200);
    }
}

/// Tourne la boucle GTK de ce fil jusqu'à ce que `f` soit vrai.
#[track_caller]
fn boucle(quoi: &str, f: impl Fn() -> bool) {
    let c = gtk::glib::MainContext::default();
    jusqua(quoi, || {
        while c.iteration(false) {}
        f()
    });
}

#[test]
#[ignore = "bac : essais/application.sh"]
fn verrouillage_et_fin_de_session() {
    let mut garde = bureau_pret();
    let l = garde.as_mut().unwrap();
    let mut z = Zone::ouvrir("Editeur", "Session");
    // Annonces des essais précédents, déjà en file.
    boucle("file vidée", || true);
    let vus = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let v = vus.clone();
    let fil = std::thread::current().id();
    let s = session::SessionWindow::create(Box::new(move |verrouille| {
        assert_eq!(std::thread::current().id(), fil, "rappel hors du fil principal");
        v.borrow_mut().push(verrouille);
    }))
    .unwrap();
    let mut d = Dictee::nouvelle(reglages(), CommandSettings::default());
    l.ecrire("verrou 1");
    boucle("verrouillé", || *vus.borrow() == [true]);
    assert_eq!(d.refus("secret").reason, NotTypedReason::SecureDesktop);
    z.attend("");
    l.ecrire("verrou 0");
    boucle("rouvert", || *vus.borrow() == [true, false]);
    d.tapee("Rouvert");
    z.attend("Rouvert");
    // L'arrêt du poste attend la fin du rappel, qui enregistre la réunion.
    let fini = Arc::new(Mutex::new(None));
    let f = fini.clone();
    // Occupée deux fois d'abord : l'arrêt attend encore.
    let essais = std::cell::Cell::new(0);
    s.on_end_session(Box::new(move || {
        essais.set(essais.get() + 1);
        if essais.get() < 3 {
            return false;
        }
        pause(700);
        *f.lock().unwrap() = Some(Instant::now());
        true
    }));
    l.ecrire("arret");
    boucle("rappel de fin", || fini.lock().unwrap().is_some());
    assert_eq!(l.lire(), "levé");
    assert!(fini.lock().unwrap().unwrap().elapsed() < Duration::from_secs(2));
}

// ------------------------------------------------------------------ sessions où rien n'est possible

/// Tout est refusé avec cette raison, rien n'est tapé, et la bulle dit où retrouver le texte.
fn tout_refuser(raison: &str) -> Dictee {
    userinput::start();
    let mut d = Dictee::nouvelle(InjectionSettings { allow_terminals: true, ..reglages() }, CommandSettings { clean_fallback_ctrl_backspace: true, ..Default::default() });
    let n = d.refus("phrase à ne pas perdre");
    eprintln!("{}", n.message());
    assert!(n.message().contains(raison) && n.typed_chars == 0, "{}", n.message());
    if !n.in_clipboard {
        assert!(n.message().contains("retrouvez-le dans l'historique"));
    }
    for commande in ["Apetaho", "Alefa"] {
        let b = d.dire(commande).unwrap_err();
        assert!(b.contains(raison), "{commande} : {b}");
    }
    for commande in ["Fafao", "Fafao daholo"] {
        let b = d.dire(commande).unwrap_err();
        assert!(b.contains("rien effacé"), "{commande} : {b}");
    }
    let e = send_backspaces(3, true, 1, &reglages()).unwrap_err();
    // Sous Wayland, effacer est refusé avant toute autre raison.
    let raison = if foreground::sous_wayland() { "impossible de savoir où est le curseur" } else { raison };
    assert!(e.0 == 0 && e.1.describe().contains(raison), "{e:?}");
    assert_eq!(taper_provisoire("x", &reglages(), 1).unwrap_err().0, 0);
    d
}

/// Lancé sans DISPLAY. Pour Wayland, voir `essais_wayland.rs`.
#[test]
#[ignore = "bac : essais/application.sh"]
fn sans_x11() {
    let raison = std::env::var("RAISON").expect("RAISON");
    let d = tout_refuser(&raison);
    let c = capacites();
    assert!(!c.fenetre_lisible && !c.saisies_suivies && !c.raccourcis_globaux && !c.champ_lisible, "{c:?}");
    assert!(super::super::effacement_permis(c).is_err());
    assert!(selection::capture_selection(Duration::ZERO).unwrap_err().to_string().contains(&raison));
    assert!(clipboard::set_text_private("x").is_err() && clipboard::backup().is_err());
    let e = hotkeys::Hotkeys::new(EventSink::detached(unbounded().0)).err().expect("aucun raccourci possible ici");
    assert!(e.to_string().contains(&raison), "{e}");
    assert_eq!(crate::meeting::title::detect_meeting_title(), crate::meeting::title::DEFAULT_TITLE);
    taper_en_direct(&d.ctx, &mut None, 1, Instant::now(), "un deux trois quatre cinq", &|| true);
}

/// Lancé sans bus du système : l'écran est peut-être verrouillé.
#[test]
#[ignore = "bac : essais/application.sh"]
fn sans_logind() {
    let mut z = Zone::ouvrir("Editeur", "Sans logind");
    let _s = session::SessionWindow::create(Box::new(|_| panic!("rien à annoncer"))).unwrap();
    pause(500);
    assert_eq!(session::ecran(), session::Ecran::Inconnu);
    assert!(!foreground::input_desktop_is_default());
    tout_refuser("logind");
    assert_eq!(presse_papiers_lu().as_deref(), Some("phrase à ne pas perdre"));
    z.attend("");
}
