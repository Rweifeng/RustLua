-- api_3d：3D 渲染（PBR / IBL / 骨骼动画）与 3D 物理的分步 Lab。
--
-- 这个场景想证明的事，每一条都能在舞台里读出来：
--   ① 场景由 `StudioEnvironment`（IBL 环境贴图）+ 方向光 + PBR 网格组成，环境本身就是一份实体；
--   ② `transform3d.get` 是**局部值**、`transform3d.world` 是**世界值**：`OrbitTriangle` 是
--      `Ground` 的子实体，父移动时子的局部值一字不变，世界值跟着父走（组织关系下父链组合
--      由 `world` 现算，所以开场两者相等、父一动就分叉）；
--   ③ 骨骼剪辑名是运行期事实：`animation3d.list` 读清单，`animation3d.set` 切换（切换即重播），
--      `set_paused` / `paused` / `time` 是三个独立读数；
--   ④ 3D 物理：速度是唯一入口（`set_velocity` 后 `get_velocity` 立刻读回），CCD 开关存在
--      刚体上，`raycast` / `overlap` / `events` 是三种不同粒度的查询；
--   ⑤ `entity.spawn` 造出来的裸实体没有变换，`transform3d.attach` 给它补一份之后才可读写。
--
-- 交互键（框架保留的 SPACE / 方向键 / R / F / F5 / 数字键一律不碰）：
--   A / D 逐条切骨骼剪辑   P 暂停/继续   S 轻推子实体
--   V 把 CCD 探针射向地面   C 开关 CCD   B 开关 3D 碰撞体线框
--
-- 自检约定：`enter` 会把场地（父/子/球/探针/线框）全部复位，因此读者先乱按再按 F5 仍全绿。
-- 物理步进由宿主每帧模拟，自检里只读回 `enter` 写入的值（或带容差的形状），不去赌模拟结果。
local lab = require("lab")

local M = {}

-- 实体名（与 `scenes/api_3d.scene` 一致）。
local GROUND = "Ground"
local CHILD = "OrbitTriangle"
local WARRIOR = "SkeletonWarrior"
local BALL = "BounceSphere"
local CAPSULE = "CapsuleSensor"
local PROBE = "CcdProbe"
local ENV = "StudioEnvironment"
local SUN = "Sun"
local CAMERA_NAME = "Camera3d"
local ATTACH_NAME = "AttachProbe3d"

-- 导航演示：一张 12x12 的 XZ 网格（世界范围 [-12,12]，格子 2.0），
-- x=6 的竖墙只在 z=5 留一个门——4 向 A* 必须绕到那个门。
local NAV_NAME = "Lab3dNav"
local NAV_SIZE = 12
local NAV_CELL = 2.0
local NAV_ORIGIN = -12.0
local NAV_RUNNER = "NavRunner3d"

-- 演示常量。
local BALL_HOME = { x = 0.0, y = 2.2, z = 0.0 }
local PROBE_HOME = { x = 0.0, y = 1.4, z = 0.0 }
local CHILD_HOME = { x = 1.6, y = 0.05, z = 0.0 }
local PROBE_SHOT = 22.0 -- V 键：高速撞地面，用来对照 CCD 开/关

-- 运行期状态（自检与交互共用；`enter` 负责把它们复位）。
local elapsed = 0
local clips = {}
local clip_index = 1
local probe_entity = nil
local probe_attached = false
local debug_on = false
-- 特效预设（M96）：进入 `effect_overlay` 步骤时打开，离开时**不停**——让读者能看着它
-- 跨步骤继续播；想停就 `render.stop_effect()`。
local effect_playing = false
local env_id = nil
local sun_id = nil
local warrior_id = nil

-- 网格体积风/温度场的演示读数（`enter` 负责填，`check` 只读）。
local grid_state = "none"
local grid_info = nil
local grid_info_after = nil
local grid_ok = false
local grid_params_ok = false
local grid_heat_ok = false
local grid_push_ok = false
local grid_cell_temp_ok = false
local grid_cell_vel_ok = false
local grid_outside_ok = false
local grid_ax, grid_ay, grid_az = 0, 0, 0
local grid_cx, grid_cy, grid_cz = 0, 0, 0
local grid_ax2, grid_ay2, grid_az2 = 0, 0, 0

-- 导航网格与"在 XZ 平面上跟着路径走"的运行期实体。
local nav_id = nil
local nav_info = nil
local nav_cells, nav_world = nil, nil
local nav_destroyed = false
local nav_runner = nil
local nav_flow_state, nav_flow_step = nil, nil

--- `entity.find` + 存活校验：缺实体时返回 nil，调用方据此跳过而不是让 API 报错。
local function live(name)
    local id = entity.find(name)
    if id and entity.is_alive(id) then
        return id
    end
    return nil
end

local function dash(value)
    if value == nil then
        return "-"
    end
    return tostring(value)
end

--- 运行期实体只在模块活着时存在；重复进入步骤时复用同一个，避免每次 enter 都造一个。
local function ensure_probe()
    if probe_entity and entity.is_alive(probe_entity) then
        return probe_entity
    end
    probe_entity = entity.spawn(ATTACH_NAME)
    return probe_entity
end

--- 导航演示自己的跑者：不复用 AttachProbe3d，否则会先给它附上 Transform3D，
--- 让 "Spawn + attach" 步骤的 `attach` 返回值变成 false。
local function ensure_nav_runner()
    if nav_runner and entity.is_alive(nav_runner) then
        return nav_runner
    end
    nav_runner = entity.spawn(NAV_RUNNER)
    if nav_runner then
        transform3d.attach(nav_runner)
    end
    return nav_runner
end

-- 高度场演示体：放在 (60, -1, 60) 的场外角落，向下射线能从 6 单位外打中；
-- 离 Ground/球/探针足够远，不会改变同一场景里的其它射线/重叠读数。
local HEIGHTFIELD_NAME = "HeightfieldProbe"
local heightfield_entity = nil
local heightfield_added = false

local function ensure_heightfield()
    if heightfield_entity and entity.is_alive(heightfield_entity) then
        return heightfield_entity
    end
    heightfield_entity = entity.spawn(HEIGHTFIELD_NAME)
    if heightfield_entity then
        transform3d.attach(heightfield_entity)
    end
    return heightfield_entity
end

--- 逐格碰撞体演示体：区域从 (80, 0, 80) 起、**沿 x 只有 1 格厚**（1×3×3，格边 1）。
--- 厚度只有 1 是判据的前提：横向射线（沿 +x）穿过的那一列里只有一格，挖掉它射线才过得去；
--- 若沿射线方向有几格厚，前面那格照样挡住，就测不出「挖」在物理侧生效。
--- 位置离 Ground/球/高度场（占 60..64）足够远，不会改变同一场景里的其它射线读数。
local CELLS_PROBE_NAME = "CellsProbe"
local cells_probe_entity = nil
local cells_probe_boxes = 0

local function ensure_cells_probe()
    if cells_probe_entity and entity.is_alive(cells_probe_entity) then
        return cells_probe_entity
    end
    cells_probe_entity = entity.spawn(CELLS_PROBE_NAME)
    if cells_probe_entity then
        transform3d.attach(cells_probe_entity)
    end
    return cells_probe_entity
end

--- 与 `cells3d.build` 同一张 opts：渲染与物理吃同一份位图。
local function cells_opts(solids)
    return {
        cell = 1.0, x = 80.0, y = 0.0, z = 80.0, w = 1, h = 3, d = 3,
        solids = solids,
    }
end

--- 建网格、加墙、留门，然后一次算齐格子路径（含两端）与世界路径。
--- 同名 create 是**替换**：反复进入步骤不会漏网格，id 也保持不变。
local function build_nav()
    nav_id = nav.create_grid(NAV_NAME, NAV_SIZE, NAV_SIZE, NAV_CELL, NAV_ORIGIN, NAV_ORIGIN)
    for y = 0, NAV_SIZE - 1 do
        nav.set_blocked(nav_id, 6, y, true)
    end
    nav.set_blocked(nav_id, 6, 5, false)
    nav_info = nav.grid_info(nav_id)
    nav_cells = nav.find_path(nav_id, 0, 0, NAV_SIZE - 1, NAV_SIZE - 1, false)
    -- 世界路径的端点就是两端的格心：(-11,-11) 与 (11,11)。
    nav_world = nav.find_world_path(nav_id, -11.0, -11.0, 11.0, 11.0, false)
    -- 动态障碍是独立覆盖层：清掉它不会动上面那堵静态墙。
    nav.set_dynamic_blocked(nav_id, 3, 3, true)
    nav.clear_dynamic(nav_id)
    -- 流场：目标就是上面的终点格心，预算足够一次建完（12x12 远小于默认 4096）。
    nav.set_flow_goal(nav_id, 11.0, 11.0)
    nav_flow_state = nav.update_flow(nav_id, 4096)
    nav_flow_step = nav.flow_vector(nav_id, -11.0, -11.0)
    local temp = nav.create_grid(NAV_NAME .. "Temp", 2, 2, 1.0, 0.0, 0.0)
    nav_destroyed = nav.destroy_grid(temp)
end

--- 剪辑清单来自运行期（`animation3d.list`），不靠写死的名字：
--- 场景组件里的 `clip=Idle` 只负责"开局播哪一条"。
local function load_clips()
    clips = {}
    clip_index = 1
    local warrior = live(WARRIOR)
    if not warrior then
        return
    end
    local listed = lab.try(animation3d.list, warrior)
    if type(listed) == "table" then
        clips = listed
    end
end

-- 前向声明：`reset_world` 会调用渲染调参复位，而实现放在展廊辅助函数区（后面才定义）。
local reset_render_fields

--- 场地复位：把本演示会改的 3D 状态全部写回确定值。
--- 自检对每一步都先走 `enter`，因此这里必须覆盖"读者刚才按过的所有键"。
local function reset_world()
    elapsed = 0
    debug_on = false

    local ground = live(GROUND)
    if ground then
        -- 父实体回到单位变换：子的局部值此时恰好等于世界值，便于对照。
        transform3d.set(ground, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1)
    end
    local child = live(CHILD)
    if child then
        transform3d.set(child, CHILD_HOME.x, CHILD_HOME.y, CHILD_HOME.z, 0, 0, 0, 1, 1, 1, 1)
    end
    local ball = live(BALL)
    if ball then
        physics3d.set_position(ball, BALL_HOME.x, BALL_HOME.y, BALL_HOME.z)
        physics3d.set_velocity(ball, 0, 0, 0)
    end
    local probe = live(PROBE)
    if probe then
        physics3d.set_position(probe, PROBE_HOME.x, PROBE_HOME.y, PROBE_HOME.z)
        physics3d.set_velocity(probe, 0, 0, 0)
        physics3d.set_ccd(probe, false)
    end
    -- 调试线框是"开一次即持续生效"的登记请求：复位时显式关掉，B 键才有确定起点。
    lab.try(physics3d.debug_draw, false)
    -- 相机与渲染调参也是"上一步可能改过"的状态：一起回到开场档，按 R/F5 复位才完整。
    local cam = live(CAMERA_NAME)
    if cam then
        camera.set(cam, 0.0, 2.5, 6.0, 0.0, 1.0, 0.0, 60.0)
    end
    reset_render_fields()
end

-- 程序化 primitive（M82-A）：六种参数化几何哨兵，串就是全部输入、零外部素材。
-- 经 mesh.set 消费、mesh.get 逐字节读回；实例化经 mesh.set_batch 复用同一条几何缓存路径。
-- 这些实体只有 Transform3D + MeshRenderer（不带碰撞体），不改 physics_queries 的射线/重叠读数。
local PRIMITIVE_KINDS = {
    { name = "PrimBox", spec = "__primitive__?kind=box&w=1&h=1&d=1" },
    { name = "PrimSphere", spec = "__primitive__?kind=sphere&r=0.6&seg=16" },
    { name = "PrimCylinder", spec = "__primitive__?kind=cylinder&r=0.5&h=1&seg=16" },
    { name = "PrimCone", spec = "__primitive__?kind=cone&r=0.5&h=1&seg=16" },
    { name = "PrimTorus", spec = "__primitive__?kind=torus&R=0.5&r=0.2&seg=24&ring_seg=12" },
    { name = "PrimPlane", spec = "__primitive__?kind=plane&w=1.5&h=1.5" },
}
local PRIMITIVE_BATCH_NAME = "PrimBatch"
local primitive_ids = {}
local primitive_batch_id = nil
local primitive_batch_count = 0
local primitive_reject_kind = false
local primitive_reject_param = false
local primitive_reject_shape = false
local primitive_material_ok = false

--- 复用式 spawn：重复 enter 不重复造实体。六个排成一排（背景行），第七个收 4 份实例。
local function ensure_primitives()
    for i, row in ipairs(PRIMITIVE_KINDS) do
        local id = primitive_ids[i]
        if not (id and entity.is_alive(id)) then
            id = entity.spawn(row.name)
            primitive_ids[i] = id
            if id then
                transform3d.attach(id)
            end
        end
        if id and entity.is_alive(id) then
            transform3d.set(id, -3.75 + (i - 1) * 1.5, 1.0, -2.0, 0, 0, 0, 1, 1, 1, 1)
            mesh.set(id, row.spec)
        end
    end
    if not (primitive_batch_id and entity.is_alive(primitive_batch_id)) then
        primitive_batch_id = entity.spawn(PRIMITIVE_BATCH_NAME)
        if primitive_batch_id then
            transform3d.attach(primitive_batch_id)
        end
    end
    if primitive_batch_id and entity.is_alive(primitive_batch_id) then
        transform3d.set(primitive_batch_id, -1.8, 1.0, -4.0, 0, 0, 0, 1, 1, 1, 1)
        -- 实例化复用同一条 primitive 缓存路径：一个实体收 4 份球实例（渲染侧一次实例化绘制）。
        mesh.set_batch(primitive_batch_id, PRIMITIVE_KINDS[2].spec, {
            { x = 0.0, y = 0.0, z = 0.0 },
            { x = 1.2, y = 0.0, z = 0.0 },
            { x = 2.4, y = 0.0, z = 0.0 },
            { x = 3.6, y = 0.0, z = 0.0 },
        })
        primitive_batch_count = mesh.batch_count(primitive_batch_id)
    end
    -- 反面对照：非法 kind / 越界参数 / 缺 ? 的形状都必须在 mesh.set 当场被拒（不静默落空）。
    local probe = primitive_ids[1]
    if probe and entity.is_alive(probe) then
        primitive_reject_kind = not pcall(mesh.set, probe, "__primitive__?kind=pyramid")
        primitive_reject_param = not pcall(mesh.set, probe, "__primitive__?kind=box&w=0")
        primitive_reject_shape = not pcall(mesh.set, probe, "__primitive__nope")
        -- 3D 材质消费：程序化贴图当 base_color（哨兵键作材质），画到第 1 个 primitive 上。
        local tex = texture.generate({ kind = "checker", size = 16, scale = 2, colors = { { 255, 90, 90 }, { 90, 90, 255 } } })
        primitive_material_ok = mesh.set_material_texture(probe, tex) == true
    end
end

-- ===========================================================================
-- 渲染展廊（game_api 3.0）：把引擎里**只有渲染管线才有**的能力放到同一块画布里。
--
-- 为什么用运行期实体而不是写进 `api_3d.scene`：
--   * 地形/水面的 spec 串本身就是唯一状态（`__terrain__?…` / `__water__?…`），
--     运行时 `mesh.set` 与 `terrain3d.*` / `water3d.*` 采样吃同一份串；
--   * 展廊在场景外 (40,-1,40)，不改变 `Ground` 的物理射线/导航读数；
--   * `enter` 可重复执行，读者按 R 复位不会累积实体。
-- ===========================================================================
local LAND_ORIGIN = { x = 40.0, z = 40.0 }
local LAND_TERRAIN = "RenderTerrain"
local LAND_WATER = "RenderWater"
local LAND_TERRAIN_SPEC = "__terrain__?size=48&res=48&amp=0.8&seed=7&detail=64"
local LAND_WATER_SPEC = "__water__?size=20&res=16&y=0.55&amp=0.02&seed=3"

-- 五个 PBR 物体各走一条材质分支：金属/粗糙/emissive/alpha-blend。
-- 它们都是参数化 primitive（零外部网格），材质来自工程里的 `.material`。
local LAND_OBJECTS = {
    { name = "RenderMetalSmooth", x = 37.0, y = 2.2, z = 40.0, spec = "__primitive__?kind=sphere&r=1&seg=32", material = "assets/materials/p3-r03-metal-smooth.material" },
    { name = "RenderMetalRough", x = 40.0, y = 2.2, z = 37.0, spec = "__primitive__?kind=sphere&r=1&seg=32", material = "assets/materials/p3-e02-m1-r09.material" },
    { name = "RenderEmissiveCone", x = 40.0, y = 1.0, z = 43.0, spec = "__primitive__?kind=cone&r=0.8&h=1.6&seg=16", material = "assets/materials/p3-r02-emissive.material" },
    { name = "RenderBlendBox", x = 43.0, y = 1.6, z = 43.0, spec = "__primitive__?kind=box&w=1.4&h=1.4&d=1.4", material = "assets/materials/p3-r02-alpha-blend-a.material" },
    { name = "RenderTorus", x = 43.0, y = 2.2, z = 40.0, spec = "__primitive__?kind=torus&R=0.9&r=0.3&seg=24&ring_seg=12", material = "assets/materials/p3-e02-m0-r09.material" },
}

local landscape_ids = {}
local landscape_objects = {}
local landscape_terrain = nil
local landscape_water = nil

--- 复用式 spawn：展廊实体只在模块活着时存在，重复 `enter` 不重复造。
local function ensure_landscape_entity(name, x, y, z)
    local id = landscape_ids[name]
    if not (id and entity.is_alive(id)) then
        id = entity.spawn(name)
        landscape_ids[name] = id
        if id then
            transform3d.attach(id)
        end
    end
    if id and entity.is_alive(id) then
        transform3d.set(id, x, y, z, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0)
    end
    return id
end

--- 架起展廊：地形 + 水面 + 五个材质分支 + 相机移到俯视展廊的位置。
local function ensure_landscape()
    landscape_terrain = ensure_landscape_entity(LAND_TERRAIN, LAND_ORIGIN.x, -1.2, LAND_ORIGIN.z)
    if landscape_terrain then
        mesh.set(landscape_terrain, LAND_TERRAIN_SPEC)
    end
    landscape_water = ensure_landscape_entity(LAND_WATER, LAND_ORIGIN.x, 0.55, LAND_ORIGIN.z)
    if landscape_water then
        mesh.set(landscape_water, LAND_WATER_SPEC)
    end
    landscape_objects = {}
    for _, row in ipairs(LAND_OBJECTS) do
        local id = ensure_landscape_entity(row.name, row.x, row.y, row.z)
        if id then
            mesh.set(id, row.spec)
            if row.material then
                mesh.set_material(id, row.material)
            end
            landscape_objects[#landscape_objects + 1] = id
        end
    end
    local cam = live(CAMERA_NAME)
    if cam then
        camera.set(cam, 52.0, 6.5, 52.0, LAND_ORIGIN.x, 1.5, LAND_ORIGIN.z, 55.0)
    end
    return landscape_terrain, landscape_water
end

--- 让展廊物体慢慢自转：材质高光/IBL 反射随转动变化，读者能看出 PBR 在动。
local function spin_landscape(seconds)
    for i, id in ipairs(landscape_objects) do
        if entity.is_alive(id) then
            local row = LAND_OBJECTS[i]
            local angle = seconds * (0.6 + i * 0.12)
            transform3d.set(
                id,
                row.x,
                row.y,
                row.z,
                0.0,
                math.sin(angle / 2),
                0.0,
                math.cos(angle / 2),
                1.0,
                1.0,
                1.0
            )
        end
    end
end

--- 把渲染调参复位到引擎默认档：否则上一步的雾/曝光/水色会带进下一步。
reset_render_fields = function()
    if not render.set_fog then
        return
    end
    render.set_fog(0.0)
    render.set_flash(0.0)
    render.set_exposure(0.0)
    render.set_ripple(0.0, 0.0)
    render.set_surface_cover(0.0, 0.0)
    render.set_post_fx(0.0, 0.0)
    render.set_post_effects({
        ssao = false,
        ssr = false,
        contact_shadows = false,
        bloom = false,
        god_rays = false,
        point_shadows = false,
    })
    render.set_water_tint(1.0, 1.0, 1.0, 0.0)
    render.set_cloud_coverage(0.4)
    render.set_cloud_speed(0.3)
    render.set_cloud_base(120.0)
    render.set_cloud_shadow_strength(0.0)
    render.set_water_refract_steps(0)
    render.set_shadow_caster_distance(1000)
    render.set_clip_cap(0.0)
    render.set_clip_cap_both_sides(false)
    render.set_quality(1)
    render.set_effect_time(0.0)
    render.set_effect_params(0, 0.0025, 0.0, 0.0, 0.0)
    render.set_effect_params(1, 1.0, 0.42, 0.08, 0.0)
end

--- 逐格网格的可见形态：`cells3d.build` 的 spec 直接交给 `mesh.set`，
--- 与 `cells3d.*` 采样吃同一份位图（挖掉中心那格 → 六个内壁面可见）。
local VOXEL_NAME = "RenderVoxelCells"
local voxel_entity = nil
local voxel_spec = nil
local voxel_dug = nil

local function ensure_voxel_cells()
    local solids = {}
    for index = 0, 26 do
        solids[index + 1] = index
    end
    voxel_spec = cells3d.build({ cell = 1.0, x = 0, y = 0, z = 0, w = 3, h = 3, d = 3, solids = solids })
    voxel_dug = cells3d.dig(voxel_spec, 13)
    if not (voxel_entity and entity.is_alive(voxel_entity)) then
        voxel_entity = entity.spawn(VOXEL_NAME)
        if voxel_entity then
            transform3d.attach(voxel_entity)
        end
    end
    if voxel_entity and entity.is_alive(voxel_entity) then
        transform3d.set(voxel_entity, 34.0, 0.5, 46.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0)
        mesh.set(voxel_entity, voxel_dug)
    end
    return voxel_spec
end

local steps = {
    {
        id = "environment_ibl",
        title = "PBR + IBL",
        claim = "StudioEnvironment 的 IBL、太阳方向光与 PBR 网格共同构成 3D 视图；A/D 切骨骼剪辑",
        api = { "entity.find", "entity.is_alive" },
        code = "entity.find('StudioEnvironment'); entity.is_alive(warrior)",
        enter = function()
            reset_world()
            env_id = live(ENV)
            sun_id = live(SUN)
            warrior_id = live(WARRIOR)
        end,
        run = function()
            lab.note("StudioEnvironment / Sun / SkeletonWarrior 都在场景里，PBR 网格共用同一份光照")
        end,
        read = function()
            return {
                environment = env_id or "-",
                sun = sun_id or "-",
                warrior = warrior_id or "-",
                clips = #clips,
            }
        end,
        check = function(t)
            t:ok(env_id ~= nil and entity.is_alive(env_id), "StudioEnvironment exists")
            t:ok(sun_id ~= nil and entity.is_alive(sun_id), "Sun light exists")
            t:ok(warrior_id ~= nil and entity.is_alive(warrior_id), "skinned warrior exists")
        end,
    },
    {
        id = "render_landscape",
        title = "Terrain / Water / PBR",
        claim = "同一块画布上同时有参数化地形（高度场 + 四层 splat + 内嵌贴图）、连续水面（波法线/菲涅尔/天空反射）与五种材质分支的 PBR 物体；相机位置由运行期 camera.set 给出",
        api = {
            "entity.spawn",
            "transform3d.attach",
            "transform3d.set",
            "mesh.set",
            "mesh.set_material",
            "mesh.get",
            "camera.set",
            "camera.get",
            "terrain3d.height_at",
            "water3d.level",
        },
        code = "mesh.set(e, '__terrain__?size=48&res=48&amp=0.8&seed=7&detail=64'); mesh.set(w, '__water__?size=20&res=16&y=0.55'); camera.set(cam, 52,6.5,52, 40,1.5,40, 55)",
        enter = function()
            reset_world()
            ensure_landscape()
        end,
        run = function(dt)
            elapsed = elapsed + dt
            spin_landscape(elapsed)
            lab.note("地形 48m / 水面 20m / 5 个 PBR 材质分支；物体缓慢自转，高光与 IBL 反射随之变化")
        end,
        read = function()
            local cam = live(CAMERA_NAME)
            local view = cam and lab.try(camera.get, cam) or nil
            return {
                { "terrain", landscape_terrain and mesh.get(landscape_terrain) or "-" },
                { "water", landscape_water and mesh.get(landscape_water) or "-" },
                { "objects", #landscape_objects },
                { "cam x", view and string.format("%.1f", view.x) or "-" },
                { "cam fov", view and string.format("%.1f", view.fov) or "-" },
                { "terrain h", string.format("%.2f", terrain3d.height_at(LAND_TERRAIN_SPEC, 0, 0)) },
                { "water y", string.format("%.2f", water3d.level(LAND_WATER_SPEC)) },
            }
        end,
        check = function(t)
            t:ok(landscape_terrain ~= nil and entity.is_alive(landscape_terrain), "terrain entity exists")
            t:ok(landscape_water ~= nil and entity.is_alive(landscape_water), "water entity exists")
            t:eq(mesh.get(landscape_terrain), LAND_TERRAIN_SPEC, "terrain mesh path round-trips")
            t:eq(mesh.get(landscape_water), LAND_WATER_SPEC, "water mesh path round-trips")
            t:eq(#landscape_objects, #LAND_OBJECTS, "every PBR object spawned")
            local cam = live(CAMERA_NAME)
            local view = cam and lab.try(camera.get, cam) or nil
            t:ok(view ~= nil, "camera.get reads the active camera")
            if view then
                t:near(view.x, 52.0, 1e-3, "camera moved to the landscape")
                t:near(view.fov, 55.0, 1e-3, "camera fov follows the call")
            end
        end,
    },
    {
        id = "render_pipeline",
        title = "Render pipeline",
        claim = "雾/云/水色/曝光/闪光/积雪/后处理是同一个运行期管线里的逐项标量：合法值返回 true，越界返回 (false, 原因)，render.stats 读出上一帧的绘制量",
        api = {
            "render.set_fog",
            "render.set_fog_color",
            "render.set_cloud_coverage",
            "render.set_cloud_speed",
            "render.set_cloud_base",
            "render.set_cloud_shadow_strength",
            "render.set_water_tint",
            "render.set_surface_cover",
            "render.set_exposure",
            "render.set_flash",
            "render.set_ripple",
            "render.set_post_fx",
            "render.set_post_effects",
            "render.post_effects",
            "render.set_water_refract_steps",
            "render.set_shadow_caster_distance",
            "render.set_quality",
            "render.stats",
        },
        code = "render.set_fog(0.004); render.set_cloud_coverage(0.55); render.set_exposure(0.4); render.set_quality(2); render.set_post_effects({ bloom = true }); s = render.stats()",
        enter = function()
            reset_world()
            ensure_landscape()
        end,
        run = function(dt)
            elapsed = elapsed + dt
            spin_landscape(elapsed)
            -- 雾/云随时间缓慢变化：读者能确认这些不是一次性开关。
            render.set_fog(0.003 + 0.0015 * (0.5 + 0.5 * math.sin(elapsed * 0.4)))
            render.set_cloud_coverage(0.45 + 0.1 * (0.5 + 0.5 * math.sin(elapsed * 0.3)))
            lab.note("雾 + 云 + 水色 + 曝光 + 积雪 + 后处理同框；右侧读数是 render.stats()")
        end,
        read = function()
            local stats = render.stats() or {}
            return {
                { "draws", stats.draw_calls },
                { "vertices", stats.vertices },
                { "triangles", stats.triangles },
                { "set passes", stats.set_pass_calls },
                { "quality", 2 },
                { "fog", string.format("%.4f", 0.0045) },
            }
        end,
        check = function(t)
            -- 有效值：每一项都返回 (true, "")，这里只断言第一个返回值。
            local valid = {
                { render.set_fog, { 0.004 } },
                { render.set_fog_color, { 0.55, 0.62, 0.72 } },
                { render.set_cloud_coverage, { 0.55 } },
                { render.set_cloud_speed, { 0.6 } },
                { render.set_cloud_base, { 140.0 } },
                { render.set_cloud_shadow_strength, { 0.24 } },
                { render.set_water_tint, { 0.42, 0.55, 0.62, 0.2 } },
                { render.set_surface_cover, { 0.0, 0.35 } },
                { render.set_exposure, { 0.4 } },
                { render.set_flash, { 0.08 } },
                { render.set_ripple, { 0.5, 0.5 } },
                { render.set_post_fx, { 0.25, 0.08 } },
                { render.set_post_effects, { { bloom = true } } },
                { render.set_water_refract_steps, { 8 } },
                { render.set_shadow_caster_distance, { 80 } },
            }
            for _, row in ipairs(valid) do
                t:ok(row[1](table.unpack(row[2])), "pipeline accepts a valid value")
            end
            -- 反面对照：越界/非有限一律拒绝，且带原因（不是静默夹取）。
            local rejects = {
                { render.set_fog, { 2.0 } },
                { render.set_exposure, { 9.0 } },
                { render.set_water_refract_steps, { 33 } },
                { render.set_shadow_caster_distance, { 1001 } },
            }
            for _, row in ipairs(rejects) do
                local ok, reason = row[1](table.unpack(row[2]))
                t:ok(not ok and type(reason) == "string" and #reason > 0,
                    "pipeline rejects an out-of-range value with a reason")
            end
            local ok = render.set_quality(2)
            local bad_ok = render.set_quality(4)
            t:ok(ok, "quality preset 2 is accepted")
            t:ok(not bad_ok, "quality preset 4 is rejected")
            render.set_quality(1)
            local stats = render.stats()
            t:ok(type(stats) == "table", "render.stats returns a table")
            t:ok((stats.draw_calls or -1) >= 0, "draw_calls is a non-negative count")
            t:ok((stats.triangles or -1) >= 0, "triangles is a non-negative count")
            -- 逐项开关读回：set_post_effects 只覆盖传进来的键，post_effects 给出当前覆盖表。
            local flags = render.post_effects()
            t:ok(type(flags) == "table", "post_effects returns a table")
            t:ok(flags.bloom == true, "post_effects echoes the bloom override")
            -- 本步会持续生效的项回到中性值，保证同一次自检里后面的步骤不受影响。
            reset_render_fields()
        end,
    },
    {
        id = "effect_overlay",
        title = "Effect overlay / 炎刃斩击",
        claim = "特效做成 .prefab 预设后由逻辑按需加载：render.play_effect 触发、render.stop_effect 撤掉，同一张 .sgraph 可有多份预设（只换参数）；project.toml [render] 的常驻叠加层仍走原来的参数/时间 API，非法槽位/非有限值/负时间一律拒绝",
        api = {
            "render.play_effect",
            "render.stop_effect",
            "render.set_effect_params",
            "render.set_effect_param",
            "render.set_effect_time",
        },
        code = "render.play_effect('assets/fx/flame_blade_slash.prefab'); render.set_effect_param('spin', 2.8); render.stop_effect()",
        enter = function()
            reset_world()
            ensure_landscape()
            -- 进入本步就按预设播一次（这里其实每帧都在 play，展示"同一名字重播 = 替换而不是叠加"）。
            effect_playing = true
        end,
        run = function(dt)
            elapsed = elapsed + dt
            spin_landscape(elapsed)
            if effect_playing then
                -- 预设负责"长什么样"，脚本只负责"什么时候播"；这里每帧调 play 演示幂等。
                render.play_effect("assets/fx/flame_blade_slash.prefab")
            end
            -- 播着的时候仍可逐帧微调：命名参数与槽位两条路都对脚本触发的那一层生效。
            render.set_effect_param("spin", 1.6 + 1.2 * (0.5 + 0.5 * math.sin(elapsed * 0.7)))
            render.set_effect_param("speed", 0.6 + 0.5 * (0.5 + 0.5 * math.sin(elapsed * 1.1)))
            render.set_effect_time(elapsed)
            lab.note("render.play_effect(.prefab) 按预设加载 → 同一张图换参数即另一种招式；render.stop_effect() 撤掉，工程级常驻特效不受影响")
        end,
        read = function()
            return {
                { "preset", "flame_blade_slash.prefab" },
                { "playing", effect_playing and "yes" or "no" },
                { "spin", string.format("%.2f", 1.6 + 1.2 * (0.5 + 0.5 * math.sin(elapsed * 0.7))) },
                { "time", string.format("%.2f", elapsed) },
                { "param", "preset params + live overrides" },
            }
        end,
        check = function(t)
            -- 预设路径只做形状校验：真加载发生在宿主（headless 自检没有渲染器）。
            t:ok(not render.play_effect(""), "empty preset path is rejected")
            t:ok(not render.play_effect("assets/fx/flame_blade_slash.sgraph"),
                "a .sgraph is not a preset; only .prefab is accepted")
            t:ok(render.play_effect("assets/fx/flame_blade_slash.prefab"), "a .prefab preset path is accepted")
            t:ok(render.play_effect("assets/fx/frost_blade_slash.prefab", "scratch"), "named instance is accepted")
            t:ok(render.stop_effect("scratch"), "stop accepts a name")
            t:ok(render.stop_effect(), "stop without a name stops every script-driven effect")
            -- 槽位路径总是可用（只校验 0..16 的槽号与有限值）。
            t:ok(render.set_effect_params(0, 0.003, 0.0, 0.0, 0.0), "slots accept a valid vec4")
            local bad_slot = render.set_effect_params(16, 0.0, 0.0, 0.0, 0.0)
            t:ok(not bad_slot, "slot out of 0..16 is rejected")
            local bad_value = render.set_effect_params(0, 0.0 / 0.0, 0.0, 0.0, 0.0)
            t:ok(not bad_value, "non-finite slot value is rejected")
            t:ok(render.set_effect_time(1.25), "effect time accepts a finite non-negative value")
            local bad_time = render.set_effect_time(-1.0)
            t:ok(not bad_time, "negative effect time is rejected")
            -- 按名字改参数需要宿主先挂载并把名字表推给脚本层。
            -- headless 自检没有宿主，函数如实返回 (false, reason) —— 这本身是契约的一部分。
            local named_ok, named_reason = render.set_effect_param("edge_width", 0.003)
            if named_ok then
                t:ok(true, "named parameter accepted (host mounted the overlay)")
            else
                t:ok(type(named_reason) == "string" and #named_reason > 0,
                    "named parameter reports why it is unavailable")
            end
            t:ok(not render.set_effect_param("missing_param", 0.0), "unknown named parameter is rejected")
            reset_render_fields()
        end,
    },
    {
        id = "render_tuning",
        title = "Render tuning",
        claim = "雾/云/水/曝光/后处理是运行期标量：合法值回 (true, '')，越界回 (false, reason)",
        api = {
            "render.set_fog",
            "render.set_fog_color",
            "render.set_cloud_coverage",
            "render.set_cloud_speed",
            "render.set_cloud_base",
            "render.set_cloud_shadow_strength",
            "render.set_flash",
            "render.set_water_tint",
            "render.set_surface_cover",
            "render.set_exposure",
            "render.set_ripple",
            "render.set_post_fx",
            "render.set_clip_cap",
            "render.set_clip_cap_both_sides",
            "render.set_water_refract_steps",
            "render.set_shadow_caster_distance",
            "render.set_effect_params",
            "render.set_effect_time",
            "render.set_effect_param",
        },
        code = "ok, why = render.set_fog(0.01); render.set_exposure(1); render.set_post_fx(0.2, 0.1); render.set_water_refract_steps(8); render.set_shadow_caster_distance(80); render.set_effect_params(0, 0.5, 0, 0, 0); render.set_effect_time(1.5); render.set_effect_param('strength', 0.6)",
        enter = function()
            reset_world()
        end,
        run = function()
            if not render.set_fog then
                lab.note("2D 构建：3D 环境调参不注册")
                return
            end
            -- 每个接口都在这里真调一次；退出步骤时把会持续生效的项调回中性值。
            local _, fog_why = render.set_fog(0.01)
            local _, cloud_why = render.set_cloud_coverage(0.5)
            local _, water_why = render.set_water_tint(0.3, 0.4, 0.45, 0.1)
            local _, fx_why = render.set_post_fx(0.2, 0.1)
            lab.note(string.format(
                "fog=%s cloud=%s water=%s post=%s",
                dash(fog_why),
                dash(cloud_why),
                dash(water_why),
                dash(fx_why)
            ))
        end,
        read = function()
            if not render.set_fog then
                return { tuning = "2d build" }
            end
            return { tuning = "active" }
        end,
        check = function(t)
            if not render.set_fog then
                t:ok(true, "2D build: 3D render tuning is not registered")
                return
            end
            local checks = {
                { "set_fog", render.set_fog, { 0.01 }, { 0.5 } },
                { "set_fog_color", render.set_fog_color, { 0.5, 0.6, 0.7 }, { 2.0, 0.0, 0.0 } },
                { "set_cloud_coverage", render.set_cloud_coverage, { 0.5 }, { 1.5 } },
                { "set_cloud_speed", render.set_cloud_speed, { 0.5 }, { 9.0 } },
                { "set_cloud_base", render.set_cloud_base, { 120.0 }, { 10.0 } },
                { "set_cloud_shadow_strength", render.set_cloud_shadow_strength, { 0.2 }, { 1.5 } },
                { "set_flash", render.set_flash, { 0.2 }, { 1.5 } },
                { "set_water_tint", render.set_water_tint, { 0.3, 0.4, 0.45, 0.1 }, { 2.0, 0.0, 0.0, 0.0 } },
                { "set_surface_cover", render.set_surface_cover, { 0.1, 0.2 }, { 1.5, 0.0 } },
                { "set_exposure", render.set_exposure, { 1.0 }, { 9.0 } },
                { "set_ripple", render.set_ripple, { 0.0, 0.0 }, { 0.0 / 0.0, 0.0 } },
                { "set_post_fx", render.set_post_fx, { 0.2, 0.1 }, { 1.5, 0.0 } },
                { "set_clip_cap", render.set_clip_cap, { 0.4 }, { 999.0 } },
                { "set_clip_cap_both_sides", render.set_clip_cap_both_sides, { true }, { 1 } },
                { "set_water_refract_steps", render.set_water_refract_steps, { 8 }, { 33 } },
                { "set_shadow_caster_distance", render.set_shadow_caster_distance, { 80 }, { 1001 } },
                { "set_effect_params", render.set_effect_params, { 0, 0.0, 0.0, 0.0, 0.0 }, { 16, 0.0, 0.0, 0.0, 0.0 } },
                { "set_effect_time", render.set_effect_time, { 0.5 }, { -1.0 } },
            }
            for _, row in ipairs(checks) do
                local name, fn, good, bad = row[1], row[2], row[3], row[4]
                t:ok(fn(table.unpack(good)), name .. " accepts valid values")
                local ok, reason = fn(table.unpack(bad))
                t:ok(not ok and type(reason) == "string" and #reason > 0,
                    name .. " rejects out-of-range with a reason")
            end
            -- 按名字改参数：宿主挂载 .sgraph 时成功，headless 下如实返回原因（两条都算契约通过）。
            local named_ok, named_reason = render.set_effect_param("edge_width", 0.0029)
            t:ok(named_ok or (type(named_reason) == "string" and #named_reason > 0),
                "set_effect_param succeeds or explains why it cannot")
            -- 会持续生效的项回到中性值：雾/闪光/曝光/涟漪/覆盖/后处理/剖面封口关，云留在演示值。
            -- 阴影投射距离复位到上限 1000 米（= 不限制）；写 0 是"关阴影"，不是中性值，
            -- 会让本场景的 PBR 阴影消失。
            render.set_fog(0.0)
            render.set_flash(0.0)
            render.set_exposure(0.0)
            render.set_ripple(0.0, 0.0)
            render.set_surface_cover(0.0, 0.0)
            render.set_post_fx(0.0, 0.0)
            render.set_clip_cap(0.0)
            render.set_clip_cap_both_sides(false)
            render.set_water_refract_steps(0)
            render.set_shadow_caster_distance(1000)
            render.set_effect_time(0.0)
            render.set_effect_params(0, 0.0025, 0.0, 0.0, 0.0)
            reset_render_fields()
        end,
    },
    {
        id = "local_vs_world",
        title = "Local != world",
        claim = "transform3d.get 是局部值、world 是世界值：父实体滑动时子的局部值不变、世界值跟着父走",
        api = {
            "transform3d.get",
            "transform3d.world",
            "transform3d.position",
            "transform3d.world_position",
            "transform3d.set",
        },
        code = "transform3d.position(child); transform3d.world_position(child); transform3d.set(ground, ...)",
        enter = function()
            reset_world()
        end,
        run = function(dt)
            elapsed = elapsed + dt
            local ground = live(GROUND)
            local child = live(CHILD)
            if ground then
                -- 整份写入位置（旋转/缩放保持），父实体左右缓慢滑动。
                transform3d.set(ground, math.sin(elapsed * 0.8) * 0.8, 0, 0, 0, 0, 0, 1, 1, 1, 1)
            end
            if child then
                local lx, ly, lz = transform3d.position(child)
                local wx, wy, wz = transform3d.world_position(child)
                lab.note(
                    string.format(
                        "child local=(%.2f,%.2f,%.2f) world=(%.2f,%.2f,%.2f)",
                        lx,
                        ly,
                        lz,
                        wx,
                        wy,
                        wz
                    )
                )
            end
        end,
        read = function()
            local child = live(CHILD)
            local ground = live(GROUND)
            if not child then
                return { child = "missing" }
            end
            local lx, ly, lz = transform3d.position(child)
            local wx, wy, wz = transform3d.world_position(child)
            local ground_t = ground and transform3d.get(ground) or { x = 0, y = 0, z = 0 }
            return {
                local_x = string.format("%.2f", lx),
                world_x = string.format("%.2f", wx),
                parent_x = string.format("%.2f", ground_t.x),
            }
        end,
        check = function(t)
            local child = live(CHILD)
            local ground = live(GROUND)
            if not child or not ground then
                t:ok(false, "OrbitTriangle and Ground are required")
                return
            end
            local local_t = transform3d.get(child)
            local world_t = transform3d.world(child)
            local lx, ly, lz = transform3d.position(child)
            local wx, wy, wz = transform3d.world_position(child)
            local ground_t = transform3d.get(ground)
            t:near(lx, local_t.x, 1e-3, "position x agrees with transform3d.get")
            t:near(ly, local_t.y, 1e-3, "position y agrees with transform3d.get")
            t:near(lz, local_t.z, 1e-3, "position z agrees with transform3d.get")
            t:near(wx, world_t.x, 1e-3, "world_position x agrees with transform3d.world")
            t:near(wy, world_t.y, 1e-3, "world_position y agrees with transform3d.world")
            t:near(wz, world_t.z, 1e-3, "world_position z agrees with transform3d.world")
            t:near(local_t.x, CHILD_HOME.x, 1e-3, "child local x is untouched")
            t:near(world_t.x - local_t.x, ground_t.x, 1e-3, "world x = local x + parent x")
            t:near(world_t.y - local_t.y, ground_t.y, 1e-3, "world y = local y + parent y")
        end,
    },
    {
        id = "attach_spawn",
        title = "Spawn + attach",
        claim = "entity.spawn 只给 id；transform3d.attach 补上 Transform3D 之后 set/move 立刻可读回",
        api = {
            "entity.spawn",
            "entity.find",
            "entity.is_alive",
            "transform3d.attach",
            "transform3d.set",
            "transform3d.move",
            "transform3d.get",
        },
        code = "e = entity.spawn('AttachProbe3d'); transform3d.attach(e); transform3d.set(e, ...)",
        enter = function()
            reset_world()
            local probe = ensure_probe()
            if probe and entity.is_alive(probe) then
                -- attach 会无条件插入一份默认 Transform3D（对本模块自己的探针来说就是复位）。
                probe_attached = transform3d.attach(probe)
                transform3d.set(probe, 0, 1.2, -1.2, 0, 0, 0, 1, 1, 1, 1)
                -- 增量移动：只在 set 的基础上抬 0.1，读回值因此是可预期的 1.3。
                transform3d.move(probe, 0, 0.1, 0)
            end
        end,
        run = function()
            lab.note("AttachProbe3d: spawn -> attach -> set -> move，全部是运行期实体")
        end,
        read = function()
            if not probe_entity or not entity.is_alive(probe_entity) then
                return { probe = "missing" }
            end
            local value = transform3d.get(probe_entity)
            return {
                probe = probe_entity,
                attached = tostring(probe_attached),
                x = string.format("%.2f", value.x),
                y = string.format("%.2f", value.y),
                z = string.format("%.2f", value.z),
            }
        end,
        check = function(t)
            t:ok(probe_entity ~= nil and entity.is_alive(probe_entity), "spawned probe is alive")
            t:eq(entity.find(ATTACH_NAME), probe_entity, "spawned entity is findable by name")
            t:ok(probe_attached == true, "transform3d.attach returned true")
            if not probe_entity or not entity.is_alive(probe_entity) then
                return
            end
            local value = transform3d.get(probe_entity)
            t:near(value.y, 1.3, 1e-4, "set + move are readable back")
        end,
    },
    {
        id = "skeleton_clips",
        title = "Clip list",
        claim = "骨骼剪辑清单是运行期事实：list 读清单、set 切换即重播、get/time 读当前状态",
        api = { "animation3d.list", "animation3d.get", "animation3d.set", "animation3d.time" },
        code = "clips = animation3d.list(w); animation3d.set(w, clips[1]); animation3d.get(w)",
        enter = function()
            reset_world()
            load_clips()
            local warrior = live(WARRIOR)
            if not warrior then
                return
            end
            animation3d.set_paused(warrior, false)
            -- 先切到另一条再切回来：即使当前就是 clips[1]，时间也会归零。
            if #clips > 1 then
                animation3d.set(warrior, clips[2])
            end
            if #clips > 0 then
                animation3d.set(warrior, clips[1])
            end
        end,
        run = function()
            local warrior = live(WARRIOR)
            if warrior then
                lab.note(
                    string.format(
                        "clip=%s (%d/%d) t=%.2fs",
                        tostring(animation3d.get(warrior)),
                        clip_index,
                        #clips,
                        animation3d.time(warrior)
                    )
                )
            end
        end,
        read = function()
            local warrior = live(WARRIOR)
            if not warrior then
                return { warrior = "missing" }
            end
            return {
                clips = #clips,
                clip = tostring(animation3d.get(warrior)),
                time = string.format("%.2f", animation3d.time(warrior)),
                first = #clips > 0 and clips[1] or "-",
            }
        end,
        check = function(t)
            local warrior = live(WARRIOR)
            if not warrior then
                t:ok(false, "SkeletonWarrior is required")
                return
            end
            t:ok(#clips > 0, "animation3d.list returned clips")
            t:eq(animation3d.get(warrior), clips[1], "current clip is the first listed clip")
            if #clips > 1 then
                t:near(animation3d.time(warrior), 0, 0.05, "switching a clip restarts its clock")
            else
                t:ok(animation3d.time(warrior) >= 0, "clip time is readable")
            end
        end,
    },
    {
        id = "clip_crossfade",
        title = "Crossfade",
        claim = "crossfade 让新剪辑从 0 秒起播、旧剪辑在自身时间轴上淡出；秒数 ≤ 0 退化为硬切",
        api = { "animation3d.crossfade", "animation3d.get", "animation3d.time" },
        code = "animation3d.crossfade(w, clips[2], 0.4)",
        enter = function()
            reset_world()
            load_clips()
            local warrior = live(WARRIOR)
            if not warrior then
                return
            end
            animation3d.set_paused(warrior, false)
            if #clips > 1 then
                animation3d.set(warrior, clips[1])
                animation3d.crossfade(warrior, clips[2], 0.4)
            end
        end,
        run = function()
            local warrior = live(WARRIOR)
            if warrior then
                lab.note(
                    string.format(
                        "crossfade %s -> %s t=%.2fs",
                        #clips > 0 and clips[1] or "-",
                        tostring(animation3d.get(warrior)),
                        animation3d.time(warrior)
                    )
                )
            end
        end,
        read = function()
            local warrior = live(WARRIOR)
            if not warrior then
                return { warrior = "missing" }
            end
            return {
                from = #clips > 0 and clips[1] or "-",
                clip = tostring(animation3d.get(warrior)),
                time = string.format("%.2f", animation3d.time(warrior)),
            }
        end,
        check = function(t)
            local warrior = live(WARRIOR)
            if not warrior then
                t:ok(false, "SkeletonWarrior is required")
                return
            end
            if #clips < 2 then
                t:ok(false, "crossfade needs at least two clips")
                return
            end
            -- 切换是即时的：淡入只影响姿态混合，当前剪辑名立刻就是目标。
            t:eq(animation3d.get(warrior), clips[2], "crossfade switches the active clip immediately")
            t:ok(animation3d.time(warrior) >= 0, "the incoming clip clock is readable")
        end,
    },
    {
        id = "clip_pause",
        title = "Pause clip",
        claim = "set_paused 冻结骨骼时间，paused() 直接读回开关；P 键切换后 time 不再前进",
        api = { "animation3d.paused", "animation3d.set_paused", "animation3d.time", "animation3d.set" },
        code = "animation3d.set_paused(w, true); animation3d.paused(w); animation3d.time(w)",
        enter = function()
            reset_world()
            load_clips()
            local warrior = live(WARRIOR)
            if not warrior then
                return
            end
            if #clips > 1 then
                animation3d.set(warrior, clips[2])
            end
            if #clips > 0 then
                animation3d.set(warrior, clips[1])
            end
            animation3d.set_paused(warrior, true)
        end,
        run = function()
            local warrior = live(WARRIOR)
            if warrior then
                lab.note(
                    string.format(
                        "paused=%s time=%.2fs",
                        tostring(animation3d.paused(warrior)),
                        animation3d.time(warrior)
                    )
                )
            end
        end,
        read = function()
            local warrior = live(WARRIOR)
            if not warrior then
                return { warrior = "missing" }
            end
            return {
                clip = tostring(animation3d.get(warrior)),
                paused = tostring(animation3d.paused(warrior)),
                time = string.format("%.2f", animation3d.time(warrior)),
            }
        end,
        check = function(t)
            local warrior = live(WARRIOR)
            if not warrior then
                t:ok(false, "SkeletonWarrior is required")
                return
            end
            t:eq(animation3d.paused(warrior), true, "paused() reads back the flag")
            t:ok(animation3d.time(warrior) >= 0, "time is readable while paused")
        end,
    },
    {
        id = "ball_velocity",
        title = "Ball velocity",
        claim = "速度是动态刚体的唯一入口：set_velocity 之后 get_velocity 立刻读回同一组数字",
        api = { "physics3d.get_velocity", "physics3d.set_velocity", "physics3d.set_position", "transform3d.get" },
        code = "physics3d.set_position(ball, 0, 2.2, 0); physics3d.set_velocity(ball, 0, 4, 0)",
        enter = function()
            reset_world()
            local ball = live(BALL)
            if ball then
                -- 位置由 set_position 同步到 ECS；速度交给物理每帧积分（自检只读回写入值）。
                physics3d.set_velocity(ball, 0, 4.0, 0)
            end
        end,
        run = function()
            local ball = live(BALL)
            if ball then
                local velocity = lab.try(physics3d.get_velocity, ball)
                local position = lab.try(transform3d.get, ball)
                if velocity and position then
                    lab.note(
                        string.format(
                            "ball pos=(%.2f,%.2f,%.2f) v=(%.2f,%.2f,%.2f)",
                            position.x,
                            position.y,
                            position.z,
                            velocity.x,
                            velocity.y,
                            velocity.z
                        )
                    )
                end
            end
        end,
        read = function()
            local ball = live(BALL)
            if not ball then
                return { ball = "missing" }
            end
            local velocity = physics3d.get_velocity(ball)
            local position = transform3d.get(ball)
            return {
                x = string.format("%.2f", position.x),
                y = string.format("%.2f", position.y),
                vy = string.format("%.2f", velocity.y),
            }
        end,
        check = function(t)
            local ball = live(BALL)
            if not ball then
                t:ok(false, "BounceSphere is required")
                return
            end
            local velocity = physics3d.get_velocity(ball)
            local position = transform3d.get(ball)
            t:near(velocity.y, 4.0, 0.05, "get_velocity reads the value just written")
            t:near(position.y, BALL_HOME.y, 0.01, "set_position also syncs the ECS transform")
        end,
    },
    {
        id = "probe_ccd",
        title = "CCD flag",
        claim = "CCD 存在刚体上：set_ccd 之后 get_ccd 读回真实开关；C 键对照，V 键高速撞地",
        api = { "physics3d.get_ccd", "physics3d.set_ccd", "physics3d.set_position", "physics3d.set_velocity" },
        code = "physics3d.set_ccd(probe, false); physics3d.get_ccd(probe)",
        enter = function()
            reset_world()
            local probe = live(PROBE)
            if probe then
                physics3d.set_position(probe, PROBE_HOME.x, PROBE_HOME.y, PROBE_HOME.z)
                physics3d.set_velocity(probe, 0, 0, 0)
                physics3d.set_ccd(probe, false)
            end
        end,
        run = function()
            local probe = live(PROBE)
            if probe then
                lab.note("CcdProbe ccd=" .. tostring(physics3d.get_ccd(probe)))
            end
        end,
        read = function()
            local probe = live(PROBE)
            if not probe then
                return { probe = "missing" }
            end
            return {
                ccd = tostring(physics3d.get_ccd(probe)),
                y = string.format("%.2f", transform3d.get(probe).y),
            }
        end,
        check = function(t)
            local probe = live(PROBE)
            if not probe then
                t:ok(false, "CcdProbe is required")
                return
            end
            t:eq(physics3d.get_ccd(probe), false, "get_ccd reads back false after set_ccd(false)")
        end,
    },
    {
        id = "physics_queries",
        title = "Ray / overlap",
        claim = "raycast 命中最近的碰撞体；overlap 问附近有谁；events 取走即清空；B 开关线框；高度场是固定体、能被射线打中；逐格位图并块后同样挡得住射线",
        api = { "physics3d.raycast", "physics3d.overlap", "physics3d.events", "physics3d.debug_draw", "physics3d.add_heightfield", "physics3d.add_cells" },
        code = "physics3d.raycast(x+1,y,z,0,-1,0,12); physics3d.overlap(x,y,z,3.2); physics3d.add_heightfield(hf,60,-1,60,3,3,4,1,4,heights); physics3d.add_cells(cells, opts)",
        enter = function()
            reset_world()
            local hf = ensure_heightfield()
            if hf and not heightfield_added then
                -- 行主序 3×3 全零高度：一块平整的静态地形体。
                physics3d.add_heightfield(hf, 60, -1, 60, 3, 3, 4, 1, 4,
                    { 0, 0, 0, 0, 0, 0, 0, 0, 0 })
                heightfield_added = true
            end
            local ball = live(BALL)
            if ball then
                -- 球心在高处：向下的射线必定先撞到地面。
                physics3d.set_position(ball, BALL_HOME.x, BALL_HOME.y, BALL_HOME.z)
                physics3d.set_velocity(ball, 0, 0, 0)
            end
            -- 一整堵 1×3×3 的逐格位图交给物理：并块后应该只剩 1 个长方体。
            local cp = ensure_cells_probe()
            if cp then
                local full = {}
                for index = 0, 8 do
                    full[index + 1] = index
                end
                cells_probe_boxes = physics3d.add_cells(cp, cells_opts(full))
            end
        end,
        run = function()
            local ball = live(BALL)
            local hit = nil
            local near = 0
            if ball then
                local p = transform3d.get(ball)
                -- 射线起点偏 +1（球半径 0.4）：起点落在球自己的碰撞体之外，否则会先命中球本身；
                -- 同一 x 上的 CCD 探针也在半径之外，垂直向下只会打到 Ground。
                hit = lab.try(physics3d.raycast, p.x + 1.0, p.y, p.z, 0, -1, 0, 12)
                lab.try(physics3d.get_velocity, ball)
                local capsule = live(CAPSULE)
                if capsule then
                    local c = transform3d.get(capsule)
                    local ids = lab.try(physics3d.overlap, c.x, c.y, c.z, 3.2)
                    near = type(ids) == "table" and #ids or 0
                end
            end
            -- events 与 debug_draw 是宿主帧依赖/取走即清的接口：用 lab.try 只判形状。
            local events = lab.try(physics3d.events)
            lab.try(physics3d.debug_draw, debug_on)
            lab.note(
                string.format(
                    "ray=%s overlap=%d events=%d wireframe=%s",
                    hit and "hit" or "none",
                    near,
                    type(events) == "table" and #events or 0,
                    tostring(debug_on)
                )
            )
        end,
        read = function()
            local ball = live(BALL)
            if not ball then
                return { ball = "missing" }
            end
            local p = transform3d.get(ball)
            local hit = lab.try(physics3d.raycast, p.x + 1.0, p.y, p.z, 0, -1, 0, 12)
            local capsule = live(CAPSULE)
            local ids = capsule and lab.try(physics3d.overlap, p.x, p.y, p.z, 3.2) or {}
            return {
                ray_hit = hit or "none",
                ground = live(GROUND) or "-",
                overlap = type(ids) == "table" and #ids or 0,
                wireframe = tostring(debug_on),
            }
        end,
        check = function(t)
            local ball = live(BALL)
            local ground = live(GROUND)
            if not ball or not ground then
                t:ok(false, "BounceSphere and Ground are required")
                return
            end
            local p = transform3d.get(ball)
            local hit = lab.try(physics3d.raycast, p.x + 1.0, p.y, p.z, 0, -1, 0, 12)
            t:eq(hit, ground, "downward raycast hits Ground")
            local events = lab.try(physics3d.events)
            t:ok(type(events) == "table", "events() returns a table (drained per frame)")
            local capsule = live(CAPSULE)
            local ids = capsule and lab.try(physics3d.overlap, p.x, p.y, p.z, 3.2) or nil
            t:ok(type(ids) == "table" and #ids >= 1, "overlap finds bodies around the ball")
            t:eq(lab.try(physics3d.debug_draw, false), false, "debug_draw returns the flag it registered")
            local hf = heightfield_entity
            t:ok(hf ~= nil and entity.is_alive(hf), "heightfield probe exists")
            if hf then
                t:eq(
                    lab.try(physics3d.raycast, 60.0, 5.0, 60.0, 0, -1, 0, 12),
                    hf,
                    "downward raycast hits the heightfield"
                )
            end
            local cp = cells_probe_entity
            t:ok(cp ~= nil and entity.is_alive(cp), "cells probe exists")
            if cp then
                t:eq(cells_probe_boxes, 1, "整堵 1×3×3 并成 1 个碰撞体")
                t:eq(
                    lab.try(physics3d.raycast, 78.0, 1.5, 81.5, 1.0, 0.0, 0.0, 20.0),
                    cp,
                    "横向射线打到逐格墙"
                )
                -- 挖掉正中那一格（局部 x=0,y=1,z=1 ⇒ 平铺下标 4）后重建同一实体。
                -- 语义是替换：不删旧碰撞体的话这条射线还是会打在整块上，断言就不会红。
                local dug = {}
                for index = 0, 8 do
                    if index ~= 4 then
                        dug[#dug + 1] = index
                    end
                end
                cells_probe_boxes = physics3d.add_cells(cp, cells_opts(dug))
                t:ok(cells_probe_boxes > 1, "挖开后并块数应涨，实测 " .. tostring(cells_probe_boxes))
                t:eq(
                    lab.try(physics3d.raycast, 78.0, 1.5, 81.5, 1.0, 0.0, 0.0, 20.0),
                    nil,
                    "挖穿的那一格让射线过去"
                )
                t:eq(
                    lab.try(physics3d.raycast, 78.0, 0.5, 81.5, 1.0, 0.0, 0.0, 20.0),
                    cp,
                    "相邻的格还得挡住"
                )
            end
        end,
    },
    {
        id = "nav_world_path",
        title = "Nav grid",
        claim = "nav 在 XZ 平面上做 4 向 A*；find_world_path 的点直接就是 transform3d 的 x/z；流场与动态障碍共用同一张网格",
        api = {
            "nav.create_grid",
            "nav.grid_info",
            "nav.set_blocked",
            "nav.find_path",
            "nav.find_world_path",
            "nav.destroy_grid",
            "nav.set_dynamic_blocked",
            "nav.clear_dynamic",
            "nav.set_flow_goal",
            "nav.update_flow",
            "nav.flow_vector",
            "entity.spawn",
            "transform3d.attach",
            "transform3d.set",
        },
        code = "nav.create_grid('Lab3dNav',12,12,2,-12,-12); nav.set_flow_goal(id,11,11); nav.flow_vector(id,-11,-11)",
        enter = function()
            reset_world()
            build_nav()
            local runner = ensure_nav_runner()
            if runner and nav_world and #nav_world > 0 then
                local start = nav_world[1]
                transform3d.set(runner, start.x, 0, start.z, 0, 0, 0, 1, 1, 1, 1)
            end
        end,
        run = function()
            local runner = ensure_nav_runner()
            if runner and nav_world and #nav_world > 0 then
                -- 站到平滑后路径的中点：那是墙上的门，能直观看出"绕墙"。
                local p = nav_world[math.max(1, math.floor(#nav_world / 2))]
                transform3d.set(runner, p.x, 0, p.z, 0, 0, 0, 1, 1, 1, 1)
            end
            lab.note(
                string.format(
                    "nav %dx%d cells=%s world=%s destroyed=%s",
                    nav_info and nav_info.width or -1,
                    nav_info and nav_info.height or -1,
                    nav_cells and #nav_cells or "nil",
                    nav_world and #nav_world or "nil",
                    tostring(nav_destroyed)
                )
            )
        end,
        read = function()
            local runner = nav_runner and entity.is_alive(nav_runner) and transform3d.get(nav_runner) or nil
            return {
                { "grid", nav_info and string.format("%dx%d @ %.0f", nav_info.width, nav_info.height, nav_info.cell_size) or "-" },
                { "cells", nav_cells and #nav_cells or "nil" },
                { "world pts", nav_world and #nav_world or "nil" },
                { "flow", nav_flow_state or "-" },
                { "flow step", nav_flow_step and string.format("%.2f,%.2f", nav_flow_step.x, nav_flow_step.z) or "-" },
                { "destroyed", tostring(nav_destroyed) },
                { "runner", runner and string.format("%.1f,%.1f", runner.x, runner.z) or "-" },
            }
        end,
        check = function(t)
            t:ok(nav_info ~= nil, "grid_info returns a live grid")
            if not nav_info then
                return
            end
            t:eq(nav_info.width, NAV_SIZE, "grid width comes from create_grid")
            t:eq(nav_info.height, NAV_SIZE, "grid height comes from create_grid")
            t:near(nav_info.cell_size, NAV_CELL, 1e-6, "cell size is 2 world units")
            t:near(nav_info.origin_x, NAV_ORIGIN, 1e-6, "origin x is -12")
            t:near(nav_info.origin_z, NAV_ORIGIN, 1e-6, "origin z is -12")
            t:ok(nav_destroyed, "destroy_grid removes a grid")
            t:ok(nav_cells ~= nil, "find_path returns a path")
            if nav_cells then
                t:eq(#nav_cells, 23, "shortest 4-dir route detours through the door")
                t:eq(nav_cells[1].x, 0, "path includes the start cell")
                t:eq(nav_cells[1].y, 0, "path includes the start cell")
                t:eq(nav_cells[#nav_cells].x, NAV_SIZE - 1, "path includes the goal cell")
                t:eq(nav_cells[#nav_cells].y, NAV_SIZE - 1, "path includes the goal cell")
                local crossed_wall = false
                for _, cell in ipairs(nav_cells) do
                    if cell.x == 6 and cell.y ~= 5 then
                        crossed_wall = true
                    end
                end
                t:ok(not crossed_wall, "path only crosses x=6 through the door cell")
            end
            if nav_world then
                t:near(nav_world[1].x, -11.0, 1e-6, "world path starts at the start cell centre")
                t:near(nav_world[1].z, -11.0, 1e-6, "world path starts at the start cell centre")
                t:near(nav_world[#nav_world].x, 11.0, 1e-6, "world path ends at the goal cell centre")
                t:near(nav_world[#nav_world].z, 11.0, 1e-6, "world path ends at the goal cell centre")
                t:ok(#nav_world < #nav_cells, "string pull keeps fewer waypoints than cells")
            end
            t:eq(nav_flow_state, "ready", "flow field bakes to ready within one budget")
            t:ok(nav_flow_step ~= nil, "flow_vector answers at the start cell")
            if nav_flow_step then
                local len = nav_flow_step.x * nav_flow_step.x + nav_flow_step.z * nav_flow_step.z
                t:near(len, 1.0, 1e-5, "flow step is a unit vector")
                t:ok(nav_flow_step.x > 0, "flow points toward the goal side (+x)")
            end
        end,
    },
    {
        id = "wind_grid",
        title = "Wind grid",
        claim = "网格体积风/温度场：世界坐标面（wind_grid_heat/push）由引擎映射到最近节点，格坐标面（wind_grid_add_velocity/set_temperature）直接写格",
        api = {
            "particles.set_wind_grid",
            "particles.wind_grid_params",
            "particles.wind_grid_info",
            "particles.wind_grid_heat",
            "particles.wind_grid_push",
            "particles.wind_grid_add_velocity",
            "particles.wind_grid_set_temperature",
            "particles.wind_grid_sample",
            "particles.clear_wind_grid",
        },
        code = "particles.set_wind_grid(8,4,8,-4,0,-4,1); particles.wind_grid_heat(0,0.5,0,3)",
        enter = function()
            reset_world()
            grid_state = "none"
            grid_info = nil
            grid_info_after = nil
            grid_ok = false
            grid_params_ok = false
            grid_heat_ok = false
            grid_push_ok = false
            grid_cell_temp_ok = false
            grid_cell_vel_ok = false
            grid_outside_ok = false
            grid_ax, grid_ay, grid_az = 0, 0, 0
            grid_cx, grid_cy, grid_cz = 0, 0, 0
            grid_ax2, grid_ay2, grid_az2 = 0, 0, 0
            if not particles.set_wind_grid then
                grid_state = "2d build"
                return
            end
            -- 场：8×4×8 格、格距 1、原点 (-4,0,-4) ⇒ x/z 覆盖 [-4,4]、y 覆盖 [0,4]。
            local ok, why = particles.set_wind_grid(8, 4, 8, -4, 0, -4, 1)
            if not ok then
                grid_state = "set failed: " .. tostring(why)
                return
            end
            grid_ok = true
            -- 系数：扩散 0、衰减 0（不改动读数）、浮力 2、迭代 1。
            local params_ok = particles.wind_grid_params(0.0, 0.0, 0.0, 2.0, 1)
            grid_params_ok = params_ok
            grid_info = particles.wind_grid_info()
            -- 世界点 (0,0.5,0) → 最近节点 (4,1,4)（半格断向上）。
            grid_heat_ok = particles.wind_grid_heat(0.0, 0.5, 0.0, 3.0)
            grid_push_ok = particles.wind_grid_push(0.0, 0.5, 0.0, 0.0, 1.0, 0.0)
            -- 格坐标面：直接写格 (0,0,0)（域内最靠原点的那格）。
            grid_cell_temp_ok = particles.wind_grid_set_temperature(0, 0, 0, 5.0)
            grid_cell_vel_ok = particles.wind_grid_add_velocity(0, 0, 0, 1.0, 0.0, 0.0)
            -- 域外的世界点必须被拒（不静默落到边缘节点造出假热源）。
            local outside_ok = particles.wind_grid_heat(100.0, 0.0, 100.0, 1.0)
            grid_outside_ok = (outside_ok == false)
            -- 三线性采样：世界点 (0,0.5,0) 命中节点 (4,1,4) 的一半 ⇒ 温度 3×0.5=1.5、
            -- 速度 (0,1,0)×0.5 ⇒ 加速度 (0, 0.5 + 2×1.5, 0) = (0, 3.5, 0)。
            grid_ax, grid_ay, grid_az = particles.wind_grid_sample(0.0, 0.5, 0.0)
            -- 格原点 (-4,0,-4) 正好压在节点 (0,0,0) 上：温度 5、速度 (1,0,0) ⇒ (1, 2×5, 0)。
            grid_cx, grid_cy, grid_cz = particles.wind_grid_sample(-4.0, 0.0, -4.0)
            -- 清场：无场后 info 为 nil、采样回零向量。
            particles.clear_wind_grid()
            grid_info_after = particles.wind_grid_info()
            grid_ax2, grid_ay2, grid_az2 = particles.wind_grid_sample(0.0, 0.5, 0.0)
            grid_state = "cleared"
        end,
        run = function()
            if grid_state == "2d build" then
                lab.note("2D 构建：网格体积风场不注册")
                return
            end
            lab.note(string.format(
                "wind grid %s accel=(%.2f,%.2f,%.2f) cell accel=(%.2f,%.2f,%.2f) after clear=(%.1f,%.1f,%.1f)",
                grid_info and string.format("%dx%dx%d", grid_info.nx, grid_info.ny, grid_info.nz) or "-",
                grid_ax,
                grid_ay,
                grid_az,
                grid_cx,
                grid_cy,
                grid_cz,
                grid_ax2,
                grid_ay2,
                grid_az2
            ))
        end,
        read = function()
            return {
                state = grid_state,
                dims = grid_info and string.format("%dx%dx%d", grid_info.nx, grid_info.ny, grid_info.nz) or "-",
                world_accel = string.format("%.2f,%.2f,%.2f", grid_ax, grid_ay, grid_az),
                cell_accel = string.format("%.2f,%.2f,%.2f", grid_cx, grid_cy, grid_cz),
                after_clear = string.format("%.1f,%.1f,%.1f", grid_ax2, grid_ay2, grid_az2),
            }
        end,
        check = function(t)
            if grid_state == "2d build" then
                t:ok(true, "2D build: the wind grid is not registered")
                return
            end
            t:ok(grid_ok, "set_wind_grid accepts an 8x4x8 field")
            t:ok(grid_params_ok, "wind_grid_params accepts zero diffusion with buoyancy 2")
            t:ok(grid_info ~= nil, "wind_grid_info reads the field geometry back")
            if grid_info then
                t:eq(grid_info.nx, 8, "field has 8 cells along x")
                t:eq(grid_info.ny, 4, "field has 4 cells along y")
                t:eq(grid_info.nz, 8, "field has 8 cells along z")
                t:near(grid_info.ox, -4.0, 1e-6, "field origin x is -4")
                t:near(grid_info.oy, 0.0, 1e-6, "field origin y is 0")
                t:near(grid_info.oz, -4.0, 1e-6, "field origin z is -4")
                t:near(grid_info.cell, 1.0, 1e-6, "cell size is 1 world unit")
            end
            t:ok(grid_heat_ok, "wind_grid_heat maps a world point onto the nearest node")
            t:ok(grid_push_ok, "wind_grid_push injects velocity at a world point")
            t:ok(grid_cell_temp_ok, "wind_grid_set_temperature writes a grid cell")
            t:ok(grid_cell_vel_ok, "wind_grid_add_velocity writes a grid cell")
            t:ok(grid_outside_ok, "a world point outside the field is rejected")
            t:near(grid_ax, 0.0, 1e-3, "world sample has no x acceleration")
            t:near(grid_ay, 3.5, 1e-3, "world sample reads back velocity + buoyancy")
            t:near(grid_az, 0.0, 1e-3, "world sample has no z acceleration")
            t:near(grid_cx, 1.0, 1e-3, "cell sample reads the injected x velocity")
            t:near(grid_cy, 10.0, 1e-3, "cell sample reads buoyancy times temperature")
            t:near(grid_cz, 0.0, 1e-3, "cell sample has no z acceleration")
            t:ok(grid_info_after == nil, "clear_wind_grid removes the field")
            t:near(grid_ax2, 0.0, 1e-6, "sampling without a field returns zero")
            t:near(grid_ay2, 0.0, 1e-6, "sampling without a field returns zero")
            t:near(grid_az2, 0.0, 1e-6, "sampling without a field returns zero")
        end,
    },
    {
        id = "voxel_cells",
        title = "Voxel cells",
        claim = "cells3d.build 的 spec 串既是采样输入也是渲染网格：3×3×3 满格 27 格/54 面，挖掉中心多出六个内壁面（60 面），fill 逐字节还原",
        api = {
            "cells3d.build",
            "cells3d.count",
            "cells3d.dig",
            "cells3d.fill",
            "cells3d.solid_at",
            "cells3d.index",
            "cells3d.bounds",
            "mesh.set",
            "mesh.get",
            "entity.spawn",
            "transform3d.attach",
            "transform3d.set",
        },
        code = "cells3d.build({cell=1,w=3,h=3,d=3,solids=...}); cells3d.dig(spec, 13); mesh.set(e, spec)",
        enter = function()
            reset_world()
            ensure_voxel_cells()
        end,
        run = function()
            lab.note("3×3×3 体素（中心已挖空）渲染在展廊角落；面数随表面积走，不是体积")
        end,
        read = function()
            local solid, faces = cells3d.count(voxel_dug or voxel_spec)
            return {
                { "solid", solid },
                { "faces", faces },
                { "mesh", voxel_entity and mesh.get(voxel_entity) or "-" },
                { "center", tostring(cells3d.solid_at(voxel_dug or voxel_spec, 1, 1, 1)) },
            }
        end,
        check = function(t)
            local solid, faces = cells3d.count(voxel_spec)
            t:eq(solid, 27, "a full 3x3x3 field answers 27 cells")
            t:eq(faces, 54, "a full 3x3x3 field exposes 54 faces")
            local dug_solid, dug_faces = cells3d.count(voxel_dug)
            t:eq(dug_solid, 26, "digging one cell leaves 26 solids")
            t:eq(dug_faces, 60, "digging the centre opens six inner faces")
            t:eq(cells3d.fill(voxel_dug, 13), voxel_spec, "fill restores the original spec")
            t:eq(cells3d.solid_at(voxel_dug, 1, 1, 1), false, "the dug cell is not solid")
            t:eq(cells3d.index(voxel_spec, 1, 1, 1), 13, "index maps cell coords to the flat index")
            t:ok(voxel_entity ~= nil and entity.is_alive(voxel_entity), "voxel entity exists")
            t:eq(mesh.get(voxel_entity), voxel_dug, "mesh.set consumes the cells spec path")
        end,
    },
    {
        id = "procedural_primitives",
        title = "Procedural primitives",
        claim = "六种参数化几何哨兵（box/sphere/cylinder/cone/torus/plane）由 mesh.set 消费、mesh.get 逐字节读回；mesh.set_batch 复用同一条路径做实例化；非法 kind/越界参数/缺 ? 当场被拒",
        api = { "mesh.set", "mesh.get", "mesh.set_batch", "mesh.batch_count", "mesh.set_material_texture", "texture.generate", "entity.spawn", "transform3d.attach" },
        code = "mesh.set(e, '__primitive__?kind=sphere&r=0.6&seg=16'); mesh.get(e); mesh.set_batch(e, spec, instances)",
        enter = function()
            reset_world()
            ensure_primitives()
        end,
        run = function()
            lab.note(string.format(
                "primitives: 6 kinds round-trip, batch=%d, reject kind/param/shape=%s/%s/%s",
                primitive_batch_count,
                tostring(primitive_reject_kind),
                tostring(primitive_reject_param),
                tostring(primitive_reject_shape)
            ))
        end,
        read = function()
            return {
                { "kinds", #PRIMITIVE_KINDS },
                { "batch", primitive_batch_count },
                { "box", primitive_ids[1] and mesh.get(primitive_ids[1]) or "-" },
                { "reject kind", tostring(primitive_reject_kind) },
                { "reject param", tostring(primitive_reject_param) },
                { "reject shape", tostring(primitive_reject_shape) },
            }
        end,
        check = function(t)
            for i, row in ipairs(PRIMITIVE_KINDS) do
                local id = primitive_ids[i]
                t:ok(id ~= nil and entity.is_alive(id), row.name .. " spawned")
                if id and entity.is_alive(id) then
                    t:eq(mesh.get(id), row.spec, row.name .. " mesh.get round-trips the sentinel")
                end
            end
            t:eq(primitive_batch_count, 4, "primitive instancing stores four instances")
            t:ok(primitive_reject_kind, "unknown kind is rejected at mesh.set")
            t:ok(primitive_reject_param, "out-of-range size is rejected at mesh.set")
            t:ok(primitive_reject_shape, "prefix without ? is rejected at mesh.set")
            t:ok(primitive_material_ok, "mesh.set_material_texture binds a generated texture")
        end,
    },
}

-- 程序化地形/水面的采样面：与 `MeshRenderer.mesh` 用同一个 spec 串，保证
-- 玩法放置与可见网格不会各算一套。这里在创建时各调用一次（有断言，不是空跑）。
local TERRAIN_SPEC = "__terrain__?size=240&res=96&amp=2.4&seed=7"
local WATER_SPEC = "__water__?size=10&res=8&y=0.06&amp=0.02&seed=3"

local function probe_procedural_surfaces()
    local height = terrain3d.height_at(TERRAIN_SPEC, 0, 0)
    local bounds = terrain3d.bounds(TERRAIN_SPEC)
    local nx, ny, nz = terrain3d.normal_at(TERRAIN_SPEC, 0, 0)
    local slope = terrain3d.slope_at(TERRAIN_SPEC, 0, 0)
    local grass, moss, litter, bare = terrain3d.splat_at(TERRAIN_SPEC, 0, 0)
    local hit = terrain3d.raycast(TERRAIN_SPEC, 0, 50, 0, 0, -1, 0, 200)
    local raised = terrain3d.raise(TERRAIN_SPEC, 0, 0, 6, 1.25)
    local raised_height = terrain3d.height_at(raised, 0, 0)
    assert(type(height) == "number" and #bounds == 6, "terrain sampling")
    assert(nx * nx + ny * ny + nz * nz > 0.9, "terrain normal is unit-ish")
    assert(slope >= 0 and slope <= 90, "terrain slope is in degrees")
    assert(math.abs(grass + moss + litter + bare - 1) < 1e-4, "terrain splat is normalized")
    assert(raised_height - height > 1.2, "terrain raise edits the height field")
    assert(hit and #hit == 7, "terrain raycast hits the ground")
    -- 逐格网格：规格串是唯一状态，挖一格拿到的是新串而不是原地改；面数随表面积走。
    local all_cells = {}
    for index = 0, 26 do
        all_cells[index + 1] = index
    end
    local cells = cells3d.build({ cell = 1.0, x = 0, y = 0, z = 0, w = 3, h = 3, d = 3, solids = all_cells })
    local cells_solid, cells_faces = cells3d.count(cells)
    local dug = cells3d.dig(cells, 13)
    local dug_solid, dug_faces = cells3d.count(dug)
    assert(cells_solid == 27 and cells_faces == 54, "full 3x3x3 answers 27 cells / 54 faces")
    assert(dug_solid == 26 and dug_faces == 60, "digging the centre opens six inner faces")
    assert(dug ~= cells, "dig returns a new spec path instead of mutating in place")
    assert(cells3d.fill(dug, 13) == cells, "fill restores the original path byte for byte")
    assert(cells3d.solid_at(dug, 1, 1, 1) == false, "the dug cell is no longer solid")
    assert(cells3d.index(cells, 1, 1, 1) == 13, "index maps cell coords to the flat index")
    assert(cells3d.index(cells, 3, 0, 0) == nil, "index answers nil outside the region")
    local bx0, by0, bz0, bx1, by1, bz1 = cells3d.bounds(cells)
    assert(bx0 == 0 and bx1 == 3 and by1 == 3 and bz1 == 3, "bounds cover the whole region")
    local ok = pcall(function()
        return cells3d.dig(cells, 27)
    end)
    assert(not ok, "out-of-range cell index is an error, not a clamp")
    local level = water3d.level(WATER_SPEC)
    local surface = water3d.height_at(WATER_SPEC, 0, 0)
    local depth = water3d.depth_at(WATER_SPEC, TERRAIN_SPEC, 0, 0)
    assert(type(level) == "number" and type(surface) == "number", "water sampling")
    -- 深度是有符号的（地形高于水面时为负），这里只验证它能算出来。
    assert(type(depth) == "number", "water depth is numeric")
    -- 连续流：声明、读条数、停止、清空都要真的走一遍；探针不留流在 GPU 池里。
    particles.stream3d("demo_3d_probe", 0, 2, 0, 5, {life=1, size=0.1})
    assert(particles.stream_count() >= 1, "stream3d registers a continuous emitter")
    assert(particles.stop_stream3d("demo_3d_probe"), "stop_stream3d removes it")
    particles.clear_streams3d()
    assert(particles.stream_count() == 0, "clear_streams3d drops all Lua streams")
end

function M.on_create()
    -- 场景重载后实体 id 会变：高度场演示体重建、重加一次。
    heightfield_entity = nil
    heightfield_added = false
    load_clips()
    probe_procedural_surfaces()
    lab.start({
        scene = "api_3d",
        title = "3D Rendering",
        category = "3D",
        steps = steps,
        hide_scene_text = {},
    })
    log.info(string.format("demo_3d: animation3d.list returned %d clips", #clips))
end

function M.update()
    -- 宿主每帧推进 `animation3d_advance`；这里只读回时钟，顺便演示"球落地反弹"这类
    -- 速度控制（没有施加冲量的 API，速度就是唯一入口）。
    local warrior = live(WARRIOR)
    if warrior and #clips > 0 then
        lab.try(animation3d.time, warrior)
    end
    local ball = live(BALL)
    if ball then
        local velocity = lab.try(physics3d.get_velocity, ball)
        local position = lab.try(transform3d.get, ball)
        if velocity and position and position.y <= 0.45 and velocity.y < 0 then
            physics3d.set_velocity(ball, velocity.x, 3.2, velocity.z)
        end
    end

    -- 字母键交互：框架保留键（SPACE/方向键/R/F/F5/数字）不占用。
    if warrior and #clips > 0 then
        if input.just_pressed("d") then
            clip_index = clip_index % #clips + 1
            animation3d.set(warrior, clips[clip_index])
        elseif input.just_pressed("a") then
            clip_index = ((clip_index - 2) % #clips) + 1
            animation3d.set(warrior, clips[clip_index])
        end
        if input.just_pressed("p") then
            animation3d.set_paused(warrior, not animation3d.paused(warrior))
        end
    end
    if input.just_pressed("s") then
        local child = live(CHILD)
        if child then
            transform3d.move(child, 0.2, 0, 0)
        end
    end
    if input.just_pressed("c") then
        local probe = live(PROBE)
        if probe then
            physics3d.set_ccd(probe, not physics3d.get_ccd(probe))
        end
    end
    if input.just_pressed("v") then
        local probe = live(PROBE)
        if probe then
            physics3d.set_position(probe, PROBE_HOME.x, PROBE_HOME.y, PROBE_HOME.z)
            physics3d.set_velocity(probe, 0, -PROBE_SHOT, 0)
        end
    end
    if input.just_pressed("b") then
        debug_on = not debug_on
        lab.try(physics3d.debug_draw, debug_on)
    end

    return lab.tick()
end

function M.self_test()
    return lab.self_test()
end

function M.on_destroy()
    -- 本模块自己创建的实体与开关要收干净：运行期 spawn 的探针、3D 线框、场地改动。
    if probe_entity and entity.is_alive(probe_entity) then
        entity.destroy(probe_entity)
        probe_entity = nil
    end
    if nav_runner and entity.is_alive(nav_runner) then
        entity.destroy(nav_runner)
        nav_runner = nil
    end
    for i, id in ipairs(primitive_ids) do
        if id and entity.is_alive(id) then
            entity.destroy(id)
        end
        primitive_ids[i] = nil
    end
    if primitive_batch_id and entity.is_alive(primitive_batch_id) then
        entity.destroy(primitive_batch_id)
        primitive_batch_id = nil
    end
    -- 渲染展廊实体（地形/水面/五个 PBR 物体）也要收干净：它们只在 3.0 的三步里存在。
    for _, id in pairs(landscape_ids) do
        if id and entity.is_alive(id) then
            entity.destroy(id)
        end
    end
    landscape_ids = {}
    landscape_objects = {}
    landscape_terrain = nil
    landscape_water = nil
    if voxel_entity and entity.is_alive(voxel_entity) then
        entity.destroy(voxel_entity)
    end
    voxel_entity = nil
    reset_world()
    lab.stop()
end

-- 能力图谱门（`sample_project_capability_catalog_is_complete`）靠它核对步骤 id。
M.steps = steps

return M
