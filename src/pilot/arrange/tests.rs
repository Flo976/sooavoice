//! Tests purs du rangement (données fictives, aucune fenêtre touchée). Les essais sur les vraies
//! fenêtres sont `#[ignore]` et ne font que LIRE (comptes seulement, jamais de titre affiché).

use super::*;
use crate::pilot::kb::tests::{app, sample, site};

fn t(name: &str) -> Target {
    Target { name: name.into(), spoken: capitalize(name), tab: false }
}

fn named(names: &[&str], layout: Layout) -> Option<ArrangeOrder> {
    Some(ArrangeOrder::Named { targets: names.iter().map(|n| t(n)).collect(), layout })
}

#[test]
fn phrases_mosaique_et_annulation() {
    for p in ["Range l'écran.", "Organise les fenêtres", "Mosaïque !", "Range mes fenêtres", "Mets les fenêtres en mosaïque."] {
        assert_eq!(parse(p), Some(ArrangeOrder::Tile), "{p}");
    }
    for p in ["Annule le rangement.", "Remets comme avant", "Remets les fenêtres comme avant !"] {
        assert_eq!(parse(p), Some(ArrangeOrder::Undo), "{p}");
    }
    for p in ["Annule", "Range la cuisine", "Range l'écran et ouvre Gmail", "Organise une réunion demain", "Remets la musique"] {
        assert_eq!(parse(p), None, "{p}");
    }
}

#[test]
fn phrases_onglet() {
    let tab = |n: &str| Some(ArrangeOrder::GoTab { target: Target { name: n.into(), spoken: capitalize(n), tab: true } });
    assert_eq!(parse("Va sur l'onglet Gmail."), tab("gmail"));
    assert_eq!(parse("Va à l'onglet de YouTube"), tab("youtube"));
    assert_eq!(parse("Passe sur l'onglet facture Orange"), tab("facture orange"));
    assert_eq!(parse("Affiche l'onglet le tableau de bord"), tab("tableau de bord"));
    // Ordres de la table des ordres simples, ou rien à chercher : pas un onglet nommé.
    assert_eq!(parse("Va sur l'onglet suivant"), None);
    assert_eq!(parse("Va sur l'onglet"), None);
    assert_eq!(parse("Onglet suivant"), None);
    assert_eq!(parse("Va sur l'onglet alpha bravo charlie delta echo fox golf"), None);
}

#[test]
fn phrases_disposition_nommee() {
    assert_eq!(parse("Mets Word et Excel côte à côte."), named(&["word", "excel"], Layout::Columns));
    assert_eq!(parse("Word et Chrome côte à côte"), named(&["word", "chrome"], Layout::Columns));
    assert_eq!(parse("Chrome, Word et Excel en colonnes."), named(&["chrome", "word", "excel"], Layout::Columns));
    assert_eq!(parse("Mets moi le bloc-notes, la calculatrice et Spotify en colonnes"), named(&["bloc notes", "calculatrice", "spotify"], Layout::Columns));
    assert_eq!(parse("Mets la fenêtre de Word et Gmail côte à côte"), named(&["word", "gmail"], Layout::Columns));
    assert_eq!(parse("Mets Word à gauche et Excel à droite."), named(&["word", "excel"], Layout::LeftRight));
    assert_eq!(parse("Mets Excel à droite et Word à gauche"), named(&["word", "excel"], Layout::LeftRight));
    assert_eq!(parse("Mets Visual Studio Code à gauche, Chrome à droite"), named(&["visual studio code", "chrome"], Layout::LeftRight));
    // « l'onglet X » : un onglet seulement.
    match parse("Mets l'onglet Gmail et Word côte à côte") {
        Some(ArrangeOrder::Named { targets, .. }) => {
            assert!(targets[0].tab && targets[0].name == "gmail");
            assert!(!targets[1].tab);
        }
        o => panic!("{o:?}"),
    }
    // Une seule fenêtre, trop de fenêtres, phrases d'un autre genre : rien.
    for p in [
        "Mets Word côte à côte",
        "Mets A, B, C, D et E en colonnes",
        "Mets Word à gauche",
        "Mets Word à gauche Excel à droite",
        "Mets Word à gauche et Excel à droite puis ferme Chrome",
        "Tourne à gauche et à droite",
        "Clique à gauche et tape bonjour à droite",
        "Word à gauche et Excel à droite",
        "Mets la musique",
    ] {
        assert_eq!(parse(p), None, "{p}");
    }
    assert_eq!(named(&["a", "b"], Layout::Columns).unwrap().describe(), "colonnes : A | B");
}

/// Zones de travail : 2560×1392 (ce PC), 1920×1040, un écran à droite décalé, tailles impaires.
const SCREENS: &[Rect] = &[
    Rect::new(0, 0, 2560, 1392),
    Rect::new(0, 0, 1920, 1040),
    Rect::new(2560, 0, 4480, 1032),
    Rect::new(-1280, 37, 1, 1061),
];

fn area(r: &Rect) -> i64 {
    r.width() as i64 * r.height() as i64
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

#[test]
fn rectangles_de_la_mosaique() {
    for w in SCREENS {
        assert!(tile_rects(*w, 0).is_empty());
        assert_eq!(tile_rects(*w, 1), vec![*w]);
        for n in 2..=8 {
            let r = tile_rects(*w, n);
            assert_eq!(r.len(), n.min(4), "{n}");
            // Toute la zone, sans chevauchement ni trou.
            assert_eq!(r.iter().map(area).sum::<i64>(), area(w), "{n} {w:?}");
            for i in 0..r.len() {
                assert!(r[i].left >= w.left && r[i].right <= w.right && r[i].top >= w.top && r[i].bottom <= w.bottom);
                for j in i + 1..r.len() {
                    assert!(!overlap(&r[i], &r[j]), "{n} {i} {j}");
                }
            }
            // Principale : 60 % de la largeur, toute la hauteur, à gauche.
            assert_eq!(r[0].left, w.left);
            assert_eq!(r[0].height(), w.height());
            assert!((r[0].width() as f64 / w.width() as f64 - MAIN_SHARE).abs() < 0.001, "{n}");
            // Pile : même largeur, hauteurs presque égales.
            let hs: Vec<i32> = r[1..].iter().map(|x| x.height()).collect();
            assert!(hs.iter().max().unwrap() - hs.iter().min().unwrap() <= 1, "{hs:?}");
        }
    }
    // Ce PC : 2 fenêtres en 60/40.
    let r = tile_rects(SCREENS[0], 2);
    assert_eq!(r, vec![Rect::new(0, 0, 1536, 1392), Rect::new(1536, 0, 2560, 1392)]);
    let r = tile_rects(SCREENS[0], 4);
    assert_eq!(r[1..], [Rect::new(1536, 0, 2560, 464), Rect::new(1536, 464, 2560, 928), Rect::new(1536, 928, 2560, 1392)]);
}

#[test]
fn colonnes_egales() {
    for w in SCREENS {
        for n in 1..=MAX_COLUMNS {
            let r = column_rects(*w, n);
            assert_eq!(r.len(), n);
            assert_eq!(r.iter().map(area).sum::<i64>(), area(w));
            assert_eq!(r[0].left, w.left);
            assert_eq!(r[n - 1].right, w.right);
            let ws: Vec<i32> = r.iter().map(|x| x.width()).collect();
            assert!(ws.iter().max().unwrap() - ws.iter().min().unwrap() <= 1, "{ws:?}");
        }
    }
    assert_eq!(column_rects(SCREENS[0], 3), vec![Rect::new(0, 0, 853, 1392), Rect::new(853, 0, 1706, 1392), Rect::new(1706, 0, 2560, 1392)]);
}

#[test]
fn bordures_invisibles_compensees() {
    // Windows 11 : 7 px invisibles à gauche, à droite et en bas, rien en haut.
    let rect = Rect::new(93, 100, 1107, 807);
    let frame = Rect::new(100, 100, 1100, 800);
    let target = Rect::new(0, 0, 1536, 1392);
    assert_eq!(outer_rect(target, rect, frame), Rect::new(-7, 0, 1543, 1399));
    // Cadre illisible ou aberrant : pas de compensation.
    assert_eq!(outer_rect(target, rect, Rect::default()), target);
    assert_eq!(outer_rect(target, Rect::new(0, 0, 3000, 3000), frame), Rect::new(0, 0, 1536, 1392));
}

/// Fenêtre fictive utile (ordre Z = ordre de la liste).
fn win(hwnd: isize, exe: &str, title: &str) -> WinInfo {
    WinInfo {
        hwnd,
        pid: hwnd as u32 + 1000,
        exe: exe.into(),
        title: title.into(),
        class: "AppWindow".into(),
        visible: true,
        elevated: Some(false),
        rect: Rect::new(93, 100, 1107, 807),
        frame: Rect::new(100, 100, 1100, 800),
        normal: Rect::new(100, 100, 1100, 800),
        monitor: 1,
        ..Default::default()
    }
}

const OWN: u32 = 42;

#[test]
fn fenetres_utiles() {
    let ok = win(1, "notepad.exe", "Sans titre - Bloc-notes");
    assert!(useful(&ok, OWN, false));
    let cases: Vec<(&str, WinInfo)> = vec![
        ("invisible", WinInfo { visible: false, ..ok.clone() }),
        ("cloakée", WinInfo { cloaked: true, ..ok.clone() }),
        ("propriétaire", WinInfo { owned: true, ..ok.clone() }),
        ("outil", WinInfo { tool: true, ..ok.clone() }),
        ("sans titre", WinInfo { title: "  ".into(), ..ok.clone() }),
        ("petite", WinInfo { frame: Rect::new(0, 0, 199, 800), ..ok.clone() }),
        ("basse", WinInfo { frame: Rect::new(0, 0, 800, 149), ..ok.clone() }),
        ("barre des tâches", WinInfo { class: "Shell_TrayWnd".into(), ..ok.clone() }),
        ("bureau", WinInfo { class: "Progman".into(), ..ok.clone() }),
        ("bureau bis", WinInfo { class: "WorkerW".into(), ..ok.clone() }),
        ("menu Démarrer", WinInfo { exe: "StartMenuExperienceHost.exe".into(), ..ok.clone() }),
        ("recherche", WinInfo { exe: "SearchHost.exe".into(), ..ok.clone() }),
        ("cœur UWP", WinInfo { class: "Windows.UI.Core.CoreWindow".into(), ..ok.clone() }),
        ("Sooavoice", WinInfo { pid: OWN, ..ok.clone() }),
        ("bloquée", WinInfo { hung: true, ..ok.clone() }),
        ("réduite", WinInfo { minimized: true, ..ok.clone() }),
    ];
    for (why, w) in &cases {
        assert!(!useful(w, OWN, false), "{why}");
    }
    // Réduite : retenue pour une disposition nommée (taille normale), pas pour la mosaïque.
    let min = WinInfo { minimized: true, rect: Rect::new(-32000, -32000, -31840, -31972), frame: Rect::default(), ..ok.clone() };
    assert!(useful(&min, OWN, true));
    assert!(!useful(&WinInfo { normal: Rect::new(0, 0, 100, 100), ..min }, OWN, true));
    // Cadre DWM illisible : le rectangle de la fenêtre compte.
    assert!(useful(&WinInfo { frame: Rect::default(), ..ok }, OWN, false));
}

const WORK: Rect = Rect::new(0, 0, 2560, 1392);

#[test]
fn plan_de_la_mosaique() {
    let wins: Vec<WinInfo> = (1..=6).map(|i| win(i, "app.exe", &format!("Fenêtre {i}"))).collect();
    // Fenêtre active : la 3 (principale), puis l'ordre Z (1, 2, 4), les autres réduites.
    let p = tile_plan(&wins, Some(3), 1, WORK, OWN, false);
    let order: Vec<isize> = p.steps.iter().map(|s| s.hwnd).collect();
    assert_eq!(order, vec![3, 1, 2, 4, 5, 6]);
    assert_eq!(p.activate, Some(3));
    assert_eq!(p.steps[0].action, Action::Place(Rect::new(0, 0, 1536, 1392)));
    assert!(matches!(p.steps[3].action, Action::Place(r) if r.top == 928));
    assert_eq!(p.steps[4].action, Action::Minimize);
    assert_eq!((p.placed(), p.minimized()), (4, 2));
    // Fenêtre active inutile (bureau) : la plus haute est la principale.
    assert_eq!(tile_plan(&wins, Some(999), 1, WORK, OWN, false).activate, Some(1));
    // Une seule fenêtre : agrandie ; deux : 60/40.
    let one = tile_plan(&wins[..1], None, 1, WORK, OWN, false);
    assert_eq!(one.steps[0].action, Action::Maximize);
    let two = tile_plan(&wins[..2], Some(2), 1, WORK, OWN, false);
    assert_eq!(two.steps.iter().map(|s| s.action).collect::<Vec<_>>(), vec![Action::Place(Rect::new(0, 0, 1536, 1392)), Action::Place(Rect::new(1536, 0, 2560, 1392))]);
    // Autre écran, réduite, administrateur : pas rangées ; l'administrateur est signalé.
    let mut mixed = wins[..3].to_vec();
    mixed[0].monitor = 2;
    mixed[1].minimized = true;
    mixed.push(WinInfo { elevated: Some(true), ..win(7, "regedit.exe", "Éditeur du Registre") });
    let p = tile_plan(&mixed, None, 1, WORK, OWN, false);
    assert_eq!(p.steps.iter().map(|s| s.hwnd).collect::<Vec<_>>(), vec![3]);
    assert_eq!(p.steps[0].action, Action::Maximize);
    assert_eq!(p.skipped_admin.len(), 1);
    // Sooavoice élevé : la fenêtre administrateur est rangée.
    assert_eq!(tile_plan(&mixed, None, 1, WORK, OWN, true).steps.len(), 2);
    // Rien à ranger.
    assert!(tile_plan(&[], None, 1, WORK, OWN, false).steps.is_empty());
}

#[test]
fn plan_nomme() {
    let wins: Vec<WinInfo> = (1..=5).map(|i| win(i, "app.exe", &format!("Fenêtre {i}"))).collect();
    let mut slots = vec![wins[3].clone(), WinInfo { minimized: true, ..wins[1].clone() }];
    slots[1].monitor = 2;
    let p = named_plan(&slots, &wins, 1, WORK, OWN, false);
    assert_eq!(p.activate, Some(4));
    assert_eq!(p.steps[0], Step { hwnd: 4, label: wins[3].label(), action: Action::Place(Rect::new(0, 0, 1280, 1392)) });
    assert_eq!(p.steps[1].action, Action::Place(Rect::new(1280, 0, 2560, 1392)));
    // Les autres fenêtres utiles de l'écran sont réduites.
    let mins: Vec<isize> = p.steps.iter().filter(|s| s.action == Action::Minimize).map(|s| s.hwnd).collect();
    assert_eq!(mins, vec![1, 3, 5]);
    let lines = p.lines();
    assert!(lines[0].starts_with("zone de travail : 0,0 2560×1392"), "{lines:?}");
    assert!(lines[1].ends_with("→ 0,0 1280×1392 (activée)"), "{lines:?}");
    assert!(lines.iter().any(|l| l.ends_with("→ réduite")));
}

#[test]
fn correspondance_des_fenetres() {
    let wins = vec![
        win(1, "chrome.exe", "Boîte de réception - Gmail - Google Chrome"),
        win(2, "WINWORD.EXE", "Rapport annuel.docx - Word"),
        win(3, "notepad.exe", "Sans titre - Bloc-notes"),
        win(4, "Code.exe", "main.rs - sooavoice - Visual Studio Code"),
        win(5, "Spotify.exe", "Spotify Premium"),
        win(6, "chrome.exe", "Nouvel onglet - Google Chrome"),
        win(7, "CalculatorApp.exe", "Calculatrice"),
    ];
    let find = |q: &str, names: &[String], browser: bool| find_window(q, names, &wins, browser, 0.8, &[]).map(|w| w.hwnd);
    assert_eq!(find("chrome", &[], false), Some(1), "programme, la plus récente");
    assert_eq!(find("word", &[], false), Some(2), "WINWORD.EXE contient word");
    assert_eq!(find("bloc notes", &[], false), Some(3), "table intégrée et titre");
    assert_eq!(find("notepad", &[], false), Some(3));
    assert_eq!(find("rapport annuel", &[], false), Some(2), "titre");
    assert_eq!(find("visual studio code", &[], false), Some(4));
    assert_eq!(find("vs code", &[], false), Some(4), "table intégrée");
    assert_eq!(find("spotify", &[], false), Some(5));
    assert_eq!(find("calculatrice", &[], false), Some(7));
    // Le titre d'une fenêtre de Chrome est son onglet actif : cherché comme onglet, pas ici.
    assert_eq!(find("gmail", &[], false), None);
    assert_eq!(find("gmail", &[], true), Some(1));
    // Inconnus, trop courts : rien (« on ne place rien de faux »).
    assert_eq!(find("excel", &[], false), None);
    assert_eq!(find("ca", &[], false), None);
    assert_eq!(find("a", &[], false), None);
    // Noms donnés par la base : « mon éditeur » → Code.
    assert_eq!(find("mon editeur", &["code".into()], false), Some(4));
    // Deux fenêtres de Chrome : la seconde si la première est déjà prise.
    assert_eq!(find_window("chrome", &[], &wins, false, 0.8, &[1]).map(|w| w.hwnd), Some(6));
}

fn tab(window: isize, title: &str, selected: bool) -> TabInfo {
    TabInfo { window, title: title.into(), selected }
}

#[test]
fn correspondance_des_onglets() {
    let tabs = vec![
        tab(1, "Boîte de réception (3) - Gmail", true),
        tab(1, "YouTube", false),
        tab(1, "Facture Orange - Espace client", false),
        tab(6, "Tableau de bord – Malt", true),
        tab(6, "Gmail", false),
    ];
    let find = |q: &str, names: &[String]| find_tab(q, names, &tabs, 0.8);
    assert_eq!(find("youtube", &[]), Some(1));
    assert_eq!(find("you tube", &[]), Some(1));
    assert_eq!(find("facture orange", &[]), Some(2));
    assert_eq!(find("tableau de bord", &[]), Some(3));
    // Titre identique avant un titre qui le contient.
    assert_eq!(find("gmail", &[]), Some(4));
    assert_eq!(find("netflix", &[]), None);
    // Nom de la base : « mon freelance » → site « Malt ».
    assert_eq!(find("mon freelance", &["malt".into()]), Some(3));
    // À égalité, l'onglet déjà sélectionné.
    let same = vec![tab(1, "Doc", false), tab(2, "Doc", true)];
    assert_eq!(find_tab("doc", &[], &same, 0.8), Some(1));
}

#[test]
fn noms_de_la_base() {
    let i = sample();
    let names = kb_names("affinity photo", Some(&i), 0.8);
    assert!(names.contains(&"affinity photo 2".to_string()), "{names:?}");
    let names = kb_names("malt", Some(&i), 0.8);
    assert!(names.contains(&"malt".to_string()), "{names:?}");
    let names = kb_names("spotify", Some(&i), 0.8);
    assert!(names.contains(&"spotify".to_string()), "{names:?}");
    assert!(!names.iter().any(|n| n.contains("appsfolder")), "{names:?}");
    assert!(kb_names("inconnu total", Some(&i), 0.8).is_empty());
    assert!(kb_names("malt", None, 0.8).is_empty());
    // Une fenêtre trouvée par le nom affiché de la base dans son titre.
    let idx = Index::new(vec![app("Éditeur Pro 3", r"C:\Menu\EdPro.lnk"), site("www.exemple.fr", Some("Exemple"), 9, None)], vec![], vec![], Default::default(), None);
    let names = kb_names("editeur pro", Some(&idx), 0.8);
    assert!(names.contains(&"edpro".to_string()), "{names:?}");
    let w = win(1, "EdPro.exe", "projet.ed");
    assert_eq!(find_window("editeur pro", &names, &[w], false, 0.8, &[]).map(|w| w.hwnd), Some(1));
}

#[test]
fn menu_de_l_onglet() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let one = s(&["Nouvel onglet à droite", "Ajouter l'onglet à un nouveau groupe", "Déplacer l'onglet vers une nouvelle fenêtre", "Fermer l'onglet"]);
    assert_eq!(pick_move_item(&one), Some(MenuPick::Direct(2)));
    let many = s(&["Nouvel onglet à droite", "Déplacer l'onglet vers une autre fenêtre", "Fermer les autres onglets"]);
    assert_eq!(pick_move_item(&many), Some(MenuPick::Submenu(1)));
    assert_eq!(pick_move_item(&s(&["New tab to the right", "Move tab to new window", "Close tab"])), Some(MenuPick::Direct(1)));
    // Jamais « Fermer », même s'il parle de fenêtre.
    assert_eq!(pick_move_item(&s(&["Fermer l'onglet", "Fermer les onglets à droite", "Nouvelle fenêtre"])), None);
    assert_eq!(pick_new_window_item(&s(&["Facture - Chrome", "Nouvelle fenêtre"])), Some(1));
    assert_eq!(pick_new_window_item(&s(&["New window"])), Some(0));
    assert_eq!(pick_new_window_item(&s(&["Fermer"])), None);
}

#[test]
fn plan_rapide() {
    // 300 fenêtres fictives : le calcul du plan est négligeable devant les appels Win32.
    let wins: Vec<WinInfo> = (1..=300).map(|i| win(i, "app.exe", "Fenêtre")).collect();
    let t0 = std::time::Instant::now();
    for _ in 0..100 {
        let p = tile_plan(&wins, Some(150), 1, WORK, OWN, false);
        assert_eq!(p.steps.len(), 300);
    }
    assert!(t0.elapsed() < std::time::Duration::from_millis(300), "{:?}", t0.elapsed());
}

#[test]
fn programme_de_la_table() {
    assert_eq!(crate::pilot::quick::table_exe("bloc notes"), Some("notepad"));
    assert_eq!(crate::pilot::quick::table_exe("vs code"), Some("code"));
    assert_eq!(crate::pilot::quick::table_exe("parametres"), None);
    assert_eq!(crate::pilot::quick::table_exe("inconnu"), None);
}

// ------------------------------------------------------------------ essais sur ce PC (lecture seule)

/// Lecture des vraies fenêtres et calcul du plan, SANS rien déplacer ; n'affiche que des nombres.
/// `cargo test --release --bin sooavoice -- --ignored arrange::tests::lecture_des_fenetres --nocapture`
#[test]
#[ignore]
fn lecture_des_fenetres() {
    let _dpi = win::DpiGuard::per_monitor();
    assert!(win::DpiGuard::is_per_monitor());
    let t0 = Instant::now();
    let wins = win::list();
    let fg = win::foreground_hwnd();
    let monitor = win::monitor_of(fg);
    let work = win::work_area(monitor).expect("zone de travail");
    let plan = tile_plan(&wins, fg, monitor, work, std::process::id(), crate::win::foreground::current_process_elevated());
    let ms = t0.elapsed().as_millis();
    let useful_n = wins.iter().filter(|w| useful(w, std::process::id(), false)).count();
    let count = |f: &dyn Fn(&WinInfo) -> bool| wins.iter().filter(|w| f(w)).count();
    println!(
        "écartées : cloakées {}, réduites {}, outils {}, avec propriétaire {}, sans titre {}, shell {}, autre écran {}",
        count(&|w| w.cloaked),
        count(&|w| w.minimized),
        count(&|w| w.tool),
        count(&|w| w.owned),
        count(&|w| w.title.trim().is_empty()),
        count(&|w| crate::win::foreground::is_shell_class(&w.class)),
        count(&|w| w.monitor != monitor)
    );
    println!(
        "fenêtres visibles : {}, utiles : {useful_n}, zone : {}×{}, plan : {} placées, {} réduites, {} admin, {ms} ms",
        wins.len(),
        work.width(),
        work.height(),
        plan.placed(),
        plan.minimized(),
        plan.skipped_admin.len()
    );
    assert!(ms < 300, "{ms} ms");
}

/// Lecture des onglets de Chrome / Edge par UI Automation, SANS rien sélectionner ; nombres seulement.
#[test]
#[ignore]
fn lecture_des_onglets() {
    let wins: Vec<WinInfo> = win::list().into_iter().filter(|w| useful(w, std::process::id(), true)).collect();
    let t0 = Instant::now();
    let uia = tabs::Uia::open().expect("UI Automation");
    let live = uia.tabs(&wins);
    let browsers = wins.iter().filter(|w| w.is_browser()).count();
    let selected = live.iter().filter(|t| t.info.selected).count();
    println!("fenêtres de navigateur : {browsers}, onglets : {}, sélectionnés : {selected}, {} ms", live.len(), t0.elapsed().as_millis());
}

#[test]
fn onglets_a_detacher() {
    // Fenêtre 1 : trois onglets ; fenêtre 2 : deux ; fenêtre 3 : un seul.
    let tabs = vec![tab(1, "A", true), tab(1, "B", false), tab(1, "C", false), tab(2, "D", true), tab(2, "E", false), tab(3, "F", true)];
    use Pick::{Tab, Window};
    // Onglet parmi d'autres : détaché ; onglet seul : sa fenêtre.
    assert_eq!(resolve_tabs(&[Tab(0), Window(9)], &tabs), Ok(vec![Placing::Detach(0), Placing::Window(9)]));
    assert_eq!(resolve_tabs(&[Tab(5), Window(9)], &tabs), Ok(vec![Placing::Window(3), Placing::Window(9)]));
    // Les deux onglets d'une fenêtre : le premier détaché, le second reste dans sa fenêtre.
    assert_eq!(resolve_tabs(&[Tab(3), Tab(4)], &tabs), Ok(vec![Placing::Detach(3), Placing::Window(2)]));
    // « Chrome et Gmail » : la fenêtre nommée garde ses autres onglets, Gmail est détaché.
    assert_eq!(resolve_tabs(&[Window(1), Tab(1)], &tabs), Ok(vec![Placing::Window(1), Placing::Detach(1)]));
    // Onglet seul dans une fenêtre déjà nommée : conflit sur ce nom.
    assert_eq!(resolve_tabs(&[Window(3), Tab(5)], &tabs), Err(1));
    assert_eq!(resolve_tabs(&[Tab(5), Window(3)], &tabs), Err(0));
    assert_eq!(resolve_tabs(&[Window(9), Window(9)], &tabs), Err(1));
}

/// Chemin de `pilote-essai --sans-action` sur les vraies fenêtres : plan calculé, RIEN déplacé ;
/// n'affiche que des nombres et le succès.
#[test]
#[ignore]
fn essai_sans_action() {
    let ctx = Ctx { kb: None, threshold: kb::DEFAULT_THRESHOLD };
    for phrase in ["Range l'écran", "Mets Chrome et le bloc-notes côte à côte", "Va sur l'onglet Gmail", "Remets comme avant"] {
        let order = parse(phrase).expect("ordre reconnu");
        let t0 = Instant::now();
        let r = execute(&order, &ctx, Run::Dry);
        println!("{} : {} ({} lignes, {} ms)", order.describe(), if r.is_ok() { "plan" } else { "refus" }, r.map(|o| o.lines.len()).unwrap_or(0), t0.elapsed().as_millis());
    }
}

/// Un onglet non détaché : l'erreur (journal, historique) porte le nom dit, jamais le titre lu.
#[test]
fn erreur_sans_titre_d_onglet() {
    let t = tab(1, "Boîte de réception (12) - prenom.nom@exemple.fr", false);
    let e = detach_error("Gmail", "nouvelle fenêtre de l'onglet non apparue");
    assert_eq!(e, "onglet Gmail non détaché : nouvelle fenêtre de l'onglet non apparue ; rien n'est placé");
    assert!(!e.contains(&t.title) && !e.contains("prenom.nom"));
}

// ------------------------------------------------------------------ formulations, terminal, constat

#[test]
fn phrases_politesses_et_variantes() {
    let cols = |names: &[&str]| named(names, Layout::Columns);
    for p in [
        "Mets côte à côte Word et Excel",
        "Mets Word à côté de Excel",
        "Mets Word à côté d'Excel.",
        "Mets Word et Excel côtes à côtes",
        "Mets Word et Excel en côte à côte",
        "Peux-tu mettre Word et Excel côte à côte ?",
        "Tu peux mettre Word et Excel côte à côte s'il te plaît",
        "Est-ce que tu peux mettre Word et Excel côte à côte, merci",
        "S'il te plaît, mets Word et Excel côte à côte.",
        "Mets Word et Excel côte à côte, s'il te plaît. Merci !",
        "Place Word et Excel l'un à côté de l'autre",
    ] {
        assert_eq!(parse(p), cols(&["word", "excel"]), "{p}");
    }
    assert_eq!(parse("Mets Chrome à côté du terminal"), cols(&["chrome", "terminal"]));
    assert_eq!(parse("Mets côte à côte Chrome, Word et la console"), cols(&["chrome", "word", "console"]));
    assert_eq!(parse("Mets Chrome et l'invite de commandes côte à côte"), cols(&["chrome", "invite de commandes"]));
    assert_eq!(parse("Range l'écran, s'il te plaît."), Some(ArrangeOrder::Tile));
    assert_eq!(parse("Annule le rangement, merci"), Some(ArrangeOrder::Undo));
    // Faux noms (mot de liaison en fin de nom, phrase coupée, enchaînement) : pas un rangement.
    for p in [
        "Mets Word et côte à côte",
        "Mets Word et Excel de côte à côte",
        "Mets Word puis Excel côte à côte",
        "Mets Chrome à côté de",
        "Mets Chrome à côté du",
        "Mets Chrome à côté de Word et ferme Excel",
        "Mets la lampe à côté de la fenêtre à côté de la porte",
        "Mets côte à côte Word",
        "Mets côte à côte",
        "Merci",
        "S'il te plaît",
    ] {
        assert_eq!(parse(p), None, "{p}");
    }
    // « X à côté de Y » sans verbe : seulement si X est un programme ou un site connu, ou un terminal.
    assert_eq!(parse("Word à côté de Excel"), cols(&["word", "excel"]));
    assert_eq!(parse("Chrome à côté du terminal, s'il te plaît"), cols(&["chrome", "terminal"]));
    assert_eq!(parse("Le terminal à côté de Chrome"), cols(&["terminal", "chrome"]));
    assert_eq!(parse("Gmail à côté d'une fenêtre inconnue"), cols(&["gmail", "inconnue"]));
    for p in [
        "Regarde à côté de la porte",
        "C'est à côté de la gare",
        "Clique à côté de Chrome",
        "Ouvre Chrome à côté du terminal",
        "Le restaurant à côté de Word",
        "L'onglet Gmail à côté de Chrome",
        "Chrome à côté de",
        "Chrome à côté de Word et ferme Excel",
        "Chrome à côté de la grande fenêtre bleue qui est ouverte là",
    ] {
        assert_eq!(parse(p), None, "{p}");
    }
    assert_eq!(parse("Mets Word et Excel côte à côte").unwrap().kind(), "colonnes");
    assert_eq!(parse("Mets Word à gauche et Excel à droite").unwrap().kind(), "gauche et droite");
    assert_eq!(parse("Mets Word et Excel côte à côte").unwrap().target_count(), 2);
    assert_eq!((ArrangeOrder::Tile.kind(), ArrangeOrder::Tile.target_count()), ("mosaïque", 0));
    assert_eq!(parse("Va sur l'onglet Gmail").unwrap().kind(), "onglet");
}

fn term(hwnd: isize, title: &str) -> WinInfo {
    WinInfo { class: "CASCADIA_HOSTING_WINDOW_CLASS".into(), ..win(hwnd, "WindowsTerminal.exe", title) }
}

#[test]
fn le_terminal_par_ses_synonymes() {
    let wt = term(1, "Windows PowerShell");
    let conhost = WinInfo { class: "ConsoleWindowClass".into(), ..win(2, "cmd.exe", "Invite de commandes") };
    let doc = win(3, "chrome.exe", "Terminal et console - Google Chrome");
    let word = win(4, "WINWORD.EXE", "Le terminal de fret.docx - Word");
    for q in ["terminal", "terminale", "console", "invite de commandes", "ligne de commande", "powershell", "terminal windows"] {
        assert!(is_terminal_name(q), "{q}");
        assert_eq!(window_score(q, &[], &wt, false), 1.0, "{q}");
        assert_eq!(window_score(q, &[], &conhost, false), 1.0, "{q}");
        // Jamais un document ni un onglet dont le titre contient le mot.
        assert_eq!(window_score(q, &[], &doc, true), 0.0, "{q}");
        assert_eq!(window_score(q, &[], &word, false), 0.0, "{q}");
    }
    assert!(!is_terminal_name("terminal de fret"));
    assert!(!is_terminal_name("word"));
    // Les noms analysés tombent bien sur ces synonymes.
    for (p, n) in [
        ("Mets Chrome et le terminal côte à côte", "terminal"),
        ("Mets Chrome et la console côte à côte", "console"),
        ("Mets Chrome et la ligne de commande côte à côte", "ligne de commande"),
        ("Mets Chrome et PowerShell côte à côte", "powershell"),
        ("Mets Chrome et le terminal Windows côte à côte", "terminal windows"),
        ("Mets Chrome et la terminale côte à côte", "terminale"),
    ] {
        match parse(p) {
            Some(ArrangeOrder::Named { targets, .. }) => assert!(targets[1].name == n && is_terminal_name(&targets[1].name), "{p} : {targets:?}"),
            o => panic!("{p} : {o:?}"),
        }
    }
}

#[test]
fn conversation_du_pilote_jamais_prise_pour_le_terminal() {
    // La fenêtre de la conversation est la plus haute : « le terminal » désigne l'autre.
    let session = WinInfo { pilot_session: true, ..term(1, "✳ Conversation") };
    let other = term(2, "Windows PowerShell");
    let wins = vec![session.clone(), other.clone(), win(3, "chrome.exe", "Nouvel onglet - Google Chrome")];
    assert_eq!(find_window("terminal", &[], &wins, false, 0.8, &[]).map(|w| w.hwnd), Some(2));
    // Dans l'autre ordre aussi.
    let wins = vec![other.clone(), session.clone()];
    assert_eq!(find_window("console", &[], &wins, false, 0.8, &[]).map(|w| w.hwnd), Some(2));
    // Seule fenêtre de terminal : acceptée.
    let wins = vec![win(3, "chrome.exe", "Nouvel onglet - Google Chrome"), session.clone()];
    assert_eq!(find_window("terminal", &[], &wins, false, 0.8, &[]).map(|w| w.hwnd), Some(1));
    // L'autre déjà prise par un nom précédent : il reste celle de la conversation.
    let wins = vec![session, other];
    assert_eq!(find_window("terminal", &[], &wins, false, 0.8, &[2]).map(|w| w.hwnd), Some(1));
    // Aucun terminal.
    assert_eq!(find_window("terminal", &[], &[win(3, "chrome.exe", "Terminal - Google Chrome")], true, 0.8, &[]).map(|w| w.hwnd), None);
}

#[test]
fn fenetres_de_la_conversation_du_pilote() {
    use crate::pilot::delegate::Proc;
    let p = |pid: u32, parent: u32, exe: &str| Proc { pid, parent, exe: exe.into() };
    let procs = vec![p(10, 1, "WindowsTerminal.exe"), p(20, 10, "pwsh.exe"), p(30, 20, "claude.exe"), p(11, 1, "WindowsTerminal.exe"), p(50, 1, "chrome.exe")];
    let at = |hwnd: isize, pid: u32, title: &str| WinInfo { pid, ..term(hwnd, title) };
    // Deux processus de terminal : celui qui est l'ancêtre de claude.exe.
    let wins = vec![at(1, 10, "PowerShell"), at(2, 11, "PowerShell"), WinInfo { pid: 50, ..win(3, "chrome.exe", "Page") }];
    assert_eq!(pilot_session_windows(&wins, &procs, 30), vec![1]);
    // Un seul processus, deux fenêtres (Windows Terminal) : celle au titre de Claude Code.
    let wins = vec![at(1, 10, "PowerShell"), at(2, 10, "✳ Rangement des fenêtres")];
    assert_eq!(pilot_session_windows(&wins, &procs, 30), vec![2]);
    // Aucun titre ne tranche : les deux (aucune n'est alors préférée à l'autre).
    let wins = vec![at(1, 10, "PowerShell"), at(2, 10, "Administrateur")];
    assert_eq!(pilot_session_windows(&wins, &procs, 30), vec![1, 2]);
    // Processus inconnu, ancêtre qui n'est pas un terminal, boucle de parents : rien, sans boucler.
    assert!(pilot_session_windows(&wins, &procs, 999).is_empty());
    let wins = vec![WinInfo { pid: 50, ..win(3, "chrome.exe", "Page") }];
    assert!(pilot_session_windows(&wins, &[p(50, 1, "chrome.exe"), p(60, 50, "claude.exe")], 60).is_empty());
    assert!(pilot_session_windows(&[at(1, 10, "PowerShell")], &[p(70, 71, "claude.exe"), p(71, 70, "x.exe")], 70).is_empty());
}

#[test]
fn bulle_de_l_annulation_relue() {
    let rien = win::Ajouts::default();
    assert_eq!(undo_message(3, 3, rien), Ok("Rangement annulé : 3 fenêtres remises comme avant".into()));
    assert_eq!(undo_message(1, 1, rien), Ok("Rangement annulé : 1 fenêtre remise comme avant".into()));
    assert_eq!(undo_message(3, 2, rien), Err("annulation incomplète : 2 fenêtres sur 3 remises comme avant".into()));
    assert_eq!(undo_message(2, 0, rien), Err("annulation incomplète : 0 fenêtre sur 2 remise comme avant".into()));
    assert!(undo_message(0, 0, rien).is_err());
    // Onglet détaché ou programme lancé par le rangement : l'annulation ne les défait pas, dit.
    assert_eq!(
        undo_message(2, 2, win::Ajouts { onglets: 1, programmes: 0 }),
        Ok("Rangement annulé : 2 fenêtres remises comme avant ; 1 onglet détaché par le rangement n'est pas rattaché".into())
    );
    assert_eq!(
        undo_message(2, 2, win::Ajouts { onglets: 2, programmes: 1 }),
        Ok("Rangement annulé : 2 fenêtres remises comme avant ; 2 onglets détachés par le rangement ne sont pas rattachés ; 1 programme lancé par le rangement n'est pas refermé".into())
    );
    assert_eq!(
        undo_message(2, 1, win::Ajouts { onglets: 0, programmes: 2 }),
        Err("annulation incomplète : 1 fenêtre sur 2 remise comme avant ; 2 programmes lancés par le rangement ne sont pas refermés".into())
    );
}

/// Fenêtre de la console lue par le processus auxiliaire : elle seule est marquée, même quand le
/// titre ne départage rien (plusieurs fenêtres Windows Terminal avec Claude Code, ou aucune).
#[test]
fn fenetre_de_la_console_critere_sur() {
    use crate::pilot::delegate::Proc;
    let p = |pid: u32, parent: u32, exe: &str| Proc { pid, parent, exe: exe.into() };
    let procs = vec![p(10, 1, "WindowsTerminal.exe"), p(30, 10, "claude.exe")];
    let at = |hwnd: isize, pid: u32, title: &str| WinInfo { pid, ..term(hwnd, title) };
    // Un processus, trois fenêtres, toutes au titre de Claude Code : le titre marquerait les trois.
    let wins = vec![at(1, 10, "✳ Autre travail"), at(2, 10, "✳ Conversation du pilote"), at(3, 10, "✳ Encore un autre")];
    assert_eq!(pilot_session_windows(&wins, &procs, 30), vec![1, 2, 3]);
    assert_eq!(session_marks(&wins, Some(2), &procs, 30), vec![2]);
    // Aucune au titre de Claude Code : pareil.
    let wins = vec![at(1, 10, "PowerShell"), at(2, 10, "Administrateur")];
    assert_eq!(session_marks(&wins, Some(2), &procs, 30), vec![2]);
    // Console illisible, ou fenêtre absente de la liste (console cachée sans propriétaire) : le
    // critère incertain.
    assert_eq!(session_marks(&wins, None, &procs, 30), vec![1, 2]);
    assert_eq!(session_marks(&wins, Some(99), &procs, 30), vec![1, 2]);
    // Et « le terminal » désigne alors l'autre fenêtre, même si celle de la conversation est la plus haute.
    let mut wins = vec![at(2, 10, "✳ Conversation du pilote"), at(1, 10, "✳ Autre travail")];
    let marks = session_marks(&wins, Some(2), &procs, 30);
    for w in wins.iter_mut() {
        w.pilot_session = marks.contains(&w.hwnd);
    }
    assert_eq!(find_window("terminal", &[], &wins, false, 0.8, &[]).map(|w| w.hwnd), Some(1));
    // Sortie du processus auxiliaire.
    assert_eq!(win::parse_hwnd("  1312066\r\n"), Some(1312066));
    assert_eq!(win::parse_hwnd("0"), None);
    assert_eq!(win::parse_hwnd(""), None);
    assert_eq!(win::parse_hwnd("Erreur : console inaccessible"), None);
}

/// Fenêtre fictive dont la partie visible est `r`.
fn at_rect(hwnd: isize, r: Rect) -> WinInfo {
    WinInfo { rect: r, frame: r, normal: r, ..win(hwnd, "app.exe", &format!("Fenêtre {hwnd}")) }
}

const LEFT: Rect = Rect::new(0, 0, 1280, 1392);
const RIGHT: Rect = Rect::new(1280, 0, 2560, 1392);

#[test]
fn etat_constate_d_une_fenetre() {
    let state = |after: &[WinInfo], before: Option<Rect>, slots: &[isize]| slot_state(1, LEFT, before, 1, after, OWN, slots);
    let old = Rect::new(100, 100, 1100, 800);
    assert_eq!(state(&[at_rect(1, LEFT)], Some(old), &[1]), SlotState::Ok);
    // Écart admis : 8 px par bord.
    assert_eq!(state(&[at_rect(1, Rect::new(8, 0, 1272, 1392))], Some(old), &[1]), SlotState::Ok);
    assert_eq!(state(&[at_rect(1, Rect::new(9, 0, 1280, 1392))], Some(old), &[1]), SlotState::Misplaced);
    // N'a pas bougé du tout.
    assert_eq!(state(&[at_rect(1, old)], Some(old), &[1]), SlotState::Unmoved);
    assert_eq!(state(&[at_rect(1, old)], None, &[1]), SlotState::Misplaced);
    // Taille minimale plus large que la colonne : en place, et dit.
    assert_eq!(state(&[at_rect(1, Rect::new(0, 0, 1500, 1392))], Some(old), &[1]), SlotState::Larger);
    assert_eq!(state(&[at_rect(1, Rect::new(0, 0, 1000, 1392))], Some(old), &[1]), SlotState::Misplaced, "plus étroite : pas en place");
    // Disparue, cachée, réduite, autre écran.
    assert_eq!(state(&[], Some(old), &[1]), SlotState::Gone);
    assert_eq!(state(&[WinInfo { visible: false, ..at_rect(1, LEFT) }], Some(old), &[1]), SlotState::Gone);
    assert_eq!(state(&[WinInfo { cloaked: true, ..at_rect(1, LEFT) }], Some(old), &[1]), SlotState::Gone);
    assert_eq!(state(&[WinInfo { minimized: true, ..at_rect(1, LEFT) }], Some(old), &[1]), SlotState::Minimized);
    assert_eq!(state(&[WinInfo { monitor: 2, ..at_rect(1, LEFT) }], Some(old), &[1]), SlotState::OtherMonitor);
    // Recouverte : une autre fenêtre utile au-dessus (avant elle dans la liste) sur sa place.
    let above = at_rect(5, Rect::new(200, 200, 1200, 1000));
    assert_eq!(state(&[above.clone(), at_rect(1, LEFT)], Some(old), &[1]), SlotState::Covered);
    // Dessous, autre colonne du même plan, Sooavoice, réduite, petit recouvrement : pas recouverte.
    assert_eq!(state(&[at_rect(1, LEFT), above.clone()], Some(old), &[1]), SlotState::Ok);
    assert_eq!(state(&[above.clone(), at_rect(1, LEFT)], Some(old), &[1, 5]), SlotState::Ok);
    assert_eq!(state(&[WinInfo { pid: OWN, ..above.clone() }, at_rect(1, LEFT)], Some(old), &[1]), SlotState::Ok);
    assert_eq!(state(&[WinInfo { minimized: true, ..above.clone() }, at_rect(1, LEFT)], Some(old), &[1]), SlotState::Ok);
    assert_eq!(state(&[at_rect(5, Rect::new(1000, 0, 1600, 500)), at_rect(1, LEFT)], Some(old), &[1]), SlotState::Ok);
    assert_eq!(state(&[at_rect(5, RIGHT), at_rect(1, LEFT)], Some(old), &[1]), SlotState::Ok);
}

#[test]
fn effet_constate_et_bulle_d_une_disposition() {
    let wins: Vec<WinInfo> = (1..=5).map(|i| win(i, "app.exe", &format!("Fenêtre {i}"))).collect();
    let plan = named_plan(&[wins[3].clone(), wins[1].clone()], &wins, 1, WORK, OWN, false);
    let names = ["Chrome", "Terminal"];
    let min = |i: isize| WinInfo { minimized: true, ..win(i, "app.exe", "x") };
    // Tout en place, les trois autres réduites.
    let after = vec![at_rect(4, LEFT), at_rect(2, RIGHT), min(1), min(3), min(5)];
    let e = plan_effect(&plan, &wins, &after, 1, OWN);
    assert_eq!(e.states, vec![(4, SlotState::Ok), (2, SlotState::Ok)]);
    assert_eq!((e.placed(), e.minimized, e.not_minimized, e.all_placed()), (2, 3, 0, true));
    assert_eq!(named_message(&names, &[4, 2], &e, 0).unwrap(), "Disposition : Chrome | Terminal, 3 réduites");
    assert_eq!(named_message(&names, &[4, 2], &e, 1).unwrap(), "Disposition : Chrome | Terminal, 3 réduites (1 fenêtre administrateur ignorée)");
    // La seconde n'a pas bougé : erreur qui dit laquelle, jamais « fait ».
    let after = vec![at_rect(4, LEFT), wins[1].clone(), min(1), min(3), min(5)];
    let e = plan_effect(&plan, &wins, &after, 1, OWN);
    assert_eq!(e.state_of(2), Some(SlotState::Unmoved));
    assert!(!e.all_placed());
    assert_eq!(named_message(&names, &[4, 2], &e, 0).unwrap_err(), "Chrome est placé, Terminal n'a pas bougé");
    // Une fenêtre à réduire restée affichée par-dessus : recouverte, et le compte des réduites est le vrai.
    let after = vec![at_rect(3, Rect::new(100, 100, 1100, 900)), at_rect(4, LEFT), at_rect(2, RIGHT), min(1), min(5)];
    let e = plan_effect(&plan, &wins, &after, 1, OWN);
    assert_eq!((e.minimized, e.not_minimized), (2, 1));
    assert_eq!(e.state_of(4), Some(SlotState::Covered));
    assert_eq!(named_message(&names, &[4, 2], &e, 0).unwrap_err(), "Chrome est recouvert par une autre fenêtre, Terminal est placé");
    // Restée affichée mais ailleurs (ne recouvre rien d'important) : fait, et dit.
    let after = vec![at_rect(4, LEFT), at_rect(2, RIGHT), at_rect(3, Rect::new(1200, 600, 1500, 800)), min(1), min(5)];
    let e = plan_effect(&plan, &wins, &after, 1, OWN);
    assert_eq!(named_message(&names, &[4, 2], &e, 0).unwrap(), "Disposition : Chrome | Terminal, 2 réduites (1 fenêtre non réduite)");
    // Taille minimale ; fenêtre disparue ; restée réduite.
    let after = vec![at_rect(4, Rect::new(0, 0, 1400, 1392)), at_rect(2, RIGHT)];
    let e = plan_effect(&plan, &wins, &after, 1, OWN);
    assert_eq!(e.minimized, 3, "fenêtres disparues : plus rien à réduire");
    assert_eq!(
        named_message(&names, &[4, 2], &e, 0).unwrap(),
        "Disposition : Chrome | Terminal, 3 réduites ; Chrome garde sa taille minimale, plus large que sa colonne"
    );
    let e = plan_effect(&plan, &wins, &[at_rect(4, LEFT), min(2)], 1, OWN);
    assert_eq!(named_message(&names, &[4, 2], &e, 0).unwrap_err(), "Chrome est placé, Terminal est resté réduit");
    let e = plan_effect(&plan, &wins, &[at_rect(4, LEFT)], 1, OWN);
    assert_eq!(named_message(&names, &[4, 2], &e, 0).unwrap_err(), "Chrome est placé, Terminal a disparu");
    // Fenêtre absente de l'effet (jamais placée) : erreur aussi.
    assert!(named_message(&names, &[4, 99], &e, 0).is_err());
}

#[test]
fn effet_constate_de_la_mosaique() {
    let wins: Vec<WinInfo> = (1..=2).map(|i| win(i, "app.exe", &format!("Fenêtre {i}"))).collect();
    let plan = tile_plan(&wins, Some(1), 1, WORK, OWN, false);
    let (a, b) = (Rect::new(0, 0, 1536, 1392), Rect::new(1536, 0, 2560, 1392));
    let e = plan_effect(&plan, &wins, &[at_rect(1, a), at_rect(2, b)], 1, OWN);
    assert_eq!(tile_message(&e, 0).unwrap(), "Écran rangé : 2 fenêtres");
    let e = plan_effect(&plan, &wins, &[at_rect(1, a), wins[1].clone()], 1, OWN);
    let err = tile_message(&e, 0).unwrap_err();
    assert_eq!(err, "1 fenêtre en place sur 2 : 1 n'a pas bougé");
    // Une seule fenêtre : agrandie, relue agrandie.
    let one = tile_plan(&wins[..1], None, 1, WORK, OWN, false);
    let e = plan_effect(&one, &wins, &[WinInfo { maximized: true, ..wins[0].clone() }], 1, OWN);
    assert_eq!(tile_message(&e, 0).unwrap(), "Écran rangé : 1 fenêtre");
    let e = plan_effect(&one, &wins, &[wins[0].clone()], 1, OWN);
    assert!(tile_message(&e, 0).is_err());
}

#[test]
fn fenetre_d_une_application_lancee() {
    let before = [1, 2];
    let wins = vec![win(9, "Notepad.exe", "Sans titre - Bloc-notes"), win(1, "chrome.exe", "Page - Google Chrome"), win(2, "Notepad.exe", "notes.txt - Bloc-notes")];
    // La fenêtre NOUVELLE du programme, pas celle qui existait.
    assert_eq!(launched_window("bloc notes", &[], &before, &wins, 0.8, OWN).map(|w| w.hwnd), Some(9));
    // Rien de neuf encore ; une fenêtre neuve d'un autre programme ; la nôtre.
    assert_eq!(launched_window("bloc notes", &[], &[1, 2, 9], &wins, 0.8, OWN).map(|w| w.hwnd), None);
    assert_eq!(launched_window("excel", &[], &before, &wins, 0.8, OWN).map(|w| w.hwnd), None);
    let own = vec![WinInfo { pid: OWN, ..win(9, "Notepad.exe", "Bloc-notes") }];
    assert_eq!(launched_window("bloc notes", &[], &before, &own, 0.8, OWN).map(|w| w.hwnd), None);
    // Terminal lancé.
    assert_eq!(launched_window("terminal", &[], &before, &[term(7, "PowerShell")], 0.8, OWN).map(|w| w.hwnd), Some(7));
}

#[test]
fn programme_connu_jamais_un_onglet() {
    use crate::pilot::quick::{QuickCommand, Resolver, programme_connu};
    let r = Resolver { search_unknown: false, ..Default::default() };
    let open = |n: &str| programme_connu(n, &r).map(|l| (matches!(l.cmd, QuickCommand::Open { .. }), l.jamais_onglet));
    // Table des ordres simples, synonymes du terminal : un programme, lancé s'il n'est pas ouvert.
    for n in ["terminal", "console", "powershell", "bloc notes", "calculatrice", "excel", "chrome"] {
        assert_eq!(open(n), Some((true, true)), "{n}");
    }
    // Sites, dossiers, inconnus : pas des programmes à lancer.
    for n in ["gmail", "youtube", "telechargements", "zorglub", ""] {
        assert_eq!(open(n), None, "{n}");
    }
    // Application de la base : lancée si aucun onglet ne porte ce nom.
    let i = sample();
    let r = Resolver { kb: Some(&i), search_unknown: false, ..Default::default() };
    assert_eq!(programme_connu("affinity", &r).map(|l| l.jamais_onglet), Some(false));
    assert!(programme_connu("gmail", &r).is_none());
}

#[test]
fn bulle_de_l_onglet_relu() {
    assert_eq!(tab_message("Gmail", Some(true), true), Ok(("Onglet affiché : Gmail".into(), true)));
    // Sélection illisible : jamais « affiché ».
    let (m, v) = tab_message("Gmail", None, true).unwrap();
    assert!(!v && m.contains("non vérifiée"), "{m}");
    assert!(tab_message("Gmail", Some(false), true).unwrap_err().contains("n'a pas été sélectionné"));
    assert!(tab_message("Gmail", Some(true), false).unwrap_err().contains("premier plan"));
    assert!(tab_message("Gmail", None, false).is_err());
}

/// Sur le vrai bureau (jamais lancé par la suite ordinaire) : la fenêtre qui affiche la console
/// de CE processus de test. À lancer depuis un terminal (`cargo test --release --bin sooavoice
/// console_du_processus -- --ignored`) ; le processus quitte sa console pour la lire, donc le
/// résultat (programme et classe, jamais de titre) est écrit dans le dossier temporaire :
/// `sooavoice-console-fenetre.txt`. Attendu : la fenêtre du terminal d'où le test est lancé.
#[test]
#[ignore = "vrai bureau : lit la fenêtre de la console d'un processus"]
fn console_du_processus_lue_en_vrai() {
    let wins = win::list();
    let h = win::console_window(std::process::id());
    let found = h.as_ref().ok().and_then(|h| wins.iter().find(|w| w.hwnd == *h)).map(|w| (w.exe.clone(), w.class.clone()));
    let text = format!("console : {h:?}\nfenêtre de premier niveau : {found:?}\n");
    std::fs::write(std::env::temp_dir().join("sooavoice-console-fenetre.txt"), text).unwrap();
    assert!(found.is_some(), "aucune fenêtre visible pour la console");
}
