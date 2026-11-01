//! Presse-papiers : sauvegarde fidèle (formats HGLOBAL), restauration conditionnelle,
//! écriture de texte exclue de l'historique Win+V et de la synchro cloud.
//!
//! Implémenté directement sur l'API Win32 (crate `windows`) : on a besoin de tous les formats
//! bruts pour la restauration, et de quelques formats enregistrés pour l'exclusion.

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::core::PCWSTR;

/// CF_UNICODETEXT (winuser.h).
const CF_UNICODETEXT: u32 = 13;
/// Taille maximale sauvegardée, tous formats confondus.
const MAX_BACKUP_BYTES: usize = 64 * 1024 * 1024;

/// Contenu sauvegardé (formats HGLOBAL) + numéro de séquence au moment de la sauvegarde.
pub struct ClipboardBackup {
    items: Vec<(u32, Vec<u8>)>,
    seq: u32,
    /// Vrai si des formats ont été ignorés (GDI, trop gros, illisibles).
    partial: bool,
}

impl ClipboardBackup {
    pub fn seq(&self) -> u32 {
        self.seq
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn is_partial(&self) -> bool {
        self.partial
    }
    pub fn formats(&self) -> Vec<u32> {
        self.items.iter().map(|(f, _)| *f).collect()
    }
}

impl std::fmt::Debug for ClipboardBackup {
    // Jamais le contenu (il peut être confidentiel) : seulement formats et tailles.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardBackup")
            .field("formats", &self.items.iter().map(|(k, v)| (*k, v.len())).collect::<Vec<_>>())
            .field("seq", &self.seq)
            .field("partial", &self.partial)
            .finish()
    }
}

/// Presse-papiers ouvert ; fermé au Drop.
struct Open;

impl Open {
    /// Une autre appli peut le tenir ouvert quelques ms : on réessaie pendant ~500 ms.
    fn new() -> Result<Self> {
        let mut last = None;
        for _ in 0..50 {
            // SAFETY : pas de fenêtre propriétaire ; refermé au Drop.
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Open),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(anyhow!("presse-papiers occupé par une autre application : {:?}", last))
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY : ouvert par `Open::new`.
        let _ = unsafe { CloseClipboard() };
    }
}

/// Formats dont le handle n'est pas un HGLOBAL (objets GDI, formats privés / affichés par le
/// propriétaire) : impossibles à copier tels quels. `CF_DIB` couvre les images.
pub(crate) fn is_unsupported_format(fmt: u32) -> bool {
    matches!(
        fmt,
        2      // CF_BITMAP
        | 3    // CF_METAFILEPICT
        | 9    // CF_PALETTE
        | 14   // CF_ENHMETAFILE
        | 0x80 // CF_OWNERDISPLAY
        | 0x81 // CF_DSPTEXT
        | 0x82 // CF_DSPBITMAP
        | 0x83 // CF_DSPMETAFILEPICT
        | 0x8E // CF_DSPENHMETAFILE
    ) || (0x0200..=0x03FF).contains(&fmt) // CF_PRIVATEFIRST..CF_GDIOBJLAST
}

/// Copie le contenu d'un HGLOBAL.
unsafe fn read_hglobal(h: HGLOBAL) -> Option<Vec<u8>> {
    // SAFETY : verrouillé puis déverrouillé ; on ne lit que `GlobalSize` octets.
    unsafe {
        let size = GlobalSize(h);
        let ptr = GlobalLock(h) as *const u8;
        if ptr.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(h);
        Some(v)
    }
}

/// Place `data` dans le presse-papiers (déjà ouvert) au format `fmt`.
unsafe fn put(fmt: u32, data: &[u8]) -> Result<()> {
    // SAFETY : bloc alloué de la bonne taille ; en cas d'échec de SetClipboardData on le libère,
    // sinon le système en devient propriétaire.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)).context("GlobalAlloc")?;
        let ptr = GlobalLock(h) as *mut u8;
        if ptr.is_null() {
            let _ = GlobalFree(Some(h));
            return Err(anyhow!("GlobalLock a échoué"));
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        let _ = GlobalUnlock(h);
        if let Err(e) = SetClipboardData(fmt, Some(HANDLE(h.0))) {
            let _ = GlobalFree(Some(h));
            return Err(anyhow!("SetClipboardData({fmt}) : {e}"));
        }
        Ok(())
    }
}

fn register(name: &str) -> u32 {
    let w = super::wide(name);
    // SAFETY : chaîne terminée par zéro, vivante pendant l'appel.
    unsafe { RegisterClipboardFormatW(PCWSTR(w.as_ptr())) }
}

/// Ajoute les formats qui demandent à l'historique Win+V, à la synchro cloud et aux
/// gestionnaires de presse-papiers d'ignorer ce contenu. Presse-papiers déjà ouvert.
unsafe fn put_privacy_formats() {
    let zero = 0u32.to_le_bytes();
    for (name, data) in [
        ("ExcludeClipboardContentFromMonitorProcessing", &zero[..]),
        ("CanIncludeInClipboardHistory", &zero[..]),
        ("CanUploadToCloudClipboard", &zero[..]),
    ] {
        let fmt = register(name);
        if fmt != 0 {
            // SAFETY : presse-papiers ouvert par l'appelant.
            let _ = unsafe { put(fmt, data) };
        }
    }
}

pub fn sequence_number() -> u32 {
    // SAFETY : sans effet de bord.
    unsafe { GetClipboardSequenceNumber() }
}

pub fn backup() -> Result<ClipboardBackup> {
    let _open = Open::new()?;
    let seq = sequence_number();
    let mut items = Vec::new();
    let mut total = 0usize;
    let mut partial = false;
    let mut fmt = 0u32;
    loop {
        // SAFETY : presse-papiers ouvert.
        fmt = unsafe { EnumClipboardFormats(fmt) };
        if fmt == 0 {
            break;
        }
        if is_unsupported_format(fmt) {
            partial = true;
            continue;
        }
        // SAFETY : presse-papiers ouvert ; le handle appartient au système, on ne fait que lire.
        let data = unsafe {
            match GetClipboardData(fmt) {
                Ok(h) if !h.is_invalid() => read_hglobal(HGLOBAL(h.0)),
                _ => None,
            }
        };
        match data {
            Some(d) if total + d.len() <= MAX_BACKUP_BYTES => {
                total += d.len();
                items.push((fmt, d));
            }
            _ => partial = true,
        }
    }
    Ok(ClipboardBackup { items, seq, partial })
}

/// Restaure si personne n'a écrit depuis `written_seq` (sinon ne touche à rien et renvoie Ok(false)).
pub fn restore(backup: ClipboardBackup, written_seq: Option<u32>) -> Result<bool> {
    if let Some(s) = written_seq {
        if sequence_number() != s {
            return Ok(false);
        }
    }
    let _open = Open::new()?;
    // Revérification sous verrou : une autre appli a pu écrire entre-temps.
    if let Some(s) = written_seq {
        if sequence_number() != s {
            return Ok(false);
        }
    }
    // SAFETY : presse-papiers ouvert.
    unsafe {
        EmptyClipboard().context("EmptyClipboard")?;
        for (fmt, data) in &backup.items {
            // Un format refusé n'empêche pas de restaurer les autres.
            let _ = put(*fmt, data);
        }
        if !backup.items.is_empty() {
            // Le contenu d'origine est déjà dans l'historique Win+V : pas de doublon.
            put_privacy_formats();
        }
    }
    Ok(true)
}

/// Écrit du texte, exclu de l'historique Win+V ; renvoie le numéro de séquence obtenu.
pub fn set_text_private(text: &str) -> Result<u32> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    {
        let _open = Open::new()?;
        // SAFETY : presse-papiers ouvert.
        unsafe {
            EmptyClipboard().context("EmptyClipboard")?;
            put(CF_UNICODETEXT, &bytes)?;
            put_privacy_formats();
        }
    }
    // Lu après fermeture : c'est la valeur que verra `restore`.
    Ok(sequence_number())
}

pub fn get_text() -> Result<Option<String>> {
    let _open = Open::new()?;
    // SAFETY : presse-papiers ouvert ; lecture bornée par GlobalSize.
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return Ok(None);
        }
        let h = match GetClipboardData(CF_UNICODETEXT) {
            Ok(h) if !h.is_invalid() => h,
            _ => return Ok(None),
        };
        let Some(bytes) = read_hglobal(HGLOBAL(h.0)) else {
            return Ok(None);
        };
        Ok(Some(utf16le_to_string(&bytes)))
    }
}

/// Octets UTF-16 LE (éventuellement terminés par zéro) → String.
pub(crate) fn utf16le_to_string(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_gdi_ignores() {
        assert!(is_unsupported_format(2));
        assert!(is_unsupported_format(14));
        assert!(is_unsupported_format(0x0250));
        assert!(!is_unsupported_format(CF_UNICODETEXT));
        assert!(!is_unsupported_format(8)); // CF_DIB
        assert!(!is_unsupported_format(0xC123)); // format enregistré (HTML, RTF…)
    }

    #[test]
    fn decodage_utf16() {
        let b: Vec<u8> = "l’été 😀\0reste".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(utf16le_to_string(&b), "l’été 😀");
    }

    /// Modifie réellement le presse-papiers de la session courante (puis le restaure) :
    /// lancé seulement à la demande (`cargo test -- --ignored clipboard`).
    #[test]
    #[ignore]
    fn aller_retour_reel() {
        // Lancé depuis WSL (session 0), le presse-papiers est celui de la session 0, distinct de
        // celui de l'utilisateur : c'est la façon sûre de le lancer.
        let original = backup().unwrap();
        let saved = backup().unwrap();
        let seq = set_text_private("Sooavoice : test « presse-papiers » l’été").unwrap();
        assert_eq!(get_text().unwrap().as_deref(), Some("Sooavoice : test « presse-papiers » l’été"));
        assert!(restore(saved, Some(seq)).unwrap());
        // Restauration refusée si quelqu'un a écrit depuis notre écriture.
        let saved2 = backup().unwrap();
        let seq2 = set_text_private("a").unwrap();
        let _ = set_text_private("b").unwrap();
        let refused = restore(saved2, Some(seq2)).unwrap();
        // Dans tous les cas, on rend à l'utilisateur son presse-papiers d'origine.
        assert!(restore(original, None).unwrap());
        assert!(!refused);
    }
}
