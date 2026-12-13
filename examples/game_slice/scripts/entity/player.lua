-- 玩家控制：输入 → `character` 命令；相机跟随；移动时切到 Running_A。
--
-- 每实体脚本的钩子是**全局函数** `on_spawn(id)` / `on_update(id, dt)`（引擎从 VM 的
-- `_G` 取，模块表返回 `M` 不会被调用）。这些参数改完只要触发一次实体脚本热重载
-- 就生效（按文件指纹重载，见 docs/19）。
local CAMERA_NAME = "Camera3d"
local RUN_CLIP = "Running_A"
local IDLE_CLIP = "Idle"
local MOVE_SPEED_BOOST = 1.0

local camera_id = nil
local clip = "Idle"

local function camera_entity()
    if camera_id and entity.is_alive(camera_id) then
        return camera_id
    end
    camera_id = entity.find(CAMERA_NAME)
    return camera_id
end

local function has_clip(id, name)
    local ok, clips = pcall(animation3d.list, id)
    if not ok or type(clips) ~= "table" then
        return false
    end
    for _, value in ipairs(clips) do
        if value == name then
            return true
        end
    end
    return false
end

local function update_clip(id, moving)
    local want = (moving and has_clip(id, RUN_CLIP)) and RUN_CLIP or IDLE_CLIP
    if want ~= clip then
        clip = want
        animation3d.set(id, want)
    end
end

local function follow_camera(id)
    local cam = camera_entity()
    if not cam then
        return
    end
    local pose = character.camera_pose(id, 6.8, 1.5, 0.0, 0.32)
    camera.set(cam, pose.px, pose.py, pose.pz, pose.tx, pose.ty, pose.tz)
end

function on_spawn(id)
    clip = IDLE_CLIP
    follow_camera(id)
end

function on_update(id, dt)
    if map.state("arena_paused") == "1" or map.state("arena_over") == "1" then
        character.stop(id)
        follow_camera(id)
        return
    end
    local x, z = 0.0, 0.0
    if input.action("move_forward") or input.is_down("w") then
        z = z + MOVE_SPEED_BOOST
    end
    if input.action("move_back") or input.is_down("s") then
        z = z - MOVE_SPEED_BOOST
    end
    if input.action("move_right") or input.is_down("d") then
        x = x + MOVE_SPEED_BOOST
    end
    if input.action("move_left") or input.is_down("a") then
        x = x - MOVE_SPEED_BOOST
    end
    local sprint = input.action("sprint") or input.is_down("shiftleft")
    character.set_move(id, x, z, sprint)
    if (input.action_pressed("jump") or input.just_pressed("space")) and character.state(id).grounded then
        character.jump(id)
    end
    update_clip(id, x ~= 0.0 or z ~= 0.0)
    follow_camera(id)
    local state = character.state(id)
    world_text.attach(
        id,
        string.format(
            "text=grounded=%s y=%.2f;font_size=12;color=0.65,0.95,0.75;offset=0,42;centered=true",
            tostring(state.grounded),
            state.y
        )
    )
end

function on_despawn(_id)
    camera_id = nil
end
