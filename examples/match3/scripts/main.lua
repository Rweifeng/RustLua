-- 《星糖消消乐》工程入口：由引擎回调驱动纯逻辑内核与动态 UI 胶水。
local core = require("match3_core")
local game = require("match3_game")

function on_create()
    game.on_create()
end

function update()
    return game.update()
end

function on_destroy()
    game.on_destroy()
end

-- 无头自检入口：读回内核确定性行为。
function __match3_self_test()
    return core.self_test()
end
