//! Démo de l'interface (agent 4) : icône de notification, bouton flottant, bulles, avec des états simulés.
//!
//! - `cargo run --example demo_ui` : mode automatique, ~8 s, puis fermeture propre. Fait défiler les
//!   états (coupé → écoute → transcription → CPU de secours → erreur), affiche des bulles, simule un clic
//!   sur le bouton par messages Win32 et vérifie que la fenêtre au premier plan n'a pas changé.
//! - `cargo run --example demo_ui -- --manuel` : reste ouvert ; clic sur le bouton ou l'icône = bascule,
//!   clic droit = menu, « Quitter » ferme. Test manuel du focus : taper dans le Bloc-notes, cliquer le
//!   bouton, continuer à taper (le texte doit continuer d'arriver dans le Bloc-notes).
//!
//! Aucune donnée n'est écrite (pas de config, pas d'historique).

#![allow(dead_code)]

#[path = "../src/types.rs"]
mod types;
#[path = "../src/config.rs"]
mod config;
#[path = "../src/history.rs"]
mod history;
#[path = "../src/ui/mod.rs"]
mod ui;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use types::*;
use ui::{float::FloatButton, msgloop, toast, tray::Tray};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, MA_NOACTIVATE, PostMessageW, SendMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE,
};

fn main() {
    let manual = std::env::args().any(|a| a == "--manuel");
    let msgwin = msgloop::MsgWindow::create().expect("fenêtre de messages");
    let (tx, rx) = crossbeam_channel::unbounded::<AppEvent>();
    let sink = EventSink::new(tx, msgwin.waker());
    msgwin.on_second_instance(Box::new(|| toast::show("Sooavoice tourne déjà", ToastKind::Info)));

    let mut status = UiStatus { listen: ListenState::Off, backend: BackendState::Loading, error: None, pilot: None };
    let mut menu = MenuState {
        mode: Mode::Coupe,
        hotkey_pilot: "Ctrl+Alt+Maj+O".into(),
        float_visible: true,
        autostart: false,
        devices: vec![
            InputDeviceInfo { id: DeviceId("demo-1".into()), name: "Micro de démonstration".into(), is_default: true },
            InputDeviceInfo { id: DeviceId("demo-2".into()), name: "Casque R&D (démo)".into(), is_default: false },
        ],
        selected_device: None,
        hotkey_toggle: "Ctrl+Alt+Espace".into(),
        backend: BackendState::Loading,
        last_error: None,
        paste_command: true,
        clean_command: true,
        clean_all_command: true,
        enter_command: true,
        enter_accept_soit: true,
        legacy_sooa: false,
        clean_words: 5,
        meeting: Default::default(),
    };
    let tray = Rc::new(RefCell::new(Tray::new(&status, &menu, sink.clone()).expect("icône de notification")));
    let float = Rc::new(RefCell::new(FloatButton::create(None, 48, &status, sink.clone()).expect("bouton flottant")));
    float.borrow_mut().set_visible(true);
    toast::show("Démo Sooavoice : interface seule, aucun micro utilisé.", ToastKind::Info);

    let fg_before = unsafe { GetForegroundWindow() };
    let start = Instant::now();
    let mut step = 0u32;
    let float_clicks = Rc::new(Cell::new(0u32));
    let mut auto_checks: Vec<String> = Vec::new();

    let float_hwnd = HWND(float.borrow().hwnd() as *mut core::ffi::c_void);
    if !manual {
        // WM_MOUSEACTIVATE doit répondre MA_NOACTIVATE.
        let r = unsafe { SendMessageW(float_hwnd, WM_MOUSEACTIVATE, None, None) };
        auto_checks.push(format!(
            "WM_MOUSEACTIVATE → {} ({})",
            r.0,
            if r.0 == MA_NOACTIVATE as isize { "OK, MA_NOACTIVATE" } else { "ÉCHEC" }
        ));
        // Clic simulé (sans bouger la souris de l'utilisateur).
        unsafe {
            let _ = PostMessageW(Some(float_hwnd), WM_LBUTTONDOWN, WPARAM(1), LPARAM(0));
            let _ = PostMessageW(Some(float_hwnd), WM_LBUTTONUP, WPARAM(0), LPARAM(0));
        }
    }

    let tray_w = tray.clone();
    let clicks_w = float_clicks.clone();
    let float_w = float.clone();
    let mut on_wake = move || {
        while let Ok(ev) = rx.try_recv() {
            println!("événement : {ev:?}");
            match ev {
                AppEvent::Float(FloatEvent::Clicked) | AppEvent::TrayClick | AppEvent::Menu(MenuAction::SetMode(_)) => {
                    if matches!(ev, AppEvent::Float(FloatEvent::Clicked)) {
                        clicks_w.set(clicks_w.get() + 1);
                    }
                    status.listen = if status.listen == ListenState::Off { ListenState::Listening } else { ListenState::Off };
                    menu.mode = if status.listen == ListenState::Off { Mode::Coupe } else { Mode::Dictee };
                }
                AppEvent::Float(FloatEvent::ContextMenu { x, y }) => {
                    let hwnd = float_w.borrow().hwnd();
                    tray_w.borrow().show_menu_at(hwnd, x, y);
                }
                AppEvent::Menu(MenuAction::ToggleFloat) => {
                    menu.float_visible = !menu.float_visible;
                    float_w.borrow_mut().set_visible(menu.float_visible);
                }
                AppEvent::Menu(MenuAction::SelectDevice(d)) => menu.selected_device = d,
                AppEvent::Menu(MenuAction::TogglePasteCommand) => menu.paste_command = !menu.paste_command,
                AppEvent::Menu(MenuAction::ToggleCleanCommand) => menu.clean_command = !menu.clean_command,
                AppEvent::Menu(MenuAction::ToggleCleanAllCommand) => menu.clean_all_command = !menu.clean_all_command,
                AppEvent::Menu(MenuAction::SetCleanWords(n)) => menu.clean_words = n,
                AppEvent::Menu(MenuAction::ToggleAutostart) => {
                    toast::show("Démo : le démarrage avec Windows n'est pas modifié.", ToastKind::Warning)
                }
                AppEvent::Menu(MenuAction::AddWord) => ui::dialogs::open_add_word(Some("Sooatek"), &["Tsiaro".to_string()], sink.clone()),
                AppEvent::Menu(MenuAction::Replacements) => ui::dialogs::open_replacements(
                    &[Replacement { from: "soatek".into(), to: "Sooatek".into() }],
                    sink.clone(),
                ),
                AppEvent::Menu(MenuAction::History) => ui::dialogs::open_history(&[]),
                AppEvent::Menu(MenuAction::Hotkeys) => ui::dialogs::open_hotkeys(
                    &HotkeySettings::default(),
                    |s| if s.contains('+') { Ok(()) } else { Err("format attendu : Mod+Touche".into()) },
                    sink.clone(),
                ),
                AppEvent::Dialog(r) => toast::show(&format!("Dialogue : {r:?}"), ToastKind::Info),
                AppEvent::Menu(MenuAction::Quit) => msgloop::quit(),
                _ => {}
            }
            tray_w.borrow_mut().set_status(&status);
            tray_w.borrow_mut().set_menu_state(&menu);
            float_w.borrow_mut().set_status(&status);
        }
    };

    // Mode automatique : défilement des états par un minuteur de thread (WM_TIMER sans fenêtre).
    let tray_t = tray.clone();
    let float_t = float.clone();
    if !manual {
        std::thread::spawn({
            let sink = EventSinkTicker::new(msgwin.hwnd());
            move || {
                for _ in 0..8 {
                    std::thread::sleep(Duration::from_millis(1000));
                    sink.tick();
                }
            }
        });
    }

    // Boucle : en mode automatique, chaque WM_APP_WAKE posté par le ticker avance d'une étape.
    let mut wake_and_step = || {
        on_wake();
        if !manual {
            let elapsed = start.elapsed();
            let target = (elapsed.as_millis() / 1000) as u32;
            while step < target {
                step += 1;
                let (st, msg, kind) = match step {
                    1 => (UiStatus { listen: ListenState::Off, backend: BackendState::Gpu { device_name: "GPU de démo".into() }, error: None, pilot: None }, "Modèle chargé (GPU)", ToastKind::Info),
                    2 => (UiStatus { listen: ListenState::Listening, backend: BackendState::Gpu { device_name: "GPU de démo".into() }, error: None, pilot: None }, "Écoute active", ToastKind::Info),
                    3 => (UiStatus { listen: ListenState::Transcribing, backend: BackendState::Gpu { device_name: "GPU de démo".into() }, error: None, pilot: None }, "Transcription…", ToastKind::Info),
                    4 => (UiStatus { listen: ListenState::Listening, backend: BackendState::CpuFallback { reason: "VRAM insuffisante (démo)".into() }, error: None, pilot: None }, "CPU de secours : VRAM insuffisante (démo)", ToastKind::Warning),
                    5 => (UiStatus { listen: ListenState::Listening, backend: BackendState::CpuFallback { reason: "démo".into() }, error: Some("micro débranché (démo)".into()), pilot: None }, "Erreur : micro débranché (démo)", ToastKind::Error),
                    6 => (UiStatus { listen: ListenState::Off, backend: BackendState::Gpu { device_name: "GPU de démo".into() }, error: None, pilot: None }, "Écoute coupée", ToastKind::Info),
                    _ => {
                        msgloop::quit();
                        return;
                    }
                };
                tray_t.borrow_mut().set_status(&st);
                float_t.borrow_mut().set_status(&st);
                toast::show(msg, kind);
                println!("étape {step} : {}", ui::icons::tooltip(&st));
            }
        }
    };
    let code = msgloop::run(&mut wake_and_step, &mut || {});

    let fg_after = unsafe { GetForegroundWindow() };
    toast::close();
    ui::dialogs::close_all();
    drop(float);
    drop(tray);
    drop(msgwin);
    if !manual {
        auto_checks.push(format!(
            "clic simulé sur le bouton → {} FloatEvent::Clicked ({})",
            float_clicks.get(),
            if float_clicks.get() == 1 { "OK" } else { "ÉCHEC" }
        ));
        for c in &auto_checks {
            println!("vérification : {c}");
        }
        println!(
            "vérification : fenêtre au premier plan {} pendant la démo (avant {:?}, après {:?})",
            if fg_before == fg_after { "inchangée" } else { "MODIFIÉE" },
            fg_before.0,
            fg_after.0
        );
    }
    println!("fin de la démo (code {code})");
}

/// Réveille la boucle depuis un autre thread (même mécanisme que `EventSink`).
struct EventSinkTicker {
    hwnd: isize,
}

impl EventSinkTicker {
    fn new(hwnd: isize) -> Self {
        Self { hwnd }
    }
    fn tick(&self) {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut core::ffi::c_void)),
                msgloop::WM_APP_WAKE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}
