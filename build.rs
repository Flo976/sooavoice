//! Intègre dans sooavoice.exe le manifeste Windows (Common Controls v6, DPI PerMonitorV2), l'icône
//! de l'application (ressource ICON 1 : Explorateur, barre des tâches, épingle) et les
//! informations de version ; charge cuBLAS et sherpa-onnx en différé. Linux et macOS : dit où sont
//! les bibliothèques livrées. Pas de dépendance de build :
//! rc.exe (Windows SDK, trouvé par vcvars ou dans « Windows Kits ») et l'éditeur de liens MSVC.

use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=res/sooavoice.manifest");
    println!("cargo:rerun-if-changed=res/sooavoice.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let manifest = Path::new(&dir).join("res").join("sooavoice.manifest");
        // Le manifeste passe par l'éditeur de liens (pas par le .rc : un seul RT_MANIFEST).
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
        resources(Path::new(&dir));
        // cuBLAS (~500 Mo de DLL) chargé en différé : sans lui l'exe démarre quand même (repli CPU,
        // vérifié par engine::cublas_available avant tout usage du GPU), et la DLL n'est mappée
        // qu'au premier calcul GPU.
        if std::env::var_os("CARGO_FEATURE_CUDA").is_some() {
            println!("cargo:rustc-link-arg=/DELAYLOAD:cublas64_13.dll");
        }
        // sherpa-onnx (mode réunion) : chargé au premier usage seulement ; vérifié par
        // meeting::diarize::sherpa_available (sans la DLL, la dictée démarre normalement).
        println!("cargo:rustc-link-arg=/DELAYLOAD:sherpa-onnx-c-api.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }
    // Bibliothèques livrées avec l'application (sherpa-onnx, onnxruntime). Le chemin posé par la crate
    // sherpa-onnx n'arrive pas jusqu'au programme : Cargo ne transmet pas l'instruction d'une dépendance.
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        // À côté du programme.
        Ok("linux") => println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN"),
        // Contents/MacOS/sooavoice → Contents/Frameworks.
        Ok("macos") => {
            println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
            // ggml-metal emploie `@available`, donc `__isPlatformVersionAtLeast`, que Rust 1.89 ne fournit
            // pas : elle est dans la bibliothèque de base de clang. Absente hors d'un Mac (contrôle des types).
            if let Ok(o) = std::process::Command::new("clang").arg("--print-runtime-dir").output()
                && let Ok(dir) = String::from_utf8(o.stdout)
            {
                let base = Path::new(dir.trim()).join("libclang_rt.osx.a");
                if base.is_file() {
                    println!("cargo:rustc-link-arg={}", base.display());
                }
            }
        }
        _ => {}
    }
}

/// Icône (ID 1, la première ressource ICON : celle que montrent l'Explorateur et la barre des
/// tâches) et VERSIONINFO, compilées en .res et passées à l'éditeur de liens.
fn resources(dir: &Path) {
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let ico = dir.join("res").join("sooavoice.ico");
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut n: Vec<u32> = ver.split(['.', '-', '+']).take(3).map(|x| x.parse().unwrap_or(0)).collect();
    n.resize(4, 0);
    let num = format!("{},{},{},{}", n[0], n[1], n[2], n[3]);
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{ico}"

1 VERSIONINFO
FILEVERSION {num}
PRODUCTVERSION {num}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040c04b0"
        BEGIN
            VALUE "CompanyName", "Sooatek"
            VALUE "FileDescription", "Sooavoice — dictée vocale"
            VALUE "FileVersion", "{ver}"
            VALUE "InternalName", "sooavoice"
            VALUE "OriginalFilename", "sooavoice.exe"
            VALUE "ProductName", "Sooavoice"
            VALUE "ProductVersion", "{ver}"
            VALUE "LegalCopyright", "© Sooatek"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x040c, 1200
    END
END
"#,
        ico = ico.display().to_string().replace('\\', "\\\\"),
    );
    let rc_path = out.join("sooavoice.rc");
    let res_path = out.join("sooavoice.res");
    std::fs::write(&rc_path, rc).expect("écriture du .rc");
    let Some(rc_exe) = find_rc() else {
        println!("cargo:warning=rc.exe introuvable (Windows SDK) : exe sans icône ni informations de version");
        return;
    };
    let st = std::process::Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .expect("lancement de rc.exe");
    assert!(st.success(), "rc.exe a échoué sur {}", rc_path.display());
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

/// rc.exe : dans le PATH (vcvars), sinon la version la plus récente du Windows SDK.
fn find_rc() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&p) {
            let c = d.join("rc.exe");
            if c.is_file() {
                return Some(c);
            }
        }
    }
    let base = PathBuf::from(std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into()))
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let mut vers: Vec<PathBuf> = std::fs::read_dir(&base).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("x64").join("rc.exe").is_file()).collect();
    vers.sort();
    vers.pop().map(|p| p.join("x64").join("rc.exe"))
}
