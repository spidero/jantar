-- Battery charge from /sys/class/power_supply (hidden without a battery).
-- [plugins.battery] interval = 30   (seconds)
--                   low = 15        (percent: below it shown faded, with "!")
local p = {}
local every, low, text, dim = 30, 15, nil, false

local function read(path)
  local s = jantar.read(path)
  return s and s:match("^%s*(.-)%s*$")
end

-- Short word for "battery" in each interface language.
local words = { pl = "Bat.", de = "Akku", es = "Bat.", lt = "Bat.", lv = "Bat.", et = "Aku", nb = "Batt." }

local function tick()
  text = nil
  for _, name in ipairs({ "BAT0", "BAT1", "BAT2", "battery", "CMB0" }) do
    local dir = "/sys/class/power_supply/" .. name .. "/"
    local capacity = tonumber(read(dir .. "capacity") or "")
    if capacity then
      local status = read(dir .. "status") or ""
      local charging = status == "Charging" or status == "Full"
      local word = words[jantar.lang()] or "Bat"
      text = string.format("%s %d%%%s", word, capacity, charging and " +" or "")
      dim = capacity <= low and not charging
      if dim then text = text .. " !" end
      break
    end
  end
  jantar.timer(every, tick)
end

function p.init(cfg)
  every = math.max(tonumber(cfg.interval) or 30, 5)
  low = tonumber(cfg.low) or 15
  tick()
end

function p.view()
  if not text then return nil end
  return { text = text, dim = dim }
end

return p
