//! Navigateur embarqué de la grande fenêtre : création (sans attendre), page servie depuis
//! l'exécutable, verrous, pannes.
//!
//! Les rappels de WebView2 arrivent sur le fil principal, y compris pendant que l'App est
//! empruntée : ils ne font que valider et envoyer un `AppEvent`.

use super::pont::{Pont, Recu, Refus};
use super::{Evenement, Genre, etat};
use crate::types::EventSink;
use crate::win::foreground::{CHAMP_DE_PAGE, CURSEUR_DE_PAGE};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use tracing::{info, warn};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoTaskMemPWSTR, CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
};
use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_F4};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW, WM_CLOSE};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

/// Adresse de la page : « .invalid » n'existe sur aucun réseau, tout est servi en mémoire.
pub const ORIGINE: &str = "https://interface.sooavoice.invalid/";

/// La page ne charge que ses propres fichiers et ne parle à personne.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self'; \
                   base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Rien de ce que le navigateur envoie de lui-même (mises à jour, réputation, traduction…).
const ARGUMENTS: &str = "--disable-background-networking --disable-component-update --disable-sync \
                         --disable-domain-reliability --no-pings \
                         --disable-features=msSmartScreenProtection,OptimizationHints,Translate,AutofillServerCommunication";

const INDEX: &str = include_str!("../../../assets/interface/index.html");

/// Fichier de la page : (contenu, type). None : rien d'autre n'existe.
pub fn fichier(nom: &str, genre: Genre, sombre: bool) -> Option<(Vec<u8>, &'static str)> {
    Some(match nom {
        // Le thème est écrit dans la page : elle ne s'ouvre jamais dans l'autre couleur.
        "" => {
            let mut page = if sombre { INDEX.replace("data-theme=\"clair\"", "data-theme=\"sombre\"") } else { INDEX.to_string() };
            if genre == Genre::Fin {
                page = page.replace("data-vue=\"principale\"", "data-vue=\"fin\"").replace("<title>Sooavoice<", "<title>Fin de réunion<");
            }
            (page.into_bytes(), "text/html; charset=utf-8")
        }
        "app.css" => (include_bytes!("../../../assets/interface/app.css").to_vec(), "text/css; charset=utf-8"),
        "app.js" => (include_bytes!("../../../assets/interface/app.js").to_vec(), "text/javascript; charset=utf-8"),
        "inter-regular.ttf" => (include_bytes!("../../../assets/fonts/inter-regular.ttf").to_vec(), "font/ttf"),
        "inter-semibold.ttf" => (include_bytes!("../../../assets/fonts/inter-semibold.ttf").to_vec(), "font/ttf"),
        "jbmono-500.ttf" => (include_bytes!("../../../assets/fonts/jbmono-500.ttf").to_vec(), "font/ttf"),
        _ => return None,
    })
}

/// Version de WebView2 installée sur ce PC, ou None s'il manque.
pub fn version_installee() -> Option<String> {
    oublier_les_variables();
    version(PCWSTR::null())
}

/// `dossier` : navigateur à examiner (nul : celui du PC).
pub(super) fn version(dossier: PCWSTR) -> Option<String> {
    let mut v = PWSTR::null();
    // SAFETY : pointeur de sortie local ; la chaîne est libérée par CoTaskMemPWSTR.
    unsafe { GetAvailableCoreWebView2BrowserVersionString(dossier, &mut v) }.ok()?;
    let v = CoTaskMemPWSTR::from(v).to_string();
    (!v.trim().is_empty()).then_some(v)
}

/// Ces variables permettraient à un autre programme de remplacer le navigateur, son dossier ou ses
/// options (débogage à distance compris).
fn oublier_les_variables() {
    let noms: Vec<_> = std::env::vars_os().map(|(k, _)| k).filter(|k| k.to_string_lossy().to_ascii_uppercase().starts_with("WEBVIEW2_")).collect();
    for n in noms {
        // SAFETY : Windows protège lui-même l'environnement entre fils.
        unsafe { std::env::remove_var(n) };
    }
}

/// Navigateur d'une fenêtre. Vide tant que la création n'est pas finie.
pub struct Navigateur {
    genre: Genre,
    hwnd: HWND,
    sink: EventSink,
    ferme: Cell<bool>,
    controleur: RefCell<Option<ICoreWebView2Controller>>,
    page: RefCell<Option<ICoreWebView2>>,
    /// La page a dit « prêt » : elle peut recevoir l'état.
    prete: Cell<bool>,
    dernier_etat: RefCell<String>,
    pont: RefCell<Pont>,
    /// Une page plantée est rechargée une fois ; la suivante ferme la fenêtre.
    rechargee: Cell<bool>,
    sombre: Cell<bool>,
}

impl Navigateur {
    /// Lance la création et rend la main tout de suite. `dossier` : données du navigateur.
    pub fn creer(genre: Genre, hwnd: HWND, dossier: &Path, sombre: bool, sink: EventSink) -> anyhow::Result<Rc<Self>> {
        std::fs::create_dir_all(dossier)?;
        let n = Rc::new(Self {
            genre,
            hwnd,
            sink,
            ferme: Cell::new(false),
            controleur: RefCell::new(None),
            page: RefCell::new(None),
            prete: Cell::new(false),
            dernier_etat: RefCell::new(String::new()),
            pont: RefCell::new(Pont::default()),
            rechargee: Cell::new(false),
            sombre: Cell::new(sombre),
        });
        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY : réglage d'un objet local, avant tout partage.
        unsafe { options.set_additional_browser_arguments(ARGUMENTS.into()) };
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let moi = n.clone();
        let suite = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |e, env| {
            let r = e.and_then(|()| env.ok_or_else(|| E_POINTER.into())).and_then(|env| moi.clone().controleur(env));
            moi.echec(r);
            Ok(())
        }));
        // SAFETY : COM en STA sur ce fil (App::run) ; chaînes vivantes pendant l'appel.
        unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(dossier), &options, &suite)? };
        Ok(n)
    }

    fn controleur(self: Rc<Self>, env: ICoreWebView2Environment) -> windows::core::Result<()> {
        if self.ferme.get() {
            return Ok(());
        }
        let (moi, e2) = (self.clone(), env.clone());
        let suite = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |e, c| {
            let r = e.and_then(|()| c.ok_or_else(|| E_POINTER.into())).and_then(|c| {
                if moi.ferme.get() {
                    // Fenêtre fermée pendant la création.
                    // SAFETY : contrôleur reçu à l'instant, abandonné ensuite.
                    return unsafe { c.Close() };
                }
                *moi.controleur.borrow_mut() = Some(c.clone());
                moi.clone().preparer(&e2, &c)
            });
            moi.echec(r);
            Ok(())
        }));
        // SAFETY : fenêtre vivante (vérifié ci-dessus, même fil).
        unsafe { env.CreateCoreWebView2Controller(self.hwnd, &suite) }
    }

    fn echec(&self, r: windows::core::Result<()>) {
        if let Err(e) = r
            && !self.ferme.get()
        {
            self.envoyer(Evenement::Panne(e.to_string()));
        }
    }

    fn envoyer(&self, e: Evenement) {
        self.sink.send(self.genre.evenement(e));
    }

    fn preparer(self: Rc<Self>, env: &ICoreWebView2Environment, c: &ICoreWebView2Controller) -> windows::core::Result<()> {
        let mut jeton = 0i64;
        // SAFETY : objets COM vivants sur leur fil ; pointeurs de sortie locaux.
        unsafe {
            let page = c.CoreWebView2()?;
            let r = page.Settings()?;
            r.SetAreDevToolsEnabled(false)?;
            r.SetAreDefaultContextMenusEnabled(false)?;
            r.SetAreDefaultScriptDialogsEnabled(false)?;
            r.SetAreHostObjectsAllowed(false)?;
            r.SetIsStatusBarEnabled(false)?;
            r.SetIsZoomControlEnabled(false)?;
            r.SetIsBuiltInErrorPageEnabled(false)?;
            // Réglages absents d'un WebView2 ancien : la page marche sans eux. F5, Ctrl+P, Ctrl+F du
            // navigateur : coupés, Ctrl+F est la recherche de la page.
            if let Ok(r) = r.cast::<ICoreWebView2Settings3>() {
                r.SetAreBrowserAcceleratorKeysEnabled(false)?;
            }
            if let Ok(r) = r.cast::<ICoreWebView2Settings4>() {
                r.SetIsGeneralAutofillEnabled(false)?;
                r.SetIsPasswordAutosaveEnabled(false)?;
            }
            if let Ok(r) = r.cast::<ICoreWebView2Settings5>() {
                r.SetIsPinchZoomEnabled(false)?;
            }
            if let Ok(r) = r.cast::<ICoreWebView2Settings6>() {
                r.SetIsSwipeNavigationEnabled(false)?;
            }
            if let Ok(r) = r.cast::<ICoreWebView2Settings8>() {
                r.SetIsReputationCheckingRequired(false)?;
            }
            self.fond(c);

            let (moi, env) = (self.clone(), env.clone());
            page.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            page.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
                    let a = a.ok_or(E_POINTER)?;
                    let mut u = PWSTR::null();
                    a.Request()?.Uri(&mut u)?;
                    let u = CoTaskMemPWSTR::from(u).to_string();
                    let f = u.strip_prefix(ORIGINE).and_then(|n| fichier(n, moi.genre, moi.sombre.get()));
                    let (code, corps, genre) = f.map_or((404, Vec::new(), "text/plain"), |(c, g)| (200, c, g));
                    let flux = SHCreateMemStream(Some(&corps));
                    let tete = format!(
                        "Content-Type: {genre}\r\nContent-Security-Policy: {CSP}\r\nX-Content-Type-Options: nosniff\r\n\
                         Referrer-Policy: no-referrer\r\nCache-Control: no-store"
                    );
                    let raison = if code == 200 { w!("OK") } else { w!("Not Found") };
                    a.SetResponse(&env.CreateWebResourceResponse(flux.as_ref(), code, raison, &HSTRING::from(tete))?)
                })),
                &mut jeton,
            )?;

            // Seule cette page : ni lien, ni fenêtre, ni permission.
            page.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(|_, a| {
                    let a = a.ok_or(E_POINTER)?;
                    let mut u = PWSTR::null();
                    a.Uri(&mut u)?;
                    if CoTaskMemPWSTR::from(u).to_string() != ORIGINE {
                        warn!("grande fenêtre : navigation refusée");
                        a.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut jeton,
            )?;
            page.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_, a| a.ok_or(E_POINTER)?.SetHandled(true))),
                &mut jeton,
            )?;
            page.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_, a| a.ok_or(E_POINTER)?.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))),
                &mut jeton,
            )?;

            let moi = self.clone();
            page.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, a| {
                    let a = a.ok_or(E_POINTER)?;
                    let (mut s, mut m) = (PWSTR::null(), PWSTR::null());
                    a.Source(&mut s)?;
                    let source = CoTaskMemPWSTR::from(s).to_string();
                    a.WebMessageAsJson(&mut m)?;
                    let m = CoTaskMemPWSTR::from(m).to_string();
                    if source == ORIGINE {
                        moi.recevoir(&m);
                    }
                    Ok(())
                })),
                &mut jeton,
            )?;

            let moi = self.clone();
            page.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |p, a| {
                    let mut genre = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    a.ok_or(E_POINTER)?.ProcessFailedKind(&mut genre)?;
                    warn!(genre = genre.0, "grande fenêtre : processus du navigateur arrêté");
                    match genre {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED if !moi.rechargee.replace(true) => {
                            moi.prete.set(false);
                            moi.champ(false);
                            p.ok_or(E_POINTER)?.Reload()?;
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED | COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                            moi.envoyer(Evenement::Panne("le navigateur s'est arrêté".into()));
                        }
                        // Les autres processus (carte graphique, réseau) sont relancés par WebView2.
                        _ => {}
                    }
                    Ok(())
                })),
                &mut jeton,
            )?;

            // Le navigateur a le clavier : Alt+F4 ne parviendrait pas à la fenêtre.
            let hwnd = self.hwnd.0 as isize;
            c.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, a| {
                    let a = a.ok_or(E_POINTER)?;
                    let (mut genre, mut touche) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0u32);
                    a.KeyEventKind(&mut genre)?;
                    a.VirtualKey(&mut touche)?;
                    if genre == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN && touche == VK_F4.0 as u32 {
                        a.SetHandled(true)?;
                        let _ = PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    Ok(())
                })),
                &mut jeton,
            )?;

            *self.page.borrow_mut() = Some(page.clone());
            self.ajuster();
            c.SetIsVisible(true)?;
            page.Navigate(&HSTRING::from(ORIGINE))
        }
    }

    fn recevoir(&self, json: &str) {
        if self.ferme.get() {
            return;
        }
        let lu = self.pont.borrow_mut().lire(json);
        match lu {
            Ok(Recu::Pret) => {
                info!("grande fenêtre : page prête");
                self.prete.set(true);
                self.dernier_etat.borrow_mut().clear();
                // La fenêtre a reçu le clavier avant que le navigateur existe : il lui revient. Si
                // l'utilisateur est passé ailleurs, rien ne lui est repris.
                // SAFETY : lecture sans effet de bord.
                if unsafe { GetFocus() } == self.hwnd {
                    self.focus();
                }
                self.envoyer(Evenement::Prete);
            }
            Ok(Recu::Champ(actif)) => self.champ(actif),
            Ok(Recu::Vue(v)) => self.envoyer(Evenement::Vue(v)),
            Ok(Recu::Demande { id, quoi }) => self.envoyer(Evenement::Demande { id, quoi }),
            Err(Refus::Ignore(motif)) => warn!("grande fenêtre : {motif}"),
            Err(Refus::Reponse { id, motif }) => self.repondre(id, false, &motif),
        }
    }

    /// Note que le curseur vient d'aller dans un champ de cette fenêtre (ou de bouger dans ce champ), ou
    /// qu'il n'y est plus (l'autre a pu le prendre).
    fn champ(&self, actif: bool) {
        let moi = self.hwnd.0 as isize;
        if actif {
            CURSEUR_DE_PAGE.fetch_add(1, Ordering::Relaxed);
            CHAMP_DE_PAGE.store(moi, Ordering::Relaxed);
        } else {
            let _ = CHAMP_DE_PAGE.compare_exchange(moi, 0, Ordering::Relaxed, Ordering::Relaxed);
        }
    }

    fn poster(&self, json: &str) {
        let page = self.page.borrow().clone();
        if let Some(p) = page.filter(|_| self.prete.get()) {
            // SAFETY : objet COM vivant sur son fil ; chaîne vivante pendant l'appel.
            if let Err(e) = unsafe { p.PostWebMessageAsJson(&HSTRING::from(json)) } {
                warn!("grande fenêtre : envoi à la page : {e}");
            }
        }
    }

    /// Envoie l'état s'il a changé depuis le dernier envoi.
    pub fn montrer(&self, e: &etat::Etat) {
        if !self.prete.get() {
            return;
        }
        let m = etat::message(e);
        if *self.dernier_etat.borrow() != m {
            self.poster(&m);
            *self.dernier_etat.borrow_mut() = m;
        }
    }

    pub fn repondre(&self, id: u64, ok: bool, texte: &str) {
        self.poster(&super::pont::reponse(id, ok, texte));
    }

    /// Envoie un message déjà écrit (`pont::donnees`).
    pub fn donner(&self, message: &str) {
        self.poster(message);
    }

    /// Couleur du navigateur avant le premier dessin de la page.
    fn fond(&self, c: &ICoreWebView2Controller) {
        let f = super::fenetre::fond(self.sombre.get());
        // SAFETY : objet COM vivant sur son fil.
        if let Ok(c) = c.cast::<ICoreWebView2Controller2>() {
            let _ = unsafe { c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: f.0, G: f.1, B: f.2 }) };
        }
    }

    pub fn theme(&self, sombre: bool) {
        self.sombre.set(sombre);
        let c = self.controleur.borrow().clone();
        if let Some(c) = c {
            self.fond(&c);
        }
    }

    /// La page occupe toute la zone cliente.
    pub fn ajuster(&self) {
        let c = self.controleur.borrow().clone();
        if let Some(c) = c {
            let mut r = RECT::default();
            // SAFETY : fenêtre et contrôleur vivants.
            unsafe {
                let _ = GetClientRect(self.hwnd, &mut r);
                let _ = c.SetBounds(r);
            }
        }
    }

    /// Fenêtre déplacée : les listes déroulantes de la page suivent.
    pub fn deplacee(&self) {
        let c = self.controleur.borrow().clone();
        if let Some(c) = c {
            // SAFETY : contrôleur vivant.
            let _ = unsafe { c.NotifyParentWindowPositionChanged() };
        }
    }

    pub fn visible(&self, on: bool) {
        let c = self.controleur.borrow().clone();
        if let Some(c) = c {
            // SAFETY : contrôleur vivant.
            let _ = unsafe { c.SetIsVisible(on) };
        }
    }

    /// Donne le clavier à la page.
    pub fn focus(&self) {
        let c = self.controleur.borrow().clone();
        if let Some(c) = c {
            // SAFETY : contrôleur vivant.
            let _ = unsafe { c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        }
    }

    /// Ferme le navigateur (son processus s'arrête). Une création en cours s'arrête d'elle-même.
    pub fn fermer(&self) {
        self.ferme.set(true);
        self.prete.set(false);
        self.champ(false);
        self.page.borrow_mut().take();
        let c = self.controleur.borrow_mut().take();
        if let Some(c) = c {
            // SAFETY : contrôleur vivant, plus utilisé ensuite.
            let _ = unsafe { c.Close() };
        }
    }

    #[cfg(test)]
    pub fn est_prete(&self) -> bool {
        self.prete.get()
    }

    #[cfg(test)]
    pub fn page(&self) -> ICoreWebView2 {
        self.page.borrow().clone().expect("page créée")
    }
}
