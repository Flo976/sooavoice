//! L'installateur téléchargé : un dossier créé pour l'occasion, un nom fixe (rien du réseau), et un
//! fichier gardé ouvert sans partage en écriture depuis AVANT sa vérification jusqu'à la fin de
//! l'installation. Ce qui est vérifié est donc exactement ce qui est exécuté.
//!
//! En administrateur, un programme normal ne doit rien pouvoir y changer ni y poser (une DLL à côté
//! d'un installateur serait chargée par lui) : le dossier est réservé aux administrateurs, et créé
//! dans `ProgramData`, où un programme normal ne peut ni le supprimer ni le remplacer.

use super::publication::Publication;
use super::reseau::Reseau;
use super::{Annule, Echec};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{CreateDirectoryW, FILE_SHARE_READ, GetDiskFreeSpaceExW};
use windows::core::{HSTRING, w};

pub const INSTALLATEUR: &str = "Sooavoice-Setup.exe";
const PREFIXE: &str = "sooavoice-maj-";
/// Place gardée en plus de l'installateur : la copie de l'exe, et ce que l'installateur déplie.
const MARGE: u64 = 1500 << 20;

/// Dossier de travail, supprimé avec tout son contenu quand il est lâché.
#[derive(Debug)]
pub struct Dossier(PathBuf);

impl Dossier {
    pub fn chemin(&self) -> &Path {
        &self.0
    }

    pub fn nouveau() -> Result<Self, Echec> {
        let eleve = crate::win::foreground::current_process_elevated();
        Self::dans(&racine(eleve)?, eleve)
    }

    fn dans(racine: &Path, eleve: bool) -> Result<Self, Echec> {
        // `create_new` pour un dossier : s'il existe déjà, un autre est essayé, jamais repris.
        let mut dernier = std::io::Error::other("nom déjà pris");
        for _ in 0..8 {
            let d = racine.join(format!("{PREFIXE}{:016x}", hasard()));
            match creer(&d, eleve) {
                Ok(()) => return Ok(Self(d)),
                Err(e) => dernier = e,
            }
        }
        Err(dernier.into())
    }

    #[cfg(test)]
    pub(crate) fn essai(racine: &Path) -> Self {
        Self::dans(racine, false).unwrap()
    }
}

impl Drop for Dossier {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hasard() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

/// Où créer le dossier. En administrateur, demandé à Windows et non lu dans les variables
/// d'environnement, que l'utilisateur peut changer sans être administrateur.
fn racine(eleve: bool) -> Result<PathBuf, Echec> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_ProgramData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    if !eleve {
        return Ok(std::env::temp_dir());
    }
    // SAFETY : chaîne rendue par Windows, copiée puis libérée.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_ProgramData, KF_FLAG_DEFAULT, None).map_err(|e| Echec::Disque(e.message()))?;
        let r = p.to_string();
        CoTaskMemFree(Some(p.0 as *const _));
        r.map(PathBuf::from).map_err(|e| Echec::Disque(e.to_string()))
    }
}

/// Crée un dossier qui n'existait pas. `reserve` : SYSTEM et les administrateurs seulement, propriétaire
/// compris (le propriétaire d'un dossier peut en changer les droits), sans rien hériter du parent.
fn creer(d: &Path, reserve: bool) -> std::io::Result<()> {
    let chemin = HSTRING::from(d);
    let io = |e: windows::core::Error| std::io::Error::from_raw_os_error((e.code().0 & 0xFFFF) as i32);
    // SAFETY : chaînes et structures valides pendant les appels ; descripteur libéré ensuite.
    unsafe {
        if !reserve {
            return CreateDirectoryW(&chemin, None).map_err(io);
        }
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"), SDDL_REVISION_1, &mut sd, None).map_err(io)?;
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() };
        let r = CreateDirectoryW(&chemin, Some(&sa)).map_err(io);
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        r
    }
}

/// Ouvre un fichier en lecture en interdisant à tous de l'écrire, le renommer ou le supprimer tant
/// que le résultat vit. Échoue si quelqu'un l'a déjà ouvert en écriture.
pub fn verrouiller(f: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(f)
}

/// Installateur vérifié et verrouillé.
#[derive(Debug)]
pub struct Paquet {
    // Avant `dossier` : lâché en premier, sinon le dossier ne peut pas être supprimé.
    pub verrou: File,
    pub dossier: Dossier,
}

impl Paquet {
    pub fn installateur(&self) -> PathBuf {
        self.dossier.chemin().join(INSTALLATEUR)
    }
}

/// Télécharge l'installateur et le vérifie. En cas d'échec, tout est supprimé.
pub fn telecharger(r: &Reseau, p: &Publication, annule: &Annule, progression: &dyn Fn(u64)) -> Result<Paquet, Echec> {
    telecharger_dans(Dossier::nouveau()?, r, p, annule, progression)
}

fn telecharger_dans(dossier: Dossier, r: &Reseau, p: &Publication, annule: &Annule, progression: &dyn Fn(u64)) -> Result<Paquet, Echec> {
    let taille = p.taille.ok_or(Echec::Illisible)?;
    if place_libre(dossier.chemin()).is_some_and(|l| l < taille.saturating_add(MARGE)) {
        return Err(Echec::DisquePlein);
    }
    let attendue = r.empreinte(p, annule)?;
    let chemin = dossier.chemin().join(INSTALLATEUR);
    let mut f = OpenOptions::new().write(true).create_new(true).share_mode(FILE_SHARE_READ.0).open(&chemin)?;
    let (mut recu, mut dit) = (0u64, std::time::Instant::now());
    r.installateur(p, annule, &mut |m| {
        recu += m.len() as u64;
        if recu > taille {
            return Err(Echec::Empreinte);
        }
        f.write_all(m)?;
        if dit.elapsed().as_millis() >= 250 {
            dit = std::time::Instant::now();
            progression(recu);
        }
        Ok(())
    })?;
    f.sync_all()?;
    drop(f);
    progression(recu);
    // Relu sur le disque, sous verrou : c'est ce fichier-là, et plus aucun autre, qui sera lancé.
    let mut verrou = verrouiller(&chemin)?;
    if recu != taille || calculer(&mut verrou, annule)? != attendue {
        return Err(Echec::Empreinte);
    }
    tracing::info!(version = %p.version, octets = taille, "installateur téléchargé et vérifié");
    Ok(Paquet { verrou, dossier })
}

fn calculer(f: &mut File, annule: &Annule) -> Result<[u8; 32], Echec> {
    let mut h = Sha256::new();
    let mut t = vec![0u8; 1 << 20];
    loop {
        annule.verifier()?;
        match f.read(&mut t)? {
            0 => return Ok(h.finalize().into()),
            n => h.update(&t[..n]),
        }
    }
}

fn place_libre(d: &Path) -> Option<u64> {
    let mut n = 0u64;
    // SAFETY : chaîne valide, u64 local.
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(d), Some(&mut n), None, None) }.ok()?;
    Some(n)
}

/// Supprime ce qu'une mise à jour précédente a laissé (le relais ne peut pas effacer sa propre
/// copie). Un dossier encore utilisé ne se renomme pas : il est laissé entier. `avant` : ce qui a été
/// créé depuis est la mise à jour en cours.
pub fn nettoyer(avant: SystemTime) {
    let eleve = crate::win::foreground::current_process_elevated();
    if let Ok(r) = racine(eleve) {
        nettoyer_dans(&r, avant);
    }
}

fn nettoyer_dans(racine: &Path, avant: SystemTime) {
    let Ok(l) = std::fs::read_dir(racine) else { return };
    for e in l.flatten() {
        let nom = e.file_name();
        let Some(nom) = nom.to_str().filter(|n| n.starts_with(PREFIXE)) else { continue };
        if !e.metadata().is_ok_and(|m| m.is_dir() && m.created().is_ok_and(|c| c < avant)) {
            continue;
        }
        let vieux = racine.join(format!("{}.vieux", nom.trim_end_matches(".vieux")));
        if e.path() == vieux || std::fs::rename(e.path(), &vieux).is_ok() {
            match std::fs::remove_dir_all(&vieux) {
                Ok(()) => tracing::info!("fichiers d'une mise à jour précédente supprimés"),
                Err(x) => tracing::warn!("fichiers d'une mise à jour précédente : {x}"),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::reseau::tests::{ok, serveur, vide};
    use super::*;

    pub(crate) struct Banc(pub PathBuf);
    impl Banc {
        pub(crate) fn nouveau(nom: &str) -> Self {
            let d = std::env::temp_dir().join(format!("sooavoice-essai-maj-{nom}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn contenu(&self) -> usize {
            std::fs::read_dir(&self.0).unwrap().count()
        }
    }
    impl Drop for Banc {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn hexa(d: &[u8]) -> String {
        Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Sert `corps`, avec l'empreinte de `annonce`.
    fn essayer(b: &Banc, corps: &'static [u8], annonce: &'static [u8], taille: u64, annule: &Annule) -> Result<Paquet, Echec> {
        let p = Publication::essai("9.2.0", Some(taille));
        let nom = p.nom();
        let s = serveur(move |_, chemin| if chemin.ends_with(".sha256") { ok(format!("{}  {nom}\n", hexa(annonce)).as_bytes()) } else { ok(corps) });
        telecharger_dans(Dossier::dans(&b.0, false).unwrap(), &Reseau::vers_ce_pc(s.port), &p, annule, &|_| ())
    }

    #[test]
    fn fichier_verifie_et_verrouille() {
        let b = Banc::nouveau("verrou");
        let p = essayer(&b, b"MZ installateur", b"MZ installateur", 15, &Annule::default()).unwrap();
        let f = p.installateur();
        assert_eq!(std::fs::read(&f).unwrap(), b"MZ installateur");
        assert!(OpenOptions::new().write(true).open(&f).is_err(), "écriture");
        assert!(std::fs::rename(&f, f.with_extension("bak")).is_err(), "renommage");
        assert!(std::fs::remove_file(&f).is_err(), "suppression");
        assert!(std::fs::rename(p.dossier.chemin(), b.0.join("ailleurs")).is_err(), "dossier déplacé");
        // Le relais prend son propre verrou pendant que celui-ci tient encore.
        assert!(verrouiller(&f).is_ok());
        drop(p);
        assert_eq!(b.contenu(), 0, "tout est supprimé");
    }

    #[test]
    fn verrou_refuse_si_quelqu_un_ecrit() {
        let b = Banc::nouveau("ecrit");
        let f = b.0.join("a");
        let _ecrivain = File::create(&f).unwrap();
        assert!(verrouiller(&f).is_err());
    }

    #[test]
    fn fichier_faux_supprime() {
        let b = Banc::nouveau("faux");
        let non = Annule::default();
        assert_eq!(essayer(&b, b"MZ piege", b"MZ bon...", 8, &non).unwrap_err(), Echec::Empreinte);
        assert_eq!(essayer(&b, b"MZ bon", b"MZ bon", 9, &non).unwrap_err(), Echec::Empreinte, "plus court qu'annoncé");
        assert_eq!(essayer(&b, b"MZ bon", b"MZ bon", 3, &non).unwrap_err(), Echec::Empreinte, "plus long qu'annoncé");
        assert_eq!(essayer(&b, b"MZ bon", b"MZ bon", u64::MAX, &non).unwrap_err(), Echec::DisquePlein);
        let oui = Annule::default();
        oui.demander();
        assert_eq!(essayer(&b, b"MZ bon", b"MZ bon", 6, &oui).unwrap_err(), Echec::Annule);
        assert_eq!(b.contenu(), 0, "rien ne reste");
    }

    /// Réglage éteint (ou « Annuler ») pendant la première lecture : même sa redirection n'est pas suivie.
    #[test]
    fn annule_pendant_l_empreinte_plus_aucune_requete() {
        let b = Banc::nouveau("eteint");
        let (p, annule) = (Publication::essai("9.2.0", Some(4)), Annule::default());
        let a = annule.clone();
        let s = serveur(move |_, _| {
            a.demander();
            vide(302, "Location: https://release-assets.githubusercontent.com/x?sig=1\r\n")
        });
        let e = telecharger_dans(Dossier::dans(&b.0, false).unwrap(), &Reseau::vers_ce_pc(s.port), &p, &annule, &|_| ()).unwrap_err();
        assert_eq!((e, s.demandes.lock().unwrap().len()), (Echec::Annule, 1));
    }

    #[test]
    fn sans_empreinte_rien_n_est_telecharge() {
        let b = Banc::nouveau("sans");
        for r in [vide(404, ""), ok(b"<html>"), ok(&[b'a'; 5000])] {
            let s = serveur(move |_, _| r.clone());
            let p = Publication::essai("9.2.0", Some(4));
            let e = telecharger_dans(Dossier::dans(&b.0, false).unwrap(), &Reseau::vers_ce_pc(s.port), &p, &Annule::default(), &|_| ()).unwrap_err();
            assert!(matches!(e, Echec::Serveur(404) | Echec::Illisible), "{e:?}");
            assert_eq!(s.demandes.lock().unwrap().len(), 1, "l'installateur n'est pas demandé");
        }
        assert_eq!(b.contenu(), 0);
    }

    /// Un dossier déjà là (posé par un autre programme) n'est jamais repris.
    #[test]
    fn dossier_existant_jamais_repris() {
        let b = Banc::nouveau("existe");
        let d = b.0.join("x");
        creer(&d, false).unwrap();
        assert_eq!(creer(&d, false).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    }

    /// En administrateur : les droits hérités du parent sont coupés. (Ne se crée qu'en administrateur.)
    #[test]
    fn dossier_reserve_aux_administrateurs() {
        let b = Banc::nouveau("reserve");
        let d = b.0.join("x");
        if !crate::win::foreground::current_process_elevated() {
            assert!(creer(&d, true).is_err(), "un programme normal ne peut pas donner un dossier aux administrateurs");
            assert!(!d.exists());
            return;
        }
        creer(&d, true).unwrap();
        let acl = std::process::Command::new("icacls.exe").arg(&d).output().unwrap();
        let acl = String::from_utf8_lossy(&acl.stdout).into_owned();
        assert_eq!(acl.matches("(F)").count(), 2, "{acl}");
        assert!(!acl.contains("(I)"), "rien d'hérité : {acl}");
        std::fs::remove_dir(&d).unwrap();
    }

    #[test]
    fn restes_supprimes_sauf_ceux_en_usage() {
        let b = Banc::nouveau("restes");
        let (vieux, actif) = (b.0.join(format!("{PREFIXE}1")), b.0.join(format!("{PREFIXE}2")));
        let autre = b.0.join("autre");
        for d in [&vieux, &actif, &autre] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("a"), "a").unwrap();
            std::fs::write(d.join("b"), "b").unwrap();
        }
        let v = verrouiller(&actif.join("b")).unwrap();
        nettoyer_dans(&b.0, SystemTime::UNIX_EPOCH);
        assert!(vieux.exists(), "plus récent que ce démarrage");
        nettoyer_dans(&b.0, SystemTime::now());
        assert!(!vieux.exists() && autre.exists());
        assert!(actif.join("a").exists() && actif.join("b").exists(), "un dossier en usage reste entier");
        drop(v);
        nettoyer_dans(&b.0, SystemTime::now());
        assert!(!actif.exists());
    }
}
