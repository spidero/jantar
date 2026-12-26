-- Remote desktop: a VNC server for this session through wayvnc. The jantar-remote package.
--
-- The rule everything here follows: the screen is reachable only while the user wants it.
--   * Nothing starts by itself. Turning it on takes two clicks ("VNC?" asks in between),
--     turning it off takes one, in any state.
--   * wayvnc is this plugin's service (jantar.service): it is killed when the widget is
--     removed, a setting changes, the plugin fails or the shell ends, however it ends, and
--     then stays off. (An updated package alone does not cut a viewer off: the shell loads
--     the new version when this one is turned off.)
--   * Without an address it listens on no network at all, only on a socket in a directory
--     no other user can enter: the way in is an SSH login.
--   * With an address it starts only with a password, encryption (wayvnc itself enforces
--     both) and a key of its own, by which a viewer knows this computer from an impostor. Anything that does not check out means "off", never a weaker server.
--   * The network reaches not wayvnc but a gate (jantar-remote), which with only_listed
--     closes at once every connection from a computer that is not in the list.
--
-- [plugins.remote] address = ""           (empty: SSH only; an address, such as 0.0.0.0:
--                                          this address of the computer, with a password)
--                  port = 5900
--                  only_listed = false    (with an address: only the computers in allowed)
--                  allowed = ""           (such as "192.168.1.64, 10.100.0.0/24")
--                  output = ""            (monitor name, such as "HDMI-A-1"; empty: the first)
--                  view_only = false      (no remote mouse and keyboard)
--                  autostart = false      (on when the session starts)
local p = {}

local cfg = { address = "", port = 5900, only_listed = false, allowed = "", output = "", view_only = false, autostart = false }
-- "off", "confirm" (asks for the second click), "starting", "on", "waiting" (it was on and
-- wayvnc ended, such as with the last monitor: tried again) or "failed" (with `reason`).
local state, reason = "off", nil
-- One turn at being on (or asking): what an earlier one still had under way is ignored.
local life = 0
local clients, known = {}, {}
local where = ""
-- It ran since the user turned it on (or autostart did): tried again when it ends.
local ran = false
local misses = 0
local armed, cycling = false, false

local EVERY = 3 -- seconds between looks at the viewers
local AGAIN = 10 -- seconds until a wayvnc that ended is tried again

-- Exit codes of the scripts below.
local reasons = { [81] = "runtime", [82] = "missing", [83] = "password", [84] = "readable", [85] = "short",
  [86] = "key", [87] = "allowed" }

local texts = {
  off = { pl = "wyłączony", en = "off", de = "aus", es = "apagado", lt = "išjungta", lv = "izslēgts",
          et = "väljas", nb = "av", fr = "arrêté" },
  confirm = { pl = "kliknij jeszcze raz, aby włączyć", en = "click again to turn on",
              de = "zum Einschalten noch einmal klicken", es = "haz clic otra vez para encender",
              lt = "spustelėkite dar kartą, kad įjungtumėte", lv = "noklikšķiniet vēlreiz, lai ieslēgtu",
              et = "sisselülitamiseks klõpsa uuesti", nb = "klikk en gang til for å slå på",
              fr = "cliquez encore pour activer" },
  starting = { pl = "włącza się…", en = "starting…", de = "startet…", es = "iniciando…", lt = "paleidžiama…",
               lv = "ieslēdzas…", et = "käivitub…", nb = "starter…", fr = "démarrage…" },
  on = { pl = "włączony", en = "on", de = "an", es = "encendido", lt = "įjungta", lv = "ieslēgts",
         et = "sees", nb = "på", fr = "actif" },
  waiting = { pl = "czeka na monitor", en = "waiting for the monitor", de = "wartet auf den Monitor",
              es = "esperando el monitor", lt = "laukiama monitoriaus", lv = "gaida monitoru",
              et = "ootab monitori", nb = "venter på skjermen", fr = "en attente de l’écran" },
  viewers = { pl = "podłączeni: %d", en = "viewers: %d", de = "Zuschauer: %d", es = "conectados: %d",
              lt = "prisijungę: %d", lv = "pievienoti: %d", et = "ühendatud: %d", nb = "tilkoblet: %d",
              fr = "connectés : %d" },
  viewonly = { pl = "tylko podgląd", en = "view only", de = "nur ansehen", es = "solo ver", lt = "tik peržiūra",
               lv = "tikai skatīt", et = "ainult vaatamine", nb = "kun visning", fr = "lecture seule" },
  joined = { pl = "Ktoś widzi teraz ten ekran: %s", en = "Someone now sees this screen: %s",
             de = "Jemand sieht jetzt diesen Bildschirm: %s", es = "Alguien ve ahora esta pantalla: %s",
             lt = "Kažkas dabar mato šį ekraną: %s", lv = "Kāds tagad redz šo ekrānu: %s",
             et = "Keegi näeb nüüd seda ekraani: %s", nb = "Noen ser nå denne skjermen: %s",
             fr = "Quelqu’un voit maintenant cet écran : %s" },
  -- Through the gate: a connection, before any password.
  knocks = { pl = "Komputer łączy się ze zdalnym pulpitem: %s", en = "A computer connects to the remote desktop: %s",
             de = "Ein Computer verbindet sich mit dem Fernzugriff: %s",
             es = "Un equipo se conecta al escritorio remoto: %s",
             lt = "Kompiuteris jungiasi prie nuotolinio darbalaukio: %s",
             lv = "Dators savienojas ar attālo darbvirsmu: %s",
             et = "Arvuti loob ühendust kaugtöölauaga: %s",
             nb = "En maskin kobler seg til det eksterne skrivebordet: %s",
             fr = "Un ordinateur se connecte au bureau à distance : %s" },
  runtime = { pl = "brak prywatnego XDG_RUNTIME_DIR", en = "no private XDG_RUNTIME_DIR",
              de = "kein privates XDG_RUNTIME_DIR", es = "no hay un XDG_RUNTIME_DIR privado",
              lt = "nėra privataus XDG_RUNTIME_DIR", lv = "nav privāta XDG_RUNTIME_DIR",
              et = "privaatne XDG_RUNTIME_DIR puudub", nb = "ingen privat XDG_RUNTIME_DIR",
              fr = "pas de XDG_RUNTIME_DIR privé" },
  missing = { pl = "brak wayvnc", en = "wayvnc is not installed", de = "wayvnc fehlt", es = "falta wayvnc",
              lt = "nėra wayvnc", lv = "nav wayvnc", et = "wayvnc puudub", nb = "wayvnc mangler",
              fr = "wayvnc absent" },
  password = { pl = "brak username i password w ~/.config/wayvnc/config: jantar-remote setup",
               en = "no username and password in ~/.config/wayvnc/config: jantar-remote setup",
               de = "username und password fehlen in ~/.config/wayvnc/config: jantar-remote setup",
               es = "faltan username y password en ~/.config/wayvnc/config: jantar-remote setup",
               lt = "nėra username ir password faile ~/.config/wayvnc/config: jantar-remote setup",
               lv = "nav username un password failā ~/.config/wayvnc/config: jantar-remote setup",
               et = "username ja password puuduvad failis ~/.config/wayvnc/config: jantar-remote setup",
               nb = "username og password mangler i ~/.config/wayvnc/config: jantar-remote setup",
               fr = "username et password absents de ~/.config/wayvnc/config: jantar-remote setup" },
  readable = { pl = "inni mogą czytać hasło lub klucz: chmod 600 ~/.config/wayvnc/*",
               en = "others can read the password or the key: chmod 600 ~/.config/wayvnc/*",
               de = "andere können Passwort oder Schlüssel lesen: chmod 600 ~/.config/wayvnc/*",
               es = "otros pueden leer la contraseña o la clave: chmod 600 ~/.config/wayvnc/*",
               lt = "kiti gali perskaityti slaptažodį arba raktą: chmod 600 ~/.config/wayvnc/*",
               lv = "citi var izlasīt paroli vai atslēgu: chmod 600 ~/.config/wayvnc/*",
               et = "teised saavad parooli või võtit lugeda: chmod 600 ~/.config/wayvnc/*",
               nb = "andre kan lese passordet eller nøkkelen: chmod 600 ~/.config/wayvnc/*",
               fr = "d’autres peuvent lire le mot de passe ou la clé : chmod 600 ~/.config/wayvnc/*" },
  key = { pl = "brak klucza (rsa_private_key_file) w ~/.config/wayvnc/config: jantar-remote setup",
          en = "no key (rsa_private_key_file) in ~/.config/wayvnc/config: jantar-remote setup",
          de = "kein Schlüssel (rsa_private_key_file) in ~/.config/wayvnc/config: jantar-remote setup",
          es = "falta la clave (rsa_private_key_file) en ~/.config/wayvnc/config: jantar-remote setup",
          lt = "nėra rakto (rsa_private_key_file) faile ~/.config/wayvnc/config: jantar-remote setup",
          lv = "nav atslēgas (rsa_private_key_file) failā ~/.config/wayvnc/config: jantar-remote setup",
          et = "võti (rsa_private_key_file) puudub failis ~/.config/wayvnc/config: jantar-remote setup",
          nb = "nøkkel (rsa_private_key_file) mangler i ~/.config/wayvnc/config: jantar-remote setup",
          fr = "pas de clé (rsa_private_key_file) dans ~/.config/wayvnc/config: jantar-remote setup" },
  short = { pl = "hasło krótsze niż 12 znaków", en = "the password has fewer than 12 characters",
            de = "das Passwort hat weniger als 12 Zeichen", es = "la contraseña tiene menos de 12 caracteres",
            lt = "slaptažodis trumpesnis nei 12 ženklų", lv = "parole ir īsāka par 12 rakstzīmēm",
            et = "parool on lühem kui 12 märki", nb = "passordet har færre enn 12 tegn",
            fr = "le mot de passe a moins de 12 caractères" },
  allowed = { pl = "lista dozwolonych komputerów jest pusta lub błędna",
              en = "the list of allowed computers is empty or wrong",
              de = "die Liste der erlaubten Computer ist leer oder fehlerhaft",
              es = "la lista de equipos permitidos está vacía o es incorrecta",
              lt = "leidžiamų kompiuterių sąrašas tuščias arba klaidingas",
              lv = "atļauto datoru saraksts ir tukšs vai kļūdains",
              et = "lubatud arvutite loend on tühi või vigane",
              nb = "listen over tillatte maskiner er tom eller feil",
              fr = "la liste des ordinateurs autorisés est vide ou incorrecte" },
  settings = { pl = "błędny adres, port lub monitor w ustawieniach", en = "a wrong address, port or monitor in the settings",
               de = "falsche Adresse, falscher Port oder Monitor in den Einstellungen",
               es = "dirección, puerto o monitor incorrectos en la configuración",
               lt = "nustatymuose neteisingas adresas, prievadas arba monitorius",
               lv = "iestatījumos nepareiza adrese, ports vai monitors",
               et = "seadetes on vale aadress, port või monitor",
               nb = "feil adresse, port eller skjerm i innstillingene",
               fr = "adresse, port ou écran incorrect dans les paramètres" },
  ended = { pl = "wayvnc nie działa (zajęty port, brak monitora lub błąd w jego konfiguracji)",
            en = "wayvnc does not run (port in use, no such monitor or an error in its configuration)",
            de = "wayvnc läuft nicht (Port belegt, Monitor fehlt oder Fehler in seiner Konfiguration)",
            es = "wayvnc no funciona (puerto ocupado, falta el monitor o error en su configuración)",
            lt = "wayvnc neveikia (užimtas prievadas, nėra monitoriaus arba klaida jo konfigūracijoje)",
            lv = "wayvnc nedarbojas (ports aizņemts, nav monitora vai kļūda tā konfigurācijā)",
            et = "wayvnc ei tööta (port on hõivatud, monitor puudub või viga selle seadistuses)",
            nb = "wayvnc kjører ikke (porten er opptatt, skjermen mangler eller feil i oppsettet)",
            fr = "wayvnc ne tourne pas (port occupé, écran absent ou erreur dans sa configuration)" },
}

local function tr(key)
  local t = texts[key]
  return t[jantar.lang()] or t.en
end

-- A word for sh, in single quotes.
local function quote(s)
  return "'" .. s:gsub("'", "'\\''") .. "'"
end

-- Every script begins here: $dir, a directory of this Wayland session that only this user
-- can enter (never /tmp).
local DIR = [==[
umask 077
rt=$XDG_RUNTIME_DIR
[ -n "$rt" ] && [ -n "$WAYLAND_DISPLAY" ] &&
  [ "$(stat -Lc '%u %a' -- "$rt" 2>/dev/null)" = "$(id -u) 700" ] || exit 81
dir=$rt/jantar-remote-${WAYLAND_DISPLAY##*/}
mkdir -p -- "$dir" && [ ! -L "$dir" ] && chmod 700 -- "$dir" || exit 81
command -v wayvnc >/dev/null && command -v wayvncctl >/dev/null || exit 82
]==]

-- For a network address: the user's wayvnc configuration, read once, checked, and written
-- out again (last value of each key, as wayvnc takes it) with authentication and
-- encryption required. wayvnc gets this copy, so what was checked is what it runs with.
local CONFIG = [==[
conf=${XDG_CONFIG_HOME:-$HOME/.config}/wayvnc/config
[ -f "$conf" ] || exit 83
case $(stat -Lc '%u %a' -- "$conf") in "$(id -u) "[4-7]00) ;; *) exit 84 ;; esac
CONF_DIR=$(dirname -- "$(realpath -- "$conf")") LC_ALL=C awk '
  { sub(/^[ \t\r\f\v]+/, ""); sub(/[ \t\r\f\v]+$/, "") }
  /^#/ || !/=/ { next }
  {
    i = index($0, "="); k = substr($0, 1, i - 1); v = substr($0, i + 1)
    sub(/[ \t\r\f\v]+$/, "", k); sub(/^[ \t\r\f\v]+/, "", v); c[k] = v
  }
  function yes(k) { return (k in c) && c[k] != "false" }
  END {
    if (!yes("enable_pam")) {
      if (c["username"] == "" || c["password"] == "") exit 83
      if (length(c["password"]) < 12) exit 85
    }
    tls = c["private_key_file"] != "" && c["certificate_file"] != ""
    if (!tls) { delete c["private_key_file"]; delete c["certificate_file"] }
    if (!tls && c["rsa_private_key_file"] == "") exit 86
    if (yes("use_relative_paths")) {
      n = split("rsa_private_key_file private_key_file certificate_file", f, " ")
      for (i = 1; i <= n; i++)
        if ((f[i] in c) && c[f[i]] !~ /^\//) c[f[i]] = ENVIRON["CONF_DIR"] "/" c[f[i]]
    }
    delete c["address"]; delete c["port"]
    c["use_relative_paths"] = "false"; c["enable_auth"] = "true"; c["relax_encryption"] = "false"
    for (k in c) if (c[k] != "") print k "=" c[k]
  }' "$conf" >"$dir/config" || exit
sed -n 's/^private_key_file=//p; s/^rsa_private_key_file=//p' "$dir/config" | while IFS= read -r key; do
  [ -f "$key" ] || exit 86
  case $(stat -Lc '%u %a' -- "$key") in "$(id -u) "[4-7]00) ;; *) exit 84 ;; esac
done || exit
]==]

-- Whether it is open to a network, which always goes through the gate.
local function gated()
  return cfg.address ~= ""
end

-- The whole start is one script, so nothing changes between its checks and wayvnc.
local function command()
  local lines = { DIR, 'rm -f -- "$dir/vnc.sock" "$dir/ctl.sock" "$dir/config" "$dir/peers"' }
  -- -R: a viewer does not change the monitor's resolution.
  local run = 'exec wayvnc -R -S "$dir/ctl.sock"'
  if cfg.output ~= "" then run = run .. " -o " .. quote(cfg.output) end
  if cfg.view_only then run = run .. " -d" end
  if cfg.address == "" then
    run = run .. ' -u "$dir/vnc.sock"'
  else
    lines[#lines + 1] = CONFIG
    local gate, list = "gate-all ", ""
    if cfg.only_listed then
      gate, list = "gate ", " " .. quote(cfg.allowed)
      lines[#lines + 1] = "jantar-remote check" .. list .. " || exit"
    end
    -- The gate is a child of this shell, which becomes wayvnc: they end together.
    lines[#lines + 1] = "jantar-remote " .. gate .. quote(cfg.address) .. " " .. cfg.port .. list
      .. ' "$dir/vnc.sock" "$dir/peers" $$ &'
    run = run .. ' -C "$dir/config" -u "$dir/vnc.sock"'
  end
  lines[#lines + 1] = run
  return table.concat(lines, "\n")
end

-- The viewers, the monitors and the socket, a line each. wayvnc has read its
-- configuration by now, so the copy (with the password) goes.
local STATUS = DIR .. [==[
c=$(wayvncctl -S "$dir/ctl.sock" --json client-list 2>/dev/null) || exit 1
o=$(wayvncctl -S "$dir/ctl.sock" --json output-list 2>/dev/null) || exit 1
rm -f -- "$dir/config"
printf '%s' "$c" | tr -d '\n'; echo
printf '%s' "$o" | tr -d '\n'; echo
printf '%s\n' "$dir/vnc.sock"]==]

-- Open to a network: who came through the gate, asked of the gate. Never client-list here:
-- wayvnc 0.9 crashes on it while a viewer is still at its key or password question.
-- No gate, no "on".
local NETWORK = DIR .. [==[
o=$(wayvncctl -S "$dir/ctl.sock" --json output-list 2>/dev/null) || exit 1
rm -f -- "$dir/config"
echo '[]'
printf '%s' "$o" | tr -d '\n'; echo
printf '%s\n' "$dir/vnc.sock"
p=$(cat -- "$dir/peers" 2>/dev/null) || exit 2
# (Not kill -0: wayvnc may leave a gate that ended as a zombie.)
case $(readlink "/proc/$(printf '%s\n' "$p" | head -n 1)/exe") in */jantar-remote*) ;; *) exit 2 ;; esac
printf '%s\n' "$p" | tail -n +2 | tr '\n' ' '; echo]==]

-- Succeeds once in a session, and only while it is starting: the widget added later, the
-- shell started again or autostart switched on in the settings turn nothing on.
local FIRST = DIR .. [==[
case $WAYLAND_DISPLAY in /*) sock=$WAYLAND_DISPLAY ;; *) sock=$rt/$WAYLAND_DISPLAY ;; esac
id=$(stat -Lc '%i %Y' -- "$sock") || exit 1
[ "$(cat -- "$dir/session" 2>/dev/null)" != "$id" ] || exit 1
printf '%s\n' "$id" >"$dir/session" || exit 1
[ $(($(date +%s) - ${id#* })) -lt 120 ]]==]

-- One command at a time, the others wait their turn.
local queue, busy = {}, false
local function pump()
  if busy or #queue == 0 then return end
  busy = true
  local job = table.remove(queue, 1)
  jantar.run(job[1], function(out, code)
    busy = false
    job[2](out or "", code)
    pump()
  end)
end
local function run(cmd, fn)
  queue[#queue + 1] = { cmd, fn or function() end }
  pump()
end

-- Urgent, so that it is seen in "do not disturb" too.
local function notify(body)
  run("busctl --user -- call org.freedesktop.Notifications /org/freedesktop/Notifications "
    .. "org.freedesktop.Notifications Notify 'susssasa{sv}i' Jantar 0 "
    .. "preferences-desktop-remote-desktop VNC " .. quote(body) .. " 0 1 urgency y 2 10000 >/dev/null 2>&1")
end

local function enter(new, why)
  life = life + 1
  state, reason = new, why
  clients, known, misses, cycling = {}, {}, 0, false
  return life
end

local function turn_off()
  jantar.service_stop()
  ran = false
  enter("off")
end

local function fail(why)
  turn_off()
  state, reason = "failed", why
  jantar.log("not started: " .. texts[why].en)
  notify(tr(why))
end

local launch

-- wayvnc ended or does not answer, and nobody turned it off.
local function gone(code)
  -- (true: it will be started again, so the shell does not load a new version now.)
  jantar.service_stop(true)
  if reasons[code] then return fail(reasons[code]) end
  if not ran then return fail("ended") end
  local mine = enter("waiting")
  jantar.timer(AGAIN, function()
    if life == mine then launch() end
  end)
end

local function viewer(c)
  local a = tostring(c.address or c.hostname or ""):gsub("[^%w%.:%%%-]", "")
  return a ~= "" and a or "SSH"
end

local function look(mine)
  if life ~= mine then return end
  run(gated() and NETWORK or STATUS, function(out, code)
    if life ~= mine then return end
    local c, o, socket, peers = out:match("^([^\n]*)\n([^\n]*)\n([^\n]*)\n([^\n]*)")
    local list, outputs = jantar.json(c or ""), jantar.json(o or "")
    if code ~= 0 or type(list) ~= "table" or type(outputs) ~= "table" then
      -- The gate is gone: nobody can come in, so it is not "on".
      if code == 2 and state == "on" then return gone() end
      misses = misses + 1
      if misses > (state == "on" and 3 or 10) then return gone() end
      return jantar.timer(state == "on" and EVERY or 0.5, function() look(mine) end)
    end
    -- The chosen monitor is gone and wayvnc went on with another: not what was asked for.
    if cfg.output ~= "" then
      local shown = false
      for _, m in ipairs(outputs) do
        if type(m) == "table" and m.captured and m.name == cfg.output then shown = true end
      end
      if not shown then return gone() end
    end
    misses, state, ran = 0, "on", true
    where = cfg.address == "" and "SSH: " .. socket or cfg.address .. ":" .. cfg.port
    local now = {}
    clients = {}
    if gated() then
      -- The second connection from an address is "address#2".
      local count = {}
      for a in peers:gmatch("%S+") do
        count[a] = (count[a] or 0) + 1
        list[#list + 1] = { id = a .. "#" .. count[a], address = a }
      end
    end
    for _, v in ipairs(list) do
      if type(v) == "table" then
        local id = tostring(v.id)
        clients[#clients + 1] = viewer(v)
        now[id] = true
        if not known[id] then notify(tr(gated() and "knocks" or "joined"):format(viewer(v))) end
      end
    end
    known = now
    jantar.timer(EVERY, function() look(mine) end)
  end)
end

-- After a second click, at the start of a session with autostart, or again while waiting.
function launch()
  if cfg.wrong then return fail("settings") end
  local mine = enter(ran and "waiting" or "starting")
  if not jantar.service(command(), gone) then return fail("ended") end
  jantar.timer(0.5, function() look(mine) end)
end

function p.init(c)
  cfg.address = tostring(c.address or "")
  cfg.port = math.tointeger(tonumber(c.port) or 5900) or 0
  cfg.only_listed = c.only_listed ~= nil and c.only_listed ~= false
  cfg.allowed = tostring(c.allowed or "")
  cfg.output = tostring(c.output or "")
  cfg.view_only = c.view_only ~= nil and c.view_only ~= false
  cfg.autostart = c.autostart == true
  -- No guessing: with a wrong value it does not start.
  local address = cfg.address == "" or cfg.address:match("^[%w%.:][%w%.:%-]*$")
  local output = cfg.output == "" or cfg.output:match("^[%w][%w%._%-]*$")
  cfg.wrong = not address or not output or cfg.port < 1024 or cfg.port > 65535
  run(FIRST, function(_, code)
    if code == 0 and cfg.autostart and state == "off" then
      -- The monitor may come later than the session: tried again until it does.
      ran = true
      launch()
    end
  end)
end

function p.click(button)
  if button == "middle" then
    -- The next monitor, unless one is chosen.
    if state == "on" and cfg.output == "" and not cycling then
      cycling = true
      run(DIR .. 'wayvncctl -S "$dir/ctl.sock" output-cycle', function() cycling = false end)
    end
  elseif state == "off" or state == "failed" then
    local mine = enter("confirm")
    -- A double click is one click.
    armed = false
    jantar.timer(0.6, function()
      if life == mine then armed = true end
    end)
    jantar.timer(6, function()
      if life == mine then enter("off") end
    end)
  elseif state == "confirm" then
    if armed then launch() end
  else
    turn_off()
  end
end

function p.view(place)
  local dim = state == "off"
  if place == "desktop" then
    local lines = { state == "failed" and tr(reason) or tr(state) }
    if state == "on" then
      lines[2] = where
      lines[3] = tr("viewers"):format(#clients)
      for i = 1, math.min(#clients, 3) do lines[#lines + 1] = clients[i] end
      if cfg.view_only then lines[#lines + 1] = tr("viewonly") end
    end
    return { text = "VNC", lines = lines, dim = dim }
  end
  local mark = { off = "VNC", confirm = "VNC?", starting = "VNC…", waiting = "VNC…", failed = "VNC!" }
  if state == "on" then
    return { text = "VNC " .. (#clients > 0 and tostring(#clients) or tr("on")) }
  end
  return { text = mark[state], dim = dim }
end

return p
