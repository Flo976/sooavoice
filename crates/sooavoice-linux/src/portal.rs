//! Wayland (GNOME, dont Ubuntu 25.10 et suivantes : plus de session X11 ; KDE) : frappe par le portail
//! RemoteDesktop de xdg-desktop-portal, et temps d'inactivité par Mutter (IdleMonitor).
//!
//! Sous Wayland, un programme ne peut pas envoyer de frappes aux fenêtres des autres (xdotool /
//! XTEST n'atteint que les fenêtres XWayland). Le portail RemoteDesktop est la voie officielle :
//! le bureau demande une fois l'autorisation (« Autoriser le contrôle à distance ? »), puis un jeton
//! (`portail.token`, 0600, dans le dossier donné par l'appelant, [`Jeton`]) la rappelle aux sessions suivantes
//! sans nouvelle question (sous KDE : à condition d'y avoir permis de s'en souvenir). Pendant qu'une
//! session est ouverte, GNOME affiche un témoin dans la barre du haut ; l'arrêter depuis ce témoin ferme la
//! session : le relais en rouvre une (sans question, grâce au jeton) à la phrase suivante.
//!
//! Les symboles (keysyms) envoyés sont ceux de la disposition active (lue par XWayland,
//! `keymap::Typable::keysyms`) : Mutter retrouve la touche et applique lui-même Maj ou AltGr.
//! Un symbole absent de la disposition serait ignoré par Mutter : la phrase est alors collée.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use ashpd::desktop::remote_desktop::{DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, Session};

pub const XK_CONTROL_L: u32 = 0xffe3;
pub const XK_SHIFT_L: u32 = 0xffe1;
pub const XK_ALT_L: u32 = 0xffe9;
pub const XK_BACKSPACE: u32 = 0xff08;

/// Après un refus dans le dialogue du bureau, pas de nouvelle question pendant ce délai (sinon
/// chaque phrase dictée rouvrirait le dialogue) : les phrases vont au presse-papiers.
const REFUSAL_PAUSE: Duration = Duration::from_secs(300);

/// Ce que chaque programme fixe lui-même : où garder le jeton d'autorisation, et où écrire.
pub struct Jeton {
    /// Erreur : dossier inconnu, l'autorisation n'est alors pas gardée.
    pub dossier: Result<PathBuf, String>,
    pub journal: fn(&str),
}

struct Live {
    proxy: RemoteDesktop,
    session: Session<RemoteDesktop>,
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    refused_at: Option<Instant>,
    last_error: Option<String>,
}

static STATE: Mutex<State> = Mutex::new(State { live: None, refused_at: None, last_error: None });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Un appui (`true`) ou un relâchement de touche, par symbole X.
pub type KeyEvent = (u32, bool);

/// Appuis puis relâchements (ordre inverse) d'une combinaison « ctrl+shift+v », « Return »… ;
/// None si un élément est inconnu.
pub fn combo_events(combo: &str) -> Option<Vec<KeyEvent>> {
    let mut syms = Vec::new();
    for part in combo.split('+') {
        let ks = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => XK_CONTROL_L,
            "shift" => XK_SHIFT_L,
            "alt" => XK_ALT_L,
            "return" | "enter" => crate::keymap::XK_RETURN,
            "backspace" => XK_BACKSPACE,
            "tab" => crate::keymap::XK_TAB,
            p if p.chars().count() == 1 && p.is_ascii() && !p.as_bytes()[0].is_ascii_control() => p.as_bytes()[0] as u32,
            _ => return None,
        };
        syms.push(ks);
    }
    let mut ev: Vec<KeyEvent> = syms.iter().map(|&k| (k, true)).collect();
    ev.extend(syms.iter().rev().map(|&k| (k, false)));
    Some(ev)
}

/// Appui puis relâchement de chaque symbole.
pub fn taps(keysyms: &[u32]) -> Vec<KeyEvent> {
    keysyms.iter().flat_map(|&k| [(k, true), (k, false)]).collect()
}

fn load_token(jeton: &Jeton) -> Option<String> {
    let t = std::fs::read_to_string(jeton.dossier.as_ref().ok()?.join("portail.token")).ok()?;
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Jeton écrit atomiquement, fichier créé en 0600 (il vaut autorisation de taper sans question).
fn save_token(jeton: &Jeton, token: &str) -> Result<(), String> {
    let dir = jeton.dossier.as_ref().map_err(Clone::clone)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{} : {e}", dir.display()))?;
    let p = dir.join("portail.token");
    let tmp = dir.join("portail.token.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("{} : {e}", tmp.display()))?;
    f.write_all(token.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("{} : {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("{} : {e}", p.display()))
}

async fn open_async(token: Option<String>) -> Result<(Live, Option<String>), ashpd::Error> {
    let proxy = RemoteDesktop::new().await?;
    let session = proxy.create_session(Default::default()).await?;
    proxy
        .select_devices(
            &session,
            SelectDevicesOptions::default()
                .set_devices(DeviceType::KEYBOARD)
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_deref()),
        )
        .await?
        .response()?;
    let started = proxy.start(&session, None, Default::default()).await?.response()?;
    let new_token = started.restore_token().map(str::to_owned);
    if !started.devices().contains(DeviceType::KEYBOARD) {
        let _ = session.close().await;
        return Err(ashpd::Error::NoResponse);
    }
    Ok((Live { proxy, session }, new_token))
}

const ABSENT: &str = "portail RemoteDesktop absent (GNOME : paquet xdg-desktop-portal-gnome ; KDE : xdg-desktop-portal-kde ; ailleurs, pas de frappe possible)";

fn describe(e: &ashpd::Error) -> String {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => "autorisation refusée dans la fenêtre du bureau".into(),
        ashpd::Error::NoResponse => "le portail n'a pas accordé le clavier".into(),
        ashpd::Error::PortalNotFound(_) => ABSENT.into(),
        // Pas de portail du tout, ou un portail sans RemoteDesktop.
        e if ["ServiceUnknown", "NameHasNoOwner", "UnknownInterface", "UnknownMethod"].iter().any(|n| e.to_string().contains(n)) => ABSENT.into(),
        e => format!("portail RemoteDesktop : {e}"),
    }
}

/// Ouvre la session si besoin (dialogue du bureau la première fois ; le verrou reste pris pendant
/// le dialogue : une phrase arrivée entre-temps attend la réponse).
fn ensure(st: &mut State, jeton: &Jeton) -> Result<(), String> {
    if st.live.is_some() {
        return Ok(());
    }
    if st.refused_at.is_some_and(|t| t.elapsed() < REFUSAL_PAUSE) {
        return Err(st.last_error.clone().unwrap_or_else(|| "autorisation refusée".into()));
    }
    match pollster::block_on(open_async(load_token(jeton))) {
        Ok((live, token)) => {
            if let Some(t) = token {
                if let Err(e) = save_token(jeton, &t) {
                    (jeton.journal)(&format!("jeton du portail non enregistré ({e}) : le bureau redemandera l'autorisation"));
                }
            }
            st.live = Some(live);
            st.refused_at = None;
            st.last_error = None;
            (jeton.journal)("portail RemoteDesktop : session ouverte (frappe Wayland)");
            Ok(())
        }
        Err(e) => {
            let msg = describe(&e);
            if matches!(e, ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) {
                st.refused_at = Some(Instant::now());
            }
            st.last_error = Some(msg.clone());
            Err(msg)
        }
    }
}

/// Ouvre la session à l'avance (au démarrage du service) : le dialogue d'autorisation du bureau,
/// s'il doit apparaître, apparaît à l'ouverture de session plutôt qu'au milieu d'une dictée.
pub fn prepare(jeton: &Jeton) -> Result<(), String> {
    ensure(&mut state(), jeton)
}

/// Envoie `events` (symbole, appui ?) avec `delay` entre deux caractères. Le premier événement
/// sert d'essai : s'il échoue (session fermée depuis le témoin de GNOME, portail relancé), une
/// nouvelle session est ouverte et tout repart du début, rien n'ayant encore été tapé. Un échec
/// plus loin est rendu tel quel (phrase partiellement tapée).
pub fn send(jeton: &Jeton, events: &[KeyEvent], delay: Duration) -> Result<(), String> {
    let mut st = state();
    ensure(&mut st, jeton)?;
    let Some((first, rest)) = events.split_first() else { return Ok(()) };
    if notify(st.live.as_ref().unwrap(), *first).is_err() {
        st.live = None;
        ensure(&mut st, jeton)?;
        notify(st.live.as_ref().unwrap(), *first).map_err(|e| describe(&e))?;
    }
    let live = st.live.as_ref().unwrap();
    for &(ks, down) in rest {
        // Délai avant chaque nouvel appui (pas entre appui et relâchement d'une même touche).
        if down && !delay.is_zero() {
            std::thread::sleep(delay);
        }
        if let Err(e) = notify(live, (ks, down)) {
            let msg = describe(&e);
            st.live = None;
            return Err(format!("{msg} (frappe interrompue)"));
        }
    }
    Ok(())
}

/// Session ouverte, d'après la dernière demande.
pub fn ouverte() -> bool {
    state().live.is_some()
}

/// Arrêt d'un envoi par [`send_open`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arret {
    /// Événements partis avant l'arrêt. Zéro : la session n'existait plus, une autre peut être ouverte.
    pub envoyes: usize,
    pub raison: String,
}

/// Comme [`send`], mais n'ouvre jamais de session, donc jamais de dialogue, et dit combien d'événements
/// sont partis.
pub fn send_open(events: &[KeyEvent], delay: Duration) -> Result<(), Arret> {
    let mut st = state();
    for (envoyes, &e) in events.iter().enumerate() {
        if envoyes > 0 && e.1 && !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let r = st.live.as_ref().map_or_else(|| Err("session fermée".to_string()), |l| notify(l, e).map_err(|e| describe(&e)));
        if let Err(raison) = r {
            st.live = None;
            return Err(Arret { envoyes, raison });
        }
    }
    Ok(())
}

fn notify(live: &Live, (ks, down): KeyEvent) -> Result<(), ashpd::Error> {
    let state = if down { KeyState::Pressed } else { KeyState::Released };
    pollster::block_on(live.proxy.notify_keyboard_keysym(&live.session, ks as i32, state, Default::default()))
}

/// État pour `sooavoice-relais etat` et le journal.
pub fn summary(jeton: &Jeton) -> String {
    let st = state();
    if st.live.is_some() {
        "session RemoteDesktop ouverte".into()
    } else if let Some(e) = &st.last_error {
        format!("pas de session RemoteDesktop ({e})")
    } else if load_token(jeton).is_some() {
        "autorisation du bureau enregistrée (session ouverte à la première phrase)".into()
    } else {
        "autorisation du bureau pas encore donnée (dialogue à la première phrase)".into()
    }
}

/// Millisecondes depuis la dernière saisie de l'utilisateur d'après Mutter
/// (org.gnome.Mutter.IdleMonitor, fonctionne sous Wayland). None : indisponible.
pub fn idle_ms() -> Option<u32> {
    static CONN: OnceLock<Option<zbus::Connection>> = OnceLock::new();
    let conn = CONN.get_or_init(|| pollster::block_on(zbus::Connection::session()).ok()).as_ref()?;
    let fut = async {
        let msg = conn
            .call_method(
                Some("org.gnome.Mutter.IdleMonitor"),
                "/org/gnome/Mutter/IdleMonitor/Core",
                Some("org.gnome.Mutter.IdleMonitor"),
                "GetIdletime",
                &(),
            )
            .await
            .ok()?;
        msg.body().deserialize::<u64>().ok()
    };
    pollster::block_on(fut).map(|ms| ms.min(u32::MAX as u64) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combinaisons() {
        assert_eq!(
            combo_events("ctrl+shift+v"),
            Some(vec![(XK_CONTROL_L, true), (XK_SHIFT_L, true), (b'v' as u32, true), (b'v' as u32, false), (XK_SHIFT_L, false), (XK_CONTROL_L, false)])
        );
        assert_eq!(combo_events("Return"), Some(vec![(0xff0d, true), (0xff0d, false)]));
        assert_eq!(combo_events("ctrl+alt+Delete"), None);
        assert_eq!(taps(&[1, 2]), vec![(1, true), (1, false), (2, true), (2, false)]);
    }
}
