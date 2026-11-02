//! Intervenants provisoires pendant la réunion (fenêtre en direct) : empreinte de chaque phrase
//! de la piste « les autres », regroupement en ligne (centres mobiles), et reconnaissance des voix
//! mémorisées. La passe finale refait tout proprement ; ceci ne sert qu'à l'affichage.

use super::diarize::Embedder;
use super::voiceprint::{self, Voiceprint};

/// Phrase trop courte pour une empreinte fiable : attribuée à l'intervenant précédent.
const MIN_EMBED_SAMPLES: usize = crate::types::SAMPLE_RATE as usize; // 1 s

#[derive(Debug, Clone, PartialEq)]
pub struct LiveLabel {
    /// 1, 2, 3… (« Intervenant N »).
    pub index: usize,
    /// Voix mémorisée reconnue.
    pub name: Option<String>,
    pub score: Option<f32>,
}

impl LiveLabel {
    pub fn display(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => format!("Intervenant {}", self.index),
        }
    }
}

struct Cluster {
    centroid: Vec<f32>,
    weight: f32,
    name: Option<(String, f32)>,
}

/// Regroupement en ligne : une phrase rejoint le centre le plus proche si la similarité dépasse
/// `threshold`, sinon ouvre un nouvel intervenant.
pub struct OnlineClusters {
    clusters: Vec<Cluster>,
    threshold: f32,
    last: Option<usize>,
}

impl OnlineClusters {
    pub fn new(threshold: f32) -> Self {
        Self { clusters: Vec::new(), threshold, last: None }
    }

    /// Index (0, 1, …) de l'intervenant pour cette empreinte (None = trop court : précédent).
    pub fn assign(&mut self, emb: Option<&[f32]>, weight: f32) -> usize {
        let Some(e) = emb else {
            return self.last.unwrap_or_else(|| {
                self.clusters.push(Cluster { centroid: Vec::new(), weight: 0.0, name: None });
                self.clusters.len() - 1
            });
        };
        let mut e = e.to_vec();
        voiceprint::l2_normalize(&mut e);
        let best = self
            .clusters
            .iter()
            .enumerate()
            .filter(|(_, c)| !c.centroid.is_empty())
            .map(|(i, c)| (i, voiceprint::cosine(&e, &c.centroid)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let i = match best {
            Some((i, s)) if s >= self.threshold => {
                let c = &mut self.clusters[i];
                for (a, x) in c.centroid.iter_mut().zip(&e) {
                    *a = (*a * c.weight + x * weight) / (c.weight + weight);
                }
                c.weight += weight;
                voiceprint::l2_normalize(&mut c.centroid);
                i
            }
            _ => {
                // Un intervenant ouvert sans empreinte (phrase courte en tête) la reçoit.
                if let Some(i) = self.clusters.iter().position(|c| c.centroid.is_empty()) {
                    self.clusters[i].centroid = e;
                    self.clusters[i].weight = weight;
                    i
                } else {
                    self.clusters.push(Cluster { centroid: e, weight, name: None });
                    self.clusters.len() - 1
                }
            }
        };
        self.last = Some(i);
        i
    }

    pub fn centroid(&self, i: usize) -> Option<&[f32]> {
        self.clusters.get(i).map(|c| c.centroid.as_slice()).filter(|c| !c.is_empty())
    }
}

/// Étiqueteur complet : empreinte (sherpa) + regroupement + voix mémorisées.
pub struct LiveLabeler {
    embedder: Option<Embedder>,
    clusters: OnlineClusters,
    prints: Vec<Voiceprint>,
    vp_threshold: f32,
}

impl LiveLabeler {
    pub fn new(embedder: Option<Embedder>, live_threshold: f32, prints: Vec<Voiceprint>, vp_threshold: f32) -> Self {
        let model = embedder.as_ref().map(|e| e.model_name.clone()).unwrap_or_default();
        let prints = prints.into_iter().filter(|p| p.model == model).collect();
        Self { embedder, clusters: OnlineClusters::new(live_threshold), prints, vp_threshold }
    }

    pub fn label(&mut self, samples: &[f32]) -> LiveLabel {
        let emb = match &self.embedder {
            Some(e) if samples.len() >= MIN_EMBED_SAMPLES => e.embed(samples),
            _ => None,
        };
        let i = self.clusters.assign(emb.as_deref(), samples.len() as f32 / crate::types::SAMPLE_RATE as f32);
        // Voix mémorisée : réévaluée sur le centre (plus stable qu'une phrase seule).
        if let Some(c) = self.clusters.centroid(i).map(|c| c.to_vec()) {
            let r = voiceprint::match_speakers(&[c], &self.prints, &self.prints.first().map(|p| p.model.clone()).unwrap_or_default(), self.vp_threshold);
            if let Some(m) = r.first() {
                self.clusters.clusters[i].name = m.matched.as_ref().map(|(_, n)| (n.clone(), m.best_score.unwrap_or(0.0)));
            }
        }
        let name = self.clusters.clusters.get(i).and_then(|c| c.name.clone());
        LiveLabel { index: i + 1, score: name.as_ref().map(|n| n.1), name: name.map(|n| n.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regroupement_en_ligne() {
        let mut c = OnlineClusters::new(0.7);
        assert_eq!(c.assign(None, 0.5), 0, "phrase courte en tête : intervenant ouvert");
        assert_eq!(c.assign(Some(&[1.0, 0.0, 0.0]), 2.0), 0, "première empreinte : même intervenant");
        assert_eq!(c.assign(Some(&[0.0, 1.0, 0.0]), 2.0), 1);
        assert_eq!(c.assign(Some(&[0.95, 0.1, 0.0]), 2.0), 0);
        assert_eq!(c.assign(None, 0.3), 0, "courte : la précédente");
        assert_eq!(c.assign(Some(&[0.0, 0.1, 1.0]), 2.0), 2);
        assert_eq!(c.assign(Some(&[0.05, 0.98, 0.0]), 2.0), 1);
    }
}
