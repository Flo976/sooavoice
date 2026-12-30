//! Essais de la page : fichiers servis (toujours), et vraie fenêtre hors écran (ignorés, à la demande).

use super::etat::tests::exemple;
use super::etat::{Etat, Reunion, Saisie};
use super::pont::{Action, Commande, Demande, Reglage, Vue, donnees};
use super::fichiers::fichier;
use super::webview::{Navigateur, ORIGINE, version};
use super::{Evenement, Fenetre, Genre};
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
    String::from_utf8(fichier(nom, Genre::Principale, false).unwrap().0).unwrap()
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
        assert!(fichier(d, Genre::Principale, false).is_some(), "{d} n'est pas servi");
    }
    assert!(fichier("../config.toml", Genre::Principale, false).is_none() && fichier("app.js?x", Genre::Principale, false).is_none());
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
    assert!(String::from_utf8(fichier("", Genre::Principale, true).unwrap().0).unwrap().contains("data-theme=\"sombre\""));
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

fn champ_de_page() -> bool {
    crate::win::foreground::CHAMP_DE_PAGE.load(std::sync::atomic::Ordering::Relaxed) != 0
}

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
                phrase("4", "Aujourd'hui", "14:32", "Bonjour Tsiory, je vous envoie le devis corrigé avant ce soir.", "Outlook"),
                phrase("3", "Aujourd'hui", "14:20", if long.is_empty() { "Pouvez-vous me confirmer la date de la visite ?" } else { long }, "Outlook"),
                phrase("2", "Hier", "11:05", "Merci pour votre retour, la nouvelle page est en ligne.", "Chrome, non tapé, laissé dans le presse-papiers"),
                phrase("1", "Vendredi 25 décembre", "10:41", "Penser à rappeler l'imprimeur pour les affiches.", "Bloc-notes"),
            ]),
        ),
        (
            "reunions",
            serde_json::json!([
                { "dossier": "a", "titre": if long.is_empty() { "Point hebdo produit" } else { long }, "detail": "Aujourd'hui, 14:03, 42 min, 3 personnes" },
                { "dossier": "b", "titre": "Atelier page d'accueil", "detail": "Hier, 10:00, 1 h 05 min, 3 personnes" },
                { "dossier": "c", "titre": "Préparation du séminaire", "detail": "Vendredi 25 décembre, 16:30, 28 min, 2 personnes" },
            ]),
        ),
        ("voix", serde_json::json!([{ "id": "v1", "nom": "Tsiory", "detail": "4 réunions, dernière : hier" }, { "id": "v2", "nom": "Odalie Renn", "detail": "1 réunion, dernière : mardi 15 décembre" }])),
    ]
}

/// Liste de mots fictive, comme la maquette. `faits` : premiers mots déjà traités.
fn mots(ecoute: bool, faits: usize) -> super::etat::Mots {
    use super::etat::LigneMot;
    let l = |id, entendu: &str, proposition: &str, fois, avant: &str, apres: &str| LigneMot {
        id,
        entendu: entendu.into(),
        proposition: proposition.into(),
        fois,
        avant: avant.into(),
        apres: apres.into(),
        remplacable: true,
        ..Default::default()
    };
    let mut lignes = vec![
        l(1, "Kervadeck", "Kervadec", 3, "On voit ça avec ", " pour le devis de la salle."),
        LigneMot { deja_corrige: true, ..l(2, "Solenne Brian", "Solenn Briand", 2, "La page de ", " est prête.") },
        LigneMot { courant: true, remplacable: false, ..l(3, "Rose", "Roze", 1, "Demandez à madame ", " de relire la page.") },
        l(4, "Ambohimangue", "Ambohimanga", 1, "On part à ", " demain."),
        l(5, "Tikéo", "", 4, "Et puis ", " a promis de rappeler."),
    ];
    for (l, (sort, bon, retenu)) in lignes.iter_mut().zip([("corrige", "Kervadec", true), ("juste", "Solenne Brian", true), ("ignore", "Rose", false), ("corrige", "Ambohimanga", true), ("ignore", "Tikéo", false)]).take(faits) {
        (l.sort, l.bon, l.retenu) = (sort, bon.into(), retenu);
    }
    super::etat::Mots { dossier: "a".into(), titre: "Point hebdo produit".into(), quand: "aujourd'hui".into(), retenir: true, ecoute, lignes }
}

fn fin(etape: &'static str) -> super::etat::Fin {
    super::etat::Fin { etape, titre: "Point hebdo produit".into(), detail: "42 min, 3 personnes".into(), son_efface: etape == "fini", ..Default::default() }
}

/// Compte rendu fictif, écrit puis relu comme un vrai.
fn compte_rendu(texte: &str) -> super::donnees::CompteRendu {
    let d = std::env::temp_dir().join(format!("sooavoice-essai-reunion-{}", std::process::id()));
    let nom = super::donnees::tests::ecrire(&d, "Point hebdo produit", 28, texte);
    let c = super::donnees::compte_rendu(&d, &nom, chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    c
}

/// Résumé fictif d'une réunion de cinq paragraphes (voir [`compte_rendu`]).
fn resume_fictif() -> super::resume::VueResume {
    use super::resume::{Passage, VueLigne, VueResume, VueRubrique};
    let l = |qui: &str, texte: &str, quand: &str, tours: &[usize]| VueLigne {
        qui: qui.into(),
        quand: quand.into(),
        texte: texte.into(),
        passages: tours.iter().map(|t| Passage { heure: format!("14:0{}", t + 3), tour: *t }).collect(),
    };
    let r = |cle, titre, vide, lignes| VueRubrique { cle, titre, vide, lignes };
    VueResume {
        dossier: String::new(),
        existe: true,
        mention: crate::meeting::resume::MENTION,
        rubriques: vec![
            r("resume", "En bref", "", vec![l("", "Le bouton de contact remonte en haut de la page d'accueil.", "", &[0, 1]), l("", "Le repas du séminaire reste à choisir.", "", &[4])]),
            r("points", "Points abordés", "", vec![l("", "Place du bouton de contact sur la page d'accueil", "", &[0]), l("", "Salle et repas du séminaire", "", &[2])]),
            r("decisions", "Décisions", "Aucune décision relevée.", vec![l("", "Remonter le bouton de contact en haut de la page", "", &[0, 1])]),
            r(
                "actions",
                "Qui fait quoi",
                "Aucune tâche relevée.",
                vec![l("Tsiory", "Modifier la page d'accueil", "vendredi", &[2]), l("Intervenant 2", "Relancer la salle pour le devis", "demain matin", &[1]), l("", "Envoyer le programme à tout le monde", "", &[4])],
            ),
            r("questions", "Questions ouvertes", "", vec![l("", "Traiteur ou restaurant pour le repas ?", "", &[4])]),
        ],
        ..Default::default()
    }
}

struct Essai {
    fenetre: Option<Fenetre>,
    recus: Receiver<AppEvent>,
    dossier: PathBuf,
}

impl Essai {
    fn ouvrir(nom: &str, taille: (i32, i32), e: &Etat) -> Self {
        Self::ouvrir_genre(Genre::Principale, nom, taille, e)
    }
    fn ouvrir_genre(genre: Genre, nom: &str, taille: (i32, i32), e: &Etat) -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        paint::OFFSCREEN.with(|o| o.set(true));
        // SAFETY : COM de ce fil d'essai.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        crate::ui::theme::force_dark(Some(e.sombre));
        let (tx, recus) = crossbeam_channel::unbounded();
        let dossier = std::env::temp_dir().join(format!("sooavoice-essai-{nom}-{}", std::process::id()));
        let fenetre = Fenetre::ouvrir(genre, Some((0, 0, taille.0, taille.1)), &dossier, EventSink::detached(tx)).unwrap();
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
                AppEvent::Principale(Evenement::Demande { id, quoi }) | AppEvent::Fin(Evenement::Demande { id, quoi }) => Some((id, quoi)),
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
            let mut r = compte_rendu("Bonjour à tous. On fait le point sur la page d'accueil et sur le séminaire.");
            r.resume = super::resume::VueResume { dossier: r.dossier.clone(), ..resume_fictif() };
            f.fenetre().donner(&donnees("compte_rendu", &r));
            pump(120);
            photo("resume");
            f.js("document.getElementById('page').scrollTop = 1e6");
            pump(120);
            photo("resume-bas");
            f.js("document.getElementById('page').scrollTop = 0");
            let resume = |etape, part, texte: &str| Etat { resumes: vec![super::etat::Resume { dossier: r.dossier.clone(), etape, part, texte: texte.into() }], ..e.clone() };
            r.resume.perime = true;
            f.fenetre().donner(&donnees("resume", &r.resume));
            pump(120);
            photo("resume-a-refaire");
            f.fenetre().donner(&donnees("resume", &super::resume::VueResume { dossier: r.dossier.clone(), ..Default::default() }));
            f.montrer(&resume("redaction", 40, ""));
            photo("resume-redaction");
            f.montrer(&resume("modele", 0, "Pour le télécharger (2,7 Go) : menu Démarrer « Sooavoice - télécharger le correcteur »."));
            photo("resume-sans-modele");
            f.montrer(&e);
            let mut c = compte_rendu("On voit ça avec Kervadeck pour le devis de la salle. Demandez à madame Rose de relire la page.");
            c.dossier = "a".into();
            for t in &mut c.tours {
                t.morceaux = crate::meeting::mots::souligner(&t.texte, &mots_douteux());
            }
            f.js("aller('reunions')");
            f.fenetre().donner(&donnees("compte_rendu", &c));
            pump(120);
            photo("compte-rendu-mots");
            f.montrer(&Etat { mots: Some(mots(false, 0)), ..e.clone() });
            f.js("aller('vocabulaire', 'Mots à vérifier')");
            photo("mots");
            f.js("motOuvert = 3; dessiner()");
            photo("mot-courant");
            f.montrer(&e);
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
                ("secours", Etat { moteur: (&crate::types::BackendState::CpuFallback { reason: "GPU trop occupé (médiane 1800 ms sur 5 phrases)".into() }).into(), ..e.clone() }),
                (
                    "interrompue",
                    Etat {
                        interrompue: Some(super::etat::Interrompue {
                            id: "20261229-162109".into(),
                            titre: "Point hebdo produit".into(),
                            detail: "29/12/2026 à 16:21, 42 min enregistrées".into(),
                        }),
                        ..e.clone()
                    },
                ),
                ("maj", Etat { maj: maj(""), ..e.clone() }),
                ("maj-page", Etat { maj: super::etat::Maj { installable: false, ..maj("") }, ..e.clone() }),
                ("maj-telechargement", Etat { maj: super::etat::Maj { pourcent: 42, ..maj("telechargement") }, ..e.clone() }),
                ("maj-installation", Etat { maj: maj("installation"), ..e.clone() }),
                ("maj-prete", Etat { maj: super::etat::Maj { empeche: "Une réunion est en cours. Vous pourrez mettre à jour après.", ..maj("prete") }, reunion: Reunion { etat: "en_cours", titre: "Point hebdo produit".into() }, ..e.clone() }),
                ("maj-erreur", Etat { maj: super::etat::Maj { erreur: crate::maj::Echec::Empreinte.to_string(), ..maj("") }, ..e.clone() }),
                ("maj-longue", Etat { maj: super::etat::Maj { nouveautes: vec![long.chars().take(110).collect(); 3], ..maj("") }, ..e.clone() }),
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

/// Version proposée, à cette étape. Nouveautés inventées, avec du HTML qui doit rester du texte.
fn maj(etape: &'static str) -> super::etat::Maj {
    super::etat::Maj {
        active: true,
        etape,
        version: "9.2.0".into(),
        nouveautes: vec!["Recherche dans toutes les réunions".into(), "<b>Résumé</b> à la fin de chaque réunion".into()],
        taille: 580,
        installable: true,
        resultat: "Sooavoice 9.2.0 est disponible.".into(),
        ..Default::default()
    }
}

/// Bandeau de mise à jour : boutons, raison du refus, et nouveautés du réseau en texte brut.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn page_mise_a_jour() {
    use super::etat::Maj;
    use super::pont::ActionMaj;
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let e = exemple();
    let f = Essai::ouvrir("maj", TAILLES[0], &e);
    let montrer = |m: Maj| f.montrer(&Etat { maj: m, ..e.clone() });
    let vu = || f.js("(document.querySelector('.maj') || {}).textContent || ''").as_str().unwrap().to_string();
    let clic = |t: &str| f.agir(&format!("[...document.querySelectorAll('#page button')].find((b) => b.textContent === '{t}').click()"));
    let demande = |a| Demande::Agir(Action::Maj(a));
    assert_eq!(vu(), "", "rien à proposer");
    montrer(maj(""));
    let t = vu();
    assert!(t.contains("Sooavoice 9.2.0 est disponible") && t.contains("<b>Résumé</b>") && t.contains("580 Mo"), "{t}");
    assert_eq!(f.js("document.querySelectorAll('.maj ul li').length + ' ' + document.querySelectorAll('.maj li b').length"), "2 0", "du texte, jamais du HTML");
    assert_eq!(clic("Mettre à jour"), demande(ActionMaj::MettreAJour));
    assert_eq!(clic("Plus tard"), demande(ActionMaj::PlusTard));
    montrer(Maj { empeche: "Une réunion est en cours.", ..maj("") });
    assert_eq!(f.js("document.querySelector('.maj .pr').disabled"), true);
    assert!(vu().contains("Une réunion est en cours."));
    montrer(Maj { installable: false, ..maj("") });
    assert_eq!(clic("Voir la page"), demande(ActionMaj::Page));
    montrer(Maj { pourcent: 42, ..maj("telechargement") });
    assert!(vu().contains(": 42 %"));
    montrer(Maj { pourcent: 57, ..maj("telechargement") });
    assert_eq!(f.js("document.querySelector('.maj progress').value"), 57, "la barre avance");
    assert_eq!(clic("Annuler"), demande(ActionMaj::Annuler));
    montrer(maj("installation"));
    assert_eq!(f.js("document.querySelectorAll('.maj button').length"), 0, "plus rien à annuler");
    montrer(Maj { plus_tard: true, ..maj("") });
    assert_eq!(vu(), "");
    // Réglages : l'information reste, et ramène au bandeau.
    f.js("aller('reglages')");
    assert_eq!(clic("Chercher maintenant"), demande(ActionMaj::Chercher));
    assert_eq!(clic("Voir"), demande(ActionMaj::Montrer));
    assert_eq!(f.js("document.querySelector('.hero') !== null"), true);
    montrer(Maj::default());
    f.js("aller('reglages')");
    assert_eq!(f.js("[...document.querySelectorAll('#page button')].find((b) => b.textContent === 'Chercher maintenant').disabled"), true, "réglage éteint");
}

/// « Signaler un problème » : ce que la page montre et demande, sur un rapport fait de secrets, et ses
/// images (target\apercus\rapport-*.png).
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn apercu_principale_rapport() {
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let rapport = crate::rapport::tests::exemple();
    let agir = Demande::Agir;
    let mut fautes = Vec::new();
    for sombre in [false, true] {
        let e = Etat { sombre, ..exemple() };
        for (l, h) in TAILLES {
            let f = Essai::ouvrir("rapport", (l, h), &e);
            let mut photo = |nom: &str| {
                let nom = format!("rapport-{nom}-{l}x{h}-{}", if sombre { "sombre" } else { "clair" });
                let d = f.debordements();
                if d != serde_json::json!([]) {
                    fautes.push(format!("{nom} : {d}"));
                }
                f.capturer(&apercu_dir().join(nom + ".png"));
            };
            f.js("aller('reglages', 'Signaler un problème')");
            pump(120);
            photo("reglages");
            let preparer = agir(Action::PreparerRapport);
            assert_eq!(f.agir("[...document.querySelectorAll('.btn')].find((b) => b.textContent === 'Signaler…').click()"), preparer);
            assert_eq!(f.js("document.querySelector('.creer .btn').disabled"), true, "rien à créer avant d'avoir montré");
            photo("preparation");
            f.fenetre().donner(&donnees("rapport", &rapport));
            pump(120);
            assert_eq!(f.js("document.querySelector('pre.rapport').textContent"), serde_json::json!(rapport), "tout le rapport, tel quel");
            crate::rapport::tests::sans_secret(f.js("document.body.innerText").as_str().unwrap(), "la page");
            photo("pret");
            // Le texte tapé survit à un nouveau dessin, et on peut y dicter.
            f.js("document.getElementById('faisiez').focus(); document.getElementById('faisiez').value = 'Je réduisais la fenêtre.\\nPuis plus rien.'; signalerChamp()");
            f.montrer(&e);
            pump(200);
            assert!(champ_de_page());
            let creer = "document.querySelector('.creer .btn').click()";
            // Double clic : une seule demande.
            assert_eq!(f.agir(&format!("{creer}; {creer}")), agir(Action::CreerRapport("Je réduisais la fenêtre.\nPuis plus rien.".into())));
            assert!(!f.recus.try_iter().any(|x| matches!(x, AppEvent::Principale(Evenement::Demande { .. }))));
            f.fenetre().donner(&donnees("rapport_fichier", &"Sooavoice rapport 2026-12-29 18h30m12.zip"));
            pump(120);
            assert_eq!(f.js("document.getElementById('faisiez').value"), "Je réduisais la fenêtre.\nPuis plus rien.");
            photo("cree");
            assert_eq!(f.agir("document.querySelector('[role=status] .btn').click()"), agir(Action::Ouvrir(super::pont::Cible::DossierRapports)));
            f.js("document.getElementById('page').scrollTop = 1e6");
            photo("bas");
            // Échec : la page le dit et propose de réessayer.
            f.js("aller('rapport')");
            let (id, quoi) = f.demande();
            assert_eq!(quoi, preparer);
            f.fenetre().repondre(id, false, "Le rapport n'a pas pu être préparé.");
            pump(120);
            photo("echec");
            assert_eq!(f.agir("[...document.querySelectorAll('.btn')].find((b) => b.textContent === 'Réessayer').click()"), preparer);
        }
    }
    assert!(fautes.is_empty(), "débordements :\n{}", fautes.join("\n"));
}

fn mots_douteux() -> Vec<crate::meeting::mots::Mot> {
    mots(false, 0)
        .lignes
        .into_iter()
        .map(|l| crate::meeting::mots::Mot {
            id: l.id,
            entendu: l.entendu,
            proposition: None,
            fois: l.fois,
            avant: l.avant,
            apres: l.apres,
            courant: l.courant,
            deja_corrige: l.deja_corrige,
            remplacable: l.remplacable,
        })
        .collect()
}

/// Fenêtre de fin de réunion, dans target\apercus\fin-*.png.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn apercu_fin() {
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let mut fautes = Vec::new();
    for sombre in [false, true] {
        let e = Etat { sombre, fin: Some(fin("recherche")), ..exemple() };
        for (l, h) in [(760, 700), (600, 480)] {
            let f = Essai::ouvrir_genre(Genre::Fin, "fin", (l, h), &e);
            let mut photo = |nom: &str, e: &Etat| {
                f.montrer(e);
                let nom = format!("fin-{nom}-{l}x{h}-{}", if sombre { "sombre" } else { "clair" });
                let d = f.debordements();
                if d != serde_json::json!([]) {
                    fautes.push(format!("{nom} : {d}"));
                }
                f.capturer(&apercu_dir().join(nom + ".png"));
            };
            photo("recherche", &e);
            let liste = |m| Etat { mots: Some(m), fin: Some(fin("mots")), ..e.clone() };
            photo("mots", &liste(mots(true, 0)));
            f.js("motOuvert = 3; dessiner()");
            photo("mot-courant", &liste(mots(true, 0)));
            photo("mots-en-cours", &liste(mots(true, 1)));
            photo("son-efface", &liste(mots(false, 1)));
            f.js("avisMot = '« Solenne Brian » est déjà remplacé par « Solène Brian ». Validez encore pour changer ce remplacement.'; dessiner()");
            photo("avis", &liste(mots(false, 1)));
            photo("mots-finis", &liste(mots(true, 5)));
            let mut longs = mots(true, 1);
            for l in &mut longs.lignes {
                (l.entendu, l.proposition, l.bon) = ("Mot-sans-espace".repeat(4), "Autre".repeat(12), "Autre".repeat(12));
            }
            photo("textes-longs", &liste(longs));
            photo("fini", &Etat { fin: Some(super::etat::Fin { corriges: 2, retenus: 3, ..fin("fini") }), ..e.clone() });
            photo("fini-restants", &Etat { fin: Some(super::etat::Fin { corriges: 1, retenus: 0, restants: 4, ..fin("fini") }), ..e.clone() });
        }
    }
    assert!(fautes.is_empty(), "débordements :\n{}", fautes.join("\n"));
}

/// Bout en bout : la vraie page, la vraie étape et un vrai compte rendu dans un dossier temporaire ;
/// seuls l'App, le dictionnaire et le son joué manquent. Noms inventés.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn parcours_des_mots() {
    use super::pont::ActionFin;
    use crate::app::fin::Parcours;
    use crate::meeting::mots::{self, ActionMots, tests::Banc};
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = Banc::new("page", mots::tests::REUNION, mots::tests::VOCAB);
    b.v.plus_tard();
    b.vocab.add_replacement(crate::types::Replacement { from: "solenne brian".into(), to: "Solène Brian".into() }).unwrap();
    let mut p = Parcours::default();
    p.commencer("Point avec Novalys".into(), "1 min, 2 personnes".into(), b.dossier.clone(), true);
    let tour = p.garder_son(b.enregistrement("2"), b.t0);
    let jour = chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();
    let etat = |p: &Parcours| Etat { mots: p.etat_mots(), fin: p.etat_fin(), a_verifier: p.a_verifier(jour), ..exemple() };
    let f = Essai::ouvrir_genre(Genre::Fin, "mots", (760, 700), &etat(&p));
    let h1 = || f.js("document.querySelector('#page h1').textContent");
    assert_eq!(h1(), "Le compte rendu est enregistré");
    let t = b.trouves(tour);
    assert!(p.ouvrir(t));
    f.montrer(&etat(&p));
    assert_eq!(h1(), "5 mots à vérifier");
    assert_eq!(f.js("document.querySelector('[aria-current=step]').textContent"), "2Mots à vérifier (facultatif)");
    let ouvert = || f.js("(document.querySelector('.word.cur .hd b') || {}).textContent || ''");
    assert_eq!(ouvert(), "Kervadeck", "le premier mot est déplié");
    assert_eq!(f.js("document.querySelector('[data-toujours]').checked"), false, "jamais coché d'avance");

    // Un geste dans la page, comme `App::on_fin` : état d'abord, puis réponse. Rend (réussi, bulle ou texte).
    let mut geste = |p: &mut Parcours, code: &str| -> (ActionMots, bool, String, mots::Suite) {
        f.js(&format!("{{ {code} }}"));
        let (id, Demande::Agir(Action::Mots(a))) = f.demande() else { panic!("{code}") };
        let (suite, (ok, texte)) = p.agir(a.clone(), &mut b.outils());
        if a == ActionMots::ToutIgnorer {
            p.finir();
        }
        f.montrer(&etat(p));
        f.fenetre().repondre(id, ok, &texte);
        pump(100);
        (a, ok, texte, suite)
    };
    let bouton = |texte: &str| format!("[...document.querySelectorAll('.word.cur button, #bas button, .tools button')].find((b) => b.textContent === '{texte}').click()");

    // Écouter : le passage, dans la piste de l'intervenant ; la liste ne bouge pas.
    let (a, ok, _, suite) = geste(&mut p, &bouton("Écouter"));
    assert!(ok && matches!(a, ActionMots::Ecouter { .. }) && suite.ecouter.is_some());
    assert_eq!(ouvert(), "Kervadeck");

    // Corriger, avec la règle : compte rendu réécrit, nom retenu, mot suivant prêt à la saisie.
    f.js("document.querySelector('.word.cur .f').focus()");
    let (a, ok, texte, _) = geste(&mut p, "document.querySelector('[data-toujours]').click(); document.querySelector('.word.cur form').requestSubmit()");
    assert_eq!(a, ActionMots::Corriger { id: 1, bon: "Kervadec".into(), toujours: true });
    assert!(ok, "{texte}");
    assert_eq!(h1(), "4 mots à vérifier");
    assert_eq!(f.js("document.querySelector('.word .hd').textContent"), "Kervadeckdevient KervadecCorrigé, retenu");
    assert_eq!(ouvert(), "Solenne Brian");
    assert_eq!(f.js("document.activeElement.getAttribute('aria-label')"), "Bonne écriture de Solenne Brian");
    assert_eq!(f.js("document.getElementById('dit').textContent"), "Corrigé : Kervadec");

    // Saisie vide : refusée par le pont, la raison sous le champ.
    f.js("document.querySelector('.word.cur .f').value = ' '; document.querySelector('.word.cur form').requestSubmit()");
    pump(150);
    assert_eq!(f.js("document.querySelector('.word.cur .err').textContent"), "Écrivez le bon nom.");

    // Règle déjà là : refusée une première fois avec sa raison, saisie gardée ; la même demande passe.
    let demande = "{ const c = document.querySelector('.word.cur .f'); c.value = 'Solenn Briand'; c.form.dispatchEvent(new Event('input')); } \
                   document.querySelector('[data-toujours]').checked = true; document.querySelector('.word.cur form').requestSubmit()";
    let (_, ok, texte, _) = geste(&mut p, demande);
    assert!(!ok && texte.contains("déjà remplacé par « Solène Brian »"), "{texte}");
    assert_eq!(
        f.js("[document.querySelector('.word.cur .err').textContent, document.querySelector('.word.cur .f').value, document.querySelector('[data-toujours]').checked]"),
        serde_json::json!([texte, "Solenn Briand", true])
    );
    let (_, ok, texte, _) = geste(&mut p, "document.querySelector('.word.cur form').requestSubmit()");
    assert!(ok, "{texte}");

    // « Rose », mot courant : pas de règle proposée ; ignoré.
    assert_eq!(ouvert(), "Rose");
    assert_eq!(f.js("[!!document.querySelector('[data-toujours]'), document.querySelector('.word.cur .in2 > .sp').textContent.includes('mot courant')]"), serde_json::json!([false, true]));
    geste(&mut p, &bouton("Ignorer"));
    assert_eq!(ouvert(), "Ambohimangue");

    // Nom ajouté à la main, et case « Retenir » décochée : le mot suivant est corrigé sans être appris.
    let (_, ok, _, _) = geste(&mut p, "{ const c = document.querySelector('[data-ajout]'); c.value = 'Odalie Renn'; c.form.requestSubmit(); }");
    assert!(ok && f.js("document.querySelector('[data-ajout]').value") == "");
    let (a, ..) = geste(&mut p, "document.querySelector('.ret input').click()");
    assert_eq!(a, ActionMots::Retenir(false));
    assert_eq!(f.js("document.querySelector('.ret input').checked"), false);
    geste(&mut p, "document.querySelector('.word.cur .f').value = 'Ambohimanga'; document.querySelector('.word.cur form').requestSubmit()");
    assert_eq!(f.js("document.querySelectorAll('.word')[3].querySelector('.tag').textContent"), "Corrigé");
    assert_eq!(p.a_verifier(jour).nombre, 1, "le compteur suit");
    assert!(!p.etat_fin().unwrap().son_efface);

    // « Finir plus tard » : dernière étape, son effacé, le mot restant attend dans son dossier.
    f.js(&bouton("Finir plus tard"));
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Agir(Action::Fin(ActionFin::Terminer)));
    p.finir();
    f.montrer(&etat(&p));
    f.fenetre().repondre(id, true, "");
    assert_eq!(h1(), "Le compte rendu est prêt");
    let corps = f.js("document.getElementById('page').textContent");
    let corps = corps.as_str().unwrap();
    for attendu in ["Point avec Novalys, 1 min, 2 personnes.", "3 mots corrigés dans le compte rendu", "3 noms retenus", "Voir le mot restant", "Effacé"] {
        assert!(corps.contains(attendu), "{attendu} : {corps}");
    }
    assert!(p.liste().is_none() && p.etat_mots().is_none() && p.etat_fin().unwrap().son_efface);
    // Elle reste lisible là où elle est, même si le dossier des réunions a changé.
    assert_eq!(p.racine_de(b.dossier.file_name().unwrap().to_str().unwrap()).as_deref(), b.dossier.parent());
    assert_eq!(p.racine_de("autre"), None);
    assert_eq!(f.agir(&bouton("Lire le compte rendu")), Demande::Agir(Action::Fin(ActionFin::Lire)));
    assert_eq!(f.agir(&bouton("Ouvrir le dossier")), Demande::Agir(Action::Fin(ActionFin::OuvrirDossier)));
    assert_eq!(f.agir("[...document.querySelectorAll('#page button')].find((b) => b.textContent === 'Voir le mot restant').click()"), Demande::Agir(Action::Fin(ActionFin::Restants)));
    drop(f);

    // Sur le disque.
    assert_eq!(b.sons(), 0, "le son est effacé");
    let md = b.md();
    assert!(md.contains("Kervadec") && !md.contains("Kervadeck") && md.contains("Solenn Briand") && md.contains("madame Rose") && md.contains("Ambohimanga demain"), "{md}");
    let mots_retenus = b.vocab.words().to_vec();
    assert!(mots_retenus.iter().any(|m| m == "Odalie Renn"), "{mots_retenus:?}");
    assert!(b.vocab.replacements().iter().any(|r| r.from == "Kervadeck" && r.to == "Kervadec"));
    assert!(b.vocab.replacements().iter().any(|r| r.from.eq_ignore_ascii_case("Solenne Brian") && r.to == "Solenn Briand"));

    // Plus tard, dans la grande fenêtre : le compte rendu souligne le mot, un clic ouvre sa liste, sans son.
    let racine = b.racine.join("reunions");
    p.noter_restes(mots::restes(&racine));
    let f = Essai::ouvrir("mots-suite", TAILLES[1], &etat(&p));
    assert_eq!(f.js("document.querySelector('.todo b').textContent"), "1 mot à vérifier");
    f.js("aller('reunions')");
    let nom = b.dossier.file_name().unwrap().to_string_lossy().into_owned();
    f.fenetre().donner(&donnees("compte_rendu", &super::donnees::compte_rendu(&racine, &nom, jour).unwrap()));
    pump(120);
    assert_eq!(f.js("[...document.querySelectorAll('.dw')].map((x) => x.textContent)"), serde_json::json!(["Tikéo", "Tikéo", "Tikéo", "Tikéo"]));
    let _ = f.recus.try_iter().count();
    f.js("document.querySelector('.dw').click()");
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Agir(Action::ReprendreMots(nom)));
    p.reprendre(&b.dossier).unwrap();
    f.montrer(&etat(&p));
    f.fenetre().repondre(id, true, "");
    pump(100);
    assert_eq!(f.js("[document.querySelector('.word.cur .hd b').textContent, document.querySelector('.ctx .sp').textContent, document.activeElement.getAttribute('aria-label')]"), serde_json::json!(["Tikéo", "Son effacé", "Bonne écriture de Tikéo"]));
    f.js("[...document.querySelectorAll('.vtop button')].find((x) => x.textContent === 'Tout ignorer').click()");
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Agir(Action::Mots(ActionMots::ToutIgnorer)));
    let (_, (ok, _)) = p.agir(ActionMots::ToutIgnorer, &mut b.outils());
    f.montrer(&etat(&p));
    f.fenetre().repondre(id, ok, "");
    pump(100);
    assert!(ok && p.liste().is_none() && !b.attente());
    assert_eq!(f.js("[document.querySelector('.vtop p').textContent, document.getElementById('t-verifier').textContent]"), serde_json::json!(["Point avec Novalys : tout est vérifié.", "À vérifier (0)"]));
    // Une demande en retard est refusée sans rien changer.
    assert!(!p.agir(ActionMots::Ignorer { id: 5 }, &mut b.outils()).1.0);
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
    assert_eq!(f.js("document.getElementById('version').textContent"), concat!("Version ", env!("CARGO_PKG_VERSION")));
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
    assert!(champ_de_page());
    e.mode = "coupe";
    f.montrer(&e);
    assert_eq!(f.js("document.activeElement.value"), "Kergu");
    // Le curseur a une place par champ et par clic : une commande vocale n'efface jamais ailleurs.
    let ici = crate::types::WindowInfo { hwnd: f.fenetre().id(), pid: std::process::id(), process_name: String::new(), elevated: None };
    let place = || {
        pump(150);
        let d = crate::win::foreground::target_details(&ici);
        assert!(d.champ_de_page && crate::win::foreground::est_focus_de_page(d.focus));
        d.focus
    };
    let p0 = place();
    f.js("dessiner(); signalerChamp()");
    assert_eq!(place(), p0, "un nouveau dessin ne bouge pas le curseur");
    f.js("document.activeElement.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))");
    let p1 = place();
    assert_ne!(p1, p0, "clic dans le même champ");
    f.js("champQ.focus(); signalerChamp()");
    assert_ne!(place(), p1, "autre champ");
    f.js("document.querySelector('[data-mot]').focus(); signalerChamp()");
    assert_eq!(f.js("document.querySelector('.hero h1').textContent"), "Micro coupé");

    // Recherche : le résultat ouvre sa page, déplie son bloc et prend le clavier.
    f.js("champQ.value = 'linux'; dessiner(); document.querySelector('.res').click()");
    assert_eq!(f.js("[document.querySelector('.ph h1').textContent, document.querySelector('[data-pli=rares]').open, document.activeElement.textContent]"),
        serde_json::json!(["Réglages", true, "Associer un autre…"]));
    pump(100);
    assert!(!champ_de_page(), "le curseur n'est plus dans un champ");
    f.js("aller('accueil')");

    // Au clavier : le nombre de résultats est annoncé, Bas y mène, Entrée ouvre le premier.
    let q = |code: &str| f.js(&format!("{{ champQ.focus(); {code} }}"));
    let touche_q = |t: &str| format!("champQ.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{t}', bubbles: true, cancelable: true }}))");
    q("champQ.value = 'linux'; champQ.dispatchEvent(new Event('input'))");
    assert_eq!(f.js("document.getElementById('annonce').textContent"), "1 résultat pour « linux »");
    q(&touche_q("ArrowDown"));
    assert_eq!(f.js("document.activeElement.className"), "res");
    q(&touche_q("Enter"));
    assert_eq!(f.js("[document.querySelector('.ph h1').textContent, champQ.value]"), serde_json::json!(["Réglages", ""]));

    // Moteur ralenti : « Réessayer » sur l'Accueil et dans Réglages, jamais pendant une réunion.
    let essais = |e: &Etat| {
        f.montrer(e);
        ["accueil", "reglages"].map(|p| f.js(&format!("aller('{p}'); [...document.querySelectorAll('#page button')].filter((b) => b.textContent === 'Réessayer').length")))
    };
    let lent = Etat { moteur: super::etat::Moteur { etat: "secours", detail: String::new() }, ..e.clone() };
    assert_eq!(essais(&lent), [1, 1]);
    assert_eq!(essais(&Etat { reunion: Reunion { etat: "en_cours", titre: String::new() }, ..lent }), [0, 0]);
    f.montrer(&e);

    // Recliquer sur « Historique » vide la recherche et son champ.
    f.donner("");
    f.js("aller('historique'); { const c = document.querySelector('#page input[type=search]'); c.value = 'devis'; c.dispatchEvent(new Event('input')); }");
    let vues = || f.js("[document.querySelector('#page input[type=search]').value, document.querySelectorAll('#page .line time').length]");
    assert_eq!(vues(), serde_json::json!(["devis", 1]));
    f.js("aller('historique')");
    assert_eq!(vues(), serde_json::json!(["", 4]));
    f.js("aller('accueil')");
    pump(100);
    let _ = f.recus.try_iter().count();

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

    // Résumé : demandé, suivi, affiché ; l'heure mène au passage.
    f.js("aller('reunions')");
    let mut c = compte_rendu("Bonjour.");
    f.fenetre().donner(&donnees("compte_rendu", &c));
    pump(120);
    let _ = f.recus.try_iter().count();
    f.js("[...document.querySelectorAll('.resume button')].find((b) => b.textContent === 'Rédiger le résumé').click()");
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Agir(Action::RedigerResume(c.dossier.clone())));
    f.fenetre().repondre(id, true, "");
    let avec = |etape| Etat { resumes: vec![super::etat::Resume { dossier: c.dossier.clone(), etape, part: 40, texte: "Pas assez de mémoire".into() }], ..e.clone() };
    f.montrer(&avec("redaction"));
    assert_eq!(f.js("[document.querySelector('.resume').textContent.includes('40 %'), document.querySelectorAll('.resume button').length]"), serde_json::json!([true, 0]));
    f.montrer(&avec("echec"));
    assert_eq!(f.js("[document.querySelector('.resume .err').textContent, document.querySelectorAll('.resume button').length]"), serde_json::json!(["Pas assez de mémoire", 1]));
    f.montrer(&e);
    c.resume = super::resume::VueResume { dossier: c.dossier.clone(), ..resume_fictif() };
    c.resume.rubriques[0].lignes[0].texte = "<b>gras</b>".into();
    f.js("document.querySelector('.tools button').focus()");
    f.fenetre().donner(&donnees("resume", &super::resume::VueResume { dossier: "autre".into(), ..resume_fictif() }));
    pump(100);
    assert_eq!(f.js("document.querySelectorAll('.resume li').length"), 0, "résumé d'une autre réunion");
    f.fenetre().donner(&donnees("resume", &c.resume));
    pump(100);
    assert_eq!(
        f.js("[document.querySelectorAll('.resume li').length, document.querySelector('.resume > p').firstChild.data, document.activeElement.textContent]"),
        serde_json::json!([7, "<b>gras</b>", "Copier le texte"]),
        "le résumé qui arrive ne prend pas le clavier"
    );
    f.js("document.querySelector('.resume li .pas').click()");
    assert_eq!(f.js("[document.activeElement.dataset.tour, document.activeElement.classList.contains('vu')]"), serde_json::json!(["0", true]));
    let _ = f.recus.try_iter().count();
    f.js("[...document.querySelectorAll('.resume button')].find((b) => b.textContent === 'Copier le résumé').click()");
    let (id, quoi) = f.demande();
    assert_eq!(quoi, Demande::Agir(Action::CopierResume(c.dossier.clone())));
    f.fenetre().repondre(id, true, "");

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
    assert!(!champ_de_page());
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
    assert_eq!(vus.len(), 31 - 1, "réglages jamais envoyés ? {vus:?}");
    for c in [Commande::Colle, Commande::Efface, Commande::EffaceTout, Commande::Entree, Commande::Corrige] {
        assert!(reglages.iter().any(|r| matches!(r, Reglage::Commande(x, _) if *x == c)), "{c:?}");
    }
    let vues: std::collections::BTreeSet<String> = actions.iter().map(|a| genre(format!("{a:?}"))).collect();
    eprintln!("réglages : {vus:?}\nactions : {vues:?}");
    for a in ["AjouterMot", "ChoisirDossierReunions", "Copier", "CopierHistorique", "DemarrerReunion", "LireReunion", "Ouvrir", "RaccourcisOrigine", "Remplacer", "RetirerMot", "RetirerRemplacement", "SaisirRaccourci", "SupprimerVoix"] {
        assert!(vues.contains(a), "{a} jamais demandé : {vues:?}");
    }
    // « Signaler… » a changé de page et demandé le rapport.
    pump(60);
    let _ = f.recus.try_iter().count();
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
    assert!(Fenetre::ouvrir(Genre::Principale, None, &fichier, EventSink::detached(crossbeam_channel::unbounded().0)).is_err());
    let _ = std::fs::remove_file(&fichier);
    for attente in [0, 60, 200] {
        let (tx, recus) = crossbeam_channel::unbounded();
        let t = Instant::now();
        let f = Fenetre::ouvrir(Genre::Principale, None, &dossier, EventSink::detached(tx)).unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "l'ouverture ne doit pas attendre le navigateur");
        pump(attente);
        drop(f);
        pump(1500);
        let pannes: Vec<_> = recus.try_iter().filter(|e| matches!(e, AppEvent::Principale(Evenement::Panne(_)))).collect();
        assert!(pannes.is_empty(), "{pannes:?}");
    }
    let _ = std::fs::remove_dir_all(&dossier);
}

/// Recherche dans les réunions : vraie page, vrai index sur des comptes rendus inventés. Question,
/// passage, compte rendu ouvert au bon endroit, retour, filtre retiré, recherche générale, aucun HTML.
/// Images dans target\apercus\recherche-*.png.
#[test]
#[ignore = "crée une fenêtre (hors écran) dans la session de l'utilisateur"]
fn recherche_dans_les_reunions() {
    use super::pont::Recherche;
    use crate::meeting::recherche::{Index, tests_page};
    if crate::win::in_service_session() {
        return;
    }
    let _seul = UN_SEUL.lock().unwrap_or_else(|e| e.into_inner());
    let jour = chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();
    let html = "<img src=x onerror=alert(1)><b>girafe</b>";
    let racine = tests_page("page", html);
    let mut index = Index::default();
    index.balayer(&racine);
    while index.a_lire() > 0 {
        index.lire_un_lot();
    }
    let mut fautes = Vec::new();
    for sombre in [false, true] {
        for (l, h) in TAILLES {
            let f = Essai::ouvrir("recherche", (l, h), &Etat { sombre, ..exemple() });
            let mut photo = |nom: &str| {
                let nom = format!("recherche-{nom}-{l}x{h}-{}", if sombre { "sombre" } else { "clair" });
                let d = f.debordements();
                if d != serde_json::json!([]) {
                    fautes.push(format!("{nom} : {d}"));
                }
                f.capturer(&apercu_dir().join(nom + ".png"));
            };
            f.js("aller('reunions')");
            f.donner("");
            let _ = f.recus.try_iter().count();
            // Comme `App` : la réponse à la demande, puis celle de la recherche.
            let repondre = |id, r: &Recherche| {
                f.fenetre().repondre(id, true, "");
                f.fenetre().donner(&donnees("recherche_reunions", &index.chercher(r.n, &r.question, &r.sans, jour)));
                pump(120);
            };
            let recherche = || match f.demande() {
                (id, Demande::Agir(Action::ChercherReunions(r))) => (id, r),
                x => panic!("{x:?}"),
            };
            let taper = |t: &str| {
                f.js(&format!("{{ const c = document.getElementById('rq'); c.focus(); c.value = {}; c.dispatchEvent(new Event('input')); }}", serde_json::json!(t)));
                let (id, r) = recherche();
                assert_eq!(r.question, t);
                repondre(id, &r);
            };
            let texte = |s: &str| f.js(&format!("(document.querySelector({}) || {{ textContent: '' }}).textContent", serde_json::json!(s))).as_str().unwrap().to_string();

            taper("qu'est-ce qu'on a dit sur le devis de l'hébergement ?");
            assert_eq!(f.js("document.activeElement.id"), "rq", "le curseur reste dans le champ");
            assert!(texte(".trouve .res:not(.tete)").contains("1 200 euros par an"));
            assert!(f.js("[...document.querySelectorAll('.trouve mark')].map((m) => m.textContent)").to_string().contains("hébergement"));
            photo("question");

            // Clic : le compte rendu s'ouvre sur le passage, visible, ses mots surlignés.
            let quoi = f.agir("document.querySelector('.trouve .res:not(.tete)').click()");
            let Demande::Agir(Action::LireReunion(nom)) = quoi else { panic!("{quoi:?}") };
            let c = super::donnees::compte_rendu(&racine, &nom, jour).unwrap();
            f.fenetre().donner(&donnees("compte_rendu", &c));
            pump(150);
            assert!(texte(".lire .ici").contains("1 200 euros par an"), "{}", texte(".lire .ici"));
            assert!(f.js("document.querySelectorAll('.ici mark').length").as_u64().unwrap() >= 2);
            assert_eq!(f.js("(() => { const b = document.querySelector('.ici').getBoundingClientRect(); return b.top >= 0 && b.bottom <= innerHeight; })()"), true);
            assert_eq!(f.js("[...document.querySelectorAll('.lire p')].map((p) => p.lastChild ? p.textContent : '').join('')").as_str().unwrap().contains(&c.tours[0].texte), true);
            photo("compte-rendu");
            // Retour : mêmes résultats, sur le passage quitté.
            assert_eq!(texte(".retour button"), "Résultats");
            f.js("document.querySelector('.retour button').click()");
            assert!(f.js("document.activeElement.textContent").as_str().unwrap().contains("1 200 euros par an"));
            assert_eq!(f.js("document.getElementById('rq').value"), "qu'est-ce qu'on a dit sur le devis de l'hébergement ?");

            // Une correction faite entre-temps : le passage reste retrouvé, sinon son tour est montré.
            f.js("document.querySelector('.trouve .res:not(.tete)').click()");
            let (id, _) = f.demande();
            f.fenetre().repondre(id, true, "");
            let mut change = c.clone();
            for t in &mut change.tours {
                t.morceaux = vec![("Ajout. ".into(), 0), (t.texte.replace("1 200", "1 300"), 0)];
            }
            f.fenetre().donner(&donnees("compte_rendu", &change));
            pump(100);
            assert!(texte(".lire .ici").contains("1 300 euros") && f.js("document.querySelectorAll('.ici mark').length") == 0);
            f.js("revenirAuxResultats()");

            // Filtre compris, affiché, retiré.
            taper("ce que Paul a dit sur le devis en décembre");
            assert_eq!(f.js("[...document.querySelectorAll('.filtres li')].map((x) => x.textContent)"), serde_json::json!(["Paul Ferrand", "Décembre 2026"]));
            photo("filtres");
            f.js("document.querySelector('.filtres button').click()");
            let (id, r) = recherche();
            assert_eq!(r.sans, ["Paul Ferrand"]);
            repondre(id, &r);
            // La même question continuée garde le filtre retiré ; une autre question repart de zéro.
            let question = r.question;
            for (t, sans) in [(format!("{question} "), 1), ("ce que Paul a dit sur le logo en décembre".into(), 0), (question, 0)] {
                f.js(&format!("{{ const c = document.getElementById('rq'); c.value = {}; c.dispatchEvent(new Event('input')); }}", serde_json::json!(t)));
                let (id, r) = recherche();
                assert_eq!(r.sans.len(), sans, "{t}");
                repondre(id, &r);
            }
            f.js("document.querySelector('.filtres button').click()");
            let (id, r) = recherche();
            repondre(id, &r);
            assert_eq!(f.js("[...document.querySelectorAll('.filtres li')].map((x) => x.textContent)"), serde_json::json!(["Décembre 2026"]));

            // Réponse dépassée : ignorée. Titre et phrase hostiles : du texte.
            taper("girafe");
            let vieille = index.chercher(1, "devis", &[], jour);
            f.fenetre().donner(&donnees("recherche_reunions", &vieille));
            pump(80);
            assert!(texte(".trouve").contains(html) && !texte(".trouve").contains("devis"));
            assert_eq!(f.js("document.querySelectorAll('.trouve img, .tete b b').length"), 0);
            taper("mot commun");
            f.js("{ const b = [...document.querySelectorAll('.trouve .btn')].find((x) => x.textContent.startsWith('Voir')); if (b) b.click(); }");
            photo("nombreux");
            taper("kangourou");
            assert_eq!(texte(".bilan"), "Aucune réunion ne contient « kangourou ».");
            photo("rien");
            taper("est-ce que");
            assert!(texte(".bilan").starts_with("Ajoutez un mot plus précis"));

            // Au clavier : Bas mène au premier résultat, Haut revient, Échap vide.
            taper("devis");
            let touche = |t: &str| f.js(&format!("document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{t}', bubbles: true, cancelable: true }}))"));
            f.js("document.getElementById('rq').focus()");
            touche("ArrowDown");
            assert_eq!(f.js("document.activeElement.classList.contains('tete')"), true);
            touche("ArrowUp");
            assert_eq!(f.js("document.activeElement.id"), "rq");
            touche("Escape");
            assert_eq!(f.js("[document.getElementById('rq').value, document.querySelectorAll('.trouve').length, document.querySelectorAll('.row').length > 0]"), serde_json::json!(["", 0, true]));

            // Recherche générale : aucun réglage, Entrée mène aux réunions avec les mêmes mots.
            let _ = f.recus.try_iter().count();
            f.js("aller('accueil'); champQ.value = 'acompte'; champQ.focus(); dessiner()");
            pump(80);
            photo("generale");
            touche("Enter");
            let (id, r) = recherche();
            assert_eq!(r.question, "acompte");
            repondre(id, &r);
            assert_eq!(f.js("[document.getElementById('rq').value, champQ.value, document.activeElement.id]"), serde_json::json!(["acompte", "", "rq"]));
            assert!(texte(".trouve").contains("acompte de trente"));
            // Quitter la page oublie la question ; une réponse en retard ne la ramène pas.
            f.js("aller('accueil'); aller('reunions')");
            f.fenetre().donner(&donnees("recherche_reunions", &index.chercher(r.n, "acompte", &[], jour)));
            pump(60);
            assert_eq!(f.js("[document.getElementById('rq').value, document.querySelectorAll('.trouve').length]"), serde_json::json!(["", 0]));
        }
    }
    let _ = std::fs::remove_dir_all(&racine);
    assert!(fautes.is_empty(), "débordements :\n{}", fautes.join("\n"));
}
