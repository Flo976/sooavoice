"""Icônes PNG tirées de res/sooavoice.ico : icones.py FICHIER.ico DOSSIER (écrit 16.png … 256.png)."""
import pathlib, struct, sys, zlib


def png(cote, lignes):
    def bloc(nom, d):
        return struct.pack(">I", len(d)) + nom + d + struct.pack(">I", zlib.crc32(nom + d))
    brut = b"".join(b"\0" + l for l in lignes)
    return b"\x89PNG\r\n\x1a\n" + bloc(b"IHDR", struct.pack(">IIBBBBB", cote, cote, 8, 6, 0, 0, 0)) + bloc(b"IDAT", zlib.compress(brut, 9)) + bloc(b"IEND", b"")


ico = pathlib.Path(sys.argv[1]).read_bytes()
sortie = pathlib.Path(sys.argv[2])
sortie.mkdir(parents=True, exist_ok=True)
for i in range(struct.unpack_from("<H", ico, 4)[0]):
    _, debut = struct.unpack_from("<II", ico, 6 + 16 * i + 8)
    entete, cote, _, _, bits, compression = struct.unpack_from("<IiiHHI", ico, debut)
    assert (entete, bits, compression) == (40, 32, 0), "image inattendue dans le .ico"
    lignes = []
    for y in range(cote):  # rangées de bas en haut, en bleu, vert, rouge, transparence
        l = bytearray(ico[debut + 40 + 4 * cote * (cote - 1 - y):][:4 * cote])
        l[0::4], l[2::4] = l[2::4], l[0::4]
        lignes.append(bytes(l))
    (sortie / f"{cote}.png").write_bytes(png(cote, lignes))
