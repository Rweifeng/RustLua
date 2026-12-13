-- M92-05 垂直切片：3D 角色控制器 + 第三人称相机 + 动画速度。
--
-- 这个实体脚本只做"输入 → character 命令"，不自己算重力/斜坡/台阶：
-- 那些在固定步的 Rust 控制器里，30/60/144 Hz 下可复现（engine 的 character 测试）。
--
-- 操作：WASD 移动 · Shift 加速 · Space 跳跃 · 相机由 character.camera_pose 跟随。
--
-- 注意：每实体脚本的钩子是**全局函数**（引擎从 VM 的 `_G` 取，不读模块表）。
-- M92-07 验收时发现这里曾写成 `M.on_update`，于是 `api_character` 场景的控制器
-- 从未执行（画面只是待机动画）；改回全局钩子后 WASD/跳跃/相机才真的接上。

local CAMERA_NAME = "Camera3d"
local camera_id = nil

local function camera_entity()
    if camera_id and entity.is_alive(camera_id) then
        return camera_id
    end
    camera_id = entity.find(CAMERA_NAME)
    return camera_id
end

function on_update(id, _dt)
    local x, z = 0.0, 0.0
    if input.is_down("w") then z = z + 1.0 end
    if input.is_down("s") then z = z - 1.0 end
    if input.is_down("d") then x = x + 1.0 end
    if input.is_down("a") then x = x - 1.0 end
    character.set_move(id, x, z, input.is_down("shiftleft"))
    if input.just_pressed("space") then
        character.jump(id)
    end

    -- 移动时让 Idle 片段稍微加快，停下恢复；演示"动画速度"接口。
    local moving = x ~= 0.0 or z ~= 0.0
    animation3d.set_speed(id, moving and 1.4 or 1.0)

    local cam = camera_entity()
    if cam then
        local pose = character.camera_pose(id, 6.5, 1.4, 0.0, 0.35)
        camera.set(cam, pose.px, pose.py, pose.pz, pose.tx, pose.ty, pose.tz)
    end

    local state = character.state(id)
    world_text.attach(
        id,
        string.format(
            "text=character grounded=%s y=%.2f;font_size=12;color=0.65,0.95,0.75;offset=0,40;centered=true",
            tostring(state.grounded),
            state.y
        )
    )
end
