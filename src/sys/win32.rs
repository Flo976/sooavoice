//! Services de Windows. Code déplacé tel quel depuis les modules qui l'employaient.

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

pub mod dossiers {
    use anyhow::{Context, Result};
    use std::path::PathBuf;

    /// Dossier « itinérant » de l'utilisateur (`%APPDATA%`), repli sur `%USERPROFILE%\AppData\Roaming`.
    pub fn itinerant() -> Result<PathBuf> {
        base_dir("APPDATA", &["AppData", "Roaming"])
    }

    /// Dossier local de l'utilisateur (`%LOCALAPPDATA%`), repli sur `%USERPROFILE%\AppData\Local`.
    pub fn local() -> Result<PathBuf> {
        base_dir("LOCALAPPDATA", &["AppData", "Local"])
    }

    fn base_dir(var: &str, fallback: &[&str]) -> Result<PathBuf> {
        if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(v));
        }
        let home = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .with_context(|| format!("ni %{var}% ni %USERPROFILE% ne sont définis"))?;
        let mut p = PathBuf::from(home);
        for part in fallback {
            p.push(part);
        }
        Ok(p)
    }

    /// `%APPDATA%`, sinon le dossier courant.
    pub fn itinerant_ou_courant() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// `%LOCALAPPDATA%`, sinon le dossier courant.
    pub fn local_ou_courant() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Dossier « Documents » de l'utilisateur (suit la redirection OneDrive), repli %USERPROFILE%\Documents.
    pub fn documents() -> PathBuf {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_Documents, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
        // SAFETY : la chaîne renvoyée est libérée par CoTaskMemFree.
        unsafe {
            if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Documents, KNOWN_FOLDER_FLAG(0), None) {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const core::ffi::c_void));
                if !s.is_empty() {
                    return PathBuf::from(s);
                }
            }
        }
        std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Documents")
    }
}

pub mod fichiers {
    use anyhow::{Context, Result, bail};
    use std::io::Read;
    use std::path::Path;

    /// Fichier OneDrive qui n'est pas sur ce PC : le lire le téléchargerait.
    pub fn en_ligne(m: &std::fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        const HORS_LIGNE: u32 = 0x1000;
        const RAPPEL_A_LA_LECTURE: u32 = 0x40_0000;
        m.file_attributes() & (HORS_LIGNE | RAPPEL_A_LA_LECTURE) != 0
    }

    /// SHA-256 d'un fichier (CNG de Windows, pas de dépendance en plus).
    pub fn sha256(path: &Path) -> Result<[u8; 32]> {
        use windows::Win32::Security::Cryptography::{
            BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData,
        };
        let mut f = std::fs::File::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
        let mut h = BCRYPT_HASH_HANDLE::default();
        // SAFETY : pseudo-poignée d'algorithme (Windows 10+), objet de hachage alloué par CNG et
        // détruit avant de sortir ; les tampons vivent pendant chaque appel.
        let st = unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0) };
        if st.is_err() {
            bail!("SHA-256 indisponible (BCryptCreateHash : {:#x})", st.0);
        }
        let mut buf = vec![0u8; 1 << 20];
        let r = (|| -> Result<[u8; 32]> {
            loop {
                let n = f.read(&mut buf).with_context(|| format!("lecture de {}", path.display()))?;
                if n == 0 {
                    break;
                }
                let st = unsafe { BCryptHashData(h, &buf[..n], 0) };
                if st.is_err() {
                    bail!("BCryptHashData : {:#x}", st.0);
                }
            }
            let mut out = [0u8; 32];
            let st = unsafe { BCryptFinishHash(h, &mut out, 0) };
            if st.is_err() {
                bail!("BCryptFinishHash : {:#x}", st.0);
            }
            Ok(out)
        })();
        let _ = unsafe { BCryptDestroyHash(h) };
        r
    }
}

pub mod secret {
    use super::super::secret::Usage;
    use anyhow::Result;

    pub fn proteger(u: Usage, clair: &[u8]) -> Result<Vec<u8>> {
        match u {
            Usage::Relais => relais::protect(clair),
            Usage::Empreintes => empreintes::dpapi_protect(clair),
        }
    }

    pub fn ouvrir(u: Usage, scelle: &[u8]) -> Result<Vec<u8>> {
        match u {
            Usage::Relais => relais::unprotect(scelle),
            Usage::Empreintes => empreintes::dpapi_unprotect(scelle),
        }
    }

    mod relais {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        };

        /// Entropie supplémentaire propre à Sooavoice (un autre programme de l'utilisateur qui
        /// appellerait CryptUnprotectData sur ce blob sans la connaître échouerait).
        const ENTROPY: &[u8] = b"Sooavoice/relais/v1";

        fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
            CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
        }

        fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
            // SAFETY : tampon alloué par DPAPI (LocalAlloc), copié puis libéré.
            unsafe {
                let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
                let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
                v
            }
        }

        pub fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
            let input = blob(data);
            let entropy = blob(ENTROPY);
            let mut out = CRYPT_INTEGER_BLOB::default();
            // SAFETY : blobs valides pendant l'appel ; sortie libérée par `take`.
            unsafe {
                CryptProtectData(&input, windows::core::w!("Sooavoice relais"), Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
            }
            Ok(take(out))
        }

        pub fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
            let input = blob(data);
            let entropy = blob(ENTROPY);
            let mut out = CRYPT_INTEGER_BLOB::default();
            // SAFETY : idem.
            unsafe {
                CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
            }
            Ok(take(out))
        }
    }

    mod empreintes {
        use anyhow::{Result, anyhow};

        /// Entropie supplémentaire de DPAPI : un blob d'une autre appli ne se déchiffre pas ici.
        const DPAPI_ENTROPY: &[u8] = b"Sooavoice empreintes vocales v1";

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
    }
}

pub mod processus {
    use std::process::{Child, Command};

    /// Vrai si un processus de ce PID existe encore.
    pub fn vivant(pid: u32) -> bool {
        use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        if pid == 0 {
            return false;
        }
        // SAFETY : handle fermé avant de sortir.
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut code = 0u32;
            let alive = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
            let _ = CloseHandle(h);
            alive
        }
    }

    /// Mémoire vive libre, en Mio.
    pub fn ram_libre() -> u64 {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY : structure locale, taille renseignée.
        if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() { m.ullAvailPhys >> 20 } else { 0 }
    }

    /// Pas de console pour une sonde ou un serveur.
    pub fn sans_fenetre(cmd: &mut Command) -> &mut Command {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000) // CREATE_NO_WINDOW
    }

    /// Détaché de la console de ce processus, auquel il survit.
    pub fn detache(cmd: &mut Command) -> &mut Command {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
    }

    pub fn nom_exe(base: &str) -> String {
        format!("{base}.exe")
    }

    /// Charge une DLL (nom ou chemin complet), pour la durée du processus.
    pub fn charger_bibliotheque(nom: &str) -> windows::core::Result<()> {
        let w = crate::win::wide(nom);
        // SAFETY : nom terminé par zéro ; la DLL n'est jamais déchargée.
        unsafe { windows::Win32::System::LibraryLoader::LoadLibraryW(windows::core::PCWSTR(w.as_ptr())) }.map(|_| ())
    }

    pub fn bibliotheque_chargeable(nom: &str) -> bool {
        charger_bibliotheque(nom).is_ok()
    }

    /// Objet « job » de Windows propre à une tâche, avec `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` : quand
    /// sa dernière poignée se ferme (fin de la tâche, ou fin brutale de Sooavoice : abort de CUDA,
    /// panique, Gestionnaire des tâches), Windows tue Freefall et tout ce qu'il a lancé. Sans lui, un
    /// Freefall orphelin continuerait de cliquer et taper sans personne pour l'arrêter.
    pub struct LienEnfants(windows::Win32::Foundation::HANDLE);

    // SAFETY : une poignée de job est utilisable depuis n'importe quel thread.
    unsafe impl Send for LienEnfants {}

    impl LienEnfants {
        pub fn new() -> std::io::Result<Self> {
            use windows::Win32::System::JobObjects::{
                CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            };
            // SAFETY : job anonyme ; structure locale de la taille annoncée.
            unsafe {
                let job = Self(CreateJobObjectW(None, windows::core::PCWSTR::null()).map_err(std::io::Error::other)?);
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
                .map_err(std::io::Error::other)?;
                Ok(job)
            }
        }

        /// Place le processus dans le job (ses futurs enfants y entrent aussi).
        pub fn assign(&self, child: &Child) -> std::io::Result<()> {
            use std::os::windows::io::AsRawHandle;
            use windows::Win32::System::JobObjects::AssignProcessToJobObject;
            // SAFETY : poignées valides (job ouvert, processus vivant tenu par `child`).
            unsafe { AssignProcessToJobObject(self.0, windows::Win32::Foundation::HANDLE(child.as_raw_handle())).map_err(std::io::Error::other) }
        }

        /// Le processus est-il dans ce job ? (tests)
        #[cfg(test)]
        pub fn contient(&self, child: &Child) -> bool {
            use std::os::windows::io::AsRawHandle;
            let mut dedans = windows::core::BOOL(0);
            // SAFETY : poignées valides (job ouvert, processus tenu par `child`), sortie locale.
            let r = unsafe {
                windows::Win32::System::JobObjects::IsProcessInJob(windows::Win32::Foundation::HANDLE(child.as_raw_handle()), Some(self.0), &mut dedans)
            };
            r.is_ok() && dedans.as_bool()
        }

        /// Termine tous les processus du job (Freefall et ses enfants).
        pub fn terminate(&self) -> bool {
            // SAFETY : poignée de job ouverte.
            unsafe { windows::Win32::System::JobObjects::TerminateJobObject(self.0, 1).is_ok() }
        }
    }

    impl Drop for LienEnfants {
        fn drop(&mut self) {
            // SAFETY : poignée possédée, fermée une seule fois.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

pub mod champ {
    use crate::reecriture;
    use crate::win::foreground;

    pub fn mot_de_passe(focus: isize) -> Option<bool> {
        if edition_masquee(focus) {
            return Some(true);
        }
        focus_uia_mot_de_passe()
    }

    /// Contrôle d'édition Win32 (Edit, RichEdit, leurs dérivés) au style `ES_PASSWORD` ; ce bit n'a
    /// ce sens que pour ces classes.
    pub fn edition_masquee(hwnd: isize) -> bool {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowLongPtrW};
        const ES_PASSWORD: isize = 0x20;
        if hwnd == 0 || foreground::est_focus_de_page(hwnd) || !foreground::class_name(hwnd).to_ascii_lowercase().contains("edit") {
            return false;
        }
        // SAFETY : lecture du style d'une fenêtre (0 si elle n'existe plus).
        let style = unsafe { GetWindowLongPtrW(HWND(hwnd as *mut core::ffi::c_void), GWL_STYLE) };
        style & ES_PASSWORD != 0
    }

    /// `IsPassword` de l'élément qui a le focus selon UI Automation (lu en direct, délais bornés : une
    /// application qui ne répond pas ne retient pas la dictée). None : lecture impossible.
    fn focus_uia_mot_de_passe() -> Option<bool> {
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
        use windows::Win32::UI::Accessibility::{CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2};
        use windows::core::Interface;
        // Déclaré d'abord : libéré après les interfaces COM.
        let _com = super::Com::init();
        // SAFETY : objets COM du système, lectures sur un élément valide.
        unsafe {
            let auto: IUIAutomation = match CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) {
                Ok(a) => a,
                Err(_) => CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?,
            };
            if let Ok(a2) = auto.cast::<IUIAutomation2>() {
                let _ = a2.SetTransactionTimeout(800);
                let _ = a2.SetConnectionTimeout(800);
            }
            let el = auto.GetFocusedElement().ok()?;
            el.CurrentIsPassword().ok().map(|b| b.as_bool())
        }
    }

    /// Le champ qui a le focus selon UI Automation (délais bornés) : par TextPattern, les `n`
    /// caractères qui précèdent le curseur et s'il y a une sélection ; sinon (ou sans curseur lisible)
    /// la valeur entière par ValuePattern, comme `pilot/chatgpt.rs`. None : illisible.
    pub fn lire(n: usize) -> Option<reecriture::Champ> {
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
        use windows::Win32::UI::Accessibility::{
            CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationTextPattern, IUIAutomationValuePattern,
            TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character, UIA_TextPatternId, UIA_ValuePatternId,
        };
        use windows::core::Interface;
        // Déclaré d'abord : libéré après les interfaces COM.
        let _com = super::Com::init();
        // SAFETY : objets COM du système, lectures sur un élément valide.
        unsafe {
            let auto: IUIAutomation = match CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) {
                Ok(a) => a,
                Err(_) => CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?,
            };
            if let Ok(a2) = auto.cast::<IUIAutomation2>() {
                let _ = a2.SetTransactionTimeout(800);
                let _ = a2.SetConnectionTimeout(800);
            }
            let el = auto.GetFocusedElement().ok()?;
            let avant_curseur = || -> Option<reecriture::Champ> {
                let tp: IUIAutomationTextPattern = el.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
                let sel = tp.GetSelection().ok()?;
                // Aucune ou plusieurs sélections : position du curseur inconnue.
                if sel.Length().ok()? != 1 {
                    return None;
                }
                let r = sel.GetElement(0).ok()?;
                let selection = r.CompareEndpoints(TextPatternRangeEndpoint_Start, &r, TextPatternRangeEndpoint_End).ok()? != 0;
                let avant = r.Clone().ok()?;
                avant.MoveEndpointByRange(TextPatternRangeEndpoint_End, &r, TextPatternRangeEndpoint_Start).ok()?;
                avant.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -(n.min(i32::MAX as usize) as i32)).ok()?;
                let texte = avant.GetText(-1).ok()?.to_string();
                Some(reecriture::Champ::AvantCurseur { texte, selection })
            };
            if let Some(c) = avant_curseur() {
                return Some(c);
            }
            let vp: IUIAutomationValuePattern = el.GetCurrentPatternAs(UIA_ValuePatternId).ok()?;
            vp.CurrentValue().ok().map(|b| reecriture::Champ::Valeur(b.to_string()))
        }
    }
}

pub mod son {
    use anyhow::Result;
    use std::sync::Mutex;

    /// Son en cours : gardé en vie pendant la lecture asynchrone.
    static EN_COURS: Mutex<Option<Vec<u8>>> = Mutex::new(None);

    /// Un refus de Windows (pas de sortie audio) est sans suite.
    pub fn jouer_wav(octets: Vec<u8>) -> Result<()> {
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
        let mut en_cours = EN_COURS.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY : arrêt de la lecture précédente avant de libérer son tampon ; le nouveau
        // tampon reste dans `EN_COURS` pendant la lecture asynchrone.
        unsafe {
            let _ = PlaySoundW(windows::core::PCWSTR::null(), None, windows::Win32::Media::Audio::SND_FLAGS(0));
            *en_cours = Some(octets);
            if let Some(buf) = &*en_cours {
                let _ = PlaySoundW(windows::core::PCWSTR(buf.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
            }
        }
        Ok(())
    }

    pub fn arreter() {
        let mut en_cours = EN_COURS.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY : arrêt de toute lecture en cours avant de libérer le tampon.
        unsafe {
            let _ = windows::Win32::Media::Audio::PlaySoundW(windows::core::PCWSTR::null(), None, windows::Win32::Media::Audio::SND_FLAGS(0));
        }
        *en_cours = None;
    }
}

pub mod bureau {
    use std::ffi::OsStr;
    use std::time::Duration;

    /// Par l'explorateur : un navigateur s'ouvre sans les droits d'administrateur.
    pub fn ouvrir(chemin_ou_url: &OsStr) -> std::io::Result<()> {
        std::process::Command::new("explorer.exe").arg(chemin_ou_url).spawn().map(|_| ())
    }

    /// Erreur fatale de l'application : pas de console, on prévient par une boîte de message.
    pub fn erreur_fatale(message: &str) {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::HSTRING;
        // SAFETY : chaînes valides le temps de l'appel.
        unsafe {
            MessageBoxW(None, &HSTRING::from(message), &HSTRING::from("Sooavoice"), MB_OK | MB_ICONERROR);
        }
    }

    /// Question oui ou non, avec un avertissement.
    pub fn confirmer(texte: &str) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_YESNO, MessageBoxW};
        // SAFETY : chaînes valides pendant l'appel.
        let r = unsafe {
            MessageBoxW(
                None,
                &windows::core::HSTRING::from(texte),
                &windows::core::HSTRING::from("Sooavoice"),
                MB_YESNO | MB_ICONWARNING,
            )
        };
        r == IDYES
    }

    /// Fenêtre de Windows « Sélectionner un dossier ». Bloque son fil, qui ne doit pas être celui de
    /// l'App. None : annulé, ou impossible.
    pub fn choisir_dossier(proprietaire: isize, depart: &std::path::Path) -> Option<std::path::PathBuf> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::*;
        use windows::Win32::UI::Shell::*;
        use windows::core::HSTRING;
        // SAFETY : objets COM créés, utilisés et relâchés sur ce fil.
        let r = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let r = (|| -> windows::core::Result<std::path::PathBuf> {
                let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
                d.SetTitle(&HSTRING::from("Dossier des réunions"))?;
                if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(depart), None) {
                    let _ = d.SetFolder(&i);
                }
                d.Show(Some(HWND(proprietaire as *mut _)))?;
                let nom = d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
                let chemin = nom.to_string();
                CoTaskMemFree(Some(nom.0 as *const _));
                Ok(chemin?.into())
            })();
            CoUninitialize();
            r
        };
        r.ok()
    }

    pub fn delai_double_clic() -> Duration {
        // SAFETY : lecture d'un réglage.
        Duration::from_millis(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64)
    }

    /// Vrai si Windows est réglé en mode sombre pour les applications.
    pub fn prefere_sombre() -> bool {
        let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        key.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
            .map(|v| v == 0)
            .unwrap_or(false)
    }

    /// Console des sous-commandes : sortie déjà redirigée (pipe, fichier) → rien à faire ; sinon
    /// console du terminal parent ; à défaut (ou pour le banc interactif) nouvelle fenêtre console.
    /// Renvoie vrai si une console a été créée (il faudra attendre Entrée avant de la fermer).
    pub fn preparer_console(interactive: bool) -> bool {
        use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AllocConsole, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
        // SAFETY : appels sans pointeur ; au pire ils échouent.
        unsafe {
            let redirected = GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
            if redirected {
                return false;
            }
            // Banc interactif : le terminal parent lirait aussi le clavier (il n'attend pas un .exe
            // fenêtré) → console dédiée.
            if !interactive && AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
                return false;
            }
            AllocConsole().is_ok()
        }
    }

    /// Nom de ce PC sur le réseau.
    pub fn nom_machine() -> Option<String> {
        std::env::var("COMPUTERNAME").ok()
    }

    /// Identité explicite pour la barre des tâches (AppUserModelID).
    pub fn identite_application() {
        // SAFETY : chaîne statique terminée par zéro ; appelé avant toute fenêtre.
        if let Err(e) = unsafe { windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(windows::core::w!("Sooatek.Sooavoice")) } {
            eprintln!("AppUserModelID non défini : {e}");
        }
    }

    /// COM en STA, pour le fil des fenêtres. À appeler avant tout autre usage de COM sur ce fil.
    pub fn preparer_fil_principal() -> Result<(), String> {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
        // SAFETY : premier appel de ce fil, gardé jusqu'à la fin du processus.
        let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if com.is_err() { Err(format!("{com:?}")) } else { Ok(()) }
    }
}

/// Phrases qui nomment le système ou ses touches.
pub mod textes {
    pub const CODE: &str = "windows";
    #[allow(dead_code)] // pour les textes des lots suivants
    pub const SYSTEME: &str = "Windows";
    pub const COLLER: &str = "Ctrl+V";
    pub const ACTION_COLLER: &str = "coller (Ctrl+V)";
    pub const AIDE_MICRO: &str = "Le micro par défaut suit le choix fait dans Windows.";
    pub const MICRO_DEFAUT: &str = "par défaut de Windows";
    pub const DEMARRER: &str = "Démarrer avec Windows";
    pub const DEMARRAGE: &str = "Démarrage avec Windows";
    pub const THEME_DU_SYSTEME: &str = "Comme Windows";
    pub const AJOUTER_UNE_TOUCHE: &str = "Ajoutez Ctrl, Alt ou Windows.";
    pub const TOUCHE_ENFONCEE: &str = "touche Ctrl, Alt, Maj ou Win enfoncée";
    pub const ECRAN_VERROUILLE: &str = "écran verrouillé ou fenêtre de sécurité Windows";
    pub const FRAPPE_REFUSEE: &str = "Windows a refusé la frappe";
    pub const AUTRE_COMPTE: &str = "autre compte Windows ?";
    pub const DOCUMENTS: &str = "Documents";
    pub const SANS_NAVIGATEUR: &str = "La grande fenêtre a besoin de Microsoft Edge WebView2, absent de ce PC. Les réglages courants sont dans le menu de l'icône (clic droit), sous « Réglages » ; les autres, dans config.toml.";
}

/// COM initialisé sur ce fil (défait à la fin si c'est nous qui l'avons fait).
pub(crate) struct Com(bool);

impl Com {
    pub(crate) fn init() -> Self {
        // SAFETY : initialisation COM du fil courant ; S_FALSE (déjà fait) compte aussi un appel.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com(hr.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY : équilibre l'appel réussi de `init`.
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod essais_textes {
    /// Les phrases montrées sous Windows, mot pour mot celles d'avant le portage.
    #[test]
    fn textes_de_windows_inchanges() {
        use super::textes::*;
        let attendus = [
            (CODE, "windows"),
            (SYSTEME, "Windows"),
            (COLLER, "Ctrl+V"),
            (ACTION_COLLER, "coller (Ctrl+V)"),
            (AIDE_MICRO, "Le micro par défaut suit le choix fait dans Windows."),
            (MICRO_DEFAUT, "par défaut de Windows"),
            (DEMARRER, "Démarrer avec Windows"),
            (DEMARRAGE, "Démarrage avec Windows"),
            (THEME_DU_SYSTEME, "Comme Windows"),
            (AJOUTER_UNE_TOUCHE, "Ajoutez Ctrl, Alt ou Windows."),
            (TOUCHE_ENFONCEE, "touche Ctrl, Alt, Maj ou Win enfoncée"),
            (ECRAN_VERROUILLE, "écran verrouillé ou fenêtre de sécurité Windows"),
            (FRAPPE_REFUSEE, "Windows a refusé la frappe"),
            (AUTRE_COMPTE, "autre compte Windows ?"),
            (SANS_NAVIGATEUR, "La grande fenêtre a besoin de Microsoft Edge WebView2, absent de ce PC. Les réglages courants sont dans le menu de l'icône (clic droit), sous « Réglages » ; les autres, dans config.toml."),
        ];
        for (t, attendu) in attendus {
            assert_eq!(t, attendu);
        }
    }
}
