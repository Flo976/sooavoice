//! Protocole du relais Sooavoice : le PC fixe Windows (serveur Synergy, qui dicte) envoie le texte
//! dicté à un petit relais qui tourne sur la machine où se trouve le curseur Synergy (portable
//! Linux, Ubuntu) et qui le tape au curseur local.
//!
//! Code commun aux deux côtés, sans dépendance système (std seulement) :
//! - [`code`] : secret d'appairage de 128 bits et son écriture en code lisible ;
//! - [`crypto`] : dérivation des clés (HKDF-SHA256), HMAC-SHA256, chiffrement ChaCha20-Poly1305,
//!   compteurs anti-rejeu ;
//! - [`erase`] : calcul de l'effacement de « Sooaclean » (commun au PC fixe et au relais) ;
//! - [`msg`] : messages JSON (une ligne par message) ;
//! - [`net`] : client (PC fixe), serveur (relais) et découverte UDP sur le réseau local.
//!
//! Déroulé d'une connexion TCP (port 47310 par défaut) :
//! 1. client → `{"t":"hello","v":1,"pid":…,"cn":…}` : identifiant d'appairage (pas le secret) et
//!    nonce aléatoire du client ;
//! 2. relais → `{"t":"server_hello","sn":…,"info":{écran, hôte…},"mac":…}` : nonce du relais, MAC
//!    HMAC-SHA256 sur les deux nonces et l'identité annoncée (prouve que le relais a le secret) ;
//! 3. client → `{"t":"auth","mac":…}` : MAC sur les deux nonces (prouve que le client a le secret) ;
//! 4. ensuite chaque message est une trame `{"n":compteur,"ct":…,"mac":…}` : texte JSON chiffré par
//!    ChaCha20-Poly1305 (clé de session dérivée du secret et des deux nonces), puis HMAC-SHA256 sur
//!    (compteur, chiffré). Le compteur doit être exactement le suivant : une trame rejouée, dans
//!    cette connexion ou une autre (autres nonces, donc autres clés), est refusée.
//!
//! Requêtes : `{"type":"text","id":…,"text":…}`, `{"type":"paste","id":…}`, `{"type":"ping","id":…}`,
//! `{"type":"erase","id":…,"words":N}` et `{"type":"erase_all","id":…}` (« Sooaclean »),
//! `{"type":"key","id":…,"key":"Return"}` (« Sooa valide »).
//! Réponses : `ack` dès réception authentifiée, puis `done` avec le résultat de la frappe (`pong`
//! pour un ping).

pub mod code;
pub mod crypto;
pub mod erase;
pub mod msg;
pub mod net;
pub mod son;

pub use code::{CodeError, Secret};
pub use msg::{Outcome, PeerInfo, Reply, Request};
pub use net::{Client, Handler, ProtoError};

/// Touche Entrée (nom de touche X11, `xdotool key`) : seule touche de `Request::Key`.
pub const KEY_RETURN: &str = "Return";

/// Port TCP (et UDP pour la découverte) par défaut du relais.
pub const DEFAULT_PORT: u16 = 47310;
/// Port TCP de la dictée à distance (servie par Sooavoice lui-même, hors de la plage que WSL réserve).
pub const PORT_DICTEE: u16 = 27330;
/// Version du protocole (refus explicite si elle diffère).
pub const PROTO_VERSION: u32 = 1;
/// Longueur maximale d'une ligne reçue (octets) : au-delà, la connexion est fermée.
pub const MAX_LINE: usize = 256 * 1024;
/// Longueur maximale d'un texte dicté (caractères).
pub const MAX_TEXT_CHARS: usize = 20_000;
