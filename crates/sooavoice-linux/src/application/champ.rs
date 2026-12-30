//! Champ qui a le focus dans le bureau, par AT-SPI (le service d'accessibilité, sur D-Bus).
//!
//! Beaucoup de programmes n'y répondent que si l'accessibilité du bureau est activée. Sans réponse
//! sûre, tout est « inconnu », donc refusé : rien n'est deviné. Aucun réglage du bureau n'est changé.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use zbus::export::serde::Deserialize;
use zbus::zvariant::Type;
use zbus::{OwnedObjectPath, OwnedVariant};

/// Un appel ; et une lecture entière, comme sous Windows (UI Automation).
const APPEL: Duration = Duration::from_millis(300);
const LECTURE: Duration = Duration::from_millis(800);

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXTE: &str = "org.a11y.atspi.Text";

// Rangs dans les états (AtspiStateType) et rôles (AtspiRole).
const ACTIF: u32 = 1;
const MODIFIABLE: u32 = 7;
const FOCUS: u32 = 12;
const VISIBLE: u32 = 25; // « showing »
const MOT_DE_PASSE: u32 = 40;
const TERMINAL: u32 = 60;

/// Objet d'un programme : son nom sur le bus, et son chemin.
type Objet = (String, OwnedObjectPath);

#[derive(Clone, Copy, Default)]
struct Etats(u64);

impl Etats {
    fn a(self, rang: u32) -> bool {
        self.0 >> rang & 1 == 1
    }
}

struct Lecteur {
    bus: zbus::Connection,
    /// Dernier champ trouvé, et la fenêtre X où il était.
    dernier: Option<(u64, Objet)>,
}

static LECTEUR: Mutex<Option<Lecteur>> = Mutex::new(None);

/// Le service d'accessibilité répond. Chaque programme reste libre de ne rien y dire. Peut attendre deux
/// secondes un bus qui ne répond pas.
pub fn disponible() -> bool {
    let mut garde = LECTEUR.lock().unwrap_or_else(|e| e.into_inner());
    if garde.as_ref().is_none_or(|l| l.bus.is_closed()) {
        *garde = pollster::block_on(Lecteur::ouvrir());
    }
    garde.is_some()
}

/// None : nature inconnue, donc refus. Faux seulement pour un champ de texte modifiable reconnu.
pub fn mot_de_passe() -> Option<bool> {
    avec_le_champ(|l, o, fin| Box::pin(l.mot_de_passe(o, fin)))
}

/// Au plus `n` caractères avant le curseur (ou avant la sélection), et s'il y a une sélection. None :
/// illisible, mot de passe, ou terminal (qui donnerait l'écran entier).
pub fn avant_curseur(n: usize) -> Option<(String, bool)> {
    avec_le_champ(move |l, o, fin| Box::pin(l.avant_curseur(o, n, fin)))
}

type Suite<'a, R> = std::pin::Pin<Box<dyn std::future::Future<Output = Option<R>> + 'a>>;

fn avec_le_champ<R>(f: impl for<'a> Fn(&'a Lecteur, &'a Objet, Instant) -> Suite<'a, R>) -> Option<R> {
    let fenetre = super::bureau()?.fenetre().filter(|f| f.pid != 0)?;
    let fin = Instant::now() + LECTURE;
    let mut garde = LECTEUR.lock().unwrap_or_else(|e| e.into_inner());
    if garde.as_ref().is_none_or(|l| l.bus.is_closed()) {
        *garde = Some(pollster::block_on(Lecteur::ouvrir())?);
    }
    let l = garde.as_mut()?;
    let objet = pollster::block_on(l.champ_actif(fenetre.id, fenetre.pid, fin));
    l.dernier = objet.clone().map(|o| (fenetre.id, o));
    pollster::block_on(f(l, &objet?, fin))
}

impl Lecteur {
    async fn ouvrir() -> Option<Self> {
        let session = zbus::connection::Builder::session().method_timeout(Duration::from_secs(2)).build().await.ok()?;
        let r = session.call_method(Some("org.a11y.Bus"), "/org/a11y/bus", Some("org.a11y.Bus"), "GetAddress", &()).await.ok()?;
        let adresse: String = r.body().deserialize().ok()?;
        let bus = zbus::connection::Builder::address(adresse.as_str()).method_timeout(APPEL).build().await.ok()?;
        Some(Self { bus, dernier: None })
    }

    async fn appel<B, R>(&self, o: &Objet, interface: &str, methode: &str, corps: &B, fin: Instant) -> Option<R>
    where
        B: zbus::export::serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> Deserialize<'d> + Type,
    {
        if Instant::now() >= fin {
            return None;
        }
        let r = self.bus.call_method(Some(o.0.as_str()), o.1.as_ref(), Some(interface), methode, corps).await.ok()?;
        r.body().deserialize().ok()
    }

    async fn etats(&self, o: &Objet, fin: Instant) -> Option<Etats> {
        let v: Vec<u32> = self.appel(o, ACCESSIBLE, "GetState", &(), fin).await?;
        Some(Etats(v.iter().take(2).enumerate().fold(0, |m, (i, x)| m | u64::from(*x) << (32 * i))))
    }

    async fn enfants(&self, o: &Objet, fin: Instant) -> Option<Vec<Objet>> {
        self.appel(o, ACCESSIBLE, "GetChildren", &(), fin).await
    }

    async fn pid(&self, nom: &str) -> Option<u32> {
        let bus = Some("org.freedesktop.DBus");
        let r = self.bus.call_method(bus, "/org/freedesktop/DBus", bus, "GetConnectionUnixProcessID", &(nom,)).await.ok()?;
        r.body().deserialize().ok()
    }

    /// Champ qui a le focus dans la fenêtre au premier plan du processus `pid`.
    async fn champ_actif(&self, fenetre: u64, pid: u32, fin: Instant) -> Option<Objet> {
        if let Some((_, o)) = self.dernier.as_ref().filter(|(f, _)| *f == fenetre) {
            if self.etats(o, fin).await.is_some_and(|e| e.a(FOCUS) && e.a(MODIFIABLE)) {
                return Some(o.clone());
            }
        }
        let racine = ("org.a11y.atspi.Registry".to_owned(), OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").ok()?);
        let mut a_voir: Vec<Objet> = Vec::new();
        for appli in self.enfants(&racine, fin).await? {
            if self.pid(&appli.0).await != Some(pid) {
                continue;
            }
            // Un programme qui ne répond pas ne cache pas les autres.
            for f in self.enfants(&appli, fin).await.unwrap_or_default() {
                if self.etats(&f, fin).await.is_some_and(|e| e.a(ACTIF)) {
                    a_voir.push(f);
                }
            }
        }
        // Deux fenêtres actives pour un même programme : on ne sait pas laquelle est visée.
        if a_voir.len() != 1 {
            return None;
        }
        let mut trouve = None;
        while let Some(o) = a_voir.pop() {
            // À l'échéance, un champ déjà trouvé pourrait n'être que l'enveloppe du vrai : refus.
            let e = self.etats(&o, fin).await?;
            if e.a(FOCUS) {
                // Une page a le focus en même temps que son champ : le plus profond l'emporte.
                trouve = Some(o.clone());
                a_voir.clear();
            } else if !e.a(VISIBLE) && !e.a(ACTIF) {
                continue;
            }
            a_voir.extend(self.enfants(&o, fin).await?.into_iter().rev());
        }
        trouve
    }

    async fn mot_de_passe(&self, o: &Objet, fin: Instant) -> Option<bool> {
        let role: u32 = self.appel(o, ACCESSIBLE, "GetRole", &(), fin).await?;
        let e = self.etats(o, fin).await?;
        // Le focus a pu passer ailleurs depuis la recherche : ce champ n'est plus le bon.
        if e.a(FOCUS) { nature(role, e.a(MODIFIABLE)) } else { None }
    }

    async fn avant_curseur(&self, o: &Objet, n: usize, fin: Instant) -> Option<(String, bool)> {
        let role: u32 = self.appel(o, ACCESSIBLE, "GetRole", &(), fin).await?;
        if role == TERMINAL || self.mot_de_passe(o, fin).await? {
            return None;
        }
        let selections: i32 = self.appel(o, TEXTE, "GetNSelections", &(), fin).await?;
        let (place, selection) = match selections {
            0 => (self.curseur(o, fin).await?, false),
            1 => {
                let (a, b): (i32, i32) = self.appel(o, TEXTE, "GetSelection", &(0i32,), fin).await?;
                if a == b { (self.curseur(o, fin).await?, false) } else { (a.min(b), true) }
            }
            // Plusieurs : place du curseur inconnue.
            _ => return None,
        };
        let debut = place.saturating_sub(i32::try_from(n).unwrap_or(i32::MAX)).max(0);
        let texte: String = self.appel(o, TEXTE, "GetText", &(debut, place), fin).await?;
        let toujours_la = self.etats(o, fin).await?.a(FOCUS);
        (toujours_la && place >= 0 && lisible(&texte, (place - debut) as usize)).then_some((texte, selection))
    }

    async fn curseur(&self, o: &Objet, fin: Instant) -> Option<i32> {
        let v: OwnedVariant = self.appel(o, "org.freedesktop.DBus.Properties", "Get", &(TEXTE, "CaretOffset"), fin).await?;
        i32::try_from(v).ok().filter(|p| *p >= 0)
    }
}

fn nature(role: u32, modifiable: bool) -> Option<bool> {
    if role == MOT_DE_PASSE {
        return Some(true);
    }
    modifiable.then_some(false)
}

/// U+FFFC tient la place d'un autre objet (paragraphe, image) dont le texte n'est pas là : ce qui
/// précède le curseur n'est alors pas connu.
fn lisible(texte: &str, attendus: usize) -> bool {
    !texte.contains('\u{fffc}') && texte.chars().count() == attendus
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nature_du_champ() {
        assert_eq!(nature(MOT_DE_PASSE, true), Some(true));
        assert_eq!(nature(MOT_DE_PASSE, false), Some(true));
        assert_eq!(nature(61, true), Some(false));
        assert_eq!(nature(61, false), None, "pas un champ où écrire : inconnu");
    }

    #[test]
    fn etats_sur_deux_mots() {
        let e = Etats(1 << FOCUS | 1 << MODIFIABLE | 1 << 33);
        assert!(e.a(FOCUS) && e.a(MODIFIABLE) && e.a(33) && !e.a(ACTIF));
    }

    #[test]
    fn texte_incomplet_refuse() {
        assert!(lisible("été", 3));
        assert!(!lisible("ét", 3));
        assert!(!lisible("a\u{fffc}b", 3));
        assert!(lisible("", 0));
    }
}
