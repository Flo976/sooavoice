"""Faux économiseur d'écran de Cinnamon, sur le bus de la session, actif au départ. « true » ou « false » sur
l'entrée le change."""

import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
NOM = "org.cinnamon.ScreenSaver"
bus = dbus.SessionBus()
nom = dbus.service.BusName(NOM, bus)
actif = [True]


class Economiseur(dbus.service.Object):
    @dbus.service.method(NOM, out_signature="b")
    def GetActive(self):
        return actif[0]

    @dbus.service.signal(NOM, signature="b")
    def ActiveChanged(self, valeur):
        pass


economiseur = Economiseur(bus, "/org/cinnamon/ScreenSaver")


def lire(canal, _condition):
    mot = canal.readline().strip()
    if not mot:
        boucle.quit()
        return False
    actif[0] = mot == "true"
    economiseur.ActiveChanged(actif[0])
    return True


boucle = GLib.MainLoop()
GLib.io_add_watch(sys.stdin, GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, lire)
print("prêt", flush=True)
boucle.run()
