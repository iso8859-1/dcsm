"""Writes src/triggers.json, the trigger catalog: rule types, events,
conditions and actions with their fields, as the DCS mission editor defines
them (MissionEditor/modules/me_predicates.lua and me_trigrules.lua).

    pip install lupa
    python extract_triggers.py "C:/Games/DCS World" ../src/triggers.json

The editor's scripts are loaded with stand-ins for its GUI modules; lists
that come from the mission (groups, units, zones, ...) are named by kind.
"""
import json
import sys

from lupa import lua51

L = lua51.LuaRuntime(unpack_returned_tuples=True)
L.execute(r'''
local real_G = _G
local stubmt = {}
function make_stub(name) return setmetatable({__stubname = name}, stubmt) end
stubmt.__index = function(t, k) local s = make_stub(rawget(t, '__stubname') .. '.' .. tostring(k)); rawset(t, k, s); return s end
stubmt.__call = function(t, ...) return make_stub(rawget(t, '__stubname') .. '()') end
stubmt.__concat = function(a, b) return tostring(a) .. tostring(b) end
stubmt.__tostring = function(t) return rawget(t, '__stubname') end
loaded_modules = {}
function require(name) return loaded_modules[name] or make_stub(name) end
function _(s, d) return d or s end
local function deepcopy(dst, src)
  for k, v in pairs(src) do
    if type(v) == 'table' and getmetatable(v) == nil then dst[k] = {}; deepcopy(dst[k], v) else dst[k] = v end
  end
end
loaded_modules['me_utilities'] = make_stub('me_utilities')
rawset(loaded_modules['me_utilities'], 'recursiveCopyTable', deepcopy)
rawset(loaded_modules['me_utilities'], 'copyTable', deepcopy)
function module(name, ...)
  local env = setmetatable({}, {__index = real_G})
  env._M = env
  env._ = _
  loaded_modules[name] = env
  setfenv(2, env)
end
''')

# Lists filled from the mission, by the function that makes them.
MISSION_LISTS = {
    'me_predicates:355': 'groups',
    'me_trigrules:598': 'groups_nostatic',
    'me_trigrules:610': 'statics',
    'me_trigrules:643': 'statics',
    'me_trigrules:655': 'groups_vehicle_ship',
    'me_trigrules:667': 'groups_air',
    'me_trigrules:679': 'groups_vehicle',
    'me_trigrules:622': 'ai_tasks',
    'me_predicates:383': 'units',
    'me_predicates:395': 'units_vehicle_ship',
    'me_predicates:407': 'units_carrier',
    'me_predicates:421': 'drawings',
    'me_predicates:367': 'cargos',
    'me_predicates:476': 'zones',
    'me_predicates:286': 'airdromes',
    'me_predicates:301': 'helipads',
    'me_trigrules:466': 'airdromes_helipads',
    'me_trigrules:559': 'countries',
    'me_trigrules:446': 'failures',
    'me_trigrules:824': 'templates',
    'me_predicates:152': 'bombs',
    'me_predicates:204': 'missiles',
    'me_predicates:253': 'mlrs',
}
SIDES = [['red', 'Red'], ['blue', 'Blue'], ['neutrals', 'Neutral']]
FIXED_LISTS = {
    'Mission.CoalitionUtils.listerNameRedBlue': SIDES,
    'Mission.CoalitionUtils.listerNameRedBlueOffline': SIDES[:2] + [['offline', 'Offline']] + SIDES[2:],
    'Mission.CoalitionUtils.listerNeutralRedBlueId': [[1, 'Red'], [2, 'Blue'], [0, 'Neutral']],
    'me_trigrules:581': [['', 'None']] + SIDES,
}


def main(dcs, out_path):
    root = dcs + '/MissionEditor/modules/'
    for name in ['me_predicates', 'me_trigrules']:
        src = open(root + name + '.lua', encoding='utf-8', errors='replace').read()
        L.eval('function(src, name) local f, e = loadstring(src, name); if not f then error(e) end; return f end')(src, name)()
    raw = L.eval(r'''
    function()
      local P, T = loaded_modules['me_predicates'], loaded_modules['me_trigrules']
      local fname = {}
      for _, m in ipairs({P, T}) do
        for k, v in pairs(m) do if type(v) == 'function' then fname[v] = fname[v] or k end end
      end
      local function fn(f)
        if type(f) ~= 'function' then return f and tostring(f) end
        local i = debug.getinfo(f, 'S')
        return {name = fname[f] or 'local', where = i.source .. ':' .. i.linedefined}
      end
      local function items(f)
        if type(f) ~= 'function' then return nil end
        local ok, r = pcall(f)
        if not ok or type(r) ~= 'table' or getmetatable(r) ~= nil then return nil end
        local out = {}
        for i, it in ipairs(r) do
          if type(it) ~= 'table' or getmetatable(it) ~= nil or it.id == nil or type(it.id) == 'table' then return nil end
          out[i] = {it.id, tostring(it.name)}
        end
        return out
      end
      local function descr(list)
        local out = {}
        local function add(d)
          local fields = {}
          for j, f in ipairs(d.fields or {}) do
            fields[j] = {
              id = f.id, type = f.type, default = f.default, min = f.min, max = f.max, step = f.step,
              title = f.title,
              combo = fn(f.comboFunc), items = items(f.comboFunc),
              serialize = fn(f.serializeFunc), serializeTbl = fn(f.serializeTblFunc),
              display = fn(f.displayFunc),
            }
          end
          out[#out + 1] = {name = d.name, pseudo = d.pseudo, fields = fields}
        end
        for _, d in ipairs(list) do add(d) end
        for k, d in pairs(list) do if type(k) ~= 'number' then add(d) end end
        return out
      end
      local events = {}
      for i, e in ipairs(T.globalevents) do events[i] = {e.id, e.name} end
      return {conditions = descr(P.rulesDescr), actions = descr(T.actionsDescr), types = descr(T.triggersDescr),
              events = events, plabels = P.cdata.predicates, tlabels = T.cdata.predicates,
              pvalues = P.cdata.values, tvalues = T.cdata.values}
    end''')()
    data = tojson(raw)
    labels = {**data['plabels'], **data['tlabels']}
    values = {**data['pvalues'], **data['tvalues']}

    def field(predicate, f):
        combo = f.get('combo')
        where = combo['where'] if isinstance(combo, dict) else combo
        out = {'id': f['id'], 'label': nice(f.get('title') or values.get(f['id']) or f['id']), 'type': f['type']}
        for k in ['default', 'min', 'max', 'step']:
            if f.get(k) is not None:
                out[k] = f[k]
        if where in MISSION_LISTS:
            out['list'] = MISSION_LISTS[where]
        elif where in FIXED_LISTS:
            out['options'] = FIXED_LISTS[where]
        elif isinstance(combo, dict) and combo['name'] in FIXED_LISTS:
            out['options'] = FIXED_LISTS[combo['name']]
        elif combo is not None:
            if not f.get('items'):
                raise SystemExit(f'{predicate}.{f["id"]}: unknown list {combo}')
            out['options'] = [[v, nice(n)] for v, n in f['items']]
        # How actionToString writes the value.
        ser = (f.get('serialize') or {}).get('name') if isinstance(f.get('serialize'), dict) else None
        if f['id'] in ('text', 'radiotext', 'comment') and predicate != 'a_do_script':
            out['code'] = 'dict'
        elif f['type'] in ('file_edit', 'file_script', 'file_img'):
            out['code'] = 'resource'
        elif ser == 'serializeTask':
            out['code'] = 'task'
        elif ser == 'weaponSerialize':
            out['code'] = 'weapon'
        elif f.get('serializeTbl'):
            out['code'] = 'airdrome'
        elif ser is None and f.get('display'):
            if f['display']['name'] != 'groupIdToName':
                raise SystemExit(f'{predicate}.{f["id"]}: unknown display {f["display"]}')
            out['code'] = 'group_name'
        elif ser is None and f['id'] == 'frequency':
            out['code'] = 'frequency'
        return out

    def predicates(list_):
        return [
            {'name': p['name'], 'label': nice(labels.get(p['name'], p['name'])),
             **({'pseudo': True} if p.get('pseudo') else {}),
             'fields': [field(p['name'], f) for f in p['fields']]}
            for p in list_
        ]

    catalog = {
        'types': [{'name': t['name'], 'label': nice(labels.get(t['name'], t['name']))} for t in data['types']],
        'events': [[e[0], nice(e[1])] for e in data['events']],
        'conditions': predicates(data['conditions']),
        'actions': predicates(data['actions']),
    }
    with open(out_path, 'w', encoding='utf-8', newline='\n') as f:
        json.dump(catalog, f, indent=1, ensure_ascii=False)
        f.write('\n')
    print(len(catalog['conditions']), 'conditions,', len(catalog['actions']), 'actions')


def nice(s):
    """'UNIT DAMAGED' -> 'Unit damaged', 'ZONE:' -> 'Zone'."""
    s = str(s).strip().rstrip(':').strip()
    if s.isupper() or (s.upper() == s and any(c.isalpha() for c in s)):
        s = s[:1] + s[1:].lower()
    return s.replace('_clr', '')


def tojson(v):
    if L.eval('function(x) return type(x) end')(v) == 'table':
        keys = list(v.keys())
        if keys and all(isinstance(k, int) for k in keys):
            return [tojson(v[k]) for k in sorted(keys)]
        return {str(k): tojson(v[k]) for k in keys}
    return v


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2])
