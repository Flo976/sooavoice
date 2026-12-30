//! Les fichiers de la page, dans l'exécutable : les mêmes pour tous les systèmes.

use super::Genre;

const INDEX: &str = include_str!("../../../assets/interface/index.html");

/// Fichier de la page : (contenu, type). None : rien d'autre n'existe.
pub fn fichier(nom: &str, genre: Genre, sombre: bool) -> Option<(Vec<u8>, &'static str)> {
    Some(match nom {
        // Le thème est écrit dans la page : elle ne s'ouvre jamais dans l'autre couleur.
        "" => {
            let mut page = if sombre { INDEX.replace("data-theme=\"clair\"", "data-theme=\"sombre\"") } else { INDEX.to_string() };
            if genre == Genre::Fin {
                page = page.replace("data-vue=\"principale\"", "data-vue=\"fin\"").replace("<title>Sooavoice<", "<title>Fin de réunion<");
            }
            (page.into_bytes(), "text/html; charset=utf-8")
        }
        "app.css" => (include_bytes!("../../../assets/interface/app.css").to_vec(), "text/css; charset=utf-8"),
        "app.js" => (include_bytes!("../../../assets/interface/app.js").to_vec(), "text/javascript; charset=utf-8"),
        "inter-regular.ttf" => (include_bytes!("../../../assets/fonts/inter-regular.ttf").to_vec(), "font/ttf"),
        "inter-semibold.ttf" => (include_bytes!("../../../assets/fonts/inter-semibold.ttf").to_vec(), "font/ttf"),
        "jbmono-500.ttf" => (include_bytes!("../../../assets/fonts/jbmono-500.ttf").to_vec(), "font/ttf"),
        _ => return None,
    })
}

/// Page propre à Linux et à macOS (`autres.js`) : la même, avec son contenu à elle.
#[cfg(not(windows))]
pub fn page_en_plus(nom: &str, vue: &str, titre: &str, sombre: bool) -> Option<(Vec<u8>, &'static str)> {
    Some(match nom {
        "" => {
            let (page, genre) = fichier("", Genre::Principale, sombre)?;
            let page = String::from_utf8(page).ok()?;
            let page = page
                .replace("data-vue=\"principale\"", &format!("data-vue=\"{vue}\""))
                .replace("<title>Sooavoice<", &format!("<title>{titre}<"))
                .replace("<link rel=\"stylesheet\" href=\"app.css\">", "<link rel=\"stylesheet\" href=\"app.css\">\n<link rel=\"stylesheet\" href=\"autres.css\">")
                .replace("<script src=\"app.js\"", "<script src=\"autres.js\" defer></script>\n<script src=\"app.js\"");
            (page.into_bytes(), genre)
        }
        "autres.css" => (include_bytes!("../../../assets/interface/autres.css").to_vec(), "text/css; charset=utf-8"),
        "autres.js" => (include_bytes!("../../../assets/interface/autres.js").to_vec(), "text/javascript; charset=utf-8"),
        _ => return fichier(nom, Genre::Principale, sombre),
    })
}
