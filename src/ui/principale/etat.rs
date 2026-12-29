//! Ce que la page affiche : l'état réel de l'application, envoyé en entier à chaque changement.
//! Aucune décision d'affichage n'est prise ici, sauf la traduction des types de l'application.

use crate::types::{Apparence, BackendState, DeviceId, EngineSettings, HistoryEntry, InputDeviceInfo, Mode};
use serde::Serialize;

/// Dictées montrées sur l'Accueil.
pub const DERNIERES: usize = 4;
/// Au-delà, le texte d'une dictée est coupé à l'écran (la copie prend le texte entier).
const TEXTE_MAX: usize = 240;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Etat {
    /// « coupe », « dictee » ou « pilote ».
    pub mode: &'static str,
    pub sombre: bool,
    pub apparence: &'static str,
    pub moteur: Moteur,
    /// Dernière erreur de l'application (micro perdu, modèle absent…), telle quelle.
    pub erreur: Option<String>,
    pub micro: Micro,
    pub malgache: bool,
    /// Modèle malgache en cours de chargement : la dictée est encore en français.
    pub malgache_charge: bool,
    pub correction_auto: bool,
    pub reunion: Reunion,
    pub bouton_visible: bool,
    pub bouton_taille: u32,
    pub demarrage: bool,
    /// « auto », « gpu » ou « cpu ».
    pub transcrire: &'static str,
    pub raccourcis: Raccourcis,
    pub pilote: Pilote,
    pub historique_actif: bool,
    pub dictees: Vec<Dictee>,
    /// Nombre de mots et de remplacements personnels.
    pub mots: usize,
    pub remplacements: usize,
    /// Mots d'une réunion à vérifier : l'emplacement existe, le chantier « mots » le remplira.
    pub a_verifier: AVerifier,
    /// Ordinateurs Linux associés.
    pub linux: Vec<String>,
    /// Ordinateur qui transcrit à la place de celui-ci.
    pub distant: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Moteur {
    /// « demarrage », « gpu », « secours », « distant » ou « panne ».
    pub etat: &'static str,
    /// Carte, cause ou nom de l'ordinateur, selon l'état.
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Micro {
    /// Identifiant choisi ; vide : celui de Windows.
    pub choisi: String,
    /// Le micro choisi n'est pas branché.
    pub absent: bool,
    pub liste: Vec<UnMicro>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UnMicro {
    pub id: String,
    pub nom: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reunion {
    /// « aucune », « en_cours », « pause », « preparation » (compte rendu) ou « noms » (à valider).
    pub etat: &'static str,
    pub titre: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Raccourcis {
    pub dictee: String,
    pub ajout: String,
    pub reunion: String,
    pub pause: String,
    pub pilote: String,
    /// Touche à maintenir pour parler au pilote.
    pub touche: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Pilote {
    pub disponible: bool,
    pub mains_libres: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Dictee {
    pub cle: String,
    pub heure: String,
    pub texte: String,
    pub application: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AVerifier {
    pub nombre: usize,
    pub titre: String,
}

pub fn mode(m: Mode) -> &'static str {
    match m {
        Mode::Coupe => "coupe",
        Mode::Dictee => "dictee",
        Mode::Pilote => "pilote",
    }
}

pub fn apparence(a: Apparence) -> &'static str {
    match a {
        Apparence::Clair => "clair",
        Apparence::Sombre => "sombre",
        Apparence::Windows => "windows",
    }
}

pub fn transcrire(e: &EngineSettings) -> &'static str {
    match (e.prefer_gpu, e.gpu_slow_ms) {
        (false, _) => "cpu",
        (true, 0) => "gpu",
        (true, _) => "auto",
    }
}

impl From<&BackendState> for Moteur {
    fn from(b: &BackendState) -> Self {
        let (etat, detail) = match b {
            BackendState::Loading => ("demarrage", ""),
            BackendState::Gpu { device_name } => ("gpu", device_name.as_str()),
            BackendState::CpuFallback { reason } => ("secours", reason.as_str()),
            BackendState::Distant { nom } => ("distant", nom.as_str()),
            BackendState::Unavailable { reason } => ("panne", reason.as_str()),
        };
        Self { etat, detail: detail.trim().trim_end_matches('.').to_string() }
    }
}

impl Micro {
    pub fn nouveau(choisi: Option<&DeviceId>, branches: &[InputDeviceInfo]) -> Self {
        Self {
            choisi: choisi.map(|d| d.0.clone()).unwrap_or_default(),
            absent: choisi.is_some_and(|c| !branches.iter().any(|d| d.id == *c)),
            liste: branches.iter().map(|d| UnMicro { id: d.id.0.clone(), nom: d.name.trim().to_string() }).collect(),
        }
    }
}

/// Clé d'une dictée : son horodatage (l'historique n'en a pas d'autre).
pub fn cle(e: &HistoryEntry) -> String {
    e.at.timestamp_micros().max(0).to_string()
}

/// Dernières dictées, de la plus récente à la plus ancienne. L'heure, ou la date d'un autre jour.
pub fn dictees(entrees: &[HistoryEntry], aujourdhui: chrono::NaiveDate) -> Vec<Dictee> {
    entrees
        .iter()
        .filter(|e| !e.text.trim().is_empty())
        .take(DERNIERES)
        .map(|e| Dictee {
            cle: cle(e),
            heure: e.at.format(if e.at.date_naive() == aujourdhui { "%H:%M" } else { "%d/%m" }).to_string(),
            texte: crate::ui::icons::truncate_chars(e.text.trim(), TEXTE_MAX),
            application: e.app.strip_suffix(".exe").unwrap_or(&e.app).to_string(),
        })
        .collect()
}

/// Message `etat` pour la page.
pub fn message(e: &Etat) -> String {
    serde_json::json!({ "type": "etat", "etat": e }).to_string()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::types::BackendKind;
    use chrono::TimeZone;

    /// État fictif des aperçus (noms inventés, comme la maquette).
    pub(crate) fn exemple() -> Etat {
        let d = |cle: &str, h: &str, t: &str, a: &str| Dictee { cle: cle.into(), heure: h.into(), texte: t.into(), application: a.into() };
        Etat {
            mode: "dictee",
            apparence: "clair",
            moteur: Moteur { etat: "gpu", detail: "Carte d'exemple".into() },
            micro: Micro {
                liste: vec![UnMicro { id: "a".into(), nom: "Casque (exemple)".into() }, UnMicro { id: "b".into(), nom: "Webcam (exemple)".into() }],
                ..Default::default()
            },
            correction_auto: true,
            reunion: Reunion { etat: "aucune", titre: String::new() },
            bouton_visible: true,
            bouton_taille: 48,
            demarrage: true,
            transcrire: "auto",
            raccourcis: Raccourcis {
                dictee: "Ctrl+Alt+Espace".into(),
                ajout: "Ctrl+Alt+M".into(),
                reunion: "Ctrl+Alt+Maj+R".into(),
                pause: "Ctrl+Alt+Maj+P".into(),
                pilote: "Ctrl+Alt+Maj+O".into(),
                touche: "Ctrl droit".into(),
            },
            pilote: Pilote { disponible: true, mains_libres: false },
            historique_actif: true,
            dictees: vec![
                d("4", "14:32", "Bonjour Tsiory, je vous envoie le devis corrigé avant ce soir.", "messagerie"),
                d("3", "14:20", "Pouvez-vous me confirmer la date de la visite ?", "messagerie"),
                d("2", "11:05", "Merci pour votre retour, la nouvelle page est en ligne.", "navigateur"),
                d("1", "10:41", "Penser à rappeler l'imprimeur pour les affiches.", "notepad"),
            ],
            mots: 8,
            remplacements: 3,
            a_verifier: AVerifier { nombre: 5, titre: "Point hebdo produit".into() },
            linux: vec!["portable-exemple".into()],
            ..Default::default()
        }
    }

    fn entree(h: u32, jour: u32, texte: &str) -> HistoryEntry {
        HistoryEntry {
            at: chrono::Local.with_ymd_and_hms(2026, 12, jour, h, 5, 0).unwrap(),
            app: "notepad.exe".into(),
            text: texte.into(),
            delivered: true,
            in_clipboard: false,
            latency_ms: 0,
            backend: BackendKind::Gpu,
            dest: None,
        }
    }

    #[test]
    fn dernieres_dictees() {
        let jour = chrono::NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();
        let long = "é".repeat(900);
        let e = [entree(14, 29, " Un "), entree(13, 29, "  "), entree(9, 28, &long), entree(8, 28, "x"), entree(7, 28, "y"), entree(6, 28, "z")];
        let d = dictees(&e, jour);
        assert_eq!(d.len(), DERNIERES);
        assert_eq!((d[0].heure.as_str(), d[0].texte.as_str(), d[0].application.as_str()), ("14:05", "Un", "notepad"));
        assert_eq!(d[1].heure, "28/12", "un autre jour montre sa date");
        assert!(d[1].texte.chars().count() <= TEXTE_MAX + 1);
        assert_eq!(d[0].cle, cle(&e[0]));
        assert!(d[0].cle.bytes().all(|b| b.is_ascii_digit()), "forme acceptée par le pont");
    }

    #[test]
    fn micro_choisi_absent() {
        let branches = [InputDeviceInfo { id: DeviceId("a".into()), name: "Casque ".into(), is_default: true }];
        assert!(!Micro::nouveau(None, &branches).absent);
        assert!(!Micro::nouveau(Some(&DeviceId("a".into())), &branches).absent);
        let m = Micro::nouveau(Some(&DeviceId("b".into())), &branches);
        assert!(m.absent && m.choisi == "b" && m.liste[0].nom == "Casque");
    }

    #[test]
    fn transcrire_avec() {
        let mut e = EngineSettings::default();
        assert_eq!(transcrire(&e), "auto");
        e.gpu_slow_ms = 0;
        assert_eq!(transcrire(&e), "gpu");
        e.prefer_gpu = false;
        assert_eq!(transcrire(&e), "cpu");
    }

    /// Les cinq états du moteur sont distincts pour la page.
    #[test]
    fn etats_du_moteur() {
        let tous = [
            BackendState::Loading,
            BackendState::Gpu { device_name: "g".into() },
            BackendState::CpuFallback { reason: "trop lente.".into() },
            BackendState::Distant { nom: "bureau".into() },
            BackendState::Unavailable { reason: "r".into() },
        ];
        let mut vus: Vec<_> = tous.iter().map(|b| Moteur::from(b).etat).collect();
        assert_eq!(Moteur::from(&tous[2]).detail, "trop lente");
        vus.sort();
        vus.dedup();
        assert_eq!(vus.len(), 5);
    }
}
