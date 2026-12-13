-- 工程入口：只转发生命周期；场景分发在 `router.lua`，玩法在 `arena.lua` / `title.lua`。
--
-- 引擎回调契约：on_create / update / on_frame / on_destroy / on_click /
-- on_pause / on_resume。工程级脚本被热重载时，候选 VM 会重新 require 所有模块，
-- 因此改 `router.lua` 里 require 到的文件后，只要触发一次工程级重载就能生效
-- （引擎按入口脚本指纹判定，见 docs/19）。
local route = require("router")

function on_create()
    -- 命名动作来自工程 `settings.toml` 的 `[input] map`；读不到时退回物理键。
    pcall(input.load_settings)
    route.on_create()
end

function update()
    return route.update()
end

function on_frame(dt)
    route.on_frame(dt)
end

function on_destroy()
    route.on_destroy()
end

function on_click(name)
    return route.on_click(name)
end

function on_pause()
    route.on_pause()
end

function on_resume()
    route.on_resume()
end

--- 验收/诊断探针：返回当前场景的玩法状态（引擎测试与编辑器控制台共用）。
function __game_slice_state()
    return route.state()
end

--- 验收/诊断探针：显式触发一次菜单按钮（等价于点击同名 UI 实体）。
function __game_slice_click(name)
    return route.on_click(name)
end
