# Security policy

Jantar runs as your desktop session: it starts programs, locks the screen (PAM) and runs Lua plugins, so
vulnerabilities can expose your account. Reports are taken seriously.

## Supported versions

| Version | Supported |
|---------|-----------|
| latest release (0.x) | yes |
| nightly | best effort |
| older releases | no |

Security fixes are released as new patch versions.

## Reporting a vulnerability

**Do not open a public issue.** Report privately through GitHub:

1. Open [Report a vulnerability](https://github.com/spidero/jantar/security/advisories/new) (Security tab
   of the repository).
2. Describe the problem, the affected version or commit, the distribution and the steps to reproduce; a
   proof of concept helps.

You can expect an answer within 7 days. When the report is confirmed, a fix is prepared in a private
advisory, released, and the advisory is published with credit to the reporter (unless you prefer to stay
anonymous).

## Scope

In scope, for example:

- getting past the screen lock (jantar-lock) or making it crash into an unlocked session
- a Lua plugin escaping its sandbox, or exceeding its limits to hang the shell
- running commands from desktop entries, autostart files or notifications that should not run
- the package repositories (signing key, `.sources` files)

Out of scope:

- vulnerabilities in labwc, wlroots, PAM, the kernel or other dependencies themselves; please report them
  to their projects (reports showing how Jantar makes them exploitable are in scope)
- programs a user starts on purpose (autostart entries they installed, plugins they copied)
