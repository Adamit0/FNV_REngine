r"""Contrôle de bout en bout des sauvegardes sur des données entièrement fictives.

    python controle_echanges.py .\fnv_rengine.exe
    python3 controle_echanges.py ./fnv_rengine --second ./fnv_rengine.exe --wine wine

Utilise controle_partie.py, controle_archives.py, un affichage et Vulkan ou DX12.
Les seuls fichiers de travail sont dans un nouveau dossier temporaire.
Aucune sauvegarde, donnée originale ou installation du jeu n'est nécessaire.
"""
import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

from controle_partie import group, prepare, record, sub


QUARTZ = 0xB44
OTHER = 0xC00


def sample_v48():
    """Même structure minimale que la fixture de PainDe0Mie, src/saves/fos.rs à e0f3e60."""
    def u32(*vals):
        return struct.pack("<" + "I" * len(vals), *vals)

    def field(n):
        return u32(n) + b"|"

    def decimal(value):
        return struct.pack("<f", value) + b"|"

    def text(s):
        encoded = s.encode("cp1252")
        return struct.pack("<H", len(encoded)) + b"|" + encoded + b"|"

    name = text("É")
    head = field(48) + bytes(64) + b"|" + field(1) + field(1) + field(5)
    head += name + text("") + field(1) + text("X") + text("001.02.03")
    plugins = b"\x01|" + text("FalloutNV.esm")
    start = b"FO3SAVEGAME" + u32(len(head)) + head + bytes(3) + b"\x1b"
    start += u32(len(plugins)) + plugins

    place = b"\0\0\x01|"
    position = field(0) + place + field(0) * 2 + place + bytes(12) + b"|"
    clock = b"\x08|\0\0\x02|" + decimal(12) + b"\0\0\x03|" + decimal(1.5)
    globals_block = u32(1, len(position)) + position + u32(3, len(clock)) + clock
    stats = bytes([5]) * 7 + b"|" + name
    actor = b"\0\0\x04" + u32(0) + bytes([10, 1, len(stats)]) + stats
    body = b"\0\0\x01" + bytes(24) + b"|" + field(0) * 232
    body += b"\0|" + decimal(1) + b"\0|\0|"
    player = b"\0\0\x05" + u32(2) + b"\x41\x01" + struct.pack("<H", len(body)) + body
    ids = u32(5, 0xDA726, 0x38, 0x39, 7, 0x14)
    footer = u32(5, 0) + b"|"

    globals_at = len(start) + 100
    forms_at = globals_at + len(globals_block)
    refs_at = forms_at + len(actor) + len(player)
    offsets = u32(refs_at, refs_at + len(ids), globals_at, forms_at, refs_at, 2, 0, 2)
    return start + offsets.ljust(100, b"\0") + globals_block + actor + player + ids + footer


def setup(folder):
    prepare(folder)
    master = folder / "Data" / "FalloutNV.esm"
    original = master.read_bytes()
    cells = original[original.index(b"GRUP", 4):]
    world = record(b"WRLD", 0x801, sub(b"EDID", b"WastelandNV\0"))

    def item(form_id, name):
        label = name.encode("ascii") + b"\0"
        data = sub(b"EDID", label) + sub(b"FULL", label) + sub(b"DATA", struct.pack("<if", 1, 1.25))
        return record(b"MISC", form_id, data)

    items = item(QUARTZ, "QuartzTest")
    items += b"".join(item(OTHER + i, "Pierre%02d" % i) for i in range(64))
    master.write_bytes(group(0, int.from_bytes(b"WRLD", "little"), world + cells)
                       + group(0, int.from_bytes(b"MISC", "little"), items))
    (folder / "original.fos").write_bytes(sample_v48())


def state(path):
    blob = path.read_bytes()
    assert blob.startswith(b"RENGSV01")
    cursor, blocks = 8, []
    for _ in range(4):
        n, = struct.unpack_from("<I", blob, cursor)
        blocks.append(blob[cursor + 4:cursor + 4 + n])
        cursor += 4 + n
    assert cursor == len(blob) and len(blocks[1]) == 384 * 216 * 3
    data = json.loads(zlib.decompress(blocks[2]))
    info = json.loads(blocks[0])
    assert info["name"] == data["character"]["name"] == "É"
    assert data["world"] == "WastelandNV" and data["cell"] == 0
    assert data["character"]["special"] == [5] * 7
    return data, zlib.decompress(blocks[3]) if blocks[3] else None


def check_position(a, b):
    for k in ("hour", "feet", "day", "cell"):
        assert a[k] == b[k], (k, a[k], b[k])
    for k in ("yaw", "pitch"):
        assert abs((a[k] - b[k] + 180) % 360 - 180) < 0.001
    for k in ("special", "level", "name"):
        assert a["character"][k] == b["character"][k]
    for k in ("karma", "xp"):
        assert a["machine"]["player"][k] == b["machine"]["player"][k]


def run_sequence(root, programs, wine=None):
    setup(root)
    original = (root / "original.fos").read_bytes()
    round_number = 0

    def run(slot, source, target, commands=(), *, template=None, refused=False):
        nonlocal round_number
        round_number += 1
        exe = programs[slot]
        cmd = [str(exe)]
        if wine and exe.suffix.lower() == ".exe":
            cmd.insert(0, wine)
        cmd.extend(["--data", ".", "--save-dir", "Saves", "--radius", "1", "--cell", "0", "0",
                    "--size", "640", "360", "--load", source])
        for command in commands:
            cmd.extend(["--commande", command])
        if template:
            cmd.extend(["--fos-template", template])
        cmd.extend(["--export-fos" if target.endswith(".fos") else "--save-as", target])
        destination = root / target
        assert destination.exists() == refused
        before = destination.read_bytes() if refused else None
        print(f"{round_number:02}. {exe.name}   {source} -> {target}", flush=True)
        result = subprocess.run(cmd, cwd=root, capture_output=True, timeout=120)
        log = (result.stdout + b"\n" + result.stderr).decode("utf-8", errors="replace")
        if result.returncode != int(refused) or "Chargement de la carte impossible" in log:
            raise AssertionError(f"Code {result.returncode}\n{log[-1800:]}")
        assert (root / "original.fos").read_bytes() == original
        assert not list(root.rglob(".rengine-*.tmp"))
        if refused:
            assert destination.read_bytes() == before and target in log
        elif target.endswith(".fos"):
            payload = destination.read_bytes()
            assert payload.startswith(b"FO3SAVEGAME") and payload.endswith(original[-9:])
        else:
            snapshot, embedded = state(destination)
            if source.endswith(".fos"):
                assert embedded == (root / source).read_bytes()
            return snapshot

    def check_items(save, expected):
        bag = save["machine"]["player"]["inventory"]
        wanted = {str(key): count for key, count in expected.items()}
        assert bag == wanted, (bag, wanted)

    a = run(0, "original.fos", "initial.reng",
            ["time 18.25", "tp 512 812 1080", "look 33 -15", "additem QuartzTest 21"])
    check_items(a, {QUARTZ: 21})
    assert a["hour"] == 18.25 and a["feet"] == [512, 812, 1080]
    run(1, "initial.reng", "premier.fos")
    b = run(0, "premier.fos", "retour.reng")
    check_position(a, b)
    check_items(b, {QUARTZ: 21})
    c = run(1, "retour.reng", "maj.reng", ["additem QuartzTest 9", "time 7.75"])
    run(0, "maj.reng", "second.fos")
    d = run(1, "second.fos", "final.reng")
    check_position(c, d)
    check_items(d, {QUARTZ: 30})
    assert d["hour"] == 7.75
    print("Deux allers-retours validés. 21 puis 30 unités, caméra, position et heures conservées.", flush=True)

    run(0, "maj.reng", "original.fos", refused=True)
    run(1, "final.reng", "initial.reng", refused=True)
    print("Les fichiers FOS et REngine existants sont restés intacts.", flush=True)

    # Passer le seuil de 64 piles dans les deux sens. La largeur du compteur change.
    items = {OTHER + i: i + 1 for i in range(64)}
    commands = [f"additem Pierre{i:02} {i + 1}" for i in range(64)]
    run(0, "final.reng", "grand.fos", commands)
    large = run(1, "grand.fos", "grand.reng")
    check_items(large, {**items, QUARTZ: 30})
    check_position(d, large)
    config = ["additem Pierre00 -1", "additem Pierre01 -2", "additem QuartzTest -6"]
    run(1, "grand.reng", "petit.fos", config)
    small = run(0, "petit.fos", "petit.reng")
    check_items(small, {QUARTZ: 24, **{k: n for k, n in items.items() if n > 2}})
    check_position(large, small)
    print("Passage de 1 à 65 puis 63 piles vérifié.", flush=True)

    # En mode modèle explicite, les piles du modèle absentes du sac restent présentes.
    run(0, "petit.reng", "modele.fos", template="grand.fos")
    merged = run(1, "modele.fos", "modele.reng")
    check_items(merged, {**items, QUARTZ: 24})
    check_position(small, merged)
    print("Modèle explicite validé. Les deux piles propres au modèle sont conservées.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("programme", type=Path)
    parser.add_argument("--second", type=Path, help="Autre compilation à alterner avec la première")
    parser.add_argument("--wine", help="Commande de lancement des exécutables .exe sous Linux")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Exécutez le test avec les assertions Python actives.")
    programs = [p.resolve(strict=True) for p in (args.programme, args.second or args.programme)]
    if os.name != "nt" and any(p.suffix.lower() == ".exe" for p in programs) and not args.wine:
        parser.error("Utilisez --wine pour exécuter une compilation Windows sur ce système.")
    with tempfile.TemporaryDirectory(prefix="rengine-v48-") as folder:
        run_sequence(Path(folder), programs, args.wine)
    print("Les 14 contrôles de lecture et d’écriture ont réussi.")


if __name__ == "__main__":
    main()
