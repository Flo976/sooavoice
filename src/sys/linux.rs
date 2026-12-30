//! Services propres à Linux.

pub use super::unix::{fichiers, secret};

pub mod champ {
    use crate::reecriture::Champ;

    /// `focus` ne sert qu'à Windows : ici, le système donne lui-même le champ qui a le focus.
    pub fn mot_de_passe(_focus: isize) -> Option<bool> {
        sooavoice_linux::champ::mot_de_passe()
    }

    pub fn lire(n: usize) -> Option<Champ> {
        sooavoice_linux::champ::avant_curseur(n).map(|(texte, selection)| Champ::AvantCurseur { texte, selection })
    }
}

pub mod dossiers {
    use anyhow::{Context, Result};
    use std::path::{Path, PathBuf};

    /// `$XDG_CONFIG_HOME`, sinon `~/.config`.
    pub fn itinerant() -> Result<PathBuf> {
        xdg("XDG_CONFIG_HOME", ".config")
    }

    /// `$XDG_DATA_HOME`, sinon `~/.local/share`.
    pub fn local() -> Result<PathBuf> {
        xdg("XDG_DATA_HOME", ".local/share")
    }

    /// La norme XDG fait ignorer un chemin relatif.
    fn xdg(var: &str, repli: &str) -> Result<PathBuf> {
        if let Some(p) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
            return Ok(p);
        }
        Ok(maison().with_context(|| format!("ni {var} ni HOME ne sont définis"))?.join(repli))
    }

    fn maison() -> Option<PathBuf> {
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
    }

    pub fn itinerant_ou_courant() -> PathBuf {
        itinerant().unwrap_or_else(|_| PathBuf::from("."))
    }

    pub fn local_ou_courant() -> PathBuf {
        local().unwrap_or_else(|_| PathBuf::from("."))
    }

    /// Dossier « Documents » choisi dans le bureau, sinon `~/Documents`.
    pub fn documents() -> PathBuf {
        let maison = maison().unwrap_or_default();
        itinerant()
            .ok()
            .and_then(|d| std::fs::read_to_string(d.join("user-dirs.dirs")).ok())
            .and_then(|t| documents_choisis(&t, &maison))
            .unwrap_or_else(|| maison.join("Documents"))
    }

    /// Ligne `XDG_DOCUMENTS_DIR="$HOME/Documents"` de `user-dirs.dirs` : un chemin absolu, ou sous
    /// `$HOME`. Le dossier personnel lui-même veut dire « pas de dossier Documents ».
    pub(super) fn documents_choisis(texte: &str, maison: &Path) -> Option<PathBuf> {
        let v = texte.lines().rev().find_map(|l| l.trim().strip_prefix("XDG_DOCUMENTS_DIR="))?;
        let mut clair = String::new();
        let mut lettres = v.trim().strip_prefix('"')?.strip_suffix('"')?.chars();
        while let Some(c) = lettres.next() {
            clair.push(if c == '\\' { lettres.next()? } else { c });
        }
        let chemin = match clair.strip_prefix("$HOME") {
            Some(r) if r.is_empty() || r.starts_with('/') => maison.join(r.trim_start_matches('/')),
            Some(_) => return None,
            None => PathBuf::from(clair),
        };
        // Comparés par éléments : « /home/a/ » vaut « /home/a ».
        (chemin.is_absolute() && chemin.components().ne(maison.components())).then_some(chemin)
    }
}

pub mod trousseau {
    //! Clé gardée par le Secret Service : GNOME Keyring, KWallet.

    use super::secret::Cle;
    use anyhow::{Context, Result, anyhow};
    use secret_service::blocking::SecretService;
    use secret_service::{EncryptionType, Error};
    use std::collections::HashMap;

    const NOM: &str = "Sooavoice : clé des secrets de ce compte";
    /// Trousseau en mémoire, perdu à la fin de la session.
    const EPHEMERE: &str = "/org/freedesktop/secrets/collection/session/";

    fn attributs() -> HashMap<&'static str, &'static str> {
        HashMap::from([("application", "sooavoice"), ("usage", "cle-v1")])
    }

    fn ouvrir() -> Result<SecretService<'static>> {
        SecretService::connect(EncryptionType::Dh).map_err(clair)
    }

    /// La clé de Sooavoice ; None si elle n'a jamais été créée. Peut demander le mot de passe du trousseau.
    pub fn lire() -> Result<Option<Cle>> {
        let service = ouvrir()?;
        let r = service.search_items(attributs()).map_err(clair)?;
        let mut trouvees = Vec::new();
        for (verrouillee, i) in r.locked.iter().map(|i| (true, i)).chain(r.unlocked.iter().map(|i| (false, i))) {
            if i.item_path.as_str().starts_with(EPHEMERE) {
                continue;
            }
            if verrouillee {
                i.unlock().map_err(clair)?;
            }
            let chemin = i.item_path.to_string();
            trouvees.push(((i.get_created().map_err(clair)?, chemin.len(), chemin), i));
        }
        // Deux premiers lancements en même temps ont pu en créer deux : tous gardent la plus ancienne.
        trouvees.sort_by(|a, b| a.0.cmp(&b.0));
        let Some((_, i)) = trouvees.first() else { return Ok(None) };
        let c = i.get_secret().map_err(clair)?;
        Ok(Some(c.as_slice().try_into().context("la clé de Sooavoice dans le trousseau est abîmée")?))
    }

    /// Ajoute cette clé au trousseau. Rend celle à employer : un autre lancement a pu passer devant.
    pub fn creer(cle: &Cle) -> Result<Cle> {
        {
            let service = ouvrir()?;
            let trousseau = match service.get_default_collection() {
                Err(Error::NoResult) => service.create_collection("Sooavoice", "default"),
                r => r,
            }
            .map_err(clair)?;
            if trousseau.is_locked().map_err(clair)? {
                trousseau.unlock().map_err(clair)?;
            }
            trousseau.create_item(NOM, attributs(), cle, false, "application/octet-stream").map_err(clair)?;
        }
        lire()?.context("le trousseau n'a pas gardé la clé")
    }

    fn clair(e: Error) -> anyhow::Error {
        let t = e.to_string();
        match e {
            Error::Prompt => anyhow!("l'ouverture du trousseau a été refusée"),
            Error::Unavailable => anyhow!("aucun trousseau sur ce poste (GNOME Keyring ou KWallet)"),
            // Ni service, ni même session de bureau.
            _ if ["ServiceUnknown", "NameHasNoOwner", "failed to connect"].iter().any(|m| t.contains(m)) => {
                tracing::debug!("trousseau : {t}");
                anyhow!("aucun trousseau sur ce poste (GNOME Keyring ou KWallet)")
            }
            _ => anyhow!("trousseau : {t}"),
        }
    }
}

pub mod son {
    //! Extraits courts, par la sortie par défaut.

    use anyhow::{Context, Result, anyhow, bail};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    /// Lecture en cours : lâcher cet émetteur l'arrête.
    static EN_COURS: Mutex<Option<Sender<()>>> = Mutex::new(None);
    /// Ouverture de la sortie.
    const DELAI: Duration = Duration::from_secs(5);
    /// Ce qui reste dans la sortie quand le dernier échantillon lui est donné.
    const RESTE: Duration = Duration::from_millis(400);

    /// Joue ce WAV en arrière-plan, à la place du précédent. Erreur : rien n'est joué.
    pub fn jouer_wav(octets: Vec<u8>) -> Result<()> {
        arreter();
        let (sons, frequence) = decoder(octets)?;
        let (vers_moi, pret) = channel();
        let (marche, arret) = channel();
        std::thread::Builder::new()
            .name("sv-extrait".into())
            .spawn(move || jouer(sons, frequence, &vers_moi, &arret))
            .context("fil de la lecture")?;
        pret.recv_timeout(DELAI).map_err(|_| anyhow!("la sortie audio ne répond pas"))??;
        *EN_COURS.lock().unwrap_or_else(|e| e.into_inner()) = Some(marche);
        Ok(())
    }

    pub fn arreter() {
        *EN_COURS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Une seule voie, entre -1 et 1.
    pub(super) fn decoder(octets: Vec<u8>) -> Result<(Vec<f32>, u32)> {
        let mut r = hound::WavReader::new(std::io::Cursor::new(octets)).context("extrait illisible")?;
        let f = r.spec();
        let echantillons: Vec<f32> = match f.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>(),
            hound::SampleFormat::Int => {
                let max = (1i64 << (f.bits_per_sample - 1)) as f32;
                r.samples::<i32>().map(|s| s.map(|s| s as f32 / max)).collect()
            }
        }
        .context("extrait illisible")?;
        let voies = f.channels.max(1) as usize;
        Ok((echantillons.chunks(voies).map(|t| t.iter().sum::<f32>() / t.len() as f32).collect(), f.sample_rate))
    }

    /// Tient le flux jusqu'à la fin de l'extrait, ou jusqu'à ce que l'autre bout d'`arret` soit lâché.
    fn jouer(sons: Vec<f32>, frequence: u32, pret: &Sender<Result<()>>, arret: &Receiver<()>) {
        let (fini, fin) = channel();
        let flux = match ouvrir(sons.into(), frequence, &fini) {
            Ok(f) => f,
            Err(e) => {
                let _ = pret.send(Err(e));
                return;
            }
        };
        if pret.send(Ok(())).is_err() {
            return;
        }
        let mut reste = None;
        loop {
            match arret.recv_timeout(Duration::from_millis(50)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                _ => break,
            }
            if reste.is_none() && fin.try_recv().is_ok() {
                reste = Some(std::time::Instant::now());
            }
            if reste.is_some_and(|t| t.elapsed() > RESTE) {
                break;
            }
        }
        drop(flux);
    }

    fn ouvrir(sons: std::sync::Arc<[f32]>, frequence: u32, fini: &Sender<()>) -> Result<cpal::Stream> {
        let sortie = crate::audio::hote().default_output_device().context("aucune sortie audio")?;
        let defaut = sortie.default_output_config().context("réglages de la sortie audio")?.config();
        // Au format de l'extrait si la sortie l'accepte (PulseAudio et PipeWire convertissent eux-mêmes),
        // sinon au sien.
        let mut echec = None;
        for (voies, hz) in [(1, frequence), (defaut.channels, defaut.sample_rate)] {
            for tampon in [cpal::BufferSize::Fixed(hz / 50), cpal::BufferSize::Default] {
                let config = cpal::StreamConfig { channels: voies, sample_rate: hz, buffer_size: tampon };
                match flux(&sortie, config, sons.clone(), frequence, fini.clone()) {
                    Ok(f) => return Ok(f),
                    Err(e) => echec = Some(e),
                }
            }
        }
        bail!("sortie audio : {}", echec.map(|e| e.to_string()).unwrap_or_default())
    }

    fn flux(sortie: &cpal::Device, config: cpal::StreamConfig, sons: std::sync::Arc<[f32]>, frequence: u32, fini: Sender<()>) -> Result<cpal::Stream, cpal::Error> {
        let (voies, pas) = (config.channels.max(1) as usize, frequence as f64 / config.sample_rate as f64);
        let mut place = 0f64;
        let fini_aussi = fini.clone();
        let f = sortie.build_output_stream::<f32, _, _>(
            config,
            move |bloc: &mut [f32], _| {
                for trame in bloc.chunks_mut(voies) {
                    trame.fill(a_la_place(&sons, place));
                    place += pas;
                }
                if place >= sons.len() as f64 {
                    let _ = fini.send(());
                }
            },
            move |e| {
                // Le flux continue malgré ces trois-là.
                if !matches!(e.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged) {
                    tracing::warn!("lecture d'un extrait : {e}");
                    let _ = fini_aussi.send(());
                }
            },
            None,
        )?;
        f.play()?;
        Ok(f)
    }

    /// Valeur entre deux échantillons ; silence après la fin.
    pub(super) fn a_la_place(sons: &[f32], place: f64) -> f32 {
        let (i, part) = (place as usize, place.fract() as f32);
        let a = sons.get(i).copied().unwrap_or(0.0);
        a + (sons.get(i + 1).copied().unwrap_or(0.0) - a) * part
    }
}

pub mod bureau {
    //! Dialogues GTK. Ils ne s'affichent que sur le fil de l'interface, celui qui a démarré GTK.

    use super::super::unix::bureau as commun;
    pub use commun::{identite_application, nom_machine, ouvrir, preparer_console, preparer_fil_principal};
    use gtk::prelude::*;
    use gtk::{gio, glib};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use std::time::{Duration, Instant};

    /// Toujours écrite aussi sur la sortie d'erreur.
    pub fn erreur_fatale(message: &str) {
        commun::erreur_fatale(message);
        let m = message.to_string();
        if let Err(e) = a_l_ecran(move || message_gtk(gtk::MessageType::Error, gtk::ButtonsType::Close, &m)) {
            eprintln!("Message non affiché : {e}");
        }
    }

    /// L'application s'arrête de toute façon : plus personne ne répondra.
    static ARRET: AtomicBool = AtomicBool::new(false);

    /// Répond « Non » à la question affichée et à toutes les suivantes. De n'importe quel fil. Une question
    /// occupe le fil de l'interface : sans cela, la fin de session attendrait une réponse.
    pub fn refuser_les_questions() {
        ARRET.store(true, Ordering::SeqCst);
    }

    /// Question oui ou non. Impossible à afficher, ou fermée sans répondre : refus.
    pub fn confirmer(texte: &str) -> bool {
        let t = texte.to_string();
        match a_l_ecran(move || message_gtk(gtk::MessageType::Warning, gtk::ButtonsType::None, &t)) {
            Ok(r) => r == gtk::ResponseType::Yes,
            Err(e) => {
                tracing::warn!("question non posée : {e} ({texte})");
                false
            }
        }
    }

    /// None : annulé, ou impossible. À appeler hors du fil de l'interface, qui doit tourner.
    pub fn choisir_dossier(_proprietaire: isize, depart: &Path) -> Option<PathBuf> {
        thread_local! {
            static OUVERT: glib::WeakRef<gtk::FileChooserDialog> = glib::WeakRef::new();
        }
        let depart = depart.to_path_buf();
        let (tx, rx) = mpsc::channel();
        // Montré sans l'attendre là-bas : une boucle imbriquée (`run`) arrêterait celle de tao, donc les
        // raccourcis, la réunion en cours et « quitter », jusqu'à la réponse.
        let montre = a_l_ecran(move || {
            if let Some(d) = OUVERT.with(|o| o.upgrade()) {
                return d.present();
            }
            let d = gtk::FileChooserDialog::with_buttons(
                Some("Dossier des réunions"),
                None::<&gtk::Window>,
                gtk::FileChooserAction::SelectFolder,
                &[("Annuler", gtk::ResponseType::Cancel), ("Choisir", gtk::ResponseType::Accept)],
            );
            d.set_default_response(gtk::ResponseType::Accept);
            d.set_local_only(true);
            d.set_create_folders(true);
            d.set_current_folder(&depart);
            d.connect_response(move |d, r| {
                let _ = tx.send((r == gtk::ResponseType::Accept).then(|| d.filename()).flatten());
                // SAFETY : plus rien n'emploie ce dialogue ; sans cela, GTK le garderait, caché.
                unsafe { d.destroy() };
            });
            OUVERT.with(|o| o.set(Some(&d)));
            devant(&d);
            d.present();
        });
        match montre {
            // Dialogue déjà ouvert, ou disparu sans réponse : rien n'est choisi ici.
            Ok(()) => rx.recv().ok().flatten(),
            Err(e) => {
                tracing::warn!("choix d'un dossier : {e}");
                None
            }
        }
    }

    fn message_gtk(genre: gtk::MessageType, boutons: gtk::ButtonsType, texte: &str) -> gtk::ResponseType {
        let d = gtk::MessageDialog::new(None::<&gtk::Window>, gtk::DialogFlags::empty(), genre, boutons, texte);
        d.set_title("Sooavoice");
        if boutons == gtk::ButtonsType::None {
            // « Non » par défaut : fermer ou valider sans lire ne confirme rien.
            d.add_buttons(&[("Non", gtk::ResponseType::No), ("Oui", gtk::ResponseType::Yes)]);
            d.set_default_response(gtk::ResponseType::No);
            let q = d.clone();
            let veille = glib::timeout_add_local(Duration::from_millis(100), move || {
                if ARRET.load(Ordering::SeqCst) {
                    q.response(gtk::ResponseType::No);
                }
                glib::ControlFlow::Continue
            });
            let r = montrer(&d);
            veille.remove();
            return r;
        }
        montrer(&d)
    }

    fn devant(d: &impl IsA<gtk::Window>) {
        d.set_keep_above(true);
        d.set_position(gtk::WindowPosition::Center);
    }

    fn montrer(d: &impl IsA<gtk::Dialog>) -> gtk::ResponseType {
        struct Fermer<'a>(&'a gtk::Dialog);
        impl Drop for Fermer<'_> {
            fn drop(&mut self) {
                self.0.hide();
            }
        }
        let d = d.upcast_ref::<gtk::Dialog>();
        devant(d);
        let _fermer = Fermer(d);
        d.run()
    }

    /// Exécute `f` sur le fil de l'interface et attend sa réponse. Avant le démarrage de l'interface, le
    /// fil principal peut démarrer GTK lui-même.
    fn a_l_ecran<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> Result<R, String> {
        /// L'interface doit commencer à répondre dans ce délai ; ensuite, l'utilisateur prend son temps.
        const DELAI: Duration = Duration::from_secs(10);
        if gtk::is_initialized_main_thread() {
            return Ok(f());
        }
        if gtk::is_initialized() {
            let (tx, rx) = mpsc::channel();
            // Pris par le premier des deux : l'interface qui commence, ou ce fil qui renonce.
            let pris = Arc::new(AtomicBool::new(false));
            let p = pris.clone();
            // Pas `invoke`, qui peut exécuter `f` sur ce fil-ci.
            glib::idle_add_once(move || {
                if !p.swap(true, Ordering::SeqCst) {
                    let _ = tx.send(f());
                }
            });
            return match rx.recv_timeout(DELAI) {
                Ok(r) => Ok(r),
                Err(_) if !pris.swap(true, Ordering::SeqCst) => Err("l'interface ne répond pas".into()),
                Err(_) => rx.recv().map_err(|_| "le dialogue s'est arrêté".into()),
            };
        }
        // SAFETY : simple lecture de deux numéros.
        if unsafe { libc::gettid() != libc::getpid() } {
            return Err("l'interface n'est pas démarrée".into());
        }
        gtk::init().map_err(|_| "aucun écran".to_string())?;
        let r = f();
        // Sans boucle derrière nous, la fenêtre fermée resterait à l'écran.
        while gtk::events_pending() {
            gtk::main_iteration();
        }
        Ok(r)
    }

    /// Réglage de GTK, lisible sur le fil de l'interface seulement.
    pub fn delai_double_clic() -> Duration {
        gtk::is_initialized_main_thread()
            .then(gtk::Settings::default)
            .flatten()
            .map(|s| s.property::<i32>("gtk-double-click-time"))
            .and_then(|ms| u64::try_from(ms).ok())
            .map_or(Duration::from_millis(500), Duration::from_millis)
    }

    /// Relu au plus toutes les cinq secondes : l'interface le demande à chaque dessin.
    pub fn prefere_sombre() -> bool {
        const FRAIS: Duration = Duration::from_secs(5);
        static DERNIER: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
        let mut d = DERNIER.lock().unwrap_or_else(|e| e.into_inner());
        match *d {
            Some((t, v)) if t.elapsed() < FRAIS => v,
            _ => {
                let v = sombre(selon_le_portail(), reglage("color-scheme").as_deref(), reglage("gtk-theme").as_deref());
                *d = Some((Instant::now(), v));
                v
            }
        }
    }

    /// `portail` : 1 sombre, 2 clair, 0 sans préférence. Puis les réglages de GNOME, que Cinnamon, MATE et
    /// Xfce ne tiennent pas tous à jour.
    pub(super) fn sombre(portail: Option<u32>, preference: Option<&str>, theme: Option<&str>) -> bool {
        match (portail, preference) {
            (Some(1), _) => true,
            (Some(2), _) => false,
            (_, Some("prefer-dark")) => true,
            (_, Some("prefer-light")) => false,
            _ => theme.is_some_and(|t| t.to_lowercase().contains("dark")),
        }
    }

    /// Préférence commune à GNOME, KDE et aux autres, lue sur un autre fil : le portail est lent à
    /// l'ouverture de la session, et l'interface dessine. Seule la première lecture est attendue, un peu.
    /// Un échec garde la dernière réponse, et le portail est laissé tranquille un moment.
    fn selon_le_portail() -> Option<u32> {
        #[derive(Default)]
        struct Etat {
            valeur: Option<u32>,
            en_cours: bool,
            pas_avant: Option<Instant>,
        }
        static ETAT: Mutex<Etat> = Mutex::new(Etat { valeur: None, en_cours: false, pas_avant: None });
        static LU: Condvar = Condvar::new();
        let verrou = || ETAT.lock().unwrap_or_else(|e| e.into_inner());
        let mut e = verrou();
        let premiere = e.pas_avant.is_none() && !e.en_cours;
        if !e.en_cours && e.pas_avant.is_none_or(|t| Instant::now() >= t) {
            let lire = move || {
                let v = lire_le_portail();
                let mut e = verrou();
                e.en_cours = false;
                e.valeur = v.or(e.valeur);
                e.pas_avant = Some(Instant::now() + if v.is_some() { Duration::ZERO } else { Duration::from_secs(30) });
                LU.notify_all();
            };
            e.en_cours = std::thread::Builder::new().name("sv-theme".into()).spawn(lire).is_ok();
        }
        if premiere {
            e = LU.wait_timeout_while(e, Duration::from_millis(300), |e| e.en_cours).unwrap_or_else(|p| p.into_inner()).0;
        }
        e.valeur
    }

    fn lire_le_portail() -> Option<u32> {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let r = bus.call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "Read",
            Some(&("org.freedesktop.appearance", "color-scheme").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        );
        match r {
            // Une valeur dans une ou deux enveloppes, selon le portail.
            Ok(v) => {
                let mut v = v.try_child_value(0)?;
                while let Some(dedans) = v.as_variant() {
                    v = dedans;
                }
                v.get::<u32>()
            }
            Err(e) => {
                tracing::debug!("thème du portail : {e}");
                None
            }
        }
    }

    /// Un réglage de GNOME ; None s'il n'existe pas ici (le lire quand même arrêterait le programme).
    fn reglage(cle: &str) -> Option<String> {
        const ENSEMBLE: &str = "org.gnome.desktop.interface";
        gio::SettingsSchemaSource::default()?.lookup(ENSEMBLE, true)?.has_key(cle).then(|| gio::Settings::new(ENSEMBLE).string(cle).to_string())
    }
}

pub mod processus {
    pub use super::super::unix::processus::*;

    /// Mémoire vive libre, en Mio ; 0 si elle est illisible.
    pub fn ram_libre() -> u64 {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse::<u64>().ok()))
            .map_or(0, |kio| kio >> 10)
    }
}

pub mod textes {
    pub const CODE: &str = "linux";
    pub const SYSTEME: &str = "Linux";
    pub const COLLER: &str = "Ctrl+V";
    pub const ACTION_COLLER: &str = "coller (Ctrl+V)";
    pub const AIDE_MICRO: &str = "Le micro par défaut suit les réglages du son de votre bureau.";
    pub const MICRO_DEFAUT: &str = "par défaut du système";
    pub const DEMARRER: &str = "Démarrer à l'ouverture de la session";
    pub const DEMARRAGE: &str = "Démarrage à l'ouverture de la session";
    pub const THEME_DU_SYSTEME: &str = "Comme le système";
    pub const AJOUTER_UNE_TOUCHE: &str = "Ajoutez Ctrl, Alt ou Super.";
    pub const TOUCHE_ENFONCEE: &str = "touche Ctrl, Alt, Maj ou Super enfoncée";
    pub const ECRAN_VERROUILLE: &str = "écran verrouillé";
    pub const FRAPPE_REFUSEE: &str = "le système a refusé la frappe";
    pub const AUTRE_COMPTE: &str = "autre compte, ou trousseau changé ?";
    pub const DOCUMENTS: &str = "Documents";
    pub const SANS_NAVIGATEUR: &str = "La grande fenêtre ne peut pas s'ouvrir sur ce poste. Les réglages sont dans config.toml.";
}

#[cfg(test)]
mod essais {
    use crate::supervisor::essais::{attendre, mon_role, role};
    use super::*;
    use crate::sys::secret::Usage;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    #[test]
    fn dossier_documents_du_bureau() {
        let m = Path::new("/home/a");
        let lu = |t: &str| dossiers::documents_choisis(t, m);
        assert_eq!(lu("# commentaire\nXDG_DOWNLOAD_DIR=\"$HOME/T\"\nXDG_DOCUMENTS_DIR=\"$HOME/Mes documents\"\n"), Some(PathBuf::from("/home/a/Mes documents")));
        assert_eq!(lu("XDG_DOCUMENTS_DIR=\"/data/d\\\"oc\""), Some(PathBuf::from("/data/d\"oc")));
        for sans in ["", "XDG_DOCUMENTS_DIR=\"$HOME/\"", "XDG_DOCUMENTS_DIR=\"$HOME\"", "XDG_DOCUMENTS_DIR=\"relatif\"", "XDG_DOCUMENTS_DIR=\"$HOMER/x\"", "XDG_DOCUMENTS_DIR=x"] {
            assert_eq!(lu(sans), None, "{sans}");
        }
    }

    #[test]
    fn theme_sombre_selon_les_reglages() {
        use bureau::sombre;
        assert!(sombre(Some(1), Some("default"), Some("Adwaita")));
        assert!(!sombre(Some(2), Some("prefer-dark"), Some("Yaru-dark")));
        assert!(sombre(Some(0), Some("prefer-dark"), None) && sombre(None, Some("default"), Some("Yaru-dark")));
        assert!(!sombre(None, None, None) && !sombre(Some(0), Some("default"), Some("Adwaita")));
    }

    #[test]
    fn extrait_decode_et_place() {
        let mut o = std::io::Cursor::new(Vec::new());
        let f = hound::WavSpec { channels: 2, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::new(&mut o, f).unwrap();
        for s in [16384i16, 0, -16384, -16384] {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let (s, hz) = son::decoder(o.into_inner()).unwrap();
        assert_eq!((s.as_slice(), hz), (&[0.25, -0.5][..], 16_000));
        assert_eq!([0.0, 0.5, 1.0, 1.5, 9.0].map(|p| son::a_la_place(&s, p)), [0.25, -0.125, -0.5, -0.25, 0.0]);
        assert!(son::decoder(b"pas un son".to_vec()).is_err());
    }

    /// Tient le rôle d'une application sans trousseau, ou d'un autre lancement qui relit un secret.
    #[test]
    fn role_du_trousseau() {
        let f = || PathBuf::from(std::env::var_os("SOOAVOICE_ESSAI_FICHIER").unwrap());
        match mon_role().as_deref() {
            Some("sans trousseau") => match secret::proteger(Usage::Relais, b"clair") {
                Err(e) => std::fs::write(f(), format!("{e:#}")).unwrap(),
                Ok(_) => panic!("protégé sans trousseau"),
            },
            // Le fil de l'interface n'attend pas l'utilisateur, même en demandant plusieurs voix.
            Some("trousseau muet") => {
                secret::fil_de_l_interface();
                let faux = [&b"SVS1"[..], &[0; 40]].concat();
                let t = std::time::Instant::now();
                for _ in 0..20 {
                    let e = format!("{:#}", secret::ouvrir(Usage::Empreintes, &faux).unwrap_err());
                    assert!(e.contains("ne répond pas"), "{e}");
                }
                assert!(secret::proteger(Usage::Empreintes, b"x").is_err());
                assert!(t.elapsed() < std::time::Duration::from_secs(1), "{:?}", t.elapsed());
                // Un autre fil laisse à l'utilisateur le temps de taper son mot de passe.
                let autre = std::thread::spawn(move || secret::ouvrir(Usage::Empreintes, &faux).is_ok());
                std::thread::sleep(std::time::Duration::from_secs(1));
                assert!(!autre.is_finished());
                std::fs::write(f(), "libre").unwrap();
            }
            Some("relire") => assert_eq!(secret::ouvrir(Usage::Empreintes, &std::fs::read(f()).unwrap()).unwrap(), b"entre deux lancements"),
            _ => {}
        }
    }

    fn fichier(nom: &str) -> PathBuf {
        std::env::temp_dir().join(format!("sooavoice-{nom}-{}", std::process::id()))
    }

    #[test]
    fn sans_trousseau_rien_n_est_garde() {
        let f = fichier("sans-trousseau");
        let s = role(module_path!(), "role_du_trousseau", "sans trousseau")
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nulle/part")
            .env("SOOAVOICE_ESSAI_FICHIER", &f)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        let message = std::fs::read_to_string(&f).unwrap_or_default();
        let _ = std::fs::remove_file(&f);
        assert!(s.success() && message.contains("aucun trousseau"), "{message}");
    }

    /// Un service qui accepte la connexion sans jamais répondre, comme un trousseau qui attend son mot
    /// de passe.
    #[test]
    fn trousseau_muet_ne_fige_pas_l_interface() {
        let (f, s) = (fichier("trousseau-muet"), fichier("bus-muet"));
        let _muet = std::os::unix::net::UnixListener::bind(&s).unwrap();
        let r = role(module_path!(), "role_du_trousseau", "trousseau muet")
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", s.display()))
            .env("SOOAVOICE_ESSAI_FICHIER", &f)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        let fini = std::fs::read_to_string(&f).unwrap_or_default();
        let _ = (std::fs::remove_file(&f), std::fs::remove_file(&s));
        assert!(r.success() && fini == "libre");
    }

    /// Avec un vrai trousseau : bac.sh --trousseau.
    #[test]
    fn secret_relu_par_un_autre_lancement() {
        let f = fichier("secret");
        std::fs::write(&f, secret::proteger(Usage::Empreintes, b"entre deux lancements").unwrap()).unwrap();
        let s = role(module_path!(), "role_du_trousseau", "relire").env("SOOAVOICE_ESSAI_FICHIER", &f).stdout(Stdio::null()).status();
        let _ = std::fs::remove_file(&f);
        assert!(s.unwrap().success());
    }

    /// Tient le rôle de l'application devant un dialogue, ce fil étant celui de l'interface.
    #[test]
    fn role_du_dialogue() {
        let Some(r) = mon_role().filter(|r| r.starts_with("dialogue ")) else { return };
        let depart = PathBuf::from(std::env::var_os("SOOAVOICE_ESSAI_DEPART").unwrap());
        gtk::init().unwrap();
        let reponse = match r.as_str() {
            "dialogue question" => bureau::confirmer("Quitter quand même ?").to_string(),
            "dialogue erreur" => {
                bureau::erreur_fatale("Sooavoice n'a pas pu démarrer");
                "vu".into()
            }
            // Comme dans l'application : demandé d'un autre fil, l'interface tournant ici.
            _ => {
                let t = std::thread::spawn(move || format!("{:?}", bureau::choisir_dossier(0, &depart)));
                while !t.is_finished() {
                    gtk::main_iteration_do(false);
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                t.join().unwrap()
            }
        };
        std::fs::write(std::env::var_os("SOOAVOICE_ESSAI_FICHIER").unwrap(), reponse).unwrap();
    }

    /// Vrais dialogues, vraies touches : bac.sh, avec openbox et xdotool.
    #[test]
    #[ignore = "demande un écran, openbox et xdotool"]
    fn dialogues_a_l_ecran() {
        let mut bureau = Command::new("openbox").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let depart = fichier("depart");
        std::fs::create_dir_all(&depart).unwrap();
        let choisi = format!("Some({depart:?})");
        for (quoi, titre, touches, attendu) in [
            ("dialogue question", "Sooavoice", &["Return"][..], "false"),
            ("dialogue question", "Sooavoice", &["Escape"], "false"),
            ("dialogue question", "Sooavoice", &["Tab", "space"], "true"),
            ("dialogue erreur", "Sooavoice", &["Escape"], "vu"),
            ("dialogue dossier", "Dossier des réunions", &["Escape"], "None"),
            ("dialogue dossier", "Dossier des réunions", &["clic"], &choisi),
        ] {
            let f = fichier("dialogue");
            let _ = std::fs::remove_file(&f);
            let mut p = role(module_path!(), "role_du_dialogue", quoi)
                .env("SOOAVOICE_ESSAI_FICHIER", &f)
                .env("SOOAVOICE_ESSAI_DEPART", &depart)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let xdotool = |a: &[&str]| Command::new("xdotool").args(a).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success();
            attendre("le dialogue", || xdotool(&["search", "--onlyvisible", "--name", titre, "windowactivate", "--sync"]));
            std::thread::sleep(std::time::Duration::from_millis(300));
            for t in touches {
                if *t == "clic" {
                    // Aucune touche ne valide un dossier déjà ouvert : clic sur « Choisir », en bas à droite.
                    assert!(xdotool(&["search", "--onlyvisible", "--name", titre, "windowsize", "--sync", "700", "500", "mousemove", "--window", "%1", "655", "480", "click", "1"]));
                } else {
                    assert!(xdotool(&["key", t]));
                }
            }
            attendre("la réponse", || p.try_wait().unwrap().is_some());
            assert_eq!(std::fs::read_to_string(&f).unwrap_or_default(), attendu, "{quoi} {touches:?}");
            let _ = std::fs::remove_file(&f);
        }
        std::fs::remove_dir_all(&depart).unwrap();
        bureau.kill().unwrap();
        bureau.wait().unwrap();
    }

    /// Un son de 440 Hz joué, puis enregistré à la sortie fictive : bac.sh --son.
    #[test]
    #[ignore = "demande la sortie fictive de bac.sh --son"]
    fn extrait_entendu_puis_arrete() {
        let enregistrer = |secondes: &str| {
            Command::new("timeout").args([secondes, "parec", "--device=bac.monitor", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=20"]).stdout(Stdio::piped()).spawn().unwrap()
        };
        let amplitude = |p: std::process::Child| {
            let o = p.wait_with_output().unwrap().stdout;
            let s: Vec<f64> = o.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.0).collect();
            assert!(s.len() > 8_000, "{} échantillons", s.len());
            // Amplitude à 440 Hz de la meilleure demi-seconde.
            s.chunks_exact(8_000)
                .map(|b| {
                    let w = std::f64::consts::TAU * 440.0 / 16_000.0;
                    let (c, d) = b.iter().enumerate().fold((0.0, 0.0), |(c, d), (i, x)| (c + x * (w * i as f64).cos(), d + x * (w * i as f64).sin()));
                    c.hypot(d) * 2.0 / b.len() as f64
                })
                .fold(0.0, f64::max)
        };
        let mut o = std::io::Cursor::new(Vec::new());
        let f = hound::WavSpec { channels: 1, sample_rate: 16_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::new(&mut o, f).unwrap();
        for i in 0..16_000 * 8 {
            w.write_sample((0.1 * 32767.0 * (std::f64::consts::TAU * 440.0 * i as f64 / 16_000.0).sin()) as i16).unwrap();
        }
        w.finalize().unwrap();
        let p = enregistrer("4");
        son::jouer_wav(o.into_inner()).unwrap();
        let joue = amplitude(p);
        son::arreter();
        std::thread::sleep(std::time::Duration::from_millis(500));
        let arrete = amplitude(enregistrer("4"));
        println!("amplitude jouée {joue:.3}, après l'arrêt {arrete:.4}");
        assert!((joue - 0.1).abs() < 0.01 && arrete < 0.001);
    }
}
