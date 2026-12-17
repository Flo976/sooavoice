//! Vérification du modèle local avant de lancer une tâche Freefall (docs de conception §4.5) :
//! Magnitude répond sur 127.0.0.1:10100 (`GET /health` → `state._tag == "Ready"`), et un modèle
//! est servi (`GET /inference/v1/models` non vide). HTTP/1.1 minimal sur `std::net` (pas de
//! dépendance HTTP pour deux requêtes locales).
//!
//! Le superviseur de démarrage (tâche planifiée `\Sooavoice\Magnitude`) peut aussi écrire
//! `%LOCALAPPDATA%\Sooavoice\pilote\status.json` (`{"magnitude": "ready" | "loading" | …}`) : un
//! état récent autre que « ready » vaut « pas prêt ».
//!
//! Le modèle attendu est celui de Freefall (`provider` de `~/.config/freefall/config.toml`, sans
//! le préfixe `openai-compatible:`), sinon celui du superviseur (`modele.txt`). Le préchauffage
//! (`warm_up`) envoie une complétion d'un jeton pour que le premier ordre ne paie pas le
//! démarrage à froid (114 s mesurées au banc d'essai, puis 1,3 à 2,3 s).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Délai de connexion : Magnitude est local, une absence se voit tout de suite.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
/// Délai de lecture d'une réponse.
const READ_TIMEOUT: Duration = Duration::from_millis(1500);
/// Délai de lecture du préchauffage : il attend le démarrage à froid du modèle (thread à part).
const WARM_UP_TIMEOUT: Duration = Duration::from_secs(240);
/// Au-delà, `status.json` est périmé (superviseur arrêté) et ignoré.
const STATUS_MAX_AGE: Duration = Duration::from_secs(120);

/// Pourquoi le modèle n'est pas prêt (message pour la bulle).
pub type NotReady = String;

/// Vérifie Magnitude à `addr` (« 127.0.0.1:10100 ») et l'état écrit par le superviseur ; avec
/// `model`, ce modèle doit figurer dans la liste servie (celui que Freefall demandera).
pub fn check(addr: &str, status_file: Option<&Path>, model: Option<&str>) -> Result<(), NotReady> {
    if let Some(p) = status_file
        && let Some(state) = supervisor_state(p)
        && state != "ready"
    {
        return Err(format!("le superviseur indique « {state} »"));
    }
    let sa = resolve(addr)?;
    let (code, body) = get(&sa, "/health").map_err(|e| format!("Magnitude ne répond pas sur {addr} ({e})"))?;
    if code != 200 {
        return Err(format!("Magnitude répond {code} à /health"));
    }
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|_| "réponse /health illisible".to_string())?;
    let tag = v.pointer("/state/_tag").and_then(|t| t.as_str()).unwrap_or("");
    if tag != "Ready" {
        return Err(format!("Magnitude démarre (état « {tag} »)"));
    }
    let (code, body) = get(&sa, "/inference/v1/models").map_err(|e| format!("liste des modèles illisible ({e})"))?;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    let ids: Vec<&str> = v
        .get("data")
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|m| m.get("id").and_then(|i| i.as_str())).collect())
        .unwrap_or_default();
    if code != 200 || ids.is_empty() {
        return Err("aucun modèle chargé dans Magnitude".into());
    }
    if let Some(m) = model
        && !ids.contains(&m)
    {
        return Err(format!("le modèle de Freefall ({}) n'est pas chargé dans Magnitude", short_name(m)));
    }
    Ok(())
}

/// Nom court d'un identifiant de modèle (dernier segment, pour la bulle).
fn short_name(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// Modèle attendu : le réglage `[pilot] model` s'il n'est pas vide, sinon le `provider` de la
/// configuration de Freefall (`openai-compatible:<id>`), sinon la première ligne utile de
/// `modele.txt` (superviseur). None : inconnu (la liste servie doit seulement être non vide).
pub fn model_id(setting: &str, freefall_config: Option<&Path>, modele_txt: Option<&Path>) -> Option<String> {
    let setting = setting.trim();
    if !setting.is_empty() {
        return Some(setting.to_string());
    }
    if let Some(m) = freefall_config.and_then(freefall_model) {
        return Some(m);
    }
    let text = std::fs::read_to_string(modele_txt?).ok()?;
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
}

/// `provider = "openai-compatible:<id>"` de la configuration de Freefall → `<id>`. Un autre
/// fournisseur (pas Magnitude) ou un fichier illisible : None.
fn freefall_model(p: &Path) -> Option<String> {
    let text = std::fs::read_to_string(p).ok()?;
    let v: toml::Table = text.trim_start_matches('\u{feff}').parse().ok()?;
    let id = v.get("provider")?.as_str()?.trim().strip_prefix("openai-compatible:")?.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Préchauffe `model` : complétion d'un jeton, sans réflexion. Bloquant (jusqu'à 4 min au
/// démarrage à froid) : à lancer dans un thread. Rend la durée de la requête.
pub fn warm_up(addr: &str, model: &str) -> Result<Duration, String> {
    let sa = resolve(addr)?;
    let body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": "OK"}],
        "max_tokens": 1,
        "reasoning_effort": "none",
        "stream": false,
    })
    .to_string();
    let t = std::time::Instant::now();
    let (code, resp) = request(&sa, "POST", "/inference/v1/chat/completions", Some(&body), WARM_UP_TIMEOUT)
        .map_err(|e| format!("Magnitude ne répond pas sur {addr} ({e})"))?;
    if code != 200 {
        let resp: String = resp.chars().take(200).collect();
        return Err(format!("Magnitude répond {code} au préchauffage : {resp}"));
    }
    Ok(t.elapsed())
}

fn resolve(addr: &str) -> Result<SocketAddr, NotReady> {
    addr.to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| format!("adresse de Magnitude invalide : {addr}"))
}

/// GET HTTP/1.1 minimal (`Connection: close`) : (code, corps).
fn get(addr: &SocketAddr, path: &str) -> std::io::Result<(u16, String)> {
    request(addr, "GET", path, None, READ_TIMEOUT)
}

/// Requête HTTP/1.1 minimale (`Connection: close`, corps JSON éventuel) : (code, corps).
fn request(addr: &SocketAddr, method: &str, path: &str, body: Option<&str>, read_timeout: Duration) -> std::io::Result<(u16, String)> {
    let mut s = TcpStream::connect_timeout(addr, CONNECT_TIMEOUT)?;
    s.set_read_timeout(Some(read_timeout))?;
    s.set_write_timeout(Some(READ_TIMEOUT))?;
    // Une seule écriture (un `write!` découpé en plusieurs envois peut être lu à moitié).
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n");
    if let Some(b) = body {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len()));
    } else {
        req.push_str("\r\n");
    }
    s.write_all(req.as_bytes())?;
    let mut raw = Vec::new();
    s.take(1 << 20).read_to_end(&mut raw)?;
    // En-têtes et corps séparés sur les OCTETS : les tailles des morceaux (« chunked ») comptent
    // des octets, et un morceau peut couper un caractère multi-octets. Décodage UTF-8 à la fin.
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n");
    let (head, body) = match split {
        Some(i) => (&raw[..i], &raw[i + 4..]),
        None => (&raw[..], &[][..]),
    };
    let head = String::from_utf8_lossy(head);
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| std::io::Error::other("réponse HTTP invalide"))?;
    let chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    let body = if chunked { dechunk(body) } else { body.to_vec() };
    Ok((code, String::from_utf8_lossy(&body).into_owned()))
}

/// Corps « chunked » → corps simple, sur les octets (jamais de découpage d'une chaîne au milieu
/// d'un caractère : un morceau peut couper « é » en deux).
fn dechunk(mut s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(i) = s.windows(2).position(|w| w == b"\r\n") {
        let size = String::from_utf8_lossy(&s[..i]);
        // Extensions de morceau (« 1a;nom=valeur ») ignorées.
        let size = size.split(';').next().unwrap_or("").trim();
        let Ok(n) = usize::from_str_radix(size, 16) else { break };
        let rest = &s[i + 2..];
        if n == 0 || rest.len() < n {
            break;
        }
        out.extend_from_slice(&rest[..n]);
        s = rest[n..].strip_prefix(b"\r\n").unwrap_or(&rest[n..]);
    }
    out
}

/// État écrit par le superviseur, s'il est récent.
fn supervisor_state(p: &Path) -> Option<String> {
    let meta = std::fs::metadata(p).ok()?;
    let age = SystemTime::now().duration_since(meta.modified().ok()?).unwrap_or_default();
    if age > STATUS_MAX_AGE {
        return None;
    }
    let text = std::fs::read_to_string(p).ok()?;
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let s = v.get("magnitude").or_else(|| v.get("state"))?.as_str()?;
    Some(s.trim().to_ascii_lowercase())
}

/// Relance la tâche planifiée du superviseur (sans fenêtre ; échec ignoré : tâche absente).
pub fn restart_supervisor(task: &str) {
    use std::os::windows::process::CommandExt;
    if task.trim().is_empty() {
        return;
    }
    let r = std::process::Command::new("schtasks.exe")
        .args(["/Run", "/TN", task])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn();
    match r {
        Ok(_) => tracing::info!(tache = %task, "pilote : relance de la tâche planifiée du modèle demandée"),
        Err(e) => tracing::warn!("pilote : relance de la tâche planifiée impossible : {e}"),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Faux Magnitude : répond aux requêtes avec les corps donnés, dans l'ordre.
    fn serve(replies: Vec<(u16, &'static str, bool)>) -> String {
        serve_rec(replies).0
    }

    /// Faux Magnitude qui rend aussi les requêtes reçues (en-têtes et corps).
    pub(crate) fn serve_rec(replies: Vec<(u16, &'static str, bool)>) -> (String, std::sync::mpsc::Receiver<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for (code, body, chunked) in replies {
                let Ok((mut c, _)) = l.accept() else { return };
                // Requête lue en entier, corps compris (fermer avec des données non lues
                // enverrait un RST).
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                let complete = |req: &[u8]| {
                    let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
                    let head = String::from_utf8_lossy(&req[..i]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    req.len() >= i + 4 + len
                };
                while !complete(&req) {
                    match c.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&req).into_owned());
                let resp = if chunked {
                    format!(
                        "HTTP/1.1 {code} OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                        body.len()
                    )
                } else {
                    format!("HTTP/1.1 {code} OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                };
                let _ = c.write_all(resp.as_bytes());
            }
        });
        (addr, rx)
    }

    const HEALTH_READY: &str = r#"{"service":"magnitude-acn","state":{"hardware":{"backend":"cuda"},"_tag":"Ready"}}"#;
    const MODELS: &str = r#"{"object":"list","data":[{"id":"hf:qwen4","object":"model"}]}"#;

    #[test]
    fn modele_pret() {
        let a = serve(vec![(200, HEALTH_READY, false), (200, MODELS, true)]);
        assert_eq!(check(&a, None, None), Ok(()));
    }

    #[test]
    fn modele_pas_pret() {
        let a = serve(vec![(200, r#"{"state":{"_tag":"Starting"}}"#, false)]);
        assert!(check(&a, None, None).unwrap_err().contains("Starting"));
        let a = serve(vec![(200, HEALTH_READY, false), (200, r#"{"object":"list","data":[]}"#, false)]);
        assert!(check(&a, None, None).unwrap_err().contains("aucun modèle"));
        // Port fermé : réponse immédiate, pas d'attente.
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let t = std::time::Instant::now();
        assert!(check(&free, None, None).unwrap_err().contains("ne répond pas"));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(check("pas une adresse", None, None).is_err());
    }

    #[test]
    fn etat_du_superviseur() {
        let dir = std::env::temp_dir().join(format!("sooavoice-pilote-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("status.json");
        std::fs::write(&p, "\u{feff}{\"magnitude\": \"loading\", \"ts\": \"x\"}").unwrap();
        assert!(check("127.0.0.1:1", Some(&p), None).unwrap_err().contains("loading"));
        std::fs::write(&p, r#"{"magnitude":"ready"}"#).unwrap();
        let a = serve(vec![(200, HEALTH_READY, false), (200, MODELS, false)]);
        assert_eq!(check(&a, Some(&p), None), Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    const QWEN: &str = "hf:magnitudedev/Qwen4-35B-A3B-GGUF/NVFP4/Qwen4-35B-A3B-NVFP4-00001-of-00002.gguf";

    #[test]
    fn modele_attendu_charge_ou_non() {
        let a = serve(vec![(200, HEALTH_READY, false), (200, MODELS, false)]);
        assert_eq!(check(&a, None, Some("hf:qwen4")), Ok(()));
        let a = serve(vec![(200, HEALTH_READY, false), (200, MODELS, false)]);
        let e = check(&a, None, Some("hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf")).unwrap_err();
        assert!(e.contains("q4_k_m.gguf") && e.contains("pas chargé"), "{e}");
    }

    #[test]
    fn identifiant_du_modele() {
        let dir = std::env::temp_dir().join(format!("sooavoice-pilote-modele-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        let txt = dir.join("modele.txt");
        let absent = dir.join("absent.toml");
        std::fs::write(&txt, "\u{feff}# commentaire\n\n  hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf  \nautre\n").unwrap();
        std::fs::write(&cfg, format!("# Freefall\nprovider = \"openai-compatible:{QWEN}\"\ndecider = \"local\"\n\n[base_urls]\n\"openai-compatible\" = \"http://127.0.0.1:10100/inference/v1\"\n")).unwrap();
        // Réglage explicite > configuration de Freefall > modele.txt.
        assert_eq!(model_id(" hf:x ", Some(&cfg), Some(&txt)).as_deref(), Some("hf:x"));
        assert_eq!(model_id("", Some(&cfg), Some(&txt)).as_deref(), Some(QWEN));
        assert_eq!(model_id("", Some(&absent), Some(&txt)).as_deref(), Some("hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf"));
        // Autre fournisseur que Magnitude, ou TOML invalide : modele.txt.
        std::fs::write(&cfg, "provider = \"anthropic:claude\"\n").unwrap();
        assert_eq!(model_id("", Some(&cfg), Some(&txt)).as_deref(), Some("hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf"));
        std::fs::write(&cfg, "provider = [\n").unwrap();
        assert_eq!(model_id("", Some(&cfg), Some(&txt)).as_deref(), Some("hf:Hcompany/Holo4-35B-A3B-GGUF/q4_k_m.gguf"));
        assert_eq!(model_id("", None, Some(&absent)), None);
        assert_eq!(model_id("", None, None), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Morceaux qui coupent un caractère multi-octets : plus de panique, texte intact.
    #[test]
    fn morceaux_coupant_un_caractere() {
        let body = "{\"data\":[{\"id\":\"hf:qwen4\",\"description\":\"modèle réglé, été\"}]}".as_bytes();
        let cut = body.iter().position(|&b| b == 0xC3).unwrap() + 1; // au milieu de « è »
        let mut wire = Vec::new();
        for part in [&body[..cut], &body[cut..]] {
            wire.extend_from_slice(format!("{:x};ext=1\r\n", part.len()).as_bytes());
            wire.extend_from_slice(part);
            wire.extend_from_slice(b"\r\n");
        }
        wire.extend_from_slice(b"0\r\n\r\n");
        assert_eq!(dechunk(&wire), body);
        // Octets invalides avant le corps : aucune incidence sur les tailles.
        let mut bad = b"5\r\n\xff\xfeabc\r\n3\r\n\xc3\xa9!\r\n0\r\n\r\n".to_vec();
        assert_eq!(dechunk(&bad), b"\xff\xfeabc\xc3\xa9!".to_vec());
        bad.truncate(6);
        assert!(dechunk(&bad).is_empty());
        // Par le réseau, dans check() : la liste des modèles reste lue.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let w2 = wire.clone();
        std::thread::spawn(move || {
            for i in 0..2 {
                let Ok((mut c, _)) = l.accept() else { return };
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let mut resp = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
                if i == 0 {
                    let h = HEALTH_READY.as_bytes();
                    resp.extend_from_slice(format!("{:x}\r\n", h.len()).as_bytes());
                    resp.extend_from_slice(h);
                    resp.extend_from_slice(b"\r\n0\r\n\r\n");
                } else {
                    resp.extend_from_slice(&w2);
                }
                let _ = c.write_all(&resp);
            }
        });
        assert_eq!(check(&addr, None, Some("hf:qwen4")), Ok(()));
    }

    #[test]
    fn prechauffage() {
        let (a, rx) = serve_rec(vec![(200, r#"{"choices":[{"message":{"content":"O"}}]}"#, true)]);
        assert!(warm_up(&a, QWEN).is_ok());
        let req = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(req.starts_with("POST /inference/v1/chat/completions HTTP/1.1\r\n"), "{req}");
        let body: serde_json::Value = serde_json::from_str(req.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["model"], QWEN);
        assert_eq!(body["max_tokens"], 1);
        assert_eq!(body["reasoning_effort"], "none");
        let a = serve(vec![(404, r#"{"error":"model not found"}"#, false)]);
        assert!(warm_up(&a, "hf:x").unwrap_err().contains("404"));
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        assert!(warm_up(&free, "hf:x").unwrap_err().contains("ne répond pas"));
    }
}
