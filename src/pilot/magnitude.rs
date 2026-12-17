//! Vérification du modèle local avant de lancer une tâche Freefall (docs de conception §4.5) :
//! Magnitude répond sur 127.0.0.1:10100 (`GET /health` → `state._tag == "Ready"`), et un modèle
//! est servi (`GET /inference/v1/models` non vide). HTTP/1.1 minimal sur `std::net` (pas de
//! dépendance HTTP pour deux requêtes locales).
//!
//! Le superviseur de démarrage (tâche planifiée `\Sooavoice\Magnitude`) peut aussi écrire
//! `%LOCALAPPDATA%\Sooavoice\pilote\status.json` (`{"magnitude": "ready" | "loading" | …}`) : un
//! état récent autre que « ready » vaut « pas prêt ».

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Délai de connexion : Magnitude est local, une absence se voit tout de suite.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(400);
/// Délai de lecture d'une réponse.
const READ_TIMEOUT: Duration = Duration::from_millis(1500);
/// Au-delà, `status.json` est périmé (superviseur arrêté) et ignoré.
const STATUS_MAX_AGE: Duration = Duration::from_secs(120);

/// Pourquoi le modèle n'est pas prêt (message pour la bulle).
pub type NotReady = String;

/// Vérifie Magnitude à `addr` (« 127.0.0.1:10100 ») et l'état écrit par le superviseur.
pub fn check(addr: &str, status_file: Option<&Path>) -> Result<(), NotReady> {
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
    let n = v.get("data").and_then(|d| d.as_array()).map_or(0, Vec::len);
    if code != 200 || n == 0 {
        return Err("aucun modèle chargé dans Magnitude".into());
    }
    Ok(())
}

fn resolve(addr: &str) -> Result<SocketAddr, NotReady> {
    addr.to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| format!("adresse de Magnitude invalide : {addr}"))
}

/// GET HTTP/1.1 minimal (`Connection: close`) : (code, corps).
fn get(addr: &SocketAddr, path: &str) -> std::io::Result<(u16, String)> {
    let mut s = TcpStream::connect_timeout(addr, CONNECT_TIMEOUT)?;
    s.set_read_timeout(Some(READ_TIMEOUT))?;
    s.set_write_timeout(Some(READ_TIMEOUT))?;
    // Une seule écriture (un `write!` découpé en plusieurs envois peut être lu à moitié).
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes())?;
    let mut raw = Vec::new();
    s.take(1 << 20).read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let code = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| std::io::Error::other("réponse HTTP invalide"))?;
    let chunked = head.lines().any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
    let body = if chunked { dechunk(body) } else { body.to_string() };
    Ok((code, body))
}

/// Corps « chunked » → corps simple.
fn dechunk(mut s: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = s.split_once("\r\n") {
        let Ok(n) = usize::from_str_radix(size.trim(), 16) else { break };
        if n == 0 || rest.len() < n {
            break;
        }
        out.push_str(&rest[..n]);
        s = rest[n..].trim_start_matches("\r\n");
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
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Faux Magnitude : répond aux requêtes avec les corps donnés, dans l'ordre.
    fn serve(replies: Vec<(u16, &'static str, bool)>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for (code, body, chunked) in replies {
                let Ok((mut c, _)) = l.accept() else { return };
                // Requête lue en entier (fermer avec des données non lues enverrait un RST).
                let mut req = Vec::new();
                let mut buf = [0u8; 1024];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match c.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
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
        addr
    }

    const HEALTH_READY: &str = r#"{"service":"magnitude-acn","state":{"hardware":{"backend":"cuda"},"_tag":"Ready"}}"#;
    const MODELS: &str = r#"{"object":"list","data":[{"id":"hf:qwen4","object":"model"}]}"#;

    #[test]
    fn modele_pret() {
        let a = serve(vec![(200, HEALTH_READY, false), (200, MODELS, true)]);
        assert_eq!(check(&a, None), Ok(()));
    }

    #[test]
    fn modele_pas_pret() {
        let a = serve(vec![(200, r#"{"state":{"_tag":"Starting"}}"#, false)]);
        assert!(check(&a, None).unwrap_err().contains("Starting"));
        let a = serve(vec![(200, HEALTH_READY, false), (200, r#"{"object":"list","data":[]}"#, false)]);
        assert!(check(&a, None).unwrap_err().contains("aucun modèle"));
        // Port fermé : réponse immédiate, pas d'attente.
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
        let t = std::time::Instant::now();
        assert!(check(&free, None).unwrap_err().contains("ne répond pas"));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(check("pas une adresse", None).is_err());
    }

    #[test]
    fn etat_du_superviseur() {
        let dir = std::env::temp_dir().join(format!("sooavoice-pilote-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("status.json");
        std::fs::write(&p, "\u{feff}{\"magnitude\": \"loading\", \"ts\": \"x\"}").unwrap();
        assert!(check("127.0.0.1:1", Some(&p)).unwrap_err().contains("loading"));
        std::fs::write(&p, r#"{"magnitude":"ready"}"#).unwrap();
        let a = serve(vec![(200, HEALTH_READY, false), (200, MODELS, false)]);
        assert_eq!(check(&a, Some(&p)), Ok(()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
