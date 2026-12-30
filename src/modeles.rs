//! Modèles hors de Windows, où aucun installateur ne les télécharge : `sooavoice modeles`.
//!
//! Même liste que `scripts/fetch-models.ps1` (un essai les compare) : adresses, tailles et SHA-256. Un fichier
//! n'a son nom définitif qu'une fois son SHA-256 vérifié ; coupé, il reste en `.part` et reprend où il en était.

use crate::correct::{self, MODELE_GRAND, MODELE_PETIT, Systeme};
use anyhow::{Context, Result, anyhow, bail};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, IsTerminal, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const WHISPER: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";
const VAD: &str = "https://huggingface.co/ggml-org/whisper-vad/resolve/main";
const SEGMENTATION: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/main";
/// Révision figée : le fichier CAM++ a changé sur `main` (décembre 2026).
const LOCUTEURS: &str = "https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/0743f301363dec56491a490f6d6cbc9d67f9a3bf";
const VOIX: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models";
const QWEN_2B: &str = "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/main";
const QWEN_4B: &str = "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main";

/// Tentatives de suite sans rien recevoir de plus.
const ESSAIS: u32 = 4;
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 3000 });
/// Place laissée libre sur le disque.
const MARGE: u64 = 300 << 20;
/// Dans le dossier d'une archive dépliée : le SHA-256 de l'archive. Le même nom que sous Windows.
const MARQUE: &str = ".archive-sha256";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Forme {
    Fichier,
    /// `.tar.bz2`, déplié dans un dossier du même nom.
    Archive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Modele {
    /// Fichier ou dossier dans le dossier des modèles.
    nom: &'static str,
    base: &'static str,
    /// Nom chez l'éditeur, s'il est différent.
    source: Option<&'static str>,
    taille: u64,
    sha256: &'static str,
    forme: Forme,
}

const fn fichier(nom: &'static str, base: &'static str, taille: u64, sha256: &'static str) -> Modele {
    Modele { nom, base, source: None, taille, sha256, forme: Forme::Fichier }
}

/// Nécessaires à la dictée et aux réunions.
const NECESSAIRES: [Modele; 5] = [
    // Carte graphique.
    fichier("ggml-large-v3-turbo.bin", WHISPER, 1624555275, "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69"),
    // Processeur.
    fichier("ggml-small-q5_1.bin", WHISPER, 190085487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"),
    fichier("ggml-silero-v6.2.0.bin", VAD, 885098, "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987"),
    // Réunions : segmentation, puis empreinte de locuteur.
    Modele {
        source: Some("model.onnx"),
        ..fichier("pyannote-segmentation-3-0.onnx", SEGMENTATION, 5992913, "220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079")
    },
    fichier("3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx", LOCUTEURS, 28281164, "aa3cfc16963a10586a9393f5035d6d6b57e98d358b347f80c2a30bf4f00ceba2"),
];

/// Comparés lors des mesures.
const CANDIDATS: [Modele; 6] = [
    fichier("ggml-large-v3-turbo-q5_0.bin", WHISPER, 574041195, "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"),
    fichier("ggml-large-v3-turbo-q8_0.bin", WHISPER, 874188075, "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1"),
    fichier("ggml-base.bin", WHISPER, 147951465, "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"),
    fichier("ggml-base-q5_1.bin", WHISPER, 59707625, "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898"),
    fichier("wespeaker_en_voxceleb_resnet34_LM.onnx", LOCUTEURS, 26530550, "e9848563da86f263117134dfd7ad63c92355b37de492b55e325400c9d9c39012"),
    fichier("3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx", LOCUTEURS, 39593761, "1a331345f04805badbb495c775a6ddffcdd1a732567d5ec8b3d5749e3c7a5e4b"),
];

const PETIT: Modele = fichier(MODELE_PETIT, QWEN_2B, 1280835840, "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223");
const GRAND: Modele = fichier(MODELE_GRAND, QWEN_4B, 2740937888, "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4");

/// Pas proposé : la voix dépend du mode pilote, absent hors de Windows. Gardé ici pour que la liste reste la
/// même que celle de Windows.
#[cfg(test)]
const VOIX_DU_PILOTE: Modele = Modele {
    forme: Forme::Archive,
    ..fichier("sherpa-onnx-supertonic-3-tts-int8-2026-05-11", VOIX, 128774318, "82fa96f91c4ef8abaae3a14a3f4153facf88bed821d1f7331cec2700f432c427")
};

impl Modele {
    fn adresse(&self) -> String {
        let suffixe = if self.forme == Forme::Archive { ".tar.bz2" } else { "" };
        format!("{}/{}{suffixe}", self.base, self.source.unwrap_or(self.nom))
    }
}

/// Avec l'unité qui se lit le mieux.
fn humaine(o: u64) -> String {
    match o {
        1_000_000_000.. => format!("{:.1} Go", o as f64 / 1e9).replace('.', ","),
        1_000_000.. => format!("{:.0} Mo", o as f64 / 1e6),
        _ => format!("{} Ko", o.div_ceil(1000)),
    }
}

// ------------------------------------------------------------------ commande

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Correcteur {
    /// Selon les réglages, puis la carte graphique, comme l'application
    Auto,
    /// Qwen3.5-2B, 1,3 Go : processeur, circuit graphique intégré ou Mac
    #[value(name = "2b")]
    Petit,
    /// Qwen3.5-4B, 2,7 Go : carte NVIDIA, et meilleurs résumés de réunion
    #[value(name = "4b")]
    Grand,
    /// Pas de modèle : seule la correction simple s'applique
    Aucun,
}

/// Options de la sous-commande.
#[derive(Debug, Default, clap::Args)]
pub struct Arguments {
    /// Modèle du correcteur (« Amboary », correction automatique, résumés). Sans cette option, la commande le
    /// demande
    #[arg(long, value_enum, ignore_case = true)]
    correcteur: Option<Correcteur>,
    /// Seulement le correcteur, sans les modèles de la dictée et des réunions
    #[arg(long, requires = "correcteur")]
    correcteur_seul: bool,
    /// Aussi les variantes comparées lors des mesures
    #[arg(long, conflicts_with = "correcteur_seul")]
    candidats: bool,
    /// Contrôle les modèles déjà là, sans rien télécharger
    #[arg(long)]
    verifier: bool,
}

/// Rend le code de sortie : 0 si tout ce qui est demandé est là et vérifié, 1 sinon.
pub fn commande(a: Arguments) -> Result<i32> {
    let dossier = crate::config::models_dir().context("dossier des modèles")?;
    println!("Modèles dans : {}", dossier.display());
    let mut voulus: Vec<Modele> = Vec::new();
    if !a.correcteur_seul {
        voulus.extend(NECESSAIRES);
    }
    if a.candidats {
        voulus.extend(CANDIDATS);
    }
    let choix = match a.correcteur {
        Some(c) => c,
        None if a.verifier => Correcteur::Aucun,
        None => demander(&dossier)?,
    };
    voulus.extend(match choix {
        Correcteur::Auto => conseille(),
        Correcteur::Petit => Some(PETIT),
        Correcteur::Grand => Some(GRAND),
        Correcteur::Aucun => None,
    });
    if choix == Correcteur::Auto && voulus.iter().all(|m| *m != PETIT && *m != GRAND) {
        println!("Correcteur : d'après vos réglages, il n'y a rien à télécharger.");
    }
    if a.verifier {
        // Le correcteur est facultatif : absent, il ne compte pas, abîmé si.
        voulus.extend([PETIT, GRAND].into_iter().filter(|m| a.correcteur.is_none() && dossier.join(m.nom).exists()));
        return Ok(verifier(&voulus, &dossier));
    }
    if voulus.is_empty() {
        println!("Rien n'a été demandé.");
        return Ok(0);
    }
    let rates = obtenir_tout(&agent(true), &voulus, &dossier);
    if !a.correcteur_seul && !crate::malgache::model_dir(&dossier).is_dir() {
        println!("\nLa dictée en malgache demande un autre modèle ({}), que cette commande ne propose pas encore.", crate::malgache::MODEL_DIR);
    }
    if rates > 0 {
        eprintln!("\n{rates} modèle(s) manquent encore. Relancez la même commande : ce qui est déjà reçu est gardé.");
        return Ok(1);
    }
    println!("\nTout est là et vérifié. Si Sooavoice est ouvert, quittez-le puis relancez-le.");
    Ok(0)
}

/// Le modèle que l'application prendrait sur ce poste. None : les réglages n'en veulent pas, ou en désignent un
/// autre.
fn conseille() -> Option<Modele> {
    let texte = crate::config::config_path().ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    pour_ces_reglages(&texte, &correct::materiel_detecte())
}

/// `config` : le texte de `config.toml`, lu sans le corriger ni le renommer.
fn pour_ces_reglages(config: &str, m: &correct::Materiel) -> Option<Modele> {
    let table = config.trim_start_matches('\u{feff}').parse::<toml::Table>().unwrap_or_default();
    let s = table.get("correcteur").cloned().and_then(|v| v.try_into().ok()).unwrap_or_default();
    let plan = correct::planifier(Systeme::ICI, &s, m, Path::new(""), Path::new(""));
    if plan.palier == correct::Palier::SansModele {
        return None;
    }
    let nom = plan.modele.file_name()?.to_str()?;
    [PETIT, GRAND].into_iter().find(|m| m.nom == nom)
}

/// Demande quel modèle du correcteur télécharger. Hors d'un terminal, dit seulement comment l'obtenir.
fn demander(dossier: &Path) -> Result<Correcteur> {
    let la = |m: &Modele| std::fs::metadata(dossier.join(m.nom)).is_ok_and(|f| f.len() == m.taille);
    let (petit, grand) = (la(&PETIT), la(&GRAND));
    if petit && grand {
        println!("Correcteur : ses deux modèles sont déjà là (contrôle : sooavoice modeles --verifier).");
        return Ok(Correcteur::Aucun);
    }
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        if !petit && !grand {
            println!("Correcteur non téléchargé : ajoutez « --correcteur auto », « 2b » ({}) ou « 4b » ({}).", humaine(PETIT.taille), humaine(GRAND.taille));
        }
        return Ok(Correcteur::Aucun);
    }
    let conseil = conseille();
    let note = |m: &Modele, la: bool| if la { " (déjà là)" } else if conseil.as_ref() == Some(m) { " (conseillé ici)" } else { "" };
    println!("\nModèle du correcteur (« Amboary », correction automatique, résumés de réunion) :");
    println!("  1  {}, {} : processeur, circuit graphique intégré ou Mac{}", PETIT.nom, humaine(PETIT.taille), note(&PETIT, petit));
    println!("  2  {}, {} : carte NVIDIA, et meilleurs résumés{}", GRAND.nom, humaine(GRAND.taille), note(&GRAND, grand));
    println!("  0  aucun");
    let defaut = match &conseil {
        Some(m) if *m == PETIT && !petit => "1",
        Some(m) if *m == GRAND && !grand => "2",
        _ => "0",
    };
    loop {
        print!("Votre choix [{defaut}] : ");
        std::io::stdout().flush()?;
        let mut l = String::new();
        if std::io::stdin().read_line(&mut l)? == 0 {
            bail!("rien n'a été choisi");
        }
        match if l.trim().is_empty() { defaut } else { l.trim() } {
            "0" => return Ok(Correcteur::Aucun),
            "1" => return Ok(Correcteur::Petit),
            "2" => return Ok(Correcteur::Grand),
            _ => println!("Répondez 0, 1 ou 2."),
        }
    }
}

fn verifier(voulus: &[Modele], dossier: &Path) -> i32 {
    let mut code = 0;
    for m in voulus {
        match etat(m, dossier) {
            Etat::Bon => println!("OK       {}", m.nom),
            Etat::Absent => {
                println!("ABSENT   {} ({})", m.nom, humaine(m.taille));
                code = 1;
            }
            Etat::Abime(e) => {
                println!("ABÎMÉ    {} : {e}", m.nom);
                code = 1;
            }
        }
    }
    code
}

/// Rend le nombre d'échecs. Un échec n'empêche pas les suivants.
fn obtenir_tout(agent: &ureq::Agent, voulus: &[Modele], dossier: &Path) -> usize {
    let mut rates = 0;
    for m in voulus {
        match etat(m, dossier) {
            Etat::Bon => {
                println!("OK (déjà là)  {}", m.nom);
                continue;
            }
            Etat::Abime(e) => println!("À remplacer   {} : {e}", m.nom),
            Etat::Absent => {}
        }
        println!("Téléchargement {} ({})", m.nom, humaine(m.taille));
        let suivi = Suivi::nouveau(m.taille);
        let r = obtenir(agent, m, dossier, &suivi);
        suivi.finir();
        match r {
            Ok(()) => println!("OK (vérifié)  {}", m.nom),
            Err(e) => {
                eprintln!("ÉCHEC         {} : {e:#}", m.nom);
                rates += 1;
            }
        }
    }
    rates
}

/// Avancement : une ligne réécrite dans un terminal, une ligne tous les 10 % ailleurs.
struct Suivi {
    total: u64,
    terminal: bool,
    dernier: std::cell::Cell<(Option<Instant>, u64)>,
}

impl Suivi {
    fn nouveau(total: u64) -> Self {
        Self { total, terminal: std::io::stderr().is_terminal(), dernier: Default::default() }
    }
    fn dire(&self, recu: u64) {
        let pourcent = recu * 100 / self.total.max(1);
        let (quand, dit) = self.dernier.get();
        if self.terminal {
            if quand.is_none_or(|t| t.elapsed() >= Duration::from_millis(500)) {
                eprint!("\r  {pourcent:3} %  {} sur {}   ", humaine(recu), humaine(self.total));
                self.dernier.set((Some(Instant::now()), pourcent));
            }
        } else if pourcent / 10 > dit / 10 {
            eprintln!("  {pourcent} %");
            self.dernier.set((None, pourcent));
        }
    }
    fn finir(&self) {
        if self.terminal && self.dernier.get().0.is_some() {
            eprint!("\r{:50}\r", "");
        }
    }
}

// ------------------------------------------------------------------ fichiers

#[derive(Debug, PartialEq)]
enum Etat {
    Bon,
    Absent,
    Abime(String),
}

fn hexa(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Taille, puis SHA-256. Une archive dépliée se reconnaît à sa marque.
fn etat(m: &Modele, dossier: &Path) -> Etat {
    let p = dossier.join(m.nom);
    if m.forme == Forme::Archive {
        return match std::fs::read_to_string(p.join(MARQUE)) {
            Ok(t) if t.trim() == m.sha256 => Etat::Bon,
            _ if p.exists() => Etat::Abime("incomplet ou d'une autre version".into()),
            _ => Etat::Absent,
        };
    }
    match std::fs::metadata(&p) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Etat::Absent,
        Err(e) => return Etat::Abime(e.to_string()),
        Ok(f) if !f.is_file() => return Etat::Abime("ce n'est pas un fichier".into()),
        Ok(f) if f.len() != m.taille => return Etat::Abime(format!("{} octets au lieu de {}", f.len(), m.taille)),
        Ok(_) => {}
    }
    match crate::sys::fichiers::sha256(&p) {
        Ok(h) if hexa(&h) == m.sha256 => Etat::Bon,
        Ok(_) => Etat::Abime("SHA-256 différent".into()),
        Err(e) => Etat::Abime(format!("{e:#}")),
    }
}

fn avec_suffixe(p: &Path, suffixe: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffixe);
    s.into()
}

/// Place libre du disque de ce dossier, en octets.
fn place_libre(dossier: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dossier.as_os_str().as_bytes()).ok()?;
    // SAFETY : chaîne terminée par un zéro, structure locale remplie par l'appel, lue s'il réussit.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c.as_ptr(), &mut s) == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
    }
}

/// Télécharge, vérifie et met en place un modèle.
fn obtenir(agent: &ureq::Agent, m: &Modele, dossier: &Path, suivi: &Suivi) -> Result<()> {
    let but = dossier.join(m.nom);
    match m.forme {
        Forme::Fichier => telecharger(agent, m, &but, suivi),
        Forme::Archive => {
            let archive = avec_suffixe(&but, ".tar.bz2");
            telecharger(agent, m, &archive, suivi)?;
            let r = deplier(&archive, m, dossier);
            let _ = std::fs::remove_file(&archive);
            r
        }
    }
}

// ------------------------------------------------------------------ téléchargement

/// Rien d'identifiant. Chaque fichier est contrôlé par son SHA-256 : ses redirections peuvent aller où
/// l'hébergeur le veut, mais en HTTPS seulement (`https`, faux pour le serveur des essais).
fn agent(https: bool) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .https_only(https)
        .try_proxy_from_env(https)
        .user_agent("sooavoice")
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(30))
        .redirects(8)
        .build()
}

/// Pourquoi une requête n'est pas allée au bout.
enum Arret {
    /// Une autre peut continuer.
    Coupe(anyhow::Error),
    Definitif(anyhow::Error),
}

/// Sans l'adresse complète : après une redirection, elle est très longue et porte des jetons.
fn bref(t: &ureq::Transport) -> String {
    let hote = t.url().and_then(|u| u.host_str()).map(|h| format!("{h} : ")).unwrap_or_default();
    let cause = std::error::Error::source(t).map(|s| s.to_string()).or_else(|| t.message().map(str::to_string));
    format!("{hote}{}", cause.unwrap_or_else(|| t.kind().to_string()))
}

/// Vers `but`, par `<but>.part`. Le nom définitif n'apparaît qu'après la vérification.
fn telecharger(agent: &ureq::Agent, m: &Modele, but: &Path, suivi: &Suivi) -> Result<()> {
    let partie = avec_suffixe(but, ".part");
    let r = par_morceaux(agent, m, but, &partie, suivi);
    // Rien reçu : rien à reprendre.
    if r.is_err() && std::fs::metadata(&partie).is_ok_and(|p| p.len() == 0) {
        let _ = std::fs::remove_file(&partie);
    }
    r
}

fn par_morceaux(agent: &ureq::Agent, m: &Modele, but: &Path, partie: &Path, suivi: &Suivi) -> Result<()> {
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(partie).with_context(|| format!("écriture de {}", partie.display()))?;
    match f.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => bail!("un autre téléchargement de ce fichier est en cours"),
        Err(TryLockError::Error(e)) => return Err(e).context("verrou du fichier"),
    }
    let deja = f.metadata()?.len().min(m.taille);
    let manque = m.taille - deja;
    if let Some(libre) = but.parent().and_then(place_libre).filter(|l| manque > 0 && *l < manque + MARGE) {
        bail!("pas assez de place sur le disque : {} libres, il en faut {}", humaine(libre), humaine(manque + MARGE));
    }
    // Ce qui restait d'une fois précédente peut être faux : un seul nouveau départ, de zéro.
    let mut repris = deja > 0;
    loop {
        recevoir_tout(agent, m, &mut f, suivi)?;
        f.sync_all().context("écriture")?;
        if hexa(&crate::sys::fichiers::sha256(partie)?) == m.sha256 {
            break;
        }
        f.set_len(0)?;
        if !repris {
            bail!("le fichier reçu n'est pas celui attendu (SHA-256 différent) : il a été supprimé");
        }
        repris = false;
    }
    std::fs::rename(partie, but).with_context(|| format!("mise en place de {}", but.display()))
}

/// Jusqu'au dernier octet, en reprenant après chaque coupure.
fn recevoir_tout(agent: &ureq::Agent, m: &Modele, f: &mut File, suivi: &Suivi) -> Result<()> {
    let mut essais = 0;
    loop {
        let avant = f.metadata()?.len();
        match recevoir(agent, m, f, suivi) {
            Ok(()) => return Ok(()),
            Err(Arret::Definitif(e)) => return Err(e),
            Err(Arret::Coupe(e)) => {
                essais = if f.metadata()?.len() > avant { 1 } else { essais + 1 };
                if essais >= ESSAIS {
                    return Err(e);
                }
                std::thread::sleep(PAUSE);
            }
        }
    }
}

/// Une requête, qui demande seulement ce qui manque.
fn recevoir(agent: &ureq::Agent, m: &Modele, f: &mut File, suivi: &Suivi) -> std::result::Result<(), Arret> {
    use ureq::ErrorKind as K;
    let disque = |e: std::io::Error| Arret::Definitif(anyhow!(e).context("écriture sur le disque"));
    let mut recu = f.metadata().map_err(disque)?.len();
    if recu == m.taille {
        return Ok(());
    }
    if recu > m.taille {
        f.set_len(0).map_err(disque)?;
        recu = 0;
    }
    // Sans compression : la reprise et les tailles se comptent en octets du fichier.
    let mut demande = agent.get(&m.adresse()).set("Accept-Encoding", "identity");
    if recu > 0 {
        demande = demande.set("Range", &format!("bytes={recu}-"));
    }
    let reponse = match demande.call() {
        Ok(r) => r,
        Err(ureq::Error::Status(416, _)) if recu > 0 => {
            f.set_len(0).map_err(disque)?;
            return Err(Arret::Coupe(anyhow!("le serveur refuse de reprendre")));
        }
        Err(ureq::Error::Status(code, _)) => {
            let e = anyhow!("le serveur a répondu {code}");
            return Err(if matches!(code, 408 | 429 | 500..) { Arret::Coupe(e) } else { Arret::Definitif(e) });
        }
        Err(ureq::Error::Transport(t)) => {
            let e = match t.kind() {
                K::Dns | K::ConnectionFailed | K::Io => anyhow!("connexion impossible ou coupée ({})", bref(&t)),
                _ => return Err(Arret::Definitif(anyhow!("téléchargement refusé ({})", bref(&t)))),
            };
            return Err(Arret::Coupe(e));
        }
    };
    match reponse.status() {
        // « bytes <début>-<fin>/<taille> » : bien la suite, et bien du même fichier.
        206 if recu > 0 => {
            let suite = reponse.header("Content-Range").and_then(|t| t.strip_prefix("bytes ")?.split_once('/'));
            if !suite.is_some_and(|(plage, total)| plage.starts_with(&format!("{recu}-")) && total == m.taille.to_string()) {
                f.set_len(0).map_err(disque)?;
                return Err(Arret::Coupe(anyhow!("le serveur a envoyé un autre morceau")));
            }
        }
        // Tout le fichier. Une autre taille : une page d'accueil de réseau, par exemple.
        200 => {
            if reponse.header("Content-Length").is_some_and(|t| t.trim() != m.taille.to_string()) {
                return Err(Arret::Definitif(anyhow!("le serveur propose un fichier d'une autre taille")));
            }
            f.set_len(0).map_err(disque)?;
            recu = 0;
        }
        code => return Err(Arret::Definitif(anyhow!("réponse inattendue du serveur ({code})"))),
    }
    f.seek(SeekFrom::Start(recu)).map_err(disque)?;
    let mut corps = reponse.into_reader();
    let mut tampon = vec![0u8; 256 * 1024];
    while recu < m.taille {
        let n = match corps.read(&mut tampon) {
            Ok(0) => return Err(Arret::Coupe(anyhow!("téléchargement coupé"))),
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(Arret::Coupe(anyhow!(e).context("téléchargement coupé"))),
        };
        // Au-delà de la taille attendue, rien n'est écrit : le SHA-256 dira que le fichier est faux.
        let garde = n.min((m.taille - recu) as usize);
        f.write_all(&tampon[..garde]).map_err(disque)?;
        recu += garde as u64;
        suivi.dire(recu);
    }
    Ok(())
}

// ------------------------------------------------------------------ archives

/// Déplie une archive déjà vérifiée dans `dossier/<nom>`. Toutes ses entrées sont contrôlées avant la première
/// écriture : seulement des fichiers et des dossiers, sous `<nom>/`.
fn deplier(archive: &Path, m: &Modele, dossier: &Path) -> Result<()> {
    let ouvrir = || -> Result<_> { Ok(tar::Archive::new(bzip2::read::MultiBzDecoder::new(File::open(archive)?))) };
    for e in ouvrir()?.entries().context("archive illisible")? {
        let e = e.context("archive illisible")?;
        chemin_sous(&e, m.nom)?;
    }
    let (but, provisoire) = (dossier.join(m.nom), dossier.join(format!("{}.partiel", m.nom)));
    vider(&provisoire)?;
    std::fs::create_dir(&provisoire)?;
    let ecrire = || -> Result<()> {
        for e in ouvrir()?.entries()? {
            let mut e = e?;
            let p = provisoire.join(chemin_sous(&e, m.nom)?);
            if e.header().entry_type().is_dir() {
                std::fs::create_dir_all(&p)?;
                continue;
            }
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d)?;
            }
            // Un fichier donné deux fois est refusé.
            let mut f = File::create_new(&p).with_context(|| format!("écriture de {}", p.display()))?;
            std::io::copy(&mut e, &mut f)?;
        }
        std::fs::write(provisoire.join(MARQUE), m.sha256)?;
        vider(&but)?;
        std::fs::rename(&provisoire, &but)?;
        Ok(())
    };
    let r = ecrire().context("archive non dépliée");
    if r.is_err() {
        let _ = vider(&provisoire);
    }
    r
}

fn vider(d: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(d) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Chemin d'une entrée à l'intérieur de `nom/`. Lien, fichier spécial, « .. », chemin absolu ou autre dossier :
/// refusé.
fn chemin_sous<R: Read>(e: &tar::Entry<'_, R>, nom: &str) -> Result<PathBuf> {
    let p = e.path().context("nom illisible dans l'archive")?;
    let refus = |quoi: &str| anyhow!("archive refusée : {quoi} ({})", p.display());
    let genre = e.header().entry_type();
    if !(genre.is_file() || genre.is_dir()) {
        return Err(refus("elle contient un lien ou un fichier spécial"));
    }
    if !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(refus("chemin qui sort du dossier"));
    }
    let suite = p.strip_prefix(nom).map_err(|_| refus("entrée hors du dossier prévu"))?;
    if suite.as_os_str().is_empty() && !genre.is_dir() || suite == Path::new(MARQUE) {
        return Err(refus("entrée réservée"));
    }
    Ok(suite.to_path_buf())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Petit serveur HTTP local : `repondre(rang, en-têtes de la demande)` rend la réponse entière, en octets.
    /// Rend son adresse et les demandes reçues.
    pub(crate) fn serveur(repondre: impl Fn(usize, &str) -> Vec<u8> + Send + 'static) -> (String, Arc<Mutex<Vec<String>>>) {
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap();
        let adresse = format!("http://{}", ecoute.local_addr().unwrap());
        let demandes = Arc::new(Mutex::new(Vec::new()));
        let d = demandes.clone();
        std::thread::spawn(move || {
            for (rang, c) in ecoute.incoming().enumerate() {
                let Ok(mut c) = c else { return };
                let mut tete = String::new();
                let mut l = BufReader::new(c.try_clone().unwrap());
                while l.read_line(&mut tete).is_ok_and(|n| n > 2) {}
                d.lock().unwrap().push(tete.clone());
                let _ = c.write_all(&repondre(rang, &tete));
            }
        });
        (adresse, demandes)
    }

    pub(crate) fn reponse(code: u32, entetes: &str, longueur: usize, corps: &[u8]) -> Vec<u8> {
        [format!("HTTP/1.1 {code} X\r\n{entetes}Content-Length: {longueur}\r\nConnection: close\r\n\r\n").as_bytes(), corps].concat()
    }

    /// Un serveur ordinaire, qui sait reprendre.
    fn servir(corps: &[u8], tete: &str) -> Vec<u8> {
        match debut(tete) {
            Some(d) => reponse(206, &format!("Content-Range: bytes {d}-{}/{}\r\n", corps.len() - 1, corps.len()), corps.len() - d, &corps[d..]),
            None => reponse(200, "", corps.len(), corps),
        }
    }
    fn debut(tete: &str) -> Option<usize> {
        tete.lines().find_map(|l| l.strip_prefix("Range: bytes=")?.trim_end_matches('-').parse().ok())
    }

    struct Banc(PathBuf);
    impl Banc {
        fn nouveau(nom: &str) -> Self {
            let d = std::env::temp_dir().join(format!("sooavoice-essai-modeles-{nom}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn contenu(&self) -> Vec<String> {
            let mut l: Vec<String> = std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            l.sort();
            l
        }
        fn obtenir(&self, m: &Modele) -> Result<()> {
            super::obtenir(&agent(false), m, &self.0, &Suivi::nouveau(m.taille))
        }
    }
    impl Drop for Banc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fuite(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }
    fn modele(adresse: &str, corps: &[u8]) -> Modele {
        fichier("m.bin", fuite(adresse.into()), corps.len() as u64, fuite(hexa(&Sha256::digest(corps))))
    }
    fn corps() -> Vec<u8> {
        (0..700_000u32).map(|i| (i * 7 / 3) as u8).collect()
    }

    // -------------------------------------------------------------- liste

    /// Les modèles d'un morceau de `fetch-models.ps1`, sous la même forme que ceux d'ici.
    fn du_script(morceau: &str, variables: &[(String, String)]) -> Vec<(String, String, u64, String)> {
        let champ = |l: &str, c: &str| {
            let i = l.find(&format!("{c} = "))? + c.len() + 3;
            let v = &l[i..];
            Some(match v.strip_prefix('\'') {
                Some(v) => v[..v.find('\'')?].to_string(),
                None => v[..v.find([';', ' ', '}'])?].to_string(),
            })
        };
        let mut r = Vec::new();
        for l in morceau.lines().filter(|l| l.contains("@{ Name = ") && !l.trim_start().starts_with('#')) {
            let lu = |c| champ(l, c).unwrap_or_else(|| panic!("{c} : {l}"));
            let base = lu("Base");
            let base = &variables.iter().find(|(n, _)| *n == base).unwrap_or_else(|| panic!("{base}")).1;
            let nom = lu("Name");
            let source = champ(l, "Src").unwrap_or_else(|| nom.clone());
            r.push((nom, format!("{base}/{source}"), lu("Size").parse().unwrap(), lu("Sha")));
        }
        r
    }

    #[test]
    fn meme_liste_que_fetch_models() {
        let script = include_str!("../scripts/fetch-models.ps1");
        let variables: Vec<(String, String)> = script
            .lines()
            .filter_map(|l| {
                let (n, v) = l.split_once('=')?;
                let v = v.trim().strip_prefix('\'')?;
                Some((n.trim().to_string(), v[..v.find('\'')?].to_string()))
            })
            .filter(|(n, v)| n.starts_with('$') && v.starts_with("https://"))
            .collect();
        let couper = |s: &'static str, a: &str| s.split_once(a).unwrap_or_else(|| panic!("{a}"));
        let (necessaires, reste) = couper(script, "$archives = @(");
        let (archives, reste) = couper(reste, "if ($Candidates) {");
        let (candidats, correcteurs) = couper(reste, "if ($CorrecteurSeul) {");
        let ici = |l: &[Modele]| -> Vec<_> {
            l.iter().map(|m| (m.nom.to_string(), m.adresse().trim_end_matches(".tar.bz2").to_string(), m.taille, m.sha256.to_string())).collect()
        };
        assert_eq!(ici(&NECESSAIRES), du_script(necessaires, &variables));
        assert_eq!(ici(&CANDIDATS), du_script(candidats, &variables));
        assert_eq!(ici(&[PETIT, GRAND]), du_script(correcteurs, &variables));
        assert_eq!(ici(&[VOIX_DU_PILOTE]), du_script(archives, &variables));
        assert!(script.contains("\"$($m.Base)/$($m.Name).tar.bz2\"") && VOIX_DU_PILOTE.adresse().ends_with("-2026-05-11.tar.bz2"));
        // Aucune ligne du script n'est restée de côté.
        assert_eq!(script.matches("@{ Name = ").count(), NECESSAIRES.len() + CANDIDATS.len() + 3);
        for m in NECESSAIRES.iter().chain(&CANDIDATS).chain([&PETIT, &GRAND, &VOIX_DU_PILOTE]) {
            assert!(m.sha256.len() == 64 && m.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{}", m.nom);
        }
    }

    /// Avec les nécessaires, les réglages d'origine trouvent tous leurs modèles ; et le correcteur contrôle les
    /// siens avec les mêmes valeurs.
    #[test]
    fn liste_suffisante_pour_l_application() {
        let c = crate::config::Config::default();
        for m in [&c.engine.gpu_model, &c.engine.cpu_model, &c.engine.vad_model, &c.meeting.segmentation_model, &c.meeting.embedding_model] {
            assert!(NECESSAIRES.iter().any(|n| m.to_str() == Some(n.nom)), "{m:?}");
        }
        for m in [PETIT, GRAND] {
            let e = correct::empreinte_connue(m.nom).unwrap();
            assert_eq!((e.taille, e.sha256.as_str()), (m.taille, m.sha256));
        }
        assert!(NECESSAIRES.iter().chain(&CANDIDATS).all(|m| m.forme == Forme::Fichier && !m.nom.contains("supertonic")));
    }

    #[test]
    fn correcteur_selon_les_reglages() {
        let sans = correct::Materiel::default();
        let nvidia = correct::Materiel { carte: Some(correct::Carte { nom: "NVIDIA GeForce RTX 4070".into(), integree: false }) };
        let nom = |t: &str, m| pour_ces_reglages(t, m).map(|m| m.nom);
        assert_eq!(nom("", &sans), Some(MODELE_PETIT));
        assert_eq!(nom("[correcteur]\nmateriel = 'cpu'", &nvidia), Some(MODELE_PETIT));
        assert_eq!(nom("[correcteur]\nmateriel = 'sans-modele'", &nvidia), None);
        assert_eq!(nom(&format!("[correcteur]\nmodele = '{MODELE_GRAND}'"), &sans), Some(MODELE_GRAND));
        assert_eq!(nom("[correcteur]\nmodele = 'perso.gguf'", &sans), None);
        assert_eq!(nom("illisible = = 3", &sans), Some(MODELE_PETIT));
        if !cfg!(target_os = "macos") {
            assert_eq!(nom("\u{feff}[ui]\nfloat_visible = true", &nvidia), Some(MODELE_GRAND));
        }
    }

    #[test]
    fn options() {
        #[derive(clap::Parser)]
        struct C {
            #[command(flatten)]
            a: Arguments,
        }
        let lire = |t: &str| <C as clap::Parser>::try_parse_from(std::iter::once("x").chain(t.split_whitespace())).map(|c| c.a);
        assert_eq!(lire("").unwrap().correcteur, None);
        assert_eq!(lire("--correcteur 2B").unwrap().correcteur, Some(Correcteur::Petit));
        let a = lire("--correcteur 4b --correcteur-seul").unwrap();
        assert!(a.correcteur == Some(Correcteur::Grand) && a.correcteur_seul);
        for non in ["--correcteur 7b", "--correcteur-seul", "--correcteur 2b --correcteur-seul --candidats"] {
            assert!(lire(non).is_err(), "{non}");
        }
    }

    #[test]
    fn tailles_lisibles() {
        assert_eq!([1_280_835_840, 190_085_487, 885_098].map(humaine), ["1,3 Go", "190 Mo", "886 Ko"]);
    }

    // -------------------------------------------------------------- téléchargement

    #[test]
    fn telechargement_verifie_puis_nomme() {
        let (b, c) = (Banc::nouveau("simple"), corps());
        let servi = c.clone();
        let (a, demandes) = serveur(move |_, t| servir(&servi, t));
        let m = modele(&a, &c);
        assert_eq!(etat(&m, &b.0), Etat::Absent);
        b.obtenir(&m).unwrap();
        assert_eq!((etat(&m, &b.0), b.contenu()), (Etat::Bon, vec!["m.bin".to_string()]));
        // Rien d'autre n'est envoyé que ces en-têtes.
        let d = demandes.lock().unwrap();
        let mut noms: Vec<&str> = d[0].lines().skip(1).filter_map(|l| l.split_once(':').map(|x| x.0)).collect();
        noms.sort_unstable();
        assert_eq!((d.len(), noms), (1, vec!["Accept", "Accept-Encoding", "Host", "User-Agent"]));
        assert!(d[0].contains("User-Agent: sooavoice\r\n") && d[0].starts_with("GET /m.bin "));
    }

    /// Fichier partiel d'une fois précédente : seul le reste est demandé.
    #[test]
    fn reprise_d_un_fichier_partiel() {
        let (b, c) = (Banc::nouveau("reprise"), corps());
        let servi = c.clone();
        let (a, demandes) = serveur(move |_, t| servir(&servi, t));
        let m = modele(&a, &c);
        std::fs::write(b.0.join("m.bin.part"), &c[..300_000]).unwrap();
        b.obtenir(&m).unwrap();
        assert_eq!((etat(&m, &b.0), b.contenu().len()), (Etat::Bon, 1));
        let d = demandes.lock().unwrap();
        assert_eq!((d.len(), debut(&d[0])), (1, Some(300_000)));
    }

    /// La connexion tombe deux fois pendant l'envoi : chaque nouvelle demande continue la précédente.
    #[test]
    fn reprise_apres_une_coupure() {
        let (b, c) = (Banc::nouveau("coupure"), corps());
        let servi = c.clone();
        let (a, demandes) = serveur(move |rang, t| {
            let mut r = servir(&servi, t);
            if rang < 2 {
                r.truncate(200_000);
            }
            r
        });
        let m = modele(&a, &c);
        b.obtenir(&m).unwrap();
        assert_eq!(etat(&m, &b.0), Etat::Bon);
        let debuts: Vec<_> = demandes.lock().unwrap().iter().map(|t| debut(t)).collect();
        assert!(debuts.len() == 3 && debuts[0].is_none() && debuts[1] < debuts[2] && debuts[1].is_some(), "{debuts:?}");
    }

    /// La demande de reprise suit la redirection de l'hébergeur.
    #[test]
    fn reprise_a_travers_une_redirection() {
        let (b, c) = (Banc::nouveau("redirige"), corps());
        let servi = c.clone();
        let (a, demandes) = serveur(move |_, t| if t.starts_with("GET /m.bin") { reponse(302, "Location: /ailleurs\r\n", 0, b"") } else { servir(&servi, t) });
        let m = modele(&a, &c);
        std::fs::write(b.0.join("m.bin.part"), &c[..1000]).unwrap();
        b.obtenir(&m).unwrap();
        assert_eq!(etat(&m, &b.0), Etat::Bon);
        assert_eq!(debut(&demandes.lock().unwrap()[1]), Some(1000));
    }

    #[test]
    fn serveur_qui_ne_reprend_pas() {
        let c = corps();
        // Il renvoie tout ; il refuse la plage ; il en envoie une autre ; son fichier a une autre taille.
        type Reponse = fn(&[u8]) -> Vec<u8>;
        let cas: [Reponse; 4] = [
            |c| reponse(200, "", c.len(), c),
            |_| reponse(416, "", 0, b""),
            |c| reponse(206, &format!("Content-Range: bytes 0-{}/{}\r\n", c.len() - 1, c.len()), c.len(), c),
            |c| reponse(206, "Content-Range: bytes 1000-1999/2000\r\n", 1000, &c[..1000]),
        ];
        for (i, premiere) in cas.into_iter().enumerate() {
            let b = Banc::nouveau(&format!("sans-reprise-{i}"));
            let servi = c.clone();
            let (a, demandes) = serveur(move |rang, t| if rang == 0 { premiere(&servi) } else { servir(&servi, t) });
            let m = modele(&a, &c);
            std::fs::write(b.0.join("m.bin.part"), &c[..1000]).unwrap();
            b.obtenir(&m).unwrap();
            assert_eq!(etat(&m, &b.0), Etat::Bon, "cas {i}");
            let d = demandes.lock().unwrap();
            assert!(d.len() == if i == 0 { 1 } else { 2 } && d.get(1).is_none_or(|t| debut(t).is_none()), "cas {i} : {d:?}");
        }
    }

    #[test]
    fn mauvaise_empreinte_refusee() {
        let (b, c) = (Banc::nouveau("faux"), corps());
        let mut faux = c.clone();
        faux[1234] ^= 1;
        let (a, demandes) = serveur(move |_, t| servir(&faux, t));
        let m = modele(&a, &c);
        // Un ancien fichier reste tel quel : il n'est remplacé que par un bon.
        std::fs::write(b.0.join("m.bin"), "ancien").unwrap();
        let e = b.obtenir(&m).unwrap_err().to_string();
        assert!(e.contains("SHA-256"), "{e}");
        assert_eq!((b.contenu(), std::fs::read(b.0.join("m.bin")).unwrap()), (vec!["m.bin".to_string()], b"ancien".to_vec()));
        assert_eq!(demandes.lock().unwrap().len(), 1);
        assert_eq!(obtenir_tout(&agent(false), &[m], &b.0), 1, "l'échec est compté");
    }

    /// Le début gardé d'une fois précédente était faux : le fichier est repris de zéro, une seule fois.
    #[test]
    fn partiel_faux_repris_de_zero() {
        let (b, c) = (Banc::nouveau("partiel-faux"), corps());
        let servi = c.clone();
        let (a, demandes) = serveur(move |_, t| servir(&servi, t));
        let m = modele(&a, &c);
        std::fs::write(b.0.join("m.bin.part"), vec![9u8; 5000]).unwrap();
        b.obtenir(&m).unwrap();
        assert_eq!((etat(&m, &b.0), demandes.lock().unwrap().len()), (Etat::Bon, 2));
        // Complet mais faux, ou plus long que le modèle.
        for n in [c.len(), c.len() + 10] {
            std::fs::write(b.0.join("m.bin.part"), vec![9u8; n]).unwrap();
            b.obtenir(&m).unwrap();
            assert_eq!(etat(&m, &b.0), Etat::Bon, "{n}");
        }
    }

    #[test]
    fn pannes_du_serveur() {
        let c = corps();
        let essayer = |nom: &str, r: Vec<u8>| {
            let b = Banc::nouveau(nom);
            let (a, demandes) = serveur(move |_, _| r.clone());
            let e = format!("{:#}", b.obtenir(&modele(&a, &c)).unwrap_err());
            assert_eq!(b.contenu(), Vec::<String>::new(), "ni fichier, ni partiel vide");
            let n = demandes.lock().unwrap().len();
            (e, n)
        };
        let (e, n) = essayer("404", reponse(404, "", 0, b""));
        assert!(e.contains("404") && n == 1, "{e}, {n}");
        let (e, n) = essayer("503", reponse(503, "", 0, b""));
        assert!(e.contains("503") && n == ESSAIS as usize, "{e}, {n}");
        let (e, n) = essayer("portail", reponse(200, "", 9, b"<html>wif"));
        assert!(e.contains("autre taille") && n == 1, "{e}, {n}");
        let (e, n) = essayer("boucle", reponse(302, "Location: /m.bin\r\n", 0, b""));
        assert!(e.contains("refusé") && n <= 8, "{e}, {n}");
    }

    /// Un serveur qui envoie plus que prévu, sans dire combien : le disque ne se remplit pas.
    #[test]
    fn reponse_trop_longue_arretee() {
        let (b, c) = (Banc::nouveau("long"), corps());
        let (a, _) = serveur(|_, _| [b"HTTP/1.1 200 X\r\nConnection: close\r\n\r\n".to_vec(), vec![1u8; 2_000_000]].concat());
        assert!(b.obtenir(&modele(&a, &c)).is_err());
        assert_eq!(b.contenu(), Vec::<String>::new());
    }

    /// Hors des essais, rien ne passe en clair, pas même sur ce poste.
    #[test]
    fn https_seulement() {
        let (b, c) = (Banc::nouveau("https"), corps());
        let servi = c.clone();
        let (a, demandes) = serveur(move |_, t| servir(&servi, t));
        let m = modele(&a, &c);
        let e = super::obtenir(&agent(true), &m, &b.0, &Suivi::nouveau(m.taille)).unwrap_err();
        assert!(e.to_string().contains("refusé") && demandes.lock().unwrap().is_empty(), "{e}");
    }

    #[test]
    fn deux_telechargements_a_la_fois() {
        let (b, c) = (Banc::nouveau("deux"), corps());
        let m = modele("http://127.0.0.1:9", &c);
        let f = File::create(b.0.join("m.bin.part")).unwrap();
        f.lock().unwrap();
        assert!(b.obtenir(&m).unwrap_err().to_string().contains("en cours"));
    }

    #[test]
    fn disque_trop_petit() {
        let b = Banc::nouveau("place");
        assert!(place_libre(&b.0).is_some_and(|l| l > 0));
        let m = Modele { taille: u64::MAX / 2, ..modele("http://127.0.0.1:9", b"x") };
        assert!(b.obtenir(&m).unwrap_err().to_string().contains("pas assez de place"));
    }

    #[test]
    fn controle_sans_telecharger() {
        let (b, c) = (Banc::nouveau("controle"), corps());
        let m = modele("http://127.0.0.1:9", &c);
        assert_eq!(verifier(std::slice::from_ref(&m), &b.0), 1);
        std::fs::write(b.0.join("m.bin"), &c).unwrap();
        assert_eq!(verifier(std::slice::from_ref(&m), &b.0), 0);
        let mut faux = c.clone();
        faux[0] ^= 1;
        for f in [&faux[..], &c[1..]] {
            std::fs::write(b.0.join("m.bin"), f).unwrap();
            assert!(matches!(etat(&m, &b.0), Etat::Abime(_)) && verifier(std::slice::from_ref(&m), &b.0) == 1);
        }
        assert_eq!(b.contenu(), ["m.bin"], "rien n'est touché");
    }

    // -------------------------------------------------------------- archives

    /// Archive `.tar.bz2` : chemin écrit tel quel (la crate refuserait les pièges), genre, contenu.
    fn archive(entrees: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let mut t = tar::Builder::new(bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast()));
        for (chemin, genre, contenu) in entrees {
            let mut h = tar::Header::new_ustar();
            h.as_old_mut().name[..chemin.len()].copy_from_slice(chemin.as_bytes());
            h.set_entry_type(*genre);
            h.set_mode(0o777);
            h.set_size(contenu.len() as u64);
            if !(genre.is_file() || genre.is_dir()) {
                h.set_link_name("/etc/passwd").unwrap();
            }
            h.set_cksum();
            t.append(&h, *contenu).unwrap();
        }
        t.into_inner().unwrap().finish().unwrap()
    }

    fn installer(b: &Banc, corps: Vec<u8>) -> Result<Modele> {
        let servi = corps.clone();
        let (a, _) = serveur(move |_, t| servir(&servi, t));
        let m = Modele { nom: "voix", forme: Forme::Archive, ..modele(&a, &corps) };
        b.obtenir(&m).map(|()| m)
    }

    #[test]
    fn archive_depliee_et_marquee() {
        use tar::EntryType as T;
        let b = Banc::nouveau("archive");
        // Un ancien dossier est remplacé en entier.
        std::fs::create_dir(b.0.join("voix")).unwrap();
        std::fs::write(b.0.join("voix/vieux"), "x").unwrap();
        let m = installer(&b, archive(&[("voix/", T::Directory, b""), ("voix/a.onnx", T::Regular, b"abc"), ("voix/sous/b", T::Regular, b"de")])).unwrap();
        assert_eq!((etat(&m, &b.0), b.contenu()), (Etat::Bon, vec!["voix".to_string()]));
        assert_eq!((std::fs::read(b.0.join("voix/a.onnx")).unwrap(), std::fs::read(b.0.join("voix/sous/b")).unwrap()), (b"abc".to_vec(), b"de".to_vec()));
        assert!(!b.0.join("voix/vieux").exists());
        std::fs::write(b.0.join("voix").join(MARQUE), "autre").unwrap();
        assert!(matches!(etat(&m, &b.0), Etat::Abime(_)));
    }

    /// Archives piégées, avec pourtant le bon SHA-256 : rien n'est écrit, l'ancien dossier reste.
    #[test]
    fn archives_piegees_refusees() {
        use tar::EntryType as T;
        let pieges: [(&str, T); 11] = [
            ("../piege", T::Regular),
            ("voix/../../piege", T::Regular),
            ("voix/../piege", T::Regular),
            ("/tmp/sooavoice-piege", T::Regular),
            ("piege", T::Regular),
            ("voix-autre/piege", T::Regular),
            ("voix", T::Regular),
            ("voix/lien", T::Symlink),
            ("voix/lien", T::Link),
            ("voix/tube", T::Fifo),
            ("voix/.archive-sha256", T::Regular),
        ];
        let racine = Banc::nouveau("pieges");
        for (chemin, genre) in pieges {
            let b = Banc(racine.0.join("modeles"));
            std::fs::create_dir_all(b.0.join("voix")).unwrap();
            std::fs::write(b.0.join("voix/ancien"), "x").unwrap();
            // Le piège est en dernier : l'entrée saine d'avant ne doit pas être écrite non plus.
            let e = installer(&b, archive(&[("voix/sain", T::Regular, b"abc"), (chemin, genre, b"")])).unwrap_err();
            assert!(format!("{e:#}").contains("refusée"), "{chemin} : {e:#}");
            assert_eq!((b.contenu(), racine.contenu()), (vec!["voix".to_string()], vec!["modeles".to_string()]), "{chemin}");
            assert!(b.0.join("voix/ancien").exists() && !b.0.join("voix/sain").exists(), "{chemin}");
            assert!(!Path::new("/tmp/sooavoice-piege").exists());
        }
        // Deux fois le même fichier, archive coupée, autre chose qu'une archive.
        let bonne = archive(&[("voix/a", T::Regular, &[7; 9000])]);
        for (quoi, c) in [("double", archive(&[("voix/a", T::Regular, b"1"), ("voix/a", T::Regular, b"2")])), ("coupée", bonne[..bonne.len() / 2].to_vec()), ("texte", b"<html>".to_vec())] {
            let b = Banc(racine.0.join("modeles"));
            std::fs::create_dir_all(&b.0).unwrap();
            assert!(installer(&b, c).is_err(), "{quoi}");
            assert_eq!(b.contenu(), Vec::<String>::new(), "{quoi}");
        }
    }

    /// La vraie chaîne HTTPS, avec le plus petit modèle : `--ignored vrai_telechargement`.
    #[test]
    #[ignore = "utilise Internet (moins d'un mégaoctet)"]
    fn vrai_telechargement() {
        let b = Banc::nouveau("vrai");
        let m = NECESSAIRES.iter().min_by_key(|m| m.taille).unwrap();
        super::obtenir(&agent(true), m, &b.0, &Suivi::nouveau(m.taille)).unwrap();
        assert_eq!((etat(m, &b.0), b.contenu()), (Etat::Bon, vec![m.nom.to_string()]));
        println!("{} : {} octets, SHA-256 vérifié", m.nom, m.taille);
    }
}
