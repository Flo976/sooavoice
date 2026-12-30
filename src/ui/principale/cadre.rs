//! La grande fenêtre et celle de fin de réunion, sans appel au système : taille, place, couleurs.

use super::Evenement;
use crate::types::AppEvent;
use crate::ui::theme::Rgb;

pub const CLASSE: &str = "SooavoiceMain";
/// Taille à l'ouverture et taille minimale (px à 100 %, bordures comprises).
pub const TAILLE: (i32, i32) = (1160, 760);
pub const MINIMUM: (i32, i32) = (900, 600);

/// Ce que montre la fenêtre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Genre {
    Principale,
    /// Fin de réunion, après l'écran des noms (`ui::forms`), dont elle reprend la taille.
    Fin,
}

impl Genre {
    pub(super) fn taille(self) -> (i32, i32) {
        if self == Genre::Fin { (760, 700) } else { TAILLE }
    }
    pub(super) fn minimum(self) -> (i32, i32) {
        if self == Genre::Fin { (600, 480) } else { MINIMUM }
    }
    pub(super) fn evenement(self, e: Evenement) -> AppEvent {
        if self == Genre::Fin { AppEvent::Fin(e) } else { AppEvent::Principale(e) }
    }
}

/// x, y, largeur, hauteur (pixels écran).
pub type Place = (i32, i32, i32, i32);

/// Fond de la page (`--bg` de app.css) : la fenêtre a la même couleur avant qu'elle ne s'affiche.
pub fn fond(sombre: bool) -> Rgb {
    if sombre { Rgb::hex(0x12151c) } else { Rgb::hex(0xffffff) }
}

/// Texte de la barre de titre (`--t2`).
pub fn texte_titre(sombre: bool) -> Rgb {
    if sombre { Rgb::hex(0xbac2d0) } else { Rgb::hex(0x334262) }
}

/// Place à l'ouverture : la place retenue si sa barre de titre est encore sur un écran, ramenée
/// dans cet écran ; sinon centrée sur le premier. `zones` : zones de travail, la principale d'abord.
pub fn placer(retenue: Option<Place>, zones: &[Place], taille: (i32, i32), minimum: (i32, i32)) -> Place {
    let premiere = zones.first().copied().unwrap_or((0, 0, taille.0, taille.1));
    let dans = |v: i32, min: i32, max: i32| v.min(max).max(min.min(max));
    if let Some((x, y, l, h)) = retenue {
        // Le milieu de la barre de titre : c'est par là qu'on rattrape une fenêtre.
        let (px, py) = (x as i64 + l as i64 / 2, y as i64 + 16);
        let zone = zones.iter().find(|z| px >= z.0 as i64 && px < z.0 as i64 + z.2 as i64 && py >= z.1 as i64 && py < z.1 as i64 + z.3 as i64);
        if let Some(z) = zone {
            let (l, h) = (dans(l, minimum.0, z.2), dans(h, minimum.1, z.3));
            return (x.min(z.0 + z.2 - l).max(z.0), y.min(z.1 + z.3 - h).max(z.1), l, h);
        }
    }
    let (l, h) = (taille.0.min(premiere.2), taille.1.min(premiere.3));
    (premiere.0 + (premiere.2 - l) / 2, premiere.1 + (premiere.3 - h) / 2, l, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ECRANS: [Place; 2] = [(0, 0, 1920, 1040), (1920, 0, 1280, 984)];

    #[test]
    fn premiere_ouverture_centree_et_reduite_au_petit_ecran() {
        assert_eq!(placer(None, &ECRANS, TAILLE, MINIMUM), (380, 140, 1160, 760));
        assert_eq!(placer(None, &[(0, 0, 1024, 700)], TAILLE, MINIMUM), (0, 0, 1024, 700));
        assert_eq!(placer(None, &[], TAILLE, MINIMUM), (0, 0, 1160, 760));
    }

    #[test]
    fn place_retenue_gardee_ou_rattrapee() {
        let p = |r| placer(Some(r), &ECRANS, TAILLE, MINIMUM);
        assert_eq!(p((100, 50, 1000, 700)), (100, 50, 1000, 700));
        assert_eq!(p((2000, 50, 1000, 700)), (2000, 50, 1000, 700), "second écran");
        assert_eq!(p((-500, 50, 1160, 760)), (0, 50, 1160, 760), "dépasse à gauche");
        assert_eq!(p((100, 50, 10, 10)), (100, 50, 900, 600), "trop petite");
        assert_eq!(p((100, 50, 1700, 9000)).3, 1040, "plus haute que l'écran");
        let centre = placer(None, &ECRANS, TAILLE, MINIMUM);
        assert_eq!(p((9000, 50, 1160, 760)), centre, "écran débranché");
        assert_eq!(p((i32::MIN, i32::MAX, i32::MAX, i32::MIN)), centre, "valeurs absurdes de config.toml");
    }

    /// La fenêtre, sa barre de titre et la page ont les mêmes couleurs.
    #[test]
    fn memes_couleurs_que_la_page() {
        let css = include_str!("../../../assets/interface/app.css");
        let (clair, sombre) = css.split_once("[data-theme=sombre]").unwrap();
        for (bloc, d) in [(clair, false), (sombre, true)] {
            for (jeton, c) in [("--bg:", fond(d)), ("--t2:", texte_titre(d))] {
                let v = bloc.split(jeton).nth(1).unwrap().split(';').next().unwrap();
                assert_eq!(v, format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2), "{jeton} sombre={d}");
            }
        }
    }
}
