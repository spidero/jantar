#!/usr/bin/env python3
"""Build the plugin catalog from a checkout of spidero/jantar-plugins.

    tools/plugin-index.py SRC OUT [--key KEYID]

Every plugins/<name>/ in SRC (plugin.lua, plugin.toml, optional screenshot.png and
other files) is copied to OUT/<name>/<version>/; OUT/index.json lists them with their
SHA-256 sums. With --key, OUT/index.json.sig is its detached signature, made by gpg with
that key from the current keyring (GNUPGHOME): Jantar checks it with gpgv against
/usr/share/jantar/jantar.gpg before it trusts anything in the index.

A plugin that breaks the rules stops the build (better no update than a broken one).
"""

import argparse
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

NAME = re.compile(r"^[A-Za-z0-9_-]{1,64}$")
VERSION = re.compile(r"^[A-Za-z0-9][A-Za-z0-9.+-]{0,31}$")
FILE = re.compile(r"^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$")
MAX_FILE = 1 << 20
MAX_FILES = 16
PLACES = {"panel", "desktop", "screensaver", "amber"}
# The groups lists show plugins under (jantar-config's Category).
CATEGORIES = {"remote", "system", "information", "tools", "media", "fun", "images", "documents", "other"}
MAX_COLUMN_WIDTH = 40


def fail(msg):
    sys.exit(f"plugin-index: {msg}")


def texts(value, where):
    if value is None:
        return {}
    if isinstance(value, str):
        return {"en": value}
    if not isinstance(value, dict) or not all(isinstance(v, str) for v in value.values()):
        fail(f"{where}: must be a text or a table of texts")
    return value


def amber_fields(name, m, for_amber):
    """amber's keys (match, columns, preview, details), checked as Jantar's manifest does."""
    matches = m.get("match", [])
    columns = m.get("columns", [])
    preview = m.get("preview", False)
    details = m.get("details", False)
    if not isinstance(matches, list) or not all(isinstance(x, str) and x for x in matches):
        fail(f"{name}: match is a list of MIME types and name masks")
    if not isinstance(preview, bool):
        fail(f"{name}: preview is true or false")
    if not isinstance(details, bool):
        fail(f"{name}: details is true or false")
    if not isinstance(columns, list) or not all(isinstance(c, dict) for c in columns):
        fail(f"{name}: columns is a list of [[columns]] tables")
    out = []
    for c in columns:
        cid = c.get("id")
        if not isinstance(cid, str) or not NAME.match(cid):
            fail(f"{name}: a column's id has only letters, digits, '-' and '_'")
        if any(o["id"] == cid for o in out):
            fail(f"{name}: column {cid} twice")
        width = c.get("width", 10)
        if not isinstance(width, int) or isinstance(width, bool) or not 1 <= width <= MAX_COLUMN_WIDTH:
            fail(f"{name}: column {cid}: width from 1 to {MAX_COLUMN_WIDTH}")
        out.append({"id": cid, "title": texts(c.get("title"), f"{name}: column {cid}: title"), "width": width})
    if (matches or out or preview or details) and not for_amber:
        fail(f"{name}: match, columns, preview and details are for amber: \"amber\" in places")
    if for_amber and not (out or preview or details):
        fail(f"{name}: a plugin for amber adds columns, a preview or details")
    if not for_amber:
        return {}
    fields = {"match": matches, "columns": out}
    if preview:
        fields["preview"] = True
    if details:
        fields["details"] = True
    return fields


def plugin(d):
    name = d.name
    if not NAME.match(name):
        fail(f"{name}: a plugin's name has only letters, digits, '-' and '_'")
    try:
        m = tomllib.loads((d / "plugin.toml").read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as e:
        fail(f"{name}/plugin.toml: {e}")
    version = m.get("version", "")
    if not isinstance(version, str) or not VERSION.match(version):
        fail(f"{name}: plugin.toml needs a version (like \"1.0.0\")")
    title = texts(m.get("title"), f"{name}: title")
    if "en" not in title:
        fail(f"{name}: plugin.toml needs an English title (title.en)")
    places = m.get("places", ["panel"])
    if not isinstance(places, list) or not places or not set(places) <= PLACES:
        fail(f"{name}: places must be \"panel\", \"desktop\", \"screensaver\" and/or \"amber\"")
    multiple = m.get("multiple", False)
    if not isinstance(multiple, bool):
        fail(f"{name}: multiple is true or false")
    if multiple and "desktop" not in places:
        fail(f"{name}: multiple needs \"desktop\" in places")
    amber = amber_fields(name, m, "amber" in places)
    category = m.get("category", "other")
    if category not in CATEGORIES:
        fail(f"{name}: category is one of " + ", ".join(sorted(CATEGORIES)))
    requires = m.get("requires", [])
    if not isinstance(requires, list) or not all(isinstance(r, str) and FILE.match(r) for r in requires):
        fail(f"{name}: requires is a list of program names")
    files = []
    for f in sorted(d.iterdir()):
        if f.name.startswith("."):
            continue
        if not f.is_file() or f.is_symlink() or not FILE.match(f.name):
            fail(f"{name}/{f.name}: only plain files with simple names")
        data = f.read_bytes()
        if len(data) > MAX_FILE:
            fail(f"{name}/{f.name}: larger than {MAX_FILE} bytes")
        files.append({"path": f.name, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data)})
    paths = {f["path"] for f in files}
    if not {"plugin.lua", "plugin.toml"} <= paths:
        fail(f"{name}: needs plugin.lua and plugin.toml")
    if len(files) > MAX_FILES:
        fail(f"{name}: more than {MAX_FILES} files")
    entry = {
        "name": name,
        "version": version,
        "title": title,
        "description": texts(m.get("description"), f"{name}: description"),
        "author": str(m.get("author", "")),
        "license": str(m.get("license", "")),
        # Jantar before 0.16 cannot read a plugin.toml with "screensaver": the index gives such
        # a plugin that place alone, so its lists leave the plugin out.
        "places": ["screensaver"] if "screensaver" in places else places,
        "category": category,
        "requires": requires,
        "files": files,
    }
    if multiple:
        entry["multiple"] = True
    entry.update(amber)
    if isinstance(m.get("icon"), str):
        entry["icon"] = m["icon"]
    return entry


def main():
    ap = argparse.ArgumentParser(description="Build the Jantar plugin catalog.")
    ap.add_argument("src", type=Path, help="a checkout of jantar-plugins")
    ap.add_argument("out", type=Path, help="the catalog's directory (<site>/plugins)")
    ap.add_argument("--key", help="sign index.json with this gpg key")
    a = ap.parse_args()
    root = a.src / "plugins"
    if not root.is_dir():
        fail(f"{root}: no such directory")
    entries = [plugin(d) for d in sorted(root.iterdir()) if d.is_dir() and not d.name.startswith(".")]
    a.out.mkdir(parents=True, exist_ok=True)
    for e in entries:
        dest = a.out / e["name"] / e["version"]
        dest.mkdir(parents=True, exist_ok=True)
        for f in e["files"]:
            shutil.copyfile(root / e["name"] / f["path"], dest / f["path"])
    index = a.out / "index.json"
    index.write_text(
        json.dumps({"format": 1, "plugins": entries}, ensure_ascii=False, indent=1) + "\n",
        encoding="utf-8",
    )
    if a.key:
        subprocess.run(
            ["gpg", "--batch", "--yes", "--local-user", a.key, "--detach-sign", "-o", f"{index}.sig", str(index)],
            check=True,
        )
    print(f"plugin-index: {len(entries)} plugins in {a.out}")


if __name__ == "__main__":
    main()
