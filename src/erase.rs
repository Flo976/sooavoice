//! « Sooaclean » : tampon de ce que Sooavoice a tapé dans le contexte courant, et calcul de
//! l'effacement (fonctions pures, testables sans Windows).
//!
//! Principe de sûreté : Sooavoice n'efface QUE ce qu'il a lui-même tapé, dans le contexte où il l'a
//! tapé (même fenêtre, même contrôle avec le focus, aucune frappe ni aucun clic de l'utilisateur
//! depuis, écoute non relancée). Le calcul ne demande jamais plus de Retour arrière que de
//! caractères tapés : en cas de doute, il en demande MOINS (un reste visible plutôt que du texte de
//! l'utilisateur effacé).
//!
//! Nombre de Retour arrière : un par « groupe » (caractère de base + marques combinantes, liaisons
//! ZWJ, sélecteurs de variante, modificateurs de couleur de peau, paires de drapeaux). Selon les
//! applications, un Retour arrière efface un groupe entier (navigateurs, Word), un caractère
//! (Bloc-notes) ou une unité UTF-16 (vieux contrôles) : jamais PLUS d'un groupe. Compter les groupes
//! est donc le seul choix qui n'efface jamais au-delà, au prix d'un reste possible (fragment
//! d'emoji) dans les applications qui effacent moins.

use crate::types::LastInjection;
pub use sooavoice_proto::erase::{ContextBuffer, EraseScope, MAX_BUFFER_CHARS, clusters, composed_risk, is_extender, plan};

/// Contexte de frappe : tant qu'il ne change pas, le curseur est juste après le texte tapé.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypingContext {
    /// Fenêtre au premier plan.
    pub hwnd: isize,
    /// Contrôle qui a le focus clavier dans cette fenêtre (0 = inconnu).
    pub focus: isize,
    /// Compteur des saisies réelles de l'utilisateur (`userinput::seq`).
    pub input_seq: u64,
    /// Numéro d'activation de l'écoute (incrémenté à chaque mise en route).
    pub epoch: u64,
}

/// Ce que Sooavoice a tapé dans le contexte courant.
#[derive(Debug, Default)]
pub struct TypedBuffer {
    buf: ContextBuffer<TypingContext>,
    /// Dernière injection AVANT le début du tampon (phrase jointe au texte précédent) : rendue à
    /// `last` quand tout le tampon est effacé, pour que l'espace de jonction reste juste.
    before: Option<LastInjection>,
    /// Début (octets) de chaque segment tapé, dans l'ordre (une réécriture du correcteur compte
    /// pour un segment).
    segments: Vec<usize>,
    /// « Corrigé jusqu'ici » (octets) : le correcteur (« Amboary », mode auto) a déjà jugé ce qui
    /// précède et ne le reprend jamais.
    corrige: usize,
    /// Segments dictés en malgache (début, fin en octets) : le correcteur, français, ne reprend
    /// jamais l'un d'eux ni ce qui le précède (il s'arrête à la première phrase malgache en
    /// remontant).
    malgache: Vec<(usize, usize)>,
}

impl TypedBuffer {
    pub fn clear(&mut self) {
        self.buf.clear();
        self.before = None;
        self.segments.clear();
        self.corrige = 0;
        self.malgache.clear();
    }

    /// Ce qui reste à corriger dans `ctx` : (octet de début, texte) après la marque « corrigé
    /// jusqu'ici » et après le dernier segment en malgache, ou `None` (contexte changé, rien de
    /// neuf, ou seulement des blancs).
    pub fn a_corriger(&self, ctx: &TypingContext) -> Option<(usize, &str)> {
        let t = self.buf.text_in(ctx)?;
        let debut = self.corrige.max(self.malgache.iter().map(|&(_, f)| f).max().unwrap_or(0));
        let reste = t.get(debut..)?;
        (!reste.trim().is_empty()).then_some((debut, reste))
    }

    /// Le correcteur a jugé le texte jusqu'à `fin` (octets) dans `ctx` : il ne le reprendra plus.
    /// Sans effet si le contexte a changé ; la marque n'avance jamais au-delà du texte ni ne recule.
    pub fn marquer_corrige(&mut self, fin: usize, ctx: &TypingContext) {
        if let Some(t) = self.buf.text_in(ctx) {
            let mut fin = fin.min(t.len());
            while !t.is_char_boundary(fin) {
                fin -= 1;
            }
            self.corrige = self.corrige.max(fin);
        }
    }

    /// Segments tapés qui commencent à `octet` ou après.
    pub fn segments_depuis(&self, octet: usize) -> usize {
        self.segments.iter().filter(|&&s| s >= octet).count()
    }

    /// Réécriture réussie de tout ce qui suit `keep` (octets) par `nouveau`, dans `ctx` (après
    /// Retour arrière puis frappe : comme `truncate` suivi de `record`, mais sans toucher à ce
    /// qui précède le tampon). Le texte réécrit compte pour un segment.
    pub fn reecrire(&mut self, keep: usize, nouveau: &str, ctx: TypingContext) {
        self.truncate_marks(keep);
        self.buf.truncate(keep, ctx);
        // Même contexte : ce qui précédait le tampon reste ce qui le précède (sauf débordement).
        if self.record_marks(ctx, nouveau) {
            self.before = None;
        }
    }

    /// Dernière injection correspondant à la fin du tampon (jonction de la phrase suivante).
    pub fn last_injection(&self, ctx: TypingContext, at: std::time::Instant, join_seq: u64) -> Option<LastInjection> {
        match self.buf.last_char() {
            Some(c) => Some(LastInjection { hwnd: ctx.hwnd, at, last_char: Some(c), focus: ctx.focus, input_seq: join_seq }),
            None => self.before.clone().map(|b| LastInjection { at, input_seq: join_seq, ..b }),
        }
    }

    /// Ajoute `sent` au tampon en tenant à jour segments et marque (débordement : le début oublié
    /// décale tout ; nouveau départ : plus rien de corrigé). Vrai si le tampon a été remis à zéro.
    fn record_marks(&mut self, ctx: TypingContext, sent: &str) -> bool {
        let avant = self.buf.text_in(&ctx).map(str::len);
        let restarted = self.buf.record(ctx, sent);
        let apres = self.buf.text_in(&ctx).map_or(0, str::len);
        match avant {
            Some(n) if !restarted => {
                if apres > n {
                    self.segments.push(n);
                }
            }
            Some(n) if !sent.contains(['\n', '\t']) => {
                // Débordement : le début du tampon a été oublié, tout recule d'autant.
                let ajoute: usize = sent.chars().filter(|c| !c.is_control()).map(char::len_utf8).sum();
                let coupe = (n + ajoute).saturating_sub(apres);
                let mut segs: Vec<usize> = self.segments.iter().map(|s| s.saturating_sub(coupe)).collect();
                segs.push(n.saturating_sub(coupe));
                segs.dedup();
                self.segments = segs;
                self.corrige = self.corrige.saturating_sub(coupe);
                self.malgache = self.malgache.iter().map(|&(d, f)| (d.saturating_sub(coupe), f.saturating_sub(coupe))).filter(|&(_, f)| f > 0).collect();
            }
            _ => {
                self.segments = if apres > 0 { vec![0] } else { Vec::new() };
                self.corrige = 0;
                self.malgache.clear();
            }
        }
        restarted
    }

    /// Effacement de tout ce qui suit `keep` : segments et marque suivent.
    fn truncate_marks(&mut self, keep: usize) {
        self.segments.retain(|&s| s < keep);
        self.corrige = self.corrige.min(keep);
        self.malgache = self.malgache.iter().filter(|&&(d, _)| d < keep).map(|&(d, f)| (d, f.min(keep))).collect();
    }

    /// Texte tapé dans `ctx`, ou `None` si le contexte a changé (ou si rien n'a été tapé).
    pub fn text_in(&self, ctx: &TypingContext) -> Option<&str> {
        self.buf.text_in(ctx)
    }

    /// Ajoute `sent` (le texte exact envoyé, espace de jonction comprise), tapé ou collé avec succès
    /// dans `ctx`. Un autre contexte que celui du tampon le remet à zéro ; `prev` est l'injection
    /// à laquelle cette phrase a été jointe (gardée si le tampon commence ici).
    #[cfg(test)]
    pub fn record(&mut self, ctx: TypingContext, sent: &str, prev: Option<&LastInjection>) {
        self.record_langue(ctx, sent, prev, false);
    }

    /// Comme [`record`](Self::record), avec la langue de la phrase : `malgache` vrai, le
    /// correcteur (français) ne reprendra ni elle ni ce qui la précède.
    pub fn record_langue(&mut self, ctx: TypingContext, sent: &str, prev: Option<&LastInjection>, malgache: bool) {
        let new_ctx = self.buf.text_in(&ctx).is_none();
        if self.record_marks(ctx, sent) {
            // Nouveau contexte : le tampon commence à cette phrase, jointe à `prev`. Frontière
            // (retour à la ligne, tabulation) ou début oublié : plus rien « avant » le tampon.
            let boundary = sent.contains(['\n', '\t'])
                || self.buf.text_in(&ctx).is_some_and(|t| t.chars().count() >= MAX_BUFFER_CHARS);
            self.before = if new_ctx && !boundary { prev.cloned() } else { None };
        }
        if malgache && let Some(t) = self.buf.text_in(&ctx) {
            let ajoute: usize = sent.chars().filter(|c| !c.is_control()).map(char::len_utf8).sum();
            let fin = t.len();
            if fin > 0 {
                self.malgache.push((fin.saturating_sub(ajoute), fin));
            }
        }
    }

    /// Après un effacement réussi de tout ce qui suit `keep` (octets) : le tampon reste valable
    /// dans `ctx`. Renvoie la nouvelle « dernière injection » (jonction de la phrase suivante) ;
    /// `join_seq` : compteur de jonction (`userinput::seq`) à y inscrire.
    pub fn truncate(&mut self, keep: usize, ctx: TypingContext, at: std::time::Instant, join_seq: u64) -> Option<LastInjection> {
        self.truncate_marks(keep);
        self.buf.truncate(keep, ctx);
        self.last_injection(ctx, at, join_seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn ctx(seq: u64) -> TypingContext {
        TypingContext { hwnd: 10, focus: 20, input_seq: seq, epoch: 1 }
    }

    #[test]
    fn tampon_contexte_et_frontieres() {
        let mut b = TypedBuffer::default();
        assert_eq!(b.text_in(&ctx(0)), None);
        b.record(ctx(0), "Bonjour.", None);
        b.record(ctx(0), " Ça va ?", None);
        assert_eq!(b.text_in(&ctx(0)), Some("Bonjour. Ça va ?"));
        // Frappe de l'utilisateur (compteur changé) : plus rien d'effaçable.
        assert_eq!(b.text_in(&ctx(1)), None);
        // Autre fenêtre : le tampon repart de zéro.
        b.record(ctx(1), "Autre", None);
        assert_eq!(b.text_in(&ctx(1)), Some("Autre"));
        assert_eq!(b.text_in(&ctx(0)), None);
        // Retour à la ligne, tabulation : frontière ; contrôles et \r ignorés.
        b.record(ctx(1), " ligne\r\nsuite\u{7}", None);
        assert_eq!(b.text_in(&ctx(1)), Some("suite"));
        b.record(ctx(1), "\tfin", None);
        assert_eq!(b.text_in(&ctx(1)), Some("fin"));
        b.clear();
        assert_eq!(b.text_in(&ctx(1)), None);
    }

    #[test]
    fn tampon_borne() {
        let mut b = TypedBuffer::default();
        let long = "é".repeat(MAX_BUFFER_CHARS + 5);
        b.record(ctx(0), &long, None);
        assert_eq!(b.text_in(&ctx(0)).unwrap().chars().count(), MAX_BUFFER_CHARS);
    }

    #[test]
    fn marque_corrige_et_segments() {
        let mut b = TypedBuffer::default();
        assert_eq!(b.a_corriger(&ctx(0)), None);
        b.record(ctx(0), "Bonjour.", None);
        b.record(ctx(0), " Ça va ?", None);
        assert_eq!(b.segments_depuis(0), 2);
        assert_eq!(b.a_corriger(&ctx(0)), Some((0, "Bonjour. Ça va ?")));
        // Jugé jusqu'au bout : plus rien à corriger, la marque ne recule jamais.
        b.marquer_corrige(usize::MAX, &ctx(0));
        assert_eq!(b.a_corriger(&ctx(0)), None);
        b.marquer_corrige(3, &ctx(0));
        assert_eq!(b.a_corriger(&ctx(0)), None);
        // Seule la phrase nouvelle est à corriger.
        b.record(ctx(0), " Et toi", None);
        assert_eq!(b.a_corriger(&ctx(0)), Some((17, " Et toi")));
        assert_eq!(b.segments_depuis(17), 1);
        // Des blancs seuls : rien.
        b.marquer_corrige(usize::MAX, &ctx(0));
        b.record(ctx(0), "  ", None);
        assert_eq!(b.a_corriger(&ctx(0)), None);
        // Autre contexte : sans effet, et rien à corriger.
        b.marquer_corrige(0, &ctx(1));
        assert_eq!(b.a_corriger(&ctx(1)), None);
        // Marque au milieu d'un caractère : ramenée en arrière sur une frontière.
        let mut b = TypedBuffer::default();
        b.record(ctx(0), "été", None);
        b.marquer_corrige(1, &ctx(0));
        assert_eq!(b.a_corriger(&ctx(0)), Some((0, "été")));
    }

    #[test]
    fn marque_suit_effacements_reecritures_et_frontieres() {
        let now = Instant::now();
        let mut b = TypedBuffer::default();
        b.record(ctx(0), "Un deux.", None);
        b.record(ctx(0), " Trois quatre.", None);
        b.marquer_corrige(usize::MAX, &ctx(0));
        // « Fafao » : la marque recule avec le texte effacé.
        b.truncate(8, ctx(0), now, 0);
        assert_eq!(b.a_corriger(&ctx(0)), None);
        assert_eq!(b.segments_depuis(0), 1);
        b.record(ctx(0), " Cinq.", None);
        assert_eq!(b.a_corriger(&ctx(0)), Some((8, " Cinq.")));
        // Réécriture du correcteur : un seul segment, marque posée par l'appelant.
        b.reecrire(8, " Six.", ctx(0));
        assert_eq!(b.text_in(&ctx(0)), Some("Un deux. Six."));
        assert_eq!(b.segments_depuis(1), 1);
        assert_eq!(b.a_corriger(&ctx(0)), Some((8, " Six.")));
        b.marquer_corrige(usize::MAX, &ctx(0));
        // Retour à la ligne : ce qui suit n'a jamais été corrigé.
        b.record(ctx(0), " Fin\nsuite", None);
        assert_eq!(b.a_corriger(&ctx(0)), Some((0, "suite")));
        assert_eq!(b.segments_depuis(0), 1);
        // Débordement : le début oublié décale la marque d'autant.
        let mut b = TypedBuffer::default();
        b.record(ctx(0), &"a".repeat(MAX_BUFFER_CHARS - 2), None);
        b.marquer_corrige(usize::MAX, &ctx(0));
        b.record(ctx(0), " bcde", None);
        let t = b.text_in(&ctx(0)).unwrap().to_string();
        assert_eq!(t.len(), MAX_BUFFER_CHARS);
        assert_eq!(b.a_corriger(&ctx(0)), Some((MAX_BUFFER_CHARS - 5, " bcde")));
    }

    /// Le correcteur français ne reprend jamais une phrase dictée en malgache, ni ce qui la précède.
    #[test]
    fn correction_arretee_a_la_phrase_malgache() {
        let now = Instant::now();
        let mut b = TypedBuffer::default();
        b.record(ctx(0), "Bonjour.", None);
        b.record_langue(ctx(0), " Tsara tsara ny andro.", None, true);
        assert_eq!(b.a_corriger(&ctx(0)), None, "rien de français après la phrase malgache");
        b.record(ctx(0), " Il viens demain.", None);
        assert_eq!(b.a_corriger(&ctx(0)), Some((30, " Il viens demain.")));
        // La phrase malgache effacée (« Fafao ») : ce qui précède redevient corrigeable.
        b.truncate(8, ctx(0), now, 0);
        assert_eq!(b.a_corriger(&ctx(0)), Some((0, "Bonjour.")));
        // Nouveau contexte : la langue d'avant est oubliée.
        b.record_langue(ctx(0), " Veloma.", None, true);
        b.record(ctx(1), "Salut.", None);
        assert_eq!(b.a_corriger(&ctx(1)), Some((0, "Salut.")));
    }

    #[test]
    fn reecriture_garde_la_jonction_d_avant() {
        let now = Instant::now();
        let prev = LastInjection { hwnd: 10, at: now, last_char: Some('.'), focus: 20, input_seq: 0 };
        let mut b = TypedBuffer::default();
        b.record(ctx(0), " euh bonjour", Some(&prev));
        b.reecrire(0, " bonjour", ctx(0));
        assert_eq!(b.text_in(&ctx(0)), Some(" bonjour"));
        assert_eq!(b.last_injection(ctx(0), now, 0).unwrap().last_char, Some('r'));
        assert_eq!(b.truncate(0, ctx(0), now, 0).unwrap().last_char, Some('.'));
    }

    #[test]
    fn effacement_met_a_jour_tampon_et_jonction() {
        let now = Instant::now();
        let prev = LastInjection { hwnd: 10, at: now, last_char: Some('.'), focus: 20, input_seq: 0 };
        let mut b = TypedBuffer::default();
        b.record(ctx(0), " Un deux trois", Some(&prev));
        let p = plan(b.text_in(&ctx(0)).unwrap(), EraseScope::Words(1));
        let last = b.truncate(p.keep, ctx(0), now, 0).unwrap();
        assert_eq!(b.text_in(&ctx(0)), Some(" Un deux"));
        assert_eq!(last.last_char, Some('x'));
        // Tout effacé : la jonction redevient celle d'avant le tampon (le « . » de l'utilisateur
        // ou d'une phrase plus ancienne).
        let last = b.truncate(0, ctx(0), now, 0).unwrap();
        assert_eq!(last.last_char, Some('.'));
        assert_eq!(b.text_in(&ctx(0)), Some(""));
        // Sans phrase avant le tampon : pas de jonction.
        let mut b = TypedBuffer::default();
        b.record(ctx(0), "Seul", None);
        assert!(b.truncate(0, ctx(0), now, 0).is_none());
    }
}
