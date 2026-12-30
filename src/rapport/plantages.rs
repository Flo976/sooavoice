//! Plantages récents, lus dans les minidumps que Windows garde (`%LOCALAPPDATA%\CrashDumps`).
//!
//! Ces fichiers contiennent la mémoire du programme, donc du texte dicté : ils ne sont jamais joints ni
//! recopiés. On n'y lit que la date, le code et l'adresse de l'erreur, la liste des modules, et la pile du
//! fil fautif, dont ne sortent que les valeurs qui tombent dans un module, écrites « module+décalage ».
//! Tout est lu par petits morceaux bornés : un fichier abîmé donne une erreur, jamais une panique.

use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Rien à montrer.
const AUCUN: &str = if cfg!(windows) {
    "Aucun plantage gardé par Windows depuis 30 jours."
} else if cfg!(target_os = "macos") {
    "Aucun plantage n'est lu ici : macOS les garde dans l'application Console, « Rapports de plantage »."
} else {
    "Aucun plantage n'est gardé ici : une relance après un arrêt brutal se voit dans le journal."
};
/// Plantages montrés, les plus récents.
const MAX: usize = 5;
const AGE_MAX: Duration = Duration::from_secs(30 * 24 * 3600);
const PILE_MAX: usize = 256 * 1024;
/// Adresses gardées, de Sooavoice puis des autres modules. Comptées à part : après une panique, Windows
/// remplit d'abord la pile, et cacherait les appels de Sooavoice qui l'ont causée.
const APPELS_SOOAVOICE: usize = 120;
const APPELS_AUTRES: usize = 80;
const MODULES_MAX: u32 = 2048;
const FILS_MAX: u32 = 4096;
const FLUX_MAX: u32 = 256;
const PLAGES_MAX: u64 = 200_000;

/// Modules nommés hors du dossier de Windows : ceux de Sooavoice et des pilotes graphiques.
const CONNUS: &[&str] = &[
    "sooavoice.exe", "sherpa-onnx-c-api.dll", "sherpa-onnx-cxx-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll",
    "cudart64_13.dll", "cublas64_13.dll", "cublaslt64_13.dll", "directml.dll", "webview2loader.dll", "embeddedbrowserwebview.dll",
];

struct Module {
    base: u64,
    taille: u32,
    date: u32,
    version: (u32, u32),
    nom: String,
}

pub struct Plantage {
    date: u32,
    code: u32,
    /// Précision du code : raison d'un arrêt immédiat, ou lecture et écriture interdites.
    detail: String,
    principal: bool,
    /// Version, date de compilation et taille de sooavoice.exe : retrouvent les noms des fonctions.
    exe: String,
    adresse: String,
    pile: Vec<String>,
}

fn abime() -> Error {
    Error::new(ErrorKind::InvalidData, "minidump abîmé")
}

struct Lecteur<R> {
    r: R,
    taille: u64,
}

impl<R: Read + Seek> Lecteur<R> {
    fn nouveau(mut r: R) -> Result<Self> {
        let taille = r.seek(SeekFrom::End(0))?;
        Ok(Self { r, taille })
    }
    fn lire(&mut self, ou: u64, n: usize) -> Result<Vec<u8>> {
        if ou.checked_add(n as u64).is_none_or(|fin| fin > self.taille) {
            return Err(abime());
        }
        self.r.seek(SeekFrom::Start(ou))?;
        let mut b = vec![0; n];
        self.r.read_exact(&mut b)?;
        Ok(b)
    }
    fn u32(&mut self, ou: u64) -> Result<u32> {
        Ok(u32_a(&self.lire(ou, 4)?, 0))
    }
    /// Chaîne UTF-16 précédée de sa longueur en octets.
    fn chaine(&mut self, ou: u64) -> Result<String> {
        let n = self.u32(ou)?.min(1024) as usize & !1;
        let b = self.lire(ou + 4, n)?;
        Ok(String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()))
    }
}

/// `b` a la taille voulue : elle vient d'être demandée à [`Lecteur::lire`].
fn u32_a(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn u64_a(b: &[u8], i: usize) -> u64 {
    u32_a(b, i) as u64 | (u32_a(b, i + 4) as u64) << 32
}

/// Nom d'un module, s'il ne peut rien dire de la personne : du système, ou connu.
fn nom_de_module(chemin: &str) -> String {
    let bas = chemin.to_lowercase();
    let nom = bas.rsplit(['\\', '/']).next().unwrap_or("");
    // Fichiers du système seulement : ni un dossier « Windows » de l'utilisateur, ni « C:\Windows\Temp ».
    let windows = bas.get(1..).is_some_and(|r| [":\\windows\\system32\\", ":\\windows\\winsxs\\"].iter().any(|d| r.starts_with(d)));
    let propre = nom.len() <= 64 && nom.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b)) && nom.rsplit_once('.').is_some_and(|(_, x)| x.len() == 3);
    if propre && (windows || CONNUS.contains(&nom)) { nom.into() } else { "autre-module".into() }
}

/// Le début même d'un module n'est pas du code : une simple poignée, sans intérêt.
fn situer(v: u64, modules: &[Module]) -> Option<String> {
    modules.iter().find(|m| v.checked_sub(m.base).is_some_and(|d| d > 0 && d < m.taille as u64)).map(|m| format!("{}+0x{:x}", m.nom, v - m.base))
}

fn lire<R: Read + Seek>(r: R) -> Result<Plantage> {
    let mut l = Lecteur::nouveau(r)?;
    let tete = l.lire(0, 32)?;
    if &tete[..4] != b"MDMP" {
        return Err(abime());
    }
    let (n, repertoire) = (u32_a(&tete, 8).min(FLUX_MAX), u32_a(&tete, 12) as u64);
    let rep = l.lire(repertoire, 12 * n as usize)?;
    let flux = |genre: u32| rep.chunks_exact(12).find(|f| u32_a(f, 0) == genre).map(|f| u32_a(f, 8) as u64);

    // Exception (6) : fil, code, adresse, paramètres, puis où est l'état du processeur.
    let e = l.lire(flux(6).ok_or_else(abime)?, 8 + 152 + 8)?;
    let (fil, code, adresse, nb) = (u32_a(&e, 0), u32_a(&e, 8), u64_a(&e, 24), u32_a(&e, 32));
    let param = |i: usize| (i < nb as usize && i < 15).then(|| u64_a(&e, 40 + 8 * i));
    let contexte = u32_a(&e, 8 + 152 + 4) as u64;
    let rsp = u64_a(&l.lire(contexte + 0x98, 8)?, 0);
    let rip = u64_a(&l.lire(contexte + 0xf8, 8)?, 0);

    let m = flux(4).ok_or_else(abime)?;
    let n = l.u32(m)?.min(MODULES_MAX);
    let b = l.lire(m + 4, 108 * n as usize)?;
    let mut modules = Vec::new();
    let mut exe = "version inconnue".to_string();
    for o in b.chunks_exact(108) {
        // Nom illisible : le module compte quand même.
        let nom = nom_de_module(&l.chaine(u32_a(o, 20) as u64).unwrap_or_default());
        let m = Module { base: u64_a(o, 0), taille: u32_a(o, 8), date: u32_a(o, 16), version: (u32_a(o, 32), u32_a(o, 36)), nom };
        if m.nom == "sooavoice.exe" {
            let (h, b) = m.version;
            exe = format!("{}.{}.{} (compilation {:08x}, taille {:x})", h >> 16, h & 0xffff, b >> 16, m.date, m.taille);
        }
        modules.push(m);
    }

    // Fils (3) : la pile du fil fautif, ou sa plage dans la mémoire complète (9).
    let t = flux(3).ok_or_else(abime)?;
    let n = l.u32(t)?.min(FILS_MAX);
    let b = l.lire(t + 4, 48 * n as usize)?;
    let rang = b.chunks_exact(48).position(|o| u32_a(o, 0) == fil);
    let mut ou = None;
    if let Some(o) = rang.map(|i| &b[48 * i..48 * (i + 1)]) {
        let (debut, taille, rva) = (u64_a(o, 24), u32_a(o, 32) as u64, u32_a(o, 36) as u64);
        ou = plage(rsp, debut, taille, rva);
    }
    if ou.is_none()
        && let Some(m) = flux(9)
    {
        let b = l.lire(m, 16)?;
        let (n, mut rva) = (u64_a(&b, 0).min(PLAGES_MAX), u64_a(&b, 8));
        let b = l.lire(m + 16, 16 * n as usize)?;
        for o in b.chunks_exact(16) {
            let (debut, taille) = (u64_a(o, 0), u64_a(o, 8));
            ou = plage(rsp, debut, taille, rva);
            if ou.is_some() {
                break;
            }
            rva = rva.checked_add(taille).ok_or_else(abime)?;
        }
    }
    let mut pile = Vec::new();
    // Pile absente ou coupée : le reste sert quand même.
    if let Some((rva, taille)) = ou {
        let n = (taille.min(PILE_MAX as u64) & !7).min(l.taille.saturating_sub(rva) & !7) as usize;
        let b = l.lire(rva, n).unwrap_or_default();
        let (mut a_nous, mut autres) = (0, 0);
        for appel in b.chunks_exact(8).filter_map(|v| situer(u64_a(v, 0), &modules)) {
            let (n, max) = if appel.starts_with("sooavoice.exe+") { (&mut a_nous, APPELS_SOOAVOICE) } else { (&mut autres, APPELS_AUTRES) };
            if *n < max {
                *n += 1;
                pile.push(appel);
            }
        }
    }
    Ok(Plantage {
        date: u32_a(&tete, 20),
        code,
        detail: detail(code, param(0), param(1)),
        principal: rang == Some(0),
        exe,
        adresse: situer(adresse, &modules).or_else(|| situer(rip, &modules)).unwrap_or_else(|| "hors des modules".into()),
        pile,
    })
}

/// Place de `rsp` dans une plage de mémoire : où lire dans le fichier, et combien.
fn plage(rsp: u64, debut: u64, taille: u64, rva: u64) -> Option<(u64, u64)> {
    let d = rsp.checked_sub(debut).filter(|d| *d < taille)?;
    Some((rva.checked_add(d)?, taille - d))
}

fn detail(code: u32, p0: Option<u64>, p1: Option<u64>) -> String {
    match (code, p0) {
        // L'adresse visée n'est pas donnée : elle ne dirait rien de plus que « proche de zéro ».
        (0xC000_0005, Some(p)) => {
            let quoi = match p {
                0 => "lecture",
                1 => "écriture",
                8 => "exécution",
                _ => "accès",
            };
            format!("mémoire interdite, {quoi}{}", if p1.is_some_and(|a| a < 0x1_0000) { " près de zéro" } else { "" })
        }
        (0xC000_0409, Some(p)) if p < 100 => format!("arrêt immédiat, raison {p}{}", if p == 7 { " (abort)" } else { "" }),
        (0xC000_00FD, _) => "pile pleine".into(),
        (0xE06D_7363, _) => "exception C++".into(),
        _ => String::new(),
    }
}

impl Plantage {
    fn decrire(&self) -> Vec<String> {
        let date = chrono::DateTime::from_timestamp(self.date as i64, 0).map(|d| d.with_timezone(&chrono::Local).format("%d/%m/%Y à %H:%M:%S").to_string());
        let detail = if self.detail.is_empty() { String::new() } else { format!(" ({})", self.detail) };
        let mut l = vec![
            format!("Le {}", date.unwrap_or_else(|| "(date inconnue)".into())),
            format!("  code : 0x{:08X}{detail}", self.code),
            format!("  à : {}, fil {}", self.adresse, if self.principal { "principal" } else { "secondaire" }),
            format!("  sooavoice.exe {}", self.exe),
            "  pile (adresses trouvées, certaines peuvent être anciennes) :".into(),
        ];
        if self.pile.is_empty() {
            l.push("    absente".into());
        }
        l.extend(self.pile.iter().map(|a| format!("    {a}")));
        l
    }
}

/// Minidumps de sooavoice.exe, du plus récent au plus ancien.
fn fichiers(dossier: &Path, maintenant: SystemTime) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dossier) else { return Vec::new() };
    let mut l: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_name().to_str().map(str::to_lowercase).is_some_and(|n| n.starts_with("sooavoice.exe.") && n.ends_with(".dmp")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .filter(|(t, _)| maintenant.duration_since(*t).is_ok_and(|a| a < AGE_MAX) || *t > maintenant)
        .collect();
    l.sort();
    l.into_iter().rev().take(MAX).map(|(_, p)| p).collect()
}

pub fn recents(dossier: &Path) -> Vec<String> {
    let mut l = Vec::new();
    for f in fichiers(dossier, SystemTime::now()) {
        match std::fs::File::open(&f).and_then(lire) {
            Ok(p) => l.extend(p.decrire()),
            Err(_) => l.push("Un plantage dont le fichier est illisible.".into()),
        }
    }
    if l.is_empty() { vec![AUCUN.into()] } else { l }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Cursor;

    const EXE: u64 = 0x7ff6_0000_0000;
    const NTDLL: u64 = 0x7ffa_0000_0000;
    const PILE: u64 = 0x10_0000;

    /// Petit minidump inventé, avec du texte secret partout où un vrai en contient. `complet` : pile dans
    /// la mémoire complète.
    pub fn faux(complet: bool) -> Vec<u8> {
        faux_avec(complet, &[EXE + 0x99, EXE + 0x1234, EXE, 0x5345_4352_4554, NTDLL + 0x20, 0x7ffb_0000_0010, u64::MAX, EXE + 0x10_0000])
    }

    fn faux_avec(complet: bool, mots: &[u64]) -> Vec<u8> {
        let secret: Vec<u8> = "SECRET phrase dictée".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut d = vec![0u8; 32];
        let ajouter = |d: &mut Vec<u8>, b: &[u8]| {
            let ou = d.len() as u32;
            d.extend_from_slice(b);
            d.resize(d.len().next_multiple_of(8), 0);
            ou
        };
        let nom = |s: &str| {
            let u: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
            [&(u.len() as u32).to_le_bytes()[..], &u].concat()
        };
        ajouter(&mut d, &secret);
        let noms = [
            (EXE, ajouter(&mut d, &nom(r"C:\Users\Secret\Programs\Sooavoice\sooavoice.exe"))),
            (NTDLL, ajouter(&mut d, &nom(r"C:\Windows\System32\ntdll.dll"))),
            (0x7ffb_0000_0000, ajouter(&mut d, &nom(r"C:\Users\Secret\secret.dll"))),
        ];
        let mut modules = (noms.len() as u32).to_le_bytes().to_vec();
        for (base, rva) in noms {
            let mut m = vec![0u8; 108];
            m[..8].copy_from_slice(&base.to_le_bytes());
            m[8..12].copy_from_slice(&0x10_0000u32.to_le_bytes());
            m[16..20].copy_from_slice(&0x6952_a1b2u32.to_le_bytes());
            m[20..24].copy_from_slice(&rva.to_le_bytes());
            m[32..36].copy_from_slice(&0x0001_0001u32.to_le_bytes());
            m[36..40].copy_from_slice(&0x0002_0000u32.to_le_bytes());
            modules.extend(m);
        }
        let modules = ajouter(&mut d, &modules);
        let mut pile: Vec<u8> = mots.iter().flat_map(|v| v.to_le_bytes()).collect();
        pile.extend(&secret);
        pile.resize(pile.len().next_multiple_of(8), 0);
        let pile_rva = ajouter(&mut d, &pile);
        let mut contexte = vec![0u8; 0x4d0];
        // Le premier mot de la pile est au-dessous de `rsp` : déjà dépilé, il ne compte pas.
        contexte[0x98..0xa0].copy_from_slice(&(PILE + 8).to_le_bytes());
        contexte[0xf8..0x100].copy_from_slice(&(EXE + 0x500).to_le_bytes());
        let contexte = ajouter(&mut d, &contexte);
        let mut e = vec![0u8; 168];
        e[..4].copy_from_slice(&42u32.to_le_bytes());
        e[8..12].copy_from_slice(&0xC000_0005u32.to_le_bytes());
        e[24..32].copy_from_slice(&(EXE + 0x500).to_le_bytes());
        e[32..36].copy_from_slice(&2u32.to_le_bytes());
        e[48..56].copy_from_slice(&16u64.to_le_bytes());
        e[164..168].copy_from_slice(&contexte.to_le_bytes());
        let exception = ajouter(&mut d, &e);
        let mut fils = 2u32.to_le_bytes().to_vec();
        for id in [42u32, 43] {
            let mut t = vec![0u8; 48];
            t[..4].copy_from_slice(&id.to_le_bytes());
            t[24..32].copy_from_slice(&PILE.to_le_bytes());
            if !complet {
                t[32..36].copy_from_slice(&(pile.len() as u32).to_le_bytes());
                t[36..40].copy_from_slice(&pile_rva.to_le_bytes());
            }
            fils.extend(t);
        }
        let fils = ajouter(&mut d, &fils);
        let mut flux = vec![(6u32, exception), (4, modules), (3, fils)];
        if complet {
            // Une autre plage d'abord : son contenu décale celui de la pile.
            let l = [2u64, pile_rva as u64 - 8, 0x5000, 8, PILE, pile.len() as u64];
            let rva = ajouter(&mut d, &l.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>());
            flux.push((9, rva));
        }
        let rep: Vec<u8> = flux.iter().flat_map(|(g, r)| [*g, 0, *r]).flat_map(u32::to_le_bytes).collect();
        let rep = ajouter(&mut d, &rep);
        d[..4].copy_from_slice(b"MDMP");
        d[8..12].copy_from_slice(&(flux.len() as u32).to_le_bytes());
        d[12..16].copy_from_slice(&rep.to_le_bytes());
        d[20..24].copy_from_slice(&1_798_000_000u32.to_le_bytes());
        d
    }

    #[test]
    fn pile_d_un_minidump() {
        for complet in [false, true] {
            let p = lire(Cursor::new(faux(complet))).unwrap();
            let t = p.decrire().join("\n");
            assert_eq!(p.pile, ["sooavoice.exe+0x1234", "ntdll.dll+0x20", "autre-module+0x10"], "{t}");
            assert!(t.contains("code : 0xC0000005 (mémoire interdite, lecture près de zéro)"), "{t}");
            assert!(t.contains("à : sooavoice.exe+0x500, fil principal") && t.contains("sooavoice.exe 1.1.2 (compilation 6952a1b2, taille 100000)"), "{t}");
            assert!(!t.to_lowercase().contains("secret") && !t.contains("53454352"), "{t}");
        }
    }

    /// Panique dans une procédure de fenêtre : des dizaines d'adresses de Windows, puis l'appel fautif.
    #[test]
    fn appels_de_sooavoice_apres_ceux_de_windows() {
        let mut mots = vec![NTDLL + 0x20; 300];
        mots.extend(vec![EXE + 0x1234; 300]);
        let p = lire(Cursor::new(faux_avec(false, &mots))).unwrap();
        let n = |m: &str| p.pile.iter().filter(|a| a.starts_with(m)).count();
        assert_eq!((n("ntdll.dll+0x20"), n("sooavoice.exe+0x1234")), (APPELS_AUTRES, APPELS_SOOAVOICE));
    }

    /// Fichier coupé n'importe où, ou un octet changé n'importe où : jamais de panique ni de blocage.
    #[test]
    fn minidump_abime() {
        for complet in [false, true] {
            let d = faux(complet);
            for n in 0..d.len() {
                let r = lire(Cursor::new(&d[..n]));
                assert!(r.is_err() || n + 8 > d.len(), "coupé à {n} : la table des flux est à la fin");
                let mut c = d.clone();
                c[n] = 0xff;
                if let Ok(p) = lire(Cursor::new(c)) {
                    assert!(p.pile.len() <= APPELS_SOOAVOICE + APPELS_AUTRES);
                    p.decrire();
                }
            }
        }
        assert!(lire(Cursor::new(b"MDMP".repeat(100))).is_err());
        assert!(lire(Cursor::new(Vec::new())).is_err());
    }

    #[test]
    fn noms_des_modules() {
        for (chemin, nom) in [
            (r"C:\Windows\System32\KERNELBASE.dll", "kernelbase.dll"),
            (r"D:\outils\cublasLt64_13.dll", "cublaslt64_13.dll"),
            (r"C:\Users\x\Windows\secret.dll", "autre-module"),
            (r"C:\Windows\WinSxS\amd64_x\comctl32.dll", "comctl32.dll"),
            (r"C:\Windows\System32\nom prénom.dll", "autre-module"),
            (r"C:\Windows\Temp\secret.dll", "autre-module"),
            ("", "autre-module"),
            ("é", "autre-module"),
        ] {
            assert_eq!(nom_de_module(chemin), nom, "{chemin}");
        }
    }

    #[test]
    fn cinq_plus_recents_de_sooavoice() {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-dmp-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let t0 = SystemTime::now();
        for i in 0..7u64 {
            let p = d.join(format!("sooavoice.exe.{i}.dmp"));
            std::fs::write(&p, b"x").unwrap();
            let age = if i == 6 { AGE_MAX + Duration::from_secs(60) } else { Duration::from_secs(60 * i) };
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(t0 - age).unwrap();
        }
        std::fs::write(d.join("autre.exe.1.dmp"), b"x").unwrap();
        std::fs::write(d.join("sooavoice-464b.exe.1.dmp"), b"x").unwrap();
        let noms: Vec<String> = fichiers(&d, t0).iter().map(|p| p.file_name().unwrap().to_string_lossy().into()).collect();
        assert_eq!(noms, [0, 1, 2, 3, 4].map(|i| format!("sooavoice.exe.{i}.dmp")));
        assert_eq!(recents(&d).len(), 5);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(recents(&d), [AUCUN]);
    }

    /// Vrais plantages de ce PC, en lecture seule : durée et forme de la sortie.
    #[test]
    #[ignore = "lit les minidumps de ce PC"]
    fn vrais_minidumps() {
        let t = std::time::Instant::now();
        let l = recents(&PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("CrashDumps"));
        println!("{}\n{:?}", l.join("\n"), t.elapsed());
    }
}
