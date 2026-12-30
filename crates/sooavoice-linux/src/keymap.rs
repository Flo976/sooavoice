//! Disposition du clavier : quels caractères `xdotool type` peut taper SANS remapper de touche.
//!
//! Constaté le 02/11/2026 sur le portable (Ubuntu 24.04, AZERTY, Synergy --sync-language) :
//! « à côté … ✓ » tapé « à cbté … » : « ô » n'a pas de touche directe en AZERTY (touche morte ^ + o)
//! et « ✓ » aucune ; xdotool remappe alors un code de touche libre le temps de la frappe, et
//! l'application lit parfois la table AVANT ou APRÈS le remappage (course) : mauvais caractère ou
//! caractère perdu. Le portable a de plus deux groupes XKB (« fr » et « fr(oss) », le second ajouté
//! par Synergy) : un caractère présent seulement dans l'autre groupe que le groupe actif ferait
//! basculer xdotool d'un groupe à l'autre.
//!
//! Règle : une phrase n'est tapée que si CHACUN de ses caractères a un symbole (keysym) dans le
//! GROUPE ACTIF de la disposition, aux niveaux 1 à 4 (sans modificateur, Maj, AltGr, AltGr+Maj).
//! Sinon (ô, œ, ✓, emoji…) elle est collée par le presse-papiers. Disposition illisible : collage.

use std::collections::HashMap;

/// Symbole X de la touche Entrée (retour à la ligne tapé).
pub const XK_RETURN: u32 = 0xff0d;
/// Symbole X de la touche Tabulation.
pub const XK_TAB: u32 = 0xff09;

/// Caractères tapables d'après les symboles d'un groupe, avec le symbole qui les produit.
#[derive(Debug, Clone, Default)]
pub struct Typable {
    chars: HashMap<char, u32>,
}

impl Typable {
    /// `keysyms` : symboles des niveaux 1 et 2 du groupe actif, toutes touches confondues.
    pub fn from_keysyms(keysyms: impl IntoIterator<Item = u32>) -> Self {
        let mut chars = HashMap::new();
        for ks in keysyms {
            if let Some(c) = keysym_to_char(ks) {
                chars.entry(c).or_insert(ks);
            }
        }
        Self { chars }
    }

    /// Symboles à envoyer pour taper `text` (Wayland, portail RemoteDesktop : le compositeur
    /// retrouve la touche et le niveau d'après le symbole, il faut donc le symbole EXACT de la
    /// disposition, ex. 0x20ac et non le symbole Unicode de « € »). Retour à la ligne : Entrée ;
    /// tabulation : Tab ; autres caractères de contrôle : ignorés. Err : premier caractère absent.
    pub fn keysyms(&self, text: &str) -> Result<Vec<u32>, char> {
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '\n' => out.push(XK_RETURN),
                '\t' => out.push(XK_TAB),
                c if c.is_control() => {}
                c => out.push(*self.chars.get(&c).ok_or(c)?),
            }
        }
        Ok(out)
    }

    /// Symbole qui produit ce caractère. None : absent de la disposition.
    pub fn keysym(&self, c: char) -> Option<u32> {
        self.chars.get(&c).copied()
    }

    /// Premier caractère de `text` absent de la disposition (None : tout est tapable).
    pub fn first_missing(&self, text: &str) -> Option<char> {
        text.chars().find(|c| !self.contains(*c))
    }

    fn contains(&self, c: char) -> bool {
        match c {
            // Contrôles : retour à la ligne et tabulation sont des touches (Return, Tab) ; les autres
            // ne sont pas tapés.
            '\n' | '\t' => true,
            c if c.is_control() => true,
            c => self.chars.contains_key(&c),
        }
    }
}

/// Symboles du groupe `group` (0 = premier) dans la table « cœur » du serveur X
/// (GetKeyboardMapping, `per` symboles par touche). Avec XKB, chaque touche y est rangée ainsi :
/// G1N1 G1N2 G2N1 G2N2 G1N3 G1N4 G2N3 G2N4 (c'est ce qu'affiche `xmodmap -pke`). Au-delà de deux
/// groupes, l'emplacement n'est pas fiable : None (collage).
pub fn group_keysyms(table: &[u32], per: usize, group: u8) -> Option<Vec<u32>> {
    if per == 0 || group > 1 {
        return None;
    }
    let g = group as usize;
    // Niveaux 1 et 2 seulement (sans modificateur, Maj). Les niveaux AltGr (3 et 4) sont exclus :
    // xdotool ne sait pas activer ISO_Level3_Shift et les tape en changeant de groupe, ce qui
    // produit le symbole de l'autre disposition (test réel du 02/11/2026 : « ’ » tapé « ŋ »).
    // Ces caractères (’ « » € …) passent donc par le collage.
    let idx = [2 * g, 2 * g + 1];
    let mut out = Vec::new();
    for key in table.chunks(per) {
        // Groupe absent de cette touche (table courte) : rien.
        out.extend(idx.iter().filter_map(|&i| key.get(i).copied()).filter(|&k| k != 0));
    }
    Some(out)
}

/// Caractère produit par un symbole X (keysym), s'il en produit un.
pub fn keysym_to_char(ks: u32) -> Option<char> {
    match ks {
        // Latin-1 : le symbole est le point de code.
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(ks),
        // Symboles Unicode : 0x01000000 + point de code.
        0x0100_0100..=0x0110_ffff => char::from_u32(ks - 0x0100_0000),
        _ => LEGACY.iter().find(|(k, _)| *k == ks).map(|(_, c)| *c),
    }
}

/// Anciens symboles (hors Latin-1) que l'on trouve dans les dispositions européennes. Un symbole
/// absent de cette liste rend simplement son caractère « non tapable » : collage, jamais d'erreur.
const LEGACY: &[(u32, char)] = &[
    // Latin-9.
    (0x13bc, 'Œ'), (0x13bd, 'œ'), (0x13be, 'Ÿ'), (0x20ac, '€'),
    // Latin-2, 3, 4 (courants dans fr, fr(oss), de, es…).
    (0x1a1, 'Ą'), (0x1a3, 'Ł'), (0x1b1, 'ą'), (0x1b3, 'ł'), (0x1f0, 'đ'), (0x1d0, 'Đ'), (0x2a1, 'Ħ'),
    (0x2b1, 'ħ'), (0x2b9, 'ı'), (0x2a9, 'İ'), (0x3a2, 'ĸ'), (0x3ac, 'Ŧ'), (0x3bc, 'ŧ'), (0x3bd, 'Ŋ'),
    (0x3bf, 'ŋ'), (0x1b2, '˛'), (0x1b7, 'ˇ'), (0x1bd, '˝'), (0x1ff, '˙'), (0x1a2, '˘'),
    // Grec (Ω de fr standard, AltGr+Maj+Q).
    (0x7d9, 'Ω'), (0x7f9, 'ω'),
    // Typographie.
    (0xaa1, '\u{2003}'), (0xaa2, '\u{2002}'), (0xaa9, '—'), (0xaaa, '–'), (0xaae, '…'), (0xac9, '™'),
    (0xad0, '‘'), (0xad1, '’'), (0xad2, '“'), (0xad3, '”'), (0xafd, '‚'), (0xafe, '„'), (0xaf1, '†'),
    (0xaf2, '‡'), (0xae6, '•'), (0xab8, '℅'), (0xac3, '⅛'), (0xac4, '⅜'), (0xac5, '⅝'), (0xac6, '⅞'),
    // Flèches, symboles techniques.
    (0x8fb, '←'), (0x8fc, '↑'), (0x8fd, '→'), (0x8fe, '↓'), (0x8bc, '≤'), (0x8be, '≥'), (0x8bd, '≠'),
    (0x8c2, '∞'), (0x9df, '\u{2423}'), (0xbc3, '∩'), (0x8a4, '⌠'),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// AZERTY français standard (xkb « fr », groupe 1) : niveaux 1 à 4 des touches de caractères.
    /// 0 = rien. Touches mortes : symboles 0xfe50… (ne produisent aucun caractère seuls).
    const FR: &[[u32; 4]] = &[
        // Rangée des chiffres : ² & é " ' ( - è _ ç à ) =
        [0xb2, 0, 0, 0],
        [b'&' as u32, b'1' as u32, 0xb9, 0xa1],
        [0xe9, b'2' as u32, b'~' as u32, 0xac3],
        [b'"' as u32, b'3' as u32, b'#' as u32, 0],
        [b'\'' as u32, b'4' as u32, b'{' as u32, 0],
        [b'(' as u32, b'5' as u32, b'[' as u32, 0xac4],
        [b'-' as u32, b'6' as u32, b'|' as u32, 0xac5],
        [0xe8, b'7' as u32, b'`' as u32, 0xac6],
        [b'_' as u32, b'8' as u32, b'\\' as u32, 0xac9],
        [0xe7, b'9' as u32, b'^' as u32, 0xb1],
        [0xe0, b'0' as u32, b'@' as u32, 0xb0],
        [b')' as u32, 0xb0, b']' as u32, 0xbf],
        [b'=' as u32, b'+' as u32, b'}' as u32, 0xfe5c],
        // a z e r t y u i o p ^ $
        [b'a' as u32, b'A' as u32, 0xe6, 0xc6],
        [b'z' as u32, b'Z' as u32, 0xab, b'<' as u32],
        [b'e' as u32, b'E' as u32, 0x20ac, 0xa2],
        [b'r' as u32, b'R' as u32, 0xb6, 0xae],
        [b't' as u32, b'T' as u32, 0x3bc, 0x3ac],
        [b'y' as u32, b'Y' as u32, 0x8fb, 0xa5],
        [b'u' as u32, b'U' as u32, 0x8fe, 0x8fc],
        [b'i' as u32, b'I' as u32, 0x8fd, 0x2b9],
        [b'o' as u32, b'O' as u32, 0xf8, 0xd8],
        [b'p' as u32, b'P' as u32, 0xfe, 0xde],
        [0xfe52, 0xfe57, 0xfe57, 0xfe58], // dead_circumflex, dead_diaeresis…
        [b'$' as u32, 0xa3, 0xa4, 0xfe54],
        // q s d f g h j k l m ù *
        [b'q' as u32, b'Q' as u32, b'@' as u32, 0x7d9],
        [b's' as u32, b'S' as u32, 0xdf, 0xa7],
        [b'd' as u32, b'D' as u32, 0xf0, 0xd0],
        [b'f' as u32, b'F' as u32, 0x1f0, 0xaa],
        [b'g' as u32, b'G' as u32, 0x3bf, 0x3bd],
        [b'h' as u32, b'H' as u32, 0x2b1, 0x2a1],
        [b'j' as u32, b'J' as u32, 0xfe61, 0xfe62],
        [b'k' as u32, b'K' as u32, 0x3a2, b'&' as u32],
        [b'l' as u32, b'L' as u32, 0x1b3, 0x1a3],
        [b'm' as u32, b'M' as u32, 0xb5, 0xba],
        [0xf9, b'%' as u32, 0xfe52, 0xfe5a],
        [b'*' as u32, 0xb5, 0xfe50, 0xfe55],
        // < w x c v b n , ; : !
        [b'<' as u32, b'>' as u32, b'|' as u32, 0xa6],
        [b'w' as u32, b'W' as u32, 0x1b3, 0x1a3],
        [b'x' as u32, b'X' as u32, 0xbb, b'>' as u32],
        [b'c' as u32, b'C' as u32, 0xa2, 0xa9],
        [b'v' as u32, b'V' as u32, 0xad2, 0xad0],
        [b'b' as u32, b'B' as u32, 0xad3, 0xad1],
        [b'n' as u32, b'N' as u32, b'n' as u32, b'N' as u32],
        [b',' as u32, b'?' as u32, 0xfe51, 0xfe59],
        [b';' as u32, b'.' as u32, 0x8a4, 0xd7],
        [b':' as u32, b'/' as u32, 0xb7, 0xf7],
        [b'!' as u32, 0xa7, 0xfe60, 0xfe56],
        [b' ' as u32, b' ' as u32, b' ' as u32, b' ' as u32],
    ];

    fn azerty() -> Typable {
        // Niveaux 1 et 2 seulement, comme group_keysyms.
        Typable::from_keysyms(FR.iter().flat_map(|k| k[..2].iter().copied()))
    }

    /// Wayland (portail) : symboles exacts de la disposition, Entrée et Tab pour \n et \t.
    #[test]
    fn symboles_a_envoyer() {
        let t = azerty();
        assert_eq!(t.keysyms("Aé\n\t"), Ok(vec![b'A' as u32, 0xe9, XK_RETURN, XK_TAB]));
        // Contrôle autre que \n et \t : ignoré ; caractère absent : signalé.
        assert_eq!(t.keysyms("a\rb"), Ok(vec![b'a' as u32, b'b' as u32]));
        assert_eq!(t.keysyms("à côté"), Err('ô'));
        // Symbole ancien gardé tel quel (Mutter compare le symbole de la table, pas l'Unicode).
        let euro = Typable::from_keysyms([0x20ac]);
        assert_eq!(euro.keysyms("€"), Ok(vec![0x20ac]));
    }

    #[test]
    fn azerty_tapable_ou_a_coller() {
        let t = azerty();
        // Niveaux 1 et 2 : accents de la rangée des chiffres, ponctuation courante.
        assert_eq!(t.first_missing("Essai Sooavoice : l'été, ça à 15 % !"), None);
        assert_eq!(t.first_missing("C'est (vraiment) ça ? Oui : 100 % ; a+b=c _ * $ £ µ"), None);
        // Niveaux AltGr (’ « » € @ # { } [ ] ~ \ |) : collage (xdotool les taperait dans l'autre
        // groupe ; le 02/11/2026, « ’ » est sorti « ŋ »).
        for c in ['’', '«', '»', '€', '@', '#', '{', '}', '[', ']', '~', '\\', '|'] {
            assert_eq!(t.first_missing(&c.to_string()), Some(c), "{c}");
        }
        assert_eq!(t.first_missing("Deux lignes\net\tune tabulation"), None);
        // Le cas du 02/11/2026 : « ô » (touche morte en AZERTY) et « ✓ » (aucune touche) → collage.
        assert_eq!(t.first_missing("Essai Sooavoice : à côté, l'été, ça ✓"), Some('ô'));
        assert_eq!(t.first_missing("coche ✓"), Some('✓'));
        // Autres caractères accessibles seulement par touche morte, ou absents de « fr ».
        for (s, c) in [("être", 'ê'), ("Noël", 'ë'), ("œuvre", 'œ'), ("Ça", 'Ç'), ("À", 'À'), ("É", 'É'), ("…", '…'), ("😀", '😀'), ("naïf", 'ï'), ("— tiret", '—')] {
            assert_eq!(t.first_missing(s), Some(c), "{s}");
        }
    }

    #[test]
    fn groupe_actif_seulement() {
        // Table cœur à deux groupes (« fr » puis « fr(oss) ») : G1N1 G1N2 G2N1 G2N2 G1N3 G1N4 G2N3 G2N4.
        // Touche « o » : en fr(oss), AltGr+o = œ (0x13bd) ; en fr, AltGr+o = ø.
        let o = [b'o' as u32, b'O' as u32, b'o' as u32, b'O' as u32, 0xf8, 0xd8, 0x13bd, 0x13bc];
        let e = [b'e' as u32, b'E' as u32, b'e' as u32, b'E' as u32, 0x20ac, 0xa2, 0x20ac, 0xa2];
        let table: Vec<u32> = o.iter().chain(e.iter()).copied().collect();
        let g1 = Typable::from_keysyms(group_keysyms(&table, 8, 0).unwrap());
        let g2 = Typable::from_keysyms(group_keysyms(&table, 8, 1).unwrap());
        // Seuls les niveaux 1 et 2 du groupe actif comptent : œ (AltGr, groupe 2) et ø/€ (AltGr,
        // groupe 1) sont à coller, dans les deux groupes.
        assert_eq!(g1.first_missing("oOeE"), None);
        assert_eq!(g2.first_missing("oOeE"), None);
        assert_eq!(g1.first_missing("œ"), Some('œ'));
        assert_eq!(g2.first_missing("œ"), Some('œ'));
        assert_eq!(g1.first_missing("ø"), Some('ø'));
        assert_eq!(g1.first_missing("€"), Some('€'));
        // Plus de deux groupes : emplacement inconnu, pas de table (collage).
        assert!(group_keysyms(&table, 8, 2).is_none());
        // Table à 2 symboles par touche (un seul groupe, sans AltGr).
        let small = [b'a' as u32, b'A' as u32, b'b' as u32, 0];
        let g = Typable::from_keysyms(group_keysyms(&small, 2, 0).unwrap());
        assert_eq!(g.first_missing("aAb"), None);
        // Disposition illisible : rien n'est tapable.
        assert_eq!(Typable::default().first_missing("a"), Some('a'));
    }

    #[test]
    fn symboles() {
        assert_eq!(keysym_to_char(0xe9), Some('é'));
        assert_eq!(keysym_to_char(0x0100_2713), Some('✓'));
        assert_eq!(keysym_to_char(0xad1), Some('’'));
        assert_eq!(keysym_to_char(0x13bd), Some('œ'));
        assert_eq!(keysym_to_char(0xfe52), None, "touche morte");
        assert_eq!(keysym_to_char(0xff0d), None, "Return");
    }
}
