//! Banc du correcteur (contrat §5) : passe sans modèle, modèle local, gardien.
//!
//! Entrées : un jeu TSV (format de testdata/pieges.tsv) ou, avec `--prive`, l'historique local des
//! dictées (%LOCALAPPDATA%\Sooavoice\historique\*.jsonl) avec le vocabulaire et les remplacements de
//! l'utilisateur (%APPDATA%\Sooavoice\) et la table de base du dépôt.
//!
//! Sorties : métriques agrégées sur la sortie standard (jamais de texte en mode `--prive`) et rapport
//! ligne par ligne dans le dossier des rapports (par défaut
//! %USERPROFILE%\dev\correcteur-modeles\rapports\<nom>.tsv), hors du dépôt.
//!
//! Exemples :
//!   banc-correcteur --jeu crates/sooavoice-correcteur/testdata/pieges.tsv --passe-seule
//!   banc-correcteur --jeu …/pieges.tsv --serveur …\llama-server.exe --modele …\Qwen3.5-2B-Q4_K_M.gguf --device Vulkan1
//!   banc-correcteur --prive --ollama qwen3.5:2b

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;
use sooavoice_correcteur::llama::{corriger_texte, Client, ConfigServeur, Issue};
use sooavoice_correcteur::{invariants_de_sens, DictionnaireListe, Origine, Vocab};

/// Table de remplacements générique du dépôt (aucune donnée personnelle).
const REMPLACEMENTS_BASE: &str = include_str!("../../../../assets/remplacements-base.tsv");
/// Paires de base de vrais mots, que l'appli ne donne jamais au correcteur.
const REMPLACEMENTS_BASE_VRAIS_MOTS: &str = include_str!("../../../../assets/remplacements-base-vrais-mots.tsv");
/// Vocabulaire de base livré : un terme qui y figure (ou bonne forme d'une paire de base) compte
/// comme de base, les autres comme ajoutés par l'utilisateur.
const VOCABULAIRE_BASE: &str = include_str!("../../../../assets/vocabulaire-base.txt");

const AIDE: &str = "\
banc-correcteur : mesure du correcteur (passe sans modèle, modèle local, gardien)

Entrée (une des deux) :
  --jeu FICHIER.tsv        jeu au format pieges.tsv (id, categorie, source, reference, sens_piege)
  --prive                  historique local des dictées ; vocabulaire et remplacements de
                           l'utilisateur. Seuls des comptes sont écrits sur la sortie standard.
Vocabulaire (sinon, pour --jeu : vocab-pieges.txt et remplacements-pieges.tsv à côté du jeu) :
  --vocab FICHIER          un terme par ligne (répétable)
  --remplacements FICHIER  mal<TAB>bon (répétable)
  --base                   ajoute assets/remplacements-base.tsv (toujours vrai avec --prive)
  --dictionnaire FICHIER   mots français connus, un par ligne (sinon : pas de dictionnaire,
                           plusieurs mots ne vont jamais vers une forme, même de l'utilisateur)
Un terme de assets/vocabulaire-base.txt, ou bonne forme d'une paire de remplacements-base.tsv,
compte comme vocabulaire de base ; les autres comme ajoutés par l'utilisateur.
Moteur (sinon : passe seule) :
  --passe-seule            pas de modèle
  --serveur EXE --modele GGUF [--device NOM] [--ngl N] [--journal FICHIER]
                           lance llama-server sur un port libre de 127.0.0.1
  --ollama NOM [--url http://127.0.0.1:11434/v1]
                           point d'accès compatible OpenAI déjà en marche
Divers :
  --limite N               N premières lignes du jeu (N dernières dictées avec --prive)
  --delai-ms N             délai maximal par phrase (4000)
  --nom NOM                nom du rapport (sans extension)
  --rapports DOSSIER       dossier des rapports
";

struct Options {
    jeu: Option<PathBuf>,
    prive: bool,
    vocab: Vec<PathBuf>,
    remplacements: Vec<PathBuf>,
    base: bool,
    dictionnaire: Option<PathBuf>,
    passe_seule: bool,
    serveur: Option<PathBuf>,
    modele: Option<PathBuf>,
    device: Option<String>,
    ngl: u32,
    journal: Option<PathBuf>,
    ollama: Option<String>,
    url: String,
    limite: Option<usize>,
    delai: Duration,
    nom: Option<String>,
    rapports: Option<PathBuf>,
}

fn lire_options() -> Result<Options, String> {
    let mut o = Options {
        jeu: None,
        prive: false,
        vocab: vec![],
        remplacements: vec![],
        base: false,
        dictionnaire: None,
        passe_seule: false,
        serveur: None,
        modele: None,
        device: None,
        ngl: 99,
        journal: None,
        ollama: None,
        url: "http://127.0.0.1:11434/v1".into(),
        limite: None,
        delai: Duration::from_millis(4000),
        nom: None,
        rapports: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut valeur = || args.next().ok_or_else(|| format!("valeur manquante après {a}"));
        match a.as_str() {
            "--jeu" => o.jeu = Some(valeur()?.into()),
            "--prive" => o.prive = true,
            "--vocab" => o.vocab.push(valeur()?.into()),
            "--remplacements" => o.remplacements.push(valeur()?.into()),
            "--base" => o.base = true,
            "--dictionnaire" => o.dictionnaire = Some(valeur()?.into()),
            "--passe-seule" => o.passe_seule = true,
            "--serveur" => o.serveur = Some(valeur()?.into()),
            "--modele" => o.modele = Some(valeur()?.into()),
            "--device" => o.device = Some(valeur()?),
            "--ngl" => o.ngl = valeur()?.parse().map_err(|_| "--ngl : nombre attendu")?,
            "--journal" => o.journal = Some(valeur()?.into()),
            "--ollama" => o.ollama = Some(valeur()?),
            "--url" => o.url = valeur()?,
            "--limite" => o.limite = Some(valeur()?.parse().map_err(|_| "--limite : nombre attendu")?),
            "--delai-ms" => o.delai = Duration::from_millis(valeur()?.parse().map_err(|_| "--delai-ms : nombre attendu")?),
            "--nom" => o.nom = Some(valeur()?),
            "--rapports" => o.rapports = Some(valeur()?.into()),
            "-h" | "--help" => {
                print!("{AIDE}");
                std::process::exit(0);
            }
            _ => return Err(format!("option inconnue : {a}\n\n{AIDE}")),
        }
    }
    if o.jeu.is_some() == o.prive {
        return Err(format!("donner --jeu FICHIER ou --prive (un seul)\n\n{AIDE}"));
    }
    if o.serveur.is_some() != o.modele.is_some() {
        return Err("--serveur et --modele vont ensemble".into());
    }
    if o.passe_seule && (o.serveur.is_some() || o.ollama.is_some()) {
        return Err("--passe-seule exclut --serveur et --ollama".into());
    }
    if o.serveur.is_some() && o.ollama.is_some() {
        return Err("--serveur ou --ollama, pas les deux".into());
    }
    Ok(o)
}

struct Cas {
    id: String,
    categorie: String,
    source: String,
    reference: Option<String>,
}

fn lire_jeu(chemin: &Path) -> Result<Vec<Cas>, String> {
    let texte = std::fs::read_to_string(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    let mut cas = Vec::new();
    for (i, ligne) in texte.trim_start_matches('\u{feff}').lines().enumerate().skip(1) {
        let ligne = ligne.trim_end_matches('\r');
        if ligne.trim().is_empty() || ligne.starts_with('#') {
            continue;
        }
        let c: Vec<&str> = ligne.split('\t').collect();
        if c.len() < 3 {
            return Err(format!("{} ligne {} : au moins 3 colonnes attendues", chemin.display(), i + 1));
        }
        let reference = c.get(3).map(|r| r.to_string()).filter(|r| !r.is_empty());
        cas.push(Cas { id: c[0].into(), categorie: c[1].into(), source: c[2].into(), reference });
    }
    Ok(cas)
}

/// Dictées de l'historique local, dans l'ordre (jours puis lignes), sans doublons.
fn lire_historique() -> Result<Vec<Cas>, String> {
    let local = std::env::var("LOCALAPPDATA").map_err(|_| "LOCALAPPDATA absent")?;
    let dossier = Path::new(&local).join("Sooavoice").join("historique");
    let mut fichiers: Vec<PathBuf> = std::fs::read_dir(&dossier)
        .map_err(|e| format!("historique illisible : {e}"))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    fichiers.sort();
    let mut vus = std::collections::HashSet::new();
    let mut cas = Vec::new();
    for f in fichiers {
        let Ok(texte) = std::fs::read_to_string(&f) else { continue };
        for ligne in texte.lines() {
            let Ok(v) = serde_json::from_str::<Value>(ligne) else { continue };
            let Some(t) = v["text"].as_str() else { continue };
            let t = t.trim();
            if t.is_empty() || !vus.insert(t.to_string()) {
                continue;
            }
            cas.push(Cas { id: format!("h{:05}", cas.len() + 1), categorie: "prive".into(), source: t.into(), reference: None });
        }
    }
    Ok(cas)
}

fn lignes_utiles(texte: &str) -> impl Iterator<Item = &str> {
    texte.lines().map(|l| l.trim_start_matches('\u{feff}').trim()).filter(|l| !l.is_empty() && !l.starts_with('#'))
}

fn paires(texte: &str) -> Vec<(String, String)> {
    lignes_utiles(texte)
        .filter_map(|l| l.split_once('\t'))
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
        .collect()
}

fn lire(p: &Path) -> Result<String, String> {
    std::fs::read_to_string(p).map_err(|e| format!("{} : {e}", p.display()))
}

/// Clé d'un terme : blancs fusionnés, minuscules.
fn cle_terme(t: &str) -> String {
    t.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn charger_vocab(o: &Options) -> Result<(Vocab, usize, usize), String> {
    let (mut vocab, mut rempl) = (o.vocab.clone(), o.remplacements.clone());
    if o.prive {
        let app = std::env::var("APPDATA").map_err(|_| "APPDATA absent")?;
        let d = Path::new(&app).join("Sooavoice");
        for (liste, nom) in [(&mut vocab, "vocabulaire.txt"), (&mut rempl, "remplacements.tsv")] {
            if d.join(nom).exists() {
                liste.push(d.join(nom));
            }
        }
    } else if vocab.is_empty() && rempl.is_empty() {
        if let Some(dir) = o.jeu.as_deref().and_then(Path::parent) {
            for (liste, nom) in [(&mut vocab, "vocab-pieges.txt"), (&mut rempl, "remplacements-pieges.tsv")] {
                if dir.join(nom).exists() {
                    liste.push(dir.join(nom));
                }
            }
        }
    }
    let mut mots = Vec::new();
    for p in &vocab {
        mots.extend(lignes_utiles(&lire(p)?).map(String::from));
    }
    let mut ps = Vec::new();
    if o.prive || o.base {
        ps.extend(paires(REMPLACEMENTS_BASE));
    }
    for p in &rempl {
        ps.extend(paires(&lire(p)?));
    }
    // Comme l'appli (src/correct.rs, `vocab_depuis`).
    let exclues = paires(REMPLACEMENTS_BASE_VRAIS_MOTS);
    ps.retain(|(a, b)| !exclues.iter().any(|(ea, eb)| ea.eq_ignore_ascii_case(a) && eb == b));
    let (nm, np) = (mots.len(), ps.len());
    let base: std::collections::HashSet<String> =
        lignes_utiles(VOCABULAIRE_BASE).map(cle_terme).chain(paires(REMPLACEMENTS_BASE).iter().map(|(_, b)| cle_terme(b))).collect();
    let de_base = |t: &str| base.contains(&cle_terme(t));
    let mut v = Vocab::vide();
    let aucune = Vec::<(String, String)>::new;
    v.ajouter(mots.iter().filter(|m| !de_base(m)), aucune(), Origine::Utilisateur);
    v.ajouter(mots.iter().filter(|m| de_base(m)), aucune(), Origine::Base);
    v.ajouter(Vec::<String>::new(), ps.iter().filter(|(_, b)| !de_base(b)).cloned(), Origine::Utilisateur);
    v.ajouter(Vec::<String>::new(), ps.iter().filter(|(_, b)| de_base(b)).cloned(), Origine::Base);
    if let Some(p) = &o.dictionnaire {
        let d = DictionnaireListe::new(lignes_utiles(&lire(p)?).map(String::from).collect::<Vec<_>>());
        v = v.avec_dictionnaire(std::sync::Arc::new(d));
    }
    Ok((v, nm, np))
}

// ---------------------------------------------------------------------------------------------
// Éditions mot à mot, pour la précision et le rappel contre la référence.

fn jetons(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut mot = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() || c == '\'' || c == '’' || c == '-' {
            mot.push(c);
        } else {
            if !mot.is_empty() {
                out.push(std::mem::take(&mut mot));
            }
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
        }
    }
    if !mot.is_empty() {
        out.push(mot);
    }
    out
}

/// Écarts (début, fin dans la source, remplacement) entre la source et une version.
fn editions(source: &str, version: &str) -> Vec<(usize, usize, String)> {
    let (a, b) = (jetons(source), jetons(version));
    let (n, m) = (a.len(), b.len());
    let mut l = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = if a[i] == b[j] { l[i + 1][j + 1] + 1 } else { l[i + 1][j].max(l[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (si, sj) = (i, j);
        while (i < n || j < m) && !(i < n && j < m && a[i] == b[j]) {
            if j < m && (i == n || l[i][j + 1] >= l[i + 1][j]) {
                j += 1;
            } else {
                i += 1;
            }
        }
        out.push((si, i, b[sj..j].join(" ")));
    }
    out
}

fn quantile(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let k = ((v.len() as f64 - 1.0) * q).round() as usize;
    v[k]
}

fn part(a: usize, b: usize) -> String {
    if b == 0 {
        "-".into()
    } else {
        format!("{:.1} % ({a}/{b})", 100.0 * a as f64 / b as f64)
    }
}

/// Catégorie d'une raison de refus : le texte entre « » et entre [ ] est masqué, les chiffres
/// aussi. Ce qui reste est un gabarit fixe du gardien, sans rien de la dictée.
fn categorie_refus(raison: &str) -> String {
    let mut out = String::new();
    let mut profondeur: Option<char> = None;
    for c in raison.chars() {
        match (profondeur, c) {
            (None, '«') => {
                out.push_str("«…»");
                profondeur = Some('»');
            }
            (None, '[') => {
                out.push_str("[…]");
                profondeur = Some(']');
            }
            (Some(f), x) if x == f => profondeur = None,
            (Some(_), _) => {}
            (None, x) if x.is_ascii_digit() => {
                if !out.ends_with('N') {
                    out.push('N');
                }
            }
            (None, x) => out.push(x),
        }
    }
    if profondeur.is_some() {
        return "(raison mal formée)".into();
    }
    out
}

fn champ(s: &str) -> String {
    s.replace('\t', " ").replace("\r\n", " ⏎ ").replace('\n', " ⏎ ")
}

fn dossier_rapports(o: &Options) -> Result<PathBuf, String> {
    if let Some(d) = &o.rapports {
        return Ok(d.clone());
    }
    let home = std::env::var("USERPROFILE").map_err(|_| "USERPROFILE absent : donner --rapports")?;
    Ok(Path::new(&home).join("dev").join("correcteur-modeles").join("rapports"))
}

fn nom_rapport(o: &Options) -> String {
    let n = o.nom.clone().unwrap_or_else(|| {
        let entree = if o.prive {
            "prive".to_string()
        } else {
            o.jeu.as_deref().and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
        };
        let moteur = match (&o.modele, &o.ollama) {
            (Some(m), _) => {
                let m = m.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                format!("{m}-{}", o.device.clone().unwrap_or_else(|| "auto".into()))
            }
            (_, Some(n)) => format!("ollama-{n}"),
            _ => "passe".into(),
        };
        format!("{entree}-{moteur}")
    });
    n.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect()
}

fn main() {
    if let Err(e) = lancer() {
        eprintln!("erreur : {e}");
        std::process::exit(1);
    }
}

fn lancer() -> Result<(), String> {
    let o = lire_options()?;
    let mut cas = if o.prive { lire_historique()? } else { lire_jeu(o.jeu.as_deref().unwrap())? };
    if let Some(n) = o.limite {
        if o.prive {
            let debut = cas.len().saturating_sub(n);
            cas.drain(..debut);
        } else {
            cas.truncate(n);
        }
    }
    let (vocab, nb_mots, nb_paires) = charger_vocab(&o)?;
    let dossier = dossier_rapports(&o)?;
    std::fs::create_dir_all(&dossier).map_err(|e| format!("{} : {e}", dossier.display()))?;
    let chemin_rapport = dossier.join(format!("{}.tsv", nom_rapport(&o)));

    // Moteur.
    let mut client = if let (Some(exe), Some(modele)) = (&o.serveur, &o.modele) {
        let mut cfg = ConfigServeur::new(exe, modele);
        cfg.ngl = o.ngl;
        cfg.device = o.device.clone();
        cfg.journal = o.journal.clone();
        let c = Client::lancer(&cfg).map_err(|e| e.to_string())?;
        eprintln!("llama-server lancé : PID {}, port {}", c.pid().unwrap_or(0), c.port());
        Some(c)
    } else if let Some(nom) = &o.ollama {
        Some(Client::distant(&o.url, nom).map_err(|e| e.to_string())?)
    } else {
        None
    };
    // Premier appel à part (compilation des shaders, cache froid), avec un délai large.
    let mut premier = None;
    if let Some(c) = client.as_mut() {
        c.delai = Duration::from_secs(60);
        let t = Instant::now();
        let r = c.corriger_phrase_brut("je pense que sa marche bien", &Vocab::vide());
        premier = Some((t.elapsed(), r.err().map(|e| e.to_string())));
        c.delai = o.delai;
    }

    let mut rapport = String::from("id\tcategorie\tsource\tpasse\tbrut\tfinal\treference\tverdict\tinvariant_brut\tinvariant_final\tlatence_ms\n");
    let (mut n_phr, mut n_appels, mut n_inchange, mut n_accepte, mut n_refuse, mut n_erreur, mut n_delai) = (0, 0, 0, 0, 0, 0, 0);
    let (mut n_brut, mut n_brut_viole, mut n_final_viole) = (0, 0, 0);
    let (mut n_juste, mut n_juste_intact, mut n_ref, mut n_diff_ref, mut n_change) = (0, 0, 0, 0, 0);
    let (mut ed_final, mut ed_ref, mut ed_bonnes) = (0usize, 0usize, 0usize);
    let mut raisons: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut latences = Vec::new();
    let mut latences_cas = Vec::new();
    let debut_total = Instant::now();
    for c in &cas {
        let t = Instant::now();
        let r = corriger_texte(&c.source, &vocab, client.as_ref());
        let duree_cas = t.elapsed();
        if client.is_some() {
            latences_cas.push(duree_cas.as_secs_f64() * 1000.0);
        }
        let mut verdicts = Vec::new();
        let mut viol = Vec::new();
        let mut viol_final = Vec::new();
        let mut bruts = Vec::new();
        for p in &r.phrases {
            n_phr += 1;
            if let Some(d) = p.duree_modele {
                latences.push(d.as_secs_f64() * 1000.0);
            }
            if let Err(e) = invariants_de_sens(&p.source, &p.finale, &vocab) {
                n_final_viole += 1;
                viol_final.push(e);
            }
            if let Some(b) = &p.brut {
                n_brut += 1;
                bruts.push(b.clone());
                if let Err(e) = invariants_de_sens(&p.source, b, &vocab) {
                    n_brut_viole += 1;
                    viol.push(e);
                }
            } else {
                bruts.push(String::new());
            }
            match &p.issue {
                Issue::SansModele => verdicts.push("passe".to_string()),
                Issue::Inchange => {
                    n_appels += 1;
                    n_inchange += 1;
                    verdicts.push("inchangé".into());
                }
                Issue::Accepte => {
                    n_appels += 1;
                    n_accepte += 1;
                    verdicts.push("accepté".into());
                }
                Issue::Refuse(raison) => {
                    n_appels += 1;
                    n_refuse += 1;
                    *raisons.entry(categorie_refus(raison)).or_insert(0usize) += 1;
                    verdicts.push(format!("refusé : {raison}"));
                }
                Issue::Erreur(e) => {
                    n_appels += 1;
                    n_erreur += 1;
                    if e.contains("délai") {
                        n_delai += 1;
                    }
                    verdicts.push(format!("erreur : {e}"));
                }
            }
        }
        let finale = r.texte.as_str();
        if finale != c.source {
            n_change += 1;
        }
        if let Some(reference) = &c.reference {
            n_ref += 1;
            if finale != reference {
                n_diff_ref += 1;
            }
            if reference == &c.source {
                n_juste += 1;
                if finale == c.source {
                    n_juste_intact += 1;
                }
            }
            let ef = editions(&c.source, finale);
            let er = editions(&c.source, reference);
            ed_final += ef.len();
            ed_ref += er.len();
            ed_bonnes += ef.iter().filter(|e| er.contains(e)).count();
            verdicts.push(if finale == reference { "=réf".into() } else { "≠réf".into() });
        }
        let passe_txt: String = r.phrases.iter().map(|p| p.passe.as_str()).collect::<Vec<_>>().join(" ");
        rapport.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            champ(&c.id),
            champ(&c.categorie),
            champ(&c.source),
            champ(&passe_txt),
            champ(&bruts.join(" | ")),
            champ(finale),
            champ(c.reference.as_deref().unwrap_or("")),
            champ(&verdicts.join(" ; ")),
            champ(&viol.join(" ; ")),
            champ(&viol_final.join(" ; ")),
            if client.is_some() { format!("{:.0}", duree_cas.as_secs_f64() * 1000.0) } else { String::new() },
        ));
    }
    let total = debut_total.elapsed();
    if let Some(c) = client.as_mut() {
        c.arreter();
    }
    std::fs::write(&chemin_rapport, rapport).map_err(|e| format!("{} : {e}", chemin_rapport.display()))?;

    // Métriques (comptes seulement : rien du texte).
    let moteur = match (&o.modele, &o.ollama) {
        (Some(m), _) => format!(
            "llama-server, {} (device {}, ngl {})",
            m.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            o.device.as_deref().unwrap_or("auto"),
            o.ngl
        ),
        (_, Some(n)) => format!("point d'accès {} ({n})", o.url),
        _ => "passe seule (sans modèle)".into(),
    };
    println!("moteur                         : {moteur}");
    println!("entrée                         : {} ({} cas, {n_phr} phrases)", if o.prive { "historique privé" } else { "jeu" }, cas.len());
    println!("vocabulaire                    : {nb_mots} termes, {nb_paires} remplacements");
    println!("dictionnaire                   : {}", if vocab.a_un_dictionnaire() { "liste de mots (--dictionnaire)" } else { "aucun (mode coupé : plusieurs mots jamais vers une forme)" });
    if let Some(c) = &client {
        if o.modele.is_some() {
            println!("chargement du modèle           : {:.1} s", c.chargement.as_secs_f64());
        }
    }
    if let Some((d, e)) = &premier {
        println!("premier appel (à froid)        : {:.0} ms{}", d.as_secs_f64() * 1000.0, e.as_ref().map(|e| format!(" (erreur : {e})")).unwrap_or_default());
    }
    println!("cas modifiés                   : {}", part(n_change, cas.len()));
    if n_ref > 0 {
        println!("phrases justes intactes        : {}", part(n_juste_intact, n_juste));
        println!("finales ≠ référence            : {}", part(n_diff_ref, n_ref));
        println!("précision des éditions         : {}", part(ed_bonnes, ed_final));
        println!("rappel des éditions            : {}", part(ed_bonnes, ed_ref));
    }
    println!("finales qui violent un invariant : {}", part(n_final_viole, n_phr));
    if client.is_some() {
        println!("appels au modèle               : {n_appels}");
        println!("  recopie à l'identique        : {}", part(n_inchange, n_appels));
        println!("  acceptés par le gardien      : {}", part(n_accepte, n_appels));
        println!("  refusés par le gardien       : {}", part(n_refuse, n_appels));
        println!("  refus parmi les propositions : {}", part(n_refuse, n_accepte + n_refuse));
        println!("  erreurs (dont délai)         : {n_erreur} ({n_delai})");
        if !raisons.is_empty() {
            println!("raisons de refus (par catégorie) :");
            let mut v: Vec<_> = raisons.iter().collect();
            v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            for (r, n) in v {
                println!("  {n:4}  {r}");
            }
        }
        println!("sorties brutes qui violent un invariant : {}", part(n_brut_viole, n_brut));
        let (med, p95, max) = (quantile(&mut latences, 0.5), quantile(&mut latences, 0.95), quantile(&mut latences, 1.0));
        println!("latence par phrase (ms)        : médiane {med:.0}, p95 {p95:.0}, max {max:.0}");
        let (medc, p95c) = (quantile(&mut latences_cas, 0.5), quantile(&mut latences_cas, 0.95));
        println!("latence par cas (ms)           : médiane {medc:.0}, p95 {p95c:.0}");
    }
    println!("durée totale                   : {:.1} s", total.as_secs_f64());
    println!("rapport                        : {}", chemin_rapport.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editions_mot_a_mot() {
        assert!(editions("Je viens.", "Je viens.").is_empty());
        assert_eq!(editions("les fichier sont la", "Les fichiers sont là."), vec![
            (0, 2, "Les fichiers".to_string()),
            (3, 4, "là .".to_string()),
        ]);
        assert_eq!(editions("euh je viens", "je viens"), vec![(0, 1, String::new())]);
    }

    #[test]
    fn categories_de_refus_sans_texte() {
        assert_eq!(categorie_refus("« vérifier » → « vérifie » : finale qui s'entend"), "«…» → «…» : finale qui s'entend");
        assert_eq!(categorie_refus("nombres changé(s) : [12 3] → [13]"), "nombres changé(s) : […] → […]");
        assert_eq!(categorie_refus("7 éditions pour 12 mots (au plus 3)"), "N éditions pour N mots (au plus N)");
        assert_eq!(categorie_refus("mot retiré : « abc"), "(raison mal formée)");
    }

    #[test]
    fn quantiles() {
        let mut v = vec![5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(quantile(&mut v, 0.5), 3.0);
        assert_eq!(quantile(&mut v, 1.0), 5.0);
    }
}
