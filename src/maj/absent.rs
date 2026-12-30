//! Hors de Windows : la recherche d'une version plus récente n'est pas encore portée, et le remplacement en
//! un clic n'est pas prévu pour la première version.

fn echec() -> super::Echec {
    super::Echec::Relais(crate::sys::pas_encore("mise à jour"))
}

pub mod reseau {
    use super::super::{Echec, publication::Publication};

    /// Sans valeur tant que `nouveau` n'est pas porté.
    pub enum Reseau {}

    impl Reseau {
        pub fn nouveau() -> Result<Self, Echec> {
            Err(super::echec())
        }
        pub fn derniere_publication(&self) -> Result<Option<Publication>, Echec> {
            match *self {}
        }
    }
}

pub mod paquet {
    use super::super::{Annule, Echec, publication::Publication};
    use super::reseau::Reseau;

    /// Sans valeur : aucun installateur n'est téléchargé.
    #[derive(Debug)]
    pub enum Paquet {}

    pub fn telecharger(r: &Reseau, _p: &Publication, _annule: &Annule, _progression: &dyn Fn(u64)) -> Result<Paquet, Echec> {
        match *r {}
    }

    /// Aucune mise à jour précédente n'a rien laissé.
    pub fn nettoyer(_avant: std::time::SystemTime) {}
}

pub mod relais {
    use super::super::{Annule, Echec, Envoi};
    use super::paquet::Paquet;
    use std::path::Path;
    use std::sync::{Arc, OnceLock};

    pub const COMMANDE: &str = "maj-relais";
    pub const OPTION: &str = "--apres-maj=";
    pub static RETOUR: OnceLock<u32> = OnceLock::new();

    /// Sans valeur : aucun relais n'est lancé.
    #[derive(Debug)]
    pub enum Attente {}

    impl Attente {
        pub fn installer(&self) -> bool {
            match *self {}
        }
        pub fn vu(&self) {
            match *self {}
        }
    }

    pub fn preparer(_op: u64, paquet: Paquet, _exe: &Path, _annule: &Annule, _envoi: Envoi) -> Result<Arc<Attente>, Echec> {
        match paquet {}
    }

    /// Code de sortie d'une commande refusée.
    pub fn executer(_args: &[String]) -> i32 {
        2
    }
}
