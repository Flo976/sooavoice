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
pub use sooavoice_proto::erase::{ContextBuffer, EraseScope, MAX_BUFFER_CHARS, plan};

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
}

impl TypedBuffer {
    pub fn clear(&mut self) {
        self.buf.clear();
        self.before = None;
    }

    /// Texte tapé dans `ctx`, ou `None` si le contexte a changé (ou si rien n'a été tapé).
    pub fn text_in(&self, ctx: &TypingContext) -> Option<&str> {
        self.buf.text_in(ctx)
    }

    /// Ajoute `sent` (le texte exact envoyé, espace de jonction comprise), tapé ou collé avec succès
    /// dans `ctx`. Un autre contexte que celui du tampon le remet à zéro ; `prev` est l'injection
    /// à laquelle cette phrase a été jointe (gardée si le tampon commence ici).
    pub fn record(&mut self, ctx: TypingContext, sent: &str, prev: Option<&LastInjection>) {
        let new_ctx = self.buf.text_in(&ctx).is_none();
        if self.buf.record(ctx, sent) {
            // Nouveau contexte : le tampon commence à cette phrase, jointe à `prev`. Frontière
            // (retour à la ligne, tabulation) ou début oublié : plus rien « avant » le tampon.
            let boundary = sent.contains(['\n', '\t'])
                || self.buf.text_in(&ctx).is_some_and(|t| t.chars().count() >= MAX_BUFFER_CHARS);
            self.before = if new_ctx && !boundary { prev.cloned() } else { None };
        }
    }

    /// Après un effacement réussi de tout ce qui suit `keep` (octets) : le tampon reste valable
    /// dans `ctx`. Renvoie la nouvelle « dernière injection » (jonction de la phrase suivante) ;
    /// `join_seq` : compteur de jonction (`userinput::seq`) à y inscrire.
    pub fn truncate(&mut self, keep: usize, ctx: TypingContext, at: std::time::Instant, join_seq: u64) -> Option<LastInjection> {
        self.buf.truncate(keep, ctx);
        match self.buf.last_char() {
            Some(c) => Some(LastInjection { hwnd: ctx.hwnd, at, last_char: Some(c), focus: ctx.focus, input_seq: join_seq }),
            None => self.before.clone().map(|b| LastInjection { at, input_seq: join_seq, ..b }),
        }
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
