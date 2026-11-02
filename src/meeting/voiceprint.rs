//! Empreintes vocales mémorisées (opt-in par personne), chiffrées au repos par DPAPI.
//!
//! - Une empreinte = l'embedding moyen (normalisé) des réunions où la personne a accepté que sa
//!   voix soit mémorisée, avec son nom et le modèle qui l'a produit (des embeddings de modèles
//!   différents ne se comparent pas).
//! - Fichiers `%LOCALAPPDATA%\Sooavoice\voix\<id>.empreinte` : JSON chiffré par
//!   `CryptProtectData` (portée utilisateur Windows, sans interface). Jamais envoyés ailleurs.
//! - Appariement : similarité cosinus, attribution un-pour-un par score décroissant, au-dessus
//!   d'un seuil prudent (en dessous : « Intervenant N », score affiché quand même).

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Extension des fichiers d'empreinte (contenu chiffré).
pub const EXT: &str = "empreinte";
/// Entropie supplémentaire de DPAPI : un blob d'une autre appli ne se déchiffre pas ici.
const DPAPI_ENTROPY: &[u8] = b"Sooavoice empreintes vocales v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Voiceprint {
    pub id: String,
    pub name: String,
    /// Nom du fichier du modèle d'empreinte (ex. « 3dspeaker_…onnx »).
    pub model: String,
    pub embedding: Vec<f32>,
    /// Nombre de réunions moyennées.
    pub count: u32,
    pub created: chrono::DateTime<chrono::Local>,
    pub updated: chrono::DateTime<chrono::Local>,
}

// ======================================================================= calcul

pub fn l2_normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut dot, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na <= 0.0 || nb <= 0.0 { 0.0 } else { dot / (na.sqrt() * nb.sqrt()) }
}

/// Moyenne (pondérée par les durées si fournies) puis normalisation.
pub fn mean_embedding(items: &[(Vec<f32>, f32)]) -> Option<Vec<f32>> {
    let dim = items.first()?.0.len();
    let mut acc = vec![0.0f32; dim];
    let mut total = 0.0f32;
    for (e, w) in items {
        if e.len() != dim {
            continue;
        }
        let mut e = e.clone();
        l2_normalize(&mut e);
        for (a, x) in acc.iter_mut().zip(&e) {
            *a += x * w;
        }
        total += w;
    }
    if total <= 0.0 {
        return None;
    }
    l2_normalize(&mut acc);
    Some(acc)
}

impl Voiceprint {
    /// Ajoute une réunion à la moyenne : (ancien × n + nouveau) / (n + 1), puis normalisation.
    pub fn absorb(&mut self, new: &[f32]) {
        if new.len() != self.embedding.len() {
            // Modèle changé : on repart de la nouvelle empreinte.
            self.embedding = new.to_vec();
            self.count = 1;
        } else {
            let mut n = new.to_vec();
            l2_normalize(&mut n);
            let c = self.count.max(1) as f32;
            for (a, x) in self.embedding.iter_mut().zip(&n) {
                *a = (*a * c + x) / (c + 1.0);
            }
            self.count = self.count.saturating_add(1);
        }
        l2_normalize(&mut self.embedding);
        self.updated = chrono::Local::now();
    }
}

/// Nom comparable : espaces de bord retirés, espaces internes réduits à un seul, minuscules.
/// « Marc », « marc », « Marc  » et « MARC » sont la même personne.
pub fn name_key(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Fusionne les empreintes qui portent le même nom (au sens de [`name_key`]) pour le même modèle :
/// moyenne pondérée par le nombre de réunions, réunions additionnées, identifiant de la plus
/// ancienne gardé, nom de la plus récente. Renvoie les empreintes résultantes (triées par nom) et,
/// pour chaque fusion, (empreinte gardée, identifiants retirés).
pub fn merge_duplicates(prints: Vec<Voiceprint>) -> (Vec<Voiceprint>, Vec<(Voiceprint, Vec<String>)>) {
    let mut groups: Vec<Vec<Voiceprint>> = Vec::new();
    for v in prints {
        match groups.iter_mut().find(|g| g[0].model == v.model && name_key(&g[0].name) == name_key(&v.name)) {
            Some(g) => g.push(v),
            None => groups.push(vec![v]),
        }
    }
    let mut out = Vec::new();
    let mut merged = Vec::new();
    for mut g in groups {
        if g.len() == 1 {
            out.extend(g);
            continue;
        }
        g.sort_by_key(|v| v.created);
        let newest_name = g.iter().max_by_key(|v| v.updated).map(|v| v.name.clone()).unwrap_or_default();
        let items: Vec<(Vec<f32>, f32)> = g.iter().map(|v| (v.embedding.clone(), v.count.max(1) as f32)).collect();
        let mut keep = g[0].clone();
        if let Some(e) = mean_embedding(&items) {
            keep.embedding = e;
        }
        keep.name = newest_name;
        keep.count = g.iter().map(|v| v.count.max(1)).sum();
        keep.updated = g.iter().map(|v| v.updated).max().unwrap_or(keep.updated);
        let gone: Vec<String> = g[1..].iter().map(|v| v.id.clone()).collect();
        merged.push((keep.clone(), gone));
        out.push(keep);
    }
    out.sort_by_key(|v| v.name.to_lowercase());
    (out, merged)
}

/// Résultat de l'appariement d'un intervenant.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchResult {
    /// Empreinte attribuée (score ≥ seuil), sinon None.
    pub matched: Option<(String, String)>, // (id, nom)
    /// Meilleur score obtenu, même sous le seuil (affichage).
    pub best_score: Option<f32>,
}

/// Apparie des intervenants (embeddings) aux empreintes : paires triées par score décroissant,
/// attribution un-pour-un au-dessus du seuil. Le résultat suit l'ordre de `speakers`.
pub fn match_speakers(speakers: &[Vec<f32>], prints: &[Voiceprint], model: &str, threshold: f32) -> Vec<MatchResult> {
    let usable: Vec<&Voiceprint> = prints.iter().filter(|p| p.model == model).collect();
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    let mut best: Vec<Option<f32>> = vec![None; speakers.len()];
    for (i, e) in speakers.iter().enumerate() {
        for (j, p) in usable.iter().enumerate() {
            let s = cosine(e, &p.embedding);
            best[i] = Some(best[i].map_or(s, |b: f32| b.max(s)));
            pairs.push((s, i, j));
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<MatchResult> = best.iter().map(|b| MatchResult { matched: None, best_score: *b }).collect();
    let mut used = vec![false; usable.len()];
    for (s, i, j) in pairs {
        if s < threshold {
            break;
        }
        if out[i].matched.is_some() || used[j] {
            continue;
        }
        used[j] = true;
        out[i].matched = Some((usable[j].id.clone(), usable[j].name.clone()));
        out[i].best_score = Some(s);
    }
    out
}

// ======================================================================= DPAPI

/// Chiffre pour l'utilisateur Windows courant (DPAPI, sans interface).
pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData};
    let input = CRYPT_INTEGER_BLOB { cbData: plain.len() as u32, pbData: plain.as_ptr() as *mut u8 };
    let entropy = CRYPT_INTEGER_BLOB { cbData: DPAPI_ENTROPY.len() as u32, pbData: DPAPI_ENTROPY.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY : blobs d'entrée valides pendant l'appel ; la sortie est libérée par LocalFree.
    unsafe {
        CryptProtectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .map_err(|e| anyhow!("chiffrement DPAPI : {e}"))?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        Ok(v)
    }
}

/// Déchiffre un blob DPAPI de l'utilisateur courant.
pub fn dpapi_unprotect(blob: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB { cbData: blob.len() as u32, pbData: blob.as_ptr() as *mut u8 };
    let entropy = CRYPT_INTEGER_BLOB { cbData: DPAPI_ENTROPY.len() as u32, pbData: DPAPI_ENTROPY.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY : idem dpapi_protect.
    unsafe {
        CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            .map_err(|e| anyhow!("déchiffrement DPAPI : {e}"))?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        Ok(v)
    }
}

// ======================================================================= stockage

/// Dossier des empreintes (fichiers chiffrés).
pub struct VoiceprintStore {
    dir: PathBuf,
}

/// Dossier par défaut : %LOCALAPPDATA%\Sooavoice\voix.
pub fn default_dir() -> Result<PathBuf> {
    Ok(crate::config::local_data_dir()?.join("voix"))
}

fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

impl VoiceprintStore {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).with_context(|| format!("création de {}", dir.display()))?;
        Ok(Self { dir: dir.to_path_buf() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_of(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
            bail!("identifiant d'empreinte invalide");
        }
        Ok(self.dir.join(format!("{id}.{EXT}")))
    }

    /// Toutes les empreintes lisibles, triées par nom. Les fichiers illisibles (autre compte
    /// Windows, fichier abîmé) sont ignorés et comptés.
    pub fn list(&self) -> (Vec<Voiceprint>, usize) {
        let mut out = Vec::new();
        let mut bad = 0;
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return (out, 0) };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some(EXT) {
                continue;
            }
            match std::fs::read(&p).map_err(anyhow::Error::from).and_then(|b| dpapi_unprotect(&b)).and_then(|plain| {
                serde_json::from_slice::<Voiceprint>(&plain).map_err(anyhow::Error::from)
            }) {
                Ok(v) => out.push(v),
                Err(e) => {
                    tracing::warn!("empreinte illisible ignorée : {e:#}");
                    bad += 1;
                }
            }
        }
        // Une seule empreinte par personne : les doublons (même nom) sont fusionnés sur disque.
        let (out, merged) = merge_duplicates(out);
        for (keep, gone) in &merged {
            match self.save(keep) {
                Ok(()) => {
                    for id in gone {
                        if let Err(e) = self.delete(id) {
                            tracing::warn!("empreinte en double non supprimée : {e:#}");
                        }
                    }
                    tracing::info!(fusionnees = gone.len() + 1, reunions = keep.count, "empreintes vocales en double fusionnées (même nom)");
                }
                Err(e) => tracing::warn!("fusion d'empreintes en double impossible : {e:#}"),
            }
        }
        (out, bad)
    }

    /// Écrit (crée ou remplace) une empreinte, chiffrée, de façon atomique.
    pub fn save(&self, v: &Voiceprint) -> Result<()> {
        let path = self.path_of(&v.id)?;
        let plain = serde_json::to_vec(v)?;
        let blob = dpapi_protect(&plain)?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &blob).with_context(|| format!("écriture de {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("écriture de {}", path.display()))?;
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<bool> {
        let p = self.path_of(id)?;
        if p.exists() {
            std::fs::remove_file(&p).with_context(|| format!("suppression de {}", p.display()))?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Mémorise la voix d'une personne qui a accepté : met à jour l'empreinte appariée (ou celle
    /// qui porte déjà ce nom), sinon en crée une. Renvoie l'empreinte écrite.
    pub fn remember(&self, name: &str, matched_id: Option<&str>, embedding: &[f32], model: &str) -> Result<Voiceprint> {
        let name = name.trim();
        if name.is_empty() {
            bail!("nom vide");
        }
        let (all, _) = self.list();
        let same_model = |v: &&Voiceprint| v.model == model;
        let existing = matched_id
            .and_then(|id| all.iter().find(|v| v.id == id))
            .or_else(|| all.iter().filter(same_model).find(|v| name_key(&v.name) == name_key(name)))
            .cloned();
        let v = match existing {
            Some(mut v) => {
                v.name = name.to_string();
                if v.model != model {
                    v.model = model.to_string();
                    v.embedding.clear();
                }
                v.absorb(embedding);
                v
            }
            None => {
                let mut e = embedding.to_vec();
                l2_normalize(&mut e);
                let now = chrono::Local::now();
                Voiceprint { id: new_id(), name: name.to_string(), model: model.to_string(), embedding: e, count: 1, created: now, updated: now }
            }
        };
        self.save(&v)?;
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp(id: &str, name: &str, e: Vec<f32>) -> Voiceprint {
        let now = chrono::Local::now();
        Voiceprint { id: id.into(), name: name.into(), model: "m".into(), embedding: e, count: 1, created: now, updated: now }
    }

    #[test]
    fn cosinus_et_moyenne() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 2.0]).abs() < 1e-6);
        assert_eq!(cosine(&[1.0], &[1.0, 0.0]), 0.0);
        let m = mean_embedding(&[(vec![2.0, 0.0], 1.0), (vec![0.0, 3.0], 1.0)]).unwrap();
        assert!((m[0] - m[1]).abs() < 1e-6 && (m[0] - 0.70710677).abs() < 1e-5);
        let mut v = vp("a", "A", vec![1.0, 0.0]);
        v.absorb(&[0.0, 1.0]);
        assert_eq!(v.count, 2);
        assert!((v.embedding[0] - v.embedding[1]).abs() < 1e-6);
    }

    #[test]
    fn appariement_un_pour_un_et_seuil() {
        let prints = vec![vp("a", "Marc", vec![1.0, 0.0, 0.0]), vp("b", "Léa", vec![0.0, 1.0, 0.0])];
        let speakers = vec![
            vec![0.9, 0.1, 0.0],  // Marc
            vec![0.95, 0.05, 0.0], // encore plus proche de Marc : il le prend
            vec![0.0, 0.0, 1.0],  // personne
        ];
        let r = match_speakers(&speakers, &prints, "m", 0.6);
        assert_eq!(r[1].matched.as_ref().map(|m| m.1.as_str()), Some("Marc"));
        assert_eq!(r[0].matched, None, "Marc déjà pris, Léa sous le seuil");
        assert!(r[0].best_score.unwrap() > 0.9);
        assert_eq!(r[2].matched, None);
        assert!(r[2].best_score.unwrap().abs() < 1e-6);
        // autre modèle : jamais comparé
        let r = match_speakers(&speakers, &prints, "autre", 0.1);
        assert!(r.iter().all(|m| m.matched.is_none() && m.best_score.is_none()));
    }

    #[test]
    fn noms_comparables() {
        assert_eq!(name_key("  Marc  Dupont "), "marc dupont");
        assert_eq!(name_key("MARC"), name_key("marc"));
    }

    #[test]
    fn fusion_des_empreintes_en_double() {
        let t0 = chrono::Local::now() - chrono::Duration::days(3);
        let mut a = vp("a", "Marc", vec![1.0, 0.0]);
        a.count = 3;
        a.created = t0;
        a.updated = t0;
        let mut b = vp("b", "marc ", vec![0.0, 1.0]);
        b.count = 1;
        let c = vp("c", "Léa", vec![0.0, 1.0]);
        let mut d = vp("d", "Marc", vec![0.0, 1.0]);
        d.model = "autre".into(); // autre modèle : jamais fusionné
        let (all, merged) = merge_duplicates(vec![b, c, a, d]);
        assert_eq!(all.len(), 3);
        assert_eq!(merged.len(), 1);
        let (keep, gone) = &merged[0];
        assert_eq!(keep.id, "a", "la plus ancienne est gardée");
        assert_eq!(gone, &vec!["b".to_string()]);
        assert_eq!(keep.count, 4);
        assert_eq!(keep.name, "marc ", "nom de la plus récente");
        // moyenne pondérée 3:1 → plus proche de (1, 0)
        assert!(keep.embedding[0] > keep.embedding[1] * 2.5, "{:?}", keep.embedding);
        assert!((keep.embedding.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn dpapi_aller_retour() {
        let plain = "empreinte de test : é à ü".as_bytes();
        let blob = dpapi_protect(plain).unwrap();
        assert_ne!(blob, plain);
        assert!(!blob.windows(plain.len()).any(|w| w == plain), "le texte clair ne doit pas apparaître");
        assert_eq!(dpapi_unprotect(&blob).unwrap(), plain);
        let mut bad = blob.clone();
        let n = bad.len();
        bad[n - 5] ^= 0xFF;
        assert!(dpapi_unprotect(&bad).is_err());
    }

    #[test]
    fn stockage_chiffre_memoriser_supprimer() {
        let dir = std::env::temp_dir().join(format!("sooavoice-voix-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = VoiceprintStore::open(&dir).unwrap();
        let a = store.remember("Marc", None, &[1.0, 0.0], "m").unwrap();
        // fichier chiffré : ni le nom ni le JSON en clair
        let raw = std::fs::read(dir.join(format!("{}.{EXT}", a.id))).unwrap();
        assert!(!raw.windows(4).any(|w| w == b"Marc"));
        // même nom → mise à jour (moyenne), pas de doublon
        let a2 = store.remember("marc", None, &[0.0, 1.0], "m").unwrap();
        assert_eq!(a2.id, a.id);
        assert_eq!(a2.count, 2);
        // apparié puis renommé → même empreinte, nouveau nom
        let a3 = store.remember("Marc D.", Some(&a.id), &[1.0, 1.0], "m").unwrap();
        assert_eq!(a3.id, a.id);
        let b = store.remember("Léa", None, &[0.0, 1.0], "m").unwrap();
        let (all, bad) = store.list();
        assert_eq!(bad, 0);
        assert_eq!(all.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), vec!["Léa", "Marc D."]);
        assert!(store.delete(&b.id).unwrap());
        assert!(!store.delete(&b.id).unwrap());
        assert!(store.delete("../x").is_err());
        assert_eq!(store.list().0.len(), 1);
        // doublon écrit sur disque (ancienne version) : fusionné au chargement
        let mut dup = a3.clone();
        dup.id = "0123456789abcdef".into();
        dup.name = "marc d.".into();
        dup.created = a3.created + chrono::Duration::seconds(1);
        store.save(&dup).unwrap();
        let (all, _) = store.list();
        assert_eq!(all.len(), 1, "doublon fusionné");
        assert_eq!(all[0].id, a.id);
        assert!(!dir.join(format!("0123456789abcdef.{EXT}")).exists(), "doublon supprimé du disque");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
