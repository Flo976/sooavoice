//! sooavoice-relais : relais Linux de Sooavoice.
//!
//! Tourne dans la session graphique de l'utilisateur (service systemd --user). Le PC fixe Windows,
//! quand le curseur Synergy est sur cette machine, lui envoie chaque phrase dictée ; le relais la
//! tape au curseur local (X11 : xdotool / XTEST ; Wayland : portail RemoteDesktop), ou la laisse dans le presse-papiers quand ce
//! n'est pas sûr (terminal, bureau à distance, écran verrouillé). Aucun modèle, aucun micro.
//!
//! Commandes :
//!   sooavoice-relais [servir] [--dry-run] [--bind IP]… [--port N] [--log-texte]
//!   sooavoice-relais appairer <CODE> [--ecran NOM]
//!   sooavoice-relais etat
//!   sooavoice-relais essai-frappe        (tape une phrase d'essai dans la fenêtre active après 3 s)
//!   sooavoice-relais oublier             (efface tous les appairages)

#[cfg(target_os = "linux")]
mod identity;
#[cfg(target_os = "linux")]
mod inject;
#[cfg(target_os = "linux")]
mod netif;
#[cfg(target_os = "linux")]
mod store;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("sooavoice-relais ne fonctionne que sous Linux (le PC Windows utilise sooavoice.exe).");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(unix_main::run());
}

/// Journal sur la sortie d'erreur (récupéré par journald sous systemd).
#[cfg(target_os = "linux")]
#[macro_export]
macro_rules! log {
    ($($t:tt)*) => {{
        eprintln!("[{}] {}", $crate::unix_main::now_str(), format!($($t)*));
    }};
}

#[cfg(target_os = "linux")]
mod unix_main {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
    use std::sync::Arc;
    use std::time::Duration;

    use sooavoice_proto::net::{self, ServerEvent};
    use sooavoice_proto::{Handler, Outcome, PeerInfo, Request, Secret, DEFAULT_PORT};

    use sooavoice_linux::portal;

    use crate::{identity, inject, netif, store};

    pub fn now_str() -> String {
        // Heure locale sans dépendance : HH:MM:SS d'après localtime_r.
        let t = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&t, &mut tm) };
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }

    const AIDE: &str = "\
sooavoice-relais : tape sur cette machine le texte dicté sur le PC fixe (Sooavoice + Synergy)

  sooavoice-relais [servir] [--dry-run] [--bind IP]... [--port N] [--log-texte]
      Écoute le PC fixe (service normal). --dry-run : journalise au lieu de taper.
  sooavoice-relais appairer <CODE> [--ecran NOM]
      Enregistre le code affiché sur le PC fixe (Sooavoice : Réglages, Réglages
      rares, Écrire sur un ordinateur Linux).
  sooavoice-relais etat
      Configuration, appairages, adresse d'écoute, session graphique, fenêtre active.
  sooavoice-relais essai-frappe
      Après 3 s, tape dans la fenêtre active « Essai Sooavoice : l'été, ça » (tapé : tout est
      sur le clavier), puis « à côté ✓ » (collé : ô et ✓ ne sont pas sur le clavier AZERTY), puis
      efface le dernier mot (« Sooaclean »). Attendu : « Essai Sooavoice : l'été, ça à côté ».
  sooavoice-relais oublier
      Efface tous les appairages.

Configuration : ~/.config/sooavoice-relais/relais.json (droits 0600).";

    pub fn run() -> i32 {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let (cmd, rest) = match args.first().map(String::as_str) {
            None => ("servir", &args[..]),
            // --version / --help sont des commandes ; les autres options « -- » vont au service.
            Some(a) if a.starts_with("--") && !matches!(a, "--version" | "--help") => ("servir", &args[..]),
            Some(a) => (a, &args[1..]),
        };
        let r = match cmd {
            "servir" | "serve" => serve(rest),
            "appairer" | "pair" => pair(rest),
            "etat" | "état" | "status" => status(),
            "essai-frappe" => essai(),
            "oublier" => forget(),
            // Essais automatisés seulement (scripts/test-relais-wsl.sh) : le vrai code vient du PC fixe.
            "code-essai" => Secret::generate().map(|s| println!("{}", s.to_code())).map_err(|e| e.to_string()),
            "aide" | "--help" | "-h" | "help" => {
                println!("{AIDE}");
                Ok(())
            }
            "--version" | "version" => {
                println!("sooavoice-relais {}", env!("CARGO_PKG_VERSION"));
                Ok(())
            }
            other => Err(format!("commande inconnue : {other}\n\n{AIDE}")),
        };
        match r {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("Erreur : {e}");
                1
            }
        }
    }

    fn value<'a>(rest: &'a [String], i: &mut usize, name: &str) -> Result<&'a str, String> {
        *i += 1;
        rest.get(*i).map(String::as_str).ok_or_else(|| format!("{name} : valeur manquante"))
    }

    // ------------------------------------------------------------------ appairage

    fn pair(rest: &[String]) -> Result<(), String> {
        let mut code_parts: Vec<&str> = Vec::new();
        let mut screen: Option<String> = None;
        let mut i = 0;
        while i < rest.len() {
            match rest[i].as_str() {
                "--ecran" | "--écran" | "--screen" => screen = Some(value(rest, &mut i, "--ecran")?.to_string()),
                s => code_parts.push(s),
            }
            i += 1;
        }
        if code_parts.is_empty() {
            return Err("code manquant : sooavoice-relais appairer XXXX-XXXX-…".into());
        }
        let secret = Secret::from_code(&code_parts.join("")).map_err(|e| e.to_string())?;
        let mut cfg = store::load()?;
        if let Some(s) = screen {
            cfg.screen = s.trim().to_string();
        }
        let pid = secret.pair_id();
        cfg.secrets.retain(|p| Secret::from_hex(&p.hex).map(|s| s.pair_id()) != Some(pid.clone()));
        cfg.secrets.push(store::Pairing { hex: secret.to_hex(), paired_at: now_str() });
        // Au plus 4 appairages gardés (un PC fixe, rarement plus).
        let n = cfg.secrets.len();
        if n > 4 {
            cfg.secrets.drain(..n - 4);
        }
        store::save(&cfg)?;
        let info = identity::peer_info(&cfg);
        println!("Appairage enregistré dans {}.", store::config_path()?.display());
        println!(
            "Écran Synergy annoncé : {}",
            if info.screen.is_empty() { "(inconnu : le PC fixe le déduira, ou relancer avec --ecran NOM)".to_string() } else { info.screen.clone() }
        );
        println!("Le service en cours le prend en compte tout de suite ; sur le PC fixe, cliquer « Rechercher ».");
        Ok(())
    }

    fn forget() -> Result<(), String> {
        let mut cfg = store::load()?;
        let n = cfg.secrets.len();
        cfg.secrets.clear();
        store::save(&cfg)?;
        println!("{n} appairage(s) effacé(s).");
        Ok(())
    }

    // ------------------------------------------------------------------ état / essai

    fn status() -> Result<(), String> {
        let cfg = store::load()?;
        println!("Configuration : {}", store::config_path()?.display());
        println!("Appairages : {}", cfg.secrets.len());
        for p in &cfg.secrets {
            if let Some(s) = Secret::from_hex(&p.hex) {
                println!("  - identifiant {} (appairé le {})", s.pair_id(), p.paired_at);
            }
        }
        let info = identity::peer_info(&cfg);
        println!("Hôte : {} ; écran Synergy : {} ; identifiant Synergy : {}", info.host, or_dash(&info.screen), or_dash(&info.sid));
        let ips = bind_ips(&cfg, &[]);
        println!("Adresses d'écoute : {:?} port {}", ips, cfg.port);
        for ip in &ips {
            let up = std::net::TcpStream::connect_timeout(&SocketAddr::new(*ip, cfg.port), Duration::from_millis(300)).is_ok();
            println!("  {ip}:{} : {}", cfg.port, if up { "service à l'écoute" } else { "personne n'écoute (service arrêté ?)" });
        }
        let env = inject::session_summary();
        println!("Session : {env}");
        println!("Clavier : {}", inject::keyboard_summary());
        println!("Terminaux autorisés : {} ; bureau à distance autorisé : {}", cfg.allow_terminals, cfg.allow_remote_desktop);
        Ok(())
    }

    fn or_dash(s: &str) -> &str {
        if s.is_empty() { "-" } else { s }
    }

    fn essai() -> Result<(), String> {
        let cfg = store::load()?;
        eprintln!("Cliquez dans un éditeur de texte (Éditeur de texte GNOME, gnome-text-editor) : frappe dans 3 s…");
        std::thread::sleep(Duration::from_secs(3));
        let inj = inject::Injector::new(cfg, false, true);
        let steps = [
            Request::Text { id: 1, text: "Essai Sooavoice : l'été, ça".into(), joined: None, epoch: None },
            Request::Text { id: 2, text: "À côté ✓".into(), joined: Some(" à côté ✓".into()), epoch: None },
            Request::Erase { id: 3, words: 1, epoch: None },
        ];
        for (req, what) in steps.iter().zip(["phrase tapée", "phrase collée", "« Sooaclean » 1 mot"]) {
            let (o, d) = inj.handle(req);
            println!("{what} : {}{}{}", o.label(), if d.is_empty() { "" } else { " — " }, d);
            std::thread::sleep(Duration::from_millis(700));
        }
        println!("Attendu dans l'éditeur : « Essai Sooavoice : l'été, ça à côté »");
        Ok(())
    }

    // ------------------------------------------------------------------ service

    struct Relay {
        injector: inject::Injector,
        /// Port réellement écouté (--port l'emporte sur la configuration).
        port: u16,
    }

    impl Handler for Relay {
        fn secrets(&self) -> Vec<Secret> {
            // Relu à chaque connexion : un appairage fait pendant que le service tourne est pris en compte.
            match store::load() {
                Ok(c) => c.secrets.iter().filter_map(|p| Secret::from_hex(&p.hex)).collect(),
                Err(e) => {
                    log!("configuration illisible : {e}");
                    Vec::new()
                }
            }
        }
        fn info(&self) -> PeerInfo {
            let mut cfg = store::load().unwrap_or_default();
            cfg.port = self.port;
            identity::peer_info(&cfg)
        }
        fn handle(&self, req: &Request) -> (Outcome, String) {
            let t = std::time::Instant::now();
            let (o, d) = self.injector.handle(req);
            let kind = match req {
                Request::Text { text, .. } => format!("phrase ({} car.)", text.chars().count()),
                Request::Paste { .. } => "coller".into(),
                Request::Key { key, .. } => format!("touche {key}"),
                Request::Ping { .. } => "ping".into(),
                Request::Erase { words, .. } => format!("effacer {words} mots"),
                Request::EraseAll { .. } => "tout effacer".into(),
                Request::Son { .. } | Request::Transcrire { .. } => "dictée à distance".into(),
            };
            log!(
                "{kind} : {}{}{} en {} ms",
                o.label(),
                if d.is_empty() { "" } else { " — " },
                d,
                t.elapsed().as_millis()
            );
            (o, d)
        }
        fn event(&self, ev: ServerEvent) {
            match ev {
                ServerEvent::Connected(a) => {
                    log!("PC fixe connecté : {a}");
                    inject::set_connected(true);
                }
                ServerEvent::Disconnected(a, why) => {
                    log!("PC fixe déconnecté : {a} ({why})");
                    inject::set_connected(false);
                }
                ServerEvent::Rejected(a, why) => log!("connexion refusée de {a} : {why}"),
            }
        }
    }

    /// Service systemd --user lancé avant que la session graphique ait exporté son environnement :
    /// DISPLAY, XAUTHORITY… sont repris dans l'environnement du gestionnaire systemd de
    /// l'utilisateur (rempli par GNOME à l'ouverture de session). Jamais de « :0 » supposé.
    /// Le type de session (XDG_SESSION_TYPE, WAYLAND_DISPLAY) y est toujours relu et l'emporte :
    /// un « x11 » hérité d'une ancienne session ferait taper xdotool dans le vide sous Wayland.
    fn import_session_env() {
        const VARS: &[&str] = &["DISPLAY", "XAUTHORITY", "XDG_SESSION_TYPE", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XDG_SESSION_ID"];
        const SESSION: &[&str] = &["XDG_SESSION_TYPE", "WAYLAND_DISPLAY"];
        let Ok(out) = std::process::Command::new("systemctl").args(["--user", "show-environment"]).output() else { return };
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((k, v)) = line.split_once('=') {
                if VARS.contains(&k) && (std::env::var_os(k).is_none() || SESSION.contains(&k)) {
                    // Encore un seul thread à ce stade : modification de l'environnement sans risque.
                    std::env::set_var(k, v.trim_matches(['\'', '"']));
                }
            }
        }
    }

    /// Adresses d'écoute : `--bind` / `bind` de la configuration, sinon l'adresse IPv4 de l'interface
    /// de la route par défaut (le réseau local), sinon les adresses privées des interfaces physiques.
    fn bind_ips(cfg: &store::Config, cli: &[IpAddr]) -> Vec<IpAddr> {
        if !cli.is_empty() {
            return cli.to_vec();
        }
        let conf: Vec<IpAddr> = cfg.bind.iter().filter_map(|s| s.parse().ok()).collect();
        if !conf.is_empty() {
            return conf;
        }
        netif::lan_ipv4().into_iter().map(IpAddr::V4).collect()
    }

    fn serve(rest: &[String]) -> Result<(), String> {
        let mut dry_run = false;
        let mut log_text = false;
        let mut cli_bind: Vec<IpAddr> = Vec::new();
        let mut port: Option<u16> = None;
        let mut i = 0;
        while i < rest.len() {
            match rest[i].as_str() {
                "--dry-run" | "--essai" => dry_run = true,
                "--log-texte" => log_text = true,
                "--bind" => cli_bind.push(value(rest, &mut i, "--bind")?.parse().map_err(|e| format!("--bind : {e}"))?),
                "--port" => port = Some(value(rest, &mut i, "--port")?.parse().map_err(|e| format!("--port : {e}"))?),
                o => return Err(format!("option inconnue : {o}")),
            }
            i += 1;
        }
        import_session_env();
        if !dry_run {
            // Session graphique pas encore prête : attente (1 min), puis échec (systemd relance).
            let mut n = 0;
            while std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
                n += 1;
                if n > 30 {
                    return Err("aucune session graphique (DISPLAY absent) : le relais doit tourner dans la session de l'utilisateur".into());
                }
                std::thread::sleep(Duration::from_secs(2));
                import_session_env();
            }
        }
        let mut cfg = store::load()?;
        if let Some(p) = port {
            cfg.port = p;
        }
        if cfg.port == 0 {
            cfg.port = DEFAULT_PORT;
        }
        let port = cfg.port;
        log!(
            "sooavoice-relais {} : {} appairage(s), {}",
            env!("CARGO_PKG_VERSION"),
            cfg.secrets.len(),
            if dry_run { "MODE ESSAI (--dry-run) : rien n'est tapé" } else { "frappe au curseur" }
        );
        if cfg.secrets.is_empty() {
            log!("aucun appairage : lancer « sooavoice-relais appairer <CODE> » (le service le verra sans redémarrer)");
        }
        log!("session : {}", inject::session_summary());
        if !dry_run && inject::session_kind() == inject::SessionKind::Wayland {
            // Dialogue d'autorisation de GNOME (première fois) dès l'ouverture de session.
            std::thread::Builder::new()
                .name("portail".into())
                .spawn(|| {
                    if let Err(e) = portal::prepare(&inject::jeton()) {
                        log!("frappe Wayland indisponible pour l'instant : {e} (phrases au presse-papiers)");
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        let relay: Arc<dyn Handler> = Arc::new(Relay { injector: inject::Injector::new(cfg.clone(), dry_run, log_text), port });

        // Découverte : UDP sur toutes les interfaces (nécessaire pour recevoir une diffusion), mais
        // réponse seulement aux demandes authentiques venues d'une adresse privée.
        match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)) {
            Ok(sock) => {
                let h = relay.clone();
                std::thread::Builder::new()
                    .name("decouverte".into())
                    .spawn(move || log!("découverte arrêtée : {}", net::serve_discovery(sock, h)))
                    .map_err(|e| e.to_string())?;
            }
            Err(e) => log!("découverte UDP {port} indisponible ({e}) : le PC fixe devra connaître l'adresse"),
        }

        // TCP : une écoute par adresse du réseau local ; nouvelle adresse (DHCP, autre Wi-Fi)
        // prise en compte toutes les 15 s.
        let mut started: Vec<IpAddr> = Vec::new();
        let mut warned = false;
        loop {
            let wanted = bind_ips(&cfg, &cli_bind);
            if wanted.is_empty() && !warned {
                log!("aucune adresse de réseau local trouvée : nouvel essai toutes les 15 s");
                warned = true;
            }
            for ip in wanted {
                if started.contains(&ip) {
                    continue;
                }
                match TcpListener::bind((ip, port)) {
                    Ok(l) => {
                        log!("à l'écoute sur {ip}:{port}");
                        started.push(ip);
                        let h = relay.clone();
                        std::thread::Builder::new()
                            .name("ecoute".into())
                            .spawn(move || log!("écoute {ip} arrêtée : {}", net::serve(l, h)))
                            .map_err(|e| e.to_string())?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                        return Err(format!("{ip}:{port} déjà utilisé (un autre sooavoice-relais tourne ?)"));
                    }
                    Err(e) => log!("écoute sur {ip}:{port} impossible : {e}"),
                }
            }
            std::thread::sleep(Duration::from_secs(15));
        }
    }
}
