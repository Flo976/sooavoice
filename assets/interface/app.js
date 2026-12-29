"use strict";
// Page de la grande fenêtre. Elle ne garde aucun réglage : elle dessine l'état reçu de l'application,
// et envoie des valeurs voulues. Tout texte passe par `textContent` : jamais de HTML construit.

/* ---------- briques ---------- */
const SVG = "http://www.w3.org/2000/svg";
const ICONES = {
  accueil: ["M4 11l8-7 8 7v8.5H4z", "M10 19.5v-5h4v5"],
  dictee: ["M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3z", "M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v3"],
  reunions: ["M12.5 8.5a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0z", "M2.5 19.500a6.500 6.500 0 0 1 13 0M16 5.300a3.500 3.500 0 0 1 0 6.400M18 14a6.500 6.500 0 0 1 3.500 5.500"],
  vocabulaire: ["M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3z", "M9 9h6M9 13h4"],
  historique: ["M20.5 12a8.500 8.500 0 1 1-17 0 8.500 8.500 0 0 1 17 0z", "M12 7v5l3.500 2"],
  pilote: ["M5 4l14 7-6 2-2 6z"],
  reglages: ["M4 7h9M17 7h3M4 17h3M11 17h9", "M17 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0zM11 17a2 2 0 1 1-4 0 2 2 0 0 1 4 0z"],
  loupe: ["M16.5 10.500a6 6 0 1 1-12 0 6 6 0 0 1 12 0z", "M15 15l5 5"],
  chevron: ["M9 5l7 7-7 7"],
  coche: ["M5 12.500l4.500 4.500L19 7.500"],
};
function icone(nom, petite) {
  const s = document.createElementNS(SVG, "svg");
  s.setAttribute("class", petite ? "ic s" : "ic");
  s.setAttribute("viewBox", "0 0 24 24");
  s.setAttribute("aria-hidden", "true");
  for (const d of ICONES[nom]) {
    const p = document.createElementNS(SVG, "path");
    p.setAttribute("d", d);
    s.append(p);
  }
  return s;
}
function logoS() {
  const s = document.createElementNS(SVG, "svg");
  s.setAttribute("aria-hidden", "true");
  const u = document.createElementNS(SVG, "use");
  u.setAttribute("href", "#s");
  s.append(u);
  return s;
}
// el("p", {class: "sp"}, "texte", autreNoeud) ; une propriété « on… » est un gestionnaire.
const PROPRIETES = ["checked", "selected", "disabled", "value"];
function el(nom, attrs, ...enfants) {
  const e = document.createElement(nom);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k.startsWith("on") || PROPRIETES.includes(k)) e[k] = v;
    else e.setAttribute(k, v === true ? "" : v);
  }
  e.append(...enfants.flat(Infinity).filter((x) => x != null && x !== false && x !== ""));
  return e;
}
let numero = 0;
const id = () => "n" + numero++;

/* ---------- échanges avec l'application ---------- */
let E = null; // dernier état reçu
let envoi = 0;
const attente = new Map(); // demandes sans réponse : numéro → clé
function envoyer(cle, message) {
  // Un double clic ne part qu'une fois.
  if ([...attente.values()].includes(cle)) return;
  envoi += 1;
  attente.set(envoi, cle);
  window.chrome.webview.postMessage({ ...message, id: envoi });
}
const regler = (cle, valeur) => envoyer("r:" + cle, { type: "regler", cle, valeur });
const agir = (nom, arg) => envoyer("a:" + nom + ":" + (arg || ""), arg == null ? { type: "action", nom } : { type: "action", nom, arg });
const ouvrir = (cible) => () => agir("ouvrir", cible);

function recevoir(m) {
  if (m.type === "etat") {
    E = m.etat;
    dessiner();
  } else if (m.type === "reponse") {
    const cle = attente.get(m.id) || "";
    attente.delete(m.id);
    // Refus : la commande cliquée revient à l'état réel.
    if (E) dessiner();
    if (m.ok && cle.startsWith("a:ajouter_mot")) for (const f of document.querySelectorAll("[data-mot]")) f.value = "";
    if (m.texte) dire(m.texte, !m.ok);
  }
}

let effacer;
function dire(texte, erreur) {
  document.getElementById("annonce").textContent = texte;
  const e = document.getElementById("dit");
  if (!e) return;
  clearTimeout(effacer);
  e.replaceChildren(...(erreur ? [texte] : [icone("coche", true), texte]));
  e.className = erreur ? "saved on no" : "saved on";
  effacer = setTimeout(() => e.classList.remove("on"), erreur ? 8000 : 2600);
}

/* ---------- commandes ---------- */
const bouton = (texte, onclick, classe, attrs) => el("button", { type: "button", class: "btn " + (classe || ""), onclick, ...attrs }, texte);
const interrupteur = (cle, actif, o) => (nom) =>
  el("button", { type: "button", class: "sw", role: "switch", "aria-checked": String(!!actif), "aria-labelledby": nom, disabled: !!(o && o.off), onclick: () => regler(cle, !actif) });
const choix = (cle, valeur, options, o) => (nom) =>
  el("span", { class: "seg", role: "radiogroup", "aria-labelledby": nom },
    options.map(([v, l]) => el("label", {},
      el("input", { type: "radio", name: cle, value: String(v), checked: v === valeur, disabled: !!(o && o.off), onchange: () => regler(cle, v) }),
      el("span", {}, l))));
const liste = (cle, valeur, options, o) => (nom) =>
  el("select", { class: "f", "aria-labelledby": nom, disabled: !!(o && o.off), onchange: (e) => regler(cle, e.target.value) },
    options.map(([v, l]) => el("option", { value: v, selected: v === valeur }, l)));
const contenu = (...n) => () => n;

// Une ligne de réglage. o : aide, pourquoi (indisponible), mots (recherche), off.
function ligne(nom, commande, o = {}) {
  const i = id();
  return el("div", { class: o.off ? "row off" : "row", "data-nom": nom, "data-mots": [o.mots, o.aide].filter(Boolean).join(" ") },
    el("div", { class: "l" }, el("span", { id: i }, nom), o.aide && el("small", {}, o.aide), o.pourquoi && el("small", { class: "why" }, o.pourquoi)),
    el("div", { class: "c" }, commande ? commande(i) : null));
}
const carte = (...l) => el("div", { class: "card" }, l);
const titre = (t) => el("h2", { class: "sec" }, t);
const plie = (cle, nom, resume, ...c) =>
  el("details", { class: "fold", "data-pli": cle, open: plis.has(cle), ontoggle: (e) => (e.target.open ? plis.add(cle) : plis.delete(cle)) },
    el("summary", {}, icone("chevron", true), nom, el("span", {}, resume)), c);
const entete = (nom, phrase, commande) =>
  el("header", { class: "ph" }, el("div", {}, el("h1", { tabindex: "-1" }, nom), el("p", {}, phrase)),
    el("div", { class: "r" }, commande, el("div", { class: "saved", id: "dit" })));
const touche = (t) => el("span", { class: "key mono" }, t || "aucun");
const plis = new Set();
const pluriel = (n, un, des) => (n > 1 ? n + " " + des : n + " " + un);

/* ---------- lecture de l'état ---------- */
const enReunion = () => E.reunion.etat === "en_cours" || E.reunion.etat === "pause";
// Le processeur choisi exprès n'est pas une panne.
const secours = () => E.moteur.etat === "secours" && E.transcrire !== "cpu";
const sansMicro = () => !E.micro.liste.length;
const microAbsent = () => sansMicro() || E.micro.absent;
function nomMicro() {
  if (!E.micro.choisi) return "par défaut de Windows";
  const m = E.micro.liste.find((x) => x.id === E.micro.choisi);
  return m ? m.nom : "débranché";
}
// [point, libellé, titre, phrase, pastille]
function situation() {
  if (E.reunion.etat === "pause") return ["w", "Réunion en pause", "Réunion en pause", "La dictée est suspendue. Elle reprendra ensuite.", "o rec"];
  if (enReunion()) return ["d", "Réunion en cours", "Réunion en cours", "La dictée est suspendue. Elle reprendra ensuite.", "o rec"];
  if (E.moteur.etat === "panne") return ["d", "Transcription impossible", "Transcription impossible", "Réessayez. Si cela continue, redémarrez l'ordinateur.", "d"];
  if (E.moteur.etat === "demarrage" && !E.malgache_charge) return ["", "Démarrage…", "Sooavoice démarre", "Encore quelques secondes avant la première phrase.", "o"];
  if (sansMicro()) return ["d", "Aucun micro trouvé", "Aucun micro trouvé", "Branchez un micro pour dicter.", "d"];
  const lent = secours() ? " lent" : "";
  if (E.mode === "dictee") return [lent ? "w" : "ok", lent ? "Transcription ralentie" : E.malgache ? "Dictée active, malgache" : "Dictée active", "Dictée active", "Parlez : le texte s'écrit là où se trouve votre curseur.", "e" + lent];
  if (E.mode === "pilote") return ["p", "Mode pilote actif", "Mode pilote actif", E.pilote.mains_libres ? "Parlez : chaque phrase est un ordre." : "Maintenez " + E.raccourcis.touche + " et demandez ce que vous voulez.", "p" + lent];
  return [lent ? "w" : "", lent ? "Transcription ralentie" : "Micro coupé", "Micro coupé", "Choisissez Dictée pour commencer à parler.", "o" + lent];
}
const reessayer = () => agir("reessayer");
function bandeau() {
  const note = (genre, gras, texte, b) => el("div", { class: "note " + genre }, el("div", { class: "l" }, gras && el("b", {}, gras), texte), b);
  const n = [];
  if (E.moteur.etat === "panne") n.push(note("d", "", "Le moteur de Sooavoice n'a pas démarré. La dictée et les réunions sont arrêtées." + cause(), bouton("Réessayer", reessayer)));
  else if (secours()) n.push(note("w", "Transcription ralentie", "Sooavoice utilise le processeur." + cause(), bouton("Réessayer", reessayer)));
  if (!sansMicro() && E.micro.absent) n.push(note("d", "", "Le micro choisi n'est pas branché.", bouton("Choisir un autre micro", () => aller("dictee", "Micro"))));
  else if (E.erreur) n.push(note("d", "", E.erreur));
  return n;
}
const cause = () => (E.moteur.detail ? " Cause : " + E.moteur.detail + "." : "");

function boutonReunion(classe) {
  const r = E.reunion.etat;
  if (enReunion()) return bouton("Afficher la réunion", () => agir("afficher_reunion"), classe);
  if (r === "noms") return bouton("Nommer les intervenants", () => agir("afficher_reunion"), classe);
  if (r === "preparation") return bouton("Compte rendu en préparation", null, classe, { disabled: true });
  return bouton("Démarrer une réunion", () => agir("demarrer_reunion"), classe, { disabled: E.moteur.etat === "panne" });
}
const formulaireMot = (nom) =>
  el("form", { class: "addw", onsubmit: (e) => { e.preventDefault(); agir("ajouter_mot", e.target.elements[0].value); } },
    el("input", { class: "f", "data-mot": true, maxlength: "60", autocomplete: "off", spellcheck: "false", placeholder: "Nom, marque, lieu…", "aria-label": nom }),
    el("button", { class: "btn" }, "Ajouter"));
function dictees() {
  if (!E.historique_actif) return [el("p", { class: "empty" }, "L'historique est désactivé.")];
  if (!E.dictees.length) return [el("p", { class: "empty" }, "Vos prochaines dictées apparaîtront ici.")];
  return E.dictees.map((d) => el("div", { class: "line", "data-cle": d.cle },
    el("time", { class: "mono" }, d.heure), el("span", { class: "l" }, d.texte),
    bouton("Copier", () => agir("copier", d.cle), "li sm", { "aria-label": "Copier : " + d.texte })));
}

/* ---------- pages ---------- */
const PAGES = {
  accueil() {
    const [, , t, p, pastille] = situation();
    const modes = [["coupe", "Micro coupé", "N'écoute plus."], ["dictee", "Dictée", "Écrit ce que vous dites."], ["pilote", "Mode pilote", "Exécute ce que vous demandez."]];
    const c = id();
    return [
      el("header", { class: "hero" }, el("span", { class: "fl " + pastille, "aria-hidden": "true" }, logoS()),
        el("div", {}, el("h1", { tabindex: "-1" }, t), el("p", {}, p)), el("div", { class: "saved", id: "dit" })),
      ...bandeau(),
      el("div", { class: "modes", role: "radiogroup", "aria-label": "Que fait Sooavoice de votre voix ?" },
        modes.map(([v, l, d]) => el("label", {},
          el("input", { type: "radio", name: "mode", value: v, checked: E.mode === v, disabled: enReunion() || (v === "pilote" && !E.pilote.disponible), onchange: () => regler("mode", v) }),
          el("b", {}, l), el("small", {}, v === "pilote" && !E.pilote.disponible ? "Indisponible sur ce PC." : d)))),
      el("div", { class: "quick" },
        el("span", { class: "l" }, "Micro : " + nomMicro() + ". Langue : " + (E.malgache ? "malgache" : "français") + ". ", bouton("Changer", () => aller("dictee", "Micro"), "li sm")),
        el("span", { id: c }, "Correction automatique"), interrupteur("correction_auto", E.correction_auto)(c)),
      el("div", { class: "cols" },
        el("section", {}, titre("Dernières dictées"),
          carte(dictees(), E.historique_actif && el("div", { class: "line" }, bouton("Voir tout l'historique", () => aller("historique"), "li sm")))),
        el("section", {}, titre("Réunion"),
          el("div", { class: "card pad" },
            enReunion() && [el("b", { class: "deux", title: E.reunion.titre }, E.reunion.titre || "Réunion"), el("p", { class: "sp" }, E.reunion.etat === "pause" ? "En pause" : "Enregistrement en cours")],
            boutonReunion("full pr"),
            E.a_verifier.nombre > 0 && el("div", { class: "todo" }, el("b", {}, pluriel(E.a_verifier.nombre, "mot", "mots") + " à vérifier"),
              el("p", { class: "sp" }, (E.a_verifier.titre ? E.a_verifier.titre + ". " : "") + "Facultatif."),
              bouton("Vérifier", () => aller("vocabulaire", "Mots à vérifier"), "full"))),
          titre("Ajouter un mot"), formulaireMot("Mot à ajouter au vocabulaire"))),
    ];
  },

  dictee() {
    const micros = [["", "Par défaut de Windows"], ...E.micro.liste.map((m) => [m.id, m.nom])];
    if (E.micro.absent) micros.push([E.micro.choisi, "Micro choisi (débranché)"]);
    return [
      entete("Dictée", "Sooavoice écrit ce que vous dites, dans n'importe quelle application."),
      carte(
        ligne("Micro", liste("micro", E.micro.choisi, micros), { aide: microAbsent() ? "" : "Le micro par défaut suit le choix fait dans Windows.", pourquoi: sansMicro() ? "Aucun micro trouvé." : E.micro.absent ? "Le micro choisi n'est pas branché." : "", mots: "casque son audio entrée" }),
        ligne("Langue de la dictée", choix("langue", E.malgache ? "mg" : "fr", [["fr", "Français"], ["mg", "Malgache"]], { off: enReunion() || E.malgache_charge }), {
          aide: E.malgache_charge ? "Chargement du malgache… Vous pouvez continuer en français." : "Le malgache prend environ 1 Go de mémoire au premier chargement.",
          pourquoi: enReunion() ? "Impossible à changer pendant une réunion." : "", mots: "malagasy francais" })),
      titre("Correction automatique"),
      carte(ligne("Corriger tout seul après une pause", interrupteur("correction_auto", E.correction_auto), { aide: "Fautes et accords. Une bulle permet d'annuler.", mots: "orthographe fautes amboary" })),
      titre("Commandes vocales"),
      carte(ligne("Apprendre les commandes avec ma voix", contenu(bouton("Commencer…", ouvrir("commandes"))), { aide: "Cinq essais par mot. Sooavoice se ferme, puis redémarre seul.", mots: "entrainement voix apetaho fafao alefa amboary" })),
      ailleurs("La frappe en direct, le délai de correction et le choix des commandes vocales"),
    ];
  },

  reunions() {
    return [
      entete("Réunions", "Les comptes rendus restent sur cet ordinateur.", boutonReunion("pr")),
      carte(
        ligne("Dossier des réunions", contenu(bouton("Ouvrir", ouvrir("dossier_reunions"))), { aide: "Un dossier par réunion, avec son compte rendu.", mots: "compte rendu transcription" }),
        ligne("Voix mémorisées", contenu(bouton("Afficher…", ouvrir("voix"))), { aide: "Les personnes reconnues d'une réunion à l'autre.", mots: "empreintes vocales personnes" })),
    ];
  },

  vocabulaire() {
    const n = E.a_verifier.nombre;
    return [
      entete("Vocabulaire", "Les noms et mots que Sooavoice doit bien écrire."),
      formulaireMot("Mot à ajouter"),
      titre("Vos listes"),
      carte(
        ligne("Mots", contenu(bouton("Afficher…", ouvrir("mots"))), { aide: pluriel(E.mots, "mot ajouté", "mots ajoutés") + ". Les plus récents sont les mieux reconnus.", mots: "vocabulaire ajouter nom propre" }),
        ligne("Remplacements", contenu(bouton("Afficher…", ouvrir("remplacements"))), { aide: pluriel(E.remplacements, "remplacement", "remplacements") + ". Ils se font en dictée comme en réunion.", mots: "remplacer mal transcrit" }),
        ligne("Mots à vérifier", contenu(el("span", { class: "tag" }, n ? pluriel(n, "mot", "mots") : "Rien à vérifier")), { aide: n ? E.a_verifier.titre : "Les noms dont Sooavoice n'est pas sûr après une réunion.", mots: "corriger noms propres réunion apprendre" })),
    ];
  },

  historique() {
    return [
      entete("Historique", "Vos dernières dictées, gardées seulement sur cet ordinateur.", E.historique_actif && bouton("Tout afficher…", ouvrir("historique"))),
      el("div", { class: "card", "data-nom": "Dernières dictées", "data-mots": "historique copier" }, dictees()),
    ];
  },

  pilote() {
    const actif = E.mode === "pilote";
    return [
      entete("Mode pilote", "Demandez à voix haute, votre ordinateur le fait."),
      carte(
        ligne("Activer le mode pilote", (n) => el("button", { type: "button", class: "sw", role: "switch", "aria-checked": String(actif), "aria-labelledby": n, disabled: enReunion() || !E.pilote.disponible, onclick: () => regler("mode", actif ? "coupe" : "pilote") }), {
          aide: "La dictée s'arrête pendant ce temps.", pourquoi: !E.pilote.disponible ? "Indisponible sur ce PC." : enReunion() ? "Indisponible pendant une réunion." : "" }),
        ligne("Quand écouter", contenu(el("span", { class: "tag" }, E.pilote.mains_libres ? "Tout le temps" : "Touche maintenue")), {
          aide: E.pilote.mains_libres ? "Tout ce que vous dites en mode pilote." : "Seulement ce que vous dites touche enfoncée, même en dictée ou micro coupé.", mots: "mains libres ctrl" }),
        ligne("Touche à maintenir", contenu(touche(E.raccourcis.touche)), { mots: "clavier" })),
      titre("Trois mots à retenir"),
      carte([["Ajanony", "Arrête tout de suite."], ["Eny", "Oui, d'accord."], ["Tsia", "Non."]].map(([m, s]) => ligne(m, null, { aide: s }))),
      ailleurs("L'écoute et la voix du mode pilote"),
    ];
  },

  reglages() {
    const m = E.moteur;
    const parProcesseur = E.transcrire === "cpu";
    const tag = (c, t) => contenu(el("span", { class: "tag " + c }, t));
    const essai = contenu(bouton("Réessayer", reessayer));
    const [vitesse, commande] = {
      demarrage: ["Chargement en cours.", tag("", "Démarrage…")],
      gpu: ["Sur la carte graphique. Tout va bien.", tag("ok", "Rapide")],
      distant: ["Par un autre ordinateur : " + m.detail + ".", tag("a", "À distance")],
      secours: parProcesseur ? ["Sur le processeur, à votre demande.", tag("", "Plus lente")] : ["Le processeur remplace la carte graphique." + cause(), essai],
      panne: ["Le moteur n'a pas démarré." + cause(), essai],
    }[m.etat];
    const aideMoteur = { auto: "Passe au processeur si la carte graphique manque ou ralentit trop.", gpu: "Garde la qualité, même si la carte graphique ralentit.", cpu: "Plus lent. Utile si un autre logiciel a besoin de la carte graphique." }[E.transcrire];
    const tailles = [[40, "Petit"], [48, "Moyen"], [64, "Grand"]];
    const taillePerso = !tailles.some(([v]) => v === E.bouton_taille);
    const k = E.raccourcis;
    const modifier = (nom) => bouton("Modifier…", ouvrir("raccourcis"), "sm", { "aria-label": "Modifier le raccourci : " + nom });
    const raccourci = (nom, t, modifiable) => ligne(nom, contenu(touche(t), modifiable && modifier(nom)), { mots: "clavier touche raccourci" });
    return [
      entete("Réglages", "Apparence, démarrage et fonctionnement de Sooavoice."),
      titre("Apparence"),
      carte(
        ligne("Thème", choix("apparence", E.apparence, [["clair", "Clair"], ["sombre", "Sombre"], ["windows", "Comme Windows"]]), { aide: "Pour toutes les fenêtres de Sooavoice.", mots: "couleurs nuit" }),
        ligne("Bouton flottant", interrupteur("bouton_visible", E.bouton_visible), { aide: "Un clic active ou coupe la dictée." }),
        ligne("Taille du bouton flottant", choix("bouton_taille", E.bouton_taille, tailles, { off: !E.bouton_visible }), {
          off: !E.bouton_visible, aide: taillePerso ? "Taille personnelle : " + E.bouton_taille + " pixels." : "", pourquoi: E.bouton_visible ? "" : "Le bouton flottant est masqué." })),
      titre("Démarrage"),
      carte(ligne("Démarrer avec Windows", interrupteur("demarrage", E.demarrage), { aide: "Sooavoice attend près de l'horloge, micro coupé.", mots: "lancement session" })),
      titre("Fonctionnement"),
      carte(ligne("Vitesse de transcription", commande, { aide: vitesse, mots: "gpu moteur cpu carte graphique processeur" })),
      plie("raccourcis", "Raccourcis clavier", "ils marchent dans toutes les applications",
        carte(
          raccourci("Activer ou couper la dictée", k.dictee, true),
          raccourci("Ajouter le texte sélectionné au vocabulaire", k.ajout, true),
          raccourci("Démarrer ou arrêter une réunion", k.reunion),
          raccourci("Mettre la réunion en pause", k.pause),
          raccourci("Activer le mode pilote", k.pilote),
          raccourci("Parler au mode pilote, touche maintenue", k.touche)),
        el("p", { class: "sp apres" }, "Les raccourcis de réunion et du mode pilote se changent pour l'instant dans config.toml, Sooavoice fermé.")),
      plie("rares", "Réglages rares", "processeur, autres ordinateurs, dossier des données",
        carte(
          ligne("Transcrire avec", liste("transcrire", E.transcrire, [["auto", "Le meilleur choix (conseillé)"], ["gpu", "La carte graphique, même lente"], ["cpu", "Le processeur"]]), { aide: aideMoteur, mots: "processeur cpu gpu carte graphique priorité qualité vitesse" }),
          ligne("Écrire sur un ordinateur Linux", contenu(bouton(E.linux.length ? "Associer un autre…" : "Associer…", ouvrir("linux"))), { aide: "Sur le même réseau." + (E.linux.length ? " Associé : " + E.linux.join(", ") + "." : ""), mots: "relais appairer machine" }),
          ligne("Transcription par un autre ordinateur", tag("", E.distant || "Non utilisée"), { aide: "Se règle à l'installation, pas ici.", mots: "distant serveur" }),
          ligne("Dossier des données", contenu(bouton("Ouvrir", ouvrir("dossier_donnees"))), { aide: "Fermez Sooavoice avant de modifier un fichier de ce dossier.", mots: "config toml journal" }))),
    ];
  },
};
const ailleurs = (quoi) => el("p", { class: "sp apres" }, quoi + " se règlent pour l'instant dans le menu de l'icône (clic droit).");

const RUBRIQUES = [["accueil", "Accueil"], ["dictee", "Dictée"], ["reunions", "Réunions"], ["vocabulaire", "Vocabulaire"], ["historique", "Historique"], ["pilote", "Mode pilote"], ["reglages", "Réglages"]];

/* ---------- recherche ---------- */
const simple = (s) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
function resultats(q) {
  const mots = simple(q).split(/\s+/).filter(Boolean);
  const trouves = [];
  for (const [cle, nom] of RUBRIQUES) {
    if (cle === "accueil") continue;
    for (const l of el("div", {}, PAGES[cle]()).querySelectorAll("[data-nom]")) {
      const texte = simple([l.dataset.nom, l.dataset.mots, nom].join(" "));
      if (mots.every((m) => texte.includes(m))) trouves.push([cle, nom, l.dataset.nom]);
    }
  }
  const n = trouves.length;
  return [
    el("header", { class: "ph" }, el("div", {}, el("h1", {}, "Recherche"),
      el("p", {}, n ? pluriel(n, "résultat", "résultats") + " pour « " + q + " »" : "Aucun réglage pour « " + q + " ». Essayez un mot plus simple, comme « micro » ou « voix »."))),
    n > 0 && carte(trouves.map(([cle, nom, l]) => el("button", { type: "button", class: "res", onclick: () => aller(cle, l) }, l, el("small", {}, nom)))),
  ].filter(Boolean);
}

/* ---------- dessin ---------- */
// Met `a` à l'image de `b` sans recréer ce qui n'a pas changé : le curseur, le texte en cours de
// saisie (ou de dictée), les listes ouvertes et le défilement restent en place.
const GESTES = ["onclick", "onchange", "onsubmit", "ontoggle"];
function fondre(a, b) {
  if (a.nodeName !== b.nodeName || (a.dataset && a.dataset.cle) !== (b.dataset && b.dataset.cle)) return a.replaceWith(b);
  if (a.nodeType === Node.TEXT_NODE) {
    if (a.data !== b.data) a.data = b.data;
    return;
  }
  // `dit` : message en cours, `open` : pli ouvert par l'utilisateur.
  if (a.id === "dit") return;
  for (const { name } of [...a.attributes]) if (name !== "open" && !b.hasAttribute(name)) a.removeAttribute(name);
  for (const { name, value } of b.attributes) if (name !== "open" && a.getAttribute(name) !== value) a.setAttribute(name, value);
  for (const g of GESTES) a[g] = b[g];
  const [va, vb] = [[...a.childNodes], [...b.childNodes]];
  vb.forEach((n, i) => (va[i] ? fondre(va[i], n) : a.append(n)));
  va.slice(vb.length).forEach((n) => n.remove());
  if (a.nodeName === "INPUT" && a.type === "radio") a.checked = b.checked;
  if (a.nodeName === "SELECT") a.value = b.value;
}

let page = "accueil";
let montree = "";
const champQ = document.getElementById("q");
function dessiner() {
  if (!E) return;
  numero = 0;
  document.documentElement.dataset.theme = E.sombre ? "sombre" : "clair";
  const q = champQ.value.trim();
  const corps = document.getElementById("page");
  const neuf = el("div", { class: "in", "data-cle": q ? "recherche" : page }, q ? resultats(q) : PAGES[page]());
  if (corps.firstChild) fondre(corps.firstChild, neuf);
  else corps.append(neuf);
  if (montree !== neuf.dataset.cle) corps.scrollTop = 0;
  montree = neuf.dataset.cle;

  const n = E.a_verifier.nombre;
  const nav = document.getElementById("rubriques");
  const neuve = el("div", {}, RUBRIQUES.map(([cle, nom]) =>
    el("button", { type: "button", class: "it", "aria-current": page === cle && !q ? "page" : null, onclick: () => aller(cle) },
      icone(cle), el("span", {}, nom), cle === "vocabulaire" && n > 0 && el("span", { class: "n", "aria-label": pluriel(n, "mot", "mots") + " à vérifier" }, String(n)))));
  [...neuve.childNodes].forEach((b, i) => (nav.childNodes[i] ? fondre(nav.childNodes[i], b) : nav.append(b)));

  const [point, texte] = situation();
  document.getElementById("pied").replaceChildren(el("i", { class: "dot " + point }), el("span", {}, texte));
  signalerChamp();
}

// Ouvre une page et, si demandé, montre une de ses lignes.
function aller(cle, nom) {
  if (!PAGES[cle]) return;
  page = cle;
  champQ.value = "";
  dessiner();
  const l = nom && [...document.querySelectorAll("#page [data-nom]")].find((x) => x.dataset.nom === nom);
  if (l) {
    const pli = l.closest("details");
    if (pli) pli.open = true;
    l.classList.add("vu");
    l.scrollIntoView({ block: "center" });
    const c = l.querySelector("button, select, input");
    if (c) c.focus({ preventScroll: true });
  } else if (nom) {
    document.getElementById("page").focus({ preventScroll: true });
  }
}

/* ---------- clavier et dictée ---------- */
// L'application n'accepte de dicter dans cette fenêtre que si un champ de texte a le curseur.
let champActif = false;
function signalerChamp() {
  const a = document.activeElement;
  const actif = !!a && a.nodeName === "INPUT" && (a.type === "text" || a.type === "search") && !a.disabled;
  if (actif !== champActif) {
    champActif = actif;
    window.chrome.webview.postMessage({ type: "champ", actif });
  }
}
document.addEventListener("focusin", signalerChamp);
document.addEventListener("focusout", () => setTimeout(signalerChamp, 0));
champQ.addEventListener("input", dessiner);
document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && !e.altKey && e.key.toLowerCase() === "f") {
    e.preventDefault();
    champQ.focus();
    champQ.select();
  } else if (e.key === "Escape" && champQ.value) {
    champQ.value = "";
    dessiner();
  } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && e.target.closest(".it")) {
    e.preventDefault();
    const b = e.key === "ArrowDown" ? e.target.closest(".it").nextElementSibling : e.target.closest(".it").previousElementSibling;
    if (b) b.focus();
  }
});
// Rien ne se dépose dans la page (un fichier glissé la remplacerait).
for (const g of ["dragover", "drop"]) document.addEventListener(g, (e) => e.preventDefault());

document.getElementById("recherche").prepend(icone("loupe", true));
window.chrome.webview.addEventListener("message", (e) => recevoir(e.data));
window.chrome.webview.postMessage({ type: "pret" });
