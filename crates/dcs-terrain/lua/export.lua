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
local function job_steps(job, out)
    local steps = {}
    local function run(fn) steps[#steps + 1] = fn end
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

-- Opens the next job's file; false when there are no more jobs.
local function start_job()
    job_index = job_index + 1
    local job = jobs[job_index]
    if not job then return false end
    job_label = #jobs > 1 and string.format('%d of %d (%s), ', job_index, #jobs, job.name) or ''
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
    out:write('kind ', job.discover and 'overview' or 'tile', '\n')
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
