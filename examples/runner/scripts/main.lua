-- 《星轨跃迁》工程入口：由引擎回调驱动固定步内核与分层动态 UI。
local core = require("runner_core")
local game = require("runner_game")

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
function __runner_self_test()
    return core.self_test()
end
