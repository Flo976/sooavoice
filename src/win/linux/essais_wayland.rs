//! La dictée entière sous un vrai bureau Wayland sans écran (Mutter), avec un faux portail qui tape pour de
//! vrai. Lancés un par un par `crates/sooavoice-linux/essais/wayland.sh`.

use super::*;

/// Une touche de l'utilisateur, hors du portail.
fn utilisateur(p: &mut Script, symbole: u32) {
    ordre(p, &format!("utilisateur {symbole}"));
}

fn ordre(p: &mut Script, commande: &str) -> String {
    p.ecrire(commande);
    p.lire()
}

fn preparer() -> Script {
    assert_eq!(std::env::var("BAC").as_deref(), Ok("1"), "seulement dans le bac");
    drop(tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).try_init());
    let mut l = Script::lancer("faux_logind.py", &[]);
    assert_eq!(l.lire(), "prêt");
    drop(session::SessionWindow::create(Box::new(|_| {})).unwrap());
    jusqua("écran ouvert", foreground::input_desktop_is_default);
    l
}

fn zone(titre: &str) -> Zone {
    let mut z = Zone(Script::lancer("zone.py", &["Zone", titre]));
    z.texte();
    // Le bureau lui donne le clavier.
    pause(1_000);
    z.vider();
    z
}

fn copier(z: &mut Zone, texte: &str) {
    z.dire("copier", texte);
    jusqua("copie de l'utilisateur", || presse_papiers_lu().as_deref() == Some(texte));
}

fn commandes() -> CommandSettings {
    CommandSettings { clean_fallback_ctrl_backspace: true, ..Default::default() }
}

#[test]
#[ignore = "bac : essais/wayland.sh"]
fn dictee_sous_wayland() {
    let mut logind = preparer();
    let mut p = Script::lancer("faux_portail.py", &[]);
    assert_eq!(p.lire(), "prêt");
    // Le bureau a dès lors un clavier, comme un vrai poste.
    utilisateur(&mut p, 0xffe3);
    let mut z = zone("Wayland");
    let mut d = Dictee::nouvelle(reglages(), commandes());

    // La question du bureau est encore ouverte : la phrase n'est pas perdue.
    ordre(&mut p, "attendre");
    userinput::start();
    let n = d.refus("phrase à ne pas perdre");
    eprintln!("{}", n.message());
    assert!(n.in_clipboard && n.typed_chars == 0 && n.message().contains("votre bureau demande si Sooavoice peut taper"), "{}", n.message());
    assert_eq!(presse_papiers_lu().as_deref(), Some("phrase à ne pas perdre"));
    ordre(&mut p, "repondre 0");
    let jeton = crate::sys::dossiers::itinerant().unwrap().join("Sooavoice/portail.token");
    jusqua("autorisation gardée", || jeton.exists());

    let w = foreground::foreground_window().unwrap();
    let details = foreground::target_details(&w);
    assert!(foreground::de_wayland(&details) && !details.in_menu && w.process_name.is_empty());
    assert!(!foreground::modifiers_down());

    // Deux phrases se joignent, sauf si l'utilisateur a fait quelque chose entre les deux.
    copier(&mut z, "avant");
    pause(600);
    d.tapee("Déjà l'été, à Nosy Be.");
    pause(700);
    d.tapee("Voici la suite.");
    z.attend("Déjà l'été, à Nosy Be. Voici la suite.");
    pause(600);
    utilisateur(&mut p, 'x' as u32);
    pause(50);
    d.tapee("Une autre.");
    z.attend("Déjà l'été, à Nosy Be. Voici la suite.xUne autre.");

    // Rien n'est jamais effacé, repli par Ctrl+Retour arrière compris.
    for commande in ["Fafao.", "Fafao daholo."] {
        let b = d.dire(commande).unwrap_err();
        eprintln!("{b}");
        assert!(b.contains("rien effacé") && b.contains("impossible de savoir où est le curseur"), "{b}");
    }
    for ctrl in [false, true] {
        assert_eq!(send_backspaces(2, ctrl, w.hwnd, &reglages()).unwrap_err().0, 0);
    }
    assert!(erase_guards(Some(&w), Some(&details), &reglages()).is_err());
    taper_en_direct(&d.ctx, &mut None, 1, Instant::now(), "un deux trois quatre cinq", &|| true);
    z.attend("Déjà l'été, à Nosy Be. Voici la suite.xUne autre.");

    // Un caractère absent du clavier : collé, et le presse-papiers est rendu.
    z.vider();
    pause(600);
    let r = d.dire("Prix : 10 € ✓");
    assert_eq!(r, Ok(InjectOutcome::Pasted));
    // Jointe à la précédente : la zone a été vidée sans aucun geste.
    z.attend(" Prix : 10 € ✓");
    assert_eq!(presse_papiers_lu().as_deref(), Some("avant"));

    // Ni fin de ligne ni tabulation ; « Alefa » seulement si les terminaux sont permis.
    z.vider();
    assert!(inject_text("un\r\ndeux\ttrois\n", &reglages()).delivered());
    z.attend("un deux trois ");
    let b = d.dire("Alefa").unwrap_err();
    eprintln!("{b}");
    assert!(b.contains("impossible de savoir si cette fenêtre est un terminal"), "{b}");
    z.attend("un deux trois ");
    z.vider();
    copier(&mut z, "copié ");
    d.dire("Apetaho").unwrap_err();
    z.attend("copié ");
    let mut permis = Dictee::nouvelle(InjectionSettings { allow_terminals: true, ..reglages() }, commandes());
    permis.dire("Alefa").unwrap_err();
    z.attend("copié \n");
    let e = provisoire_possible(&permis.ctx.injection, &w, &details);
    assert!(!e, "jamais de frappe en direct");

    // Ce que l'application annonce.
    let c = capacites();
    assert!(!c.fenetre_lisible && !c.saisies_suivies && !c.raccourcis_globaux && !c.champ_lisible, "{c:?}");
    let e = selection::capture_selection(Duration::ZERO).unwrap_err().to_string();
    assert!(e.contains("sous Wayland"), "{e}");
    let e = hotkeys::Hotkeys::new(EventSink::detached(unbounded().0)).err().expect("aucun raccourci sous Wayland");
    assert!(e.to_string().contains("sooavoice basculer"), "{e}");
    assert_eq!(crate::meeting::title::detect_meeting_title(), crate::meeting::title::DEFAULT_TITLE);

    // Écran verrouillé, puis autorisation retirée.
    z.vider();
    logind.ecrire("verrou 1");
    jusqua("écran verrouillé", || !foreground::input_desktop_is_default());
    assert_eq!(d.refus("pas ici").reason, NotTypedReason::SecureDesktop);
    logind.ecrire("verrou 0");
    jusqua("écran ouvert", foreground::input_desktop_is_default);
    std::fs::remove_file(&jeton).unwrap();
    ordre(&mut p, "refuser");
    ordre(&mut p, "fermer");
    let n = d.refus("refusée");
    eprintln!("{}", n.message());
    assert!(n.in_clipboard && n.message().contains("autorisation refusée"), "{}", n.message());
    z.attend("");
}

/// Bureau sans portail pour taper : tout le dit, et la phrase reste au presse-papiers.
#[test]
#[ignore = "bac : essais/wayland.sh"]
fn sans_portail() {
    let _logind = preparer();
    let d = tout_refuser("portail RemoteDesktop absent");
    assert_eq!(presse_papiers_lu().as_deref(), Some("phrase à ne pas perdre"));
    taper_en_direct(&d.ctx, &mut None, 1, Instant::now(), "un deux trois quatre cinq", &|| true);
}
