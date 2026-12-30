"use strict";
// Pages propres à Linux et à macOS, à la place de fenêtres dessinées sous Windows : « Qui parlait ? » et la
// réunion en direct. Chargées avant app.js, dont elles emploient les briques. L'application garde tout,
// même ce qui est en train d'être tapé : une page relancée se redessine entière.

const vueIci = document.documentElement.dataset.vue;
let demande = 0;
const faire = (nom, arg) => {
  demande += 1;
  window.chrome.webview.postMessage({ type: "action", id: demande, nom, arg: arg === undefined ? null : arg });
};
const saisir = (champ, valeur) => window.chrome.webview.postMessage({ type: "saisie", champ, valeur });
const distance = (options, valeur, nom) =>
  el("span", { class: "seg", role: "radiogroup", "aria-labelledby": nom },
    options.map((n) => el("label", {},
      el("input", { type: "radio", name: "distance", value: String(n), checked: n === valeur, onchange: () => faire("distance", n) }), el("span", {}, n ? String(n) : "Auto"))));

/* ---------- qui parlait ? ---------- */
function dessinerNoms(d) {
  const cle = (x) => d.serie + "-" + x;
  // `data-val` : le texte tapé n'est repris de l'application que si elle le change.
  const texte = (quoi, valeur, nom, indice) => champ(nom, indice, 120, { value: valeur, "data-val": valeur, oninput: (e) => saisir(quoi, e.target.value) });
  const personne = (p) => el("div", { class: "qui", "data-cle": cle(p.id) },
    el("div", { class: "ed" }, el("span", { class: "rond q" + p.couleur, "aria-hidden": "true" }), texte("nom:" + p.id, p.nom, "Nom de " + p.label, p.label),
      p.reconnue && el("span", { class: "tag ok" }, "Voix reconnue"),
      p.ecoutable && el("button", { type: "button", class: "btn", "aria-label": "Écouter " + p.label, onclick: () => faire("ecouter", p.id) }, icone("lecture", true), "Écouter")),
    el("p", { class: "dit" }, "A parlé " + p.temps + "." + (p.extrait ? " «\u00a0" + p.extrait + "\u00a0»" : "")),
    p.empreinte
      ? el("label", { class: "chk" }, el("input", { type: "checkbox", checked: p.accord, "data-reel": true, onchange: (e) => saisir("accord:" + p.id, e.target.checked) }),
          el("span", {}, "Reconnaître cette voix la prochaine fois", el("small", {}, "Cochez seulement si la personne a donné son accord.")))
      : el("p", { class: "sp" }, "Trop peu de paroles pour reconnaître cette voix la prochaine fois."));
  dessinerEtape(0, "noms",
    [el("h1", { tabindex: "-1" }, "Qui parlait ?"), el("p", {}, d.resume),
      el("label", { class: "titre" }, el("b", {}, "Titre"), texte("titre", d.titre, "Titre", "Réunion")),
      d.choix.length > 0 && el("div", { class: "distance" }, el("span", { id: "distance" }, "Personnes à distance"), distance(d.choix, d.distance, "distance")),
      d.personnes.length ? d.personnes.map(personne) : el("p", { class: "apres" }, "Aucune autre personne n'a été entendue sur le son de l'ordinateur.")].filter(Boolean),
    [bouton("Valider les noms", () => faire("valider"), "pr")],
    "Le texte est déjà enregistré. Un nom laissé vide reste « Intervenant ».");
  signalerChamp();
}

/* ---------- réunion en direct ---------- */
let R = null; // dernier en-tête reçu
let depart = 0; // début du chronomètre, pauses déduites
const EN_DIRECT = ["enregistrement", "pause"];
const TRACES = {
  pause: ["M9 5v14M15 5v14"],
  stop: ["M7 7h10v10H7z"],
  crayon: ["M4 20l1-4L16.500 4.500l3 3L8 19z"],
  epingle: ["M12 15v6M8 3h8l-1 6 3 3v3H6v-3l3-3z"],
};
const petite = (nom) => {
  if (TRACES[nom]) ICONES[nom] = TRACES[nom];
  return icone(nom, true);
};
const partie = (nom, classe, avant) => {
  let e = document.getElementById(nom);
  if (!e) {
    e = el("div", { id: nom, class: classe });
    document.getElementById(avant).before(e);
  }
  return e;
};
function chrono() {
  const e = document.getElementById("chrono");
  if (!e || !R) return;
  const s = Math.floor((R.tourne ? performance.now() - depart : R.ms) / 1000);
  const deux = (n) => String(n).padStart(2, "0");
  e.textContent = deux(Math.floor(s / 3600)) + ":" + deux(Math.floor(s / 60) % 60) + ":" + deux(s % 60);
}
function dessinerReunion() {
  const direct = EN_DIRECT.includes(R.phase);
  const b = (texte, nom, action, classe) => el("button", { type: "button", class: "btn " + (classe || ""), onclick: () => faire(action), "data-cle": action }, nom && petite(nom), texte);
  const boutons = {
    enregistrement: () => [b("Pause", "pause", "pause"), b("Arrêter", "stop", "arreter", "ar")],
    pause: () => [b("Reprendre", "lecture", "reprendre"), b("Arrêter", "stop", "arreter", "ar")],
    fini: () => [b("Ouvrir le dossier", null, "ouvrir", "pr"), b("Fermer", null, "fermer")],
    echec: () => [b("Fermer", null, "fermer")],
  }[R.phase];
  const temps = direct || R.phase === "fini";
  const epingle = el("button", { type: "button", class: "carre ep", "aria-pressed": String(R.epingle), "aria-label": "Garder au-dessus des autres fenêtres", title: "Garder au-dessus des autres fenêtres", onclick: () => faire("epingler") }, petite("epingle"));
  const haut = partie("haut", "haut", "page");
  const neuf = el("div", {},
    el("div", { class: "t" }, el("h1", { title: R.titre }, R.titre),
      direct && el("button", { type: "button", class: "carre", "aria-label": "Renommer", title: "Renommer", onclick: () => faire("renommer") }, petite("crayon")),
      el("span", { class: "r" }, R.phase === "pause" && "En pause", direct && el("span", { class: "dot " + (R.phase === "pause" ? "w" : "d"), "aria-hidden": "true" }),
        temps && el("span", { class: "mono", id: "chrono" }), !boutons && epingle)),
    boutons && el("div", { class: "b" }, boutons(), epingle));
  haut.replaceChildren(...neuf.childNodes);
  const bande = partie("bande", "bande", "page");
  bande.hidden = !R.bande;
  bande.className = "bande " + (R.phase === "fini" ? "ok" : R.phase === "echec" ? "d" : "");
  bande.textContent = R.bande;
  const bas = document.getElementById("bas");
  bas.hidden = !direct;
  bas.replaceChildren(el("span", { id: "distance" }, "Personnes à distance"), distance([0, 1, 2, 3, 4, 5], R.distance, "distance"));
  attendre();
  chrono();
  suivre();
  dessinerTitre();
}
// Nouveau titre, demandé par le crayon.
function dessinerTitre() {
  const d = document.getElementById("dialogue");
  if (R.renomme == null) {
    if (d.open) d.close();
    return d.replaceChildren();
  }
  if (d.open) return;
  const saisi = champ("Nouveau titre", "Réunion", 120, { value: R.renomme, oninput: (e) => saisir("titre", e.target.value) });
  d.replaceChildren(el("form", { onsubmit: (e) => { e.preventDefault(); faire("titre", saisi.value); } },
    el("h1", { id: "dt" }, "Renommer la réunion"), el("div", { class: "addw" }, saisi),
    el("div", { class: "bt" }, bouton("Annuler", () => faire("annuler_titre")), el("button", { class: "btn pr" }, "Enregistrer"))));
  d.showModal();
  saisi.focus();
  saisi.select();
}
const rouleau = document.getElementById("page");
let suivi = true; // la page montre la dernière phrase
let ecrit = 0; // lignes affichées
function ligneReunion(l) {
  if (l.genre === "phrase") return el("div", { class: "dire" }, el("p", {}, el("span", { class: "mono" }, l.heure), el("b", { class: "q" + l.couleur }, l.qui)), el("p", {}, l.texte));
  if (l.genre === "pause") return el("div", { class: "coupure" }, l.texte);
  return el("div", { class: "avis" }, l.texte);
}
function attendre() {
  const a = document.getElementById("attend");
  if (ecrit === 0 && EN_DIRECT.includes(R.phase)) {
    if (!a) rouleau.replaceChildren(el("p", { id: "attend", class: "attend" }, "Le texte apparaîtra ici dès les premières phrases. «\u00a0Moi\u00a0» : votre micro. Les autres personnes : le son de l'ordinateur."));
  } else if (a) a.remove();
}
const enBas = () => rouleau.scrollHeight - rouleau.scrollTop - rouleau.clientHeight < 8;
function suivre() {
  if (suivi) rouleau.scrollTop = rouleau.scrollHeight;
  const f = partie("fil", "fil", "bas");
  f.replaceChildren(...(suivi ? [] : [bouton(EN_DIRECT.includes(R.phase) ? "Revenir au direct" : "Aller à la fin", () => { suivi = true; suivre(); }, "pr")]));
}
function ecrire(i, l) {
  const e = document.getElementById("attend");
  if (e) e.remove();
  if (i < ecrit) rouleau.children[i].replaceWith(ligneReunion(l));
  else {
    rouleau.append(ligneReunion(l));
    ecrit += 1;
  }
}
if (vueIci === "reunion") {
  rouleau.addEventListener("scroll", () => {
    const bas = enBas();
    if (bas !== suivi) {
      suivi = bas;
      if (R) suivre();
    }
  });
  window.addEventListener("resize", () => { if (R) suivre(); });
  setInterval(chrono, 500);
}

/* ---------- messages et clavier ---------- */
window.autreVue = {
  recevoir(m) {
    if (m.type === "theme") document.documentElement.dataset.theme = m.sombre ? "sombre" : "clair";
    else if (m.type === "noms") dessinerNoms(m);
    else if (m.type === "reunion") {
      R = m;
      depart = performance.now() - m.ms;
      dessinerReunion();
    } else if (m.type === "lignes") {
      rouleau.replaceChildren();
      ecrit = 0;
      m.lignes.forEach((l, i) => ecrire(i, l));
      if (R) attendre(), suivre();
    } else if (m.type === "ligne") {
      ecrire(m.i, m.ligne);
      if (R) suivre();
    }
    return true;
  },
};
document.addEventListener("keydown", (e) => {
  if (e.isComposing) return;
  if (vueIci === "noms") {
    // Comme sous Windows : Entrée valide, Échap en reste là. Dans les deux cas, rien n'est perdu.
    if (e.key === "Escape") faire("fermer");
    else if (e.key === "Enter" && e.target.nodeName === "INPUT") faire("valider");
  } else if (e.key === "Escape" && R && R.renomme != null) {
    e.preventDefault();
    faire("annuler_titre");
  }
});
