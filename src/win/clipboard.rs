//! Presse-papiers : sauvegarde fidèle (formats HGLOBAL), restauration conditionnelle,
//! écriture de texte exclue de l'historique Win+V et de la synchro cloud.
//!
//! Implémenté directement sur l'API Win32 (crate `windows`) : on a besoin de tous les formats
//! bruts pour la restauration, et de quelques formats enregistrés pour l'exclusion.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
    RegisterClassExW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROYCLIPBOARD, WM_RENDERALLFORMATS,
    WM_RENDERFORMAT, WNDCLASSEXW,
};
use windows::core::w;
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

impl Drop for ClipboardBackup {
    /// Le contenu sauvegardé peut être confidentiel (mot de passe copié) : effacé de la mémoire.
    fn drop(&mut self) {
        for (_, data) in &mut self.items {
            for b in data.iter_mut() {
                // SAFETY : écriture dans un tampon possédé ; volatile pour ne pas être optimisée.
                unsafe { std::ptr::write_volatile(b, 0) };
            }
        }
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
        Self::with_owner(None)
    }

    /// Ouverture avec une fenêtre propriétaire (nécessaire au rendu différé).
    fn with_owner(owner: Option<HWND>) -> Result<Self> {
        let mut last = None;
        for _ in 0..50 {
            // SAFETY : refermé au Drop.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => return Ok(Open),
                Err(e) => last = Some(e),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(anyhow!("presse-papiers occupé par une autre application ({})", last.map(|e| e.message()).unwrap_or_default()))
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
        // Pas de formats de confidentialité ajoutés : le contenu rendu est identique à l'original
        // (s'ils y étaient, ils font partie de la sauvegarde et sont restaurés avec le reste).
    }
    Ok(true)
}

/// Écrit du texte, exclu de l'historique Win+V ; renvoie le numéro de séquence obtenu.
pub fn set_text_private(text: &str) -> Result<u32> {
    let bytes = utf16_bytes(text);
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

fn utf16_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect()
}

// ------------------------------------------------------------------ rendu différé (collage)

thread_local! {
    /// Fenêtre propriétaire (HWND_MESSAGE) du thread qui colle, créée à la première utilisation.
    static OWNER: Cell<isize> = const { Cell::new(0) };
    /// Texte proposé, rendu à la demande de la cible (UTF-16 LE terminé par zéro).
    static PENDING: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    /// Vrai après Ctrl+V : seule une lecture postérieure compte comme preuve.
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static RENDERED: Cell<bool> = const { Cell::new(false) };
}

fn owner_window() -> Result<HWND> {
    let h = OWNER.with(|o| o.get());
    if h != 0 {
        return Ok(HWND(h as *mut core::ffi::c_void));
    }
    // SAFETY : classe enregistrée une fois par processus (échec sans gravité ensuite) ; la fenêtre
    // vit jusqu'à la fin du thread (détruite par Windows, WM_RENDERALLFORMATS rend alors le texte).
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(owner_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("SooavoiceClipOwner"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SooavoiceClipOwner"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        )?;
        OWNER.with(|o| o.set(hwnd.0 as isize));
        Ok(hwnd)
    }
}

unsafe extern "system" fn owner_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Une application lit le texte : le presse-papiers est déjà ouvert par elle.
        WM_RENDERFORMAT => {
            if wparam.0 as u32 == CF_UNICODETEXT {
                let data = PENDING.with(|p| p.borrow().clone());
                if let Some(d) = data {
                    // SAFETY : rendu demandé par Windows, presse-papiers ouvert par le demandeur.
                    let _ = unsafe { put(CF_UNICODETEXT, &d) };
                    if ARMED.with(|a| a.get()) {
                        RENDERED.with(|r| r.set(true));
                    }
                }
            }
            LRESULT(0)
        }
        // Fenêtre détruite alors qu'on est encore propriétaire : on rend tout.
        WM_RENDERALLFORMATS => {
            let data = PENDING.with(|p| p.borrow().clone());
            if let (Some(d), Ok(_open)) = (data, Open::with_owner(Some(hwnd))) {
                // SAFETY : presse-papiers ouvert ci-dessus.
                unsafe {
                    if GetClipboardOwner().ok() == Some(hwnd) {
                        let _ = put(CF_UNICODETEXT, &d);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROYCLIPBOARD => {
            PENDING.with(|p| {
                if let Some(mut v) = p.borrow_mut().take() {
                    v.iter_mut().for_each(|b| *b = 0);
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Pompe les messages du thread (WM_RENDERFORMAT est envoyé à la fenêtre propriétaire).
fn pump() {
    let mut msg = MSG::default();
    // SAFETY : boucle de messages locale au thread.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Texte proposé en rendu différé : on sait quand une application le lit vraiment.
/// À utiliser sur un seul thread (fenêtre propriétaire propre au thread).
pub struct DelayedText {
    hwnd: HWND,
}

impl DelayedText {
    /// Vide le presse-papiers et y annonce `text` (rendu à la demande), exclu de l'historique Win+V.
    pub fn offer(text: &str) -> Result<Self> {
        let hwnd = owner_window()?;
        PENDING.with(|p| *p.borrow_mut() = Some(utf16_bytes(text)));
        ARMED.with(|a| a.set(false));
        RENDERED.with(|r| r.set(false));
        let _open = Open::with_owner(Some(hwnd))?;
        // SAFETY : presse-papiers ouvert avec notre fenêtre : elle devient propriétaire.
        unsafe {
            EmptyClipboard().context("EmptyClipboard")?;
            // Handle nul = rendu différé (WM_RENDERFORMAT).
            let _ = SetClipboardData(CF_UNICODETEXT, None);
            put_privacy_formats();
        }
        Ok(Self { hwnd })
    }

    /// À appeler juste avant Ctrl+V : seules les lectures suivantes valent preuve.
    pub fn arm(&self) {
        ARMED.with(|a| a.set(true));
    }

    /// Pompe les messages jusqu'à la lecture du texte par une application, ou `deadline`.
    pub fn wait_rendered(&self, deadline: Instant) -> bool {
        loop {
            pump();
            if RENDERED.with(|r| r.get()) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Pompe les messages pendant `d` (lectures supplémentaires de la cible).
    pub fn pump_for(&self, d: Duration) {
        let end = Instant::now() + d;
        while Instant::now() < end {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        pump();
    }

    /// Rend le texte tout de suite (aucune lecture confirmée) pour qu'il reste collable plus tard
    /// sans dépendre de ce thread. Vrai si le texte est bien dans le presse-papiers.
    pub fn render_now(&self) -> bool {
        pump();
        if RENDERED.with(|r| r.get()) {
            return true;
        }
        let Some(data) = PENDING.with(|p| p.borrow().clone()) else {
            return false; // quelqu'un a remplacé le contenu entre-temps
        };
        let Ok(_open) = Open::with_owner(Some(self.hwnd)) else {
            return false;
        };
        // SAFETY : presse-papiers ouvert.
        unsafe {
            if GetClipboardOwner().ok() != Some(self.hwnd) {
                return false;
            }
            put(CF_UNICODETEXT, &data).is_ok()
        }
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
