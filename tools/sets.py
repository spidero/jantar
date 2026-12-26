#!/usr/bin/env python3
"""The sets of programs (dist/sets/*.toml), for packaging and for the live image.

  tools/sets.py ids                    the sets, in their order
  tools/sets.py control ID VERSION     the control file of the package jantar-metapackage-ID
  tools/sets.py js                     the sets as a QML script, for the installer's page
  tools/sets.py check                  check the descriptions (also run by the others)
"""
import json
import pathlib
import re
import sys
import tomllib

DIR = pathlib.Path(__file__).resolve().parent.parent / "dist/sets"
LANGS = {"en", "pl", "de", "es", "fr", "lt", "lv", "et", "nb"}
KEYS = {"order": int, "icon": str, "packages": list, "l10n": list, "download": int, "disk": int,
        "name": dict, "description": dict}
OPTIONAL = {"components": list, "i386": bool}


def load():
    sets = {}
    for path in DIR.glob("*.toml"):
        text = path.read_text()
        data = tomllib.loads(text)
        where = path.name

        def need(ok, what):
            if not ok:
                sys.exit(f"{where}: {what}")

        need(re.fullmatch("[a-z0-9]+", path.stem), "a set's name is lower case letters and digits")
        need(path.stem != "installer", "jantar-metapackage-installer is the program, not a set")
        for key, kind in KEYS.items():
            need(type(data.get(key)) is kind, f"{key}: missing or not {kind.__name__}")
        for key, value in data.items():
            kind = KEYS.get(key) or OPTIONAL.get(key)
            need(kind, f"{key}: unknown key")
            need(type(value) is kind, f"{key}: not {kind.__name__}")
            # The shell script (dist/sets/jantar-metapackage-installer) reads the file line by line.
            need(re.search(rf"^{key} = .*[^\[,{{]$", text, re.M), f"{key}: must be on one line")
        for key in ("name", "description"):
            need(set(data[key]) == LANGS, f"{key}: languages must be {sorted(LANGS)}")
        for package in data["packages"]:
            need(re.fullmatch("[a-z0-9][a-z0-9.+-]+", package), f"bad package name: {package}")
        for pattern in data["l10n"]:
            need(re.fullmatch("[a-z0-9][a-z0-9.+-]+-@", pattern), f"bad translation pattern: {pattern}")
        need(data["packages"], "no packages")
        need(set(data.get("components", [])) <= {"contrib", "non-free"}, "components: contrib, non-free")
        sets[path.stem] = data
    # The installer passes the names on, in the language it speaks.
    owner = {}
    for name, data in sets.items():
        for text in data["name"].values():
            if "," in text or owner.setdefault(text, name) != name:
                sys.exit(f"{name}: the name {text!r} has a comma or is another set's too")
    listed = set(re.findall(r"share/jantar/sets/(\w+)\.toml", (DIR.parent / "layout-sets.txt").read_text()))
    if listed != set(sets):
        sys.exit(f"dist/layout-sets.txt lists {sorted(listed)}, dist/sets has {sorted(sets)}")
    return dict(sorted(sets.items(), key=lambda item: item[1]["order"]))


def control(name, data, version):
    # Recommends, not Depends: a program can be removed, or be missing in some system,
    # without taking the whole set with it.
    return f"""Package: jantar-metapackage-{name}
Version: {version}
Architecture: all
Maintainer: Piotr Skwarna <piotr@skwarna.eu>
Depends: jantar-metapackage-installer (= {version})
Recommends: {", ".join(data["packages"])}
Section: misc
Priority: optional
Homepage: https://github.com/spidero/jantar
Description: set of programs for Jantar: {data["name"]["en"].lower()}
 {data["description"]["en"]}.
 .
 This package is empty: it only brings the programs in. The command "sudo
 jantar-metapackage-installer install {name}" adds the programs' translations too.
"""


def main(args):
    sets = load()
    match args:
        case ["ids"]:
            print("\n".join(sets))
        case ["control", name, version] if name in sets:
            print(control(name, sets[name], version), end="")
        case ["js"]:
            keys = ("download", "disk", "name", "description")
            data = [{"id": name} | {key: value[key] for key in keys} for name, value in sets.items()]
            print("// Made by tools/sets.py from dist/sets.\n.pragma library\nvar sets = "
                  + json.dumps(data, ensure_ascii=False, indent=1) + ";")
        case ["check"]:
            print(f"{len(sets)} sets")
        case _:
            sys.exit(__doc__)


main(sys.argv[1:])
