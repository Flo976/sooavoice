//! Messages échangés (JSON, une ligne par message).

use serde::{Deserialize, Serialize};

/// Requête du PC fixe (déchiffrée).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Request {
    /// Phrase dictée finale (après remplacements). `joined` : la même précédée de l'espace de
    /// jonction (et casse ajustée), calculée par le PC fixe pour le cas où elle continue la phrase
    /// précédente envoyée à ce relais ; le relais la choisit seulement si le curseur n'a pas pu
    /// bouger depuis (même fenêtre, aucune saisie de l'utilisateur).
    Text {
        id: u64,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        joined: Option<String>,
        /// Numéro de mise en route de l'écoute sur le PC fixe : un autre numéro que celui du tampon
        /// d'effacement du relais le remet à zéro (« Sooaclean » n'efface pas au-delà).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<u64>,
    },
    /// « Sooa colle » : Ctrl+V (Ctrl+Maj+V dans un terminal autorisé) au curseur du relais.
    Paste { id: u64 },
    /// Test de présence et de latence.
    Ping { id: u64 },
    /// « Sooa valide » : une touche au curseur du relais, sans modificateur. Seule `Return`
    /// ([`crate::KEY_RETURN`]) est acceptée par le relais (liste blanche).
    Key { id: u64, key: String },
    /// « Sooaclean » : efface les `words` derniers mots que le relais a tapés dans le contexte
    /// courant (même fenêtre, aucune frappe ni aucun clic depuis), jamais au-delà.
    Erase {
        id: u64,
        words: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<u64>,
    },
    /// « Sooaclean full » : efface tout ce que le relais a tapé dans le contexte courant.
    #[serde(rename = "erase_all")]
    EraseAll {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        epoch: Option<u64>,
    },
    /// Dictée à distance : un morceau du son d'une phrase ([`crate::son`]).
    Son { id: u64, voix: u64, rang: u32, pcm: String },
    /// Dictée à distance : la phrase est complète, la transcrire. `coupe` : coupée de force au
    /// milieu ; `pilote` : ordre du mode pilote. Réponse : `Outcome::Transcribed`, [`Dictee`] en JSON.
    Transcrire {
        id: u64,
        voix: u64,
        echantillons: u32,
        #[serde(default)]
        coupe: bool,
        #[serde(default)]
        pilote: bool,
    },
}

/// Texte rendu par le PC qui transcrit (`detail` de la réponse à `Request::Transcrire`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Dictee {
    /// Texte final ; None : phrase jetée (silence, hallucination), pour le motif `motif`.
    pub texte: Option<String>,
    #[serde(default)]
    pub brut: String,
    #[serde(default)]
    pub motif: Option<String>,
    /// Durée du calcul sur ce PC, en millisecondes.
    #[serde(default)]
    pub ms: u32,
}

impl Request {
    pub fn id(&self) -> u64 {
        match self {
            Request::Text { id, .. }
            | Request::Paste { id }
            | Request::Ping { id }
            | Request::Key { id, .. }
            | Request::Erase { id, .. }
            | Request::EraseAll { id, .. }
            | Request::Son { id, .. }
            | Request::Transcrire { id, .. } => *id,
        }
    }
}

/// Réponse du relais (chiffrée).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Reply {
    /// Requête reçue et authentifiée (avant la frappe).
    Ack { id: u64 },
    /// Résultat de la frappe ou du collage.
    Done {
        id: u64,
        result: Outcome,
        #[serde(default)]
        detail: String,
    },
    Pong { id: u64 },
    /// Requête illisible ou refusée avant traitement.
    Error { id: u64, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Tapé au curseur.
    Typed,
    /// Collé (Ctrl+V envoyé ; texte collé via le presse-papiers).
    Pasted,
    /// Pas tapé (terminal, écran verrouillé…) : laissé dans le presse-papiers du relais.
    Clipboard,
    /// Refusé, rien n'a été fait (détail dans `detail`).
    Refused,
    /// Mode essai (`--dry-run`) : journalisé, rien n'a été tapé.
    Simulated,
    /// « Sooaclean » : texte du relais effacé (détail : mots effacés).
    Erased,
    /// Dictée à distance : morceau reçu, ou phrase transcrite.
    Transcribed,
}

impl Outcome {
    pub fn delivered(self) -> bool {
        matches!(self, Outcome::Typed | Outcome::Pasted | Outcome::Simulated | Outcome::Erased)
    }
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Typed => "tapé",
            Outcome::Pasted => "collé",
            Outcome::Clipboard => "laissé dans le presse-papiers",
            Outcome::Refused => "refusé",
            Outcome::Simulated => "simulé (essai)",
            Outcome::Erased => "effacé",
            Outcome::Transcribed => "transcrit",
        }
    }
}

/// Identité annoncée par un relais.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PeerInfo {
    /// Nom d'écran Synergy de la machine (configuré ou lu dans la configuration de Synergy ;
    /// vide si inconnu).
    #[serde(default)]
    pub screen: String,
    /// Nom d'hôte.
    #[serde(default)]
    pub host: String,
    /// 8 derniers caractères de l'identifiant Synergy de la machine (`myId`), s'il a été trouvé :
    /// les noms d'écran de Synergy 3 finissent par « -<ces 8 caractères> ».
    #[serde(default)]
    pub sid: String,
    /// Port TCP d'écoute.
    #[serde(default)]
    pub port: u16,
    /// Système (« linux »).
    #[serde(default)]
    pub os: String,
}

impl PeerInfo {
    /// Octets authentifiés par le MAC du relais.
    pub(crate) fn mac_parts(&self) -> [Vec<u8>; 5] {
        [
            self.screen.as_bytes().to_vec(),
            self.host.as_bytes().to_vec(),
            self.sid.as_bytes().to_vec(),
            self.port.to_be_bytes().to_vec(),
            self.os.as_bytes().to_vec(),
        ]
    }
}

/// Messages en clair : poignée de main TCP et découverte UDP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Plain {
    Hello { v: u32, pid: String, cn: String },
    ServerHello { v: u32, sn: String, info: PeerInfo, mac: String },
    Auth { mac: String },
    Discover { v: u32, pid: String, cn: String, mac: String },
    Here { v: u32, pid: String, cn: String, info: PeerInfo, mac: String },
    /// Refus explicite (version, appairage inconnu) avant fermeture.
    Refuse { reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_json_des_requetes() {
        let r = Request::Text { id: 3, text: "Bonjour « Nosy Be »".into(), joined: None, epoch: None };
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(j, r#"{"type":"text","id":3,"text":"Bonjour « Nosy Be »"}"#);
        assert_eq!(serde_json::from_str::<Request>(&j).unwrap(), r);
        assert_eq!(serde_json::to_string(&Request::Paste { id: 4 }).unwrap(), r#"{"type":"paste","id":4}"#);
        assert_eq!(serde_json::to_string(&Request::Ping { id: 5 }).unwrap(), r#"{"type":"ping","id":5}"#);
        // « Sooa valide ».
        let k = Request::Key { id: 9, key: crate::KEY_RETURN.into() };
        assert_eq!(serde_json::to_string(&k).unwrap(), r#"{"type":"key","id":9,"key":"Return"}"#);
        assert_eq!(serde_json::from_str::<Request>(r#"{"type":"key","id":9,"key":"Return"}"#).unwrap(), k);
        assert_eq!(k.id(), 9);
        let r2 = Request::Text { id: 6, text: "suite".into(), joined: Some(" suite".into()), epoch: Some(2) };
        assert_eq!(serde_json::from_str::<Request>(&serde_json::to_string(&r2).unwrap()).unwrap(), r2);
        assert!(serde_json::from_str::<Request>(r#"{"type":"rm","id":1}"#).is_err());
        // « Sooaclean » / « Sooaclean full ».
        let e = Request::Erase { id: 7, words: 5, epoch: None };
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"type":"erase","id":7,"words":5}"#);
        let a = Request::EraseAll { id: 8, epoch: Some(3) };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"type":"erase_all","id":8,"epoch":3}"#);
        assert_eq!(serde_json::from_str::<Request>(r#"{"type":"erase_all","id":8}"#).unwrap(), Request::EraseAll { id: 8, epoch: None });
        assert_eq!(a.id(), 8);
        // Phrase d'un PC fixe plus ancien (sans epoch) : toujours lisible.
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"type":"text","id":1,"text":"a"}"#).unwrap(),
            Request::Text { id: 1, text: "a".into(), joined: None, epoch: None }
        );
    }

    #[test]
    fn format_json_des_reponses() {
        let d = Reply::Done { id: 1, result: Outcome::Clipboard, detail: "terminal".into() };
        let j = serde_json::to_string(&d).unwrap();
        assert_eq!(j, r#"{"type":"done","id":1,"result":"clipboard","detail":"terminal"}"#);
        assert_eq!(serde_json::from_str::<Reply>(&j).unwrap(), d);
        assert_eq!(serde_json::from_str::<Reply>(r#"{"type":"ack","id":9}"#).unwrap(), Reply::Ack { id: 9 });
        let h = Plain::Hello { v: 1, pid: "ab".into(), cn: "cd".into() };
        assert_eq!(serde_json::to_string(&h).unwrap(), r#"{"t":"hello","v":1,"pid":"ab","cn":"cd"}"#);
        assert!(Outcome::Typed.delivered() && !Outcome::Clipboard.delivered());
        assert!(Outcome::Erased.delivered());
        assert_eq!(serde_json::to_string(&Outcome::Erased).unwrap(), r#""erased""#);
    }
}
