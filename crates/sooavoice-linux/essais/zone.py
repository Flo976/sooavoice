"""Fenêtre GTK des essais : une zone de texte et un champ de mot de passe.

  zone.py CLASSE TITRE

Une commande par ligne sur l'entrée, une réponse JSON par ligne sur la sortie, donnée une fois les
événements déjà reçus traités.
"""

import ctypes
import json
import sys
import time

import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GdkPixbuf, GLib, Gtk  # noqa: E402

if not sys.argv[1]:
    # Fenêtre inconnue : ni classe, ni nom de processus.
    ctypes.CDLL(None).prctl(15, b"", 0, 0, 0)
GLib.set_prgname(sys.argv[1].lower())
Gdk.set_program_class(sys.argv[1])

fenetre = Gtk.Window(title=sys.argv[2])
fenetre.set_default_size(500, 300)
texte, mdp = Gtk.TextView(), Gtk.Entry()
mdp.set_visibility(False)
# La tabulation doit entrer dans le texte, et rien ne doit être ajouté par GTK.
texte.set_accepts_tab(True)
bouton = Gtk.Button(label="Bouton")
boite = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
boite.pack_start(texte, True, True, 0)
boite.pack_start(mdp, False, False, 0)
boite.pack_start(bouton, False, False, 0)
fenetre.add(boite)
fenetre.connect("destroy", Gtk.main_quit)
menu = Gtk.Menu()
menu.append(Gtk.MenuItem(label="Une entrée"))
menu.show_all()
tampon = texte.get_buffer()


# Un logiciel de dessin : sa forme propre, et des conversions.
dessin = Gtk.Invisible()
dessin.connect("selection-get", lambda _w, d, _info, _t: d.set(d.get_target(), 8, b"<svg/>" if "svg" in d.get_target().name() else d.get_target().name().encode()))


def contenu():
    return tampon.get_text(tampon.get_start_iter(), tampon.get_end_iter(), True)


def commande(nom, arg):
    presse = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
    if nom == "texte":
        return contenu()
    if nom == "mdp":
        return mdp.get_text()
    if nom == "mettre":
        tampon.set_text(arg)
    elif nom == "focus":
        {"texte": texte, "mdp": mdp, "bouton": bouton}[arg].grab_focus()
    elif nom == "avant":
        fenetre.present_with_time(Gdk.CURRENT_TIME)
    elif nom == "curseur":
        tampon.place_cursor(tampon.get_iter_at_offset(int(arg)))
    elif nom == "surligner":
        a, b = arg.split()
        tampon.select_range(tampon.get_iter_at_offset(int(b)), tampon.get_iter_at_offset(int(a)))
    elif nom == "copier":
        presse.set_text(arg, -1)
    elif nom == "lire-dans":
        # Un gestionnaire de presse-papiers qui lit après un délai, sans rien coller.
        GLib.timeout_add(int(arg), lambda: presse.request_text(lambda *_: None))
    elif nom == "copier-image":
        image = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 40, 30)
        image.fill(0x12345600)
        presse.set_image(image)
    elif nom == "image":
        image = presse.wait_for_image()
        return None if image is None else [image.get_width(), image.get_height(), image.get_pixels()[:3].hex()]
    elif nom == "copier-dessin":
        for forme in ("image/bmp", "image/x-inkscape-svg", "image/png"):
            Gtk.selection_add_target(dessin, Gdk.SELECTION_CLIPBOARD, Gdk.Atom.intern(forme, False), 0)
        assert Gtk.selection_owner_set(dessin, Gdk.SELECTION_CLIPBOARD, Gdk.CURRENT_TIME)
    elif nom == "forme":
        lu = presse.wait_for_contents(Gdk.Atom.intern(arg, False))
        return None if lu is None or lu.get_length() < 0 else lu.get_data().decode()
    elif nom == "coller":
        return presse.wait_for_text()
    elif nom == "menu":
        menu.popup_at_widget(texte, Gdk.Gravity.CENTER, Gdk.Gravity.CENTER, None)
    elif nom == "fermer-menu":
        menu.popdown()
    elif nom == "dormir":
        # La réponse part avant : l'application est occupée pendant ce temps.
        GLib.timeout_add(20, lambda: time.sleep(float(arg)) and False)
    else:
        raise ValueError(nom)
    return True


def lire(canal, _condition):
    ligne = canal.readline()
    if not ligne:
        Gtk.main_quit()
        return False
    nom, arg = json.loads(ligne)

    def repondre():
        print(json.dumps(commande(nom, arg)), flush=True)
        return False

    GLib.idle_add(repondre, priority=GLib.PRIORITY_LOW)
    return True


GLib.io_add_watch(sys.stdin, GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, lire)
fenetre.show_all()
texte.grab_focus()
Gtk.main()
