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
-- for `dcsm terrain import`, so that only stands that fit are offered, and
-- the unit types (display names, the countries that have them, defaults for
-- new aircraft) and countries to
--   Saved Games\DCS\dcsm-terrain\units.lua
-- and what the pylons of all aircraft can carry, with names and weights, to
--   Saved Games\DCS\dcsm-terrain\weapons.lua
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
    report[#report + 1] = 'require me_db_api: ' .. (ok and type(m) or tostring(m):match('[^\r\n]*'))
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

-- Lua literal for plain data (strings, numbers, booleans, tables).
local function lit(v, depth)
    depth = depth or 0
    local t = type(v)
    if t == 'string' then return string.format('%q', v) end
    if t == 'number' then
        if v == math.floor(v) and math.abs(v) < 1e15 then return string.format('%d', v) end
        return string.format('%.6g', v)
    end
    if t == 'boolean' then return tostring(v) end
    if t ~= 'table' or depth > 4 then return 'nil' end
    local parts = {}
    for i, x in ipairs(v) do parts[#parts + 1] = lit(x, depth + 1) end
    local keys = {}
    for k in pairs(v) do
        if type(k) == 'string' then keys[#keys + 1] = k end
    end
    table.sort(keys)
    for _, k in ipairs(keys) do parts[#parts + 1] = string.format('[%q] = %s', k, lit(v[k], depth + 1)) end
    return '{ ' .. table.concat(parts, ', ') .. ' }'
end

local function key_list(t)
    local keys = {}
    for k, v in pairs(t or {}) do keys[#keys + 1] = tostring(k) .. ':' .. type(v) end
    table.sort(keys)
    return table.concat(keys, ' ')
end

-- Names of tasks in a DCS task list ({ { Name = 'CAP', ... }, ... }).
local function task_names(list)
    local out = {}
    for _, t in ipairs(type(list) == 'table' and list or {}) do
        if type(t) == 'table' and t.Name then out[#out + 1] = t.Name end
    end
    return out
end

-- The module a mission using unit type `u` requires (its `requiredModules`
-- entry), as the mission editor decides it when saving: the plugin the type
-- comes from, unless that is a core plugin or the type has a core variant.
local function required_module(u, plugins)
    local o = u._origin
    if type(o) ~= 'string' or o == 'WIP units' then return nil end
    local p = plugins[o]
    if type(p) == 'table' and p.is_core then return nil end
    if type(u._replace_origin_) == 'table' then
        for origin in pairs(u._replace_origin_) do
            if origin == '_core_' then return nil end
            local po = plugins[origin]
            if type(po) == 'table' and po.is_core then return nil end
        end
    end
    return o
end

-- The mission editor's plugins by id (`pluginsById`, a global of the editor;
-- hooks have their own globals). Returns the table and where it came from.
local function find_plugins()
    local tried = {}
    local function by_id(list)
        local t = {}
        for _, m in pairs(list) do
            if type(m) == 'table' and m.id and m.applied then t[m.id] = m end
        end
        return t
    end
    local envs = { { 'hook globals', _G } }
    if type(getfenv) == 'function' then
        local ok, env = pcall(getfenv, 0)
        if ok and type(env) == 'table' then envs[#envs + 1] = { 'thread globals', env } end
    end
    for _, e in ipairs(envs) do
        local name, env = e[1], e[2]
        local ok, v = pcall(function() return env.pluginsById end)
        if ok and type(v) == 'table' and next(v) then return v, name .. '.pluginsById' end
        ok, v = pcall(function() return env.plugins end)
        if ok and type(v) == 'table' and next(v) then return by_id(v), name .. '.plugins' end
        tried[#tried + 1] = name
    end
    return nil, 'tried ' .. table.concat(tried, ', ')
end

local function export_units(dir)
    local report = {}
    local db = unit_db(report)
    local lines = {}
    local function line(s) lines[#lines + 1] = s end
    local plugins, source = find_plugins()
    if plugins then
        report[#report + 1] = 'plugins from ' .. source
    else
        report[#report + 1] = 'plugins not found (' .. source .. '): no required modules'
    end
    line('units = {')
    if plugins then line('origins = true,') end
    line('types = {')
    local count = 0
    local CATS = {
        { 'Planes', 'Plane', 'plane' }, { 'Helicopters', 'Helicopter', 'helicopter' },
        { 'Cars', 'Car', 'vehicle' }, { 'Ships', 'Ship', 'ship' },
    }
    local reported = {}
    local origins, required = 0, 0
    for _, c in ipairs(CATS) do
        local list = db and db.Units[c[1]] and db.Units[c[1]][c[2]] or {}
        for _, u in ipairs(list) do
            if type(u) == 'table' and type(u.type) == 'string' then
                if not reported[c[3]] then
                    reported[c[3]] = true
                    report[#report + 1] = c[3] .. ' fields: ' .. key_list(u)
                end
                local e = { category = c[3], name = u.DisplayName or u.Name or u.type }
                if plugins then
                    e.required = required_module(u, plugins)
                    if u._origin then origins = origins + 1 end
                    if e.required then required = required + 1 end
                end
                if type(u.category) == 'string' then e.group = u.category end
                if type(u.attribute) == 'table' then
                    local a = {}
                    for _, x in ipairs(u.attribute) do
                        if type(x) == 'string' then a[#a + 1] = x end
                    end
                    e.attributes = a
                end
                if c[3] == 'plane' or c[3] == 'helicopter' then
                    e.fuel = u.MaxFuelWeight or u.M_fuel_max
                    local pc = u.passivCounterm
                    if type(pc) == 'table' then
                        e.chaff = type(pc.chaff) == 'table' and pc.chaff.default or nil
                        e.flare = type(pc.flare) == 'table' and pc.flare.default or nil
                    end
                    e.tasks = task_names(u.Tasks)
                    if type(u.DefaultTask) == 'table' then e.default_task = u.DefaultTask.Name end
                    e.speed = u.V_opt
                    e.max_alt = u.H_max
                    e.player = u.HumanCockpit or nil
                end
                count = count + 1
                line(string.format('[%q] = %s,', u.type, lit(e)))
            end
        end
    end
    line('},')
    if plugins then
        report[#report + 1] = origins .. ' types with an origin, ' .. required .. ' from mods'
    end
    report[#report + 1] = count .. ' unit types'

    -- Countries: id, name and the types each has.
    line('countries = {')
    local countries = db and (db.Countries or db.countries) or {}
    local ncountries = 0
    for _, c in ipairs(countries) do
        if type(c) == 'table' then
            if ncountries == 0 then report[#report + 1] = 'country fields: ' .. key_list(c) end
            local types = {}
            local units = c.Units or {}
            for _, cat in ipairs(CATS) do
                local list = units[cat[1]] and units[cat[1]][cat[2]] or {}
                for _, u in ipairs(list) do
                    local name = type(u) == 'table' and (u.Name or u.type) or u
                    if type(name) == 'string' then types[#types + 1] = name end
                end
            end
            ncountries = ncountries + 1
            line(string.format('{ id = %s, name = %q, short = %q, types = %s },',
                tostring(c.WorldID or c.id or -1), tostring(c.Name or c.name or ''),
                tostring(c.ShortName or ''), lit(types)))
        end
    end
    line('},')
    line('}')
    report[#report + 1] = ncountries .. ' countries'

    local f = assert(io.open(dir .. 'units.lua', 'w'))
    f:write('-- dcsm terrain: unit types and countries from DCS, written by the dcsm hook\n')
    for _, r in ipairs(report) do f:write('-- ', r, '\n') end
    f:write(table.concat(lines, '\n'), '\n')
    f:close()
    log_info('unit types: ' .. table.concat(report, '; '))
end

-- What each pylon of each aircraft takes, from the unit database and the list
-- of weapons (`db.Weapons.Categories`), as the mission editor's loadout panel
-- reads them (me_loadoututils.lua).
local function export_weapons(dir)
    local report = {}
    local db = unit_db(report)
    local lines = {}
    local function line(s) lines[#lines + 1] = s end

    -- Rules of a pylon: stations that must or must not carry something else.
    local function rules(list)
        if type(list) ~= 'table' then return nil end
        local out = {}
        for _, r in ipairs(list) do
            if type(r) == 'table' and tonumber(r.station) then
                local stores
                if type(r.loadout) == 'table' then
                    stores = {}
                    for _, c in ipairs(r.loadout) do
                        if type(c) == 'string' then stores[#stores + 1] = c end
                    end
                end
                out[#out + 1] = { station = tonumber(r.station), loadout = stores }
            end
        end
        return out[1] and out or nil
    end

    line('weapons = {')
    line('types = {')
    local count, used = 0, {}
    local function add(list)
        for _, u in ipairs(list or {}) do
            if type(u) == 'table' and type(u.type) == 'string' then
                count = count + 1
                local pc = type(u.passivCounterm) == 'table' and u.passivCounterm or {}
                local function charge(t)
                    if type(t) ~= 'table' then return nil end
                    return { size = tonumber(t.chargeSz), step = tonumber(t.increment) }
                end
                local ammo = {}
                for _, a in ipairs(type(u.ammo_type) == 'table' and u.ammo_type or {}) do
                    ammo[#ammo + 1] = tostring(a)
                end
                local head = {
                    empty = tonumber(u.EmptyWeight), max = tonumber(u.MaxTakeOffWeight),
                    fuel = tonumber(u.MaxFuelWeight), ammo = tonumber(u.AmmoWeight),
                    gun = u.Guns ~= nil, ammo_types = ammo[1] and ammo or nil,
                    charges = tonumber(pc.SingleChargeTotal),
                    chaff = charge(pc.chaff), flare = charge(pc.flare),
                }
                line(string.format('[%q] = { data = %s, pylons = {', u.type, lit(head)))
                for i, p in ipairs(type(u.Pylons) == 'table' and u.Pylons or {}) do
                    local number = tonumber(p.Number) or i
                    line(string.format('{ number = %d, order = %d, name = %s, mass = %s, stores = {',
                        number, tonumber(p.Order) or number,
                        p.DisplayName and string.format('%q', tostring(p.DisplayName)) or 'nil',
                        lit(tonumber(p.mass) or 0)))
                    for _, l in ipairs(type(p.Launchers) == 'table' and p.Launchers or {}) do
                        if type(l) == 'table' and type(l.CLSID) == 'string' and not l.obsolete then
                            used[l.CLSID] = true
                            line(lit({
                                id = l.CLSID, mass = tonumber(l.add_mass),
                                required = rules(l.required), forbidden = rules(l.forbidden),
                            }) .. ',')
                        end
                    end
                    line('} },')
                end
                line('} },')
            end
        end
    end
    if db then
        add(db.Units.Planes and db.Units.Planes.Plane)
        add(db.Units.Helicopters and db.Units.Helicopters.Helicopter)
    end
    line('},')

    -- The weapons themselves: names, categories and weights.
    line('stores = {')
    local display = rawget(_G, 'get_weapon_display_name_by_clsid')
    local categories = db and type(db.Weapons) == 'table' and db.Weapons.Categories
    local stores = 0
    for _, c in pairs(type(categories) == 'table' and categories or {}) do
        for _, l in pairs(type(c) == 'table' and type(c.Launchers) == 'table' and c.Launchers or {}) do
            if type(l) == 'table' and type(l.CLSID) == 'string' and used[l.CLSID] then
                used[l.CLSID] = nil
                stores = stores + 1
                local name
                if display then
                    local ok, n = pcall(display, l.CLSID)
                    if ok and type(n) == 'string' and n ~= '' then name = n end
                end
                name = name or l.displayName or l.DisplayName or l.name
                local a = type(l.attribute) == 'table' and l.attribute or {}
                line(string.format('[%q] = %s,', l.CLSID, lit({
                    name = name and tostring(name) or nil,
                    category = tostring(c.DisplayName or c.Name or ''),
                    clean = c.Name == 'CLEAN' or nil,
                    weight = tonumber(l.Weight), empty = tonumber(l.Weight_Empty),
                    -- wsType of fuel tanks.
                    tank = (a[1] == 1 and a[2] == 3 and a[3] == 43) or nil,
                })))
            end
        end
    end
    line('},')
    local missing = 0
    for _ in pairs(used) do missing = missing + 1 end

    -- Numbers of the main tasks, which ready-made loadouts name.
    line('tasks = {')
    for _, t in pairs(db and db.Units.Planes and db.Units.Planes.Tasks or {}) do
        if type(t) == 'table' and tonumber(t.WorldID) and t.Name then
            line(string.format('[%d] = %q,', t.WorldID, tostring(t.Name)))
        end
    end
    line('},')
    line('}')
    report[#report + 1] = string.format('%d aircraft types, %d weapons, %d without data', count, stores, missing)

    local f = assert(io.open(dir .. 'weapons.lua', 'w'))
    f:write('-- dcsm terrain: what aircraft can carry, written by the dcsm hook\n')
    for _, r in ipairs(report) do f:write('-- ', r, '\n') end
    f:write(table.concat(lines, '\n'), '\n')
    f:close()
    log_info('weapons: ' .. table.concat(report, '; '))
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
    local okU, errU = pcall(export_units, dir)
    if not okU then log_info('unit types failed: ' .. tostring(errU)) end
    local okW, errW = pcall(export_weapons, dir)
    if not okW then log_info('weapons failed: ' .. tostring(errW)) end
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
