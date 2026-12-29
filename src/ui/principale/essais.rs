//! Essais de la page : fichiers servis (toujours), et vraie fenêtre hors écran (ignorés, à la demande).

use super::etat::tests::exemple;
use super::etat::{Etat, Reunion, Saisie};
use super::pont::{Action, Commande, Demande, Reglage, Vue, donnees};
use super::webview::{Navigateur, ORIGINE, fichier, version};
use super::{Evenement, Fenetre};
use crate::types::{AppEvent, EventSink};
use crate::ui::meeting_window::tests::{apercu_dir, pump};
use crate::ui::paint;
use crossbeam_channel::Receiver;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
use webview2_com::{CapturePreviewCompletedHandler, ExecuteScriptCompletedHandler};
use windows::core::HSTRING;

const PAGES: [&str; 7] = ["accueil", "dictee", "reunions", "vocabulaire", "historique", "pilote", "reglages"];
const TAILLES: [(i32, i32); 3] = [super::fenetre::TAILLE, super::fenetre::MINIMUM, (1600, 900)];

fn texte(nom: &str) -> String {
    String::from_utf8(fichier(nom, false).unwrap().0).unwrap()
}

/// La page ne nomme aucune adresse extérieure, et tout ce qu'elle demande est servi.
#[test]
fn page_sans_ressource_externe() {
    let (html, css, js) = (texte(""), texte("app.css"), texte("app.js"));
    for (nom, t) in [("index.html", &html), ("app.css", &css), ("app.js", &js)] {
        let t = t.replace("http://www.w3.org/2000/svg", "");
        assert!(!t.contains("://") && !t.contains("src=\"//") && !t.contains("url(//"), "{nom} : adresse extérieure");
    }
    let mut demandes: Vec<&str> = Vec::new();
    for (t, avant, apres) in [(&html, "src=\"", '"'), (&html, "href=\"", '"'), (&css, "url(", ')')] {
        demandes.extend(t.split(avant).skip(1).filter_map(|s| s.split(apres).next()).filter(|s| !s.starts_with('#')));
    }
    assert_eq!(demandes.len(), 5, "{demandes:?}");
    for d in demandes {
        assert!(fichier(d, false).is_some(), "{d} n'est pas servi");
    }
    assert!(fichier("../config.toml", false).is_none() && fichier("app.js?x", false).is_none());
}

/// Le texte dicté ne devient jamais du HTML, et la page n'a ni script ni style écrits en ligne (la
/// CSP les bloquerait).
#[test]
fn page_sans_html_construit() {
    let js = texte("app.js");
    for interdit in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "DOMParser", "eval(", "new Function", "createContextualFragment"] {
        assert!(!js.contains(interdit), "{interdit}");
    }
    let html = texte("");
    assert!(!html.contains("<style") && !html.contains("style=") && !html.contains("onclick="));
    assert_eq!(html.matches("<script").count(), 1);
}

#[test]
fn page_ouverte_dans_le_bon_theme() {
    assert!(texte("").contains("data-theme=\"clair\""));
    assert!(String::from_utf8(fichier("", true).unwrap().0).unwrap().contains("data-theme=\"sombre\""));
}

/// Sans WebView2 (ici : un dossier vide à la place du navigateur), l'absence est reconnue avant
/// d'ouvrir quoi que ce soit, et l'App garde ses dialogues.
#[test]
fn absence_de_webview2_reconnue() {
    let vide = std::env::temp_dir().join(format!("sooavoice-sans-webview2-{}", std::process::id()));
    std::fs::create_dir_all(&vide).unwrap();
    let d = HSTRING::from(vide.as_path());
    assert_eq!(version(windows::core::PCWSTR(d.as_ptr())), None);
    let _ = std::fs::remove_dir_all(&vide);
}

// ---------------------------------------------------------------- vraie fenêtre, hors écran

/// Un essai à la fois : `CHAMP_DE_PAGE` est commun au processus.
static UN_SEUL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Listes fictives des aperçus (noms inventés, comme la maquette). `long` : textes démesurés.
fn listes(long: &str) -> [(&'static str, serde_json::Value); 4] {
    let mut mots = vec!["Ambohimanga", "Tsiory", "Novalys", "Kerguelen", "Odalie Renn", "Vinanto", "Maisonlune", "Ikopa"];
    mots.extend((!long.is_empty()).then_some(long));
    let phrase = |cle: &str, jour: &str, heure: &str, texte: &str, ou: &str| serde_json::json!({ "cle": cle, "jour": jour, "heure": heure, "texte": texte, "ou": ou });
    [
        (
            "vocabulaire",
            serde_json::json!({
                "mots": mots,
                "remplacements": [["mésonlune", "Maisonlune"], ["tsiori", "Tsiory"], ["i copa", if long.is_empty() { "Ikopa" } else { long }]],
            }),
        ),
        (
            "historique",
            serde_json::json!([
                phrase("4", "Aujourd'hui", "14:32", "Bonjour Tsiory, je vous envoie le devis corrigé avant ce soir.", "messagerie"),
                phrase("3", "Aujourd'hui", "14:20", if long.is_empty() { "Pouvez-vous me confirmer la date de la visite ?" } else { long }, "messagerie"),
                phrase("2", "Hier", "11:05", "Merci pour votre retour, la nouvelle page est en ligne.", "navigateur, non tapé, laissé dans le presse-papiers"),
                phrase("1", "Vendredi 25 décembre", "10:41", "Penser à rappeler l'imprimeur pour les affiches.", "notepad"),
            ]),
        ),
        (
            "reunions",
            serde_json::json!([
                { "dossier": "a", "titre": if long.is_empty() { "Point hebdo produit" } else { long }, "detail": "Aujourd'hui, 14:03, 42 min, 3 personnes", "a_verifier": 5 },
                { "dossier": "b", "titre": "Atelier page d'accueil", "detail": "Hier, 10:00, 1 h 05 min, 3 personnes", "a_verifier": 0 },
                { "dossier": "c", "titre": "Préparation du séminaire", "detail": "Vendredi 25 décembre, 16:30, 28 min, 2 personnes", "a_verifier": 0 },
            ]),
        ),
        ("voix", serde_json::json!([{ "id": "v1", "nom": "Tsiory", "detail": "4 réunions, dernière : hier" }, { "id": "v2", "nom": "Odalie Renn", "detail": "1 réunion, dernière : mardi 15 décembre" }])),
    ]
}

/// Compte rendu fictif, écrit puis relu comme un vrai.
fn compte_rendu(texte: &str) -> super::donnees::CompteRendu {
    let d = std::env::temp_dir().join(format!("sooavoice-essai-reunion-{}", std::process::id()));
    let nom = super::donnees::tests::ecrire(&d, "Point hebdo produit", 28, texte);
    let c = super::donnees::compte_rendu(&d, &nom, chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    c
}

struct Essai {
    fenetre: Option<Fenetre>,
    recus: Receiver<AppEvent>,
    dossier: PathBuf,
}

impl Essai {
    fn ouvrir(nom: &str, taille: (i32, i32), e: &Etat) -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        paint::OFFSCREEN.with(|o| o.set(true));
        // SAFETY : COM de ce fil d'essai.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        crate::ui::theme::force_dark(Some(e.sombre));
        let (tx, recus) = crossbeam_channel::unbounded();
        let dossier = std::env::temp_dir().join(format!("sooavoice-essai-{nom}-{}", std::process::id()));
        let fenetre = Fenetre::ouvrir(Some((0, 0, taille.0, taille.1)), &dossier, EventSink::detached(tx)).unwrap();
        let s = Self { fenetre: Some(fenetre), recus, dossier };
        s.attendre("page prête", || s.nav().est_prete());
        s.montrer(e);
        s
    }
    fn fenetre(&self) -> &Fenetre {
        self.fenetre.as_ref().unwrap()
    }
    fn nav(&self) -> &Navigateur {
        self.fenetre().essai().1
    }
    fn attendre(&self, quoi: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(20), "{quoi} : trop long ; reçu {:?}", self.recus.try_iter().collect::<Vec<_>>());
            pump(20);
        }
    }
    fn montrer(&self, e: &Etat) {
        self.fenetre().montrer(e);
        self.js("document.fonts.ready.then(() => 0)");
        pump(150);
    }
    fn donner(&self, long: &str) {
        for (nom, v) in listes(long) {
            self.fenetre().donner(&donnees(nom, &v));
        }
        pump(80);
    }
    /// Prochaine demande validée de la page.
    fn demande(&self) -> (u64, Demande) {
        for _ in 0..200 {
            let r = self.recus.try_iter().find_map(|x| match x {
                AppEvent::Principale(Evenement::Demande { id, quoi }) => Some((id, quoi)),
                _ => None,
            });
            if let Some(r) = r {
                return r;
            }
            pump(20);
        }
        panic!("aucune demande reçue")
    }
    /// Fait agir la page ; rend ce que l'application a reçu, et y répond.
    fn agir(&self, code: &str) -> Demande {
        self.js(&format!("{{ {code} }}"));
        let (id, quoi) = self.demande();
        self.fenetre().repondre(id, true, "");
        pump(60);
        quoi
    }
    /// Exécute dans la page ; rend le résultat (JSON).
    fn js(&self, code: &str) -> serde_json::Value {
        let r: Rc<RefCell<Option<String>>> = Rc::default();
        let r2 = r.clone();
        let suite = ExecuteScriptCompletedHandler::create(Box::new(move |e, v| {
            *r2.borrow_mut() = Some(e.map(|()| v).unwrap());
            Ok(())
        }));
        // SAFETY : page vivante sur ce fil.
        unsafe { self.nav().page().ExecuteScript(&HSTRING::from(code), &suite).unwrap() };
        self.attendre("script", || r.borrow().is_some());
        let v = r.borrow_mut().take().unwrap();
        serde_json::from_str(&v).unwrap()
    }
    fn capturer(&self, chemin: &Path) {
        use windows::Win32::System::Com::STGC_DEFAULT;
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
        let fini = Rc::new(std::cell::Cell::new(false));
        let f2 = fini.clone();
        // SAFETY : page vivante sur ce fil ; flux gardé par le rappel jusqu'à la fin.
        unsafe {
            let flux = SHCreateStreamOnFileEx(&HSTRING::from(chemin), 0x1001, 0x80, true, None).unwrap();
            let s = flux.clone();
            let suite = CapturePreviewCompletedHandler::create(Box::new(move |e| {
                e.unwrap();
                s.Commit(STGC_DEFAULT).unwrap();
                f2.set(true);
                Ok(())
            }));
            self.nav().page().CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &flux, &suite).unwrap();
        }
        self.attendre("capture", || fini.get());
    }
    /// Éléments plus larges que leur place, ou qui sortent de la page.
    fn debordements(&self) -> serde_json::Value {
        self.js(
            "(() => { const r = []; const max = document.documentElement.clientWidth; \
             for (const e of document.querySelectorAll('body, .nav, .nav *, .page, .page *, dialog, dialog *')) { \
               if (e.closest('svg') || e.closest('.fl') || !e.getClientRects().length) continue; \
               const b = e.getBoundingClientRect(); \
               const coupe = e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).display !== 'inline' && !['INPUT','SELECT'].includes(e.nodeName); \
               if (coupe || b.right > max + 1 || b.left < -1) r.push(e.nodeName + '.' + e.className + ' ' + e.textContent.slice(0, 40)); \
             } return r; })()",
        )
    }
}

impl Drop for Essai {
    fn drop(&mut self) {
        self.fenetre = None;
        crate::ui::theme::force_dark(None);
        // Le navigateur rend ses fichiers un peu après sa fermeture.
        for _ in 0..40 {
            if std::fs::remove_dir_all(&self.dossier).is_ok() {
                break;
            }
            pump(100);
        }
    }
}

/// Chaque page, en clair et en sombre, à 1160x760 et 900x600, dans target\apercus\principale-*.png,
/// et aucun débordement horizontal, plis ouverts compris.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn apercu_principale() {
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let mut fautes = Vec::new();
    for sombre in [false, true] {
        let e = Etat { sombre, apparence: if sombre { "sombre" } else { "clair" }, ..exemple() };
        for (l, h) in TAILLES {
            let f = Essai::ouvrir("apercu", (l, h), &e);
            let mut photo = |nom: &str| {
                let nom = format!("principale-{nom}-{l}x{h}-{}", if sombre { "sombre" } else { "clair" });
                let d = f.debordements();
                if d != serde_json::json!([]) {
                    fautes.push(format!("{nom} : {d}"));
                }
                f.capturer(&apercu_dir().join(nom + ".png"));
            };
            for p in PAGES {
                f.js(&format!("aller('{p}')"));
                f.donner("");
                photo(p);
                // Bas de la page, plis ouverts.
                f.js("document.querySelectorAll('details').forEach((d) => (d.open = true)); document.getElementById('page').scrollTop = 1e6");
                pump(250);
                if f.js("document.getElementById('page').scrollTop > 0 || !!document.querySelector('details')") == true {
                    photo(&format!("{p}-bas"));
                }
            }
            for (o, nom) in [("Remplacements", "remplacements"), ("Mots à vérifier", "a-verifier")] {
                f.js(&format!("aller('vocabulaire', '{o}')"));
                pump(60);
                photo(nom);
            }
            f.js("aller('vocabulaire', 'Remplacements'); avis = '« rose » est un mot courant : il serait remplacé dans toutes vos dictées. Validez encore pour confirmer.'; \
                  dessiner(); document.querySelector('[data-regle]').value = 'rose'; dire('Enregistré')");
            pump(300);
            photo("remplacement-risque");
            f.js("document.getElementById('dit').className = 'saved'; aller('reunions')");
            f.fenetre().donner(&donnees("compte_rendu", &compte_rendu("Bonjour à tous. On fait le point sur la page d'accueil et sur le séminaire.")));
            pump(120);
            photo("compte-rendu");
            f.js("aller('historique'); changerConservation(7)");
            pump(120);
            photo("confirmation");
            f.js("question = null; aller('reglages', 'Mettre la réunion en pause')");
            f.montrer(&Etat { saisie: Some(Saisie { quoi: "pause", touches: "Ctrl+Alt+Espace".into(), erreur: "Déjà utilisé par une autre action de Sooavoice.".into() }), ..e.clone() });
            photo("raccourci");
            f.montrer(&e);
            f.js("aller('accueil'); champQ.value = 'voix'; dessiner()");
            pump(120);
            photo("recherche");
            f.js("champQ.value = ''; dessiner()");
            let long = "Un nom de matériel ou une phrase très longue sans fin ".repeat(4) + &"mot-sans-espace".repeat(12);
            let situations = [
                ("demarrage", Etat { moteur: (&crate::types::BackendState::Loading).into(), ..e.clone() }),
                ("panne", Etat { mode: "coupe", moteur: (&crate::types::BackendState::Unavailable { reason: "modèle introuvable".into() }).into(), ..e.clone() }),
                ("secours", Etat { moteur: (&crate::types::BackendState::CpuFallback { reason: "carte graphique trop lente".into() }).into(), ..e.clone() }),
                ("reunion", Etat { mode: "coupe", reunion: Reunion { etat: "en_cours", titre: long.clone() }, ..e.clone() }),
                (
                    "textes-longs",
                    Etat {
                        erreur: Some(long.clone()),
                        reunions: super::etat::ReglagesReunions { dossier: format!("C:\\{long}"), mon_nom: long.clone(), ..e.reunions.clone() },
                        dictees: e.dictees.iter().map(|d| super::etat::Dictee { texte: long.clone(), ..d.clone() }).collect(),
                        ..e.clone()
                    },
                ),
            ];
            for (nom, s) in situations {
                f.js("aller('accueil')");
                f.montrer(&s);
                photo(nom);
                // Les autres pages dans la même situation : débordements seulement, sauf en réunion.
                for p in &PAGES[1..] {
                    f.js(&format!("aller('{p}'); document.querySelectorAll('details').forEach((d) => (d.open = true))"));
                    f.donner(if nom == "textes-longs" { &long } else { "" });
                    if (nom == "reunion" && ["dictee", "reunions", "pilote"].contains(p)) || (nom == "textes-longs" && *p != "pilote") {
                        photo(&format!("{nom}-{p}"));
                    }
                }
            }
            // Valeurs de config.toml hors des choix, tout coupé, listes vides.
            let mut a_part = Etat { historique_actif: false, historique_jours: 45, delai_silence: 7, correction_auto: false, ..e.clone() };
            a_part.commandes.mots = 9;
            a_part.commandes.efface = false;
            a_part.pilote.confirmations = "jamais";
            a_part.pilote.voix_vitesse = 1.1;
            a_part.pilote.voix = false;
            a_part.reunions.dossier_choisi = true;
            f.montrer(&a_part);
            f.js("Object.assign(L, { vocabulaire: { mots: [], remplacements: [] }, historique: [], reunions: [], voix: [] })");
            for p in &PAGES[1..6] {
                f.js(&format!("aller('{p}'); document.querySelectorAll('details').forEach((d) => (d.open = true))"));
                pump(150);
                photo(&format!("a-part-{p}"));
            }
        }
    }
    assert!(fautes.is_empty(), "débordements :\n{}", fautes.join("\n"));
}

/// Vraie page : une demande arrive validée, la réponse s'affiche, un refus ramène l'état réel, le
/// texte en cours de saisie survit à un changement d'état, rien n'est demandé à l'extérieur, et la
/// fermeture arrête le navigateur.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn page_aller_retour() {
    use windows::Win32::Foundation::{HWND, LPARAM, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetWindowThreadProcessId};
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let mut e = exemple();
    let f = Essai::ouvrir("retour", TAILLES[0], &e);
    // Valeur voulue, une seule fois malgré le double clic.
    f.js("{ const b = document.querySelector('.quick .sw'); b.click(); b.click(); }");
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Regler(Reglage::CorrectionAuto(false)));
    pump(200);
    assert!(f.recus.try_iter().next().is_none(), "le deuxième clic est parti aussi");
    // La page n'a rien changé d'elle-même.
    let coche = || f.js("document.querySelector('.quick .sw').getAttribute('aria-checked')");
    assert_eq!(coche(), "true");
    e.correction_auto = false;
    f.montrer(&e);
    f.fenetre().repondre(id, true, "Enregistré");
    pump(200);
    assert_eq!(coche(), "false");
    assert_eq!(f.js("document.getElementById('dit').textContent"), "Enregistré");

    // Refus : le choix cliqué revient à l'état réel.
    f.js("document.querySelector('.modes input[value=pilote]').click()");
    let (id, _) = f.demande();
    f.fenetre().repondre(id, false, "Impossible pour le moment.");
    pump(200);
    assert_eq!(f.js("document.querySelector('.modes input:checked').value"), "dictee");

    // Texte en cours de saisie gardé, et champ signalé à l'application (dictée permise).
    f.js("{ const c = document.querySelector('[data-mot]'); c.focus(); c.value = 'Kergu'; signalerChamp(); }");
    pump(200);
    assert!(crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed));
    e.mode = "coupe";
    f.montrer(&e);
    assert_eq!(f.js("document.activeElement.value"), "Kergu");
    assert_eq!(f.js("document.querySelector('.hero h1').textContent"), "Micro coupé");

    // Recherche : le résultat ouvre sa page, déplie son bloc et prend le clavier.
    f.js("champQ.value = 'linux'; dessiner(); document.querySelector('.res').click()");
    assert_eq!(f.js("[document.querySelector('.ph h1').textContent, document.querySelector('[data-pli=rares]').open, document.activeElement.textContent]"),
        serde_json::json!(["Réglages", true, "Associer un autre…"]));
    pump(100);
    assert!(!crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed), "le curseur n'est plus dans un champ");
    f.js("aller('accueil')");

    // Chaque commande des pages envoie sa demande, validée par le pont.
    f.donner("");
    f.js("aller('historique')");
    pump(100);
    assert!(f.recus.try_iter().any(|x| matches!(x, AppEvent::Principale(Evenement::Vue(Vue::Historique)))), "la page montrée est annoncée");
    let avant = std::mem::replace(&mut e.correction_auto, true);
    f.montrer(&e);
    toutes_les_commandes(&f);
    e.correction_auto = avant;
    f.montrer(&e);

    // Remplacement risqué : l'avertissement reste sous le formulaire, avec le texte saisi.
    f.js("aller('vocabulaire', 'Remplacements'); { const [a, b] = document.querySelectorAll('[data-regle]'); a.value = 'rose'; b.value = 'Roze'; a.form.requestSubmit(); }");
    let (id, quoi) = f.demande();
    let regle = crate::types::Replacement { from: "rose".into(), to: "Roze".into() };
    assert_eq!(quoi, Demande::Agir(Action::Remplacer(regle.clone())));
    f.fenetre().repondre(id, false, "« rose » est un mot courant.");
    pump(150);
    assert_eq!(f.js("[document.querySelector('.err').textContent, document.querySelector('[data-regle]').value]"), serde_json::json!(["« rose » est un mot courant.", "rose"]));
    f.js("document.querySelector('[data-regle]').form.requestSubmit()");
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Agir(Action::Remplacer(regle)), "la même demande repart");
    f.fenetre().repondre(id, true, "Ajouté");
    pump(150);
    assert_eq!(f.js("[document.querySelector('.err').textContent, document.querySelector('[data-regle]').value]"), serde_json::json!(["", ""]));

    // Saisie d'un raccourci : la page envoie les touches, montre la réponse, et Échap annule.
    let touche = |code: &str| f.js(&format!("dialogue.querySelector('.capt').dispatchEvent(new KeyboardEvent('keydown', {{ bubbles: true, cancelable: true, {code} }}))"));
    let saisie = |touches: &str, erreur: &str| Some(Saisie { quoi: "pause", touches: touches.into(), erreur: erreur.into() });
    e.saisie = saisie("", "");
    f.montrer(&e);
    assert_eq!(f.js("[dialogue.open, document.activeElement.className, dialogue.querySelector('.pr').disabled]"), serde_json::json!([true, "capt", true]));
    touche("key: 'Control', keyCode: 17, ctrlKey: true");
    touche("key: 'p', keyCode: 80, ctrlKey: true, altKey: true");
    let (id, quoi) = f.demande();
    let t = crate::win::hotkeys::Touches { ctrl: true, alt: true, maj: false, win: false, vk: 80 };
    assert_eq!(quoi, Demande::Agir(Action::Touches(t)), "la touche de modification seule n'est pas envoyée");
    f.fenetre().repondre(id, true, "");
    e.saisie = saisie("Ctrl+Alt+P", "");
    f.montrer(&e);
    assert_eq!(f.js("[dialogue.querySelector('.capt').textContent, dialogue.querySelector('.pr').disabled]"), serde_json::json!(["Ctrl+Alt+P", false]));
    assert_eq!(f.agir("dialogue.querySelector('.pr').click()"), Demande::Agir(Action::ValiderRaccourci));
    e.saisie = saisie("Ctrl+M", "Déjà utilisé.");
    f.montrer(&e);
    assert_eq!(f.js("dialogue.querySelector('.pr').disabled"), true, "un raccourci refusé ne s'enregistre pas");
    assert_eq!(f.agir("dialogue.dispatchEvent(new Event('cancel', { cancelable: true }))"), Demande::Agir(Action::AnnulerRaccourci));
    assert_eq!(f.agir("window.dispatchEvent(new Event('blur'))"), Demande::Agir(Action::AnnulerRaccourci), "fenêtre quittée");
    e.saisie = None;
    f.montrer(&e);
    assert_eq!(f.js("dialogue.open"), false);

    // Compte rendu : du texte, jamais du HTML.
    let html = "<img src=x onerror=alert(1)><b>gras</b>";
    f.js("aller('reunions')");
    f.fenetre().donner(&donnees("compte_rendu", &compte_rendu(html)));
    pump(150);
    assert_eq!(f.js("[document.querySelector('.ph h1').textContent, document.querySelector('.lire p').lastChild.data, document.querySelectorAll('.lire img, .lire b').length]"),
        serde_json::json!(["Point hebdo produit", html, 0]));
    f.js("document.querySelector('.retour button').click()");
    assert_eq!(f.js("document.querySelector('.ph h1').textContent"), "Réunions");
    pump(100);
    f.js("aller('accueil')");
    let _ = f.recus.try_iter().count();

    // Du HTML dans une dictée reste du texte.
    e.dictees[0].texte = "<img src=x onerror=alert(1)><b>gras</b>".into();
    f.montrer(&e);
    assert_eq!(f.js("document.querySelector('.line .l').textContent"), e.dictees[0].texte.as_str());
    assert_eq!(f.js("document.querySelectorAll('.line img, .line b').length"), 0);

    // Tout vient de l'application ; le reste est bloqué par la CSP.
    let ailleurs = f.js(&format!("performance.getEntriesByType('resource').map((r) => r.name).filter((n) => !n.startsWith('{ORIGINE}'))"));
    assert_eq!(ailleurs, serde_json::json!([]));
    f.js("window.bloque = 0; document.addEventListener('securitypolicyviolation', () => (window.bloque += 1)); fetch('https://ailleurs.invalid/').catch(() => 0); 0");
    pump(300);
    assert_eq!(f.js("window.bloque"), 1);

    // La page appartient au processus du navigateur, mais ses clics sont à nous.
    let (hwnd, nav) = f.fenetre().essai();
    unsafe extern "system" fn une(h: HWND, l: LPARAM) -> windows::core::BOOL {
        // SAFETY : `l` pointe sur le vecteur ci-dessous.
        unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut enfants: Vec<HWND> = Vec::new();
    let mut pid = 0u32;
    // SAFETY : énumération synchrone ; page vivante.
    unsafe {
        let _ = EnumChildWindows(Some(hwnd), Some(une), LPARAM(&mut enfants as *mut _ as isize));
        nav.page().BrowserProcessId(&mut pid).unwrap();
    }
    let etrangers: Vec<_> = enfants
        .iter()
        .filter(|h| {
            let mut p = 0;
            // SAFETY : lecture.
            unsafe { GetWindowThreadProcessId(**h, Some(&mut p)) };
            p != std::process::id()
        })
        .collect();
    assert!(!etrangers.is_empty(), "la page devrait appartenir à msedgewebview2.exe");
    assert!(etrangers.iter().all(|h| crate::win::userinput::tests::a_nous(**h)));

    // Fermer arrête le navigateur et oublie le champ actif.
    // SAFETY : processus vivant, simple attente.
    let p = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap() };
    drop(f);
    assert!(!crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed));
    // SAFETY : handle valide, fermé ensuite.
    unsafe {
        assert_eq!(WaitForSingleObject(p, 10_000), WAIT_OBJECT_0, "le navigateur tourne encore");
        let _ = windows::Win32::Foundation::CloseHandle(p);
    }
}

/// Actionne chaque interrupteur, choix, liste et bouton des pages : aucun ne doit être sans effet, et
/// tout ce qui part doit être accepté par le pont.
fn toutes_les_commandes(f: &Essai) {
    let mut reglages: Vec<Reglage> = Vec::new();
    let mut actions: Vec<Action> = Vec::new();
    for p in PAGES {
        for onglet in if p == "vocabulaire" { &["mots", "remplacements"][..] } else { &[""][..] } {
            let ouvrir = format!("aller('{p}'); if ('{onglet}') choisirOnglet('{onglet}'); document.querySelectorAll('details').forEach((d) => (d.open = true));");
            f.js(&format!("{{ {ouvrir} }}"));
            pump(60);
            const TOUS: &str = "[...document.querySelectorAll('#page button, #page select, #page input[type=radio]')].filter((c) => !c.disabled && !(c.type === 'radio' && c.checked) && c.role !== 'tab')";
            let n = f.js(&format!("{TOUS}.length")).as_u64().unwrap();
            for i in 0..n {
                f.js(&format!("{{ {ouvrir} }}"));
                let avant = f.recus.try_iter().count();
                let _ = avant;
                // Une liste prend une autre valeur ; un formulaire est d'abord rempli.
                let nom = f.js(&format!(
                    "(() => {{ const c = {TOUS}[{i}]; const page0 = document.querySelector('#page h1').textContent; \
                       for (const x of (c.form || {{ elements: [] }}).elements) if (x.type === 'text') x.value = 'Essai' + [...c.form.elements].indexOf(x); \
                       if (c.nodeName === 'SELECT') {{ c.selectedIndex = c.selectedIndex === 0 ? 1 : 0; c.dispatchEvent(new Event('change', {{ bubbles: true }})); }} else c.click(); \
                       const q = question; if (q) document.querySelector('dialog .pr').click(); \
                       const ailleurs = document.querySelector('#page h1').textContent !== page0; \
                       return [(c.getAttribute('aria-label') || c.textContent || c.name || '').slice(0, 60), ailleurs]; }})()"
                ));
                if nom[1] == true {
                    continue; // un lien vers une autre page
                }
                pump(30);
                let recu: Vec<_> = (0..40)
                    .find_map(|_| {
                        let r: Vec<_> = f.recus.try_iter().filter_map(|x| match x { AppEvent::Principale(Evenement::Demande { id, quoi }) => Some((id, quoi)), _ => None }).collect();
                        if r.is_empty() { pump(20); None } else { Some(r) }
                    })
                    .unwrap_or_else(|| panic!("{p} {onglet} : {nom} sans effet"));
                assert_eq!(recu.len(), 1, "{p} : {nom}");
                for (id, quoi) in recu {
                    f.fenetre().repondre(id, true, "");
                    match quoi {
                        Demande::Regler(r) => reglages.push(r),
                        Demande::Agir(a) => actions.push(a),
                    }
                }
                pump(20);
            }
        }
    }
    let genre = |t: String| t.split(['(', ' ', '{']).next().unwrap_or_default().to_string();
    let vus: std::collections::BTreeSet<String> = reglages.iter().map(|r| genre(format!("{r:?}"))).collect();
    // `MonNom` part d'un champ de texte, essayé à part.
    assert_eq!(vus.len(), 29 - 1, "réglages jamais envoyés ? {vus:?}");
    for c in [Commande::Colle, Commande::Efface, Commande::EffaceTout, Commande::Entree, Commande::Corrige] {
        assert!(reglages.iter().any(|r| matches!(r, Reglage::Commande(x, _) if *x == c)), "{c:?}");
    }
    let vues: std::collections::BTreeSet<String> = actions.iter().map(|a| genre(format!("{a:?}"))).collect();
    eprintln!("réglages : {vus:?}\nactions : {vues:?}");
    for a in ["AjouterMot", "ChoisirDossierReunions", "Copier", "CopierHistorique", "DemarrerReunion", "LireReunion", "Ouvrir", "RaccourcisOrigine", "Remplacer", "RetirerMot", "RetirerRemplacement", "SaisirRaccourci", "SupprimerVoix"] {
        assert!(vues.contains(a), "{a} jamais demandé : {vues:?}");
    }
    assert_eq!(
        f.agir("aller('reunions'); const c = document.querySelector('[data-val]'); c.value = ' Odalie '; c.dispatchEvent(new Event('change'))"),
        Demande::Regler(Reglage::MonNom("Odalie".into()))
    );
}

/// Fermée pendant que le navigateur se crée : aucun plantage, aucune panne annoncée.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn fermeture_pendant_la_creation() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    paint::OFFSCREEN.with(|o| o.set(true));
    // SAFETY : COM de ce fil d'essai.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
    let dossier = std::env::temp_dir().join(format!("sooavoice-essai-fermeture-{}", std::process::id()));
    // Dossier impossible (un fichier à sa place) : erreur rendue, l'App se rabat sur ses dialogues.
    let fichier = std::env::temp_dir().join(format!("sooavoice-essai-fichier-{}", std::process::id()));
    std::fs::write(&fichier, "x").unwrap();
    assert!(Fenetre::ouvrir(None, &fichier, EventSink::detached(crossbeam_channel::unbounded().0)).is_err());
    let _ = std::fs::remove_file(&fichier);
    for attente in [0, 60, 200] {
        let (tx, recus) = crossbeam_channel::unbounded();
        let t = Instant::now();
        let f = Fenetre::ouvrir(None, &dossier, EventSink::detached(tx)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "l'ouverture ne doit pas attendre le navigateur");
        pump(attente);
        drop(f);
        pump(1500);
        let pannes: Vec<_> = recus.try_iter().filter(|e| matches!(e, AppEvent::Principale(Evenement::Panne(_)))).collect();
        assert!(pannes.is_empty(), "{pannes:?}");
    }
    let _ = std::fs::remove_dir_all(&dossier);
}
