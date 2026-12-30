"""Faux portail RemoteDesktop (org.freedesktop.portal.Desktop), sur le bus de la session. Les touches reçues
sont notées ; avec Mutter, elles sont aussi tapées pour de vrai, par son propre service.

Une commande par ligne sur l'entrée, une réponse JSON par ligne sur la sortie :

  accorder | refuser | attendre   réponse aux prochaines demandes ; « attendre » : la question reste ouverte
  repondre 0|1                    répond à la question ouverte (0 : accordé)
  fermer                          ferme la session, comme depuis le témoin du bureau
  couper N                        ferme la session après N événements de plus
  utilisateur SYMBOLE             une touche de l'utilisateur, qui ne passe pas par le portail (Mutter)
  etat                            questions posées, sessions ouvertes, jeton présenté, touches reçues ; oublie les touches
"""

import json
import sys

import dbus
import dbus.lowlevel
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
nom = dbus.service.BusName("org.freedesktop.portal.Desktop", bus, do_not_queue=True)
CHEMIN = "/org/freedesktop/portal/desktop"
PORTAIL = "org.freedesktop.portal.RemoteDesktop"
MUTTER = "org.gnome.Mutter.RemoteDesktop"
etat = {"questions": 0, "sessions": 0, "jeton": None, "touches": []}
reponse = "accorder"
ouverte = []
sessions = {}
couper = None
donnes = 0
autre = None


def mutter():
    if not bus.name_has_owner(MUTTER):
        return None
    chemin = dbus.Interface(bus.get_object(MUTTER, "/org/gnome/Mutter/RemoteDesktop"), MUTTER).CreateSession()
    s = dbus.Interface(bus.get_object(MUTTER, chemin), MUTTER + ".Session")
    s.Start()
    return s


def chemin(genre, qui, jeton):
    return dbus.ObjectPath(f"{CHEMIN}/{genre}/{qui[1:].replace('.', '_')}/{jeton}")


def signal(c, interface, nom_du_signal, signature, *args):
    m = dbus.lowlevel.SignalMessage(c, interface, nom_du_signal)
    m.append(signature=signature, *args)
    bus.send_message(m)


def repondre(requete, code, resultats):
    """Après le retour de l'appel, comme le vrai."""

    def faire():
        signal(requete, "org.freedesktop.portal.Request", "Response", "ua{sv}", code, resultats)
        return False

    GLib.timeout_add(5, faire)


class Session(dbus.service.Object):
    @dbus.service.method("org.freedesktop.portal.Session", in_signature="", out_signature="")
    def Close(self):
        fermer(self.__dbus_object_path__, dire=False)


def fermer(c, dire=True):
    s = sessions.pop(c, None)
    if s is None:
        return
    if s["mutter"] is not None:
        s["mutter"].Stop()
    s["objet"].remove_from_connection()
    if dire:
        signal(c, "org.freedesktop.portal.Session", "Closed", "a{sv}", dbus.Dictionary({}, signature="sv"))


class Portail(dbus.service.Object):
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, _interface, propriete):
        return dbus.UInt32({"version": 2, "AvailableDeviceTypes": 7}[propriete])

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}")
    def GetAll(self, _interface):
        return {"version": dbus.UInt32(2), "AvailableDeviceTypes": dbus.UInt32(7)}

    @dbus.service.method(PORTAIL, in_signature="a{sv}", out_signature="o", sender_keyword="qui")
    def CreateSession(self, options, qui=None):
        requete = chemin("request", qui, options["handle_token"])
        s = chemin("session", qui, options["session_handle_token"])
        sessions[s] = {"objet": Session(bus, s), "mutter": None, "ouverte": False}
        repondre(requete, 0, dbus.Dictionary({"session_handle": str(s)}, signature="sv"))
        return requete

    @dbus.service.method(PORTAIL, in_signature="oa{sv}", out_signature="o", sender_keyword="qui")
    def SelectDevices(self, session, options, qui=None):
        assert int(options["types"]) == 1, "le clavier seul"
        assert int(options["persist_mode"]) == 2
        etat["jeton"] = str(options["restore_token"]) if "restore_token" in options else None
        requete = chemin("request", qui, options["handle_token"])
        repondre(requete, 0, dbus.Dictionary({}, signature="sv"))
        return requete

    @dbus.service.method(PORTAIL, in_signature="osa{sv}", out_signature="o", sender_keyword="qui")
    def Start(self, session, _parent, options, qui=None):
        requete = chemin("request", qui, options["handle_token"])

        def finir(code):
            global donnes
            r = {}
            if code == 0:
                donnes += 1
                etat["sessions"] += 1
                sessions[session].update(ouverte=True, mutter=mutter())
                r = {"devices": dbus.UInt32(1), "restore_token": f"jeton-{donnes}"}
            repondre(requete, dbus.UInt32(code), dbus.Dictionary(r, signature="sv"))

        # Un jeton valable : aucune question.
        if etat["jeton"] == f"jeton-{donnes}":
            finir(0)
            return requete
        etat["questions"] += 1
        if reponse == "attendre":
            ouverte.append(finir)
        else:
            finir(0 if reponse == "accorder" else 1)
        return requete

    @dbus.service.method(PORTAIL, in_signature="oa{sv}iu", out_signature="")
    def NotifyKeyboardKeysym(self, session, _options, symbole, appui):
        global couper
        s = sessions.get(session)
        if s is None or not s["ouverte"]:
            raise dbus.exceptions.DBusException("Invalid session", name="org.freedesktop.DBus.Error.AccessDenied")
        if couper is not None:
            if couper == 0:
                couper = None
                fermer(session)
                raise dbus.exceptions.DBusException("Invalid session", name="org.freedesktop.DBus.Error.AccessDenied")
            couper -= 1
        etat["touches"].append([int(symbole), int(appui)])
        if s["mutter"] is not None:
            s["mutter"].NotifyKeyboardKeysym(dbus.UInt32(symbole), bool(appui))


portail = Portail(bus, CHEMIN)


def commande(mots):
    global reponse, couper, autre
    if mots[0] in ("accorder", "refuser", "attendre"):
        reponse = mots[0]
    elif mots[0] == "repondre":
        ouverte.pop()(int(mots[1]))
    elif mots[0] == "fermer":
        for c in list(sessions):
            fermer(c)
    elif mots[0] == "couper":
        couper = int(mots[1])
    elif mots[0] == "utilisateur":
        autre = autre or mutter()
        for appui in (True, False):
            autre.NotifyKeyboardKeysym(dbus.UInt32(int(mots[1])), appui)
    elif mots[0] == "etat":
        r = json.dumps(etat)
        etat["touches"] = []
        return r
    else:
        raise ValueError(mots)
    return "true"


def lire(canal, _condition):
    ligne = canal.readline()
    if not ligne:
        boucle.quit()
        return False
    print(commande(ligne.split()), flush=True)
    return True


boucle = GLib.MainLoop()
GLib.io_add_watch(sys.stdin, GLib.PRIORITY_DEFAULT, GLib.IO_IN | GLib.IO_HUP, lire)
print("prêt", flush=True)
boucle.run()
