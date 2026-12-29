//! « Sooaclean » : calcul de l'effacement de ce que Sooavoice a tapé (fonctions pures), commun au
//! PC fixe Windows (`src/erase.rs`) et au relais Linux (`sooavoice-relais`).
//!
//! Principe de sûreté : Sooavoice n'efface QUE ce qu'il a lui-même tapé, dans le contexte où il l'a
//! tapé ; le calcul ne demande jamais plus de Retour arrière que de caractères tapés : en cas de
//! doute, il en demande MOINS (un reste visible plutôt que du texte de l'utilisateur effacé).
//!
//! Nombre de Retour arrière : un par « groupe » (caractère de base + marques combinantes, liaisons
//! ZWJ, sélecteurs de variante, modificateurs de couleur de peau, paires de drapeaux). Selon les
//! applications, un Retour arrière efface un groupe entier (navigateurs, Word, GTK), un caractère
//! (Bloc-notes) ou une unité UTF-16 (vieux contrôles) : jamais PLUS d'un groupe. Compter les groupes
//! est donc le seul choix qui n'efface jamais au-delà, au prix d'un reste possible (fragment
//! d'emoji) dans les applications qui effacent moins.

/// Au-delà, le début du tampon est oublié (« Sooaclean full » efface alors moins : sûr).
pub const MAX_BUFFER_CHARS: usize = 10_000;

/// Texte tapé dans un contexte (`C` : fenêtre, contrôle, compteur de saisies… selon le système).
/// Tant que le contexte ne change pas, le curseur est juste après ce texte.
#[derive(Debug, Clone)]
pub struct ContextBuffer<C> {
    ctx: Option<C>,
    text: String,
}

impl<C> Default for ContextBuffer<C> {
    fn default() -> Self {
        Self { ctx: None, text: String::new() }
    }
}

impl<C: PartialEq + Clone> ContextBuffer<C> {
    pub fn clear(&mut self) {
        self.ctx = None;
        self.text.clear();
    }

    /// Texte tapé dans `ctx`, ou `None` si le contexte a changé (ou si rien n'a été tapé).
    pub fn text_in(&self, ctx: &C) -> Option<&str> {
        (self.ctx.as_ref() == Some(ctx)).then_some(self.text.as_str())
    }

    /// Ajoute `sent` (le texte exact envoyé, espace de jonction comprise), tapé ou collé avec succès
    /// dans `ctx`. Renvoie vrai si le tampon a été remis à zéro (autre contexte, retour à la ligne,
    /// tabulation, ou début oublié faute de place) : ce qui précédait n'est plus effaçable.
    pub fn record(&mut self, ctx: C, sent: &str) -> bool {
        let mut restarted = false;
        if self.ctx.as_ref() != Some(&ctx) {
            self.clear();
            self.ctx = Some(ctx);
            restarted = true;
        }
        for c in sent.chars() {
            match c {
                // Retour à la ligne, tabulation : effacer au-delà serait imprévisible (envoi d'un
                // formulaire ou d'une commande, retrait automatique, complétion) : frontière.
                '\n' | '\t' => {
                    self.text.clear();
                    restarted = true;
                }
                // Caractères de contrôle : jamais tapés.
                c if c.is_control() => {}
                c => self.text.push(c),
            }
        }
        let n = self.text.chars().count();
        if n > MAX_BUFFER_CHARS {
            let cut = self.text.char_indices().nth(n - MAX_BUFFER_CHARS).map_or(0, |(i, _)| i);
            self.text.drain(..cut);
            restarted = true;
        }
        restarted
    }

    /// Après un effacement réussi de tout ce qui suit `keep` (octets) : le tampon reste valable
    /// dans `ctx` (nouveau contexte : nos propres Retour arrière ont pu changer un compteur).
    pub fn truncate(&mut self, keep: usize, ctx: C) {
        self.text.truncate(keep);
        self.ctx = Some(ctx);
    }

    /// Dernier caractère du tampon.
    pub fn last_char(&self) -> Option<char> {
        self.text.chars().last()
    }
}

/// Quoi effacer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EraseScope {
    /// Les N derniers mots.
    Words(usize),
    /// Tout le tampon.
    All,
}

/// Résultat du calcul.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErasePlan {
    /// Octets du tampon gardés (le reste est effacé).
    pub keep: usize,
    /// Retour arrière à envoyer.
    pub backspaces: usize,
    /// Mots effacés (pour l'historique).
    pub words: usize,
    /// Caractères effacés (pour le relais : `erase_all.chars`).
    pub chars: usize,
}

/// Calcule l'effacement. Un « mot » est une suite sans blanc contenant autre chose que de la
/// ponctuation (« l'été », « c'est-à-dire », « 2026 », « 😀 » comptent pour un) ; la ponctuation
/// isolée (« ? », « : », « » ») part avec le mot qui la précède ou la suit (le guillemet ouvrant
/// part avec le premier mot effacé). Le blanc avant le premier mot effacé est effacé aussi (c'est
/// l'espace de jonction que Sooavoice a tapée) : la phrase suivante sera jointe normalement.
pub fn plan(text: &str, scope: EraseScope) -> ErasePlan {
    let tokens = tokens(text);
    let mut cut = text.len();
    let mut words = 0usize;
    match scope {
        EraseScope::All => {
            cut = 0;
            words = tokens.iter().filter(|t| is_word(&text[t.0..t.1])).count();
        }
        EraseScope::Words(n) => {
            for &(s, e) in tokens.iter().rev() {
                let tok = &text[s..e];
                let word = is_word(tok);
                if words >= n {
                    if !word && tok.chars().all(is_opening) {
                        cut = s;
                        continue;
                    }
                    break;
                }
                if word {
                    words += 1;
                }
                cut = s;
            }
            // Blanc qui précède (espace de jonction).
            cut = text[..cut].trim_end_matches(char::is_whitespace).len();
            if n == 0 {
                cut = text.len();
            }
        }
    }
    let erased = &text[cut..];
    ErasePlan { keep: cut, backspaces: clusters(erased), words, chars: erased.chars().count() }
}

/// (début, fin) en octets des suites sans blanc.
fn tokens(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push((s, i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out
}

fn is_word(tok: &str) -> bool {
    tok.chars().any(|c| !is_punct(c) && !is_extender(c))
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(
            c,
            '«' | '»' | '“' | '”' | '„' | '‘' | '’' | '‚' | '‹' | '›' | '…' | '—' | '–' | '‑' | '‐' | '¿' | '¡' | '·' | '•'
                | '§' | '°'
        )
}

/// Ponctuation ouvrante : part avec le mot qui la suit.
fn is_opening(c: char) -> bool {
    matches!(c, '«' | '“' | '„' | '‘' | '‹' | '(' | '[' | '{' | '"' | '\'' | '¿' | '¡')
}

/// Caractères qui prolongent le groupe précédent (jamais effacés seuls par un Retour arrière
/// « par groupe »).
pub fn is_extender(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F // marques combinantes
        | 0x200D                // ZWJ
        | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF // sélecteurs de variante
        | 0x1F3FB..=0x1F3FF     // couleurs de peau
        | 0xE0020..=0xE007F     // étiquettes (drapeaux de régions)
    )
}

fn is_regional_indicator(c: char) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&(c as u32))
}

/// Caractères composés à risque pour une réécriture (effacer puis retaper) : marques combinantes,
/// liaisons ZWJ, sélecteurs de variante, couleurs de peau, drapeaux, et tout caractère hors du plan
/// de base (deux unités UTF-16, comme la plupart des emojis). Selon l'application, un Retour arrière
/// en efface une partie ou le tout : le nombre exact à envoyer est incertain, la réécriture est
/// refusée (l'effacement simple, lui, reste prudent : il en efface moins).
pub fn composed_risk(text: &str) -> bool {
    text.chars().any(|c| is_extender(c) || is_regional_indicator(c) || c as u32 > 0xFFFF)
}

/// Nombre de groupes (approximation prudente des graphèmes étendus) : c'est le nombre de Retour
/// arrière qui ne peut en aucun cas effacer au-delà du texte.
pub fn clusters(text: &str) -> usize {
    let mut n = 0usize;
    let mut after_zwj = false;
    let mut pending_ri = false;
    for c in text.chars() {
        if c == '\u{200D}' {
            after_zwj = true;
            continue;
        }
        if is_extender(c) {
            continue;
        }
        if after_zwj {
            // Le caractère qui suit un ZWJ appartient au même groupe.
            after_zwj = false;
            continue;
        }
        if is_regional_indicator(c) {
            if pending_ri {
                // Deuxième lettre d'un drapeau.
                pending_ri = false;
                continue;
            }
            pending_ri = true;
        } else {
            pending_ri = false;
        }
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texte restant après l'effacement.
    fn rest(text: &str, scope: EraseScope) -> (String, ErasePlan) {
        let p = plan(text, scope);
        (text[..p.keep].to_string(), p)
    }

    #[test]
    fn cinq_mots_simples() {
        let t = "Bonjour à tous, je dicte une phrase de test.";
        let (r, p) = rest(t, EraseScope::Words(5));
        assert_eq!(r, "Bonjour à tous, je");
        assert_eq!(p.words, 5);
        assert_eq!(p.backspaces, t.chars().count() - r.chars().count());
        assert_eq!(p.chars, p.backspaces);
    }

    #[test]
    fn successifs_effacent_de_plus_en_plus_loin() {
        let mut t = "Un deux trois quatre cinq six sept huit neuf dix onze.".to_string();
        let p = plan(&t, EraseScope::Words(5));
        t.truncate(p.keep);
        assert_eq!(t, "Un deux trois quatre cinq six");
        let p = plan(&t, EraseScope::Words(5));
        t.truncate(p.keep);
        assert_eq!(t, "Un");
        let p = plan(&t, EraseScope::Words(5));
        assert_eq!((p.keep, p.words, p.backspaces), (0, 1, 2));
        let p = plan("", EraseScope::Words(5));
        assert_eq!((p.keep, p.words, p.backspaces), (0, 0, 0));
    }

    #[test]
    fn moins_de_mots_que_demande_n_efface_que_le_tampon() {
        let (r, p) = rest("Deux mots.", EraseScope::Words(5));
        assert_eq!(r, "");
        assert_eq!(p.words, 2);
        assert_eq!(p.backspaces, 10);
    }

    #[test]
    fn apostrophes_et_traits_d_union() {
        let t = "Il dit qu'aujourd'hui c'est-à-dire l’été arrive";
        let (r, p) = rest(t, EraseScope::Words(3));
        assert_eq!(r, "Il dit qu'aujourd'hui");
        assert_eq!(p.words, 3);
    }

    #[test]
    fn ponctuation_isolee_et_guillemets() {
        // « ? » final et « : » ne comptent pas comme des mots.
        let (r, p) = rest("Tu viens demain ?", EraseScope::Words(1));
        assert_eq!((r.as_str(), p.words), ("Tu viens", 1));
        let (r, _) = rest("Il a dit : bonjour", EraseScope::Words(1));
        assert_eq!(r, "Il a dit :");
        // Le guillemet ouvrant part avec le mot qui le suit ; le fermant avec celui qui le précède.
        let (r, p) = rest("Il dit « bonjour à tous » !", EraseScope::Words(3));
        assert_eq!((r.as_str(), p.words), ("Il dit", 3));
        let (r, _) = rest("Il dit « bonjour à tous » !", EraseScope::Words(2));
        assert_eq!(r, "Il dit « bonjour");
    }

    #[test]
    fn accents_comptes_par_caractere() {
        let t = "Déjà été œuvre";
        let p = plan(t, EraseScope::Words(1));
        assert_eq!(&t[..p.keep], "Déjà été");
        assert_eq!(p.backspaces, 6); // espace + « œuvre »
        // « é » décomposé (e + accent combinant) : UN Retour arrière, jamais deux.
        let d = "a e\u{301}te\u{301}";
        let p = plan(d, EraseScope::Words(1));
        assert_eq!(&d[..p.keep], "a");
        assert_eq!(p.backspaces, 4); // espace, é, t, é
        assert_eq!(p.chars, 6);
    }

    #[test]
    fn emoji_et_paires_de_substitution() {
        // 😀 = 2 unités UTF-16 mais 1 caractère : 1 Retour arrière (jamais 2, qui pourrait effacer
        // le caractère d'avant dans une application qui efface l'emoji d'un coup).
        let t = "ok 😀";
        let p = plan(t, EraseScope::Words(1));
        assert_eq!(&t[..p.keep], "ok");
        assert_eq!(p.backspaces, 2);
        // Famille (ZWJ), drapeau, pouce avec couleur de peau, cœur avec sélecteur de variante.
        assert_eq!(clusters("👨\u{200D}👩\u{200D}👧"), 1);
        assert_eq!(clusters("🇫🇷"), 1);
        assert_eq!(clusters("🇫🇷🇲🇬"), 2);
        assert_eq!(clusters("👍🏽"), 1);
        assert_eq!(clusters("❤\u{FE0F}"), 1);
        assert_eq!(clusters("a😀b"), 3);
        let t = "Merci 👍🏽 à tous";
        let (r, p) = rest(t, EraseScope::Words(3));
        assert_eq!((r.as_str(), p.words), ("Merci", 3));
        assert_eq!(p.backspaces, " 👍🏽 à tous".chars().count() - 1);
    }

    #[test]
    fn espaces_multiples_et_jonction() {
        let (r, _) = rest("Un  deux   trois", EraseScope::Words(1));
        assert_eq!(r, "Un  deux");
        let (r, _) = rest(" Bonjour", EraseScope::Words(1));
        assert_eq!(r, "");
        let (r, _) = rest("Texte. ", EraseScope::Words(1));
        assert_eq!(r, "");
        assert_eq!(plan("abc", EraseScope::Words(0)).backspaces, 0);
    }

    #[test]
    fn tout() {
        let t = " Bonjour, ça va ? Très bien 😀.";
        let p = plan(t, EraseScope::All);
        assert_eq!(p.keep, 0);
        assert_eq!(p.words, 6);
        assert_eq!(p.backspaces, t.chars().count());
    }

    #[test]
    fn caracteres_composes_a_risque() {
        for t in ["Bonjour, ça va ?", "« Déjà » — l’été… œuvre ÉCOLE", "", "l'ami 12 €"] {
            assert!(!composed_risk(t), "{t:?}");
        }
        for t in ["e\u{301}te\u{301}", "ok 😀", "👍🏽", "🇫🇷", "❤\u{FE0F}", "a\u{200D}b", "𝔸"] {
            assert!(composed_risk(t), "{t:?}");
        }
    }

    #[test]
    fn tampon_generique() {
        let mut b: ContextBuffer<(u32, u64)> = ContextBuffer::default();
        assert_eq!(b.text_in(&(1, 0)), None);
        assert!(b.record((1, 0), "Bonjour."));
        assert!(!b.record((1, 0), " Ça va ?"));
        assert_eq!(b.text_in(&(1, 0)), Some("Bonjour. Ça va ?"));
        assert_eq!(b.text_in(&(2, 0)), None);
        // Retour à la ligne : frontière ; contrôles ignorés.
        assert!(b.record((1, 0), " ligne\r\nsuite\u{7}"));
        assert_eq!(b.text_in(&(1, 0)), Some("suite"));
        let p = plan("suite", EraseScope::All);
        b.truncate(p.keep, (1, 5));
        assert_eq!(b.text_in(&(1, 5)), Some(""));
        assert_eq!(b.text_in(&(1, 0)), None);
        let long = "é".repeat(MAX_BUFFER_CHARS + 5);
        assert!(b.record((3, 0), &long));
        assert_eq!(b.text_in(&(3, 0)).unwrap().chars().count(), MAX_BUFFER_CHARS);
        assert_eq!(b.last_char(), Some('é'));
    }
}
