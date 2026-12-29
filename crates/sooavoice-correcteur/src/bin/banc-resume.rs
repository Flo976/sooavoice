//! Mesure du résumé de réunion (`testdata/resume`), voir `resume::banc`. Le serveur est lancé sur un
//! port libre de 127.0.0.1 et arrêté à la fin.
//!
//! banc-resume <llama-server.exe> <modele.gguf> <dossier> [--ngl N] [--device D] [--cas a,b] [--detail] [--simple] [--contexte N] [--morceau N] [--bout-a-bout N] [--journal F] [--priorite-normale]

use sooavoice_correcteur::resume::{banc, redaction};
use sooavoice_correcteur::{Client, ConfigServeur};
use std::path::Path;
use std::time::Instant;

fn main() {
    if let Err(e) = lancer() {
        eprintln!("erreur : {e}");
        std::process::exit(1);
    }
}

fn lancer() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1)).cloned();
    let [exe, modele, dossier] = &args.get(..3).ok_or("il faut llama-server.exe, le modèle et le dossier")? else { unreachable!() };
    let mut cas = banc::lire(Path::new(dossier))?;
    if let Some(l) = option("--cas") {
        cas.retain(|c| l.split(',').any(|n| c.nom.starts_with(n)));
    }
    let mut cfg = ConfigServeur::new(exe, modele);
    cfg.contexte = option("--contexte").and_then(|n| n.parse().ok()).unwrap_or(8192);
    cfg.ngl = option("--ngl").and_then(|n| n.parse().ok()).unwrap_or(0);
    cfg.device = option("--device");
    cfg.discret = cfg.ngl == 0 && !args.iter().any(|a| a == "--priorite-normale");
    cfg.sans_cache = true;
    cfg.journal = option("--journal").map(Into::into);
    let client = Client::lancer(&cfg).map_err(|e| e.to_string())?;
    eprintln!("serveur prêt en {:.1} s, PID {:?}", client.chargement.as_secs_f64(), client.pid());
    let mut reglages = redaction::Reglages::pour_contexte(cfg.contexte, args.iter().any(|a| a == "--simple"));
    if let Some(n) = option("--morceau").and_then(|n| n.parse().ok()) {
        reglages.morceau = n;
    }
    let jamais = || false;
    let mut m = redaction::Direct { client: &client, arret: &jamais };
    if let Some(n) = option("--bout-a-bout").and_then(|n| n.parse().ok()) {
        let l = banc::bout_a_bout(&cas, n);
        let mots: usize = l.iter().map(|r| r.texte.split_whitespace().count()).sum();
        let t = Instant::now();
        let r = redaction::rediger(&l, reglages, &mut m, &mut Default::default()).map_err(|e| e.to_string())?;
        println!("{mots} mots, {} morceaux, {:.0} s", redaction::decouper(&l, reglages.morceau).len(), t.elapsed().as_secs_f64());
        println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default());
        return Ok(());
    }
    banc::mesurer(&cas, reglages, &mut m, args.iter().any(|a| a == "--detail"), &mut |l| println!("{l}"))
}
