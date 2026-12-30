"""Prend un nom sur le bus de la session et le garde : nom_dbus.py NOM"""

import sys
import time

import dbus

nom = dbus.SessionBus().request_name(sys.argv[1])
while True:
    time.sleep(1)
