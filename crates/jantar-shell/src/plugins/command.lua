-- The "command" plugin: [plugins.<name>] with
--   command  = "..."    shown: the first line of its output
--   interval = 5        seconds between runs (at least 1; 0 = once)
--   click    = "..."    started on a left click (optional)
--   icon     = "..."    an icon name or path (optional)
local p = {}
local cfg, text, failed = {}, "", false

local function tick()
  jantar.run(cfg.command, function(out, code)
    text = (out:match("[^\n]*") or ""):sub(1, 200)
    failed = code ~= 0
    local every = tonumber(cfg.interval) or 5
    if every > 0 then jantar.timer(math.max(every, 1), tick) end
  end)
end

function p.init(c)
  cfg = c
  tick()
end

function p.view()
  if text == "" and not cfg.icon then return nil end
  return { text = text, icon = cfg.icon, dim = failed }
end

function p.click(button)
  if button == "left" and cfg.click then jantar.spawn(cfg.click) end
end

return p
