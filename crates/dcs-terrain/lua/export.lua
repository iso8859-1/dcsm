-- dcsm terrain export: samples terrain data in a running mission and writes
-- it to files for `dcsm terrain import`.
--
-- Expects a table `DCSM` (prepended by dcsm when it generates the mission):
--   name       human-readable name of the mission
--   budget     samples per frame
--   jobs       list of exports, run one after another, each with:
--     out        absolute path of its output file (the folder must exist)
--     theatre    map id;  name   human-readable name of this export
--     step       grid spacing in metres
--     x0, z0, nx, nz       the grid (x = x0 + i * step, z = z0 + j * step);
--     or discover = { step, min, max, margin }: find the map's land area first
--     airbases   true to export airfields (runways, parking)
--     features   true: instead of heights, the map objects (buildings, bridges,
--                ...) and the roads and railways in the grid's area; the grid
--                spacing is that of the road search; and water at 10 m
--                along shores and rivers
--     geo        true: instead of heights, coord.LOtoLL on the grid, and
--                coord.LLtoLO on a grid of ll_step degrees over the same area
--     objects    true: instead of heights, every map object id in
--                ids_from..ids_to, counted per type and cell of `step` metres
--
-- Each job writes its own file, so the jobs finished before DCS is closed
-- can be imported. Needs `io` in mission scripts: DCS removes it unless
-- MissionScripting.lua is de-sanitized. The script then says so and stops.

local FORMAT = 1
local A = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/'
local CH = {}
for i = 1, 64 do CH[i - 1] = A:sub(i, i) end

local function msg(text, seconds)
    trigger.action.outText('dcsm terrain export (' .. DCSM.name .. '):\n' .. text, seconds or 15, true)
end

local function log(text)
    env.info('dcsm terrain export: ' .. text)
end

if type(io) ~= 'table' or not io.open then
    log('io is not available: MissionScripting.lua is sanitized')
    msg('This mission needs file access for mission scripts, which DCS disables by default.\n\n'
        .. 'In <DCS install>/Scripts/MissionScripting.lua, comment out this line:\n'
        .. "    sanitizeModule('io')\n"
        .. "so that it reads:\n"
        .. "    --sanitizeModule('io')\n\n"
        .. 'Keep os and lfs sanitized. Then restart DCS and run this mission again.\n'
        .. 'DCS updates and repairs restore the file.', 600)
    return
end

-- Heights in decimetres above -1000 m, as three base-64 characters.
local function enc(h)
    local v = math.floor((h + 1000) * 10 + 0.5)
    if v < 0 then v = 0 elseif v > 262143 then v = 262143 end
    return CH[math.floor(v / 4096)] .. CH[math.floor(v / 64) % 64] .. CH[v % 64]
end

local getHeight, getSurfaceType = land.getHeight, land.getSurfaceType
local LAND, ROAD, RUNWAY = land.SurfaceType.LAND, land.SurfaceType.ROAD, land.SurfaceType.RUNWAY

-- Compact one-line serializer for airfield data.
local function ser(v)
    local t = type(v)
    if t == 'number' then
        if v == math.floor(v) and math.abs(v) < 1e15 then return string.format('%d', v) end
        return string.format('%.17g', v)
    elseif t == 'string' then
        return (string.format('%q', v):gsub('\\\n', '\\n'))
    elseif t == 'boolean' then
        return tostring(v)
    elseif t == 'table' then
        local parts = {}
        for k, x in pairs(v) do
            local key = type(k) == 'number' and ('[' .. k .. ']') or ('[' .. string.format('%q', tostring(k)) .. ']')
            parts[#parts + 1] = key .. '=' .. ser(x)
        end
        return '{' .. table.concat(parts, ',') .. '}'
    end
    return 'nil'
end

-- Parking stands as the dcsm hook wrote them (see stands_hook.lua):
-- stands[airbase id][stand index], or nil without the hook.
local stands_status = nil  -- nil: not needed; true: found; false: missing

local function load_stands(out_path, theatre)
    local path = out_path:match('^(.*[/\\])') .. theatre .. '_stands.lua'
    local f = io.open(path, 'r')
    if not f then
        log('no parking stand names: ' .. path .. ' is missing (dcsm terrain hook)')
        return nil
    end
    local text = f:read('*a')
    f:close()
    local chunk = loadstring(text)
    local ok, list = pcall(chunk or error)
    if not ok or type(list) ~= 'table' then
        log('cannot read ' .. path)
        return nil
    end
    local by_index = {}
    for id, spots in pairs(list) do
        by_index[id] = {}
        for _, s in ipairs(spots) do by_index[id][s.index] = s end
    end
    return by_index
end

local function export_airbases(out, job)
    local stands = load_stands(job.out, job.theatre)
    if stands_status ~= false then stands_status = stands ~= nil end
    local n = 0
    for _, ab in ipairs(world.getAirbases() or {}) do
        local ok, line = pcall(function()
            local desc = ab:getDesc() or {}
            local p = ab:getPoint()
            local record = {
                id = ab:getID(),
                name = ab:getName(),
                callsign = ab:getCallsign(),
                category = desc.category,
                x = p.x, y = p.y, z = p.z,
                runways = {},
                parking = {},
            }
            local okR, runways = pcall(ab.getRunways, ab)
            for i, r in ipairs(okR and runways or {}) do
                record.runways[i] = {
                    name = r.Name, course = r.course, length = r.length, width = r.width,
                    x = r.position.x, y = r.position.y, z = r.position.z,
                }
            end
            local okP, parking = pcall(ab.getParking, ab)
            for i, s in ipairs(okP and parking or {}) do
                local q = s.vTerminalPos or {}
                record.parking[i] = {
                    index = s.Term_Index, type = s.Term_Type, aircraft = s.TO_AC,
                    runway_distance = s.fDistToRW, x = q.x, y = q.y, z = q.z,
                }
                local stand = stands and stands[record.id] and stands[record.id][s.Term_Index]
                if stand then
                    local r = record.parking[i]
                    r.name, r.shelter = stand.name, stand.shelter
                    r.helicopters, r.airplanes = stand.helicopters, stand.airplanes
                    r.width, r.length, r.height = stand.width, stand.length, stand.height
                end
            end
            return ser(record)
        end)
        if ok then
            out:write('airbase ', line, '\n')
            n = n + 1
        else
            log('airbase skipped: ' .. tostring(line))
        end
    end
    return n
end

-- Progress text of the current job, set by `start_job`.
-- The lowest id of a map object the features jobs found (see object_steps).
local lowest_feature_id = nil
local job_label = ''

-- A step that samples a grid; true when finished. It works through the grid
-- in strips about 50 km wide (all rows of a strip, then the next strip):
-- DCS loads terrain in blocks on demand, and samples close together are many
-- times faster (Syria: about 19,000 samples/s over long rows, 300,000-600,000
-- within 50 km). `on_piece(row, first_column, heights, surfaces)` gets each
-- row piece of a strip (columns counted from 0).
local function grid_strips(x0, z0, step, nx, nz, label, on_piece)
    local width = math.max(1, math.min(nz, math.floor((DCSM.strip or 50000) / step)))
    local j0, i, done, total = 0, 0, 0, nx * nz
    return function()
        local budget = DCSM.budget or 20000
        while budget > 0 and j0 < nz do
            local j1 = math.min(j0 + width, nz) - 1
            local x = x0 + i * step
            local hs, ss = {}, {}
            for j = j0, j1 do
                local p = { x = x, y = z0 + j * step }
                hs[#hs + 1] = enc(getHeight(p))
                ss[#ss + 1] = getSurfaceType(p)
            end
            on_piece(i, j0, hs, ss)
            local n = j1 - j0 + 1
            budget = budget - n
            local before = math.floor(done * 10 / total)
            done = done + n
            if math.floor(done * 10 / total) > before then
                -- dcs.log timestamps are real time: a line every 10%.
                log(string.format('%s%s: %d%% (%d of %d samples)', job_label, label, math.floor(done * 100 / total), done, total))
            end
            i = i + 1
            if i >= nx then i, j0 = 0, j1 + 1 end
        end
        -- Percent only on screen: mission time runs slower than real time
        -- during the export, and real time is not available (os stays sanitized).
        msg(string.format('%s%s: %d%%', job_label, label, math.floor(done * 100 / total)), 5)
        return j0 >= nz
    end
end

-- The steps of one job. Each returns true when finished.
-- Map objects and roads in the area of grid `g` (x0, z0, step, nx, nz).
--
-- Objects: searched box by box; written as
--   t <type> <life> [<min x> <min y> <min z> <max x> <max y> <max z>]   once per type
--   o <id> <type> <x> <z> <heading>
-- Only objects inside the area are written (tiles share no objects).
--
-- Roads and railways: DCS has no list of them, only the closest road point
-- and a route along roads; traced from grid cells (see road_steps). Routes
-- are written as
--   r <roads|railroads> <x> <z> <x> <z> ...
-- Cells along the far edges are joined to the next tile's first cells, so
-- tiles connect; the import removes what overlaps.
-- Footprint of an object whose type has no box in DCS: how far from its
-- position a tiny search sphere still finds it, forward, back, right and
-- left (binary search to 0.5 m, up to 64 m). Nil if the search only finds
-- it at its position (then the search does not test its shape).
local function measure(id, p, pos)
    local function finds(dx, dz)
        local q = { x = p.x + pos.x.x * dx + pos.z.x * dz, y = p.y + 1, z = p.z + pos.x.z * dx + pos.z.z * dz }
        local found = false
        world.searchObjects(Object.Category.SCENERY, { id = world.VolumeType.SPHERE,
            params = { point = q, radius = 0.25 } }, function(o)
            if o:getName() == id then found = true; return false end
            return true
        end)
        return found
    end
    local function extent(ax, az)
        if finds(ax * 64, az * 64) then return 64 end
        local lo, hi = 0, 64
        while hi - lo > 0.5 do
            local mid = (lo + hi) / 2
            if finds(ax * mid, az * mid) then lo = mid else hi = mid end
        end
        return lo
    end
    local front, back, right, left = extent(1, 0), extent(-1, 0), extent(0, 1), extent(0, -1)
    if front + back < 1 and right + left < 1 then return nil end
    return { -back, 0, -left, front, 0, right }
end

-- Roads or railways of one kind in the area of grid `g`, in two passes.
--
-- Coarse: the centre of each grid cell is moved to the closest road (cells
-- with none within a cell size are left out), and neighbouring cells are
-- joined by DCS's route between their road points, unless it is a detour.
--
-- Fine: each coarse cell with a road nearby is sampled again in ROAD_SUB x
-- ROAD_SUB cells. A cell's closest road is only one road, so the coarse
-- pass misses roads that are never the closest to a cell centre (side
-- roads, the second track of a railway); the fine samples find them. Fine
-- samples on a road already traced add nothing; the others are joined to
-- their fine neighbours by routes, which links them into the network.
local ROAD_SUB = 4
-- A road point this close to a traced route is on it: routes on roads are
-- driving paths in the right-hand lane (the other lane is 3 to 5 m off);
-- railways have no lanes, but double tracks 4 to 5 m apart.
local ROAD_KNOWN = { roads = 5.5, railroads = 1.5 }

local function road_steps(g, out, run, kind)
    -- Traced routes, as segments in a hash of HASH-metre cells.
    local HASH = 50
    local segs = {}
    local function hkey(x, z) return math.floor(x / HASH) * 1048576 + math.floor(z / HASH) end
    local function add_route(path)
        for m = 2, #path do
            local a, b = path[m - 1], path[m]
            local seg = { a.x, a.y, b.x, b.y }
            local len = math.sqrt((b.x - a.x) ^ 2 + (b.y - a.y) ^ 2)
            local n = math.max(1, math.ceil(len / (HASH / 2)))
            local added = {}
            for k = 0, n do
                local t = k / n
                local key = hkey(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
                if not added[key] then
                    added[key] = true
                    local list = segs[key]
                    if not list then list = {}; segs[key] = list end
                    list[#list + 1] = seg
                end
            end
        end
    end
    local near = ROAD_KNOWN[kind]
    local function known(x, z)
        for di = -1, 1 do
            for dj = -1, 1 do
                local list = segs[hkey(x + di * HASH, z + dj * HASH)]
                if list then
                    for _, sg in ipairs(list) do
                        local dx, dz = sg[3] - sg[1], sg[4] - sg[2]
                        local l2 = dx * dx + dz * dz
                        local t = 0
                        if l2 > 0 then t = math.max(0, math.min(1, ((x - sg[1]) * dx + (z - sg[2]) * dz) / l2)) end
                        local px, pz = sg[1] + t * dx - x, sg[2] + t * dz - z
                        if px * px + pz * pz <= near * near then return true end
                    end
                end
            end
        end
        return false
    end
    -- Writes DCS's route from a to b unless it is a detour; true if written.
    -- Time spent in DCS's route search, by outcome (only where the clock
    -- is available: os is sanitized by default).
    local clock = os and os.clock
    local timing = { found = { 0, 0 }, detour = { 0, 0 }, none = { 0, 0 }, skipped = { 0, 0 } }
    local function timed(outcome, t0)
        if clock then
            local e = timing[outcome]
            e[1], e[2] = e[1] + 1, e[2] + clock() - t0
        end
    end
    local function timing_text()
        if not clock then return '' end
        local parts = {}
        for _, k in ipairs({ 'found', 'detour', 'none', 'skipped' }) do
            local e = timing[k]
            if e[1] > 0 then
                parts[#parts + 1] = string.format('%s %d x %.0f ms', k, e[1], 1000 * e[2] / e[1])
            end
        end
        timing = { found = { 0, 0 }, detour = { 0, 0 }, none = { 0, 0 }, skipped = { 0, 0 } }
        return ' (' .. table.concat(parts, ', ') .. ')'
    end
    local closest
    local function route(a, b)
        local d = math.sqrt((a[1] - b[1]) ^ 2 + (a[2] - b[2]) ^ 2)
        local t0 = clock and clock()
        -- Points on the same road have that road near their midpoint; if
        -- not, they are on different roads, and DCS's search for a route
        -- between them is slow (a detour or none, both left out): skipped.
        if d > 60 then
            local mx, mz = (a[1] + b[1]) / 2, (a[2] + b[2]) / 2
            local reach = math.max(25, 0.25 * d)
            if not closest(mx, mz, reach) then
                timed('skipped', t0)
                return false
            end
        end
        local ok, path = pcall(land.findPathOnRoads, kind, a[1], a[2], b[1], b[2])
        if not (ok and type(path) == 'table' and #path >= 2) then
            timed('none', t0)
            return false
        end
        local len, pts = 0, {}
        for m, q in ipairs(path) do
            if m > 1 then
                local r = path[m - 1]
                len = len + math.sqrt((q.x - r.x) ^ 2 + (q.y - r.y) ^ 2)
            end
            pts[#pts + 1] = string.format('%.1f %.1f', q.x, q.y)
        end
        -- A long detour means the points are not directly connected.
        if len > 2.5 * d + 200 then
            timed('detour', t0)
            return false
        end
        timed('found', t0)
        out:write('r ', kind, ' ', table.concat(pts, ' '), '\n')
        add_route(path)
        return true
    end
    local function wet(x, z)
        local s = getSurfaceType({ x = x, y = z })
        return s == land.SurfaceType.WATER or s == land.SurfaceType.SHALLOW_WATER
    end
    -- The closest road point to (cx, cz), if within `reach` on both axes.
    closest = function(cx, cz, reach)
        local ok, rx, rz = pcall(land.getClosestPointOnRoads, kind, cx, cz)
        if ok and type(rx) == 'number' and math.abs(rx - cx) <= reach and math.abs(rz - cz) <= reach then
            return { rx, rz }
        end
    end

    -- Coarse road point per cell (one extra row and column: the next
    -- tile's). Far from any road DCS takes long to find the closest one, so
    -- a tile whose centre has no road within its reach is skipped, and so
    -- are cells over water.
    local snapped, i, j = {}, 0, 0
    local any = nil
    run(function()
        if any == nil then
            local cx, cz = g.x0 + g.nx * g.step / 2, g.z0 + g.nz * g.step / 2
            any = closest(cx, cz, math.max(g.nx, g.nz) * g.step * 0.75 + g.step) ~= nil
            if not any then
                log('no ' .. kind .. ' in this tile')
                return true
            end
            return false
        end
        local budget = 25
        while i <= g.nx and budget > 0 do
            local cx, cz = g.x0 + (i + 0.5) * g.step, g.z0 + (j + 0.5) * g.step
            if not wet(cx, cz) then
                snapped[i * (g.nz + 1) + j] = closest(cx, cz, g.step)
                budget = budget - 1
            end
            j = j + 1
            if j > g.nz then
                j, i = 0, i + 1
                if i % 10 == 0 then
                    msg(string.format('%s%s: finding roads %d%%', job_label, kind, math.floor(100 * i / (g.nx + 1))), 5)
                end
            end
        end
        if i > g.nx then
            log(kind .. ': road points found')
            return true
        end
        return false
    end)
    -- Coarse routes to the neighbours in +x and +z.
    local pi, pj, routes = 0, 0, 0
    local seen = {}
    run(function()
        if not any then return true end
        local budget = 6
        while pi < g.nx and budget > 0 do
            local a = snapped[pi * (g.nz + 1) + pj]
            if a then
                for _, n in ipairs({ { pi + 1, pj }, { pi, pj + 1 } }) do
                    local bpt = snapped[n[1] * (g.nz + 1) + n[2]]
                    local key = bpt and string.format('%.0f %.0f %.0f %.0f', a[1], a[2], bpt[1], bpt[2])
                    if bpt and not seen[key] then
                        seen[key] = true
                        local d = math.sqrt((a[1] - bpt[1]) ^ 2 + (a[2] - bpt[2]) ^ 2)
                        -- Both ends on traced roads: nothing to add (the
                        -- network is made from the lines, not the routes).
                        if d > 1 and d < 3 * g.step and not (known(a[1], a[2]) and known(bpt[1], bpt[2])) then
                            budget = budget - 1
                            if route(a, bpt) then routes = routes + 1 end
                        end
                    end
                end
            end
            pj = pj + 1
            if pj >= g.nz then pj, pi = 0, pi + 1 end
        end
        msg(string.format('%s%s: %d%%', job_label, kind, math.floor(100 * pi / g.nx)), 5)
        if pi >= g.nx then
            log(routes .. ' ' .. kind .. ' routes' .. timing_text())
            return true
        end
        return false
    end)

    if g.fine_roads == false then return end

    -- Fine road points: in coarse cells with a road within a cell size of
    -- their centre (others have none inside), including the extra row and
    -- column (so that new roads cross tile edges). Fine cell (fi, fj);
    -- `fine` holds { x, z, new }.
    local fstep, fnx, fnz = g.step / ROAD_SUB, (g.nx + 1) * ROAD_SUB, (g.nz + 1) * ROAD_SUB
    local fine = {}
    local ci, cj, sub = 0, 0, 0
    local found, new = 0, 0
    run(function()
        if not any then return true end
        local budget = 25
        while ci <= g.nx and budget > 0 do
            if snapped[ci * (g.nz + 1) + cj] then
                local a, b = math.floor(sub / ROAD_SUB), sub % ROAD_SUB
                local fi, fj = ci * ROAD_SUB + a, cj * ROAD_SUB + b
                local cx, cz = g.x0 + (fi + 0.5) * fstep, g.z0 + (fj + 0.5) * fstep
                if not wet(cx, cz) then
                    local p = closest(cx, cz, fstep)
                    budget = budget - 1
                    if p then
                        found = found + 1
                        p[3] = not known(p[1], p[2])
                        if p[3] then new = new + 1 end
                        fine[fi * fnz + fj] = p
                    end
                end
                sub = sub + 1
            else
                sub = ROAD_SUB * ROAD_SUB
            end
            if sub >= ROAD_SUB * ROAD_SUB then
                sub, cj = 0, cj + 1
                if cj > g.nz then
                    cj, ci = 0, ci + 1
                    if ci % 5 == 0 then
                        msg(string.format('%s%s: finding more roads %d%%', job_label, kind, math.floor(100 * ci / g.nx)), 5)
                    end
                end
            end
        end
        if ci > g.nx then
            log(string.format('%s: %d fine road points, %d off the traced roads', kind, found, new))
            return true
        end
        return false
    end)
    -- Fine routes: from each new point to its new fine neighbours (all
    -- eight directions: a road may cross a cell corner), each pair once;
    -- where it has at most one new neighbour (the end of a new stretch),
    -- also to its nearest neighbour on a traced road (a junction). DCS's
    -- route search is slow on large maps, so no more than that.
    local fi, fj, froutes = 0, 0, 0
    run(function()
        if not any then return true end
        local budget = 6
        while fi < fnx and budget > 0 do
            local a = fine[fi * fnz + fj]
            if a and a[3] then
                local new_neighbours, nearest, nearest_d = 0, nil, math.huge
                for di = -1, 1 do
                    for dj = -1, 1 do
                        local ni, nj = fi + di, fj + dj
                        local b = (di ~= 0 or dj ~= 0) and ni >= 0 and nj >= 0 and ni < fnx and nj < fnz
                            and fine[ni * fnz + nj]
                        if b then
                            local d = math.sqrt((a[1] - b[1]) ^ 2 + (a[2] - b[2]) ^ 2)
                            if b[3] then
                                new_neighbours = new_neighbours + 1
                                -- A pair of new points once (from the
                                -- first); skipped if both are on routes
                                -- traced since.
                                if ni * fnz + nj > fi * fnz + fj and d > 1
                                    and not (known(a[1], a[2]) and known(b[1], b[2])) then
                                    budget = budget - 1
                                    if route(a, b) then froutes = froutes + 1 end
                                end
                            elseif d > 1 and d < nearest_d then
                                nearest, nearest_d = b, d
                            end
                        end
                    end
                end
                if new_neighbours <= 1 and nearest then
                    budget = budget - 1
                    if route(a, nearest) then froutes = froutes + 1 end
                end
            end
            fj = fj + 1
            if fj >= fnz then
                fj, fi = 0, fi + 1
                if fi % 20 == 0 then
                    msg(string.format('%s%s: joining more roads %d%%', job_label, kind, math.floor(100 * fi / fnx)), 5)
                end
            end
        end
        if fi >= fnx then
            log(froutes .. ' more ' .. kind .. ' routes' .. timing_text())
            return true
        end
        return false
    end)
end

local function feature_steps(g, out, run)
    local x1, z1 = g.x0 + g.nx * g.step, g.z0 + g.nz * g.step
    local BOX = 5000
    local boxes = {}
    for bx = g.x0, x1 - 1, BOX do
        for bz = g.z0, z1 - 1, BOX do boxes[#boxes + 1] = { bx, bz } end
    end
    local types, objects, b = {}, 0, 1
    -- Types without a box in DCS: an example object each, measured after the box.
    local unsized = {}
    run(function()
        local budget = 4
        while b <= #boxes and budget > 0 do
            local bx, bz = boxes[b][1], boxes[b][2]
            local ex, ez = math.min(bx + BOX, x1), math.min(bz + BOX, z1)
            local volume = { id = world.VolumeType.BOX, params = {
                min = { x = bx, y = -1000, z = bz }, max = { x = ex, y = 10000, z = ez } } }
            world.searchObjects(Object.Category.SCENERY, volume, function(obj)
                local okP, pos = pcall(obj.getPosition, obj)
                if not okP or not pos then return true end
                local p = pos.p
                if p.x < bx or p.x >= ex or p.z < bz or p.z >= ez then return true end
                local t = obj:getTypeName()
                if not types[t] then
                    types[t] = true
                    local okD, d = pcall(obj.getDesc, obj)
                    local life = okD and d and d.life or 0
                    local box = okD and d and d.box
                    if box and box.min and box.max then
                        out:write(string.format('t %s %s %.2f %.2f %.2f %.2f %.2f %.2f\n', t, ser(life),
                            box.min.x, box.min.y, box.min.z, box.max.x, box.max.y, box.max.z))
                    else
                        unsized[#unsized + 1] = { t, life, obj:getName(), p, pos }
                    end
                end
                local heading = math.atan2(pos.x.z, pos.x.x)
                local name = tostring(obj:getName())
                out:write(string.format('o %s %s %.1f %.1f %.4f\n', name, t, p.x, p.z, heading))
                local idn = tonumber(name)
                if idn and (lowest_feature_id == nil or idn < lowest_feature_id) then lowest_feature_id = idn end
                objects = objects + 1
                return true
            end)
            b, budget = b + 1, budget - 1
            for _, u in ipairs(unsized) do
                local okM, m = pcall(measure, u[3], u[4], u[5])
                if okM and m then
                    out:write(string.format('t %s %s %.2f %.2f %.2f %.2f %.2f %.2f\n', u[1], ser(u[2]),
                        m[1], m[2], m[3], m[4], m[5], m[6]))
                else
                    out:write(string.format('t %s %s\n', u[1], ser(u[2])))
                end
            end
            unsized = {}
        end
        msg(string.format('%smap objects: %d%% (%d)', job_label, math.floor(100 * (b - 1) / #boxes), objects), 5)
        if b > #boxes then
            log(objects .. ' map objects')
            return true
        end
        return false
    end)

    -- Not if dcsm read them from the map's files.
    if g.roads == false then return end
    for _, kind in ipairs({ 'roads', 'railroads' }) do
        road_steps(g, out, run, kind)
    end
end

-- Water at 10 m where water meets land: samples the tile every 100 m, then
-- every 100 m cell with water at some but not all corners at 10 m, and
-- follows water across cell edges, so that rivers narrower than 100 m are
-- traced between the coarse samples that hit them. Cells inside larger
-- water (all corners water) are left to the grids. Writes each sampled cell
-- as `w <ci> <cj> <bits>`: global 100 m cell indices, ten rows of three hex
-- digits (bit b of row a: the sample at x + (a + 0.5) * 10, z + (b + 0.5) * 10).
local function water_steps(g, out, run)
    local C, N = 100, 10
    local F = C / N
    local WATER, SHALLOW = land.SurfaceType.WATER, land.SurfaceType.SHALLOW_WATER
    local function wet(x, z)
        local s = getSurfaceType({ x = x, y = z })
        return s == WATER or s == SHALLOW
    end
    local ncx, ncz = math.floor(g.nx * g.step / C), math.floor(g.nz * g.step / C)
    local ci0, cj0 = math.floor(g.x0 / C + 0.5), math.floor(g.z0 / C + 0.5)
    local corner = {}
    local function wet_corner(i, j) return corner[i * (ncz + 1) + j] end
    local function all_corners(i, j)
        return wet_corner(i, j) and wet_corner(i + 1, j) and wet_corner(i, j + 1) and wet_corner(i + 1, j + 1)
    end
    local queue, seen = {}, {}
    local function push(i, j)
        if i < 0 or j < 0 or i >= ncx or j >= ncz then return end
        local k = i * ncz + j
        if seen[k] then return end
        seen[k] = true
        queue[#queue + 1] = { i, j }
    end
    local row = 0
    run(function()
        local budget = 40000
        while row <= ncx and budget > 0 do
            local x = g.x0 + row * C
            for j = 0, ncz do
                if wet(x, g.z0 + j * C) then corner[row * (ncz + 1) + j] = true end
            end
            row, budget = row + 1, budget - (ncz + 1)
        end
        msg(string.format('%swater: %d%%', job_label, math.floor(50 * row / (ncx + 1))), 5)
        if row <= ncx then return false end
        for i = 0, ncx - 1 do
            for j = 0, ncz - 1 do
                local any = wet_corner(i, j) or wet_corner(i + 1, j) or wet_corner(i, j + 1) or wet_corner(i + 1, j + 1)
                if any and not all_corners(i, j) then push(i, j) end
            end
        end
        log(#queue .. ' water cells to sample')
        return true
    end)
    local q, written = 1, 0
    run(function()
        local budget = 150
        while q <= #queue and budget > 0 do
            local i, j = queue[q][1], queue[q][2]
            q, budget = q + 1, budget - 1
            local xc, zc = g.x0 + i * C, g.z0 + j * C
            local rows, count = {}, 0
            local south, north, west, east = false, false, false, false
            for a = 0, N - 1 do
                local bits = 0
                for b = 0, N - 1 do
                    if wet(xc + (a + 0.5) * F, zc + (b + 0.5) * F) then
                        bits = bits + 2 ^ b
                        count = count + 1
                        if a == 0 then south = true elseif a == N - 1 then north = true end
                        if b == 0 then west = true elseif b == N - 1 then east = true end
                    end
                end
                rows[#rows + 1] = string.format('%03x', bits)
            end
            out:write('w ', ci0 + i, ' ', cj0 + j, ' ', count == 0 and '0' or table.concat(rows), '\n')
            written = written + 1
            -- Follow water into neighbours, unless they are inside larger water.
            local function follow(ni, nj)
                if ni >= 0 and nj >= 0 and ni < ncx and nj < ncz and not all_corners(ni, nj) then push(ni, nj) end
            end
            if south then follow(i - 1, j) end
            if north then follow(i + 1, j) end
            if west then follow(i, j - 1) end
            if east then follow(i, j + 1) end
        end
        msg(string.format('%swater: %d cells at 10 m', job_label, written), 5)
        if q > #queue then
            log(written .. ' water cells at 10 m')
            return true
        end
        return false
    end)
end

-- Every map object by id: mission scripts cannot search for trees, but
-- every map object has an id, and Object.isExist / getTypeName / getPoint
-- take a table with just that id. Counts objects per type and cell and
-- writes the counts every few million ids, so the file stays small (some
-- 15 million objects on Caucasus) and a stopped run keeps what it wrote.
local function object_steps(job, out, run)
    local CELL, CHUNK = job.step, 5000000
    -- ids_from 0: start a margin below the lowest map object the features
    -- jobs of this mission found (lower ids are airfields and units).
    if job.ids_from == 0 then
        if lowest_feature_id == nil then
            error('no map objects found by the features jobs before this one')
        end
        job.ids_from = math.max(1, lowest_feature_id - job.ids_margin)
    end
    local id, to = job.ids_from, job.ids_to
    local isExist, getTypeName, getPoint = Object.isExist, Object.getTypeName, Object.getPoint
    local o = { id_ = 0 }
    local counts, found = {}, 0
    local floor = math.floor
    local function flush()
        for t, cells in pairs(counts) do
            local parts, k = { 'c ', t }, 0
            for key, n in pairs(cells) do
                parts[#parts + 1] = string.format(' %d %d %d', floor(key / 65536) - 32768, key % 65536 - 32768, n)
                k = k + 1
                if k >= 2000 then
                    out:write(table.concat(parts), '\n')
                    parts, k = { 'c ', t }, 0
                end
            end
            if k > 0 then out:write(table.concat(parts), '\n') end
        end
        counts = {}
        out:write('p ', string.format('%.0f', id), '\n')
        out:flush()
    end
    out:write(string.format('cells %s\nids %.0f %.0f\n', ser(CELL), id, to))
    local next_flush = id + CHUNK
    run(function()
        local budget, objects = 300000, 4000
        while id < to and budget > 0 and objects > 0 do
            o.id_ = id
            if isExist(o) then
                objects = objects - 1
                local okT, t = pcall(getTypeName, o)
                -- Smoke effects (fires on the map) are objects too.
                if okT and type(t) == 'string' and t:sub(1, 6) ~= 'Smoke#' then
                    t = t:gsub('%s', '_')
                    local okP, p = pcall(getPoint, o)
                    if okP and p then
                        local key = (floor(p.x / CELL) + 32768) * 65536 + floor(p.z / CELL) + 32768
                        local cells = counts[t]
                        if not cells then
                            cells = {}
                            counts[t] = cells
                        end
                        cells[key] = (cells[key] or 0) + 1
                        found = found + 1
                    end
                end
            end
            id, budget = id + 1, budget - 1
            if id >= next_flush then
                flush()
                next_flush = next_flush + CHUNK
            end
        end
        msg(string.format('%smap objects: %d%% (%d found)', job_label,
            floor(100 * (id - job.ids_from) / (to - job.ids_from)), found), 5)
        if id < to then return false end
        flush()
        log(found .. ' map objects')
        return true
    end)
end

-- DCS's conversion between map coordinates and latitude/longitude: on the
-- grid, and back on a grid of latitudes and longitudes around it.
local function geo_steps(job, out, run)
    run(function()
        local g = job
        out:write(string.format('grid %s %s %s %d %d\n', ser(g.step), ser(g.x0), ser(g.z0), g.nx, g.nz))
        local minLat, maxLat, minLon, maxLon = 90, -90, 180, -180
        for i = 0, g.nx - 1 do
            for j = 0, g.nz - 1 do
                local lat, lon = coord.LOtoLL({ x = g.x0 + i * g.step, y = 0, z = g.z0 + j * g.step })
                out:write(string.format('g %.9f %.9f\n', lat, lon))
                minLat, maxLat = math.min(minLat, lat), math.max(maxLat, lat)
                minLon, maxLon = math.min(minLon, lon), math.max(maxLon, lon)
            end
        end
        local d = job.ll_step
        local lat0, lon0 = math.floor(minLat / d) * d, math.floor(minLon / d) * d
        local nlat = math.ceil((maxLat - lat0) / d) + 1
        local nlon = math.ceil((maxLon - lon0) / d) + 1
        out:write(string.format('llgrid %s %.6f %.6f %d %d\n', ser(d), lat0, lon0, nlat, nlon))
        for a = 0, nlat - 1 do
            for b = 0, nlon - 1 do
                local p = coord.LLtoLO(lat0 + a * d, lon0 + b * d, 0)
                out:write(string.format('l %.3f %.3f\n', p.x, p.z))
            end
        end
        log(string.format('geo: %d map points, %d latitude/longitude points', g.nx * g.nz, nlat * nlon))
        return true
    end)
end

-- DCS's own line of sight, to check the editor's against: from each
-- observer along rays, to targets at a few heights above the ground.
local function visibility_steps(job, out, run)
    local targets = {}
    for i, h in ipairs(job.targets) do targets[i] = ser(h) end
    out:write(string.format('los %s %s\n', ser(job.eye), table.concat(targets, ' ')))
    local checks = 0
    for _, o in ipairs(job.observers) do
        local eye
        for r = 0, job.rays - 1 do
            run(function()
                if not eye then
                    eye = { x = o.x, y = land.getHeight({ x = o.x, y = o.z }) + job.eye, z = o.z }
                    out:write(string.format('o %s %s %s\n', ser(o.x), ser(o.z), ser(eye.y)))
                end
                local a = 2 * math.pi * r / job.rays
                local d = job.ray_step
                while d <= job.radius do
                    local x, z = o.x + d * math.cos(a), o.z + d * math.sin(a)
                    local ground = land.getHeight({ x = x, y = z })
                    local seen = {}
                    for i, h in ipairs(job.targets) do
                        seen[i] = land.isVisible(eye, { x = x, y = ground + h, z = z }) and '1' or '0'
                        checks = checks + 1
                    end
                    out:write(string.format('v %.1f %.1f %.2f %s\n', x, z, ground, table.concat(seen)))
                    d = d + job.ray_step
                end
                return true
            end)
        end
    end
    run(function()
        out:flush()
        log(string.format('line of sight: %d checks from %d observers', checks, #job.observers))
        return true
    end)
end

local function job_steps(job, out)
    local steps = {}
    local function run(fn) steps[#steps + 1] = fn end
    if job.visibility then
        visibility_steps(job, out, run)
        return steps
    end
    if job.geo then
        geo_steps(job, out, run)
        return steps
    end
    if job.objects then
        object_steps(job, out, run)
        return steps
    end
    if job.features then
        local g = { x0 = job.x0, z0 = job.z0, step = job.step, nx = job.nx, nz = job.nz, fine_roads = job.fine_roads, roads = job.roads }
        out:write(string.format('grid %s %s %s %d %d\n', ser(g.step), ser(g.x0), ser(g.z0), g.nx, g.nz))
        feature_steps(g, out, run)
        water_steps(g, out, run)
        run(function() out:flush(); return true end)
        return steps
    end
    local grid = nil
    if job.discover then
        -- Find the map area on a coarse grid first. Outside the modelled map
        -- DCS reports filler ground of one constant height (5 m on Caucasus):
        -- the most common ground height, if it makes up over a quarter of all
        -- ground samples (and at least 100), is that filler and does not count.
        local d = job.discover
        local n = math.floor((d.max - d.min) / d.step) + 1
        local ground, counts = {}, {}
        run(grid_strips(d.min, d.min, d.step, n, n, 'finding the map area', function(r, j0, hs, ss)
            local x = d.min + r * d.step
            for j, s in ipairs(ss) do
                if s == LAND or s == ROAD or s == RUNWAY then
                    local h = hs[j]
                    ground[#ground + 1] = { x, d.min + (j0 + j - 1) * d.step, h }
                    counts[h] = (counts[h] or 0) + 1
                end
            end
        end))
        run(function()
            local filler, most = nil, 0
            for h, c in pairs(counts) do
                if c > most then filler, most = h, c end
            end
            if most < 100 or most * 4 <= #ground then filler = nil end
            local minX, maxX, minZ, maxZ
            for _, g in ipairs(ground) do
                if g[3] ~= filler then
                    minX = math.min(minX or g[1], g[1]); maxX = math.max(maxX or g[1], g[1])
                    minZ = math.min(minZ or g[2], g[2]); maxZ = math.max(maxZ or g[2], g[2])
                end
            end
            if not minX then error('no land found') end
            log(string.format('map area: x %d..%d, z %d..%d', minX, maxX, minZ, maxZ))
            local s = job.step
            local x0 = math.floor((minX - d.margin) / s) * s
            local z0 = math.floor((minZ - d.margin) / s) * s
            grid = { x0 = x0, z0 = z0, step = s,
                nx = math.floor((maxX + d.margin - x0) / s) + 1,
                nz = math.floor((maxZ + d.margin - z0) / s) + 1 }
            return true
        end)
    else
        grid = { x0 = job.x0, z0 = job.z0, step = job.step, nx = job.nx, nz = job.nz }
    end

    local sampler
    run(function()
        if not sampler then
            out:write(string.format('grid %s %s %s %d %d\n', ser(grid.step), ser(grid.x0), ser(grid.z0), grid.nx, grid.nz))
            sampler = grid_strips(grid.x0, grid.z0, grid.step, grid.nx, grid.nz, 'heights', function(r, j0, hs, ss)
                out:write('h ', r, ' ', j0, ' ', table.concat(hs), '\n')
                out:write('s ', r, ' ', j0, ' ', table.concat(ss), '\n')
            end)
        end
        local finished = sampler()
        out:flush()
        return finished
    end)

    if job.airbases then
        run(function()
            log(export_airbases(out, job) .. ' airbases')
            return true
        end)
    end
    return steps
end

local jobs = DCSM.jobs
local job_index, out, steps, current = 0, nil, nil, 1
local failed = 0

-- Whether `path` is a complete export: it ends with the line 'done'.
local function is_finished(path)
    -- DCS's file handles have no seek: read it all.
    local f = io.open(path, 'rb')
    if not f then return false end
    local text = f:read('*a') or ''
    f:close()
    return text:sub(-8):match('\ndone\r?\n$') ~= nil
end

-- Opens the next job's file; false when there are no more jobs.
local function start_job()
    job_index = job_index + 1
    local job = jobs[job_index]
    if not job then return false end
    job_label = #jobs > 1 and string.format('%d of %d (%s), ', job_index, #jobs, job.name) or ''
    -- A run before (stopped later) finished this one already: keep it.
    if is_finished(job.out) then
        log('already done: ' .. job.out)
        return start_job()
    end
    local err
    out, err = io.open(job.out, 'w')
    if not out then
        log('cannot write ' .. job.out .. ': ' .. tostring(err))
        msg('Cannot write ' .. job.out .. ':\n' .. tostring(err), 600)
        failed = failed + 1
        return start_job()
    end
    out:write('dcsm-terrain ', FORMAT, '\n')
    out:write('theatre ', job.theatre, '\n')
    out:write('name ', job.name, '\n')
    out:write('kind ', job.visibility and 'visibility' or job.geo and 'geo' or job.objects and 'objects' or job.features and 'features' or job.discover and 'overview' or 'tile', '\n')
    steps, current = job_steps(job, out), 1
    log('start: ' .. job.out)
    return true
end

local function tick()
    local ok, finished = pcall(steps[current])
    if not ok then
        log('failed: ' .. tostring(finished))
        out:write('error ', (tostring(finished):gsub('\n', ' ')), '\n')
        out:close()
        failed = failed + 1
        msg('Failed: ' .. tostring(finished), 30)
        current = #steps + 1
    elseif finished then
        current = current + 1
        if current > #steps then
            out:write('done\n')
            out:close()
            log('done: ' .. jobs[job_index].out)
        end
    end
    if current > #steps and not start_job() then
        local text = failed == 0 and 'Done.' or string.format('Finished; %d of %d exports failed (see dcs.log).', failed, #jobs)
        if stands_status == false then
            text = text .. '\n\nParking stand names are missing (needed to put aircraft on parking '
                .. 'spots). Run\n    dcsm terrain hook\nonce, restart DCS and run this mission again.'
        end
        msg(text .. ' You can quit now and run:\n    dcsm terrain import', 600)
        return nil
    end
    return timer.getTime() + 0.01
end

-- Start once, a second after the mission starts; `tick` then reschedules itself.
timer.scheduleFunction(function()
    if start_job() then
        timer.scheduleFunction(tick, nil, timer.getTime() + 0.01)
    else
        msg('Nothing to export.', 600)
    end
    return nil
end, nil, timer.getTime() + 1)
