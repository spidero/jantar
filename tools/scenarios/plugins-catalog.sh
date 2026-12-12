#!/usr/bin/env bash
# The plugin catalog in headless labwc: a local catalog (file://), signed with a throwaway
# key, serves the bundled cpu plugin. `jantar-shell plugin install` puts it in the user's
# plugin directory and the running shell loads it as a tile; a catalog with a bad
# signature or a changed file is refused; `update` brings a new version, `remove` stops it.
#
#   tools/scenarios/plugins-catalog.sh [--no-build]
#
# Needs gpg, gpgv and python3. Results (PASS/FAIL lines) in target/run-nested/result.txt;
# exit status 1 on a failure.
set -uo pipefail

if [[ -z ${RESULT:-} ]]; then
    ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
    SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/jantar-catalog.XXXXXX")
    trap 'rm -rf "$SCRATCH"' EXIT
    mkdir -p "$SCRATCH/config/jantar" "$SCRATCH/data" "$SCRATCH/state" "$SCRATCH/desk" \
        "$SCRATCH/src/plugins" "$SCRATCH/gnupg"
    chmod 700 "$SCRATCH/gnupg"
    cp -r "$ROOT/dist/plugins/cpu" "$SCRATCH/src/plugins/"
    cat >"$SCRATCH/config/jantar/jantar.toml" <<'TOML'
version = 1
[wallpaper]
mode = "single"
color = "#14243a"
[panel]
widgets = ["launcher", "spacer", "clock"]
[term]
autostart = false
[[desktop.tiles]]
plugin = "cpu"
x = 600
y = 100
TOML
    printf 'XDG_DESKTOP_DIR="%s/desk"\n' "$SCRATCH" >"$SCRATCH/config/user-dirs.dirs"
    export GNUPGHOME=$SCRATCH/gnupg
    gpg --batch --quiet --passphrase '' --quick-gen-key "Jantar catalog test <test@invalid>" ed25519 sign never \
        2>/dev/null || exit 1
    KEY=$(gpg --with-colons --list-secret-keys | awk -F: '/^fpr/{print $10; exit}')
    gpg --batch --export "$KEY" >"$SCRATCH/test.gpg"
    python3 "$ROOT/tools/plugin-index.py" "$SCRATCH/src" "$SCRATCH/site" --key "$KEY" >/dev/null || exit 1
    if [[ ${1:-} != --no-build ]]; then
        cargo build -q --release --manifest-path "$ROOT/Cargo.toml" -p jantar-shell -p jantar-testinput || exit 1
    fi
    # Only the catalog's plugins: no system data dirs with installed ones.
    export XDG_CONFIG_HOME=$SCRATCH/config XDG_DATA_HOME=$SCRATCH/data XDG_DATA_DIRS=$SCRATCH/none \
        XDG_STATE_HOME=$SCRATCH/state JANTAR_LOG=debug LANG=en_US.UTF-8 \
        JANTAR_PLUGIN_CATALOG=file://$SCRATCH/site JANTAR_PLUGIN_KEYRING=$SCRATCH/test.gpg \
        CATALOG_SRC=$SCRATCH/src CATALOG_SITE=$SCRATCH/site CATALOG_KEY=$KEY JANTAR_ROOT=$ROOT
    "$ROOT/tools/run-nested.sh" --release --no-build --headless --timeout 40 \
        --script "$ROOT/tools/scenarios/plugins-catalog.sh"
    ! grep -q '^FAIL' "$ROOT/target/run-nested/result.txt"
    exit
fi

# Inside labwc (sourced by run-nested.sh).
REL=$(dirname "$BIN")
TI="$REL/jantar-testinput extent 1280 720"
D=$(dirname "$LOG")
PLUGINS=$XDG_DATA_HOME/jantar/plugins
pass() { echo "PASS $1" >>"$RESULT"; }
fail() { echo "FAIL $1" >>"$RESULT"; }
check() { if eval "$2"; then pass "$1"; else fail "$1"; fi; }
plugin() { "$BIN" plugin "$@" >>"$D/cli.log" 2>&1; }
loads() { grep -c 'plugin cpu loaded' "$LOG"; }
publish() { python3 "$JANTAR_ROOT/tools/plugin-index.py" "$CATALOG_SRC" "$CATALOG_SITE" --key "$CATALOG_KEY" >/dev/null; }

$TI move 300 500 sleep 1000 >>"$D/ti.log" 2>&1
check "without the plugin the tile waits" "grep -q 'desktop: 1 tiles' '$LOG' && [[ \$(loads) == 0 ]]"

"$BIN" plugin available >"$D/available.txt" 2>&1
check "the catalog lists the plugin" "grep -q '^cpu .*1\.1\.0' '$D/available.txt'"

# A changed file in the catalog: the signed index does not match it.
cp "$CATALOG_SITE/cpu/1.1.0/plugin.lua" "$D/plugin.lua.good"
echo '-- changed' >>"$CATALOG_SITE/cpu/1.1.0/plugin.lua"
plugin install cpu
check "a changed file is refused" "[[ ! -e '$PLUGINS/cpu' ]] && grep -q 'does not match the signed index\|too large' '$D/cli.log'"
cp "$D/plugin.lua.good" "$CATALOG_SITE/cpu/1.1.0/plugin.lua"

# A changed index: its signature does not match.
cp "$CATALOG_SITE/index.json" "$D/index.json.good"
sed -i 's/"Processor"/"Pwned"/' "$CATALOG_SITE/index.json"
plugin install cpu
check "a bad signature is refused" "[[ ! -e '$PLUGINS/cpu' ]] && grep -q 'signature is not valid' '$D/cli.log'"
cp "$D/index.json.good" "$CATALOG_SITE/index.json"

plugin install cpu
sleep 1.5
check "install puts the plugin in the user's directory" "[[ -f '$PLUGINS/cpu/plugin.lua' && -f '$PLUGINS/cpu/.catalog' ]]"
check "the running shell loads it" "[[ \$(loads) == 1 ]]"
shot "$D/catalog-installed.png"

# A user's own plugin of the same name is never replaced.
mkdir -p "$PLUGINS/own" && cp "$PLUGINS/cpu/plugin.lua" "$PLUGINS/own/"
mkdir -p "$CATALOG_SRC/plugins/own" && cp "$CATALOG_SRC/plugins/cpu/"* "$CATALOG_SRC/plugins/own/"
publish
plugin install own
check "an own plugin is not replaced" "[[ ! -e '$PLUGINS/own/.catalog' ]] && grep -q 'your own plugin' '$D/cli.log'"
# Nor is a single-file one (a catalog folder of the same name would hide it).
mv "$PLUGINS/own/plugin.lua" "$PLUGINS/own.lua" && rmdir "$PLUGINS/own"
: >"$D/cli.log"
plugin install own
check "an own name.lua is not hidden" "[[ ! -e '$PLUGINS/own' ]] && grep -q 'your own plugin' '$D/cli.log'"
# Removing the user's own plugin moves it to the Trash.
plugin remove own
check "an own plugin goes to the Trash" "[[ ! -e '$PLUGINS/own.lua' && -f '$XDG_DATA_HOME/Trash/files/own.lua' ]]"

# A new version: update replaces it and the shell loads it again.
sed -i 's/^version = .*/version = "1.2.0"/' "$CATALOG_SRC/plugins/cpu/plugin.toml"
publish
plugin update
sleep 1.5
check "update brings the new version" "grep -q '1.2.0' '$PLUGINS/cpu/.catalog'"
check "the shell loads the new version" "[[ \$(loads) == 2 ]]"
check "no copies are left behind" "! ls -A '$PLUGINS' | grep -q '^\.'"

plugin remove cpu
sleep 1
check "remove deletes it" "[[ ! -e '$PLUGINS/cpu' ]]"
check "the shell stops it" "grep -q 'plugin cpu stopped' '$LOG'"
shot "$D/catalog-removed.png"
check "no panics" "! grep -q panicked '$LOG'"
