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
