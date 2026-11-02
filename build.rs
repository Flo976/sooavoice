//! Intègre le manifeste Windows (Common Controls v6, DPI PerMonitorV2) dans sooavoice.exe, et
//! charge cuBLAS en différé (build CUDA). Pas de dépendance de build : éditeur de liens MSVC.

fn main() {
    println!("cargo:rerun-if-changed=res/sooavoice.manifest");
    println!("cargo:rerun-if-changed=build.rs");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if msvc {
        let dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
        let manifest = std::path::Path::new(&dir).join("res").join("sooavoice.manifest");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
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
}
