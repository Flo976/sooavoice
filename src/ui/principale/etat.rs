//! Ce que la page affiche : l'état réel de l'application, envoyé en entier à chaque changement.
//! Aucune décision d'affichage n'est prise ici, sauf la traduction des types de l'application.

use crate::types::{Apparence, BackendState, DeviceId, EngineSettings, HistoryEntry, InputDeviceInfo, Mode};
use crate::win::Capacites;
use serde::Serialize;

/// Version de l'application, celle de Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Dictées montrées sur l'Accueil.
pub const DERNIERES: usize = 4;
/// Au-delà, le texte d'une dictée est coupé à l'écran (la copie prend le texte entier).
const TEXTE_MAX: usize = 240;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Etat {
    /// Version de Sooavoice (`VERSION`).
    pub version: &'static str,
    /// « windows », « linux » ou « mac ».
    pub systeme: &'static str,
    /// Ce que ce système permet : la page masque ou explique le reste.
    pub capacites: Capacites,
    pub textes: Textes,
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
    pub delai_silence: u32,
    /// Écrire pendant que je parle, et pourquoi c'est sans effet pour le moment (vide : rien).
    pub apercu_direct: bool,
    pub apercu_empeche: &'static str,
    pub commandes: Commandes,
    pub terminaux: bool,
    pub suite_sans_majuscule: bool,
    pub reunion: Reunion,
    /// Dernière réunion interrompue, à reprendre.
    pub interrompue: Option<Interrompue>,
    pub maj: Maj,
    pub reunions: ReglagesReunions,
    pub bouton_visible: bool,
    pub bouton_taille: u32,
    pub demarrage: bool,
    /// « auto », « gpu » ou « cpu ».
    pub transcrire: &'static str,
    pub raccourcis: Raccourcis,
    /// Raccourci en cours de saisie.
    pub saisie: Option<Saisie>,
    pub pilote: Pilote,
    pub historique_actif: bool,
    pub historique_jours: u32,
    pub dictees: Vec<Dictee>,
    /// Réunions où il reste des mots à vérifier.
    pub a_verifier: AVerifier,
    /// Liste de mots ouverte, ses mots déjà traités compris.
    pub mots: Option<Mots>,
    /// Fin de réunion (pour sa fenêtre).
    pub fin: Option<Fin>,
    /// Résumés en cours, en attente, ou qui ont échoué.
    pub resumes: Vec<Resume>,
    /// Ordinateurs Linux associés.
    pub linux: Vec<String>,
    /// Ordinateur qui transcrit à la place de celui-ci.
    pub distant: Option<String>,
}

/// Phrases de la page qui nomment le système.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Textes {
    pub micro_defaut: &'static str,
    pub aide_micro: &'static str,
    pub demarrer: &'static str,
    pub theme_du_systeme: &'static str,
}

impl Textes {
    pub fn du_systeme() -> Self {
        use crate::sys::textes::*;
        Self { micro_defaut: MICRO_DEFAUT, aide_micro: AIDE_MICRO, demarrer: DEMARRER, theme_du_systeme: THEME_DU_SYSTEME }
    }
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
    /// Identifiant choisi ; vide : celui du système.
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
pub struct Interrompue {
    /// Nom de son dossier d'enregistrement.
    pub id: String,
    pub titre: String,
    /// Date, heure et durée enregistrée.
    pub detail: String,
}

/// Mise à jour de Sooavoice.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Maj {
    /// « Chercher les mises à jour ».
    pub active: bool,
    /// Vide (rien en cours), « recherche », « telechargement », « prete » ou « installation ».
    pub etape: &'static str,
    /// Version proposée ; vide : aucune.
    pub version: String,
    /// Texte brut, venu du réseau.
    pub nouveautes: Vec<String>,
    /// Taille du téléchargement, en Mo.
    pub taille: u64,
    pub pourcent: u32,
    /// Faux : seulement la page de la version (copie non installée, ou installateur absent).
    pub installable: bool,
    /// « Plus tard » : pas de bandeau.
    pub plus_tard: bool,
    /// Pourquoi la mise à jour doit attendre ; vide : rien ne l'empêche.
    pub empeche: &'static str,
    /// Dernière recherche ; vide : aucune depuis le démarrage.
    pub resultat: String,
    pub erreur: String,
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

/// Raccourci en cours de saisie. L'application le contrôle ; la page montre ce résultat.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Saisie {
    /// Nom de `pont::RACCOURCIS`.
    pub quoi: &'static str,
    /// Touches lues ; vide : rien encore.
    pub touches: String,
    /// Pourquoi ce raccourci ne convient pas ; vide : il peut être enregistré.
    pub erreur: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Commandes {
    pub colle: bool,
    pub efface: bool,
    pub efface_tout: bool,
    pub entree: bool,
    pub corrige: bool,
    /// Mots effacés par « Fafao ».
    pub mots: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ReglagesReunions {
    pub verifier_mots: bool,
    pub resumer: bool,
    pub mon_nom: String,
    pub dossier: String,
    /// Dossier choisi par l'utilisateur, et non celui d'origine.
    pub dossier_choisi: bool,
    /// 0 : automatique.
    pub personnes: u32,
    pub dessus: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Pilote {
    pub disponible: bool,
    pub mains_libres: bool,
    /// Touches proposées à maintenir.
    pub touches: Vec<String>,
    pub voix: bool,
    pub voix_nom: String,
    pub voix_vitesse: f64,
    /// « voix », « toujours » ou « jamais » (config.toml seulement).
    pub confirmations: &'static str,
    /// « claude » ou « freefall ».
    pub cerveau: &'static str,
    pub connaissance: bool,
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
    /// Mots, toutes réunions comprises.
    pub nombre: usize,
    /// Titre de la réunion, ou « 2 réunions ».
    pub titre: String,
    /// La plus récente d'abord.
    pub restes: Vec<Reste>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reste {
    /// Nom du dossier de la réunion, comme dans la liste des réunions.
    pub dossier: String,
    pub titre: String,
    /// « aujourd'hui », « vendredi 25 décembre ».
    pub quand: String,
    pub nombre: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Mots {
    pub dossier: String,
    pub titre: String,
    pub quand: String,
    /// « Retenir ces noms pour les prochaines fois ».
    pub retenir: bool,
    /// Le son de la réunion est encore là.
    pub ecoute: bool,
    pub lignes: Vec<LigneMot>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LigneMot {
    pub id: u32,
    pub entendu: String,
    /// Vide : nom inconnu.
    pub proposition: String,
    pub fois: u32,
    pub avant: String,
    pub apres: String,
    pub courant: bool,
    pub deja_corrige: bool,
    pub remplacable: bool,
    /// Vide : à vérifier ; sinon « corrige », « juste » ou « ignore ».
    pub sort: &'static str,
    /// Bonne écriture, une fois corrigé.
    pub bon: String,
    /// Entré au vocabulaire.
    pub retenu: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Resume {
    pub dossier: String,
    /// « file », « attente » (une réunion est en cours), « redaction », « modele » (absent) ou « echec ».
    pub etape: &'static str,
    /// Sur 100.
    pub part: u8,
    pub texte: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Fin {
    /// « recherche » (des mots), « mots » ou « fini ».
    pub etape: &'static str,
    pub titre: String,
    pub detail: String,
    pub corriges: usize,
    pub retenus: usize,
    pub restants: usize,
    pub son_efface: bool,
}

pub fn mode(m: Mode) -> &'static str {
    match m {
        Mode::Coupe => "coupe",
        Mode::Dictee => "dictee",
        Mode::Pilote => "pilote",
    }
}

pub fn apparence(a: Apparence) -> &'static str {
    a.as_str()
}

pub fn transcrire(e: &EngineSettings) -> &'static str {
    match (e.prefer_gpu, e.gpu_slow_ms) {
        (false, _) => "cpu",
        (true, 0) => "gpu",
        (true, _) => "auto",
    }
}

/// Pourquoi la frappe en direct ne fait rien pour le moment (mêmes cas que sa bulle, `texte_apercu`).
pub fn apercu_empeche(b: &BackendState, malgache: bool, autre_pc: bool) -> &'static str {
    match b {
        _ if malgache => "Disponible seulement en français.",
        _ if autre_pc => "Indisponible quand un autre ordinateur fait la transcription.",
        BackendState::CpuFallback { .. } | BackendState::Unavailable { .. } | BackendState::Distant { .. } => "Demande la carte graphique de ce PC.",
        _ => "",
    }
}

impl From<&BackendState> for Moteur {
    fn from(b: &BackendState) -> Self {
        let (etat, detail) = match b {
            BackendState::Loading => ("demarrage", String::new()),
            BackendState::Gpu { device_name } => ("gpu", device_name.trim().to_string()),
            BackendState::CpuFallback { .. } => ("secours", b.motif()),
            BackendState::Distant { nom } => ("distant", nom.trim().to_string()),
            BackendState::Unavailable { .. } => ("panne", b.motif()),
        };
        Self { etat, detail }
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

/// Nom lisible d'un programme, d'après son fichier (« WINWORD.EXE » → « Word »). L'historique ne garde
/// que ce fichier : hors des applications courantes, son nom prend seulement une majuscule.
pub fn application(fichier: &str) -> String {
    const CONNUES: [(&str, &str); 24] = [
        ("winword", "Word"),
        ("excel", "Excel"),
        ("powerpnt", "PowerPoint"),
        ("onenote", "OneNote"),
        ("outlook", "Outlook"),
        ("olk", "Outlook"),
        ("ms-teams", "Teams"),
        ("notepad", "Bloc-notes"),
        ("notepad++", "Notepad++"),
        ("wordpad", "WordPad"),
        ("soffice.bin", "LibreOffice"),
        ("msedge", "Edge"),
        ("chrome", "Chrome"),
        ("firefox", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("explorer", "Explorateur de fichiers"),
        ("code", "Visual Studio Code"),
        ("windowsterminal", "Terminal"),
        ("powershell", "PowerShell"),
        ("pwsh", "PowerShell"),
        ("cmd", "Invite de commandes"),
        ("whatsapp.root", "WhatsApp"),
        ("sooavoice", "Sooavoice"),
    ];
    let nom = fichier.trim();
    let nom = match nom.len().checked_sub(4).and_then(|i| nom.split_at_checked(i)) {
        Some((n, ext)) if ext.eq_ignore_ascii_case(".exe") => n,
        _ => nom,
    };
    match CONNUES.iter().find(|(f, _)| nom.eq_ignore_ascii_case(f)) {
        Some((_, lisible)) => lisible.to_string(),
        None => crate::vocab::upper_first(nom),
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
            application: application(&e.app),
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
            version: VERSION,
            systeme: crate::sys::textes::CODE,
            capacites: crate::win::capacites(),
            textes: Textes::du_systeme(),
            mode: "dictee",
            apparence: "clair",
            moteur: Moteur { etat: "gpu", detail: "Carte d'exemple".into() },
            micro: Micro {
                liste: vec![UnMicro { id: "a".into(), nom: "Casque (exemple)".into() }, UnMicro { id: "b".into(), nom: "Webcam (exemple)".into() }],
                ..Default::default()
            },
            correction_auto: true,
            delai_silence: 2,
            apercu_direct: true,
            commandes: Commandes { colle: true, efface: true, efface_tout: true, entree: true, corrige: true, mots: 5 },
            suite_sans_majuscule: true,
            reunions: ReglagesReunions {
                verifier_mots: true,
                resumer: true,
                mon_nom: "Moi".into(),
                dossier: r"C:\Exemple\Documents\Sooavoice\Réunions".into(),
                dessus: true,
                ..Default::default()
            },
            reunion: Reunion { etat: "aucune", titre: String::new() },
            maj: Maj { active: true, resultat: "Sooavoice est à jour. Vérifié à 14:05.".into(), ..Default::default() },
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
            pilote: Pilote {
                disponible: true,
                touches: crate::win::ptt::noms(),
                voix: true,
                voix_nom: "F1".into(),
                voix_vitesse: 1.0,
                confirmations: "voix",
                cerveau: "claude",
                connaissance: true,
                ..Default::default()
            },
            historique_actif: true,
            historique_jours: 30,
            dictees: vec![
                d("4", "14:32", "Bonjour Tsiory, je vous envoie le devis corrigé avant ce soir.", "messagerie"),
                d("3", "14:20", "Pouvez-vous me confirmer la date de la visite ?", "messagerie"),
                d("2", "11:05", "Merci pour votre retour, la nouvelle page est en ligne.", "navigateur"),
                d("1", "10:41", "Penser à rappeler l'imprimeur pour les affiches.", "notepad"),
            ],
            a_verifier: AVerifier {
                nombre: 5,
                titre: "Point hebdo produit".into(),
                restes: vec![Reste { dossier: "a".into(), titre: "Point hebdo produit".into(), quand: "aujourd'hui".into(), nombre: 5 }],
            },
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
        assert_eq!((d[0].heure.as_str(), d[0].texte.as_str(), d[0].application.as_str()), ("14:05", "Un", "Bloc-notes"));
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

    #[test]
    fn frappe_en_direct_empechee() {
        let gpu = BackendState::Gpu { device_name: "g".into() };
        assert_eq!(apercu_empeche(&gpu, false, false), "");
        assert_eq!(apercu_empeche(&BackendState::Loading, false, false), "", "au démarrage, on ne sait pas encore");
        assert!(apercu_empeche(&gpu, true, false).contains("français"));
        assert!(apercu_empeche(&gpu, false, true).contains("autre ordinateur"));
        assert!(apercu_empeche(&BackendState::CpuFallback { reason: "x".into() }, false, false).contains("carte graphique"));
    }

    /// Les cinq états du moteur sont distincts pour la page.
    #[test]
    fn etats_du_moteur() {
        let tous = [
            BackendState::Loading,
            BackendState::Gpu { device_name: "g".into() },
            BackendState::CpuFallback { reason: "GPU trop occupé (médiane 1800 ms sur 5 phrases)".into() },
            BackendState::Distant { nom: "bureau".into() },
            BackendState::Unavailable { reason: "r".into() },
        ];
        let mut vus: Vec<_> = tous.iter().map(|b| Moteur::from(b).etat).collect();
        assert_eq!(Moteur::from(&tous[2]).detail, "la carte graphique est trop occupée");
        let absent = BackendState::CpuFallback { reason: "Bureau ne répond pas, transcription sur ce PC".into() };
        assert_eq!(Moteur::from(&absent).detail, "Bureau ne répond pas, transcription sur ce PC");
        // Aucun motif technique n'arrive tel quel à l'écran.
        for m in ["échec de l'inférence de chauffe GPU : x", "aucun GPU utilisable détecté", "erreur GPU pendant la transcription : CUDA", "CPU demandé", "VRAM insuffisante sur X : 1 Mo libres"] {
            let d = Moteur::from(&BackendState::CpuFallback { reason: m.into() }).detail;
            assert!(!d.is_empty() && !["GPU", "CPU", "VRAM", "CUDA"].iter().any(|x| d.contains(x)), "{m} : {d}");
        }
        vus.sort();
        vus.dedup();
        assert_eq!(vus.len(), 5);
    }
}
