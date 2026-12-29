//! Boucle de messages du thread principal et fenêtre de messages cachée (`HWND_MESSAGE`,
//! classe `SooavoiceMsgWindow`).
//!
//! Réveil : les threads de travail appellent le `waker` (→ `PostMessageW(WM_APP_WAKE)`), coalescé par
//! un drapeau atomique pour ne pas inonder la file. Le message peut être consommé par une boucle modale
//! (menu, déplacement de fenêtre) : la procédure de fenêtre lève alors un drapeau, et `run` appelle
//! `on_wake` dès qu'elle reprend la main. Même principe pour le tick d'entretien (60 s).

use crate::ui::dialogs;
use anyhow::{Result, bail};
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, KillTimer, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

/// Réveil de la boucle (événements en attente dans le canal `AppEvent`).
pub const WM_APP_WAKE: u32 = WM_APP + 1;
/// Posté par une 2e instance à la fenêtre `SooavoiceMsgWindow` de la première (cf. `win::instance`).
pub const WM_APP_SECOND_INSTANCE: u32 = WM_APP + 2;
/// Demande d'arrêt propre venue d'un autre processus (`sooavoice.exe quitter`) : PostQuitMessage.
pub const WM_APP_QUIT: u32 = WM_APP + 3;
/// Nom de classe de la fenêtre de messages (recherchée par `FindWindowExW(HWND_MESSAGE, ..)`).
pub const MSG_WINDOW_CLASS: PCWSTR = w!("SooavoiceMsgWindow");

/// Période du tick d'entretien.
pub const TICK_MS: u32 = 60_000;
const TICK_TIMER_ID: usize = 1;

thread_local! {
    static WAKE_PENDING: Cell<bool> = const { Cell::new(false) };
    static TICK_PENDING: Cell<bool> = const { Cell::new(false) };
    static ON_SECOND_INSTANCE: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    static MSG_HWND: Cell<isize> = const { Cell::new(0) };
}

/// Fenêtre de messages cachée (HWND_MESSAGE, classe "SooavoiceMsgWindow") du thread principal.
pub struct MsgWindow {
    hwnd: HWND,
    /// Vrai quand un WM_APP_WAKE est déjà en file (coalescence).
    posted: Arc<AtomicBool>,
}

impl MsgWindow {
    pub fn create() -> Result<Self> {
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(msg_wndproc),
                hInstance: hinst.into(),
                lpszClassName: MSG_WINDOW_CLASS,
                ..Default::default()
            };
            // Échec si déjà enregistrée (2e création dans le processus) : sans gravité.
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                MSG_WINDOW_CLASS,
                w!("Sooavoice"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )?;
            if hwnd.is_invalid() {
                bail!("fenêtre de messages non créée");
            }
            crate::win::instance::accepter_les_lancements_normaux(hwnd);
            SetTimer(Some(hwnd), TICK_TIMER_ID, TICK_MS, None);
            MSG_HWND.with(|h| h.set(hwnd.0 as isize));
            Ok(Self { hwnd, posted: Arc::new(AtomicBool::new(false)) })
        }
    }

    /// Fonction de réveil thread-safe (PostMessageW WM_APP_WAKE) pour `EventSink::new`.
    pub fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let hwnd = self.hwnd.0 as isize;
        let posted = self.posted.clone();
        WAKE_FLAG.with(|f| *f.borrow_mut() = Some(posted.clone()));
        Arc::new(move || {
            if !posted.swap(true, Ordering::AcqRel) {
                let ok = unsafe {
                    PostMessageW(Some(HWND(hwnd as *mut core::ffi::c_void)), WM_APP_WAKE, WPARAM(0), LPARAM(0))
                };
                if ok.is_err() {
                    // File pleine ou fenêtre détruite : on autorise une nouvelle tentative.
                    posted.store(false, Ordering::Release);
                }
            }
        })
    }

    /// Appelé quand une 2e instance signale son lancement (WM_APP_SECOND_INSTANCE).
    pub fn on_second_instance(&self, f: Box<dyn Fn()>) {
        ON_SECOND_INSTANCE.with(|c| *c.borrow_mut() = Some(f));
    }

    #[allow(dead_code)] // API publique non utilisée par l'appli (tests, démo, usages futurs)
    pub fn hwnd(&self) -> isize {
        self.hwnd.0 as isize
    }
}

impl Drop for MsgWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TICK_TIMER_ID);
            let _ = DestroyWindow(self.hwnd);
        }
        MSG_HWND.with(|h| h.set(0));
    }
}

thread_local! {
    /// Drapeau de coalescence du waker, remis à zéro par `run` avant `on_wake`.
    static WAKE_FLAG: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn msg_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_APP_WAKE => {
            WAKE_PENDING.with(|p| p.set(true));
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TICK_TIMER_ID => {
            TICK_PENDING.with(|p| p.set(true));
            LRESULT(0)
        }
        WM_APP_QUIT => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_APP_SECOND_INSTANCE => {
            // On prend le rappel hors du RefCell avant l'appel (il peut ouvrir un toast, donc réentrer).
            let f = ON_SECOND_INSTANCE.with(|c| c.borrow_mut().take());
            if let Some(f) = f {
                f();
                ON_SECOND_INSTANCE.with(|c| {
                    let mut slot = c.borrow_mut();
                    if slot.is_none() {
                        *slot = Some(f);
                    }
                });
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Pompe GetMessageW jusqu'à `quit()` ; appelle `on_wake` à chaque WM_APP_WAKE et `on_tick` toutes les 60 s ;
/// gère IsDialogMessageW pour les dialogues ouverts. Renvoie le code de sortie.
pub fn run(on_wake: &mut dyn FnMut(), on_tick: &mut dyn FnMut()) -> i32 {
    let mut msg = MSG::default();
    loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 == 0 {
            return msg.wParam.0 as i32; // WM_QUIT
        }
        if r.0 == -1 {
            return 1;
        }
        let is_wake = msg.message == WM_APP_WAKE && msg.hwnd.0 as isize == MSG_HWND.with(|h| h.get());
        if is_wake {
            WAKE_PENDING.with(|p| p.set(true));
        } else if !dialogs::is_dialog_message(&msg) && !crate::ui::forms::is_form_message(&msg) {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if WAKE_PENDING.with(|p| p.replace(false)) {
            // Remise à zéro AVANT de vider le canal : un événement arrivé pendant `on_wake`
            // reposte un réveil.
            WAKE_FLAG.with(|f| {
                if let Some(flag) = f.borrow().as_ref() {
                    flag.store(false, Ordering::Release);
                }
            });
            on_wake();
        }
        if TICK_PENDING.with(|p| p.replace(false)) {
            on_tick();
        }
    }
}

/// PostQuitMessage.
pub fn quit() {
    unsafe { PostQuitMessage(0) };
}
