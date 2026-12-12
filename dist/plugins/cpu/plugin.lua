-- CPU load in percent, from /proc/stat.
-- [plugins.cpu] interval = 2   (seconds, at least 1)
--               graph = true   (a small chart on the panel; a tile always has one)
local p = {}
local every, last, text, load, show_graph = 2, nil, "", nil, false
local history = {}

-- Busy and total jiffies of all CPUs.
local function sample()
  local stat = jantar.read("/proc/stat") or ""
  local f = {}
  for n in stat:match("^cpu%s+([^\n]*)"):gmatch("%d+") do f[#f + 1] = tonumber(n) end
  local total = 0
  for _, v in ipairs(f) do total = total + v end
  -- idle + iowait
  return total - (f[4] or 0) - (f[5] or 0), total
end

local function tick()
  local ok, busy, total = pcall(sample)
  if ok then
    if last and total > last[2] then
      load = (busy - last[1]) / (total - last[2])
      text = string.format("CPU %d%%", math.floor(100 * load + 0.5))
      history[#history + 1] = load
      if #history > 30 then table.remove(history, 1) end
    end
    last = { busy, total }
  end
  jantar.timer(every, tick)
end

function p.init(cfg)
  every = math.max(tonumber(cfg.interval) or 2, 1)
  show_graph = cfg.graph == true
  tick()
end

function p.view(place)
  if text == "" then return nil end
  if place == "desktop" then
    return { text = string.format("%d%%", math.floor(100 * load + 0.5)), value = load, graph = history }
  end
  if not show_graph then return text end
  return { text = text, graph = history }
end

return p
