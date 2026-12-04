---
name: jantar-run
description: Build and run jantar-shell inside a nested labwc, take a screenshot and measure idle RAM/CPU. Use to see a change working, to check layout on several outputs, or to measure resource use before/after a change.
---

# jantar-run

Everything goes through `tools/run-nested.sh` (run `tools/run-nested.sh --help` for all options).
Output lands in `target/run-nested/` (screenshot, `result.txt`, `jantar-shell.log`, `labwc.log`).

## Pick the mode

| Goal | Command |
|---|---|
| Quick check + screenshot (no window, works anywhere) | `tools/run-nested.sh --headless --shot` |
| Several monitors | `tools/run-nested.sh --headless --outputs 2 --shot` (screenshot spans all outputs side by side) |
| Idle RAM/CPU (always release) | `tools/run-nested.sh --release --headless --measure 30` |
| Scenario: change `jantar.toml` while running, screenshots between steps | `XDG_CONFIG_HOME=<scratch dir> tools/run-nested.sh --headless --script steps.sh` (the script is sourced inside labwc after `--wait`; it can call `shot FILE` and use `$P`, `$LOG`, `$RESULT`) |
| Interactive test by the owner (window in the KDE session) | `tools/run-nested.sh --foot` (closes with Super+Q or the window's close button) |

Notes:
- Headless uses the pixman renderer and has no input devices: clicks, hover and keyboard cannot be tested
  there. For input, ask the owner to run the window mode.
- Nested window mode supports only one output (wlroots ignores `WLR_WAYLAND_OUTPUTS` when nested).
- Pass arguments to jantar-shell after `--`. To use a test config, set `XDG_CONFIG_HOME` to a scratch directory
  (jantar-shell reads `$XDG_CONFIG_HOME/jantar/jantar.toml`); never touch the owner's real `~/.config/jantar`.
- If `result.txt` says jantar-shell exited early, read `target/run-nested/jantar-shell.log` first.

## After running

1. Look at the screenshot with the Read tool before claiming anything about the visuals. For bigger visible
   changes show the screenshot to the owner in the reply (owner rule 2026-12-04).
2. Report measurements as given in `result.txt` (rss_kb, pss_kb, threads, idle_cpu_ms over N s).
3. When measuring for the record (stage ends, before/after a performance change), append a row to
   `pomiary.md` in the project notes (`ustalenia/projekty/jantar/`) with date, commit, mode and numbers.
