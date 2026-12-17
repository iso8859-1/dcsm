-- dcsm terrain: parking stand hook.
--
-- A DCS user-interface hook, installed by `dcsm terrain hook` into
-- Saved Games\DCS\Scripts\Hooks\. It does nothing in normal missions. When a
-- dcsm terrain export mission loads, it asks DCS's terrain module for the
-- parking stands of every airfield on the map: the list the mission editor
-- uses, with the stand names a unit's `parking_id` needs, which mission
-- scripts cannot get. It writes them to
--   Saved Games\DCS\dcsm-terrain\<theatre>_stands.lua
-- where the export mission reads them and adds them to its airfield data.
-- It also writes the sizes of all aircraft types from DCS's unit database
-- (wing span or rotor diameter, length, height) to
--   Saved Games\DCS\dcsm-terrain\aircraft.lua
-- for `dcsm terrain import`, so that only stands that fit are offered.
-- Everything runs protected; problems go to dcs.log.

local MARKER = 'dcsm terrain export'

local dcs_log = log

local function log_info(text)
    if dcs_log and dcs_log.write then pcall(dcs_log.write, 'DCSM', dcs_log.INFO, text) end
end

local function num(v)
    return tonumber(v) or 0
end

-- Size fields of a unit type: numbers whose key names a dimension.
local SIZE_WORDS = { 'span', 'length', 'height', 'width', 'diameter', 'radius' }

local function size_fields(u)
    local out = {}
    for k, v in pairs(u) do
        if type(k) == 'string' and type(v) == 'number' then
            local lk = k:lower()
            for _, w in ipairs(SIZE_WORDS) do
                if lk:find(w, 1, true) then out[k] = v break end
            end
        end
    end
    return out
end

-- The mission editor's unit database, wherever this DCS version keeps it.
local function unit_db(report)
    local candidates = {}
    local ok, m = pcall(require, 'me_db_api')
    report[#report + 1] = 'require me_db_api: ' .. (ok and type(m) or tostring(m))
    if ok and type(m) == 'table' then
        candidates[#candidates + 1] = m.db
        candidates[#candidates + 1] = m
    end
    candidates[#candidates + 1] = rawget(_G, 'db')
    candidates[#candidates + 1] = rawget(_G, 'DB')
    for _, c in ipairs(candidates) do
        if type(c) == 'table' and type(c.Units) == 'table' then return c end
    end
    if ok and type(m) == 'table' then
        local keys = {}
        for k in pairs(m) do keys[#keys + 1] = tostring(k) end
        table.sort(keys)
        report[#report + 1] = 'me_db_api keys: ' .. table.concat(keys, ' ')
    end
end

local function export_aircraft(dir)
    local report = {}
    local db = unit_db(report)
    local lines = {}
    local count = 0
    local function add(list, category)
        for _, u in ipairs(list or {}) do
            if type(u) == 'table' and type(u.type) == 'string' then
                local f = size_fields(u)
                local span = f.wing_span or f.WingSpan or f.rotor_diameter or f.width
                count = count + 1
                local raw = {}
                for k, v in pairs(f) do raw[#raw + 1] = string.format('[%q] = %.3f', k, v) end
                table.sort(raw)
                lines[#lines + 1] = string.format(
                    '[%q] = { category = %q, span = %s, length = %s, height = %s, dcs = { %s } },',
                    u.type, category, span and string.format('%.3f', span) or 'nil',
                    f.length and string.format('%.3f', f.length) or 'nil',
                    f.height and string.format('%.3f', f.height) or 'nil', table.concat(raw, ', '))
            end
        end
    end
    if db then
        local planes = db.Units.Planes and db.Units.Planes.Plane
        local helis = db.Units.Helicopters and db.Units.Helicopters.Helicopter
        report[#report + 1] = string.format('planes: %s, helicopters: %s', type(planes), type(helis))
        add(planes, 'plane')
        add(helis, 'helicopter')
    else
        report[#report + 1] = 'no unit database found'
    end
    report[#report + 1] = count .. ' aircraft types'
    local f = assert(io.open(dir .. 'aircraft.lua', 'w'))
    f:write('-- dcsm terrain: aircraft sizes from DCS, written by the dcsm hook\n')
    for _, r in ipairs(report) do f:write('-- ', r, '\n') end
    f:write('aircraft = {\n', table.concat(lines, '\n'), '\n}\n')
    f:close()
    log_info('aircraft sizes: ' .. table.concat(report, '; '))
end

local function export()
    local ok, mission = pcall(function() return DCS.getCurrentMission().mission end)
    if not ok or type(mission) ~= 'table' then return end
    if type(mission.initScript) ~= 'string' or not mission.initScript:find(MARKER, 1, true) then
        return
    end
    local theatre = mission.theatre or 'unknown'
    local Terrain = require('terrain')
    local airdromes = Terrain.GetTerrainConfig('Airdromes') or {}
    local flags = { 'SHELTER', 'FOR_HELICOPTERS', 'FOR_AIRPLANES', 'WIDTH', 'LENGTH', 'HEIGHT' }

    local lines = { '-- dcsm terrain: parking stands of ' .. theatre .. ', written by the dcsm hook', 'return {' }
    local airfields, stands = 0, 0
    for id, ad in pairs(airdromes) do
        if type(ad) == 'table' and ad.roadnet then
            local okS, list = pcall(Terrain.getStandList, ad.roadnet, flags)
            if okS and type(list) == 'table' then
                airfields = airfields + 1
                lines[#lines + 1] = string.format('[%d] = {', tonumber(id) or 0)
                for _, s in ipairs(list) do
                    local p = s.params or {}
                    stands = stands + 1
                    lines[#lines + 1] = string.format(
                        '{ index = %d, name = %q, flag = %d, shelter = %s, helicopters = %s, airplanes = %s, '
                            .. 'width = %.3f, length = %.3f, height = %.3f, x = %.3f, z = %.3f },',
                        s.crossroad_index or -1, tostring(s.name or ''), num(s.flag),
                        tostring(p.SHELTER == '1'), tostring(p.FOR_HELICOPTERS == '1'),
                        tostring(p.FOR_AIRPLANES == '1'), num(p.WIDTH), num(p.LENGTH), num(p.HEIGHT),
                        num(s.x), num(s.y))
                end
                lines[#lines + 1] = '},'
            end
        end
    end
    lines[#lines + 1] = '}'

    local dir = lfs.writedir() .. 'dcsm-terrain/'
    lfs.mkdir(dir)
    local okA, errA = pcall(export_aircraft, dir)
    if not okA then log_info('aircraft sizes failed: ' .. tostring(errA)) end
    local path = dir .. theatre .. '_stands.lua'
    local f = assert(io.open(path, 'w'))
    f:write(table.concat(lines, '\n'), '\n')
    f:close()
    log_info(string.format('%d stands of %d airfields written to %s', stands, airfields, path))
end

local handler = {}
function handler.onMissionLoadEnd()
    local ok, err = pcall(export)
    if not ok then log_info('stand export failed: ' .. tostring(err)) end
end

DCS.setUserCallbacks(handler)
