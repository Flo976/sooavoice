//! Description de l'ordinateur hors de Windows : pas encore portée. Ni nom de machine, ni nom d'utilisateur.

pub fn lire() -> Vec<String> {
    let fils = std::thread::available_parallelism().map_or(0, |n| n.get());
    vec![
        format!("Système : {} {}", std::env::consts::OS, std::env::consts::ARCH),
        format!("Processeur : {fils} fils"),
        crate::sys::pas_encore("description du matériel"),
    ]
}
