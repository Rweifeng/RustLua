-- 标题场景：3D 展示位 + 主菜单（场景 UI 按钮）+ 动态状态行。
local M = {}

local HERO = "HeroShowcase"
local spin = 0.0
local notice = ""
local resume_ready = false

local function set_hero_yaw(yaw)
    local id = entity.find(HERO)
    if not id then
        return
    end
    local t = transform3d.get(id)
    local half = yaw * 0.5
    transform3d.set(id, t.x, t.y, t.z, 0.0, math.sin(half), 0.0, math.cos(half), t.sx, t.sy, t.sz)
end

local function inspect_save()
    local loaded = save.load()
    local run = loaded and save.blob_read("run") or nil
    resume_ready = run ~= nil
    if resume_ready then
        notice = string.format(
            "Saved run: %d/3 shards, %d vitality, %.1fs",
            run.shards or 0,
            math.floor((run.hp or 100) + 0.5),
            run.elapsed or 0
        )
    else
        notice = "No saved run yet - press Enter to begin a new expedition"
    end
end

function M.on_create()
    spin = 0.0
    inspect_save()
    log.info(string.format("game_slice title: resume_ready=%s", tostring(resume_ready)))
end

function M.start_new()
    save.clear()
    save.commit()
    map.state_clear("resume")
    scene.load("arena")
end

function M.continue_run()
    local loaded = save.load()
    if not loaded then
        notice = "No saved run to continue"
        return
    end
    map.state("resume", "1")
    scene.load("arena")
end

function M.on_click(name)
    if name == "StartButton" or name == "StartLabel" then
        M.start_new()
        return true
    elseif name == "ContinueButton" or name == "ContinueLabel" then
        M.continue_run()
        return true
    elseif name == "QuitButton" or name == "QuitLabel" then
        app.quit()
        return true
    end
    log.warn("game_slice title: unknown button " .. tostring(name))
    return false
end

function M.update()
    spin = spin + 0.7 * time.delta()
    set_hero_yaw(math.sin(spin) * 0.55)
    ui.panel("title_notice_panel", 80, 372, 520, 44, 0.05, 0.07, 0.10, 0.62)
    ui.text_at("title_notice", 94, 385, notice, 1.0, 14)
    if input.just_pressed("enter") then
        M.start_new()
        return "title:start"
    elseif input.just_pressed("c") then
        M.continue_run()
        return "title:continue"
    elseif input.just_pressed("q") then
        app.quit()
        return "title:quit"
    end
    return "title"
end

function M.on_frame(_dt)
    set_hero_yaw(math.sin(spin) * 0.55)
end

function M.on_destroy()
end

function M.state()
    return {
        scene = "title",
        phase = "menu",
        resume_ready = resume_ready,
        notice = notice,
    }
end

return M
