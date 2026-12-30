"""Licences du code compilé dans le programme Linux : licences-rust.py DÉPÔT SORTIE.txt

Suit les dépendances d'exécution données par cargo et recopie les textes que chaque crate fournit, une
seule fois chacun. Une crate sans texte est listée avec sa licence déclarée et ses auteurs.
"""
import collections, json, pathlib, re, subprocess, sys

depot, sortie = sys.argv[1:]
m = json.loads(subprocess.run(
    ["cargo", "metadata", "--format-version=1", "--locked", "--offline", "--no-default-features", "--features", "vulkan",
     "--filter-platform", "x86_64-unknown-linux-gnu"], cwd=depot, check=True, stdout=subprocess.PIPE).stdout)
paquets = {p["id"]: p for p in m["packages"]}
noeuds = {n["id"]: n for n in m["resolve"]["nodes"]}
vus, reste = set(), [m["resolve"]["root"]]
while reste:
    i = reste.pop()
    if i not in vus:
        vus.add(i)
        reste += [d["pkg"] for d in noeuds[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]

NOM = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense)", re.I)
textes, sans = collections.OrderedDict(), []


def ajouter(texte, qui):
    cle = " ".join(texte.split())
    textes.setdefault(cle, (texte.strip("\n"), []))[1].append(qui)


for p in sorted((paquets[i] for i in vus if paquets[i]["source"]), key=lambda p: (p["name"], p["version"])):
    qui = f"{p['name']} {p['version']}"
    dossier = pathlib.Path(p["manifest_path"]).parent
    fichiers = sorted(f for f in dossier.iterdir() if NOM.match(f.name) and f.is_file() and f.suffix != ".rs")
    for d in dossier.iterdir():  # dossier LICENSES/, norme REUSE
        if d.is_dir() and NOM.match(d.name):
            fichiers += sorted(f for f in d.iterdir() if f.is_file())
    for f in fichiers:
        ajouter(f.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n"), qui)
    if not fichiers:
        sans.append(f"{qui} : {p['license'] or 'voir ' + str(p['license_file'])} ; {re.sub(' *<[^>]*>', '', ', '.join(p['authors'])) or 'auteurs non indiqués'} ; {p['repository'] or ''}")
    if p["name"] == "whisper-rs-sys":
        ajouter((dossier / "whisper.cpp" / "LICENSE").read_text(encoding="utf-8"), "whisper.cpp et ggml (dans whisper-rs-sys)")

with open(sortie, "w", encoding="utf-8", newline="\n") as s:
    s.write(f"Code tiers compilé dans sooavoice : {len(vus)} crates Rust, whisper.cpp et SQLite (domaine\n"
            "public). Chaque texte est précédé des composants qu'il couvre. Bibliothèque standard de Rust : rust.html.\n")
    if sans:
        s.write("\nSans texte de licence dans leur archive (licence déclarée ; auteurs ; source) :\n" + "".join(f"- {x}\n" for x in sans))
    for texte, qui in textes.values():
        s.write("\n" + "=" * 100 + "\n" + ", ".join(dict.fromkeys(qui)) + "\n" + "=" * 100 + "\n\n" + texte + "\n")
print(f"licences : {len(vus)} crates, {len(textes)} textes, {len(sans)} sans texte")
