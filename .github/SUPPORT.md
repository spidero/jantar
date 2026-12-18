# Getting help with Jantar

## Start here

- **Installing**: the [install page](https://spidero.github.io/jantar/install.html) has the commands for
  Debian, Ubuntu, Armbian, Fedora and Arch Linux, plus a live image to try Jantar from a USB stick.
- **Using and configuring**: the [README](../README.md) describes what Jantar does. Almost everything can be
  changed in **Settings** (`jantar-settings`). All settings live in one file, `~/.config/jantar/jantar.toml`.
- **What changed**: the [list of changes](https://spidero.github.io/jantar/changelog.html) for each version.
- **Plugins**: the [plugin catalog](https://spidero.github.io/jantar/plugins.html).

## Asking a question

Questions like "how do I…?", ideas and anything you are not sure is a bug go to
[Discussions](https://github.com/spidero/jantar/discussions). Search there first: someone may have asked
already.

## Reporting a bug

Open an [issue](https://github.com/spidero/jantar/issues/new/choose) using the bug form. Please include:

- the Jantar version (`jantar-shell --version`) and how it was installed (package, nightly, live image);
- the distribution and the labwc version (`labwc --version`);
- what you did, what you expected and what happened instead;
- the shell log, `~/.local/state/jantar/jantar-shell.log`, if it shows anything related.

## Security problems

Do not report them in public. Follow the [security policy](SECURITY.md).

## Response times

Jantar is developed in spare time. There is no paid support, and answers may take a few
days. Clear reports with steps to reproduce get fixed fastest.

## Supporting the project

If Jantar is useful to you, you can support its development through
[GitHub Sponsors](https://github.com/sponsors/spidero) or [PayPal](https://paypal.me/spidero). It is a voluntary
donation and does not buy features or priority.
