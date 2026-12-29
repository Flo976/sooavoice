//! Petit fichier .zip écrit à la main : quelques textes, compressés (deflate), noms en ASCII.

use std::io::Write;

/// Le contenu d'un .zip. `date` : celle des fichiers.
pub fn ecrire(fichiers: &[(&str, &[u8])], date: chrono::NaiveDateTime) -> std::io::Result<Vec<u8>> {
    use chrono::{Datelike, Timelike};
    let heure = (date.hour() << 11 | date.minute() << 5 | date.second() / 2) as u16;
    let jour = (((date.year().clamp(1980, 2107) - 1980) as u32) << 9 | date.month() << 5 | date.day()) as u16;
    let mut z = Vec::new();
    let mut index = Vec::new();
    for (nom, contenu) in fichiers {
        let mut c = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        c.write_all(contenu)?;
        let donnees = c.finish()?;
        let mut crc = crc32fast::Hasher::new();
        crc.update(contenu);
        let ou = z.len() as u32;
        // Commun à l'en-tête du fichier et à l'index : version 2.0, noms en UTF-8, deflate.
        let mut commun = Vec::new();
        for v in [20, 0x0800, 8, heure, jour] {
            commun.extend(v.to_le_bytes());
        }
        for v in [crc.finalize(), donnees.len() as u32, contenu.len() as u32] {
            commun.extend(v.to_le_bytes());
        }
        commun.extend((nom.len() as u16).to_le_bytes());
        commun.extend(0u16.to_le_bytes());
        z.extend(b"PK\x03\x04");
        z.extend(&commun);
        z.extend(nom.as_bytes());
        z.extend(&donnees);
        index.extend(b"PK\x01\x02");
        index.extend(20u16.to_le_bytes());
        index.extend(&commun);
        // Commentaire, disque, attributs internes puis externes : rien.
        index.extend([0; 10]);
        index.extend(ou.to_le_bytes());
        index.extend(nom.as_bytes());
    }
    let (debut, n) = (z.len() as u32, fichiers.len() as u16);
    z.extend(&index);
    z.extend(b"PK\x05\x06\0\0\0\0");
    z.extend(n.to_le_bytes());
    z.extend(n.to_le_bytes());
    z.extend((index.len() as u32).to_le_bytes());
    z.extend(debut.to_le_bytes());
    z.extend(0u16.to_le_bytes());
    Ok(z)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Read;

    /// Relit un .zip par son index : nom et contenu de chaque fichier, sommes de contrôle vérifiées.
    pub fn relire(z: &[u8]) -> Vec<(String, Vec<u8>)> {
        let u16_a = |i: usize| u16::from_le_bytes([z[i], z[i + 1]]) as usize;
        let u32_a = |i: usize| u32::from_le_bytes([z[i], z[i + 1], z[i + 2], z[i + 3]]) as usize;
        let fin = z.len() - 22;
        assert_eq!(&z[fin..fin + 4], b"PK\x05\x06");
        let mut i = u32_a(fin + 16);
        let mut l = Vec::new();
        for _ in 0..u16_a(fin + 10) {
            assert_eq!(&z[i..i + 4], b"PK\x01\x02");
            let (crc, compresse, taille, nom, ou) = (u32_a(i + 16), u32_a(i + 20), u32_a(i + 24), u16_a(i + 28), u32_a(i + 42));
            let n = String::from_utf8(z[i + 46..i + 46 + nom].to_vec()).unwrap();
            assert_eq!(&z[ou..ou + 4], b"PK\x03\x04");
            assert_eq!(&z[ou + 30..ou + 30 + nom], n.as_bytes());
            let d = ou + 30 + u16_a(ou + 26) + u16_a(ou + 28);
            let mut c = Vec::new();
            flate2::read::DeflateDecoder::new(&z[d..d + compresse]).read_to_end(&mut c).unwrap();
            let mut h = crc32fast::Hasher::new();
            h.update(&c);
            assert_eq!((h.finalize() as usize, c.len()), (crc, taille));
            l.push((n, c));
            i += 46 + nom;
        }
        l
    }

    #[test]
    fn zip_relu() {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap().and_hms_opt(18, 30, 12).unwrap();
        let long = "Journal, ligne répétée.\n".repeat(5000);
        let z = ecrire(&[("rapport.txt", long.as_bytes()), ("vide.txt", b"")], date).unwrap();
        assert!(z.len() < 5000);
        assert_eq!(relire(&z), [("rapport.txt".to_string(), long.into_bytes()), ("vide.txt".to_string(), Vec::new())]);
    }

    /// Windows sait l'ouvrir (Expand-Archive).
    #[test]
    #[ignore = "lance PowerShell"]
    fn zip_ouvert_par_windows() {
        let d = std::env::temp_dir().join(format!("sooavoice-rapport-zip-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap().and_hms_opt(18, 30, 12).unwrap();
        std::fs::write(d.join("a.zip"), ecrire(&[("rapport.txt", "é, ligne\n".repeat(99).as_bytes()), ("b.txt", b"b")], date).unwrap()).unwrap();
        let ordre = format!("$ErrorActionPreference='Stop'; Expand-Archive -LiteralPath '{0}\\a.zip' -DestinationPath '{0}\\sortie'", d.display());
        let r = std::process::Command::new("powershell.exe").args(["-NoProfile", "-Command", &ordre]).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(std::fs::read_to_string(d.join("sortie/rapport.txt")).unwrap(), "é, ligne\n".repeat(99));
        assert_eq!(std::fs::read_to_string(d.join("sortie/b.txt")).unwrap(), "b");
        let _ = std::fs::remove_dir_all(&d);
    }
}
