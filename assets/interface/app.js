"use strict";
// Page de la grande fenêtre, et de la petite fenêtre de fin de réunion (`FIN`). Elle ne garde aucun réglage : elle dessine l'état et les listes reçus de
// l'application, et envoie des valeurs voulues. Tout texte passe par `textContent` : jamais de HTML construit.

const FIN = document.documentElement.dataset.vue !== "principale";
// Pages de Linux et de macOS qui remplacent des fenêtres de Windows (autres.js), chargées avant celle-ci.
const AUTRE = window.autreVue;
// Vrai hors de Windows, où manquent le mode pilote, la voix, le relais et l'exercice des commandes.
const ailleurs = () => E.systeme !== "windows";
// Session Wayland : ni raccourcis à nous, ni fenêtre connue, donc rien qui efface ou réécrit.
const wayland = () => E.systeme === "linux" && !E.capacites.raccourcis_globaux;
const SANS_WAYLAND = "Impossible sous Wayland : Sooavoice ne voit pas où est le curseur.";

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
  retour: ["M15 5l-7 7 7 7"],
  croix: ["M6 6l12 12M18 6L6 18"],
  lecture: ["M8 5l11 7-11 7z"],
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
// Listes reçues à part ; null : pas encore reçue.
const L = { vocabulaire: null, historique: null, reunions: null, voix: null, rapport: null, rapport_fichier: null };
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
const agir = (nom, arg) => envoyer("a:" + nom + ":" + (arg == null ? "" : JSON.stringify(arg)), arg == null ? { type: "action", nom } : { type: "action", nom, arg });
const ouvrir = (cible) => () => agir("ouvrir", cible);

function recevoir(m) {
  if (AUTRE && AUTRE.recevoir(m)) return;
  if (m.type === "etat") {
    E = m.etat;
    dessiner();
  } else if (m.type === "donnees") {
    if (m.nom === "aller") return aller(m.valeur.page, m.valeur.nom, m.valeur.mot);
    if (m.nom === "compte_rendu") {
      if (page !== "reunions") return;
      lecture = m.valeur;
    } else if (m.nom === "recherche_reunions") {
      if (!recevoirTrouve(m.valeur)) return;
    } else if (m.nom === "resume") {
      if (lecture && lecture.dossier === m.valeur.dossier) lecture.resume = m.valeur;
    } else L[m.nom] = m.valeur;
    dessiner();
    if (m.nom === "compte_rendu" && !montrerVise()) document.querySelector("#page h1").focus({ preventScroll: true });
  } else if (m.type === "reponse") {
    const cle = attente.get(m.id) || "";
    attente.delete(m.id);
    if (cle === "a:rapport_preparer:" && !m.ok) L.rapport = false;
    const saisie = ["ajouter_mot", "remplacer"].find((n) => cle.startsWith("a:" + n + ":"));
    if (saisie && m.ok) {
      avis = "";
      const champs = [...document.querySelectorAll(saisie === "remplacer" ? "[data-regle]" : "[data-mot]")];
      const actif = champs.includes(document.activeElement) || champs.some((c) => c.form.contains(document.activeElement));
      for (const c of champs) c.value = "";
      if (actif && champs[0]) champs[0].focus();
    }
    // Sous le formulaire : l'avertissement demande une seconde validation.
    if (saisie && !m.ok && page === "vocabulaire") avis = m.texte;
    // Sous le mot, de même.
    const corrige = cle.startsWith("a:mot_corriger:");
    if (cle.startsWith("a:mot_")) avisMot = corrige && !m.ok ? m.texte : "";
    if (cle.startsWith("a:mots_ajouter:") && m.ok) for (const c of document.querySelectorAll("[data-ajout]")) c.value = "";
    // Refus : la commande cliquée revient à l'état réel.
    if (E) dessiner();
    if (m.texte && !(avis && avis === m.texte) && !(corrige && !m.ok)) dire(m.texte, !m.ok);
  }
}

let effacer;
function dire(texte, erreur) {
  document.getElementById("annonce").textContent = texte;
  const e = document.getElementById("dit");
  clearTimeout(effacer);
  e.replaceChildren(...(erreur ? [texte] : [icone("coche", true), texte]));
  e.className = erreur ? "saved on no" : "saved on";
  effacer = setTimeout(() => e.classList.remove("on"), erreur ? 8000 : Math.max(2600, texte.length * 70));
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
// Une valeur de config.toml hors des choix est ajoutée telle quelle, jamais remplacée en silence.
const avec = (options, valeur, libelle) => (options.some(([v]) => v === valeur) ? options : [...options, [valeur, libelle]]);
const liste = (cle, valeur, options, o = {}) => (nom) =>
  el("select", { class: "f", "aria-labelledby": nom, disabled: !!o.off, onchange: (e) => (o.change || ((v) => regler(cle, v)))(options.find(([v]) => String(v) === e.target.value)[0]) },
    options.map(([v, l]) => el("option", { value: String(v), selected: v === valeur }, l)));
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
  el("details", { class: "fold", "data-pli": cle, "data-nom-pli": nom, open: plis.has(cle), ontoggle: (e) => (e.target.open ? plis.add(cle) : plis.delete(cle)) },
    el("summary", {}, icone("chevron", true), nom, el("span", {}, resume)), c);
const entete = (nom, phrase, commande) =>
  el("header", { class: "ph" }, el("div", {}, el("h1", { tabindex: "-1" }, nom), el("p", {}, phrase)), el("div", { class: "r" }, commande));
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
  if (!E.micro.choisi) return E.textes.micro_defaut;
  const m = E.micro.liste.find((x) => x.id === E.micro.choisi);
  return m ? m.nom : "débranché";
}
// [point, libellé, titre, phrase, pastille]
function situation() {
  if (E.reunion.etat === "pause") return ["w", "Réunion en pause", "Réunion en pause", "La dictée est suspendue. Elle reprendra ensuite.", "o rec"];
  if (enReunion()) return ["d", "Réunion en cours", "Réunion en cours", "La dictée est suspendue. Elle reprendra ensuite.", "o rec"];
  if (E.moteur.etat === "panne") return ["d", "Transcription impossible", "Transcription impossible", ailleurs() ? "Si les modèles manquent, téléchargez-les, puis réessayez." : "Réessayez. Si cela continue, redémarrez l'ordinateur.", "d"];
  if (E.moteur.etat === "demarrage" && !E.malgache_charge) return ["", "Démarrage…", "Sooavoice démarre", "Encore quelques secondes avant la première phrase.", "o"];
  if (sansMicro()) return ["d", "Aucun micro trouvé", "Aucun micro trouvé", "Branchez un micro pour dicter.", "d"];
  const lent = secours() ? " lent" : "";
  if (E.mode === "dictee") return [lent ? "w" : "ok", lent ? "Transcription ralentie" : E.malgache ? "Dictée active, malgache" : "Dictée active", "Dictée active", "Parlez : le texte s'écrit là où se trouve votre curseur.", "e" + lent];
  if (E.mode === "pilote") return ["p", "Mode pilote actif", "Mode pilote actif", E.pilote.mains_libres ? "Parlez : chaque phrase est un ordre." : "Maintenez " + E.raccourcis.touche + " et demandez ce que vous voulez.", "p" + lent];
  return [lent ? "w" : "", lent ? "Transcription ralentie" : "Micro coupé", "Micro coupé", "Choisissez Dictée pour commencer à parler.", "o" + lent];
}
// Pas pendant une réunion : le moteur n'est jamais rechargé pendant qu'elle s'enregistre.
const boutonReessayer = () => !enReunion() && bouton("Réessayer", () => agir("reessayer"));
function bandeau() {
  const note = (genre, gras, texte, b) => el("div", { class: "note " + genre }, el("div", { class: "l" }, gras && el("b", {}, gras), texte), b);
  const n = [];
  if (E.moteur.etat === "panne") n.push(note("d", "", "Le moteur de Sooavoice n'a pas démarré. La dictée et les réunions sont arrêtées." + cause(), boutonReessayer()));
  else if (secours()) n.push(note("w", "Transcription ralentie", "Sooavoice utilise le processeur." + cause(), boutonReessayer()));
  if (!sansMicro() && E.micro.absent) n.push(note("d", "", "Le micro choisi n'est pas branché.", bouton("Choisir un autre micro", () => aller("dictee", "Micro"))));
  else if (E.erreur) n.push(note("d", "", E.erreur));
  return n;
}
const cause = () => (E.moteur.detail ? " Cause : " + E.moteur.detail + "." : "");

// Réunion coupée par un plantage ou un arrêt du PC : son enregistrement attend.
function interrompue() {
  const r = E.interrompue;
  if (!r) return null;
  const occupe = E.reunion.etat !== "aucune" || E.moteur.etat === "panne" || E.moteur.etat === "demarrage";
  return el("div", { class: "note w" },
    el("div", { class: "l" }, el("b", {}, "Réunion interrompue"), (r.titre || "Réunion") + ", " + r.detail + ". L'enregistrement est gardé 7 jours."),
    bouton("Supprimer", () => demander({ titre: "Supprimer l'enregistrement", texte: "Aucun compte rendu ne pourra plus être fait de cette réunion.", oui: "Supprimer", faire: () => agir("oublier_interrompue", r.id) }), "li"),
    bouton("Faire le compte rendu", () => agir("reprendre_interrompue", r.id), "pr", { disabled: occupe }));
}
// Nouvelle version de Sooavoice. Ses nouveautés viennent du réseau : du texte, comme partout ici.
function miseAJour() {
  const m = E.maj;
  const nom = "Sooavoice " + m.version;
  const annuler = () => bouton("Annuler", () => agir("maj_annuler"));
  const maj = (texte) => bouton(texte, () => agir("maj_installer"), "pr", { disabled: !!m.empeche });
  const note = (genre, gras, corps, ...b) => el("div", { class: "note maj " + genre, "data-cle": "maj" }, el("div", { class: "l" }, el("b", {}, gras), corps), b);
  const pourquoi = m.empeche && el("small", { class: "why" }, m.empeche);
  if (m.etape === "telechargement")
    return note("", m.pourcent < 100 ? "Téléchargement de " + nom + " : " + m.pourcent + " %" : "Vérification de " + nom + "…",
      [el("progress", { max: "100", value: String(m.pourcent), "aria-label": "Téléchargement" }), "Sooavoice s'installera puis redémarrera seul. Vous pouvez continuer à dicter."], annuler());
  if (m.etape === "prete") return note("", nom + " est prêt à être installé", [m.empeche ? "" : "Sooavoice va redémarrer.", pourquoi], annuler(), maj("Installer"));
  if (m.etape === "installation") return note("", "Installation de " + nom + "…", "Sooavoice va se fermer, puis redémarrer seul. Cela prend une minute ou deux.");
  if (m.plus_tard || (!m.version && !m.erreur)) return null;
  const plusTard = bouton("Plus tard", () => agir("maj_plus_tard"), "li");
  if (m.erreur) return note("d", "La mise à jour n'a pas abouti", [m.erreur, pourquoi], plusTard, m.installable && maj("Réessayer"));
  return note("", nom + " est disponible",
    [m.nouveautes.length > 0 && el("ul", {}, m.nouveautes.map((n) => el("li", {}, n))),
      m.installable ? el("small", {}, "Téléchargement de " + m.taille + " Mo, puis Sooavoice redémarre seul.") : el("small", {}, "Cette version s'installe depuis sa page."), pourquoi],
    plusTard, m.installable ? maj("Mettre à jour") : bouton("Voir la page", () => agir("maj_page"), "pr"));
}
function boutonReunion(classe) {
  const r = E.reunion.etat;
  if (enReunion()) return bouton("Afficher la réunion", () => agir("afficher_reunion"), classe);
  if (r === "noms") return bouton("Nommer les intervenants", () => agir("afficher_reunion"), classe);
  if (r === "preparation") return bouton("Compte rendu en préparation", null, classe, { disabled: true });
  return bouton("Démarrer une réunion", () => agir("demarrer_reunion"), classe, { disabled: E.moteur.etat === "panne" });
}
const champ = (nom, indice, max, attrs) =>
  el("input", { class: "f", type: "text", maxlength: String(max), autocomplete: "off", spellcheck: "false", placeholder: indice, "aria-label": nom, ...attrs });
const formulaireMot = () =>
  el("form", { class: "addw", onsubmit: (e) => { e.preventDefault(); agir("ajouter_mot", { mot: e.target.elements[0].value }); } },
    champ("Mot à ajouter au vocabulaire", "Nom, marque, lieu…", 60, { "data-mot": true }), el("button", { class: "btn" }, "Ajouter"));
const vide = (texte) => el("p", { class: "empty" }, texte);
function dictees() {
  if (!E.historique_actif) return [vide("L'historique est désactivé.")];
  if (!E.dictees.length) return [vide("Vos prochaines dictées apparaîtront ici.")];
  return E.dictees.map((d) => el("div", { class: "line", "data-cle": d.cle },
    el("time", { class: "mono" }, d.heure), el("span", { class: "l" }, d.texte),
    bouton("Copier", () => agir("copier", d.cle), "li sm", { "aria-label": "Copier : " + d.texte })));
}

/* ---------- ce que la page retient (jamais un réglage) ---------- */
let onglet = "mots"; // de la page Vocabulaire
let avis = ""; // sous le formulaire du vocabulaire
let filtre = ""; // recherche dans l'historique
let lecture = null; // compte rendu ouvert
let question = null; // confirmation demandée : { titre, texte, oui, faire }
let enRecherche = false; // les pages sont lues par la recherche : sans leurs listes

const COMMANDES = [
  ["colle", "Apetaho", "Colle", "colle le texte copié"],
  ["efface", "Fafao", "Efface", "efface les derniers mots"],
  ["efface_tout", "Fafao daholo", "Efface tout", "efface tout le texte"],
  ["entree", "Alefa", "Envoie", "appuie sur Entrée, après une pause"],
  ["corrige", "Amboary", "", "corrige le dernier texte"],
];
function commandes() {
  const mg = E.malgache;
  return el("div", { class: "card", "data-nom": "Commandes vocales", "data-mots": "voix apetaho fafao daholo alefa amboary coller effacer envoyer entrée corriger mots clés" },
    el("table", {}, el("thead", {}, el("tr", {}, ["Dites", "Sooavoice", "Actif"].map((t) => el("th", { scope: "col" }, t)))),
      el("tbody", {}, COMMANDES.map(([cle, fr, enMg, effet]) => {
        const i = id();
        const efface = wayland() && ["efface", "efface_tout", "corrige"].includes(cle);
        const bloque = wayland() && cle === "entree" && !E.terminaux;
        const absent = mg && !enMg;
        return el("tr", {}, el("td", { id: i }, el("b", {}, (mg && enMg) || fr)),
          el("td", {}, effet, absent && el("span", { class: "sp" }, " (français seulement)"), efface && el("span", { class: "sp" }, " (impossible sous Wayland)"),
            bloque && el("span", { class: "sp" }, " (à permettre dans Réglages rares)")),
          el("td", {}, interrupteur("commande_" + cle, E.commandes[cle], { off: absent || efface })(i)));
      }))),
    ligne("Nombre de mots effacés à chaque fois", liste("mots_effaces", E.commandes.mots, avec([3, 4, 5, 6].map((n) => [n, n + " mots"]), E.commandes.mots, pluriel(E.commandes.mots, "mot", "mots")), { off: !E.commandes.efface || wayland() }),
      { off: !E.commandes.efface || wayland(), pourquoi: wayland() ? "Rien n'est effacé sous Wayland." : E.commandes.efface ? "" : "La commande qui efface est coupée.", mots: "fafao efface" }));
}

/* Vocabulaire */
const ONGLETS = [["mots", "Mots"], ["remplacements", "Remplacements"], ["verifier", "Mots à vérifier"]];
function choisirOnglet(cle) {
  onglet = cle;
  avis = "";
  annoncerPage();
  dessiner();
}
const messageAvis = () => el("p", { class: "err", role: "alert" }, avis);
const oublierAvis = () => { if (avis) { avis = ""; dessiner(); } };
const VOCABULAIRE = {
  mots() {
    const v = L.vocabulaire;
    return [
      el("form", { class: "tools", oninput: oublierAvis, onsubmit: (e) => { e.preventDefault(); const [m, r] = e.target.elements; agir("ajouter_mot", { mot: m.value, remplace: r.value }); } },
        champ("Mot à ajouter", "Un nom, une marque, un lieu…", 60, { "data-mot": true }),
        champ("Ce que Sooavoice écrit à la place, facultatif", "Mal écrit (facultatif)", 100, { "data-mot": true }),
        el("button", { class: "btn pr" }, "Ajouter")),
      messageAvis(),
      !v ? carte(vide("Chargement…")) : v.mots.length
        ? el("ul", { class: "chips" }, v.mots.map((m) => el("li", {}, el("span", {}, m),
            el("button", { type: "button", "aria-label": "Retirer " + m, title: "Retirer", onclick: () => agir("retirer_mot", m) }, icone("croix", true)))))
        : carte(vide("Aucun mot pour le moment. Ajoutez un nom que Sooavoice écrit mal.")),
      el("p", { class: "sp apres" }, "Les plus récents sont en premier : ce sont les mieux reconnus.",
        E.raccourcis.ajout && !wayland() && [" Ailleurs, sélectionnez un mot et faites ", touche(E.raccourcis.ajout), " pour l'ajouter."]),
    ];
  },
  remplacements() {
    const v = L.vocabulaire;
    return [
      el("form", { class: "tools", oninput: oublierAvis, onsubmit: (e) => { e.preventDefault(); const [de, vers] = e.target.elements; agir("remplacer", { de: de.value, vers: vers.value }); } },
        champ("Forme mal écrite", "Mal écrit", 100, { "data-regle": true }), champ("Bonne écriture", "Bonne écriture", 100, { "data-regle": true }),
        el("button", { class: "btn pr" }, "Ajouter")),
      messageAvis(),
      carte(!v ? vide("Chargement…") : v.remplacements.length
        ? v.remplacements.map(([de, vers]) => el("div", { class: "line" }, el("span", { class: "l tout" }, el("span", { class: "sp" }, de), " devient ", el("b", {}, vers)),
            bouton("Retirer", () => agir("retirer_remplacement", de), "li sm", { "aria-label": "Retirer " + de })))
        : vide("Aucun remplacement.")),
      el("p", { class: "sp apres" }, "Ces remplacements se font partout, en dictée comme en réunion. Évitez les mots courants."),
    ];
  },
  verifier() {
    const m = E.mots;
    const autres = E.a_verifier.restes.filter((r) => !m || r.dossier !== m.dossier);
    if (!m && !autres.length) return [carte(vide("Rien à vérifier."))];
    return [
      m && el("div", { class: "vtop" },
        el("p", {}, aVerifier().length
          ? m.titre + (m.quand ? ", " + m.quand : "") + ". C'est facultatif." + (m.ecoute ? "" : " Le son de la réunion est effacé, l'écoute n'est plus possible.")
          : m.titre + " : tout est vérifié."),
        aVerifier().length > 0 && bouton("Tout ignorer", () => agir("mots_tout_ignorer"), "li")),
      m && motsAVerifier(),
      autres.length > 0 && [m && titre("Autres réunions"),
        carte(autres.map((r) => el("div", { class: "line b" },
          el("div", { class: "l tout" }, el("b", {}, r.titre), el("div", { class: "sp" }, pluriel(r.nombre, "mot", "mots") + " à vérifier" + (r.quand ? ", " + r.quand : ""))),
          bouton("Vérifier", () => agir("mots_reprendre", r.dossier), "sm", { "aria-label": "Vérifier les mots de " + r.titre }))))],
    ];
  },
};

/* Mots à vérifier */
let motOuvert = null; // numéro du mot déplié
let listeMontree = ""; // dossier de la liste dont `motOuvert` fait partie
let motVoulu = null; // cliqué dans un compte rendu : { dossier, id }, en attendant sa liste
let avisMot = ""; // sous le mot déplié
const aVerifier = () => (E.mots ? E.mots.lignes.filter((l) => !l.sort) : []);
const resteDe = (dossier) => (E.a_verifier.restes.find((r) => r.dossier === dossier) || { nombre: 0 }).nombre;
// Déplie le mot suivant quand le mot déplié vient d'être traité ; vrai si le mot déplié a changé.
function suivreLeMot() {
  const m = E.mots;
  if (!m) return false;
  const avant = motOuvert;
  if (motVoulu && motVoulu.dossier === m.dossier) {
    motOuvert = motVoulu.id;
    motVoulu = null;
    listeMontree = m.dossier;
    avisMot = "";
    return true;
  }
  const i = m.lignes.findIndex((l) => l.id === motOuvert);
  if (listeMontree !== m.dossier || (i >= 0 && m.lignes[i].sort)) {
    const reste = aVerifier();
    const suivant = (listeMontree === m.dossier && m.lignes.slice(i + 1).find((l) => !l.sort)) || reste[0];
    motOuvert = suivant ? suivant.id : null;
    listeMontree = m.dossier;
    avisMot = "";
  }
  return motOuvert !== avant;
}
const SORTS = { corrige: ["ok", "Corrigé"], juste: ["ok", "Correct"], ignore: ["", "Ignoré"] };
function mot(l) {
  const ouvert = motOuvert === l.id && !l.sort;
  const [classe, sort] = SORTS[l.sort] || [];
  return el("section", { class: ouvert ? "word cur" : "word", "data-cle": "mot " + E.mots.dossier + " " + l.id },
    el("button", { type: "button", class: "hd", "aria-expanded": String(ouvert), disabled: !!l.sort, onclick: () => { motOuvert = ouvert ? null : l.id; avisMot = ""; dessiner(); } },
      el("b", {}, l.entendu),
      l.sort === "corrige" ? el("span", {}, "devient ", el("b", {}, l.bon)) : !ouvert && !l.sort && el("span", { class: "sp" }, l.proposition ? "peut-être « " + l.proposition + " »" : "nom inconnu"),
      el("span", { class: "x" }, sort ? el("span", { class: "tag " + classe }, sort + (l.retenu ? ", retenu" : "")) : "entendu " + l.fois + " fois")),
    ouvert && el("div", { class: "in2" },
      el("div", { class: "ctx" }, el("p", {}, "« ", l.avant, el("mark", {}, l.entendu), l.apres, " »"),
        E.mots.ecoute ? bouton([icone("lecture", true), "Écouter"], () => agir("mot_ecouter", l.id), "sm", { "aria-label": "Écouter le passage de " + l.entendu }) : el("span", { class: "sp" }, "Son effacé")),
      el("form", { class: "ed", oninput: () => { if (avisMot) { avisMot = ""; dessiner(); } },
        onsubmit: (e) => { e.preventDefault(); const t = e.target.parentNode.querySelector("[data-toujours]"); agir("mot_corriger", { id: l.id, bon: e.target.elements[0].value, toujours: !!t && t.checked }); } },
        champ("Bonne écriture de " + l.entendu, "Écrivez le bon nom", 60, { value: l.proposition }),
        el("button", { class: "btn pr" }, "Corriger"),
        bouton("C'est juste", () => agir("mot_juste", l.id)), bouton("Ignorer", () => agir("mot_ignorer", l.id), "li")),
      el("p", { class: "err", role: "alert" }, avisMot),
      l.courant
        ? el("p", { class: "sp" }, "« " + l.entendu + " » est aussi un mot courant. Seul ce passage sera corrigé et rien ne sera retenu, pour ne pas gêner vos dictées.")
        : l.remplacable && el("label", { class: "chk" }, el("input", { type: "checkbox", "data-toujours": true, onchange: () => { if (avisMot) { avisMot = ""; dessiner(); } } }),
            el("span", {}, "Toujours remplacer « " + l.entendu + " », même en dictée", l.deja_corrige && el("small", {}, "Vous avez déjà corrigé ce nom après une autre réunion.")))));
}
function motsAVerifier() {
  const m = E.mots;
  return [
    el("label", { class: "chk ret", hidden: !aVerifier().length }, el("input", { type: "checkbox", "data-reel": true, checked: m.retenir, onchange: (e) => agir("mots_retenir", e.target.checked) }), el("span", {}, "Retenir ces noms pour les prochaines fois")),
    el("div", { class: "words" }, m.lignes.map(mot)),
    el("form", { class: "tools", onsubmit: (e) => { e.preventDefault(); agir("mots_ajouter", e.target.elements[0].value); } },
      champ("Un autre nom à retenir", "Un autre nom à retenir", 60, { "data-ajout": true }), el("button", { class: "btn" }, "Ajouter")),
  ];
}
// Ouvre la liste d'une réunion, au mot demandé s'il y en a un.
function verifierReunion(dossier, id) {
  motVoulu = id ? { dossier, id } : null;
  agir("mots_reprendre", dossier);
  aller("vocabulaire", "Mots à vérifier");
}

/* Recherche dans les réunions */
let rq = ""; // mots ou question
let rn = 0; // numéro de la dernière demande
let rsans = []; // filtres compris dans la question, et retirés
let trouve = null; // dernière réponse
let cible = null; // passage cliqué : { dossier, tour, debut, morceaux, texte, cle }
let rattente; // demande sur le point de partir
const deplies = new Set(); // réunions dont tous les passages sont montrés
const PREMIERS = 3;
function chercherReunions(texte, sans) {
  clearTimeout(rattente);
  rn += 1;
  rq = texte;
  cible = null;
  deplies.clear();
  rsans = rq.trim() ? sans : [];
  if (!rq.trim()) trouve = null;
  else rattente = setTimeout(() => agir("chercher_reunions", { n: rn, question: rq, sans: rsans }), 60);
}
// Question continuée ou raccourcie : les filtres retirés le restent. Une autre question repart de zéro.
const memeQuestion = (t) => t.startsWith(rq) || rq.startsWith(t);
// Faux : réponse à une question déjà remplacée.
function recevoirTrouve(r) {
  if (r.n !== rn || !rq.trim()) return false;
  trouve = r;
  if (page === "reunions" && !lecture && !r.a_lire) document.getElementById("annonce").textContent = bilanTrouve(r);
  return true;
}
const champReunions = () =>
  el("div", { class: "tools", "data-nom": "Chercher dans vos réunions", "data-mots": "recherche question passage comptes rendus qui a dit", hidden: !rq && !!L.reunions && !L.reunions.length },
    el("input", { class: "f", type: "search", id: "rq", maxlength: "200", autocomplete: "off", spellcheck: "false", placeholder: "Chercher dans vos réunions : des mots ou une question", "aria-label": "Chercher dans vos réunions", value: rq,
      oninput: (e) => { chercherReunions(e.target.value, memeQuestion(e.target.value) ? rsans : []); dessiner(); } }));
const entre = (mots) => mots.map((m) => "« " + m + " »").join(", ");
function bilanTrouve(r) {
  if (r.vague) return "Ajoutez un mot plus précis, comme « devis » ou un nom.";
  if (r.dossier_absent) return "Le dossier des réunions est introuvable.";
  if (r.trouvees) return r.passages ? pluriel(r.passages, "passage", "passages") + " dans " + pluriel(r.trouvees, "réunion", "réunions") + "." : pluriel(r.trouvees, "réunion trouvée", "réunions trouvées") + ".";
  if (r.a_lire) return "Recherche en cours…";
  if (r.absents.length) return "Aucune réunion ne contient " + entre(r.absents) + ".";
  return r.filtres.length ? "Aucun passage avec ce filtre. Retirez-le pour chercher dans toutes les réunions." : "Aucun passage trouvé. Essayez un autre mot.";
}
const surligner = (morceaux) => morceaux.map(([t, on]) => (on ? el("mark", {}, t) : t));
const extrait = (e) => [e.coupe[0] && "… ", surligner(e.morceaux), e.coupe[1] && " …"];
const voisine = (v) => v && el("span", { class: "sp bloc" }, v.qui && v.qui + " : ", extrait(v.texte));
const clePassage = (g, p) => g.dossier + "/" + (p ? p.tour + "/" + p.debut : "");
function lirePassage(g, p) {
  cible = { dossier: g.dossier, cle: clePassage(g, p), ...(p && { tour: p.tour, debut: p.debut, morceaux: p.texte.morceaux, texte: p.texte.morceaux.map(([t]) => t).join("") }) };
  agir("lire_reunion", g.dossier);
}
function groupe(g) {
  const reste = deplies.has(g.dossier) ? 0 : g.passages.length - PREMIERS;
  return el("section", { class: "card trouve", "data-cle": g.dossier },
    el("button", { type: "button", class: "res tete", "data-cle": clePassage(g), onclick: () => lirePassage(g) }, el("b", {}, surligner(g.titre)), el("small", {}, g.quand)),
    (reste > 0 ? g.passages.slice(0, PREMIERS) : g.passages).map((p) =>
      el("button", { type: "button", class: "res", "data-cle": clePassage(g, p), onclick: () => lirePassage(g, p) },
        voisine(p.avant),
        el("span", { class: "bloc" }, el("span", { class: "mono" }, p.heure), p.qui && el("b", {}, p.qui + " : "), extrait(p.texte)),
        voisine(p.apres))),
    reste > 0 && el("div", { class: "line" }, bouton("Voir " + pluriel(reste, "autre passage", "autres passages"), () => { deplies.add(g.dossier); dessiner(); }, "li sm")),
    reste <= 0 && g.autres > 0 && el("p", { class: "sp fin" }, "Et " + pluriel(g.autres, "autre passage", "autres passages") + " dans cette réunion."));
}
function resultatsReunions() {
  const r = trouve;
  if (!r) return el("div", { "data-cle": "cherche" }, el("p", { class: "sp" }, "Recherche en cours…"));
  // Pendant la frappe, les résultats d'avant restent jusqu'aux nouveaux.
  const retirer = (f) => { chercherReunions(rq, [...rsans, f]); dessiner(); document.getElementById("rq").focus(); };
  return el("div", { "data-cle": "trouve" },
    r.filtres.length > 0 && el("div", { class: "filtres" }, el("span", { class: "sp" }, "Seulement :"),
      el("ul", { class: "chips" }, r.filtres.map((f) => el("li", {}, el("span", {}, f),
        el("button", { type: "button", "aria-label": "Retirer le filtre " + f, title: "Retirer", onclick: () => retirer(f) }, icone("croix", true)))))),
    el("p", { class: "sp bilan" }, bilanTrouve(r),
      r.trouvees > 0 && r.absents.length > 0 && " Jamais dit : " + entre(r.absents) + ".",
      r.trouvees > 0 && r.a_lire > 0 && " Encore " + pluriel(r.a_lire, "réunion", "réunions") + " à lire…",
      !r.a_lire && r.ignorees > 0 && " " + pluriel(r.ignorees, "compte rendu n'a pas pu être lu", "comptes rendus n'ont pas pu être lus") + "."),
    r.reunions.map(groupe),
    r.trouvees > r.reunions.length && el("p", { class: "sp" }, "Seules les " + r.reunions.length + " réunions les plus proches sont montrées. Précisez votre question pour voir les autres."));
}
// Tour de parole du compte rendu : le passage cliqué est entouré, ses mots surlignés. Corrigé depuis la
// recherche, il est montré sans surlignage. `rendre` dessine un morceau.
function tourVise(t, rendre) {
  const entier = t.morceaux.map(([x]) => x).join("");
  const debut = entier.startsWith(cible.texte, cible.debut) ? cible.debut : entier.indexOf(cible.texte);
  if (debut < 0) return el("span", { class: "ici", tabindex: "-1" }, t.morceaux.map(rendre));
  const fin = debut + cible.texte.length;
  const marques = [];
  let i = debut;
  for (const [x, on] of cible.morceaux) {
    if (on) marques.push([i, i + x.length]);
    i += x.length;
  }
  const zones = [[], [], []]; // avant, dedans, après
  i = 0;
  for (const [x, mot] of t.morceaux) {
    const bouts = [i, ...[debut, fin, ...marques.flat()].filter((b) => b > i && b < i + x.length), i + x.length].sort((a, b) => a - b);
    for (let k = 1; k < bouts.length; k += 1) {
      const [a, b] = [bouts[k - 1], bouts[k]];
      if (a === b) continue;
      const n = rendre([entier.slice(a, b), mot]);
      zones[a < debut ? 0 : a < fin ? 1 : 2].push(marques.some(([c, d]) => a >= c && b <= d) ? el("mark", {}, n) : n);
    }
    i += x.length;
  }
  return [zones[0], el("span", { class: "ici", tabindex: "-1" }, zones[1]), zones[2]];
}
const estVise = (c, t) => !!cible && cible.dossier === c.dossier && cible.tour != null && t === c.tours[cible.tour];
// Vrai si le compte rendu vient de s'ouvrir sur le passage cliqué.
function montrerVise() {
  const e = document.querySelector(".lire .ici");
  if (!e) return false;
  e.scrollIntoView({ block: "center" });
  e.focus({ preventScroll: true });
  return true;
}
// Du compte rendu aux résultats, là où l'on en était.
function revenirAuxResultats() {
  const cle = cible && cible.cle;
  lecture = null;
  cible = null;
  dessiner();
  const b = [...document.querySelectorAll("#page .res[data-cle]")].find((x) => x.dataset.cle === cle) || document.getElementById("rq");
  b.scrollIntoView({ block: "center" });
  b.focus({ preventScroll: true });
}
// Depuis la recherche générale.
function versReunions(q) {
  aller("reunions");
  chercherReunions(q, []);
  dessiner();
  const c = document.getElementById("rq");
  c.value = q;
  c.focus();
}

/* Réunions */
function listeReunions() {
  if (!L.reunions) return vide("Chargement…");
  if (!L.reunions.length) return vide("Vos comptes rendus apparaîtront ici.");
  return L.reunions.map((r) => el("div", { class: "line b" },
    el("div", { class: "l tout" }, el("b", {}, r.titre), el("div", { class: "sp" }, r.detail)),
    resteDe(r.dossier) > 0 && bouton(pluriel(resteDe(r.dossier), "mot", "mots") + " à vérifier", () => verifierReunion(r.dossier), "li sm"),
    bouton("Ouvrir", () => agir("lire_reunion", r.dossier), "sm", { "aria-label": "Ouvrir " + r.titre })));
}
/* Résumé, en tête du compte rendu */
function allerAuPassage(tour) {
  const p = document.querySelector('[data-tour="' + tour + '"]');
  if (!p) return;
  p.classList.remove("vu");
  p.scrollIntoView({ block: "center" });
  void p.offsetWidth; // relance l'effet au deuxième clic
  p.classList.add("vu");
  p.focus({ preventScroll: true });
}
function blocResume(c) {
  const r = c.resume;
  const e = E.resumes.find((x) => x.dossier === c.dossier);
  const enCours = e && ["file", "attente", "redaction"].includes(e.etape);
  const aide = (e && e.etape === "modele" && e.texte) || (!r.existe && L.resume_aide);
  const rediger = (nom, classe) => bouton(nom, () => agir("rediger_resume", c.dossier), classe);
  const suite = enCours ? el("p", { class: "sp", role: "status" }, { file: "Résumé en attente. Un autre est en cours.", attente: "Le résumé attend la fin de la réunion en cours.", redaction: "Rédaction en cours : " + e.part + " %. Vous pouvez continuer à travailler." }[e.etape])
    : aide ? el("p", { class: "sp" }, "Pour rédiger des résumés, il faut le grand modèle du correcteur. " + aide)
    : e && el("p", { class: "sp err", role: "status" }, e.texte);
  const ligneResume = (l, cle) => el(cle === "resume" ? "p" : "li", {},
    l.qui && el("b", {}, l.qui + " : "), l.texte, l.quand && el("span", { class: "quand" }, l.quand),
    l.passages.map((p) => el("button", { type: "button", class: "pas mono", title: "Aller au passage", "aria-label": "Aller au passage de " + p.heure, onclick: () => allerAuPassage(p.tour) }, p.heure)));
  return el("section", { class: "card pad resume", "data-cle": "resume", "aria-label": "Résumé" },
    el("div", { class: "tete" }, el("h2", {}, "Résumé"), r.existe && el("span", { class: "tag" }, r.mention),
      el("span", { class: "r" }, r.existe && !r.perime && r.rubriques.length > 0 && bouton("Copier le résumé", () => agir("copier_resume", c.dossier), "li sm"),
        !enCours && !aide && r.existe && !r.perime && rediger("Refaire", "li sm"))),
    r.existe && r.perime && el("div", { class: "note w" }, el("div", { class: "l" }, el("b", {}, "À refaire"), "Le compte rendu a changé depuis ce résumé."), !enCours && !aide && rediger("Refaire", "")),
    !r.existe && !enCours && !aide && el("p", { class: "sp" }, "L'essentiel de la réunion, rédigé sur cet ordinateur, sans Internet."),
    suite,
    r.note && el("p", { class: "sp" }, r.note),
    r.rubriques.map((x) => [x.cle !== "resume" && el("h3", {}, x.titre),
      !x.lignes.length ? el("p", { class: "sp" }, x.vide) : x.cle === "resume" ? x.lignes.map((l) => ligneResume(l, x.cle)) : el("ul", {}, x.lignes.map((l) => ligneResume(l, x.cle)))]),
    !r.existe && !enCours && !aide && rediger("Rédiger le résumé", ""));
}
function compteRendu(c) {
  const n = resteDe(c.dossier);
  const fini = (id) => E.mots && E.mots.dossier === c.dossier && !aVerifier().some((l) => l.id === id);
  const morceau = ([x, id]) => (id && n && !fini(id) ? el("button", { type: "button", class: "dw", title: "À vérifier", onclick: () => verifierReunion(c.dossier, id) }, x) : x);
  const texte = (t) => (estVise(c, t) ? tourVise(t, morceau) : t.morceaux.map(morceau));
  const souligne = c.tours.some((t) => t.morceaux.some(([, id]) => id && n && !fini(id)));
  return [
    el("div", { class: "retour" }, el("button", { type: "button", class: "btn li sm", onclick: () => (rq.trim() ? revenirAuxResultats() : aller("reunions")) }, icone("retour", true), rq.trim() ? "Résultats" : "Réunions")),
    entete(c.titre, c.detail),
    el("div", { class: "tools" }, n > 0 && bouton("Vérifier " + pluriel(n, "mot", "mots"), () => verifierReunion(c.dossier), "pr"), bouton("Copier le texte", () => agir("copier_reunion", c.dossier)), bouton("Ouvrir le dossier", () => agir("ouvrir_reunion", c.dossier))),
    souligne && el("p", { class: "sp" }, "Les mots soulignés en pointillés sont à vérifier. Cliquez dessus pour les corriger."),
    c.tours.length > 0 && blocResume(c),
    el("div", { class: "lire" }, c.tours.length ? c.tours.map((t, i) => t.qui
      ? el("p", { "data-tour": String(i), tabindex: "-1" }, el("span", { class: "who v" + (t.voix && ((t.voix - 1) % 3) + 1) }, el("span", { class: "mono" }, t.heure), t.qui), texte(t))
      : el("p", { class: "sp" }, el("span", { class: "mono" }, t.heure), texte(t))) : el("p", {}, "Aucune parole transcrite.")),
  ];
}
const voixMemorisees = () => !L.voix ? vide("Chargement…") : !L.voix.length ? vide("Aucune voix mémorisée.")
  : L.voix.map((v) => el("div", { class: "line" }, el("span", { class: "l tout" }, v.nom, el("span", { class: "sp bloc" }, v.detail)),
      bouton("Supprimer", () => demander({ titre: "Supprimer la voix de " + v.nom + " ?", texte: "Cette personne ne sera plus reconnue automatiquement.", oui: "Supprimer", faire: () => agir("supprimer_voix", v.id) }), "li sm", { "aria-label": "Supprimer la voix de " + v.nom })));

/* Historique */
function phrases() {
  if (!L.historique) return vide("Chargement…");
  const q = simple(filtre.trim());
  const r = L.historique.filter((p) => simple(p.texte).includes(q));
  if (!r.length) return vide(q ? "Aucune dictée ne contient « " + filtre.trim() + " »." : "Vos prochaines dictées apparaîtront ici.");
  return r.map((p, i) => [
    (i === 0 || r[i - 1].jour !== p.jour) && el("h3", { class: "jour" }, p.jour),
    el("div", { class: "line" }, el("time", { class: "mono" }, p.heure), el("span", { class: "l tout" }, p.texte, el("span", { class: "sp bloc" }, p.ou)),
      bouton("Copier", () => agir("copier", p.cle), "li sm", { "aria-label": "Copier : " + p.texte.slice(0, 80) }))]);
}
function changerConservation(jours) {
  if (jours > E.historique_jours) return regler("historique_jours", jours);
  // Les flèches du clavier changent une liste sans l'ouvrir : on n'efface rien sans le demander.
  demander({
    titre: "Garder seulement " + pluriel(jours, "jour", "jours") + " ?",
    texte: "Les dictées plus anciennes sont effacées tout de suite, pour toujours.",
    oui: "Effacer les plus anciennes",
    faire: () => regler("historique_jours", jours),
  });
}

/* Mode pilote */
const VOIX = [..."12345"].map((n) => ["F" + n, "Femme " + n]).concat([..."12345"].map((n) => ["M" + n, "Homme " + n]), [["Windows", "Voix de Windows"]]);
const virgule = (n) => String(Math.round(n * 100) / 100).replace(".", ",");
const VITESSES = [0.7, 0.85, 1, 1.15, 1.3, 1.5].map((n) => [n, n === 1 ? "Normale" : virgule(n) + " fois"]);

/* ---------- pages ---------- */
const PAGES = {
  accueil() {
    const [, , t, p, pastille] = situation();
    const modes = [["coupe", "Micro coupé", "N'écoute plus."], ["dictee", "Dictée", "Écrit ce que vous dites."], ["pilote", "Mode pilote", "Exécute ce que vous demandez."]].slice(0, ailleurs() ? 2 : 3);
    const c = id();
    return [
      el("header", { class: "hero" }, el("span", { class: "fl " + pastille, "aria-hidden": "true" }, logoS()),
        el("div", {}, el("h1", { tabindex: "-1" }, t), el("p", {}, p))),
      ...bandeau(),
      interrompue(),
      miseAJour(),
      el("div", { class: ailleurs() ? "modes a2" : "modes", role: "radiogroup", "aria-label": "Que fait Sooavoice de votre voix ?" },
        modes.map(([v, l, d]) => el("label", {},
          el("input", { type: "radio", name: "mode", value: v, checked: E.mode === v, disabled: enReunion() || (v === "pilote" && !E.pilote.disponible), onchange: () => regler("mode", v) }),
          el("b", {}, l), el("small", {}, v === "pilote" && !E.pilote.disponible ? "Indisponible sur ce PC." : d)))),
      el("div", { class: "quick" },
        el("span", { class: "l" }, "Micro : " + nomMicro() + ". Langue : " + (E.malgache ? "malgache" : "français") + ". ", bouton("Changer", () => aller("dictee", "Micro"), "li sm")),
        el("span", { id: c }, "Correction automatique"), interrupteur("correction_auto", E.correction_auto, { off: wayland() })(c)),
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
          titre("Ajouter un mot"), formulaireMot())),
    ];
  },

  dictee() {
    const micros = [["", E.textes.micro_defaut.replace(/^p/, "P")], ...E.micro.liste.map((m) => [m.id, m.nom])];
    if (E.micro.absent) micros.push([E.micro.choisi, "Micro choisi (débranché)"]);
    const s = E.delai_silence;
    return [
      entete("Dictée", "Sooavoice écrit ce que vous dites, dans n'importe quelle application."),
      carte(
        ligne("Micro", liste("micro", E.micro.choisi, micros), { aide: microAbsent() ? "" : E.textes.aide_micro, pourquoi: sansMicro() ? "Aucun micro trouvé." : E.micro.absent ? "Le micro choisi n'est pas branché." : "", mots: "casque son audio entrée" }),
        ligne("Langue de la dictée", choix("langue", E.malgache ? "mg" : "fr", [["fr", "Français"], ["mg", "Malgache"]], { off: enReunion() || E.malgache_charge }), {
          aide: E.malgache_charge ? "Chargement du malgache… Vous pouvez continuer en français." : "Le malgache prend environ 1 Go de mémoire au premier chargement.",
          pourquoi: enReunion() ? "Impossible à changer pendant une réunion." : "", mots: "malagasy francais" }),
        ligne("Écrire pendant que je parle", interrupteur("apercu_direct", E.apercu_direct, { off: wayland() || E.apercu_empeche }), { off: wayland() || !!E.apercu_empeche, aide: "Les mots apparaissent au fur et à mesure.", pourquoi: wayland() ? SANS_WAYLAND : E.apercu_empeche, mots: "frappe en direct temps réel aperçu" })),
      titre("Correction automatique"),
      carte(
        ligne("Corriger tout seul après une pause", interrupteur("correction_auto", E.correction_auto, { off: wayland() }), { off: wayland(), aide: "Fautes et accords. Une bulle permet d'annuler.", pourquoi: wayland() ? SANS_WAYLAND : "", mots: "orthographe fautes amboary" }),
        ligne("Attendre avant de corriger", liste("delai_silence", s, avec([1, 2, 3, 5, 10].map((n) => [n, pluriel(n, "seconde", "secondes")]), s, pluriel(s, "seconde", "secondes")), { off: !E.correction_auto || wayland() }),
          { off: !E.correction_auto || wayland(), pourquoi: E.correction_auto || wayland() ? "" : "La correction automatique est coupée.", mots: "délai silence" })),
      titre("Commandes vocales"),
      commandes(),
      plie("rares-dictee", "Réglages rares", ailleurs() ? "fenêtres de commande, majuscules" : "apprentissage de votre voix, fenêtres de commande, majuscules", carte(
        !ailleurs() && ligne("Apprendre les commandes avec ma voix", contenu(bouton("Commencer…", () => demander({ titre: "Apprendre les commandes", texte: "Vous direz chaque mot cinq fois. Sooavoice se ferme pendant l'exercice, puis redémarre seul.", oui: "Commencer", faire: ouvrir("commandes") }), "", { disabled: enReunion() })),
          { aide: "Cinq essais par mot. Sooavoice se ferme, puis redémarre seul.", pourquoi: enReunion() ? "Impossible pendant une réunion." : "", mots: "entrainement voix apetaho fafao alefa amboary" }),
        ligne("Dicter aussi dans les fenêtres de commande", interrupteur("terminaux", E.terminaux), { aide: wayland() ? "Sous Wayland, Sooavoice ne sait pas dans quelle fenêtre il écrit : il écrit partout, sans jamais aller à la ligne. Ce réglage permet la commande « " + (E.malgache ? "Envoie" : "Alefa") + " ». Attention : dans un terminal, elle exécuterait la phrase." : ({ linux: "Terminal, Konsole…", mac: "Terminal, iTerm…" }[E.systeme] || "PowerShell, Terminal…") + " Attention : une phrase dictée pourrait y être exécutée.", mots: "console terminaux terminal" }),
        ligne("Continuer la phrase sans majuscule", interrupteur("suite_sans_majuscule", E.suite_sans_majuscule), { aide: "Quand vous reprenez au milieu d'une phrase.", mots: "casse continuation" }))),
    ];
  },

  reunions() {
    if (lecture && !enRecherche) return compteRendu(lecture);
    const r = E.reunions;
    const n = L.voix ? L.voix.length : 0;
    const tete = [entete("Réunions", "Les comptes rendus restent sur cet ordinateur.", boutonReunion("pr")), champReunions()];
    if (rq.trim() && !enRecherche) return [...tete, resultatsReunions()];
    return [
      ...tete,
      !enRecherche && interrompue(),
      el("div", { class: "card", "data-nom": "Comptes rendus", "data-mots": "liste transcription dossier des réunions ouvrir lire" }, !enRecherche && listeReunions(),
        el("div", { class: "line" }, bouton("Ouvrir le dossier des réunions", ouvrir("dossier_reunions"), "li sm"))),
      titre("Réglages des réunions"),
      carte(
        ligne("Proposer les mots à vérifier", interrupteur("verifier_mots", r.verifier_mots), { aide: "À la fin, une liste facultative des noms dont Sooavoice n'est pas sûr.", mots: "noms propres mots clés corriger apprendre liste" }),
        ligne("Résumer les réunions", interrupteur("resumer", r.resumer), { aide: "Un résumé rédigé sur cet ordinateur, à relire. Il attend que vous ne dictiez plus.", pourquoi: r.resumer && L.resume_aide ? "Il faut le grand modèle du correcteur. " + L.resume_aide : "", mots: "résumé synthèse décisions actions tâches" }),
        ligne("Votre nom", (i) => el("input", { class: "f", type: "text", maxlength: "60", autocomplete: "off", spellcheck: "false", "aria-labelledby": i, value: r.mon_nom, "data-val": r.mon_nom,
          onchange: (e) => regler("mon_nom", (e.target.value = e.target.value.trim() || "Moi")) }), { aide: "Écrit à la place de « Moi » dans les comptes rendus.", mots: "moi" })),
      plie("voix", "Voix mémorisées", n ? pluriel(n, "personne reconnue", "personnes reconnues") + " d'une réunion à l'autre" : "aucune pour le moment",
        el("div", { class: "card", "data-nom": "Voix mémorisées", "data-mots": "empreintes vocales personnes supprimer" }, !enRecherche && voixMemorisees())),
      plie("rares-reunions", "Réglages rares", "dossier, nombre de personnes, position de la fenêtre", carte(
        ligne("Dossier d'enregistrement", contenu(r.dossier_choisi && bouton("Par défaut", () => agir("dossier_reunions_origine"), "li"), bouton("Changer…", () => agir("choisir_dossier_reunions"))), { aide: r.dossier + (r.dossier_choisi ? ". Les réunions déjà enregistrées ne sont pas déplacées." : ""), mots: "emplacement comptes rendus" }),
        ligne("Personnes à distance, par défaut", liste("personnes_distance", r.personnes, avec([[0, "Automatique"], ...[1, 2, 3, 4, 5].map((x) => [x, String(x)])], r.personnes, String(r.personnes))), { aide: "Pour la prochaine réunion. Se change aussi pendant la réunion.", mots: "interlocuteurs intervenants nombre" }),
        ligne("Garder la réunion au-dessus des autres fenêtres", interrupteur("reunion_dessus", r.dessus), { mots: "épingle" }))),
    ];
  },

  vocabulaire() {
    if (enRecherche) {
      const mots = { mots: "vocabulaire ajouter un mot nom propre", remplacements: "remplacer mal transcrit mal écrit", verifier: "corriger noms propres réunion apprendre" };
      return ONGLETS.map(([cle, nom]) => el("div", { "data-nom": nom, "data-mots": mots[cle] }));
    }
    const n = E.a_verifier.nombre;
    return [
      entete("Vocabulaire", "Les noms et mots que Sooavoice doit bien écrire."),
      el("div", { class: "tabs", role: "tablist", "aria-label": "Vocabulaire" }, ONGLETS.map(([cle, nom]) =>
        el("button", { type: "button", role: "tab", id: "t-" + cle, "aria-controls": "panneau", "aria-selected": String(onglet === cle), tabindex: onglet === cle ? "0" : "-1", onclick: () => choisirOnglet(cle) },
          cle === "verifier" ? "À vérifier (" + n + ")" : nom))),
      el("div", { role: "tabpanel", id: "panneau", "aria-labelledby": "t-" + onglet, "data-cle": onglet }, VOCABULAIRE[onglet]()),
    ];
  },

  historique() {
    const actif = E.historique_actif;
    const j = E.historique_jours;
    return [
      entete("Historique", "Vos 200 dernières dictées, gardées seulement sur cet ordinateur."),
      !actif && el("div", { class: "note" }, el("div", { class: "l" }, "L'historique est désactivé. Les nouvelles dictées ne sont pas gardées.")),
      !enRecherche && (actif || (L.historique || []).length > 0) && [
        el("div", { class: "tools" }, el("input", { class: "f", type: "search", maxlength: "60", autocomplete: "off", spellcheck: "false", placeholder: "Chercher dans les dictées", "aria-label": "Chercher dans les dictées", value: filtre, oninput: (e) => { filtre = e.target.value; dessiner(); } }),
          bouton("Tout copier", () => agir("copier_historique"), "", { disabled: !(L.historique || []).length })),
        el("div", { class: "card" }, phrases())],
      titre("Conservation"),
      carte(
        ligne("Garder l'historique", interrupteur("historique_actif", actif), { mots: "confidentialité dictées" }),
        ligne("Supprimer automatiquement après", liste("historique_jours", j, avec([1, 7, 14, 30].map((n) => [n, pluriel(n, "jour", "jours")]), j, pluriel(j, "jour", "jours")).sort((a, b) => a[0] - b[0]), { change: changerConservation }), { mots: "durée rétention conservation effacer" }),
        ligne("Dossier de l'historique", contenu(bouton("Ouvrir", ouvrir("dossier_historique"))), { mots: "fichiers" })),
    ];
  },

  pilote() {
    const actif = E.mode === "pilote";
    const p = E.pilote;
    const t = E.raccourcis.touche;
    const muet = !p.voix;
    const prochain = "Pris en compte au prochain démarrage.";
    return [
      entete("Mode pilote", "Demandez à voix haute, votre ordinateur le fait."),
      carte(
        ligne("Activer le mode pilote", (n) => el("button", { type: "button", class: "sw", role: "switch", "aria-checked": String(actif), "aria-labelledby": n, disabled: enReunion() || !p.disponible, onclick: () => regler("mode", actif ? "coupe" : "pilote") }), {
          aide: "La dictée s'arrête pendant ce temps.", pourquoi: !p.disponible ? "Indisponible sur ce PC." : enReunion() ? "Indisponible pendant une réunion." : "" }),
        ligne("Quand écouter", choix("pilote_ecoute", p.mains_libres ? "libre" : "touche", [["touche", "Touche maintenue"], ["libre", "Tout le temps"]], { off: !t }), {
          aide: p.mains_libres ? "Tout ce que vous dites en mode pilote." + (t ? " La touche marche aussi." : "") : "Seulement ce que vous dites touche enfoncée, même en dictée ou micro coupé.",
          pourquoi: t ? "" : "Choisissez d'abord une touche à maintenir.", mots: "mains libres ctrl" }),
        ligne("Touche à maintenir", liste("pilote_touche", t, avec(p.touches.map((x) => [x, x]), t, "Aucune")), { mots: "clavier" })),
      titre("Trois mots à retenir"),
      el("div", { class: "card" }, el("table", { class: "deuxc" }, el("tbody", {}, [["Ajanony", "arrête tout de suite"], ["Eny", "oui, d'accord"], ["Tsia", "non"]].map(([m, s]) => el("tr", {}, el("td", {}, el("b", {}, m)), el("td", {}, s)))))),
      titre("Réponses"),
      carte(
        ligne("Répondre à voix haute", interrupteur("pilote_voix", p.voix), { mots: "parler son" }),
        ligne("Voix", liste("voix_nom", p.voix_nom, avec(VOIX, p.voix_nom, p.voix_nom), { off: muet }), { off: muet, aide: "Un exemple est joué à chaque changement.", pourquoi: muet ? "Les réponses à voix haute sont coupées." : "" }),
        ligne("Vitesse", liste("voix_vitesse", p.voix_vitesse, avec(VITESSES, p.voix_vitesse, virgule(p.voix_vitesse) + " fois").sort((a, b) => a[0] - b[0]), { off: muet }), { off: muet, mots: "voix rapide lente" })),
      plie("rares-pilote", "Réglages rares", "confirmations, assistant utilisé", carte(
        ligne("Demander mon accord", liste("confirmations", p.confirmations, avec([["voix", "À voix haute"], ["toujours", "Toujours, pour chaque action"]], p.confirmations, "Jamais (config.toml)")), {
          aide: "Réglage de Freefall seulement. Avec Claude, Sooavoice demande toujours avant un paiement, une suppression définitive ou un envoi incertain. " + prochain, mots: "confirmation sécurité freefall" }),
        ligne("Assistant utilisé", liste("cerveau", p.cerveau, [["claude", "Claude (Internet)"], ["freefall", "Freefall (sur cet ordinateur)"]]), { aide: "Avec Claude, le texte de vos demandes part sur Internet. " + prochain, mots: "cerveau modèle ia claude" }),
        ligne("Connaître mes applications, sites et dossiers", interrupteur("connaissance", p.connaissance), { aide: prochain, mots: "connaissance" }))),
    ];
  },

  reglages() {
    const m = E.moteur;
    const parProcesseur = E.transcrire === "cpu";
    const tag = (c, t) => contenu(el("span", { class: "tag " + c }, t));
    const essai = contenu(boutonReessayer());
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
    const raccourci = (cle) => ligne(ACTIONS[cle], contenu(touche(k[cle]), bouton("Modifier…", () => agir("saisir_raccourci", cle), "sm", { "aria-label": "Modifier le raccourci : " + ACTIONS[cle] })), { mots: "clavier touche raccourci" });
    return [
      entete("Réglages", "Apparence, démarrage et fonctionnement de Sooavoice."),
      titre("Apparence"),
      carte(
        ligne("Thème", choix("apparence", E.apparence, [["clair", "Clair"], ["sombre", "Sombre"], ["windows", E.textes.theme_du_systeme]]), { aide: "Pour toutes les fenêtres de Sooavoice.", mots: "couleurs nuit" }),
        ligne("Bouton flottant", interrupteur("bouton_visible", E.bouton_visible), { aide: "Un clic active ou coupe la dictée." }),
        ligne("Taille du bouton flottant", choix("bouton_taille", E.bouton_taille, tailles, { off: !E.bouton_visible }), {
          off: !E.bouton_visible, aide: taillePerso ? "Taille personnelle : " + E.bouton_taille + " pixels." : "", pourquoi: E.bouton_visible ? "" : "Le bouton flottant est masqué." })),
      titre("Démarrage"),
      carte(ligne(E.textes.demarrer, interrupteur("demarrage", E.demarrage), { aide: ailleurs() ? "Sooavoice attend sans ouvrir de fenêtre, micro coupé." : "Sooavoice attend près de l'horloge, micro coupé.", mots: "lancement session" })),
      titre("Fonctionnement"),
      carte(ligne("Vitesse de transcription", commande, { aide: vitesse, mots: "gpu moteur cpu carte graphique processeur" })),
      wayland() ? plie("raccourcis", "Raccourcis clavier", "à régler dans votre bureau",
        el("p", { class: "apres" }, "Sous Wayland, seul votre bureau peut donner un raccourci à Sooavoice. Dans ses réglages, page Clavier (GNOME) ou Raccourcis (KDE), ajoutez un raccourci personnalisé avec la commande ", el("b", {}, "sooavoice basculer"), ". Il démarre et arrête la dictée. Pour ajouter un mot, passez par la page Vocabulaire.")) : plie("raccourcis", "Raccourcis clavier", "ils marchent dans toutes les applications",
        carte(
          Object.keys(ACTIONS).filter((a) => a !== "pilote" || !ailleurs()).map(raccourci),
          !ailleurs() && ligne("Parler au mode pilote, touche maintenue", contenu(touche(k.touche), bouton("Modifier…", () => aller("pilote", "Touche à maintenir"), "sm", { "aria-label": "Modifier la touche du mode pilote" })), { mots: "clavier raccourci" })),
        el("p", { class: "apres" }, bouton("Remettre les raccourcis d'origine", () => demander({ titre: "Remettre les raccourcis d'origine ?", texte: ailleurs() ? "Les quatre raccourcis reprennent leur valeur de départ." : "Les cinq raccourcis reprennent leur valeur de départ. La touche du mode pilote ne change pas.", oui: "Remettre", faire: () => agir("raccourcis_origine") }), "li sm"))),
      plie("rares", "Réglages rares", ailleurs() ? "processeur, autre ordinateur, dossier des données" : "processeur, autres ordinateurs, dossier des données",
        carte(
          ligne("Transcrire avec", liste("transcrire", E.transcrire, [["auto", "Le meilleur choix (conseillé)"], ["gpu", "La carte graphique, même lente"], ["cpu", "Le processeur"]]), { aide: aideMoteur, mots: "processeur cpu gpu carte graphique priorité qualité vitesse" }),
          !ailleurs() && ligne("Écrire sur un ordinateur Linux", contenu(bouton(E.linux.length ? "Associer un autre…" : "Associer…", ouvrir("linux"))), { aide: "Sur le même réseau." + (E.linux.length ? " Associé : " + E.linux.join(", ") + "." : ""), mots: "relais appairer machine" }),
          ligne("Transcription par un autre ordinateur", tag("", E.distant || "Non utilisée"), { aide: "Se règle à l'installation, pas ici.", mots: "distant serveur" }),
          ligne("Dossier des données", contenu(bouton("Ouvrir", ouvrir("dossier_donnees"))), { aide: "Fermez Sooavoice avant de modifier un fichier de ce dossier.", mots: "config toml journal" }))),
      titre("Mises à jour"),
      carte(
        ligne("Chercher les mises à jour", interrupteur("maj_active", E.maj.active), { aide: "Une fois par jour, Sooavoice demande à GitHub le numéro de la dernière version. Rien d'autre n'est envoyé.", mots: "version nouvelle internet github automatique" }),
        ligne("Dernière recherche", contenu(
          E.maj.version && bouton("Voir", () => { agir("maj_montrer"); aller("accueil"); }, "li"),
          bouton(E.maj.etape === "recherche" ? "Recherche…" : "Chercher maintenant", () => agir("maj_chercher"), "", { disabled: !E.maj.active || !!E.maj.etape })),
          { aide: E.maj.resultat || (E.maj.active ? "Aucune depuis le démarrage." : ""), pourquoi: E.maj.active ? "" : "La recherche est coupée.", mots: "mise à jour version chercher maintenant" })),
      titre("À propos"),
      carte(
        ligne("Version", tag("", E.version), { mots: "numéro à propos" }),
        ligne("Signaler un problème", contenu(bouton("Signaler…", () => aller("rapport"))), { aide: "Prépare un fichier à envoyer à la personne qui vous aide. Vous voyez d'abord ce qu'il contient.", mots: "aide bug erreur plantage panne rapport journal support" }),
        ligne("Licence", tag("", "Usage non commercial"), { aide: "Gratuit pour un usage personnel, associatif, scolaire ou public. Pour une entreprise : sooatek.com.", mots: "polyform droits entreprise à propos" })),
    ];
  },
};
// « Signaler un problème » : ouverte depuis les Réglages, ou depuis la bulle qui suit un plantage.
PAGES.rapport = () => {
  const pret = typeof L.rapport === "string";
  const i = id();
  return [
    el("div", { class: "retour" }, el("button", { type: "button", class: "btn li sm", onclick: () => aller("reglages", "Signaler un problème") }, icone("retour", true), "Réglages")),
    entete("Signaler un problème", "Sooavoice prépare un fichier. Rien n'est envoyé tout seul."),
    titre("Que faisiez-vous ? (facultatif)"),
    el("textarea", { class: "f", id: "faisiez", rows: "3", maxlength: "600", "aria-label": "Que faisiez-vous ? (facultatif)", placeholder: "Par exemple : je réduisais la fenêtre de réunion." }),
    el("p", { class: "sp" }, "Ce que vous écrivez ici est ajouté au fichier tel quel."),
    el("div", { class: "creer" }, bouton("Créer le fichier", () => agir("rapport_creer", document.getElementById("faisiez").value), "pr", { disabled: !pret }),
      el("span", { class: "sp" }, "Un seul fichier .zip, dans " + (E.systeme === "mac" ? "votre dossier personnel." : "vos Documents."))),
    // Toujours là : le texte tapé au-dessus garde sa place, et l'arrivée du fichier est annoncée.
    el("div", { role: "status" }, L.rapport_fichier && el("div", { class: "note" },
      el("div", { class: "l" }, el("b", {}, "Le fichier est prêt"), "Envoyez ce fichier à la personne qui vous aide : « " + L.rapport_fichier + " ». Il est dans " + (E.systeme === "mac" ? "votre dossier personnel" : "Documents") + ", Sooavoice, Rapports."),
      bouton("Ouvrir le dossier", ouvrir("dossier_rapports")))),
    el("h2", { class: "sec", id: i }, "Ce que contient le fichier"),
    pret ? el("pre", { class: "rapport mono", tabindex: "0", role: "region", "aria-labelledby": i }, L.rapport)
      : L.rapport === false ? carte(vide("Le rapport n'a pas pu être préparé."), el("div", { class: "line" }, bouton("Réessayer", preparerRapport, "li sm")))
      : carte(vide("Préparation…")),
  ];
};
function preparerRapport() {
  L.rapport = L.rapport_fichier = null;
  agir("rapport_preparer");
  dessiner();
}
const ACTIONS = {
  dictee: "Activer ou couper la dictée",
  ajout: "Ajouter le texte sélectionné au vocabulaire",
  reunion: "Démarrer ou arrêter une réunion",
  pause: "Mettre la réunion en pause",
  pilote: "Activer le mode pilote",
};

const RUBRIQUES = [["accueil", "Accueil"], ["dictee", "Dictée"], ["reunions", "Réunions"], ["vocabulaire", "Vocabulaire"], ["historique", "Historique"], ["pilote", "Mode pilote"], ["reglages", "Réglages"]];
const rubriques = () => RUBRIQUES.filter(([cle]) => cle !== "pilote" || !ailleurs());

/* ---------- recherche ---------- */
const simple = (s) => s.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase();
function resultats(q) {
  const mots = simple(q).split(/\s+/).filter(Boolean);
  const trouves = [];
  enRecherche = true;
  for (const [cle, nom] of rubriques()) {
    if (cle === "accueil") continue;
    for (const l of el("div", {}, PAGES[cle]()).querySelectorAll("[data-nom]")) {
      const texte = simple([l.dataset.nom, l.dataset.mots, nom].join(" "));
      const pli = l.closest("details");
      const ou = pli && pli.dataset.pli !== "voix" ? nom + ", " + pli.dataset.nomPli.toLowerCase() : nom;
      if (mots.every((m) => texte.includes(m))) trouves.push([cle, ou, l.dataset.nom]);
    }
  }
  enRecherche = false;
  const n = trouves.length;
  return [
    el("header", { class: "ph" }, el("div", {}, el("h1", {}, "Recherche"),
      el("p", {}, n ? pluriel(n, "résultat", "résultats") + " pour « " + q + " »" : "Aucun réglage pour « " + q + " ». Essayez un mot plus simple, comme « micro » ou « voix »."))),
    n > 0 && carte(trouves.map(([cle, nom, l]) => el("button", { type: "button", class: "res", onclick: () => aller(cle, l) }, l, el("small", {}, nom)))),
    titre("Dans ce qui a été dit"),
    carte(el("button", { type: "button", class: "res", onclick: () => versReunions(q) }, "Chercher « " + q + " » dans vos réunions", el("small", {}, "Tous les comptes rendus"))),
  ].filter(Boolean);
}

/* ---------- dessin ---------- */
// Met `a` à l'image de `b` sans recréer ce qui n'a pas changé : le curseur, le texte en cours de
// saisie (ou de dictée), les listes ouvertes et le défilement restent en place.
const GESTES = ["onclick", "onchange", "onsubmit", "ontoggle", "oninput"];
function fondre(a, b) {
  if (a.nodeName !== b.nodeName || (a.dataset && a.dataset.cle) !== (b.dataset && b.dataset.cle)) return a.replaceWith(b);
  if (a.nodeType === Node.TEXT_NODE) {
    if (a.data !== b.data) a.data = b.data;
    return;
  }
  // `open` : pli ouvert par l'utilisateur. `data-val` : valeur réelle d'un champ de texte ; si elle
  // change, le champ la montre, sinon la saisie en cours reste.
  const valeur = b.dataset && b.dataset.val !== a.dataset.val ? b.dataset.val : null;
  for (const { name } of [...a.attributes]) if (name !== "open" && !b.hasAttribute(name)) a.removeAttribute(name);
  for (const { name, value } of b.attributes) if (name !== "open" && a.getAttribute(name) !== value) a.setAttribute(name, value);
  for (const g of GESTES) a[g] = b[g];
  const [va, vb] = [[...a.childNodes], [...b.childNodes]];
  vb.forEach((n, i) => (va[i] ? fondre(va[i], n) : a.append(n)));
  va.slice(vb.length).forEach((n) => n.remove());
  if (a.nodeName === "INPUT" && (a.type === "radio" || "reel" in a.dataset)) a.checked = b.checked;
  if (valeur != null) a.value = valeur;
  if (a.nodeName === "SELECT") a.value = b.value;
}

let page = "accueil";
let montree = "";
const champQ = document.getElementById("q");
function dessiner() {
  if (!E) return;
  numero = 0;
  document.documentElement.dataset.theme = E.sombre ? "sombre" : "clair";
  const dansMot = !!document.activeElement.closest(".word");
  const voulu = !!motVoulu;
  const change = suivreLeMot();
  if (FIN) dessinerFin();
  else dessinerPage();
  // Mot traité : le suivant prend le clavier, puis ce qui termine la liste.
  if (change && (dansMot || voulu)) {
    const c = document.querySelector(".word.cur .f") || document.querySelector("#bas .pr") || document.getElementById("t-verifier");
    if (c) c.focus();
    if (c && voulu) c.scrollIntoView({ block: "center" });
  }
  signalerChamp();
}
function dessinerPage() {
  const q = champQ.value.trim();
  const corps = document.getElementById("page");
  const neuf = el("div", { class: "in", "data-cle": q ? "recherche" : page === "reunions" && lecture ? "lecture " + lecture.dossier : page }, q ? resultats(q) : PAGES[page]());
  if (corps.firstChild) fondre(corps.firstChild, neuf);
  else corps.append(neuf);
  if (montree !== neuf.dataset.cle) corps.scrollTop = 0;
  montree = neuf.dataset.cle;

  const n = E.a_verifier.nombre;
  const nav = document.getElementById("rubriques");
  const neuve = el("div", {}, rubriques().map(([cle, nom]) =>
    el("button", { type: "button", class: "it", "aria-current": (page === "rapport" ? "reglages" : page) === cle && !q ? "page" : null, onclick: () => aller(cle) },
      icone(cle), el("span", {}, nom), cle === "vocabulaire" && n > 0 && el("span", { class: "n", "aria-label": pluriel(n, "mot", "mots") + " à vérifier" }, String(n)))));
  [...neuve.childNodes].forEach((b, i) => (nav.childNodes[i] ? fondre(nav.childNodes[i], b) : nav.append(b)));

  const [point, texte] = situation();
  document.getElementById("pied").replaceChildren(el("i", { class: "dot " + point }), el("span", {}, texte));
  document.getElementById("version").textContent = "Version " + E.version;
  if (E.systeme === "mac") {
    champQ.title = "Cmd+F";
    champQ.setAttribute("aria-label", "Rechercher un réglage (Cmd+F)");
  }
  dessinerDialogue();
}

/* ---------- fin de réunion ---------- */
const ETAPES = ["Qui parlait ?", "Mots à vérifier (facultatif)", "Terminé"];
const BILAN = {
  recherche: () => [[el("h1", { tabindex: "-1" }, "Le compte rendu est enregistré"), el("p", { role: "status" }, "Sooavoice cherche les noms à vérifier…")], [bouton("Passer", () => agir("fin_terminer"))]],
  mots: () => {
    const n = aVerifier().length;
    return [[el("h1", { tabindex: "-1" }, n ? pluriel(n, "mot", "mots") + " à vérifier" : "Tout est vérifié"), el("p", {}, "Le compte rendu est déjà enregistré. Vous pouvez vous arrêter quand vous voulez."), E.mots && motsAVerifier()],
      n ? [bouton("Tout ignorer", () => agir("mots_tout_ignorer"), "li"), bouton("Finir plus tard", () => agir("fin_terminer"))] : [bouton("Terminer", () => agir("fin_terminer"), "pr")],
      E.mots && E.mots.ecoute ? "Le son est effacé à la fin, 30 minutes au plus tard." : "Le son de la réunion est effacé."];
  },
  fini: () => {
    const f = E.fin;
    return [[el("h1", { tabindex: "-1" }, "Le compte rendu est prêt"), el("p", {}, f.titre + ", " + f.detail + "."),
      carte(
        ligne(f.corriges ? pluriel(f.corriges, "mot corrigé", "mots corrigés") + " dans le compte rendu" : "Aucun mot corrigé",
          contenu(f.restants > 0 && bouton(f.restants > 1 ? "Voir les " + f.restants + " restants" : "Voir le mot restant", () => agir("fin_restants"), "li")),
          { aide: f.retenus ? pluriel(f.retenus, "nom retenu", "noms retenus") + " pour les prochaines fois." : "" }),
        ligne("Son de la réunion", contenu(el("span", { class: f.son_efface ? "tag ok" : "tag" }, f.son_efface ? "Effacé" : "Effacement en cours")), { aide: "Seul le texte est gardé." }))],
      [bouton("Ouvrir le dossier", () => agir("fin_dossier")), bouton("Lire le compte rendu", () => agir("fin_lire"), "pr")]];
  },
};
function dessinerFin() {
  if (!E.fin) return;
  const etape = E.fin.etape;
  const i = etape === "fini" ? 2 : 1;
  dessinerEtape(i, etape, ...BILAN[etape]());
}
// Étape `i` : le corps de la page, les boutons du bas, et la phrase devant eux.
function dessinerEtape(i, etape, corps, boutons, note) {
  const zone = (cle, neuf) => {
    const z = document.getElementById(cle);
    z.hidden = false;
    if (z.firstChild) fondre(z.firstChild, neuf);
    else z.append(neuf);
    return z;
  };
  document.getElementById("etapes").hidden = false;
  document.getElementById("etapes").replaceChildren(...ETAPES.map((nom, j) =>
    el("li", { class: j < i ? "ok" : null, "aria-current": j === i ? "step" : null }, el("i", { "aria-hidden": "true" }, j < i ? icone("coche", true) : String(j + 1)), nom)));
  const p = zone("page", el("div", { class: "in", "data-cle": etape }, corps));
  const bas = document.getElementById("bas");
  bas.hidden = false;
  const neuf = el("footer", {}, el("span", { class: "l" }, note || ""), boutons);
  [...neuf.childNodes].forEach((b, k) => (bas.childNodes[k] ? fondre(bas.childNodes[k], b) : bas.append(b)));
  [...bas.childNodes].slice(boutons.length + 1).forEach((b) => b.remove());
  if (montree !== etape) {
    p.scrollTop = 0;
    p.querySelector("h1").focus({ preventScroll: true });
  }
  montree = etape;
}

/* ---------- dialogues ---------- */
const dialogue = document.getElementById("dialogue");
function demander(q) {
  question = q;
  dessiner();
}
function fermerDialogue() {
  // Pages sans état (réunion en direct) : leur dialogue s'annule par autres.js.
  if (!E) return;
  if (E.saisie) agir("annuler_raccourci");
  question = null;
  // Un choix abandonné revient à l'état réel.
  dessiner();
}
function dessinerDialogue() {
  const s = E.saisie;
  if (!s && !question) {
    if (dialogue.open) dialogue.close();
    dialogue.replaceChildren();
    return;
  }
  const boutons = (oui, o) => el("div", { class: "bt" }, bouton("Annuler", fermerDialogue, "", { autofocus: !s }), el("button", { class: "btn pr", ...o }, oui));
  const neuf = s
    ? el("form", { "data-cle": "saisie", onsubmit: (e) => { e.preventDefault(); agir("valider_raccourci"); } },
        el("h1", { id: "dt" }, "Nouveau raccourci"), el("p", {}, ACTIONS[s.quoi] + ". Appuyez ensemble sur les touches voulues. Échap pour annuler."),
        el("div", { class: "capt", tabindex: "0", autofocus: true, role: "group", "aria-label": "Touches du raccourci", "aria-live": "polite" }, s.touches || "En attente…"),
        el("p", { class: "err", role: "alert" }, s.erreur), boutons("Enregistrer", { disabled: !s.touches || !!s.erreur }))
    : el("form", { "data-cle": question.titre, onsubmit: (e) => { e.preventDefault(); const q = question; question = null; dessiner(); q.faire(); } },
        el("h1", { id: "dt" }, question.titre), el("p", {}, question.texte), boutons(question.oui));
  if (dialogue.firstChild) fondre(dialogue.firstChild, neuf);
  else dialogue.append(neuf);
  if (!dialogue.open) dialogue.showModal();
}
dialogue.addEventListener("cancel", (e) => {
  e.preventDefault();
  fermerDialogue();
});
// Le même code que Windows, calculé ailleurs : la lettre écrite sur la touche, sinon sa place. 0 : aucune.
const TOUCHES = { Space: 32, Enter: 13, Tab: 9, Escape: 27, Backspace: 8, Insert: 45, Delete: 46, Home: 36, End: 35, PageUp: 33, PageDown: 34, ArrowUp: 38, ArrowDown: 40, ArrowLeft: 37, ArrowRight: 39, Pause: 19, ScrollLock: 145 };
function codeVirtuel(e) {
  if (/^[a-z]$/i.test(e.key)) return e.key.toUpperCase().charCodeAt(0);
  // Avec Alt, macOS écrit un autre caractère (« † ») : la place de la touche reste seule sûre.
  const [, genre, n] = /^(Digit|Numpad|F|Key)([0-9]{1,2}|[A-Z])$/.exec(e.code) || [];
  if (genre === "Digit") return 48 + Number(n);
  if (genre === "Numpad") return 96 + Number(n);
  if (genre === "F") return 111 + Number(n);
  // Autre alphabet, ou touche morte : la lettre de cette place.
  if (genre === "Key" && !/^[!-~]$/.test(e.key)) return n.charCodeAt(0);
  return TOUCHES[e.code] || 0;
}
// Saisie d'un raccourci : les touches partent à l'application, qui dit si elles conviennent.
dialogue.addEventListener("keydown", (e) => {
  if (!E || !E.saisie) return;
  const seule = !(e.ctrlKey || e.altKey || e.metaKey || e.getModifierState("AltGraph"));
  if (seule && ["Escape", "Tab", "Enter", " "].includes(e.key)) return;
  e.preventDefault();
  e.stopPropagation();
  if (e.repeat || ["Control", "Alt", "Shift", "Meta", "AltGraph"].includes(e.key)) return;
  // `keyCode` est ici le code virtuel de Windows, celui des raccourcis globaux (la lettre écrite sur
  // la touche, en AZERTY aussi) ; `code` ne donne que sa place. AltGr vaut Ctrl+Alt pour Windows.
  const altgr = e.getModifierState("AltGraph");
  agir("touches", { ctrl: e.ctrlKey || altgr, alt: e.altKey || altgr, maj: e.shiftKey, win: e.metaKey, vk: ailleurs() ? codeVirtuel(e) : e.keyCode });
});
// Ailleurs qu'ici, les raccourcis de Sooavoice doivent marcher : la saisie s'arrête.
window.addEventListener("blur", () => { if (!FIN && E && E.saisie) agir("annuler_raccourci"); });

// L'application envoie les listes de la page montrée, et les tient à jour.
let annoncee = "accueil";
function annoncerPage() {
  const nom = page === "vocabulaire" && onglet === "verifier" ? "a_verifier" : page;
  if (nom !== annoncee) window.chrome.webview.postMessage({ type: "page", nom });
  annoncee = nom;
}

// Ouvre une page et, si demandé, montre une de ses lignes.
// `mot` : à ajouter au vocabulaire ; vide, le curseur va seulement dans son champ.
function aller(cle, nom, mot) {
  if (!PAGES[cle] || (cle === "pilote" && ailleurs())) return;
  page = cle;
  lecture = null;
  filtre = "";
  const c = document.querySelector("#page input[type=search]");
  if (c) c.value = "";
  avis = "";
  chercherReunions("", []);
  champQ.value = "";
  const o = cle === "vocabulaire" && ONGLETS.find(([, n]) => n === nom);
  if (o) onglet = o[0];
  annoncerPage();
  if (cle === "rapport") preparerRapport();
  dessiner();
  const l = nom && [...document.querySelectorAll("#page [data-nom]")].find((x) => x.dataset.nom === nom);
  if (l) {
    const pli = l.closest("details");
    if (pli) pli.open = true;
    l.classList.add("vu");
    l.scrollIntoView({ block: "center" });
    const b = l.querySelector("button, select, input");
    if (b) b.focus({ preventScroll: true });
  } else if (nom) {
    (o ? document.getElementById("t-" + o[0]) : document.getElementById("page")).focus({ preventScroll: true });
  }
  const c2 = mot != null && document.querySelector("#page [data-mot]");
  if (c2) {
    if (mot) c2.value = mot;
    c2.focus();
    c2.select();
  }
}

/* ---------- clavier et dictée ---------- */
// L'application n'accepte de dicter dans cette fenêtre que si un champ de texte a le curseur.
// Chaque champ, et chaque clic dans un champ, est signalé : pour Windows, la page n'est qu'un seul
// contrôle, et rien d'autre ne dit que le curseur a bougé (une commande vocale effacerait ailleurs).
let champActif = null; // undefined : à signaler de nouveau
function signalerChamp() {
  const a = document.activeElement;
  const c = a && ["text", "search", "textarea"].includes(a.type) && !a.disabled ? a : null;
  if (c !== champActif) {
    champActif = c;
    window.chrome.webview.postMessage({ type: "champ", actif: !!c });
  }
}
document.addEventListener("mousedown", (e) => {
  if (champActif && e.target === champActif) champActif = undefined;
  signalerChamp();
});
document.addEventListener("focusin", signalerChamp);
document.addEventListener("focusout", () => setTimeout(signalerChamp, 0));
// L'autre fenêtre a pu prendre la dictée entre-temps.
window.addEventListener("focus", () => { champActif = undefined; signalerChamp(); });
champQ.addEventListener("input", () => {
  dessiner();
  const p = champQ.value.trim() && document.querySelector("#page .ph p");
  document.getElementById("annonce").textContent = p ? p.textContent : "";
});
// Résultat voisin : du champ au premier, puis de l'un à l'autre.
const champDe = () => (page === "reunions" && !champQ.value.trim() ? document.getElementById("rq") : champQ);
function autreResultat(depuis, bas) {
  const r = [...document.querySelectorAll("#page .res")];
  return depuis === champDe() ? bas && r[0] : r[r.indexOf(depuis) + (bas ? 1 : -1)] || (bas ? null : champDe());
}
document.addEventListener("keydown", (e) => {
  if (FIN || dialogue.open) return;
  const t = e.target.closest("[role=tab]");
  if (t && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
    e.preventDefault();
    const n = ONGLETS.length;
    const [cle] = ONGLETS[(ONGLETS.findIndex(([c]) => c === onglet) + (e.key === "ArrowRight" ? 1 : n - 1)) % n];
    choisirOnglet(cle);
    document.getElementById("t-" + cle).focus();
  } else if ((E && E.systeme === "mac" ? e.metaKey : e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "f") {
    e.preventDefault();
    champQ.focus();
    champQ.select();
  } else if (e.key === "Escape" && champQ.value) {
    champQ.value = "";
    dessiner();
  } else if (e.key === "Escape" && e.target.id === "rq") {
    e.target.value = "";
    chercherReunions("", []);
    dessiner();
  } else if (e.key === "Enter" && e.target === champQ) {
    const r = autreResultat(champQ, true);
    // Sinon WebKit donne la même touche au réglage trouvé, et le bascule.
    if (r && ailleurs()) e.preventDefault();
    if (r) r.click();
  } else if ((e.key === "ArrowDown" || e.key === "ArrowUp") && (e.target === champDe() || e.target.closest(".res"))) {
    e.preventDefault();
    const r = autreResultat(e.target, e.key === "ArrowDown");
    if (r) r.focus();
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
