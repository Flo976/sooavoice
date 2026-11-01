//! Intègre le manifeste Windows (Common Controls v6, DPI PerMonitorV2) dans sooavoice.exe.
//! Pas de dépendance de build : on passe directement par l'éditeur de liens MSVC.

fn main() {
    println!("cargo:rerun-if-changed=res/sooavoice.manifest");
    println!("cargo:rerun-if-changed=build.rs");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let manifest = std::path::Path::new(&dir).join("res").join("sooavoice.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    }
}
