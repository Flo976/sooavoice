//! Outil de `scripts/mac/essai-complet.sh` : regarde l'écran, clique et tape comme un utilisateur, et appelle le
//! code natif de Sooavoice dans une vraie application. Il emploie les autorisations du terminal qui le lance.
//!
//!   outil etat | fenetres PID | messages | devant | presse-papiers | quitter PID
//!   outil clic X Y | clic-droit X Y | glisser X Y X2 Y2 | touche ctrl+alt+espace
//!   outil taper TEXTE | coller TEXTE | effacer N | copier
//!
//! Code de sortie : 0 fait, 1 refusé ou échoué, 2 mauvais appel.

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = mac::faire(&args);
    // Un événement envoyé juste avant la fin du programme peut se perdre.
    std::thread::sleep(std::time::Duration::from_millis(300));
    std::process::exit(match r {
        Ok(true) => 0,
        Ok(false) => {
            eprintln!("mauvais appel : {args:?}");
            2
        }
        Err(e) => {
            println!("échec : {e}");
            1
        }
    });
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("propre à macOS");
    std::process::exit(2);
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2_app_kit::{NSRunningApplication, NSWorkspace};
    use objc2_application_services::AXUIElement;
    use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect};
    use objc2_foundation::NSString;
    use objc2_core_graphics::{
        CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGMouseButton, CGRectMakeWithDictionaryRepresentation,
        CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
    };
    use sooavoice_mac::{Autorisation, MainThreadMarker, accordee, champ, clavier, fenetre, presse_papiers, saisie_securisee, session, touches};
    use std::{ptr::NonNull, time::Duration};

    type R = Result<bool, String>;

    pub fn faire(args: &[&str]) -> R {
        let n = |s: &str| s.parse::<f64>().map_err(|e| format!("{s} : {e}"));
        match args {
            ["etat"] => etat(),
            ["fenetres", pid] => fenetres(n(pid)? as i64),
            ["devant"] => devant(),
            // Les messages du système, dont les questions de Sooavoice, sont montrés par ce programme de macOS.
            ["messages"] => fenetres_du_paquet("com.apple.UserNotificationCenter"),
            // Celui qui dit qu'une application téléchargée n'est pas ouverte.
            ["refus"] => fenetres_du_paquet("com.apple.coreservices.uiagent"),
            ["presse-papiers"] => aller_retour(),
            ["quitter", pid] => {
                let a = NSRunningApplication::runningApplicationWithProcessIdentifier(n(pid)? as i32).ok_or("processus absent")?;
                println!("demande de quitter envoyée : {}", a.terminate());
                Ok(true)
            }
            ["clic", x, y] => clic(n(x)?, n(y)?, false),
            ["clic-droit", x, y] => clic(n(x)?, n(y)?, true),
            ["glisser", x, y, x2, y2] => glisser((n(x)?, n(y)?), (n(x2)?, n(y2)?)),
            ["touche", t] => touche(t),
            ["taper", texte] => {
                clavier::relire_la_disposition(MainThreadMarker::new().ok_or("fil principal")?);
                let cible = fenetre::au_premier_plan().ok_or("aucune fenêtre devant")?.id;
                touches::frapper(&mut clavier::Systeme, texte, cible, 64, Duration::from_millis(2)).map_err(|a| a.raison.explication())?;
                Ok(true)
            }
            ["coller", texte] => {
                clavier::relire_la_disposition(MainThreadMarker::new().ok_or("fil principal")?);
                let cible = fenetre::au_premier_plan().ok_or("aucune fenêtre devant")?.id;
                let avant = presse_papiers::sauver()?;
                let compteur = presse_papiers::ecrire(texte)?;
                touches::envoyer_a(&mut clavier::Systeme, cible, &[clavier::coller()]).map_err(|r| r.explication())?;
                std::thread::sleep(Duration::from_millis(1500));
                println!("presse-papiers rendu : {}", presse_papiers::rendre(avant, Some(compteur))?);
                Ok(true)
            }
            ["effacer", combien] => {
                let cible = fenetre::au_premier_plan().ok_or("aucune fenêtre devant")?.id;
                touches::effacer(&mut clavier::Systeme, n(combien)? as usize, false, cible, 64, Duration::from_millis(2)).map_err(|(_, r)| r.explication())?;
                Ok(true)
            }
            ["copier"] => {
                println!("{:?}", presse_papiers::lire()?);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    fn etat() -> R {
        for (nom, a) in [("accessibilite", Autorisation::Accessibilite), ("surveillance", Autorisation::SurveillanceEntree), ("micro", Autorisation::Micro)] {
            println!("{nom} {}", if accordee(a) { "oui" } else { "non" });
        }
        println!("session_ouverte {}", if session::ouverte() { "oui" } else { "non" });
        println!("saisie_protegee {}", if saisie_securisee() { "oui" } else { "non" });
        println!("empechement {}", clavier::empechement().map_or("aucun".into(), |r| r.explication()));
        Ok(true)
    }

    fn devant() -> R {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication().and_then(|a| a.localizedName()).map(|n| n.to_string());
        println!("application {}", app.unwrap_or_default());
        if let Some(f) = fenetre::au_premier_plan() {
            let d = fenetre::details(f.pid);
            println!("programme {}\npaquet {}\nmenu {}", f.nom, d.paquet, d.menu_ouvert);
        }
        // Les réponses brutes de macOS, pour comprendre une lecture refusée.
        if let Some(a) = NSWorkspace::sharedWorkspace().frontmostApplication() {
            // SAFETY : numéro de processus ; un numéro périmé donne des lectures refusées.
            let (racine, app) = unsafe { (AXUIElement::new_system_wide(), AXUIElement::new_application(a.processIdentifier())) };
            brut("système", &racine, "AXFocusedApplication");
            brut("système", &racine, "AXFocusedUIElement");
            brut("application", &app, "AXRole");
            brut("application", &app, "AXFocusedWindow");
            if let Some(e) = brut("application", &app, "AXFocusedUIElement") {
                brut("élément", &e, "AXRole");
                brut("élément", &e, "AXSelectedTextRange");
            }
        }
        println!("mot_de_passe {:?}", champ::mot_de_passe());
        println!("avant_curseur {:?}", champ::avant_curseur(200));
        Ok(true)
    }

    fn brut(quoi: &str, e: &AXUIElement, nom: &'static str) -> Option<CFRetained<AXUIElement>> {
        let mut v: *const CFType = std::ptr::null();
        // SAFETY : `v` reçoit un objet dont nous devenons propriétaires.
        let r = unsafe { e.copy_attribute_value(&CFString::from_static_str(nom), NonNull::from(&mut v)) };
        // SAFETY : rendu par une fonction « Copy ».
        let v = NonNull::new(v.cast_mut()).map(|v| unsafe { CFRetained::from_raw(v) });
        println!("ax {quoi} {nom} : code {}, {}", r.0, if v.is_some() { "valeur" } else { "rien" });
        v?.downcast::<AXUIElement>().ok()
    }

    /// Un contenu ordinaire doit revenir entier après un texte de passage.
    fn aller_retour() -> R {
        const AVANT: &str = "contenu d'avant : é à ✓";
        presse_papiers::ecrire(AVANT)?;
        let s = presse_papiers::sauver()?;
        let n = presse_papiers::ecrire("texte dicté")?;
        let lu = presse_papiers::lire()?;
        if lu.as_deref() != Some("texte dicté") {
            return Err(format!("relu : {lu:?}"));
        }
        if presse_papiers::rendre(s, Some(n + 1))? {
            return Err("contenu rendu malgré une écriture plus récente".into());
        }
        let s = {
            presse_papiers::ecrire(AVANT)?;
            presse_papiers::sauver()?
        };
        let n = presse_papiers::ecrire("texte dicté")?;
        if !presse_papiers::rendre(s, Some(n))? {
            return Err("contenu non rendu".into());
        }
        let lu = presse_papiers::lire()?;
        if lu.as_deref() != Some(AVANT) {
            return Err(format!("contenu rendu : {lu:?}"));
        }
        println!("contenu rendu entier");
        Ok(true)
    }

    /// Une ligne par fenêtre à l'écran : numéro, niveau, x, y, largeur, hauteur.
    fn fenetres_du_paquet(paquet: &str) -> R {
        for a in NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(paquet)).iter() {
            fenetres(a.processIdentifier().into())?;
        }
        Ok(true)
    }

    fn fenetres(pid: i64) -> R {
        let Some(l) = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0) else { return Err("liste refusée".into()) };
        // SAFETY : cette fonction rend un tableau de dictionnaires à clés CFString ; clés constantes.
        let l = unsafe { l.cast_unchecked::<CFDictionary<CFString, CFType>>() };
        let (numero, processus, niveau, place) = unsafe { (kCGWindowNumber, kCGWindowOwnerPID, kCGWindowLayer, kCGWindowBounds) };
        for d in l.iter() {
            let n = |c: &CFString| d.get(c).and_then(|v| v.downcast_ref::<CFNumber>()?.as_i64()).unwrap_or(-1);
            if n(processus) != pid {
                continue;
            }
            let mut r = CGRect::default();
            let cadre = d.get(place);
            if let Some(b) = cadre.as_ref().and_then(|v| v.downcast_ref::<CFDictionary>()) {
                // SAFETY : dictionnaire de cette même liste ; `r` reçoit un rectangle.
                unsafe { CGRectMakeWithDictionaryRepresentation(Some(b), &mut r) };
            }
            println!("{} {} {:.0} {:.0} {:.0} {:.0}", n(numero), n(niveau), r.origin.x, r.origin.y, r.size.width, r.size.height);
        }
        Ok(true)
    }

    fn souris(genre: CGEventType, (x, y): (f64, f64), bouton: CGMouseButton) -> Result<(), String> {
        let e = CGEvent::new_mouse_event(None, genre, CGPoint::new(x, y), bouton).ok_or("événement refusé")?;
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&e));
        std::thread::sleep(Duration::from_millis(60));
        Ok(())
    }

    fn clic(x: f64, y: f64, droit: bool) -> R {
        let (bas, haut, b) = if droit {
            (CGEventType::RightMouseDown, CGEventType::RightMouseUp, CGMouseButton::Right)
        } else {
            (CGEventType::LeftMouseDown, CGEventType::LeftMouseUp, CGMouseButton::Left)
        };
        for g in [CGEventType::MouseMoved, bas, haut] {
            souris(g, (x, y), b)?;
        }
        Ok(true)
    }

    fn glisser(de: (f64, f64), a: (f64, f64)) -> R {
        let b = CGMouseButton::Left;
        souris(CGEventType::MouseMoved, de, b)?;
        souris(CGEventType::LeftMouseDown, de, b)?;
        for i in 1..=10 {
            let t = f64::from(i) / 10.0;
            souris(CGEventType::LeftMouseDragged, (de.0 + (a.0 - de.0) * t, de.1 + (a.1 - de.1) * t), b)?;
        }
        souris(CGEventType::LeftMouseUp, a, b)?;
        Ok(true)
    }

    fn touche(t: &str) -> R {
        let (mut drapeaux, mut code) = (CGEventFlags::empty(), None);
        for p in t.split('+') {
            match p {
                "ctrl" => drapeaux |= CGEventFlags::MaskControl,
                "alt" => drapeaux |= CGEventFlags::MaskAlternate,
                "maj" => drapeaux |= CGEventFlags::MaskShift,
                "cmd" => drapeaux |= CGEventFlags::MaskCommand,
                "espace" => code = Some(0x31),
                "retour" => code = Some(0x24),
                "echap" => code = Some(0x35),
                "haut" => code = Some(0x7e),
                "bas" => code = Some(0x7d),
                "a" => code = Some(0x00),
                "q" => code = Some(0x0c),
                "r" => code = Some(0x0f),
                "z" => code = Some(0x06),
                _ => return Ok(false),
            }
        }
        let Some(code) = code else { return Ok(false) };
        for bas in [true, false] {
            let e = CGEvent::new_keyboard_event(None, code, bas).ok_or("événement refusé")?;
            CGEvent::set_flags(Some(&e), drapeaux);
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&e));
            std::thread::sleep(Duration::from_millis(40));
        }
        // Les modificateurs ne restent pas enfoncés aux yeux du système.
        let e = CGEvent::new_keyboard_event(None, 0x3b, false).ok_or("événement refusé")?;
        CGEvent::set_flags(Some(&e), CGEventFlags::empty());
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&e));
        Ok(true)
    }
}
