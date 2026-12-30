//! Navigateur embarqué de Linux (WebKitGTK) et de macOS (WKWebView), dans sa fenêtre : page servie en
//! mémoire, verrous, pannes, place. Le contenu et ses messages sont à la charge de chaque page ([`Page`]).
//!
//! Les rappels arrivent pendant que l'App est peut-être empruntée : ils ne font qu'envoyer un `AppEvent`,
//! ou remettre leur travail à la boucle (`msgloop::plus_tard`).
//!
//! Places en points, depuis le coin haut gauche de l'écran principal : cadre compris pour la position,
//! contenu seul pour la taille.

use super::Genre;
use super::cadre::{Place, fond, placer};
use super::fichiers::{fichier, page_en_plus};
use crate::ui::{icons, msgloop, theme};
use crate::win::commun::CURSEUR_DE_PAGE;
use crate::win::foreground::CHAMP_DE_PAGE;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::WindowEvent;
use tao::window::{Window, WindowBuilder};
use tracing::warn;
use wry::http::{Request, Response};
use wry::{NewWindowResponse, PermissionResponse, WebView, WebViewBuilder};

const PROTOCOLE: &str = "sooavoice";
/// Adresse de la page. Ce protocole n'existe que dans ce navigateur : tout est servi en mémoire.
const ORIGINE: &str = "sooavoice://localhost/";

/// La page ne charge que ses propres fichiers et ne parle à personne. Mêmes règles que sous Windows.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self'; \
                   base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Donne à la page l'échange de messages qu'elle a sous Windows (`window.chrome.webview`), et retire le
/// menu du clic droit.
const PONT: &str = "(() => {
  const ecoutes = [];
  const { parse, stringify } = JSON;
  const ipc = window.ipc;
  const webview = Object.freeze({
    postMessage: (m) => ipc.postMessage(stringify(m)),
    addEventListener: (type, f) => { if (type === 'message') ecoutes.push(f); },
  });
  Object.defineProperty(window, 'chrome', { value: Object.freeze({ webview }) });
  Object.defineProperty(window, '__sooavoice', { value: (json) => { const data = parse(json); for (const f of ecoutes) f({ data }); } });
  document.addEventListener('contextmenu', (e) => e.preventDefault());
})();";

/// Contenu d'une fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Contenu {
    /// La même page que sous Windows.
    Commune(Genre),
    /// « Qui parlait ? ».
    Noms,
    /// Réunion en direct.
    Reunion,
}

impl Contenu {
    fn fichier(self, nom: &str, sombre: bool) -> Option<(Vec<u8>, &'static str)> {
        match self {
            Contenu::Commune(g) => fichier(nom, g, sombre),
            Contenu::Noms => page_en_plus(nom, "noms", "Fin de réunion", sombre),
            Contenu::Reunion => page_en_plus(nom, "reunion", "Réunion", sombre),
        }
    }
}

pub(in crate::ui) struct Options {
    pub contenu: Contenu,
    pub titre: &'static str,
    pub place: Place,
    pub minimum: (i32, i32),
    /// Prend le clavier à l'ouverture.
    pub devant: bool,
    /// Faux : ne prend jamais le clavier, même sur un clic (fenêtre de la réunion).
    pub clavier: bool,
    pub au_dessus: bool,
}

/// Ce que reçoit la page affichée. Appelé sur le fil de l'interface, App peut-être empruntée.
pub(in crate::ui) trait Page {
    fn message(&self, json: &str);
    fn fenetre(&self, e: &WindowEvent);
    /// Le navigateur s'est arrêté deux fois : la fenêtre ne montre plus rien.
    fn panne(&self, pourquoi: &str);
    /// Le système est passé au thème clair ou sombre.
    fn theme(&self) {}
}

/// Fenêtre et navigateur. Les abandonner les ferme.
pub(in crate::ui) struct Hote {
    page: Weak<dyn Page>,
    // Avant la fenêtre, qui l'emporterait.
    vue: WebView,
    fenetre: Window,
    contenu: Contenu,
    sombre: Arc<AtomicBool>,
    /// La page a dit « prêt ».
    prete: Cell<bool>,
    /// Une page plantée est rechargée une fois.
    rechargee: Cell<bool>,
    /// Place hors agrandissement et réduction.
    normale: Cell<Place>,
    /// Fenêtre active avant que celle-ci ne prenne le clavier, à qui il sera rendu.
    #[cfg(target_os = "linux")]
    avant: RefCell<Option<gtk::gdk::Window>>,
}

thread_local! {
    /// Fenêtres ouvertes, pour le thème.
    static OUVERTES: RefCell<Vec<Weak<Hote>>> = const { RefCell::new(Vec::new()) };
    static SOMBRE: Cell<Option<bool>> = const { Cell::new(None) };
    /// macOS a dit si l'application est ouverte avec la session : une fenêtre peut se montrer.
    #[cfg(target_os = "macos")]
    static DEMARRE: Cell<bool> = const { Cell::new(false) };
}

impl Hote {
    pub fn ouvrir(o: &Options, page: Weak<dyn Page>) -> Result<Rc<Self>> {
        preparer();
        let dark = theme::sombre();
        SOMBRE.with(|s| s.set(s.get().or(Some(dark))));
        let (x, y, l, h) = o.place;
        let f = fond(dark);
        let couleur = (f.0, f.1, f.2, 255);
        let icone = tao::window::Icon::from_rgba(icons::app_rgba(64), 64, 64).ok();
        let b = WindowBuilder::new()
            .with_title(o.titre)
            .with_position(LogicalPosition::new(x, y))
            .with_inner_size(LogicalSize::new(l, h))
            .with_min_inner_size(LogicalSize::new(o.minimum.0, o.minimum.1))
            .with_visible(false)
            .with_focused(o.devant && o.clavier)
            .with_focusable(o.clavier)
            .with_always_on_top(o.au_dessus)
            .with_background_color(couleur)
            .with_window_icon(icone);
        let fenetre = msgloop::avec_cible(|c| b.build(c))?.context("fenêtre")?;
        // Le numéro de la fenêtre doit exister avant le premier message de la page.
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::{GtkWindowExt, WidgetExt};
            use tao::platform::unix::WindowExtUnix;
            fenetre.gtk_window().set_focus_on_map(o.devant && o.clavier);
            fenetre.gtk_window().realize();
        }
        let sombre = Arc::new(AtomicBool::new(dark));
        let (s, contenu, p) = (sombre.clone(), o.contenu, page.clone());
        let v = WebViewBuilder::new()
            .with_custom_protocol(PROTOCOLE.into(), move |_, r| servir(contenu, r.uri().to_string().as_str(), s.load(Ordering::Relaxed)))
            .with_initialization_script_for_main_only(PONT, true)
            .with_url(ORIGINE)
            .with_background_color(couleur)
            .with_devtools(false)
            .with_incognito(true)
            .with_accept_first_mouse(true)
            .with_focused(o.devant && o.clavier)
            .with_general_autofill_enabled(false)
            .with_navigation_handler(|u| {
                let ici = u == ORIGINE;
                if !ici {
                    warn!("page : navigation refusée");
                }
                ici
            })
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_ipc_handler(move |r: Request<String>| {
                if r.uri().to_string() == ORIGINE
                    && let Some(p) = p.upgrade()
                {
                    p.message(r.body());
                }
            });
        #[cfg(target_os = "macos")]
        let relance: Rc<RefCell<Weak<Hote>>> = Rc::default();
        #[cfg(target_os = "macos")]
        let v = {
            let (h, p) = (relance.clone(), page.clone());
            wry::WebViewBuilderExtDarwin::with_on_web_content_process_terminate_handler(v, move || arretee(&h.borrow(), &p))
        };
        #[cfg(target_os = "linux")]
        let vue = {
            use tao::platform::unix::WindowExtUnix;
            use wry::WebViewBuilderExtUnix;
            v.build_gtk(fenetre.default_vbox().context("contenu de la fenêtre")?)
        };
        #[cfg(target_os = "macos")]
        let vue = v.build(&fenetre);
        let vue = vue.context("navigateur")?;
        let hote = Rc::new(Self {
            page: page.clone(),
            vue,
            fenetre,
            contenu,
            sombre,
            prete: Cell::new(false),
            rechargee: Cell::new(false),
            normale: Cell::new(o.place),
            #[cfg(target_os = "linux")]
            avant: RefCell::default(),
        });
        #[cfg(target_os = "linux")]
        {
            use gtk::glib::object::ObjectExt;
            use wry::WebViewExtUnix;
            let (h, p) = (Rc::downgrade(&hote), page.clone());
            hote.vue.webview().connect_local("web-process-terminated", false, move |_| {
                arretee(&h, &p);
                None
            });
        }
        #[cfg(target_os = "macos")]
        {
            *relance.borrow_mut() = Rc::downgrade(&hote);
        }
        let h = Rc::downgrade(&hote);
        msgloop::ecouter(
            hote.fenetre.id(),
            Rc::new(move |e| {
                if let (Some(h), Some(p)) = (h.upgrade(), page.upgrade()) {
                    h.evenement(e);
                    p.fenetre(e);
                }
            }),
        );
        OUVERTES.with(|o| {
            let mut o = o.borrow_mut();
            o.retain(|h| h.strong_count() > 0);
            o.push(Rc::downgrade(&hote));
        });
        Ok(hote)
    }

    fn evenement(&self, e: &WindowEvent) {
        match e {
            WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
                if !self.fenetre.is_maximized() && !self.fenetre.is_minimized() && self.fenetre.is_visible() {
                    self.normale.set(self.lire_la_place());
                }
            }
            // Le clavier rendu à la fenêtre va à la page.
            WindowEvent::Focused(true) => {
                let _ = self.vue.focus();
                msgloop::plus_tard(suivre_le_theme);
            }
            _ => {}
        }
    }

    fn lire_la_place(&self) -> Place {
        let e = self.fenetre.scale_factor();
        let t = self.fenetre.inner_size().to_logical::<f64>(e);
        let p = self.fenetre.outer_position().map(|p| p.to_logical::<f64>(e)).unwrap_or_else(|_| LogicalPosition::new(0.0, 0.0));
        (p.x.round() as i32, p.y.round() as i32, t.width.round() as i32, t.height.round() as i32)
    }

    /// Place à retenir, hors agrandissement et réduction.
    pub fn place(&self) -> Place {
        self.normale.get()
    }

    /// Montre la fenêtre, réduite ou cachée. Elle ne prend le clavier que si `clavier`.
    pub fn montrer(&self, clavier: bool) {
        #[cfg(target_os = "macos")]
        if !DEMARRE.get() {
            return;
        }
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::{GtkWindowExt, WidgetExt};
            use tao::platform::unix::WindowExtUnix;
            let f = self.fenetre.gtk_window();
            f.show_all();
            f.deiconify();
            if clavier {
                f.present();
            } else if let Some(w) = f.window() {
                w.raise();
            }
        }
        #[cfg(target_os = "macos")]
        {
            self.fenetre.set_minimized(false);
            self.fenetre.set_visible(true);
            if clavier {
                self.fenetre.set_focus();
            }
        }
    }

    /// Réduite, elle reste dans la barre des tâches ou le Dock.
    pub fn reduire(&self) {
        self.fenetre.set_minimized(true);
    }

    pub fn au_dessus(&self, oui: bool) {
        self.fenetre.set_always_on_top(oui);
    }

    /// Accepte ou refuse le clavier. Accepté, il est pris tout de suite ; refusé, il est rendu à la fenêtre
    /// d'avant, sauf si l'utilisateur est déjà passé à une autre.
    pub fn clavier(&self, oui: bool) {
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::{GtkWindowExt, WidgetExt};
            use tao::platform::unix::WindowExtUnix;
            let f = self.fenetre.gtk_window();
            if oui {
                let active = GtkWindowExt::screen(f).and_then(|e| fenetre_active(&e)).filter(|a| Some(a) != f.window().as_ref());
                if active.is_some() {
                    *self.avant.borrow_mut() = active;
                }
            } else {
                let avant = self.avant.borrow_mut().take();
                if f.is_active()
                    && let Some(a) = avant
                {
                    // Un refus à l'avenir ne retire pas un clavier déjà pris.
                    a.focus(gtk::current_event_time());
                }
            }
        }
        #[cfg(target_os = "macos")]
        if !oui
            && self.fenetre.is_focused()
            && let Some(mtm) = sooavoice_mac::MainThreadMarker::new()
        {
            sooavoice_mac::fenetre::rendre_la_main(mtm);
        }
        self.fenetre.set_focusable(oui);
        if oui {
            self.montrer(true);
            let _ = self.vue.focus();
        }
    }

    /// Fenêtre au sens de `win::foreground` : numéro X11, ou `NSWindow.windowNumber`.
    pub fn id(&self) -> isize {
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::ApplicationWindowExt;
            use tao::platform::unix::WindowExtUnix;
            use tao::rwh_06::{HasWindowHandle, RawWindowHandle};
            match self.fenetre.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Xlib(h)) => h.window as isize,
                // Wayland : aucun numéro commun avec les autres applications.
                _ => ApplicationWindowExt::id(self.fenetre.gtk_window()) as isize,
            }
        }
        #[cfg(target_os = "macos")]
        {
            use wry::WebViewExtMacOS;
            self.vue.ns_window().windowNumber()
        }
    }

    pub fn prete(&self) -> bool {
        self.prete.get()
    }

    pub fn marquer_prete(&self) {
        self.prete.set(true);
    }

    /// Envoie un message (JSON) à la page, si elle est prête.
    pub fn poster(&self, json: &str) {
        if !self.prete.get() {
            return;
        }
        let texte = Value::String(json.to_string());
        if let Err(e) = self.vue.evaluate_script(&format!("window.__sooavoice({texte})")) {
            warn!("page : envoi : {e}");
        }
    }

    /// Le curseur vient d'aller dans un champ de cette page, ou d'y bouger ; ou n'y est plus.
    pub fn champ(&self, actif: bool) {
        let moi = self.id();
        if actif {
            CURSEUR_DE_PAGE.fetch_add(1, Ordering::Relaxed);
            CHAMP_DE_PAGE.store(moi, Ordering::Relaxed);
        } else {
            let _ = CHAMP_DE_PAGE.compare_exchange(moi, 0, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    /// Couleur de la fenêtre et de sa barre de titre ; la page suit son état.
    pub fn theme(&self, sombre: bool) {
        self.sombre.store(sombre, Ordering::Relaxed);
        let f = fond(sombre);
        let c = (f.0, f.1, f.2, 255);
        let _ = self.vue.set_background_color(c);
        self.fenetre.set_background_color(Some(c));
        self.fenetre.set_theme(Some(if sombre { tao::window::Theme::Dark } else { tao::window::Theme::Light }));
    }

    #[cfg(test)]
    pub fn vue(&self) -> &WebView {
        &self.vue
    }
}

impl Drop for Hote {
    fn drop(&mut self) {
        msgloop::oublier(self.fenetre.id());
        self.champ(false);
    }
}

fn servir(contenu: Contenu, uri: &str, sombre: bool) -> Response<Cow<'static, [u8]>> {
    let f = uri.strip_prefix(ORIGINE).and_then(|n| contenu.fichier(n, sombre));
    let (code, corps, genre) = f.map_or((404, Vec::new(), "text/plain"), |(c, g)| (200, c, g));
    let mut r = Response::new(Cow::Owned(corps));
    *r.status_mut() = wry::http::StatusCode::from_u16(code).unwrap_or_default();
    let tetes = [
        ("content-type", genre),
        ("content-security-policy", CSP),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
    ];
    for (k, v) in tetes {
        r.headers_mut().insert(k, wry::http::HeaderValue::from_static(v));
    }
    r
}

/// Processus de la page arrêté : rechargée une fois, comme sous Windows.
fn arretee(h: &Weak<Hote>, p: &Weak<dyn Page>) {
    let (Some(h), Some(p)) = (h.upgrade(), p.upgrade()) else { return };
    warn!(page = ?h.contenu, "processus du navigateur arrêté");
    h.prete.set(false);
    h.champ(false);
    if h.rechargee.replace(true) || h.vue.load_url(ORIGINE).is_err() {
        p.panne("le navigateur s'est arrêté");
    }
}

/// Réglages de WebKit, avant le premier navigateur du processus.
fn preparer() {
    #[cfg(target_os = "linux")]
    {
        const SANS_DMABUF: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
        // Avec le pilote de NVIDIA, le partage d'images de WebKitGTK peut laisser une fenêtre blanche.
        if std::path::Path::new("/proc/driver/nvidia/version").exists() && std::env::var_os(SANS_DMABUF).is_none() {
            // SAFETY : fil de l'interface, une seule fois ; les autres fils lisent l'environnement par Rust.
            unsafe { std::env::set_var(SANS_DMABUF, "1") };
        }
    }
}

/// Version du moteur de pages du système, ou None s'il manque.
pub fn version_installee() -> Option<String> {
    wry::webview_version().ok().filter(|v| !v.trim().is_empty())
}

/// Zones de travail des écrans, la principale d'abord.
fn zones() -> Vec<Place> {
    #[cfg(target_os = "linux")]
    {
        use gtk::gdk::prelude::MonitorExt;
        let Some(d) = gtk::gdk::Display::default() else { return Vec::new() };
        let mut v: Vec<(bool, Place)> = (0..d.n_monitors())
            .filter_map(|i| d.monitor(i))
            .map(|m| {
                let z = m.workarea();
                (!m.is_primary(), (z.x(), z.y(), z.width(), z.height()))
            })
            .collect();
        v.sort_by_key(|(secondaire, _)| *secondaire);
        v.into_iter().map(|(_, z)| z).collect()
    }
    #[cfg(target_os = "macos")]
    {
        let Some(mtm) = sooavoice_mac::MainThreadMarker::new() else { return Vec::new() };
        let e = sooavoice_mac::panneau::ecrans(mtm);
        std::iter::once(&e.travail).chain(e.ecrans.iter()).map(|c| (c.x as i32, c.y as i32, c.l as i32, c.h as i32)).collect()
    }
}

/// Place retenue si elle est encore à l'écran, sinon au centre.
pub(in crate::ui) fn place_centree(retenue: Option<Place>, taille: (i32, i32), minimum: (i32, i32)) -> Place {
    placer(retenue, &zones(), taille, minimum)
}

/// Place retenue si elle est encore à l'écran, sinon le long du bord droit de l'écran principal.
pub(in crate::ui) fn place_a_droite(retenue: Option<Place>, largeur: i32, minimum: (i32, i32)) -> Place {
    /// Barre de titre, que le bureau ajoute à la hauteur donnée.
    const TITRE: i32 = 40;
    let z = zones();
    let (x, y, l, h) = z.first().copied().unwrap_or((0, 0, 1280, 720));
    let bord = (x + (l - largeur).max(0), y, largeur.min(l), (h - TITRE).max(minimum.1));
    placer(Some(retenue.filter(|r| visible(*r, &z)).unwrap_or(bord)), &z, (bord.2, bord.3), minimum)
}

fn visible(r: Place, zones: &[Place]) -> bool {
    let (px, py) = (r.0 as i64 + r.2 as i64 / 2, r.1 as i64 + 16);
    zones.iter().any(|z| px >= z.0 as i64 && px < z.0 as i64 + z.2 as i64 && py >= z.1 as i64 && py < z.1 as i64 + z.3 as i64)
}

/// Le système ou le réglage a changé de thème : toutes les fenêtres ouvertes suivent.
pub(in crate::ui) fn suivre_le_theme() {
    let s = theme::sombre();
    if SOMBRE.replace(Some(s)) == Some(s) {
        return;
    }
    for h in OUVERTES.with(|o| o.borrow().iter().filter_map(Weak::upgrade).collect::<Vec<_>>()) {
        h.theme(s);
        // Les pages propres à ces systèmes n'ont que ce message pour le savoir.
        match h.contenu {
            Contenu::Commune(_) => {
                if let Some(p) = h.page.upgrade() {
                    p.theme();
                }
            }
            _ => h.poster(&serde_json::json!({ "type": "theme", "sombre": s }).to_string()),
        }
    }
}

/// macOS a ouvert l'application avec la session : elle reste dans la barre des menus. L'événement qui le
/// dit n'est lisible que maintenant, la grande fenêtre déjà créée.
#[cfg(target_os = "macos")]
pub(in crate::ui) fn au_demarrage_du_mac() {
    crate::ui::tray::menu_de_l_application();
    DEMARRE.set(true);
    if sooavoice_mac::demarrage::lancee_par_la_session() {
        return super::fenetre::fermer();
    }
    for h in OUVERTES.with(|o| o.borrow().iter().filter_map(Weak::upgrade).collect::<Vec<_>>()) {
        h.montrer(true);
    }
}

// ------------------------------------------------------------------ messages des pages en plus

/// Message d'une page propre à ces systèmes. Ceux de la page commune sont lus par `pont`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(in crate::ui) enum Message {
    Pret {},
    Champ { actif: bool },
    /// Texte ou case d'un champ, à chaque changement. Sans réponse.
    Saisie {
        champ: String,
        #[serde(default)]
        valeur: Value,
    },
    Action {
        id: u64,
        nom: String,
        #[serde(default)]
        arg: Value,
    },
}

/// Lit un message ; None s'il n'est pas de notre page. `dernier` : dernière action servie, pour qu'un
/// envoi reçu deux fois n'agisse qu'une fois.
pub(in crate::ui) fn lire(json: &str, dernier: &Cell<u64>) -> Option<Message> {
    if json.len() > super::pont::MESSAGE_MAX {
        warn!("page : message trop long");
        return None;
    }
    let m: Message = serde_json::from_str(json).map_err(|_| warn!("page : message inconnu")).ok()?;
    match &m {
        Message::Pret {} => dernier.set(0),
        Message::Action { id, .. } if *id <= dernier.get() => return None,
        Message::Action { id, .. } => dernier.set(*id),
        _ => {}
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_servie_avec_ses_verrous() {
        let contenus = [Contenu::Commune(Genre::Principale), Contenu::Commune(Genre::Fin), Contenu::Noms, Contenu::Reunion];
        for c in contenus {
            for (nom, genre) in [("", "text/html"), ("app.css", "text/css"), ("app.js", "text/javascript"), ("inter-regular.ttf", "font/ttf")] {
                let r = servir(c, &format!("{ORIGINE}{nom}"), false);
                assert_eq!(r.status(), 200, "{c:?} {nom}");
                assert!(r.headers()["content-type"].to_str().unwrap().starts_with(genre));
                assert_eq!(r.headers()["content-security-policy"], CSP);
            }
            for absent in ["sooavoice://localhost/../config.toml", "sooavoice://localhost/app.js?x", "sooavoice://autre/app.js", "https://exemple.invalid/"] {
                assert_eq!(servir(c, absent, false).status(), 404, "{absent}");
            }
            assert!(String::from_utf8_lossy(servir(c, ORIGINE, true).body()).contains("data-theme=\"sombre\""));
        }
        // Les fichiers propres à ces pages ne sont pas servis à la page commune.
        assert_eq!(servir(Contenu::Commune(Genre::Principale), "sooavoice://localhost/autres.js", false).status(), 404);
        assert_eq!(servir(Contenu::Noms, "sooavoice://localhost/autres.js", false).status(), 200);
    }

    #[test]
    fn messages_valides() {
        let d = Cell::new(0);
        assert_eq!(lire(r#"{"type":"pret"}"#, &d), Some(Message::Pret {}));
        assert_eq!(lire(r#"{"type":"action","id":3,"nom":"valider"}"#, &d), Some(Message::Action { id: 3, nom: "valider".into(), arg: Value::Null }));
        assert_eq!(lire(r#"{"type":"action","id":3,"nom":"valider"}"#, &d), None, "même envoi");
        assert_eq!(lire(r#"{"type":"saisie","champ":"titre","valeur":"x"}"#, &d), Some(Message::Saisie { champ: "titre".into(), valeur: "x".into() }));
        for m in ["", "[]", r#"{"type":"quitter"}"#, r#"{"type":"champ","actif":1}"#, r#"{"type":"champ","actif":true,"plus":1}"#] {
            assert_eq!(lire(m, &d), None, "{m}");
        }
        assert_eq!(lire(&format!(r#"{{"type":"saisie","champ":"titre","valeur":"{}"}}"#, "x".repeat(5000)), &d), None);
        assert!(lire(r#"{"type":"pret"}"#, &d).is_some() && lire(r#"{"type":"action","id":1,"nom":"valider"}"#, &d).is_some(), "page rechargée");
    }

    #[test]
    fn fenetre_hors_des_ecrans_non_visible() {
        let z = [(0, 0, 1920, 1040)];
        assert!(visible((1500, 0, 400, 1000), &z));
        assert!(!visible((5000, 0, 400, 1000), &z) && !visible((1500, 2000, 400, 1000), &z));
    }
}

/// Fenêtre active de l'écran, de n'importe quel programme (gtk-rs ne l'expose pas).
#[cfg(target_os = "linux")]
fn fenetre_active(e: &gtk::gdk::Screen) -> Option<gtk::gdk::Window> {
    use gtk::glib::translate::{ToGlibPtr, from_glib_full};
    // SAFETY : écran valide pendant l'appel ; la référence rendue, nulle s'il n'y en a pas, est à nous.
    unsafe { from_glib_full(gtk::gdk::ffi::gdk_screen_get_active_window(e.to_glib_none().0)) }
}
