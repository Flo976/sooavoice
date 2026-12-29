//! Index en mémoire des comptes rendus : où chaque mot est dit.

use super::langue;
use super::question::Personne;
use crate::meeting::doc::{Block, MeetingDoc, blocks};
use crate::meeting::output::JSON_FILE;
use chrono::{DateTime, FixedOffset};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Un compte rendu plus gros n'a pas été écrit par Sooavoice (dix heures de réunion font 5 Mo).
const FICHIER_MAX: u64 = 30 * 1024 * 1024;
/// Réunions lues, les plus récentes d'abord.
const DOSSIERS_MAX: usize = 5000;
/// Lues d'un coup, entre deux coups d'œil aux demandes.
const LOT: usize = 24;
/// Distance entre deux phrases, en mots : ils ne se suivent pas vraiment.
const SAUT: u32 = 3;

/// Une phrase du compte rendu.
pub(super) struct Segment {
    pub debut_s: f64,
    pub voix: u16,
    /// Mots qui ont un sens.
    pub pleins: u16,
    /// Position de son premier mot dans la réunion.
    pub position: u32,
    /// Son texte dans `Reunion::texte`.
    texte: (u32, u32),
    /// Tour de parole du compte rendu affiché, et place dans son texte (UTF-16).
    pub tour: u32,
    pub debut_tour: u32,
}

pub(super) struct Reunion {
    pub dossier: String,
    pub titre: String,
    pub debut: DateTime<FixedOffset>,
    pub voix: Vec<Personne>,
    pub segments: Vec<Segment>,
    /// Mots du titre.
    pub titre_mots: Vec<u32>,
    texte: String,
    /// (mot, fin de ses positions), trié par mot ; elles commencent où finissent celles du précédent.
    lexique: Vec<(u32, u32)>,
    positions: Vec<u32>,
}

impl Reunion {
    pub fn texte(&self, i: usize) -> &str {
        let (a, b) = self.segments[i].texte;
        &self.texte[a as usize..b as usize]
    }
    pub fn nom(&self, i: usize) -> &str {
        self.voix.get(self.segments[i].voix as usize).map_or("", |v| &v.nom)
    }
    pub fn heure(&self, i: usize) -> String {
        let t = chrono::Duration::milliseconds((self.segments[i].debut_s * 1000.0).round() as i64);
        self.debut.checked_add_signed(t).unwrap_or(self.debut).format("%H:%M").to_string()
    }
    /// Positions d'un mot, dans l'ordre.
    pub fn places(&self, mot: u32) -> &[u32] {
        let Ok(i) = self.lexique.binary_search_by_key(&mot, |l| l.0) else { return &[] };
        let de = if i == 0 { 0 } else { self.lexique[i - 1].1 };
        &self.positions[de as usize..self.lexique[i].1 as usize]
    }
}

/// Réunion lue, avant que ses mots aient leur numéro.
struct Lue {
    reunion: Reunion,
    mots: HashMap<String, Vec<u32>>,
    titre: Vec<String>,
}

fn lire(dossier: &str, json: &[u8]) -> Option<Lue> {
    let doc: MeetingDoc = serde_json::from_slice(json).ok()?;
    let texte_total: usize = doc.segments.iter().map(|s| s.text.len()).sum();
    if u32::try_from(texte_total).is_err() || doc.speakers.len() >= usize::from(u16::MAX) {
        return None;
    }
    let mut voix: Vec<Personne> = doc.speakers.iter().map(|s| Personne::nouvelle(&s.name, s.is_self)).collect();
    voix.push(Personne::nouvelle("", false));
    // Place de chaque segment dans les tours du compte rendu affiché : un tour est la suite de ses
    // segments, séparés par une espace.
    let mut tours: Vec<(u32, u32)> = Vec::with_capacity(doc.segments.len());
    for (t, b) in blocks(&doc).iter().enumerate() {
        let Block::Turn { text, .. } = b else { continue };
        let (mut octets, mut utf16) = (0, 0u32);
        while let Some(s) = doc.segments.get(tours.len()) {
            tours.push((t as u32, utf16));
            octets += s.text.len();
            utf16 += s.text.encode_utf16().count() as u32 + 1;
            if octets >= text.len() {
                break;
            }
            octets += 1;
        }
    }
    let mut mots: HashMap<String, Vec<u32>> = HashMap::new();
    let mut texte = String::with_capacity(texte_total);
    let mut segments = Vec::with_capacity(doc.segments.len());
    let mut position = 0u32;
    for (i, s) in doc.segments.iter().enumerate() {
        let (premier, mut pleins) = (position, 0u16);
        langue::mots(&s.text, |_, f| {
            if !langue::vide(f) {
                pleins = pleins.saturating_add(1);
                match mots.get_mut(f) {
                    Some(p) => p.push(position),
                    None => {
                        mots.insert(f.to_string(), vec![position]);
                    }
                }
            }
            position += 1;
        });
        position += SAUT;
        let debut = texte.len() as u32;
        texte.push_str(&s.text);
        let qui = doc.speakers.iter().position(|p| p.id == s.speaker_id).unwrap_or(doc.speakers.len());
        let (tour, debut_tour) = tours.get(i).copied().unwrap_or_default();
        segments.push(Segment { debut_s: s.start, voix: qui as u16, pleins, position: premier, texte: (debut, texte.len() as u32), tour, debut_tour });
    }
    let titre = doc.meeting.title.trim();
    let titre = if titre.is_empty() { "Réunion" } else { titre }.to_string();
    Some(Lue {
        titre: langue::formes(&titre).into_iter().filter(|m| !langue::vide(m)).collect(),
        reunion: Reunion {
            dossier: dossier.to_string(),
            titre,
            debut: doc.meeting.start,
            voix,
            segments,
            titre_mots: Vec::new(),
            texte,
            lexique: Vec::with_capacity(mots.len()),
            positions: Vec::new(),
        },
        mots,
    })
}

/// Date et taille : un fichier qui les garde n'a pas changé.
type Empreinte = (SystemTime, u64);

struct Fichier {
    empreinte: Empreinte,
    /// None : illisible, trop gros ou resté en ligne. Il sera relu s'il change.
    reunion: Option<Reunion>,
}

/// Mot de l'index.
struct Mot {
    forme: String,
    racine: String,
    son: String,
}

#[derive(Default)]
pub struct Index {
    racine: PathBuf,
    absent: bool,
    numeros: HashMap<String, u32>,
    mots: Vec<Mot>,
    /// Par nom de dossier, donc par date.
    fichiers: BTreeMap<String, Fichier>,
    /// À lire, le plus récent à la fin.
    attente: Vec<(String, Empreinte)>,
}

/// Fichier OneDrive qui n'est pas sur ce PC : le lire le téléchargerait.
fn en_ligne(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HORS_LIGNE: u32 = 0x1000;
    const RAPPEL_A_LA_LECTURE: u32 = 0x40_0000;
    m.file_attributes() & (HORS_LIGNE | RAPPEL_A_LA_LECTURE) != 0
}

impl Index {
    /// Regarde ce qui a changé dans `racine`, sans rien lire. Vrai si la réponse à une question peut avoir
    /// changé, ou va changer après [`Index::lire_un_lot`].
    pub fn balayer(&mut self, racine: &Path) -> bool {
        if self.racine != racine {
            *self = Self { racine: racine.to_path_buf(), ..Default::default() };
        }
        let mut vus: BTreeMap<String, Option<Empreinte>> = BTreeMap::new();
        let liste = std::fs::read_dir(racine);
        let absent = liste.is_err();
        for e in liste.into_iter().flatten().flatten() {
            let Ok(nom) = e.file_name().into_string() else { continue };
            let Ok(m) = std::fs::metadata(e.path().join(JSON_FILE)) else { continue };
            if m.is_file() {
                let date = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                // Une taille impossible marque ce qui ne sera pas lu.
                vus.insert(nom, (m.len() <= FICHIER_MAX && !en_ligne(&m)).then_some((date, m.len())));
            }
        }
        while vus.len() > DOSSIERS_MAX {
            vus.pop_first();
        }
        let mut change = absent != self.absent;
        self.absent = absent;
        let avant = self.fichiers.len();
        self.fichiers.retain(|n, _| vus.contains_key(n));
        change |= self.fichiers.len() != avant;
        self.attente.clear();
        for (nom, empreinte) in vus {
            let connue = self.fichiers.get(&nom).map(|f| f.empreinte);
            match empreinte {
                Some(e) if connue != Some(e) => self.attente.push((nom, e)),
                Some(_) => {}
                None => {
                    let vide = (SystemTime::UNIX_EPOCH, u64::MAX);
                    change |= connue != Some(vide);
                    self.fichiers.insert(nom, Fichier { empreinte: vide, reunion: None });
                }
            }
        }
        change || !self.attente.is_empty()
    }

    /// Lit quelques fichiers en attente, les plus récents d'abord, sur plusieurs fils.
    pub fn lire_un_lot(&mut self) {
        let lot = self.attente.split_off(self.attente.len().saturating_sub(LOT));
        let fils = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
        let racine = &self.racine;
        let lus: Vec<(&(String, Empreinte), std::io::Result<Option<Lue>>)> = std::thread::scope(|s| {
            let taches: Vec<_> = lot
                .chunks(lot.len().div_ceil(fils).max(1))
                .map(|part| s.spawn(move || part.iter().map(|f| (f, std::fs::read(racine.join(&f.0).join(JSON_FILE)).map(|j| lire(&f.0, &j)))).collect::<Vec<_>>()))
                .collect();
            taches.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
        });
        for ((nom, empreinte), lue) in lus {
            // Fichier occupé ou disparu : le prochain passage le reprendra.
            let Ok(lue) = lue else { continue };
            if lue.is_none() {
                tracing::warn!("recherche : un compte rendu illisible est ignoré");
            }
            let reunion = lue.map(|l| self.ranger(l));
            self.fichiers.insert(nom.clone(), Fichier { empreinte: *empreinte, reunion });
        }
    }

    fn ranger(&mut self, l: Lue) -> Reunion {
        let Lue { mut reunion, mots, titre } = l;
        reunion.titre_mots = titre.into_iter().map(|m| self.numeroter(m)).collect();
        let mut listes: Vec<(u32, Vec<u32>)> = mots.into_iter().map(|(m, p)| (self.numeroter(m), p)).collect();
        listes.sort_unstable_by_key(|l| l.0);
        for (id, p) in listes {
            reunion.positions.extend(p);
            reunion.lexique.push((id, reunion.positions.len() as u32));
        }
        reunion
    }

    fn numeroter(&mut self, forme: String) -> u32 {
        if let Some(n) = self.numeros.get(&forme) {
            return *n;
        }
        let n = self.mots.len() as u32;
        self.mots.push(Mot { racine: langue::racine(&forme), son: langue::son(&forme), forme: forme.clone() });
        self.numeros.insert(forme, n);
        n
    }

    pub(super) fn numero(&self, forme: &str) -> Option<u32> {
        self.numeros.get(forme).copied()
    }

    pub fn a_lire(&self) -> usize {
        self.attente.len()
    }
    pub fn ignorees(&self) -> usize {
        self.fichiers.values().filter(|f| f.reunion.is_none()).count()
    }
    pub fn dossier_absent(&self) -> bool {
        self.absent
    }

    /// Les réunions lues, dans l'ordre des dates.
    pub(super) fn reunions(&self) -> impl Iterator<Item = &Reunion> {
        self.fichiers.values().filter_map(|f| f.reunion.as_ref())
    }

    /// Intervenants nommés de toutes les réunions, chacun une fois (l'utilisateur : son dernier nom d'abord).
    pub(super) fn personnes(&self) -> Vec<Personne> {
        let mut vus = std::collections::HashSet::new();
        let mut v: Vec<Personne> = Vec::new();
        for p in self.fichiers.values().rev().filter_map(|f| f.reunion.as_ref()).flat_map(|m| &m.voix) {
            // « Intervenant 2 » : personne en particulier.
            let sans_nom = p.cles.first().is_none_or(|c| c == "intervenant");
            if !sans_nom && vus.insert((p.nom.as_str(), p.soi)) {
                v.push(p.clone());
            }
        }
        v
    }

    /// Mots de l'index qui ressemblent à `mot` (plié), et à quel point ; triés par numéro. `en_cours` : ce
    /// peut n'être que le début d'un mot.
    pub(super) fn ressemblants(&self, mot: &str, en_cours: bool) -> Vec<(u32, f32)> {
        let (racine, son) = (langue::racine(mot), langue::son(mot));
        let lettres = mot.bytes().all(|b| b.is_ascii_lowercase());
        let mut v: Vec<(u32, f32)> = Vec::new();
        for (i, m) in self.mots.iter().enumerate() {
            let q = if m.forme == mot {
                1.0
            } else if m.racine == racine {
                0.85
            } else if !lettres || m.forme.as_bytes().first() != mot.as_bytes().first() && (son.is_empty() || m.son != son) {
                continue;
            } else if !son.is_empty() && m.son == son {
                0.7
            } else {
                // Une lettre d'écart à partir de six, deux à partir de neuf : « budget » n'est pas « projet ».
                let max = match mot.len().min(m.forme.len()) {
                    0..=5 => continue,
                    6..=8 => 1,
                    _ => 2,
                };
                match langue::ecart(mot, &m.forme, max) {
                    Some(1) => 0.5,
                    Some(_) => 0.4,
                    None => continue,
                }
            };
            v.push((i as u32, q));
        }
        if en_cours && mot.len() >= 3 && !v.iter().any(|x| x.1 > 0.8) {
            let dits: Vec<(u32, f32)> = self.mots.iter().enumerate().filter(|(_, m)| m.forme.starts_with(mot)).map(|(i, _)| (i as u32, 0.6)).collect();
            if !dits.is_empty() {
                return dits;
            }
        }
        v
    }
}
