//! Regroupement des intervenants APRÈS la diarisation sherpa-onnx, sur les empreintes des
//! morceaux transcrits (un morceau = une zone de parole d'un seul intervenant, ≤ 25 s).
//!
//! Pourquoi : sherpa regroupe les empreintes de fenêtres de 10 s par lien COMPLET (« complete
//! linkage ») sur la distance cosinus, coupé à `threshold` : deux fenêtres d'un même groupe ne
//! doivent jamais être à plus de `threshold` l'une de l'autre. Sur une vraie voix compressée
//! par une visio, des centaines de fenêtres varient assez pour qu'il y ait toujours une paire
//! trop éloignée : la voix est émiettée (50 « intervenants » pour une seule personne, réunion du
//! 02/11/2026). Sur une voix dégradée, sherpa forme aussi des groupes qui mélangent deux
//! personnes. On repart donc des empreintes des morceaux :
//!
//! 1. **re-fusion / estimation** ([`estimate_count`]) : regroupement hiérarchique à lien moyen
//!    des morceaux, tant que deux groupes ont une similarité moyenne ≥ `merge_similarity` ; le
//!    nombre de voix = groupes d'au moins `min_group_s` secondes ;
//! 2. **attribution** ([`fixed`], aussi utilisé pour « Ils étaient N ») : même regroupement des
//!    morceaux poursuivi jusqu'à N grands groupes, les petits (< `min_group_s`) rattachés au
//!    groupe le plus proche, puis réaffectation de chaque morceau au centroïde le plus proche
//!    ([`refine`]). Les groupes de sherpa ne servent qu'aux morceaux trop courts pour avoir une
//!    empreinte, et à découper la parole aux changements de voix.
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
    /// Similarité cosinus moyenne au-dessus de laquelle deux groupes de morceaux sont fusionnés
    /// (estimation du nombre de voix).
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

fn dist(u: &Unit, t: f64) -> f64 {
    if t < u.start {
        u.start - t
    } else if t > u.end {
        t - u.end
    } else {
        0.0
    }
}

/// Regroupement automatique : estimation du nombre de voix ([`estimate_count`]) puis même
/// attribution que le nombre fixé ([`fixed`]).
///
/// Mesuré (docs/MESURES.md) : fusionner les centroïdes des groupes de sherpa ne suffit pas, car
/// sur une voix dégradée sherpa forme des groupes qui MÉLANGENT déjà deux personnes (deux voix
/// féminines : 50 % juste avant tout regroupement) ; leurs centroïdes se ressemblent et tout
/// finit en un seul intervenant. On compte donc les voix au niveau des morceaux, puis la
/// réaffectation morceau par morceau de `fixed` sépare les groupes mélangés.
pub fn auto(units: &[Unit], labels: &[usize], s: &RegroupSettings) -> Vec<usize> {
    let n = estimate_count(units, s.merge_similarity, s.min_group_s);
    fixed(units, labels, n, s.min_group_s)
}

/// Nombre de voix : regroupement hiérarchique des morceaux (avec empreinte) à lien MOYEN pondéré
/// par la durée (similarité cosinus moyenne entre deux groupes, mise à jour de Lance-Williams),
/// arrêté quand les deux groupes les plus proches sont sous `link_similarity` ; on compte les
/// groupes d'au moins `min_group_s` secondes (au moins 1). Les petits groupes restants sont des
/// éclats (toux, « oui », bruit) que l'attribution rattachera.
pub fn estimate_count(units: &[Unit], link_similarity: f32, min_group_s: f64) -> usize {
    match upgma(units, Stop::Similarity(link_similarity), min_group_s) {
        Some((clusters, w)) => clusters.iter().zip(&w).filter(|(_, w)| **w >= min_group_s).count().max(1),
        None => count(&units.iter().map(|u| u.label).collect::<Vec<_>>()).max(1),
    }
}

/// Arrêt du regroupement hiérarchique.
#[derive(Debug, Clone, Copy)]
enum Stop {
    /// Quand les deux groupes les plus proches sont sous cette similarité moyenne.
    Similarity(f32),
    /// Quand il ne reste que N grands groupes (≥ `min_group_s`) ; les petits restants sont
    /// ensuite rattachés au grand le plus proche.
    BigCount(usize),
}

/// Regroupement hiérarchique à lien moyen pondéré par la durée, sur les morceaux qui ont une
/// empreinte. Renvoie les groupes (indices dans `units`) et leur durée, ou None sans empreinte.
fn upgma(units: &[Unit], stop: Stop, min_group_s: f64) -> Option<(Vec<Vec<usize>>, Vec<f64>)> {
    let idx: Vec<usize> = (0..units.len()).filter(|&i| units[i].embedding.is_some()).collect();
    let n = idx.len();
    if n == 0 {
        return None;
    }
    let emb: Vec<Vec<f32>> = idx
        .iter()
        .map(|&i| {
            let mut e = units[i].embedding.clone().unwrap_or_default();
            l2_normalize(&mut e);
            e
        })
        .collect();
    let mut w: Vec<f64> = idx.iter().map(|&i| units[i].seconds().max(0.1)).collect();
    let mut members: Vec<Vec<usize>> = idx.iter().map(|&i| vec![i]).collect();
    let mut alive = vec![true; n];
    let mut sim = vec![0f32; n * n];
    for i in 0..n {
        for j in i + 1..n {
            let s = cosine(&emb[i], &emb[j]);
            sim[i * n + j] = s;
            sim[j * n + i] = s;
        }
    }
    let big = |w: &[f64], alive: &[bool]| (0..n).filter(|&k| alive[k] && w[k] >= min_group_s).count();
    loop {
        if let Stop::BigCount(k) = stop
            && big(&w, &alive) <= k
            && (0..n).filter(|&i| alive[i]).count() <= k.max(1)
        {
            break;
        }
        let mut best: Option<(usize, usize, f32)> = None;
        for i in 0..n {
            if !alive[i] {
                continue;
            }
            for j in i + 1..n {
                if alive[j] && best.is_none_or(|(_, _, b)| sim[i * n + j] > b) {
                    best = Some((i, j, sim[i * n + j]));
                }
            }
        }
        let Some((a, b, s)) = best else { break };
        match stop {
            Stop::Similarity(t) if s < t => break,
            // Assez de grands groupes : on ne fusionne plus deux grands entre eux, seulement les
            // petits (rattachés au plus proche).
            Stop::BigCount(k) if big(&w, &alive) <= k && w[a] >= min_group_s && w[b] >= min_group_s => {
                // plus proche paire impliquant un petit groupe
                let mut best_small: Option<(usize, usize, f32)> = None;
                for i in 0..n {
                    if !alive[i] {
                        continue;
                    }
                    for j in i + 1..n {
                        if alive[j] && (w[i] < min_group_s || w[j] < min_group_s) && best_small.is_none_or(|(_, _, bs)| sim[i * n + j] > bs) {
                            best_small = Some((i, j, sim[i * n + j]));
                        }
                    }
                }
                match best_small {
                    Some((x, y, _)) => {
                        join(&mut sim, &mut w, &mut members, &mut alive, n, x, y);
                        continue;
                    }
                    None => break,
                }
            }
            _ => {}
        }
        join(&mut sim, &mut w, &mut members, &mut alive, n, a, b);
    }
    let clusters: Vec<(Vec<usize>, f64)> = (0..n).filter(|&i| alive[i]).map(|i| (members[i].clone(), w[i])).collect();
    Some(clusters.into_iter().unzip())
}

/// Fond le groupe `b` dans `a` (similarité moyenne pondérée, mise à jour de Lance-Williams).
fn join(sim: &mut [f32], w: &mut [f64], members: &mut [Vec<usize>], alive: &mut [bool], n: usize, a: usize, b: usize) {
    let (wa, wb) = (w[a], w[b]);
    for k in 0..n {
        if alive[k] && k != a && k != b {
            let v = ((wa * sim[a * n + k] as f64 + wb * sim[b * n + k] as f64) / (wa + wb)) as f32;
            sim[a * n + k] = v;
            sim[k * n + a] = v;
        }
    }
    w[a] = wa + wb;
    let moved = std::mem::take(&mut members[b]);
    members[a].extend(moved);
    alive[b] = false;
}

/// Nombre d'intervenants fixé à `n` (≥ 1) : regroupement hiérarchique des morceaux jusqu'à `n`
/// grands groupes, petits groupes rattachés au plus proche, puis réaffectation de chaque morceau
/// au centroïde le plus proche (quelques passes). Les morceaux sans empreinte suivent le groupe
/// majoritaire (en durée) des morceaux qui partageaient leur groupe de diarisation, sinon le
/// morceau voisin dans le temps. Moins de `n` voix distinctes : on garde ce qu'il y a.
pub fn fixed(units: &[Unit], labels: &[usize], n: usize, min_group_s: f64) -> Vec<usize> {
    let n = n.max(1);
    if n == 1 {
        return vec![0; units.len()];
    }
    let Some((clusters, _)) = upgma(units, Stop::BigCount(n), min_group_s) else {
        return renumber(units, labels);
    };
    const NONE: usize = usize::MAX;
    let mut out = vec![NONE; units.len()];
    for (c, m) in clusters.iter().enumerate() {
        for &i in m {
            out[i] = c;
        }
    }
    // Morceaux sans empreinte.
    for k in 0..units.len() {
        if out[k] != NONE {
            continue;
        }
        let mut votes: Vec<(usize, f64)> = Vec::new();
        for (j, u) in units.iter().enumerate() {
            if labels[j] == labels[k] && out[j] != NONE {
                match votes.iter_mut().find(|(c, _)| *c == out[j]) {
                    Some(v) => v.1 += u.seconds(),
                    None => votes.push((out[j], u.seconds())),
                }
            }
        }
        let pick = votes.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|(c, _)| c).or_else(|| {
            let mid = (units[k].start + units[k].end) / 2.0;
            (0..units.len()).filter(|&j| out[j] != NONE).min_by(|&a, &b| dist(&units[a], mid).total_cmp(&dist(&units[b], mid))).map(|j| out[j])
        });
        out[k] = pick.unwrap_or(0);
    }
    let out = refine(units, &out, 5);
    renumber(units, &out)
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
    fn absorption_des_petits_groupes() {
        // Deux voix (≈ x, ≈ y) bien fournies, et deux éclats courts : l'un proche de y, l'autre
        // à part (toux, bruit) ; un morceau trop court pour avoir une empreinte.
        let mut units = Vec::new();
        for k in 0..8 {
            units.push(u(k as f64 * 20.0, 8.0, 0, Some([1.0, 0.05 * (k % 3) as f32, 0.0])));
            units.push(u(k as f64 * 20.0 + 10.0, 8.0, 1, Some([0.05 * (k % 3) as f32, 1.0, 0.0])));
        }
        units.push(u(200.0, 3.0, 2, Some([0.2, 0.9, 0.3]))); // proche de y
        units.push(u(210.0, 2.0, 3, Some([0.3, 0.3, 1.0]))); // à part, trop court pour compter
        units.push(u(215.0, 0.6, 1, None)); // sans empreinte : suit son groupe de diarisation (1 ≈ y)
        let labels: Vec<usize> = units.iter().map(|u| u.label).collect();
        assert_eq!(estimate_count(&units, 0.6, 20.0), 2, "les éclats ne comptent pas comme des voix");
        let a = auto(&units, &labels, &RegroupSettings { min_group_s: 20.0, merge_similarity: 0.6 });
        assert_eq!(count(&a), 2);
        let (x, y) = (a[0], a[1]);
        assert_ne!(x, y);
        assert_eq!(a[16], y, "éclat proche de y rattaché à y");
        assert!(a[17] == x || a[17] == y, "éclat isolé rattaché à une des deux voix");
        assert_eq!(a[18], y, "morceau sans empreinte : groupe majoritaire de sa diarisation");
        // Sans seuil de durée, l'éclat isolé compte comme une voix.
        assert_eq!(estimate_count(&units, 0.6, 0.0), 3);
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
    fn re_fusion_et_estimation_du_nombre_de_voix() {
        // Deux voix (≈ x et ≈ y), groupes de sherpa MÉLANGÉS : chaque groupe contient les deux.
        let mut units = Vec::new();
        for k in 0..40 {
            let j = (k % 5) as f32 * 0.05;
            let e = if k % 2 == 0 { [1.0, j, 0.1] } else { [j, 1.0, 0.1] };
            units.push(u(k as f64 * 6.0, 5.0, k % 4, Some(e)));
        }
        units.push(u(300.0, 2.0, 9, Some([0.0, 0.0, 1.0]))); // éclat isolé, trop court
        assert_eq!(estimate_count(&units, 0.6, 20.0), 2);
        assert_eq!(estimate_count(&units, 0.6, 0.0), 3, "l'éclat compte sans seuil de durée");
        let labels: Vec<usize> = units.iter().map(|u| u.label).collect();
        let a = auto(&units, &labels, &RegroupSettings { min_group_s: 20.0, merge_similarity: 0.6 });
        assert_eq!(count(&a), 2);
        // chaque voix dans un seul groupe
        for parity in 0..2 {
            let l: Vec<usize> = (0..40).filter(|k| k % 2 == parity).map(|k| a[k]).collect();
            assert!(l.iter().all(|x| *x == l[0]), "voix {parity} éclatée : {l:?}");
        }
        assert_ne!(a[0], a[1]);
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
