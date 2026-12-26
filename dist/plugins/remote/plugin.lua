-- Remote desktop: a VNC server for this session through wayvnc (labwc lets it capture the
-- screen and drive the pointer and keyboard). A left click starts or stops it, a middle click
-- shows the next monitor. wayvnc keeps running when the shell restarts; the plugin finds it
-- again through its control socket.
-- [plugins.remote] address = "127.0.0.1"   (where it listens; 127.0.0.1 = this computer only)
--                  port = 5900
--                  output = ""             (monitor name, such as "HDMI-A-1"; empty: the first)
--                  view_only = false       (no remote mouse and keyboard)
--                  autostart = false       (start with the session)
--                  interval = 5            (seconds between checks)
-- A password and TLS are set in wayvnc's own file, ~/.config/wayvnc/config (enable_auth,
-- username, password, certificate_file, private_key_file); see wayvnc(1).
local p = {}

local cfg = { address = "127.0.0.1", port = 5900, output = "", view_only = false, autostart = false }
local every = 5
-- "missing" (no wayvnc), "stopped", "running", or nil before the first check.
local state = nil
local clients = {}
local auth = false
-- A start or stop is under way; a click meanwhile waits for it to end.
local busy, pending = false, false
local checking = false

-- One socket per Wayland display, so nested sessions do not meet.
local SOCKET = '"${XDG_RUNTIME_DIR:-/tmp}/jantar-wayvnc-${WAYLAND_DISPLAY##*/}.sock"'

local texts = {
  stopped = { pl = "wyłączony", en = "off", de = "aus", es = "apagado", lt = "išjungta", lv = "izslēgts",
              et = "väljas", nb = "av", fr = "arrêté" },
  running = { pl = "włączony", en = "on", de = "an", es = "encendido", lt = "įjungta", lv = "ieslēgts",
              et = "sees", nb = "på", fr = "actif" },
  missing = { pl = "brak wayvnc", en = "wayvnc not installed", de = "wayvnc fehlt", es = "falta wayvnc",
              lt = "nėra wayvnc", lv = "nav wayvnc", et = "wayvnc puudub", nb = "wayvnc mangler",
              fr = "wayvnc absent" },
  viewers = { pl = "podłączeni: %d", en = "viewers: %d", de = "Zuschauer: %d", es = "conectados: %d",
              lt = "prisijungę: %d", lv = "pievienoti: %d", et = "ühendatud: %d", nb = "tilkoblet: %d",
              fr = "connectés : %d" },
  noauth = { pl = "bez hasła!", en = "no password!", de = "ohne Passwort!", es = "¡sin contraseña!",
             lt = "be slaptažodžio!", lv = "bez paroles!", et = "parooli pole!", nb = "uten passord!",
             fr = "sans mot de passe !" },
  viewonly = { pl = "tylko podgląd", en = "view only", de = "nur ansehen", es = "solo ver", lt = "tik peržiūra",
               lv = "tikai skatīt", et = "ainult vaatamine", nb = "kun visning", fr = "lecture seule" },
}

local function tr(key)
  local t = texts[key]
  return t[jantar.lang()] or t.en
end

-- A word for the shell, in single quotes.
local function quote(s)
  return "'" .. s:gsub("'", "'\\''") .. "'"
end

local function loopback(address)
  return address == "localhost" or address == "::1" or address:match("^127%.") ~= nil
end

-- Listening beyond this computer without a password: shown with a warning.
local function exposed()
  return state == "running" and not auth and not loopback(cfg.address)
end

-- The wayvnc command line for the current settings.
local function command()
  local args = { "exec wayvnc", "-S", SOCKET }
  if cfg.output ~= "" then args[#args + 1] = "-o " .. quote(cfg.output) end
  if cfg.view_only then args[#args + 1] = "-d" end
  args[#args + 1] = quote(cfg.address)
  args[#args + 1] = tostring(cfg.port)
  return table.concat(args, " ")
end

-- wayvnc's state: whether it is installed, running, who is connected, and whether its own
-- configuration asks for a password.
local CHECK = [==[
conf="${XDG_CONFIG_HOME:-$HOME/.config}/wayvnc/config"
if [ -r "$conf" ] && grep -Eq '^[[:space:]]*enable_auth[[:space:]]*=[[:space:]]*true' "$conf"; then
  echo auth
fi
command -v wayvnc >/dev/null 2>&1 || { echo missing; exit 0; }
if out=$(wayvncctl -S SOCKET --json client-list 2>/dev/null); then
  printf 'clients %s\n' "$(printf '%s' "$out" | tr -d '\n')"
else
  echo stopped
fi]==]

local function check(after)
  if checking then return end
  checking = true
  jantar.run(CHECK:gsub("SOCKET", function() return SOCKET end), function(out)
    checking = false
    out = out or ""
    auth = out:match("^auth\n") ~= nil
    if out:match("\nmissing") or out:match("^missing") then
      state, clients = "missing", {}
    else
      local list = out:match("clients ([^\n]*)")
      if list then
        state = "running"
        clients = jantar.json(list) or {}
      else
        state, clients = "stopped", {}
      end
    end
    if after then after() end
  end)
end

local toggle

-- The start or stop ended: a click that came meanwhile now counts.
local function idle()
  busy = false
  if pending then
    pending = false
    toggle()
  end
end

local function start()
  if state ~= "stopped" then return idle() end
  busy = true
  if jantar.spawn(command()) == false then return idle() end
  jantar.save("command", command())
  -- wayvnc needs a moment for its socket.
  jantar.timer(1, function() check(idle) end)
end

local function stop(after)
  busy = true
  jantar.run("wayvncctl -S " .. SOCKET .. " wayvnc-exit", function()
    jantar.timer(0.5, function()
      check(function()
        if after then after() else idle() end
      end)
    end)
  end)
end

local function tick()
  if not busy then check() end
  jantar.timer(every, tick)
end

function p.init(c)
  every = math.max(tonumber(c.interval) or 5, 2)
  local address = tostring(c.address or "")
  -- An IPv4 or IPv6 address or a host name; anything else falls back to this computer only.
  if address == "" or not address:match("^[%w%.:%-]+$") then address = "127.0.0.1" end
  local port = math.floor(tonumber(c.port) or 5900)
  if port < 1 or port > 65535 then port = 5900 end
  local output = tostring(c.output or "")
  if not output:match("^[%w%._%-]*$") then output = "" end
  cfg = {
    address = address,
    port = port,
    output = output,
    view_only = c.view_only == true,
    autostart = c.autostart == true,
  }
  check(function()
    if state == "running" then
      -- Changed settings: started again with them (a shell restart changes nothing).
      if (jantar.load("command") or "") ~= command() then stop(start) end
    elseif state == "stopped" and cfg.autostart then
      start()
    end
  end)
  jantar.timer(every, tick)
end

function toggle()
  if state == "running" then
    stop()
  elseif state == "stopped" then
    start()
  end
end

function p.click(button)
  if button == "middle" then
    if state == "running" and not busy then
      jantar.run("wayvncctl -S " .. SOCKET .. " output-cycle", function() end)
    end
  elseif busy then
    pending = not pending
  else
    toggle()
  end
end

function p.view(place)
  if state == nil then return nil end
  local n = #clients
  if place == "desktop" then
    local lines = { state == "missing" and tr("missing") or tr(state) }
    if state == "running" then
      lines[#lines + 1] = string.format("%s:%d", cfg.address, cfg.port)
      lines[#lines + 1] = string.format(tr("viewers"), n)
      for i = 1, math.min(n, 3) do
        local c = clients[i]
        if type(c) == "table" and c.hostname then lines[#lines + 1] = tostring(c.hostname) end
      end
      if cfg.view_only then lines[#lines + 1] = tr("viewonly") end
      if exposed() then lines[#lines + 1] = tr("noauth") end
    end
    return { text = "VNC", lines = lines, dim = state ~= "running" }
  end
  local text = "VNC"
  if state == "running" and n > 0 then text = string.format("VNC %d", n) end
  if exposed() then text = text .. " !" end
  return { text = text, dim = state ~= "running" }
end

return p
