//! Export Markdown de la base (`PC.md`), régénéré à chaque mise à jour : lisible par Claude
//! (délégation, partie B) et par Florent. Domaines seulement pour les sites, jamais d'adresse.

use std::fmt::Write as _;
use std::path::Path;

use super::{AliasTarget, Index, Kind};

/// Sites listés au plus (les plus visités).
const MAX_SITES: usize = 80;

/// Contenu de `PC.md`.
pub fn render(index: &Index) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Ce PC (base de connaissance du mode pilote de Sooavoice)\n");
    let _ = writeln!(
        s,
        "Généré automatiquement le {} à partir du menu Démarrer, des applis du Store, de l'historique \
         des navigateurs (domaines visités souvent, jamais d'adresse complète) et des dossiers courants. \
         Ne pas modifier : réécrit à chaque mise à jour.\n",
        chrono::Local::now().format("%d/%m/%Y %H:%M")
    );
    let profile_label = |dir: &str| index.profiles.iter().find(|p| p.dir == dir).map(|p| p.label().to_string()).unwrap_or_else(|| dir.to_string());

    let mut apps: Vec<_> = index.entries().filter(|e| e.kind == Kind::App).collect();
    apps.sort_by_key(|e| e.name.to_lowercase());
    let _ = writeln!(s, "## Applications ({})\n", apps.len());
    for e in apps {
        let _ = writeln!(s, "- {} — `{}`", e.name, e.target);
    }

    let mut sites: Vec<_> = index.entries().filter(|e| e.kind == Kind::Site).collect();
    sites.sort_by(|a, b| index.usage(b).cmp(&index.usage(a)).then(a.target.cmp(&b.target)));
    let _ = writeln!(s, "\n## Sites fréquents ({})\n", sites.len());
    for e in sites.into_iter().take(MAX_SITES) {
        let profile = e.profile.as_deref().map(|d| format!("Chrome, profil {} (`{d}`)", profile_label(d))).unwrap_or_else(|| "navigateur par défaut".into());
        let title = if e.name != e.target { format!(" — {}", e.name) } else { String::new() };
        let _ = writeln!(s, "- {}{title} — {} visites — {profile}", e.target, e.visits);
    }

    let _ = writeln!(s, "\n## Profils Chrome ({})\n", index.profiles.len());
    let _ = writeln!(s, "Ouvrir un profil : `chrome.exe --profile-directory=\"<dossier>\" <adresse>`.\n");
    let mut profiles: Vec<_> = index.profiles.iter().collect();
    profiles.sort_by(|a, b| b.visits.cmp(&a.visits).then(a.dir.cmp(&b.dir)));
    for p in profiles {
        let _ = writeln!(s, "- `{}` — {} — {} visites", p.dir, if p.names.is_empty() { "(sans nom)".into() } else { p.names.join(", ") }, p.visits);
    }

    for (kind, title) in [(Kind::Folder, "Dossiers"), (Kind::File, "Fichiers récents")] {
        let mut v: Vec<_> = index.entries().filter(|e| e.kind == kind).collect();
        v.sort_by_key(|e| e.name.to_lowercase());
        let _ = writeln!(s, "\n## {title} ({})\n", v.len());
        for e in v {
            let _ = writeln!(s, "- {} — `{}`", e.name, e.target);
        }
    }

    let _ = writeln!(s, "\n## Alias appris ({})\n", index.aliases.len());
    for a in &index.aliases {
        let what = match &a.target {
            AliasTarget::Profile(d) => format!("profil Chrome {} (`{d}`)", profile_label(d)),
            // Hôte seul, comme la liste des sites : jamais d'adresse dans PC.md.
            AliasTarget::Site(u) => super::privacy::host_of(u).unwrap_or_else(|| a.label.clone()),
            AliasTarget::Shell(t) => format!("`{t}`"),
        };
        let _ = writeln!(s, "- {} → {what}", a.name);
    }
    s
}

/// Écrit `PC.md` (fichier temporaire puis renommage : jamais à moitié écrit).
pub fn write(index: &Index, path: &Path) -> std::io::Result<()> {
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, render(index))?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::super::tests::sample;

    #[test]
    fn export_markdown() {
        let md = super::render(&sample());
        assert!(md.contains("## Applications"));
        assert!(md.contains("- Affinity Photo 2 — `C:\\Menu\\Affinity Photo 2.lnk`"));
        assert!(md.contains("- www.malt.fr — Malt — 40 visites — Chrome, profil Travail (`Profile 5`)"));
        assert!(md.contains("- outil.dev — 12 visites — navigateur par défaut"));
        assert!(md.contains("- `Profile 5` — Travail, dexyu — 300 visites"));
        assert!(md.contains("- développeur → profil Chrome Travail (`Profile 5`)"));
        // Alias de site : l'hôte seul.
        let mut i = sample();
        i.set_alias(super::super::Alias {
            key: "crm".into(),
            name: "mon CRM".into(),
            target: super::super::AliasTarget::Site("https://app.exemple.fr/".into()),
            label: "app.exemple.fr".into(),
        });
        let md2 = super::render(&i);
        assert!(md2.contains("- mon CRM → app.exemple.fr\n"), "{md2}");
        assert!(!md2.contains("https://"), "{md2}");
        assert!(md.contains("## Dossiers (2)"));
        // Jamais d'adresse complète : seulement des hôtes.
        assert!(!md.contains("https://www.malt.fr/"));
    }
}
