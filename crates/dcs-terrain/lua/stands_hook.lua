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
-- Everything runs protected; problems go to dcs.log.

local MARKER = 'dcsm terrain export'

local dcs_log = log

local function log_info(text)
    if dcs_log and dcs_log.write then pcall(dcs_log.write, 'DCSM', dcs_log.INFO, text) end
end

local function num(v)
    return tonumber(v) or 0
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
