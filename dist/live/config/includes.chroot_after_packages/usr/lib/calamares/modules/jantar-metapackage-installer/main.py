#!/usr/bin/env python3
"""Install the chosen sets of programs in the new system (dist/sets).

The system is complete without them, so nothing here stops the installation: a set that
cannot be downloaded or does not fit on the disk stays in the program's list of pending
sets, and the new system offers it at login.
"""
import os
import pathlib
import tomllib

import libcalamares

SETS = "/usr/share/jantar/sets"

TITLE = {
    "en": "Installing the chosen programs",
    "pl": "Instalowanie wybranych programów",
    "de": "Die gewählten Programme werden installiert",
    "es": "Instalando los programas elegidos",
    "fr": "Installation des programmes choisis",
    "lt": "Diegiamos pasirinktos programos",
    "lv": "Instalē izvēlētās programmas",
    "et": "Valitud programmide paigaldamine",
    "nb": "Installerer de valgte programmene",
}
DOWNLOAD = {
    "en": "downloading", "pl": "pobieranie", "de": "Herunterladen", "es": "descargando",
    "fr": "téléchargement", "lt": "atsiunčiama", "lv": "lejupielādē", "et": "allalaadimine",
    "nb": "laster ned",
}

status = ""


def text(strings):
    conf = libcalamares.globalstorage.value("localeConf") or {}
    return strings.get(conf.get("LANG", "en")[:2], strings["en"])


def pretty_name():
    return text(TITLE)


def pretty_status_message():
    return f"{pretty_name()}: {status}" if status else pretty_name()


class Progress:
    """Follows the output of jantar-metapackage-installer install --installer."""

    def __init__(self, count):
        self.count = count
        self.done = -1
        self.last = ""

    def __call__(self, line):
        global status
        line = line.rstrip()
        kind, _, rest = line.partition(":")
        if line.startswith("== jantar-metapackage-"):
            self.done += 1
            self.last = line.removeprefix("== jantar-metapackage-")
            status, part = self.last, 0.0
        elif kind in ("dlstatus", "pmstatus") and self.done >= 0:
            # apt: the item, the percentage (of the downloads, then of the installing).
            try:
                part = float(rest.split(":")[1]) / 200
            except (IndexError, ValueError):
                return
            if kind == "pmstatus":
                part, status = part + 0.5, self.last
            else:
                status = f"{self.last}, {text(DOWNLOAD)}"
        else:
            libcalamares.utils.debug(line)
            return
        libcalamares.job.setprogress(min((self.done + part) / self.count, 1.0))


def chosen_sets(names):
    """The ids of the sets that the page names, in whichever language it did."""
    chosen = []
    for path in pathlib.Path(SETS).glob("*.toml"):
        data = tomllib.loads(path.read_text())
        if names & set(data["name"].values()):
            chosen.append((data["order"], path.stem))
    return [name for _, name in sorted(chosen)]


def run():
    names = libcalamares.globalstorage.value("packagechooser_sets") or ""
    chosen = chosen_sets(set(names.split(", ")))
    libcalamares.utils.debug(f"sets of programs: {names!r} -> {chosen}")
    if not chosen:
        return None
    root = libcalamares.globalstorage.value("rootMountPoint")
    # Packages must not start their services in the installer's chroot.
    policy = os.path.join(root, "usr/sbin/policy-rc.d")
    ours = not os.path.exists(policy)
    try:
        if ours:
            with open(policy, "w") as file:
                file.write("#!/bin/sh\nexit 101\n")
            os.chmod(policy, 0o755)
        libcalamares.utils.target_env_process_output(
            ["jantar-metapackage-installer", "install", "--installer"] + chosen, Progress(len(chosen)))
    except Exception as error:
        libcalamares.utils.warning(f"sets of programs: {error}")
    finally:
        if ours and os.path.exists(policy):
            os.remove(policy)
    return None
