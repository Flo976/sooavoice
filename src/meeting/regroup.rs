//! Regroupement des intervenants APRÈS la diarisation sherpa-onnx, sur les empreintes des
//! morceaux transcrits (un morceau = une zone de parole d'un seul intervenant, ≤ 25 s).
//!
//! Pourquoi : sherpa regroupe les empreintes de fenêtres de 10 s par lien COMPLET (« complete
//! linkage ») sur la distance cosinus, coupé à `threshold` : deux fenêtres d'un même groupe ne
//! doivent jamais être à plus de `threshold` l'une de l'autre. Sur une vraie voix compressée
//! par une visio, des centaines de fenêtres varient assez pour qu'il y ait toujours une paire
//! trop éloignée : la voix est émiettée (50 « intervenants » pour une seule personne, réunion du
//! 02/11/2026). On reprend donc les groupes de sherpa et :
//!
//! 1. **re-fusion** : tant que deux groupes ont des centroïdes (moyenne des empreintes de leurs
//!    morceaux, pondérée par la durée) assez proches (similarité ≥ `merge_similarity`), ils sont
//!    fusionnés ;
//! 2. **absorption** : un groupe de moins de `min_group_s` secondes de parole est rattaché au
//!    grand groupe dont le centroïde est le plus proche (s'il existe un grand groupe) ;
//! 3. **nombre fixé** (« Ils étaient N ») : fusion des groupes les plus proches jusqu'à N, puis
//!    quelques passes de réaffectation des morceaux au centroïde le plus proche.
//!
//! Tout se fait sur des empreintes déjà calculées : refaire le regroupement prend quelques
//! millisecondes (pas de nouvelle segmentation ni de nouvelle transcription).

use super::voiceprint::{cosine, l2_normalize};

/// Un morceau de la piste système, avec son groupe courant.
#[derive(Debug, Clone, PartialEq)]
pub struct Unit {
    pub start: f64,
    pub end: f64,
    /// Groupe donné par la diarisation (0, 1, 2…).
    pub label: usize,
    /// Empreinte du morceau (None : trop court).
    pub embedding: Option<Vec<f32>>,
}

impl Unit {
    pub fn seconds(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

/// Réglages du regroupement automatique.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegroupSettings {
    /// Groupe plus court que ça (secondes de parole cumulées) : rattaché à un grand groupe.
    pub min_group_s: f64,
    /// Similarité cosinus des centroïdes au-dessus de laquelle deux groupes sont fusionnés.
    pub merge_similarity: f32,
}

/// Groupe en cours de calcul : somme pondérée des empreintes, durée.
#[derive(Debug, Clone)]
struct Group {
    label: usize,
    sum: Option<Vec<f32>>,
    weight: f64,
    seconds: f64,
}

impl Group {
    fn centroid(&self) -> Option<Vec<f32>> {
        let mut c = self.sum.clone()?;
        l2_normalize(&mut c);
        Some(c)
    }
    fn absorb(&mut self, o: &Group) {
        self.seconds += o.seconds;
        self.weight += o.weight;
        match (&mut self.sum, &o.sum) {
            (Some(a), Some(b)) if a.len() == b.len() => a.iter_mut().zip(b).for_each(|(x, y)| *x += y),
            (None, Some(b)) => self.sum = Some(b.clone()),
            _ => {}
        }
    }
}

fn groups_of(units: &[Unit], labels: &[usize]) -> Vec<Group> {
    let mut gs: Vec<Group> = Vec::new();
    for (u, &l) in units.iter().zip(labels) {
        let i = match gs.iter().position(|g| g.label == l) {
            Some(i) => i,
            None => {
                gs.push(Group { label: l, sum: None, weight: 0.0, seconds: 0.0 });
                gs.len() - 1
            }
        };
        let g = &mut gs[i];
        g.seconds += u.seconds();
        if let Some(e) = &u.embedding {
            let mut e = e.clone();
            l2_normalize(&mut e);
            let w = u.seconds().max(0.1);
            e.iter_mut().for_each(|x| *x *= w as f32);
            match &mut g.sum {
                Some(s) if s.len() == e.len() => s.iter_mut().zip(&e).for_each(|(a, b)| *a += b),
                Some(_) => {}
                None => g.sum = Some(e),
            }
            g.weight += w;
        }
    }
    gs
}

/// Remplace le groupe `from` par `to` dans les étiquettes.
fn relabel(labels: &mut [usize], from: usize, to: usize) {
    labels.iter_mut().filter(|l| **l == from).for_each(|l| *l = to);
}

/// Renumérote 0, 1, 2… dans l'ordre de première prise de parole (morceaux triés par début).
pub fn renumber(units: &[Unit], labels: &[usize]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by(|&a, &b| units[a].start.total_cmp(&units[b].start));
    let mut map: Vec<(usize, usize)> = Vec::new();
    for &i in &order {
        if !map.iter().any(|(o, _)| *o == labels[i]) {
            map.push((labels[i], map.len()));
        }
    }
    labels.iter().map(|l| map.iter().find(|(o, _)| o == l).map(|(_, n)| *n).unwrap_or(0)).collect()
}

/// Paire de groupes (indices dans `gs`) aux centroïdes les plus proches, avec leur similarité.
fn closest_pair(gs: &[Group]) -> Option<(usize, usize, f32)> {
    let cs: Vec<Option<Vec<f32>>> = gs.iter().map(Group::centroid).collect();
    let mut best: Option<(usize, usize, f32)> = None;
    for i in 0..gs.len() {
        for j in i + 1..gs.len() {
            let (Some(a), Some(b)) = (&cs[i], &cs[j]) else { continue };
            let s = cosine(a, b);
            if best.is_none_or(|(_, _, bs)| s > bs) {
                best = Some((i, j, s));
            }
        }
    }
    best
}

/// Fusionne les deux groupes `i` et `j` de `gs` (et les étiquettes) : le plus long garde son nom.
fn merge(gs: &mut Vec<Group>, labels: &mut [usize], i: usize, j: usize) {
    let (keep, gone) = if gs[i].seconds >= gs[j].seconds { (i, j) } else { (j, i) };
    let g = gs[gone].clone();
    relabel(labels, g.label, gs[keep].label);
    gs[keep].absorb(&g);
    gs.remove(gone);
}

/// Re-fusion agglomérative : fusionne les groupes dont les centroïdes ont une similarité
/// ≥ `threshold`, les plus proches d'abord, centroïdes recalculés après chaque fusion.
pub fn merge_similar(units: &[Unit], labels: &[usize], threshold: f32) -> Vec<usize> {
    let mut labels = labels.to_vec();
    let mut gs = groups_of(units, &labels);
    while let Some((i, j, s)) = closest_pair(&gs) {
        if s < threshold {
            break;
        }
        merge(&mut gs, &mut labels, i, j);
    }
    labels
}

/// Absorption des petits groupes (< `min_s` secondes) par le grand groupe au centroïde le plus
/// proche. Sans grand groupe, rien ne change. Un petit groupe sans empreinte (que des morceaux
/// trop courts) : chaque morceau prend le groupe du grand morceau le plus proche dans le temps.
pub fn absorb_small(units: &[Unit], labels: &[usize], min_s: f64) -> Vec<usize> {
    let mut labels = labels.to_vec();
    let gs = groups_of(units, &labels);
    let big: Vec<&Group> = gs.iter().filter(|g| g.seconds >= min_s).collect();
    if big.is_empty() {
        return labels;
    }
    let big_c: Vec<(usize, Option<Vec<f32>>)> = big.iter().map(|g| (g.label, g.centroid())).collect();
    let big_labels: Vec<usize> = big.iter().map(|g| g.label).collect();
    let original = labels.clone();
    for g in gs.iter().filter(|g| g.seconds < min_s) {
        let target = g.centroid().and_then(|c| {
            big_c
                .iter()
                .filter_map(|(l, bc)| bc.as_ref().map(|bc| (*l, cosine(&c, bc))))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(l, _)| l)
        });
        match target {
            Some(t) => relabel(&mut labels, g.label, t),
            None => {
                // Au plus proche dans le temps parmi les morceaux des grands groupes.
                for k in 0..units.len() {
                    if original[k] != g.label {
                        continue;
                    }
                    let mid = (units[k].start + units[k].end) / 2.0;
                    let near = (0..units.len()).filter(|&m| big_labels.contains(&original[m])).min_by(|&a, &b| {
                        dist(&units[a], mid).total_cmp(&dist(&units[b], mid))
                    });
                    if let Some(m) = near {
                        labels[k] = original[m];
                    }
                }
            }
        }
    }
    labels
}

fn dist(u: &Unit, t: f64) -> f64 {
    if t < u.start {
        u.start - t
    } else if t > u.end {
        t - u.end
    } else {
        0.0
    }
}

/// Regroupement automatique : re-fusion puis absorption, renuméroté.
pub fn auto(units: &[Unit], labels: &[usize], s: &RegroupSettings) -> Vec<usize> {
    let l = merge_similar(units, labels, s.merge_similarity);
    let l = absorb_small(units, &l, s.min_group_s);
    renumber(units, &l)
}

/// Nombre d'intervenants fixé à `n` (≥ 1) : petits groupes absorbés si assez de grands groupes,
/// fusion des groupes les plus proches jusqu'à `n`, puis réaffectation des morceaux au
/// centroïde le plus proche (quelques passes). Moins de `n` groupes au départ : on garde ce
/// qu'il y a (on ne peut pas inventer une voix).
pub fn fixed(units: &[Unit], labels: &[usize], n: usize, min_group_s: f64) -> Vec<usize> {
    let n = n.max(1);
    if n == 1 {
        return vec![0; units.len()];
    }
    let mut labels = labels.to_vec();
    let big = groups_of(units, &labels).iter().filter(|g| g.seconds >= min_group_s).count();
    if big >= n {
        labels = absorb_small(units, &labels, min_group_s);
    }
    let mut gs = groups_of(units, &labels);
    while gs.len() > n {
        match closest_pair(&gs) {
            Some((i, j, _)) => merge(&mut gs, &mut labels, i, j),
            None => {
                // Groupes sans empreinte : les plus courts vont au plus long.
                gs.sort_by(|a, b| b.seconds.total_cmp(&a.seconds));
                let last = gs.len() - 1;
                merge(&mut gs, &mut labels, 0, last);
            }
        }
    }
    labels = refine(units, &labels, 5);
    renumber(units, &labels)
}

/// Réaffecte chaque morceau (avec empreinte) au centroïde le plus proche, `passes` fois ; un
/// groupe n'est jamais vidé.
pub fn refine(units: &[Unit], labels: &[usize], passes: usize) -> Vec<usize> {
    let mut labels = labels.to_vec();
    for _ in 0..passes {
        let gs = groups_of(units, &labels);
        let cs: Vec<(usize, Vec<f32>)> = gs.iter().filter_map(|g| g.centroid().map(|c| (g.label, c))).collect();
        if cs.len() < 2 {
            break;
        }
        let mut changed = false;
        let mut count: Vec<(usize, usize)> = gs.iter().map(|g| (g.label, labels.iter().filter(|l| **l == g.label).count())).collect();
        for (k, u) in units.iter().enumerate() {
            let Some(e) = &u.embedding else { continue };
            let best = cs.iter().map(|(l, c)| (*l, cosine(e, c))).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(l, _)| l);
            if let Some(b) = best
                && b != labels[k]
            {
                let cur = count.iter_mut().find(|(l, _)| *l == labels[k]).map(|(_, c)| c);
                if let Some(c) = cur {
                    if *c <= 1 {
                        continue;
                    }
                    *c -= 1;
                }
                if let Some((_, c)) = count.iter_mut().find(|(l, _)| *l == b) {
                    *c += 1;
                }
                labels[k] = b;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    labels
}

/// Nombre de groupes distincts.
pub fn count(labels: &[usize]) -> usize {
    let mut v = labels.to_vec();
    v.sort_unstable();
    v.dedup();
    v.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Morceau de `secs` secondes à `start`, empreinte `e` (bruitée autour d'une direction).
    fn u(start: f64, secs: f64, label: usize, e: Option<[f32; 3]>) -> Unit {
        Unit { start, end: start + secs, label, embedding: e.map(|e| e.to_vec()) }
    }

    #[test]
    fn re_fusion_des_centroides_proches() {
        // Groupes 0 et 1 : même voix (≈ x), groupe 2 : autre voix (≈ y).
        let units = vec![
            u(0.0, 10.0, 0, Some([1.0, 0.1, 0.0])),
            u(10.0, 10.0, 1, Some([0.95, 0.2, 0.05])),
            u(20.0, 10.0, 2, Some([0.1, 1.0, 0.0])),
            u(30.0, 10.0, 0, Some([1.0, 0.0, 0.1])),
        ];
        let labels: Vec<usize> = units.iter().map(|u| u.label).collect();
        let m = renumber(&units, &merge_similar(&units, &labels, 0.8));
        assert_eq!(m, vec![0, 0, 1, 0]);
        // seuil trop haut : rien ne bouge
        let m = merge_similar(&units, &labels, 0.999);
        assert_eq!(count(&m), 3);
    }

    #[test]
    fn absorption_des_petits_groupes() {
        let units = vec![
            u(0.0, 15.0, 0, Some([1.0, 0.0, 0.0])),
            u(15.0, 15.0, 0, Some([1.0, 0.1, 0.0])),
            u(30.0, 25.0, 1, Some([0.0, 1.0, 0.0])),
            u(60.0, 3.0, 2, Some([0.2, 0.9, 0.3])), // petit, proche de 1
            u(70.0, 2.0, 3, Some([0.9, 0.1, 0.4])), // petit, proche de 0
            u(80.0, 0.6, 4, None),                  // petit sans empreinte : grand morceau le plus proche dans le temps (30-55 s)
        ];
        let labels: Vec<usize> = units.iter().map(|u| u.label).collect();
        let a = absorb_small(&units, &labels, 20.0);
        assert_eq!(a, vec![0, 0, 1, 1, 0, 1]);
        // aucun grand groupe : rien ne change
        let a = absorb_small(&units, &labels, 1000.0);
        assert_eq!(a, labels);
    }

    #[test]
    fn auto_une_seule_voix_emiettee() {
        // Une seule personne, voix variable, émiettée en 12 groupes par la diarisation.
        let mut units = Vec::new();
        for k in 0..60 {
            let j = (k % 7) as f32 * 0.08;
            units.push(u(k as f64 * 5.0, 4.0, k % 12, Some([1.0, j, 0.3 - j])));
        }
        let labels: Vec<usize> = units.iter().map(|u| u.label).collect();
        let a = auto(&units, &labels, &RegroupSettings { min_group_s: 20.0, merge_similarity: 0.5 });
        assert_eq!(count(&a), 1);
    }

    #[test]
    fn nombre_fixe() {
        let units = vec![
            u(0.0, 10.0, 0, Some([1.0, 0.0, 0.0])),
            u(10.0, 10.0, 1, Some([0.0, 1.0, 0.0])),
            u(20.0, 10.0, 2, Some([0.0, 0.0, 1.0])),
            u(30.0, 10.0, 3, Some([0.9, 0.1, 0.0])),
            u(40.0, 1.0, 4, Some([0.1, 0.9, 0.0])),
        ];
        let labels: Vec<usize> = units.iter().map(|u| u.label).collect();
        // N = 1 : tout le monde ensemble
        assert_eq!(fixed(&units, &labels, 1, 20.0), vec![0; 5]);
        // N = 3 : 0 et 3 ensemble, 1 et 4 ensemble, 2 seul
        let f = fixed(&units, &labels, 3, 20.0);
        assert_eq!(f, vec![0, 1, 2, 0, 1]);
        // N = 2
        assert_eq!(count(&fixed(&units, &labels, 2, 20.0)), 2);
        // plus que de groupes : inchangé
        assert_eq!(count(&fixed(&units, &labels, 9, 20.0)), 5);
    }

    #[test]
    fn reaffectation_ne_vide_aucun_groupe() {
        let units = vec![u(0.0, 10.0, 0, Some([1.0, 0.0, 0.0])), u(10.0, 1.0, 1, Some([0.9, 0.1, 0.0])), u(20.0, 10.0, 0, Some([1.0, 0.0, 0.0]))];
        let r = refine(&units, &[0, 1, 0], 5);
        assert_eq!(count(&r), 2);
    }

    #[test]
    fn renumerotation_par_ordre_de_parole() {
        let units = vec![u(5.0, 1.0, 7, None), u(1.0, 1.0, 3, None), u(9.0, 1.0, 7, None)];
        assert_eq!(renumber(&units, &[7, 3, 7]), vec![1, 0, 1]);
    }
}
