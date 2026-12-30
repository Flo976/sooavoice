//! Démarrage avec la session : `~/.config/autostart/sooavoice.desktop`, lu par tous les bureaux.
//!
//! « Activé » = fichier présent, sans `Hidden=true` ni `X-GNOME-Autostart-enabled=false` : c'est ainsi que
//! les réglages des bureaux notent une désactivation.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

pub use super::commun::RunKeyCheck;

fn fichier() -> Result<PathBuf> {
    Ok(crate::sys::dossiers::itinerant()?.join("autostart").join("sooavoice.desktop"))
}

pub fn is_enabled() -> Result<bool> {
    Ok(lire(&fichier()?)?.is_some_and(|t| actif(&t)))
}

pub fn set_enabled(on: bool) -> Result<()> {
    regler(&fichier()?, &std::env::current_exe().context("chemin du programme")?, on)
}

/// Au lancement : l'inscription n'est réécrite que si elle est active et que le programme qu'elle désigne
/// n'existe plus. Une désactivation faite dans le bureau reste, une ligne arrangée à la main aussi.
pub fn refresh_if_missing() -> Result<Option<RunKeyCheck>> {
    rafraichir(&fichier()?, &std::env::current_exe().context("chemin du programme")?)
}

fn rafraichir(f: &Path, exe: &Path) -> Result<Option<RunKeyCheck>> {
    let Some(t) = lire(f)?.filter(|t| actif(t)) else { return Ok(None) };
    let etat = match valeur(&t, "Exec").and_then(programme) {
        Some(p) if p == exe => RunKeyCheck::Current,
        // « env VAR=… sooavoice », par exemple : ce nom est cherché dans PATH, pas ici.
        Some(p) if !p.is_absolute() || p.is_file() => RunKeyCheck::OtherExisting(p),
        p => RunKeyCheck::Missing(p.unwrap_or_default()),
    };
    if matches!(etat, RunKeyCheck::Missing(_)) {
        regler(f, exe, true)?;
    }
    Ok(Some(etat))
}

fn regler(f: &Path, exe: &Path, on: bool) -> Result<()> {
    if !on {
        return match std::fs::remove_file(f) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e).with_context(|| format!("suppression de {}", f.display())),
            _ => Ok(()),
        };
    }
    // Programme remplacé pendant qu'il tourne : Linux ajoute « (deleted) » à son chemin.
    if !exe.is_file() {
        bail!("programme introuvable : {}", exe.display());
    }
    let exe = exe.to_str().context("le chemin du programme n'est pas en UTF-8")?;
    std::fs::create_dir_all(f.parent().context("dossier de démarrage")?)?;
    // D'un coup : un bureau ne lit jamais un fichier à moitié écrit.
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, contenu(exe)).and_then(|()| std::fs::rename(&tmp, f)).with_context(|| format!("écriture de {}", f.display()))
}

fn contenu(exe: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Sooavoice\nComment=Dictée vocale locale\nExec={} --autostart\nIcon=sooavoice\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        entre_guillemets(exe)
    )
}

fn lire(f: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(f) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("lecture de {}", f.display())),
    }
}

/// Valeur d'une clé de la partie `[Desktop Entry]`.
fn valeur<'a>(t: &'a str, cle: &str) -> Option<&'a str> {
    t.lines()
        .map(str::trim)
        .skip_while(|l| *l != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.split_once('=').filter(|(c, _)| c.trim_end() == cle))
        .map(|(_, v)| v.trim_start())
}

fn actif(t: &str) -> bool {
    valeur(t, "Exec").is_some() && valeur(t, "Hidden") != Some("true") && valeur(t, "X-GNOME-Autostart-enabled") != Some("false")
}

/// Argument de `Exec` : guillemets, avec les protections de la norme. La barre oblique inverse l'est
/// deux fois, comme argument puis comme texte du fichier ; « % » annonce un paramètre.
fn entre_guillemets(exe: &str) -> String {
    let mut r = String::from('"');
    for c in exe.chars() {
        match c {
            '"' | '`' | '$' => r.extend(['\\', '\\', c]),
            '\\' => r.push_str(r"\\\\"),
            '%' => r.push_str("%%"),
            c => r.push(c),
        }
    }
    r.push('"');
    r
}

/// Programme d'une ligne `Exec`, avec ou sans guillemets.
fn programme(exec: &str) -> Option<PathBuf> {
    // Protection du texte du fichier, puis celle de l'argument.
    let mut texte = String::new();
    let mut l = exec.chars();
    while let Some(c) = l.next() {
        match c {
            '\\' => match l.next()? {
                's' => texte.push(' '),
                't' => texte.push('\t'),
                c => texte.push(c),
            },
            c => texte.push(c),
        }
    }
    let mut r = String::new();
    let guillemets = texte.starts_with('"');
    let mut l = texte.strip_prefix('"').unwrap_or(&texte).chars();
    loop {
        match l.next() {
            Some('"') if guillemets => break,
            Some(' ') | None if !guillemets => break,
            None => return None,
            Some('\\') if guillemets => r.push(l.next()?),
            Some('%') => {
                if l.next()? != '%' {
                    return None;
                }
                r.push('%');
            }
            Some(c) => r.push(c),
        }
    }
    (!r.is_empty()).then(|| r.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chemin_protege_puis_relu() {
        for p in ["/opt/sooavoice/sooavoice", "/home/a/Mes outils/été/sooavoice", r#"/a"b/$HOME/`c`/d\e/100%/f\\g"#] {
            let t = contenu(p);
            assert_eq!(valeur(&t, "Exec").and_then(programme), Some(PathBuf::from(p)), "{t}");
        }
        assert_eq!(entre_guillemets(r"/a$b\c"), r#""/a\\$b\\\\c""#);
        assert_eq!(programme("/usr/bin/sooavoice --autostart"), Some("/usr/bin/sooavoice".into()));
        for mauvais in ["", "\"", "\"/a", "%f", "\"\" x"] {
            assert_eq!(programme(mauvais), None, "{mauvais}");
        }
    }

    #[test]
    fn desactive_depuis_le_bureau() {
        let t = contenu("/x");
        assert!(actif(&t));
        assert!(!actif(&t.replace("enabled=true", "enabled=false")));
        assert!(!actif(&format!("{t}Hidden=true\n")));
        assert!(actif(&format!("{t}\n[Desktop Action x]\nHidden=true\n")), "autre partie");
        assert!(!actif("[Desktop Entry]\nName=x\n"));
    }

    #[test]
    fn cycle_dans_un_dossier_d_essai() {
        let d = std::env::temp_dir().join(format!("sooavoice-demarrage-{}", std::process::id()));
        let (f, exe, autre) = (d.join("autostart").join("sooavoice.desktop"), d.join("sooavoice"), d.join("autre"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(&exe, "").unwrap();
        std::fs::write(&autre, "").unwrap();
        assert_eq!(rafraichir(&f, &exe).unwrap(), None);
        regler(&f, &exe, true).unwrap();
        assert!(actif(&lire(&f).unwrap().unwrap()));
        assert_eq!(rafraichir(&f, &exe).unwrap(), Some(RunKeyCheck::Current));
        assert_eq!(rafraichir(&f, &autre).unwrap(), Some(RunKeyCheck::OtherExisting(exe.clone())));
        // Programme inscrit disparu : remplacé par celui-ci.
        std::fs::remove_file(&exe).unwrap();
        assert_eq!(rafraichir(&f, &autre).unwrap(), Some(RunKeyCheck::Missing(exe.clone())));
        assert_eq!(rafraichir(&f, &autre).unwrap(), Some(RunKeyCheck::Current));
        assert!(regler(&f, &exe, true).is_err(), "programme absent");
        // Désactivé dans le bureau, puis programme déplacé : rien n'est réactivé.
        let coupe = contenu("/nulle/part/sooavoice").replace("enabled=true", "enabled=false");
        // Ligne arrangée à la main : gardée.
        let a_la_main = contenu("/x").replace("\"/x\"", "env GDK_BACKEND=x11 /nulle/part/sooavoice");
        for (t, attendu) in [(coupe, None), (a_la_main, Some(RunKeyCheck::OtherExisting("env".into())))] {
            std::fs::write(&f, &t).unwrap();
            assert_eq!(rafraichir(&f, &autre).unwrap(), attendu);
            assert_eq!(lire(&f).unwrap().unwrap(), t);
        }
        regler(&f, &autre, false).unwrap();
        regler(&f, &autre, false).unwrap();
        assert!(!f.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
