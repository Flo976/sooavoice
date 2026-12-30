"""Faux logind, sur le bus donné par DBUS_SYSTEM_BUS_ADDRESS. Commandes sur l'entrée :

  verrou 0|1    LockedHint          active 0|1    Active
  muet S        ne répond à la prochaine lecture qu'après S secondes ; écrit « muet »
  arret         PrepareForShutdown, puis attend que la demande de délai soit levée et l'écrit
"""

import os
import select
import sys
import time

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
nom = dbus.service.BusName("org.freedesktop.login1", bus)
SESSION = "org.freedesktop.login1.Session"
GESTION = "org.freedesktop.login1.Manager"
CHEMIN = "/org/freedesktop/login1/session/_37"
etat = {"LockedHint": len(sys.argv) > 1, "Active": True, "Id": "7"}
delais = []
muet = []


class Session(dbus.service.Object):
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, _interface, propriete):
        if muet:
            time.sleep(muet.pop())
        return etat[propriete]

    @dbus.service.signal("org.freedesktop.DBus.Properties", signature="sa{sv}as")
    def PropertiesChanged(self, interface, changees, perimees):
        pass


class Gestion(dbus.service.Object):
    @dbus.service.method(GESTION, in_signature="u", out_signature="o")
    def GetSessionByPID(self, _pid):
        return dbus.ObjectPath(CHEMIN)

    @dbus.service.method(GESTION, in_signature="ssss", out_signature="h")
    def Inhibit(self, quoi, _qui, _pourquoi, mode):
        assert (quoi, mode) == ("shutdown", "delay")
        lecture, ecriture = os.pipe()
        delais.append(lecture)
        remis = dbus.types.UnixFd(ecriture)
        os.close(ecriture)
        return remis

    @dbus.service.signal(GESTION, signature="b")
    def PrepareForShutdown(self, debut):
        pass


session = Session(bus, CHEMIN)
gestion = Gestion(bus, "/org/freedesktop/login1")


def lire(canal, _condition):
    mots = canal.readline().split()
    if not mots:
        boucle.quit()
        return False
    if mots[0] == "arret":
        gestion.PrepareForShutdown(True)
        # Le tube se ferme quand le programme a fini.
        pret, _, _ = select.select(delais[:1], [], [], 5)
        print("levé" if pret else "gardé", flush=True)
        return True
    if mots[0] == "muet":
        muet.append(float(mots[1]))
        print("muet", flush=True)
        return True
    propriete = {"verrou": "LockedHint", "active": "Active"}[mots[0]]
    etat[propriete] = mots[1] == "1"
    session.PropertiesChanged(SESSION, {propriete: etat[propriete]}, [])
    return True


boucle = GLib.MainLoop()
GLib.io_add_watch(sys.stdin, GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, lire)
print("prêt", flush=True)
boucle.run()
