//! Listes de mots et petites fonctions de texte partagées par le gardien et la passe.

pub fn sans_accent(c: char) -> char {
    match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' => 'a',
        'À' | 'Â' | 'Ä' | 'Á' => 'A',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'É' | 'È' | 'Ê' | 'Ë' => 'E',
        'î' | 'ï' | 'í' | 'ì' => 'i',
        'Î' | 'Ï' => 'I',
        'ô' | 'ö' | 'ó' | 'ò' => 'o',
        'Ô' | 'Ö' => 'O',
        'ù' | 'û' | 'ü' | 'ú' => 'u',
        'Ù' | 'Û' | 'Ü' => 'U',
        'ç' => 'c',
        'Ç' => 'C',
        'ÿ' => 'y',
        _ => c,
    }
}

pub fn sans_accents(s: &str) -> String {
    s.chars().map(sans_accent).collect()
}

/// Lettres et chiffres seuls, en minuscules et sans accents (« Sooa-Voice » → « sooavoice »).
pub fn norme(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).map(sans_accent).collect()
}

/// Lettres seules, en minuscules (accents gardés) : sert au plafond de 20 %.
pub fn lettres(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphabetic()).collect()
}

pub fn distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut prec: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cour = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let sub = prec[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            cour[j] = sub.min(prec[j] + 1).min(cour[j - 1] + 1);
        }
        prec = cour;
    }
    prec[b.len()]
}

pub fn distance_str(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    distance(&a, &b)
}

pub fn dans(liste: &[&str], mot: &str) -> bool {
    liste.contains(&mot)
}

pub fn majuscule_initiale(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}

pub fn capitaliser(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) => c.to_uppercase().chain(cs).collect(),
        None => String::new(),
    }
}

/// Hésitations que l'on peut retirer (jamais « bon », « bien », « alors »). « ben », « bah » et
/// « beh » en sont (décision du 21/12/2026) ; « ben » est aussi un prénom : voir
/// [`HESITATIONS_PRENOMS`].
pub const HESITATIONS: &[&str] = &["euh", "euhh", "euuh", "heu", "heuu", "heuh", "hum", "hmm", "hm", "ben", "bah", "beh"];

/// Hésitations qui sont aussi des prénoms (« Ben arrive demain », « j'ai appelé ben ce matin ») :
/// retirées seulement en tête de proposition, et avec une majuscule seulement en tête de phrase
/// devant un mot qui ne peut pas suivre un sujet nommé (« Ben je crois », « Ben oui »).
pub const HESITATIONS_PRENOMS: &[&str] = &["ben"];

/// Hésitations qui sont aussi des noms (« un hum », « M. Bah », « chez Ben ») : jamais retirées après un
/// titre, un déterminant ou une préposition, ni avec une majuscule hors tête de phrase.
pub const HESITATIONS_NOMS: &[&str] = &["hum", "hmm", "hm", "ben", "bah", "beh"];

/// Conjonctions de coordination : une hésitation qui les suit en fin de proposition (« entre oui et
/// euh. », « rouge ou euh ? ») est le mot dit, ou le doute : elle reste, sinon la conjonction
/// resterait orpheline.
pub const CONJONCTIONS_COORDINATION: &[&str] = &["et", "ou", "ni", "mais", "puis", "car", "donc", "or"];

/// Prépositions devant un nom (« chez Bah », « avec Ben », « sans hum ») ; pas « a » (« il a hum… »).
pub const PREPOSITIONS_NOM: &[&str] =
    &["de", "d", "du", "des", "à", "au", "aux", "en", "sur", "dans", "pour", "avec", "par", "sans", "sous", "chez", "entre", "vers", "contre"];

/// Titres écrits en entier devant un nom (« Monsieur Bah », « docteur Ben »).
pub const TITRES_LONGS: &[&str] = &["monsieur", "madame", "mademoiselle", "docteur", "maître", "professeur"];

/// Mots qui suivent « ben » hésitation (« Ben je crois », « et ben oui ») et jamais « Ben » prénom
/// sujet (« Ben a terminé », « Ben arrive ») : pronoms sujets, oui, non, si, voilà. Ni « nous »,
/// « vous » (« Ben vous appelle demain », « Ben nous rejoint » : pronoms compléments après le
/// prénom), ni « écoute » (« Ben écoute la radio »).
pub const APRES_BEN_HESITATION: &[&str] =
    &["je", "j", "tu", "on", "c", "ça", "oui", "non", "si", "voilà", "voila", "alors", "bon", "écoutez"];

/// Lettres seules qui sont des mots français (« à », « a », « y », « ô », « où » mal coupé en
/// « ù », « ç' ») : comptées françaises par le gardien, jamais comme une lettre épelée.
pub const LETTRES_FRANCAISES: &[&str] = &["a", "à", "y", "ô", "ù", "ç"];

/// Mots élidés (devant une apostrophe) : toujours des mots français.
pub const ELIDES: &[&str] = &["l", "d", "j", "m", "t", "s", "n", "c", "qu", "jusqu", "lorsqu", "puisqu", "quoiqu", "presqu"];

/// Mots de négation (hors « ne », compté à part).
pub const NEGATIONS: &[&str] = &[
    "pas", "jamais", "rien", "plus", "personne", "aucun", "aucune", "guère", "nul", "nulle", "ni", "sans", "non", "nullement",
];

/// Mots devant lesquels on peut ajouter « ne » ou « n' ». « plus » n'y suffit pas seul : à
/// l'oral « on a plus de temps » veut aussi dire « davantage » (voir [`COMPLEMENTS_NE_SURS`]).
pub const COMPLEMENTS_NE: &[&str] = &["pas", "jamais", "rien", "plus", "personne", "aucun", "aucune", "guère"];

/// Compléments sans ambiguïté : « ne » ne s'ajoute que devant l'un d'eux (« plus » seulement
/// s'il est suivi de l'un d'eux : « plus jamais », « plus rien »).
pub const COMPLEMENTS_NE_SURS: &[&str] = &["pas", "jamais", "rien", "personne", "aucun", "aucune", "guère"];

/// Pronoms compléments qui peuvent se placer entre « ne » et le verbe.
pub const CLITIQUES: &[&str] = &["me", "m", "te", "t", "se", "s", "le", "la", "les", "l", "lui", "leur", "y", "en", "nous", "vous"];

/// Mots qui ne peuvent pas être le verbe d'une négation « ne … pas » : déterminants,
/// prépositions, conjonctions, pronoms sujets, adverbes.
pub const NON_VERBES: &[&str] = &[
    "le", "la", "les", "l", "un", "une", "des", "du", "de", "d", "au", "aux", "ce", "cet", "cette", "ces", "mon", "ma",
    "mes", "ton", "ta", "tes", "son", "sa", "ses", "notre", "nos", "votre", "vos", "leur", "leurs", "à", "dans", "sur",
    "sous", "avec", "pour", "par", "sans", "chez", "vers", "entre", "et", "ou", "où", "mais", "donc", "or", "ni", "car",
    "que", "qu", "si", "quand", "comme", "je", "j", "tu", "il", "elle", "on", "ils", "elles", "ne", "n", "très", "trop",
    "bien", "mal", "plus", "moins", "aussi", "encore", "déjà", "toujours", "souvent", "jamais", "pas", "rien", "peu",
    "ici", "là", "oui", "non", "qui", "quoi", "dont", "tout", "tous", "toute", "toutes",
];

/// Marqueurs de discours : devant une hésitation encadrée de virgules (« Bon, euh, on y va »),
/// leur virgule reste quand l'hésitation est retirée (« Bon, on y va »).
pub const MARQUEURS_DISCOURS: &[&str] = &[
    "bon", "alors", "donc", "oui", "non", "si", "bref", "enfin", "voilà", "voila", "bien", "ok", "okay", "ouais", "ah",
    "oh", "eh", "puis", "ensuite", "certes", "attention", "écoute", "écoutez", "tiens", "dis", "dites",
];

/// Marqueurs qui ouvrent une phrase et se suivent d'une virgule (« Attention, la base… »,
/// « En revanche, le module… ») : la virgule ajoutée juste après eux ne change rien.
pub const MARQUEURS_TETE: &[&str] = &[
    "attention", "cependant", "toutefois", "néanmoins", "pourtant", "bref", "ensuite", "finalement", "heureusement",
    "malheureusement", "alors", "ok", "enfin", "en revanche", "par contre", "par ailleurs", "en effet",
    "du coup", "en fait", "au fait", "d'ailleurs", "en outre", "d'abord", "au final",
];

/// Locutions qu'une ponctuation ajoutée au milieu couperait en deux sens (« de plus en plus » ≠
/// « de plus, en plus »).
pub const LOCUTIONS_SANS_VIRGULE: &[&str] = &[
    "de plus en plus", "de moins en moins", "de mieux en mieux", "de pire en pire", "de temps en temps", "peu à peu",
    "petit à petit", "pas à pas", "au fur et à mesure", "tout à fait", "tout de suite", "en plus de",
];

/// Mots-outils courts dont la répétition juste à côté est un bégaiement (« je je viens », « le le
/// serveur », « que que tu »). Liste fermée : un autre mot répété porte souvent le sens (« très
/// très fort », « Oh là là », « kif kif », redoublements malgaches). Ni « son » ni « ton », qui
/// sont aussi des noms (« son son de guitare », « Baisse ton ton de voix », « Le son son est
/// parfait »). Ni « est » (« La zone Est est fermée », « La façade est est fissurée »), ni « elle »,
/// « elles », « lui » (complément puis sujet : « Pour elle elle a tout fait », « Et lui lui a
/// répondu ») : voir [`REPETITIONS_PORTEUSES`]. Même pour ceux de la liste, le doublon n'est retiré
/// que si un mot suit.
pub const BEGAIEMENTS: &[&str] = &[
    "je", "j", "tu", "il", "ils", "on", "le", "la", "les", "l", "des", "du", "de", "d", "au", "aux",
    "ce", "c", "cet", "cette", "ces", "mon", "ma", "mes", "ta", "tes", "sa", "ses", "notre", "nos",
    "votre", "vos", "leur", "leurs", "que", "qu", "qui", "et", "mais", "donc", "à", "en", "y", "dans", "sur", "pour",
    "par", "avec", "ne", "n", "se", "s", "me", "m", "te", "t",
];

/// Mots dont la répétition juste à côté porte souvent le sens (point cardinal puis verbe, pronom
/// complément puis sujet) : jamais retirés comme doublons, et comptés deux fois par les invariants.
pub const REPETITIONS_PORTEUSES: &[&str] = &["est", "elle", "elles", "lui"];

/// Mots répétés qui ne sont pas des doublons.
/// « faire faire » est le factitif (« je vais faire faire les travaux » : par quelqu'un d'autre).
pub const DOUBLONS_PERMIS: &[&str] = &["nous", "vous", "faire"];

/// Traits d'union qu'on n'ajoute ni ne retire (« peut être » ≠ « peut-être »).
pub const TRAITS_INTERDITS: &[(&str, &str)] = &[("peut", "être")];

/// Ponctuation qu'une correction peut ajouter, retirer ou changer.
pub fn ponct_permise(t: &str) -> bool {
    matches!(t, "," | ";" | ":" | "!" | "…") || (!t.is_empty() && t.chars().all(|c| c == '.'))
}

/// Paires d'accents qui changent de mot mais qu'on accepte (liste fermée). Le gardien ne les
/// accepte que dans un seul sens et dans un contexte sûr (voir `garde::accent_ferme_ok`).
pub const ACCENTS_PERMIS: &[(&str, &str)] =
    &[("a", "à"), ("ou", "où"), ("la", "là"), ("sur", "sûr"), ("du", "dû"), ("mur", "mûr"), ("sure", "sûre"), ("surs", "sûrs")];

/// Mots dont l'accent change le sens : aucune édition d'accent hors liste fermée.
pub const ACCENTS_RISQUES: &[&str] = &[
    "a", "à", "ou", "où", "la", "là", "sur", "sûr", "du", "dû", "mur", "mûr", "des", "dès", "tache", "tâche", "peche",
    "pêche", "péché", "pécher", "pêcher", "cote", "côte", "côté", "coté", "mais", "maïs", "jeune", "jeûne", "foret",
    "forêt", "pate", "pâte", "pâté", "cru", "crû", "notre", "nôtre", "votre", "vôtre", "eut", "eût", "fut", "fût",
    "roder", "rôder", "mat", "mât", "boite", "boîte", "sale", "salé", "pres", "prés", "près", "prêté",
    "pecheur", "pécheur", "pêcheur", "pecheresse", "pécheresse", "pêché", "chasse", "châsse", "hale", "hâle", "acre",
    "âcre", "colon", "côlon", "pecher", "cure", "curé", "retraite", "retraité",
];

/// Déterminants et nombres qui marquent un pluriel devant un nom.
pub const PLURIELS: &[&str] = &[
    "les", "des", "ces", "mes", "tes", "ses", "nos", "vos", "leurs", "aux", "plusieurs", "quelques", "certains",
    "certaines", "différents", "différentes", "divers", "diverses", "nombreux", "nombreuses",
];

/// Mots outils : jamais d'édition de finale sur eux (« leur » ≠ « leurs », « peu » ≠ « peux »).
pub const MOTS_OUTILS: &[&str] = &[
    "le", "la", "les", "l", "un", "une", "des", "du", "de", "d", "au", "aux", "ce", "cet", "cette", "ces", "mon", "ma",
    "mes", "ton", "ta", "tes", "son", "sa", "ses", "notre", "nos", "votre", "vos", "leur", "leurs", "quel", "quelle",
    "quels", "quelles", "tout", "tous", "toute", "toutes", "je", "tu", "il", "elle", "on", "nous", "vous", "ils",
    "elles", "me", "te", "se", "lui", "eux", "y", "en", "ne", "pas", "plus", "que", "qui", "quoi", "dont", "où", "ou",
    "et", "mais", "donc", "or", "ni", "car", "si", "peu", "vers", "sans", "sous", "sur", "chez", "dans", "avec", "pour",
    "par", "entre", "foi", "fois", "foie", "prix", "pris", "cour", "cours", "court", "ver", "verre", "vert",
];

/// Formes de « être » (et adverbes) devant lesquelles « sûr », « mûr », « là » se lisent sans doute.
pub const ETRE: &[&str] = &[
    "est", "suis", "es", "sommes", "êtes", "sont", "était", "étais", "étaient", "sera", "serai", "seras", "serons",
    "serez", "seront", "être", "été", "soit", "sois", "très", "trop", "pas", "plus", "bien", "tout",
];

/// Mots après lesquels « a » est sûrement la préposition « à » (« il est a la maison »).
pub const AVANT_A_PREPOSITION: &[&str] = &[
    "est", "suis", "es", "sommes", "êtes", "sont", "était", "étais", "étaient", "vais", "vas", "va", "allons", "allez",
    "vont", "jusqu", "jusque", "grâce", "face", "quant",
];
// Les formes conjuguées (« pense », « parle », « arrive », « habite », « commence »…) n'y sont
// pas : elles finissent aussi un sujet (« ce que je pense a changé », « le train qui arrive a du
// retard », « le client qui habite a deux maisons »). Après elles, « a » ne devient « à » que si
// un pronom sujet les précède (voir `garde::verbe_apres_sujet`). Les infinitifs et participes
// ont leurs listes à part, avec un contexte exigé.

/// Mots après lesquels « a jour » est « à jour » (« mise à jour », « mettre à jour », « tenir à
/// jour ») : après eux, « a » ne peut pas être le verbe avoir.
pub const AVANT_A_JOUR: &[&str] = &[
    "mise", "mises", "mis", "mettre", "met", "mets", "mettent", "mettez", "mettons", "mettait", "remettre", "remis",
    "remise", "remet", "tenir", "tiens", "tient", "tenez", "tenu", "tenue", "tenus", "tenues",
];

/// Infinitifs après lesquels « a » est « à », seulement juste après un verbe de [`MODAUX`]
/// (« je vais penser a toi ») : un infinitif sujet garde « a » verbe (« parler a ses risques »).
pub const INFINITIFS_AVANT_A: &[&str] = &[
    "aller", "penser", "habiter", "arriver", "commencer", "continuer", "parler", "téléphoner", "rentrer", "rester",
];

/// Participes et adjectifs après lesquels « a » est « à », seulement juste après une forme de
/// être ou avoir (« j'ai pensé a toi », « je suis prêt a partir ») : seuls, ils peuvent finir un
/// sujet (« le colis resté a un défaut »).
pub const PARTICIPES_AVANT_A: &[&str] = &[
    "allé", "allée", "allés", "allées", "pensé", "parlé", "téléphoné", "rentré", "resté", "prêt", "prête", "prêts",
    "prêtes",
];

/// Pronoms sujets après lesquels « à » est sûrement le verbe « a » (« il à faim », « il y à »,
/// « on n'à »), pourvu qu'ils ouvrent la proposition (pas « je pense à elle à… »).
pub const AVANT_A_VERBE: &[&str] = &["il", "elle", "on"];

/// Pronoms sujets.
pub const SUJETS: &[&str] = &["je", "j", "tu", "il", "elle", "on", "nous", "vous", "ils", "elles"];

/// Mots qui peuvent ouvrir une proposition juste avant un pronom sujet (« et il », « s'il »).
/// « que », « qui », « ce », les prépositions n'y sont pas : après eux, le pronom peut être
/// dans une relative ou un complément (« ce que je pense a changé », « pour elle tout a… »).
pub const AVANT_SUJET: &[&str] = &[
    "et", "mais", "donc", "puis", "alors", "ensuite", "quand", "lorsque", "lorsqu", "puisque", "puisqu", "car", "si", "s",
    "ou", "ni", "or",
];

/// Déterminants : devant eux, un mot est un nom commun (« le mistral », « la justice »).
pub const DETERMINANTS: &[&str] = &[
    "le", "la", "les", "l", "un", "une", "des", "du", "au", "aux", "ce", "cet", "cette", "ces", "mon", "ma", "mes",
    "ton", "ta", "tes", "son", "sa", "ses", "notre", "nos", "votre", "vos", "leur", "leurs", "quel", "quelle", "quels",
    "quelles",
];

/// Mots qui, après « a », montrent le verbe avoir (participe, « a raison », « a faim »…).
pub const APRES_A_AVOIR: &[&str] = &[
    "été", "eu", "eue", "eus", "eues", "raison", "tort", "faim", "soif", "peur", "besoin", "envie", "froid", "chaud",
    "honte", "mal", "fait", "dit", "pris", "mis", "vu", "su", "pu", "dû", "voulu", "fini", "lieu", "beau",
];

/// Locutions où « pas » n'est pas une négation : « pas mal » (beaucoup), « pas à pas ».
pub const PAS_SANS_NEGATION: &[&str] = &["mal", "à", "a"];

/// Formes de « être » auxiliaire, au singulier et au pluriel (accord du participe).
pub const ETRE_SINGULIER: &[&str] = &["est", "suis", "es", "était", "étais", "sera", "serai", "seras"];
pub const ETRE_PLURIEL: &[&str] = &["sont", "sommes", "étaient", "étions", "seront", "serons"];

/// Formes de « avoir » auxiliaire.
pub const AVOIR: &[&str] = &["ai", "as", "a", "avons", "avez", "ont", "avait", "avais", "avaient", "aura", "aurai", "auras"];

/// Verbes après lesquels « ou ? » en fin de question est sûrement « où ? » (« tu vas ou ? »).
/// « tu viens ou ? » n'y est pas : c'est aussi « tu viens ou pas ? ».
pub const VERBES_LIEU: &[&str] = &[
    "est", "es", "suis", "sommes", "êtes", "sont", "était", "étais", "étaient", "sera", "seras", "va", "vas", "vais",
    "allons", "allez", "vont", "habite", "habites", "habitez", "habitent", "habitons", "trouve", "trouves", "trouvez",
    "trouvent", "travailles", "travaille", "travaillez", "travaillent", "vis", "vit", "vivez", "vivent",
];

/// Mots à droite desquels un trait d'union se met ou s'enlève sans changer le mot : pronoms de
/// l'inversion ou de l'impératif (« est-ce », « dis-moi », « vas-y », « a-t-il »), « -là », « -ci ».
/// Jamais entre deux noms ou adjectifs (« petit fils » ≠ « petit-fils », « beau père »).
pub const DROITE_TRAIT: &[&str] = &[
    "ce", "je", "tu", "il", "elle", "on", "nous", "vous", "ils", "elles", "moi", "toi", "lui", "leur", "le", "la", "les",
    "y", "en", "t", "là", "ci", "même", "mêmes",
];

/// Mots coupés par une apostrophe qu'on peut ajouter seule (« aujourd hui » → « aujourd'hui »).
pub const APOSTROPHES_COMPOSEES: &[(&str, &str)] =
    &[("aujourd", "hui"), ("quelqu", "un"), ("quelqu", "une"), ("presqu", "île"), ("prud", "homme"), ("prud", "hommes")];


/// Formes élidées et les formes pleines qu'elles remplacent.
pub const ELISIONS: &[(&str, &[&str])] = &[
    ("l", &["le", "la"]),
    ("d", &["de"]),
    ("j", &["je"]),
    ("m", &["me"]),
    ("t", &["te"]),
    ("s", &["se", "si"]),
    ("n", &["ne"]),
    ("qu", &["que"]),
    ("c", &["ce"]),
    ("jusqu", &["jusque"]),
    ("lorsqu", &["lorsque"]),
    ("puisqu", &["puisque"]),
    ("quoiqu", &["quoique"]),
];

/// Forme pleine d'un mot élidé (« j' » → « je », « s'il » → « si »).
pub fn forme_pleine(elide: &str, suivant: Option<&str>) -> String {
    if elide == "s" {
        return if matches!(suivant, Some("il") | Some("ils")) { "si".into() } else { "se".into() };
    }
    ELISIONS.iter().find(|(e, _)| *e == elide).map(|(_, p)| p[0].to_string()).unwrap_or_else(|| elide.to_string())
}

/// Valeur d'un nombre écrit en lettres (un et une valent 1).
pub fn valeur_nombre(mot: &str) -> Option<&'static str> {
    Some(match mot {
        "zéro" | "zero" => "0",
        "un" | "une" => "1",
        "deux" => "2",
        "trois" => "3",
        "quatre" => "4",
        "cinq" => "5",
        "six" => "6",
        "sept" => "7",
        "huit" => "8",
        "neuf" => "9",
        "dix" => "10",
        "onze" => "11",
        "douze" => "12",
        "treize" => "13",
        "quatorze" => "14",
        "quinze" => "15",
        "seize" => "16",
        "vingt" | "vingts" => "20",
        "trente" => "30",
        "quarante" => "40",
        "cinquante" => "50",
        "soixante" => "60",
        "septante" => "70",
        "huitante" | "octante" => "80",
        "nonante" => "90",
        "cent" | "cents" => "100",
        "mille" => "1000",
        "million" | "millions" => "1e6",
        "milliard" | "milliards" => "1e9",
        "premier" | "première" | "premiere" | "premiers" | "premières" => "1er",
        "deuxième" | "deuxieme" => "2e",
        "troisième" | "troisieme" => "3e",
        "quatrième" | "quatrieme" => "4e",
        "cinquième" | "cinquieme" => "5e",
        "dernier" | "dernière" | "derniere" => "dernier",
        "demi" | "demie" | "moitié" => "1/2",
        "quart" | "quarts" => "1/4",
        "tiers" => "1/3",
        "double" => "x2",
        "triple" => "x3",
        "dizaine" | "dizaines" => "~10",
        "douzaine" | "douzaines" => "~12",
        "centaine" | "centaines" => "~100",
        "millier" | "milliers" => "~1000",
        _ => return None,
    })
}

/// Dates, heures, unités et montants : à garder à l'identique.
pub const DATES_UNITES: &[&str] = &[
    "janvier", "février", "fevrier", "mars", "avril", "mai", "juin", "juillet", "août", "aout", "septembre", "octobre",
    "novembre", "décembre", "decembre", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche", "hier",
    "demain", "aujourd", "avant-hier", "matin", "midi", "après-midi", "soir", "soirée", "nuit", "minuit", "h", "min",
    "km", "kg", "cm", "mm", "mg", "ml", "cl", "kw", "kwh", "w", "go", "mo", "ko", "to", "ghz", "mhz", "hz", "euro",
    "euros", "dollar", "dollars", "centime", "centimes", "ariary", "francs", "franc", "livres", "heure", "heures",
    "minute", "minutes", "seconde", "secondes", "jour", "jours", "semaine", "semaines", "mois", "an", "ans", "année",
    "années", "mètre", "mètres", "kilomètre", "kilomètres", "kilo", "kilos", "gramme", "grammes", "litre", "litres",
    "degré", "degrés", "pourcent", "pourcents", "%", "€", "$", "£", "°",
];

/// Pronoms sujets et connecteurs : à garder à l'identique.
pub const PRONOMS_CONNECTEURS: &[&str] = &[
    "je", "tu", "il", "elle", "on", "nous", "vous", "ils", "elles", "mais", "donc", "ou", "où", "et", "or", "ni", "car",
    "si", "quand", "parce", "puisque", "lorsque", "comme", "sinon", "pourtant", "cependant", "quoique", "toutefois",
    "alors", "ensuite", "puis",
];

/// Mots français courants : jamais de rapprochement vers le vocabulaire depuis l'un d'eux.
pub const COMMUNS: &[&str] = &[
    "le", "la", "les", "l", "un", "une", "des", "du", "de", "d", "au", "aux", "et", "ou", "où", "mais", "donc", "or",
    "ni", "car", "que", "qu", "qui", "quoi", "dont", "ce", "cet", "cette", "ces", "c", "se", "s", "sa", "son", "ses",
    "mon", "ma", "mes", "ton", "ta", "tes", "notre", "nos", "votre", "vos", "leur", "leurs", "je", "j", "tu", "il",
    "elle", "on", "nous", "vous", "ils", "elles", "me", "m", "te", "t", "lui", "y", "en", "ne", "n", "pas", "plus",
    "moins", "très", "trop", "bien", "mal", "tout", "tous", "toute", "toutes", "rien", "personne", "avec", "sans",
    "pour", "par", "sur", "sous", "dans", "entre", "vers", "chez", "avant", "après", "depuis", "pendant", "comme", "si",
    "quand", "alors", "aussi", "encore", "déjà", "jamais", "toujours", "souvent", "ici", "là", "oui", "non", "être",
    "est", "sont", "était", "suis", "es", "sommes", "êtes", "été", "avoir", "ai", "as", "a", "avons", "avez", "ont",
    "avait", "faire", "fait", "fais", "font", "dire", "dit", "dis", "aller", "va", "vais", "vont", "venir", "viens",
    "vient", "voir", "vois", "voit", "vu", "savoir", "sais", "sait", "pouvoir", "peux", "peut", "veux", "veut",
    "vouloir", "falloir", "faut", "prendre", "prend", "mettre", "met", "donner", "donne", "parler", "parle", "passer",
    "passe", "trouver", "trouve", "laisser", "rester", "reste", "penser", "pense", "croire", "crois", "aimer", "aime",
    "marcher", "marche", "demander", "demande", "chose", "choses", "temps", "jour", "fois", "année", "an", "mois",
    "heure", "moment", "monde", "vie", "homme", "femme", "enfant", "gens", "main", "tête", "yeux", "maison", "travail",
    "ville", "pays", "eau", "mot", "mots", "nom", "part", "place", "point", "fin", "cas", "côté", "question", "idée",
    "exemple", "problème", "code", "codes", "clé", "cours", "sort", "sorte", "fond", "ligne", "page", "site", "texte",
    "fichier", "dossier", "boîte", "sons", "tons", "voix", "moi", "toi", "soi", "même", "autre", "autres", "chaque",
    "quelque", "plusieurs", "certain", "grand", "grande", "petit", "petite", "bon", "bonne", "nouveau", "nouvelle",
    "premier", "dernier", "vrai", "faux", "beau", "belle", "seul", "seule", "jeune", "vieux", "haut", "bas", "long",
    "court", "fort", "facile", "simple", "possible", "clair", "noir", "blanc", "rouge", "vert", "bleu", "cool", "top",
    "super", "ok", "merci", "salut", "bonjour", "bonsoir", "voici", "voilà", "ça", "cela", "ceci", "celui", "celle",
    "ceux", "chat", "chef", "client", "projet", "réunion", "équipe", "mail", "appli", "application", "logiciel",
    "modèle", "version", "test", "tests", "clic", "écran", "bouton", "menu", "fenêtre", "souris", "clavier", "micro",
    "soit", "sauf", "sert", "suite", "sujet", "semaine", "matin", "soir", "midi", "nuit", "route", "rue", "porte",
    "table", "livre", "film", "jeu", "sol", "air", "feu", "terre", "mer", "ciel", "bois", "vin", "pain", "lait", "café",
    "thé", "repas", "corps", "coeur", "mère", "père", "fils", "fille", "frère", "soeur", "ami", "amie", "amis", "papa",
    "maman", "mars", "cloche", "voie", "voile", "voyage", "classe", "cause",
    "coup", "cour", "coût", "cri", "doute", "droit", "effet", "état", "face", "fait", "forme", "groupe",
    "guerre", "histoire", "jeux", "loi", "lieu", "nombre", "ordre", "parti", "pied", "prix", "raison", "sens", "service",
    "suivant", "système", "tour", "type", "valeur", "vue", "zone", "clou",
];


/// Mots à circonflexe dont la forme sans accent n'est pas un mot français : le circonflexe
/// s'ajoute sans risque (« etre » → « être »). Les autres circonflexes restent refusés.
pub const CIRCONFLEXES_SURS: &[&str] = &[
    "être", "fenêtre", "prêt", "prête", "même", "tête", "fête", "bête", "arrêt", "intérêt", "honnête", "enquête",
    "conquête", "quête", "requête", "tempête", "île", "âge", "âme", "château", "gâteau", "bâtiment", "théâtre", "hôpital",
    "hôtel", "plutôt", "bientôt", "aussitôt", "tantôt", "tôt", "goût", "coût", "août", "croûte", "voûte", "sûrement",
    "connaître", "paraître", "apparaître", "disparaître", "naître", "maître", "chaîne", "plaît", "rôle", "contrôle",
    "drôle", "brûler", "fraîche", "entraîner", "traîner", "dîner", "aîné", "aînée",
];

/// Mots en « ré- » sans jumeau en « re- » (« resultat » n'existe pas, « repartir » ≠ « répartir »).
/// Hors de cette liste, « re » → « ré » n'est accepté que devant une voyelle (« reunion »).
pub const RE_ACCENT_SURS: &[&str] = &["résultat", "réponse", "réseau", "réseaux", "région"];

/// Locutions figées écrites avec des traits d'union : sans autre lecture possible.
pub const LOCUTIONS_TRAIT: &[&str] = &[
    "c'est-à-dire", "vis-à-vis", "au-dessus", "au-dessous", "au-delà", "au-dedans", "au-dehors", "par-dessus",
    "par-dessous", "par-delà", "ci-dessus", "ci-dessous", "là-dessus", "là-dessous", "là-bas", "là-haut", "avant-hier",
    "après-demain",
];

/// Verbes qui ne se suivent que d'un infinitif (« je vais manger », « il faut arrêter ») : après
/// eux seulement, « é » devient « er ».
pub const MODAUX: &[&str] = &[
    "vais", "vas", "va", "allons", "allez", "vont", "allait", "allais", "allaient", "faut", "fallait", "faudra",
    "faudrait", "fallu", "peux", "peut", "pouvons", "pouvez", "peuvent", "pouvait", "pouvais", "pourrait", "pourrais",
    "pu", "veux", "veut", "voulons", "voulez", "veulent", "voulait", "voulais", "voudrait", "voudrais", "voulu", "dois",
    "doit", "devons", "devez", "doivent", "devait", "devais", "devrait", "devrais", "dû",
];

/// Verbes après lesquels « ou » suivi d'un autre pronom sujet est « où » (« je sais ou il habite »).
pub const VERBES_OU_INTERROGATIF: &[&str] = &[
    "sais", "sait", "savons", "savez", "savent", "savais", "savait", "demande", "demandes", "demandons", "demandez",
    "demandent", "ignore", "ignores", "ignorons", "ignorez", "ignorent",
];

/// Mots qui ouvrent une phrase après un point ajouté : un pronom sujet seulement (une coupure
/// devant un complément ou un connecteur change la portée : « je ne mange pas. De viande »).
pub const OUVRE_PHRASE: &[&str] = &["je", "j", "tu", "il", "elle", "on", "nous", "vous", "ils", "elles", "c", "ça", "cela", "ceci"];

/// Adverbes qui peuvent séparer l'auxiliaire du participe (« ne sont pas définis », « est très
/// demandée »).
pub const ADVERBES_PARTICIPE: &[&str] = &[
    "pas", "plus", "jamais", "très", "bien", "déjà", "trop", "encore", "aussi", "vraiment", "souvent", "toujours",
    "mal", "rarement", "enfin", "presque", "parfois",
];

/// Déterminants singuliers qui disent le genre du nom (« la », « une », « cette » : féminin ;
/// « le », « un », « ce », « cet » : masculin). « mon », « ton », « son » se mettent aussi
/// devant un féminin à voyelle (« mon équipe ») : ils ne disent le genre que devant une consonne.
pub const DET_FEMININ: &[&str] = &["la", "une", "cette", "ma", "ta", "sa"];
pub const DET_MASCULIN: &[&str] = &["le", "un", "ce", "cet"];
pub const DET_POSSESSIF_M: &[&str] = &["mon", "ton", "son"];

/// Finales d'adjectifs qui ne changent qu'au pluriel par un « s » (« unitaire », « logique »,
/// « disponible ») : seules accordées après un nom pluriel (voir `garde::epithete_ok`).
pub const SUFFIXES_ADJECTIFS: &[&str] = &["aire", "ique", "able", "ible"];

/// Noms féminins courants que leur finale ne trahit pas.
pub const FEMININS: &[&str] = &[
    "sœur", "soeur", "mère", "femme", "fille", "dame", "tante", "nièce", "cousine", "copine", "amie", "voisine", "maison",
    "main", "fin", "mer", "fois", "voix", "clé", "clef", "dent", "nuit", "part", "mort", "souris", "brebis", "jument",
    "branche", "variable", "page", "base", "liste", "ligne", "règle", "méthode", "commande", "tâche", "requête", "erreur",
    "valeur", "couleur", "image", "photo", "carte", "date", "heure", "semaine", "réunion", "équipe", "personne",
];

/// Finales qui marquent un nom féminin (« filles », « voitures », « chanteuses »).
pub const SUFFIXES_FEMININS: &[&str] = &[
    "lle", "euse", "trice", "ette", "esse", "ienne", "enne", "onne", "ière", "ée", "tion", "sion", "ure", "ance", "ence",
    "ade", "ude", "ise", "ine", "ie", "té", "ante", "ente", "ate", "ote", "ive", "aine", "aise", "oise",
];
// Un nom pris à tort pour un féminin ne fait que refuser un accord : la liste peut être large.

/// Mots qui, avant « jamais », « rien », « personne », « aucun » ou « guère », peuvent leur donner
/// un sens positif (« le meilleur film qu'on ait jamais vu », « si jamais », « sans rien dire »,
/// « plus que jamais ») : « ne » n'est alors jamais ajouté.
pub const AVANT_NEGATION_POSITIVE: &[&str] = &[
    "que", "qu", "si", "sans", "avant", "plus", "moins", "mieux", "meilleur", "meilleure", "meilleurs", "meilleures",
    "pire", "pires", "seul", "seule", "seuls", "seules", "premier", "première", "premiers", "premières", "dernier",
    "dernière", "derniers", "dernières", "trop",
];

/// Mots qui ouvrent une subordonnée : une coupure forte ajoutée après eux sépare la subordonnée
/// de sa principale (« si tu viens. Je pars », « quand tu arrives. Tu m'appelles »).
pub const SUBORDONNANTS: &[&str] = &[
    "si", "quand", "lorsque", "lorsqu", "puisque", "puisqu", "comme", "quoique", "quoiqu", "que", "qu", "parce",
];

/// Verbes qui annoncent une complétive, souvent sans « que » à l'oral (« je crois il viendra ») :
/// une coupure forte juste après eux sort la suite de leur portée.
pub const VERBES_COMPLETIVE: &[&str] = &[
    "crois", "croit", "croyais", "croyait", "croient", "croyons", "croyez", "cru", "pense", "penses", "pensait",
    "pensais", "pensent", "pensons", "pensez", "pensé", "sais", "sait", "savais", "savait", "savent", "savons", "savez",
    "su", "dis", "dit", "disait", "disais", "disent", "disons", "dites", "trouve", "trouves", "trouvait", "trouvé",
    "espère", "espères", "espérait", "suppose", "supposait", "imagine", "imaginait", "sens", "sent", "vois", "voit",
    "voyait", "crains", "craint", "doute", "doutait", "paraît", "semble", "semblait", "avoue", "jure", "parie",
    "dirait", "veux", "veut", "voulait", "faut", "fallait", "promets", "promet", "explique", "annonce", "répond",
    "réponds", "entendu", "appris", "compris", "remarqué", "oublié", "rappelle",
];

/// Sigles courants qui s'écrivent en capitales (« ok » → « OK », « sms » → « SMS ») : jamais un
/// autre mot français ni un nom propre une fois en capitales.
pub const SIGLES: &[&str] = &["ok", "sms", "mms", "pdf", "usb", "gps", "url", "html", "json", "csv", "pc", "tv", "cv", "rib", "faq"];

/// Mots interrogatifs qui ouvrent une question à inversion (« où vas-tu », « que dit-il »).
pub const INTERROGATIFS: &[&str] = &["où", "ou", "quand", "comment", "pourquoi", "que", "qu", "combien", "quel", "quelle", "quels", "quelles", "qui", "quoi"];

/// Recompose les lettres accentuées écrites en deux caractères (forme NFD : « e » + accent
/// combinant) en un seul (forme NFC), pour les lettres du français. Les autres restent telles
/// quelles (un accent combinant isolé sera vu comme un signe et refusé).
pub fn composer(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let compose = match (out.chars().last(), c) {
            (Some(b), '\u{300}') => grave(b),
            (Some(b), '\u{301}') => aigu(b),
            (Some(b), '\u{302}') => circonflexe(b),
            (Some(b), '\u{308}') => trema(b),
            (Some(b), '\u{327}') => match b { 'c' => Some('ç'), 'C' => Some('Ç'), _ => None },
            _ => None,
        };
        match compose {
            Some(x) => {
                out.pop();
                out.push(x);
            }
            None => out.push(c),
        }
    }
    out
}

fn grave(b: char) -> Option<char> {
    Some(match b { 'a' => 'à', 'e' => 'è', 'u' => 'ù', 'A' => 'À', 'E' => 'È', 'U' => 'Ù', _ => return None })
}

fn aigu(b: char) -> Option<char> {
    Some(match b { 'e' => 'é', 'E' => 'É', _ => return None })
}

fn circonflexe(b: char) -> Option<char> {
    Some(match b {
        'a' => 'â', 'e' => 'ê', 'i' => 'î', 'o' => 'ô', 'u' => 'û', 'A' => 'Â', 'E' => 'Ê', 'I' => 'Î', 'O' => 'Ô',
        'U' => 'Û', _ => return None,
    })
}

fn trema(b: char) -> Option<char> {
    Some(match b { 'e' => 'ë', 'i' => 'ï', 'u' => 'ü', 'y' => 'ÿ', 'E' => 'Ë', 'I' => 'Ï', 'U' => 'Ü', _ => return None })
}
