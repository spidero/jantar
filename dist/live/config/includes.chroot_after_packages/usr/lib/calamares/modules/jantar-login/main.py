#!/usr/bin/env python3
"""Calamares job: automatic login with greetd, when it was chosen on the Users page.

Calamares' own displaymanager module would replace Jantar's login screen with greetd's plain
text one, so the image's /etc/greetd/config.toml is kept and only [initial_session] added.
"""

import os
import re

import libcalamares


def pretty_name():
    return "Set up the login screen."


def with_autologin(config, user):
    """`config` (the text of config.toml) with `user` logged in at the start, or nobody."""
    # A section goes from its header to the next one; comments between them stay.
    config = re.sub(r"(?m)^\[initial_session\]\n(?:(?!\[|#).*\n?)*", "", config).rstrip("\n") + "\n"
    if user:
        config += '\n[initial_session]\ncommand = "jantar-session"\nuser = "%s"\n' % user
    return config


def run():
    root = libcalamares.globalstorage.value("rootMountPoint")
    user = libcalamares.globalstorage.value("autoLoginUser")
    if user and not re.fullmatch(r"[a-z_][a-z0-9_.-]*", user):
        libcalamares.utils.warning("automatic login: a user name greetd cannot take")
        user = None
    path = os.path.join(root, "etc/greetd/config.toml")
    try:
        with open(path) as f:
            config = f.read()
        with open(path, "w") as f:
            f.write(with_autologin(config, user))
    except OSError as e:
        return ("Cannot set up the login screen", str(e))
    return None
