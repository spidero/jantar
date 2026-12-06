-- CPU load in percent, from /proc/stat.
-- [plugins.cpu] interval = 2   (seconds, at least 1)
local p = {}
local every, last, text = 2, nil, ""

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
      text = string.format("CPU %d%%", math.floor(100 * (busy - last[1]) / (total - last[2]) + 0.5))
    end
    last = { busy, total }
  end
  jantar.timer(every, tick)
end

function p.init(cfg)
  every = math.max(tonumber(cfg.interval) or 2, 1)
  tick()
end

function p.view()
  if text == "" then return nil end
  return text
end

return p
