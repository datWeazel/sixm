-- What a FiveM resource's scripts expect to find, made from sixm's own
-- functions. Runs once in the resource's globals, before its scripts.
-- Written for sixm from FiveM's public documentation; none of it is FiveM's code.
local host = __fivem
__fivem = nil

local SIDE_SERVER = SERVER == true
local sixm_on, sixm_net, sixm_register = on, net, register_command
local set_timeout, clear_timer, sixm_print = set_timeout, clear_timer, print
local sixm_json, sixm_now, me_name = json, now, resource
local sixm_provide = provide
local sixm_execute, sixm_input, sixm_ui, sixm_files = execute, input, ui, files
local raw_type = type
host.commands = commands
local create, resume, status, yield, running =
    coroutine.create, coroutine.resume, coroutine.status, coroutine.yield, coroutine.running

-- The standard libraries are read-only here, and FiveM scripts add to them.
for _, name in { "table", "math", "string", "os", "coroutine", "bit32", "utf8" } do
    host.env[name] = table.clone(host.env[name])
end
host.string_methods(string)
_G = host.env
on, emit, net, register_command, provide, call = nil, nil, nil, nil, nil, nil

function math.tointeger(v)
    v = tonumber(v)
    return if v and v % 1 == 0 then v else nil
end
function math.type(v)
    if raw_type(v) ~= "number" then return nil end
    return if v % 1 == 0 then "integer" else "float"
end
debug = {
    traceback = function(m) return if m == nil then "" else tostring(m) end,
    getinfo = function() return { short_src = me_name, source = "@" .. me_name, currentline = 0, what = "Lua" } end,
}
function collectgarbage(what) return if what == "count" then 0 else nil end

-- vectors -----------------------------------------------------------------

local NAMES = { "x", "y", "z", "w" }
local metas = {}
local function make(n, a, b, c, d)
    local v = { x = a, y = b }
    if n > 2 then v.z = c end
    if n > 3 then v.w = d end
    return setmetatable(v, metas[n])
end
local function size_of(v)
    local m = raw_type(v) == "table" and getmetatable(v)
    return if raw_type(m) == "table" then m.__size else nil
end
local function zip(f)
    return function(a, b)
        local n = size_of(a) or size_of(b)
        local function at(v, k)
            if raw_type(v) == "number" then return v end
            return if size_of(v) then v[k] or 0 else error("a vector can't be combined with a " .. raw_type(v), 3)
        end
        return make(n, f(at(a, "x"), at(b, "x")), f(at(a, "y"), at(b, "y")),
            n > 2 and f(at(a, "z"), at(b, "z")), n > 3 and f(at(a, "w"), at(b, "w")))
    end
end
local SWIZZLE = { x = "x", y = "y", z = "z", w = "w", r = "x", g = "y", b = "z", a = "w" }
for n = 2, 4 do
    metas[n] = {
        __size = n,
        __add = zip(function(a, b) return a + b end),
        __sub = zip(function(a, b) return a - b end),
        __mul = zip(function(a, b) return a * b end),
        __div = zip(function(a, b) return a / b end),
        __unm = function(v) return make(n, -v.x, -v.y, n > 2 and -v.z, n > 3 and -v.w) end,
        __len = function(v)
            return math.sqrt(v.x * v.x + v.y * v.y + (if n > 2 then v.z * v.z else 0) + (if n > 3 then v.w * v.w else 0))
        end,
        __eq = function(a, b)
            return size_of(a) == size_of(b) and a.x == b.x and a.y == b.y and rawget(a, "z") == rawget(b, "z") and rawget(a, "w") == rawget(b, "w")
        end,
        __tostring = function(v)
            local out = {}
            for i = 1, n do out[i] = string.format("%f", v[NAMES[i]]) end
            return `vector{n}({table.concat(out, ", ")})`
        end,
        __index = function(v, k)
            if raw_type(k) == "number" then return NAMES[k] and rawget(v, NAMES[k]) end
            if raw_type(k) ~= "string" then return nil end
            if #k == 1 then
                local s = SWIZZLE[k]
                return if s and s ~= k then rawget(v, s) else nil
            elseif #k <= 4 then
                local p = {}
                for i = 1, #k do
                    local s = SWIZZLE[k:sub(i, i)]
                    local c = s and rawget(v, s)
                    if c == nil then return nil end
                    p[i] = c
                end
                return make(#p, p[1], p[2], p[3], p[4])
            end
            return nil
        end,
    }
end
-- What scripts do thousands of times a frame, without the general way round:
-- two vector3s, or one and a number.
do
    local m, root, get = metas[3], math.sqrt, rawget
    local function three(v)
        if raw_type(v) ~= "table" or getmetatable(v) ~= m then return nil end
        return get(v, "x"), get(v, "y"), get(v, "z")
    end
    local add, sub, mul, div = m.__add, m.__sub, m.__mul, m.__div
    m.__add = function(a, b)
        local ax, ay, az = three(a)
        local bx, by, bz = three(b)
        if not (ax and bx) then return add(a, b) end
        return setmetatable({ x = ax + bx, y = ay + by, z = az + bz }, m)
    end
    m.__sub = function(a, b)
        local ax, ay, az = three(a)
        local bx, by, bz = three(b)
        if not (ax and bx) then return sub(a, b) end
        return setmetatable({ x = ax - bx, y = ay - by, z = az - bz }, m)
    end
    m.__mul = function(a, b)
        if raw_type(a) == "number" then a, b = b, a end
        local x, y, z = three(a)
        if not x or raw_type(b) ~= "number" then return mul(a, b) end
        return setmetatable({ x = x * b, y = y * b, z = z * b }, m)
    end
    m.__div = function(a, b)
        local x, y, z = three(a)
        if not x or raw_type(b) ~= "number" then return div(a, b) end
        return setmetatable({ x = x / b, y = y / b, z = z / b }, m)
    end
    m.__len = function(v)
        local x, y, z = get(v, "x"), get(v, "y"), get(v, "z")
        return root(x * x + y * y + z * z)
    end
end
local function maker(n)
    return function(a, b, c, d)
        local p = {}
        for _, v in { a or 0, b or false, c or false, d or false } do
            local s = v and size_of(v)
            if s then
                for i = 1, s do table.insert(p, v[NAMES[i]]) end
            elseif v then
                if raw_type(v) == "table" then
                    for i = 1, n do table.insert(p, tonumber(v[NAMES[i]] or v[i]) or 0) end
                else
                    table.insert(p, tonumber(v) or error("a vector is made of numbers", 2))
                end
            end
        end
        -- One number fills every part, as in FiveM.
        if #p == 1 and b == nil then p[2], p[3], p[4] = p[1], p[1], p[1] end
        return make(n, p[1] or 0, p[2] or 0, p[3] or 0, p[4] or 0)
    end
end
vector2, vector3, vector4 = maker(2), maker(3), maker(4)
do
    local any, m = vector3, metas[3]
    function vector3(a, b, c)
        if raw_type(a) == "number" and raw_type(b) == "number" and raw_type(c) == "number" then
            return setmetatable({ x = a, y = b, z = c }, m)
        end
        return any(a, b, c)
    end
end
vec2, vec3, vec4 = vector2, vector3, vector4
vec = function(...) return maker(math.clamp(select("#", ...), 2, 4))(...) end
function dot(a, b) return a.x * b.x + a.y * b.y + (a.z or 0) * (b.z or 0) + (a.w or 0) * (b.w or 0) end
function norm(v)
    local l = #v
    return if l > 0 then v / l else v
end
function cross(a, b) return vector3(a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x) end

local is_quat
do
    local quat_mt
    local function make_quat(w, x, y, z)
        return setmetatable({ w = w, x = x, y = y, z = z }, quat_mt)
    end
    is_quat = function(v) return raw_type(v) == "table" and getmetatable(v) == quat_mt end
    quat_mt = {
        __add = function(a, b)
            if not (is_quat(a) and is_quat(b)) then error("quat: expected quat", 2) end
            return make_quat(a.w + b.w, a.x + b.x, a.y + b.y, a.z + b.z)
        end,
        __sub = function(a, b)
            if not (is_quat(a) and is_quat(b)) then error("quat: expected quat", 2) end
            return make_quat(a.w - b.w, a.x - b.x, a.y - b.y, a.z - b.z)
        end,
        __unm = function(q) return make_quat(-q.w, -q.x, -q.y, -q.z) end,
        __len = function(q) return math.sqrt(q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z) end,
        __eq = function(a, b) return is_quat(a) and is_quat(b) and a.w == b.w and a.x == b.x and a.y == b.y and a.z == b.z end,
        __tostring = function(q) return `quat({q.w}, {q.x}, {q.y}, {q.z})` end,
        __div = function(q, s)
            if not is_quat(q) or raw_type(s) ~= "number" then error("quat: expected quat / number", 2) end
            return make_quat(q.w / s, q.x / s, q.y / s, q.z / s)
        end,
        __mul = function(a, b)
            if raw_type(a) == "number" and is_quat(b) then
                return make_quat(a * b.w, a * b.x, a * b.y, a * b.z)
            elseif is_quat(a) and raw_type(b) == "number" then
                return make_quat(a.w * b, a.x * b, a.y * b, a.z * b)
            elseif is_quat(a) and is_quat(b) then
                return make_quat(
                    a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
                    a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
                    a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
                    a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w
                )
            elseif is_quat(a) and raw_type(b) == "table" and size_of(b) == 3 then
                local l = #a
                if l == 0 then error("quat: cannot rotate with zero quaternion", 2) end
                local u = a / l
                local qv = vector3(u.x, u.y, u.z)
                local t = 2 * cross(qv, b)
                return b + u.w * t + cross(qv, t)
            end
            error("quat: unsupported multiplication", 2)
        end,
    }
    function quat(a, b, c, d)
        if a == nil then return make_quat(1, 0, 0, 0) end
        if is_quat(a) then return make_quat(a.w, a.x, a.y, a.z) end
        if raw_type(a) == "number" and raw_type(b) == "table" and size_of(b) == 3 then
            return make_quat(a, b.x, b.y, b.z)
        end
        if raw_type(a) == "table" and size_of(a) == 3 and raw_type(b) == "table" and size_of(b) == 3 then
            local u, v = norm(a), norm(b)
            local d_uv = dot(u, v)
            if d_uv < -0.999999 then
                local axis = cross(vector3(1, 0, 0), u)
                if #axis < 1e-6 then axis = cross(vector3(0, 1, 0), u) end
                axis = norm(axis)
                return make_quat(0, axis.x, axis.y, axis.z)
            end
            local w = 1 + d_uv
            local cv = cross(u, v)
            return norm(make_quat(w, cv.x, cv.y, cv.z))
        end
        return make_quat(tonumber(a) or 0, tonumber(b) or 0, tonumber(c) or 0, tonumber(d) or 0)
    end
    function inv(q)
        if not is_quat(q) then error("inv: quat expected", 2) end
        local n2 = q.w * q.w + q.x * q.x + q.y * q.y + q.z * q.z
        if n2 == 0 then return q end
        return make_quat(q.w / n2, -q.x / n2, -q.y / n2, -q.z / n2)
    end
    function slerp(a, b, t)
        if not (is_quat(a) and is_quat(b) and raw_type(t) == "number") then
            error("slerp: expected (quat, quat, number)", 2)
        end
        local la, lb = #a, #b
        if la == 0 or lb == 0 then error("slerp: zero quaternion", 2) end
        local qa, qb = a / la, b / lb
        local cos_theta = qa.w * qb.w + qa.x * qb.x + qa.y * qb.y + qa.z * qb.z
        local target = qb
        if cos_theta < 0 then
            target = -qb
            cos_theta = -cos_theta
        end
        if cos_theta > 0.9995 then
            return norm(make_quat(
                qa.w + t * (target.w - qa.w),
                qa.x + t * (target.x - qa.x),
                qa.y + t * (target.y - qa.y),
                qa.z + t * (target.z - qa.z)
            ))
        end
        local angle = math.acos(math.clamp(cos_theta, -1, 1))
        local sin_angle = math.sin(angle)
        local wa = math.sin((1 - t) * angle) / sin_angle
        local wb = math.sin(t * angle) / sin_angle
        return make_quat(
            wa * qa.w + wb * target.w,
            wa * qa.x + wb * target.x,
            wa * qa.y + wb * target.y,
            wa * qa.z + wb * target.z
        )
    end
end
function type(v)
    if is_quat(v) then return "quat" end
    local n = raw_type(v) == "table" and size_of(v)
    return if n then "vector" .. n else raw_type(v)
end

-- values going out and coming in ------------------------------------------

-- A value as JSON can carry it: lists keep their holes, odd keys become
-- text, functions are left out.
local function clean(v, depth)
    local t = raw_type(v)
    if t == "table" then
        depth = (depth or 0) + 1
        if depth > 32 then error("a value nests too deep (or holds itself)", 0) end
        local most, count, list = 0, 0, true
        for k in next, v do
            count += 1
            if raw_type(k) == "number" and k >= 1 and k % 1 == 0 then most = math.max(most, k) else list = false end
        end
        local out = {}
        if count == 0 then return v end
        if list and most <= count * 2 + 16 then
            for i = 1, most do
                local x = rawget(v, i)
                out[i] = if x == nil then host.null else clean(x, depth)
            end
        else
            for k, x in next, v do out[tostring(k)] = clean(x, depth) end
        end
        return out
    elseif t == "number" then
        return if v ~= v or v == math.huge or v == -math.huge then host.null else v
    elseif t == "string" or t == "boolean" then
        return v
    end
    return host.null
end
local function cleaned(...)
    local n, out = select("#", ...), {}
    for i = 1, n do out[i] = clean((select(i, ...))) end
    return unpack(out, 1, n)
end

-- Numbers in x, y, z (and nothing else) come back as the vector they were.
local function revive(v)
    if raw_type(v) ~= "table" then return v end
    local count, parts = 0, 0
    for k, x in next, v do
        count += 1
        if SWIZZLE[k] == k and raw_type(x) == "number" then parts += 1 end
        if raw_type(x) == "table" then revive(x) end
    end
    if count == parts and count >= 2 and count <= 4 and v.x and v.y and (count < 3 or v.z) then setmetatable(v, metas[count]) end
    return v
end
local function revived(...)
    local n, out = select("#", ...), {}
    for i = 1, n do out[i] = revive((select(i, ...))) end
    return unpack(out, 1, n)
end

local function json_format(v, indent, sort_keys, depth)
    if v == host.null or v == nil then return "null" end
    local t = raw_type(v)
    if t ~= "table" then return sixm_json.encode(v) end
    local count, n = 0, #v
    local is_array = true
    for k in next, v do
        count += 1
        if raw_type(k) ~= "number" or k < 1 or k > n or k % 1 ~= 0 then is_array = false end
    end
    if count == 0 then return sixm_json.encode(v) end
    local pad = if indent then string.rep("  ", depth + 1) else ""
    local close_pad = if indent then string.rep("  ", depth) else ""
    local sep = if indent then ",\n" else ","
    local parts = {}
    if is_array and count == n then
        for i = 1, n do
            parts[i] = pad .. json_format(rawget(v, i), indent, sort_keys, depth + 1)
        end
        return if indent then `[\n{table.concat(parts, sep)}\n{close_pad}]` else `[{table.concat(parts, sep)}]`
    end
    local keys = {}
    for k in next, v do table.insert(keys, tostring(k)) end
    if sort_keys then table.sort(keys) end
    local colon = if indent then ": " else ":"
    for i, k in ipairs(keys) do
        parts[i] = `{pad}{sixm_json.encode(k)}{colon}{json_format(v[k], indent, sort_keys, depth + 1)}`
    end
    return if indent then `\{\n{table.concat(parts, sep)}\n{close_pad}\}` else `\{{table.concat(parts, sep)}\}`
end

json = {
    encode = function(v, opts)
        local c = clean(v)
        local raw = sixm_json.encode(c)
        if raw_type(opts) == "table" and (opts.indent or opts.sort_keys) then
            return json_format(c, opts.indent == true, opts.sort_keys == true, 0)
        end
        return raw
    end,
    decode = function(s)
        if raw_type(s) ~= "string" then return nil end
        local ok, v = pcall(sixm_json.decode, s)
        return if ok then revive(v) else nil
    end,
    null = host.null,
}

-- MessagePack encoding/decoding for FiveM scripts (`msgpack.pack` / `msgpack.unpack`).
do
    local fbuf = buffer.create(8)
    local function u16be(n)
        return string.char(bit32.band(bit32.rshift(n, 8), 0xff), bit32.band(n, 0xff))
    end
    local function u32be(n)
        return string.char(
            bit32.band(bit32.rshift(n, 24), 0xff),
            bit32.band(bit32.rshift(n, 16), 0xff),
            bit32.band(bit32.rshift(n, 8), 0xff),
            bit32.band(n, 0xff)
        )
    end
    local function pack_val(out, v, depth)
        local t = raw_type(v)
        if t == "nil" then
            table.insert(out, "\xc0")
        elseif t == "boolean" then
            table.insert(out, if v then "\xc3" else "\xc2")
        elseif t == "number" then
            if v == v and v ~= math.huge and v ~= -math.huge and v % 1 == 0 and v >= -2147483648 and v <= 4294967295 then
                if v >= 0 and v <= 127 then
                    table.insert(out, string.char(v))
                elseif v >= -32 and v < 0 then
                    table.insert(out, string.char(256 + v))
                elseif v >= 128 and v <= 255 then
                    table.insert(out, "\xcc" .. string.char(v))
                elseif v >= 256 and v <= 65535 then
                    table.insert(out, "\xcd" .. u16be(v))
                elseif v >= 65536 then
                    table.insert(out, "\xce" .. u32be(v))
                elseif v >= -128 then
                    table.insert(out, "\xd0" .. string.char(256 + v))
                elseif v >= -32768 then
                    table.insert(out, "\xd1" .. u16be(65536 + v))
                else
                    table.insert(out, "\xd2" .. u32be(4294967296 + v))
                end
            else
                buffer.writef64(fbuf, 0, v)
                table.insert(out, "\xcb" .. string.char(
                    buffer.readu8(fbuf, 7), buffer.readu8(fbuf, 6),
                    buffer.readu8(fbuf, 5), buffer.readu8(fbuf, 4),
                    buffer.readu8(fbuf, 3), buffer.readu8(fbuf, 2),
                    buffer.readu8(fbuf, 1), buffer.readu8(fbuf, 0)
                ))
            end
        elseif t == "string" then
            local len = #v
            if len <= 31 then
                table.insert(out, string.char(0xa0 + len))
            elseif len <= 255 then
                table.insert(out, "\xd9" .. string.char(len))
            elseif len <= 65535 then
                table.insert(out, "\xda" .. u16be(len))
            else
                table.insert(out, "\xdb" .. u32be(len))
            end
            table.insert(out, v)
        elseif t == "table" then
            depth = (depth or 0) + 1
            if depth > 32 then error("msgpack: value nests too deep (or holds itself)", 0) end
            local count, is_array = 0, true
            local n = #v
            for k in next, v do
                count += 1
                if raw_type(k) ~= "number" or k < 1 or k > n or k % 1 ~= 0 then
                    is_array = false
                end
            end
            if is_array and count == n then
                if n <= 15 then
                    table.insert(out, string.char(0x90 + n))
                elseif n <= 65535 then
                    table.insert(out, "\xdc" .. u16be(n))
                else
                    table.insert(out, "\xdd" .. u32be(n))
                end
                for i = 1, n do pack_val(out, rawget(v, i), depth) end
            else
                if count <= 15 then
                    table.insert(out, string.char(0x80 + count))
                elseif count <= 65535 then
                    table.insert(out, "\xde" .. u16be(count))
                else
                    table.insert(out, "\xdf" .. u32be(count))
                end
                for k, val in next, v do
                    pack_val(out, k, depth)
                    pack_val(out, val, depth)
                end
            end
        else
            error(`msgpack: cannot pack {t}`, 0)
        end
    end

    local function read_u16(s, i, len)
        if i + 1 > len then error("msgpack: truncated input", 0) end
        local a, b = string.byte(s, i, i + 1)
        return a * 256 + b, i + 2
    end
    local function read_u32(s, i, len)
        if i + 3 > len then error("msgpack: truncated input", 0) end
        local a, b, c, d = string.byte(s, i, i + 3)
        return ((a * 256 + b) * 256 + c) * 256 + d, i + 4
    end
    local function unpack_val(s, i, len, depth)
        if i > len then error("msgpack: truncated input", 0) end
        depth = (depth or 0) + 1
        if depth > 64 then error("msgpack: nesting too deep", 0) end
        local b = string.byte(s, i)
        i += 1
        if b <= 0x7f then
            return b, i
        elseif b >= 0xe0 then
            return b - 256, i
        elseif b >= 0xa0 and b <= 0xbf then
            local n = b - 0xa0
            if i + n - 1 > len then error("msgpack: truncated string", 0) end
            return string.sub(s, i, i + n - 1), i + n
        elseif b >= 0x90 and b <= 0x9f then
            local n, arr = b - 0x90, {}
            for idx = 1, n do arr[idx], i = unpack_val(s, i, len, depth) end
            return arr, i
        elseif b >= 0x80 and b <= 0x8f then
            local n, map = b - 0x80, {}
            for _ = 1, n do
                local k, val
                k, i = unpack_val(s, i, len, depth)
                val, i = unpack_val(s, i, len, depth)
                if k ~= nil then map[k] = val end
            end
            return map, i
        elseif b == 0xc0 then
            return nil, i
        elseif b == 0xc2 then
            return false, i
        elseif b == 0xc3 then
            return true, i
        elseif b == 0xcc then
            if i > len then error("msgpack: truncated uint8", 0) end
            return string.byte(s, i), i + 1
        elseif b == 0xcd then
            return read_u16(s, i, len)
        elseif b == 0xce then
            return read_u32(s, i, len)
        elseif b == 0xcf then
            local hi, lo
            hi, i = read_u32(s, i, len)
            lo, i = read_u32(s, i, len)
            if hi > 0x200000 or (hi == 0x200000 and lo ~= 0) then
                error("msgpack: 64-bit integer exceeds exact 53-bit precision", 0)
            end
            return hi * 4294967296 + lo, i
        elseif b == 0xd0 then
            if i > len then error("msgpack: truncated int8", 0) end
            local v = string.byte(s, i)
            return (if v >= 128 then v - 256 else v), i + 1
        elseif b == 0xd1 then
            local v
            v, i = read_u16(s, i, len)
            return (if v >= 32768 then v - 65536 else v), i
        elseif b == 0xd2 then
            local v
            v, i = read_u32(s, i, len)
            return (if v >= 2147483648 then v - 4294967296 else v), i
        elseif b == 0xd3 then
            local hi, lo
            hi, i = read_u32(s, i, len)
            lo, i = read_u32(s, i, len)
            if hi >= 2147483648 then hi -= 4294967296 end
            if hi > 0x200000 or (hi == 0x200000 and lo ~= 0) or hi < -0x200000 then
                error("msgpack: 64-bit integer exceeds exact 53-bit precision", 0)
            end
            return hi * 4294967296 + lo, i
        elseif b == 0xca then
            if i + 3 > len then error("msgpack: truncated float32", 0) end
            for k = 0, 3 do buffer.writeu8(fbuf, 3 - k, string.byte(s, i + k)) end
            return buffer.readf32(fbuf, 0), i + 4
        elseif b == 0xcb then
            if i + 7 > len then error("msgpack: truncated float64", 0) end
            for k = 0, 7 do buffer.writeu8(fbuf, 7 - k, string.byte(s, i + k)) end
            return buffer.readf64(fbuf, 0), i + 8
        elseif b == 0xd9 or b == 0xc4 then
            if i > len then error("msgpack: truncated len", 0) end
            local n = string.byte(s, i)
            i += 1
            if i + n - 1 > len then error("msgpack: truncated bytes", 0) end
            return string.sub(s, i, i + n - 1), i + n
        elseif b == 0xda or b == 0xc5 then
            local n
            n, i = read_u16(s, i, len)
            if i + n - 1 > len then error("msgpack: truncated bytes", 0) end
            return string.sub(s, i, i + n - 1), i + n
        elseif b == 0xdb or b == 0xc6 then
            local n
            n, i = read_u32(s, i, len)
            if i + n - 1 > len then error("msgpack: truncated bytes", 0) end
            return string.sub(s, i, i + n - 1), i + n
        elseif b == 0xdc or b == 0xdd then
            local n
            if b == 0xdc then n, i = read_u16(s, i, len) else n, i = read_u32(s, i, len) end
            local arr = {}
            for idx = 1, n do arr[idx], i = unpack_val(s, i, len, depth) end
            return arr, i
        elseif b == 0xde or b == 0xdf then
            local n
            if b == 0xde then n, i = read_u16(s, i, len) else n, i = read_u32(s, i, len) end
            local map = {}
            for _ = 1, n do
                local k, val
                k, i = unpack_val(s, i, len, depth)
                val, i = unpack_val(s, i, len, depth)
                if k ~= nil then map[k] = val end
            end
            return map, i
        end
        error(`msgpack: unsupported tag {b}`, 0)
    end

    msgpack = {}
    function msgpack.pack(v)
        local out = {}
        pack_val(out, v, 0)
        return table.concat(out)
    end
    function msgpack.unpack(s)
        if raw_type(s) ~= "string" then error("msgpack.unpack: string expected", 2) end
        if #s > 4 * 1024 * 1024 then error("msgpack.unpack: payload too large", 2) end
        local val = unpack_val(s, 1, #s, 0)
        return val
    end
end

-- threads -----------------------------------------------------------------

local WAITING = {}
source = if SIDE_SERVER then 0 else ""

-- Runs `co` to its next wait. `source` is the caller's while it runs, as a
-- FiveM handler reads it.
local scheduled = setmetatable({}, {__mode="k"})
local function step(co, what, src, ...)
    scheduled[co]=true
    local before = source
    source = src
    local ok, v = resume(co, ...)
    source = before
    if not ok then
        host.report(`{what}: {v}`)
    elseif status(co) ~= "dead" and v ~= WAITING then
        set_timeout(tonumber(v) or 0, function() step(co, what, src) end)
    end
end
local function spawn(what, src, f, ...)
    if raw_type(f) ~= "function" then error("a function is needed here", 3) end
    step(create(f), what, src, ...)
end

Citizen = {}
if SIDE_SERVER and db and db._scheduler then
    db._scheduler(function()
        local co, src = running(), source
        assert(co and scheduled[co], "db.await requires a scheduled server coroutine")
        return function(...) step(co,"database",src,...) end, WAITING
    end)
    db._scheduler=nil
end
function Citizen.Wait(ms) yield(ms or 0) end
function Citizen.CreateThread(f) set_timeout(0, function() spawn("thread", if SIDE_SERVER then 0 else "", f) end) end
function Citizen.CreateThreadNow(f) spawn("thread", source, f) end
function Citizen.SetTimeout(ms, f)
    return set_timeout(ms or 0, function() spawn("timeout", if SIDE_SERVER then 0 else "", f) end)
end
function Citizen.ClearTimeout(id) clear_timer(id) end
function Citizen.Trace(text) sixm_print((tostring(text):gsub("\n$", ""))) end
function Citizen.InvokeNative() error("sixm: game functions can't be called by their hash", 2) end
Wait, CreateThread, SetTimeout, ClearTimeout = Citizen.Wait, Citizen.CreateThread, Citizen.SetTimeout, Citizen.ClearTimeout

promise = {}
promise.__index = promise
function promise.new(f)
    local p = setmetatable({ state = 0, waiting = {} }, promise)
    if f then f(function(v) p:resolve(v) end, function(v) p:reject(v) end) end
    return p
end
local function settle(p, state, v)
    if p.state ~= 0 then return end
    p.state, p.value = state, v
    for _, f in p.waiting do f() end
    p.waiting = {}
end
function promise:resolve(v) settle(self, 1, v) end
function promise:reject(v) settle(self, 2, v) end
function promise:next(good, bad)
    local after = promise.new()
    local function go()
        local f = if self.state == 1 then good else bad
        if not f then return settle(after, self.state, self.value) end
        local ok, v = pcall(f, self.value)
        settle(after, if ok then 1 else 2, v)
    end
    if self.state ~= 0 then go() else table.insert(self.waiting, go) end
    return after
end
function promise:catch(bad) return self:next(nil, bad) end
function promise.resolved(v)
    local p = promise.new()
    p:resolve(v)
    return p
end
function promise.rejected(e)
    local p = promise.new()
    p:reject(e)
    return p
end
function promise.all(list)
    local p = promise.new()
    if raw_type(list) ~= "table" then
        p:reject("promise.all: table expected")
        return p
    end
    local total = #list
    if total == 0 then
        p:resolve({})
        return p
    end
    local results, remaining = {}, total
    for i = 1, total do
        local item = list[i]
        if raw_type(item) == "table" and raw_type(item.next) == "function" then
            item:next(function(v)
                results[i] = v
                remaining -= 1
                if remaining == 0 then p:resolve(results) end
            end, function(e)
                p:reject(e)
            end)
        else
            results[i] = item
            remaining -= 1
            if remaining == 0 then p:resolve(results) end
        end
    end
    return p
end
function Citizen.Await(p)
    if p.state == 0 then
        local co, src = running(), source
        table.insert(p.waiting, function() set_timeout(0, function() step(co, "await", src) end) end)
        yield(WAITING)
    end
    if p.state == 2 then error(p.value, 2) end
    return p.value
end

-- events ------------------------------------------------------------------

local handlers, from_net, heard = {}, {}, {}
local cancelled = false
-- Events that need sixm to listen to something of its own, done when a
-- handler for them is first added, not before: listening costs.
local on_first_handler = {}

local function run(name, src, ...)
    local list = handlers[name]
    if not list then return end
    for _, entry in table.clone(list) do spawn(name, src, entry.f, ...) end
end

function AddEventHandler(name, f)
    name = tostring(name)
    if raw_type(f) ~= "function" then error(`AddEventHandler("{name}"): a function is needed`, 2) end
    handlers[name] = handlers[name] or {}
    local handle = { name = name, f = f }
    table.insert(handlers[name], { handle = handle, f = f })
    -- Other resources' events reach this one through sixm.
    if not heard[name] then
        heard[name] = true
        if on_first_handler[name] then on_first_handler[name]() end
        sixm_on(name, function(...) run(name, if SIDE_SERVER then 0 else "", revived(...)) end)
    end
    return handle
end
function RemoveEventHandler(h)
    local list = h and handlers[h.name]
    if not list then return end
    for i, entry in list do
        if rawequal(entry.handle, h) then
            table.remove(list, i)
            return
        end
    end
end
function RegisterNetEvent(name, f)
    name = tostring(name)
    if not from_net[name] then
        from_net[name] = true
        sixm_net.on(name, if SIDE_SERVER
            then function(src, ...) run(name, src, revived(...)) end
            else function(...) run(name, 65535, revived(...)) end)
    end
    if f then return AddEventHandler(name, f) end
    return nil
end
RegisterServerEvent = RegisterNetEvent
RegisterClientEvent = RegisterNetEvent

-- FiveM's chat, as sixm's chat box shows it.
local function chat_line(name, ...)
    local a, b, c = ...
    if name == "chatMessage" then
        return { kind = "system", text = (if a and a ~= "" then tostring(a) .. ": " else "") .. tostring(if c == nil then b else c) }
    elseif raw_type(a) == "table" then
        local out = {}
        for _, part in a.args or { a.template or "" } do table.insert(out, tostring(part)) end
        return { kind = "system", text = table.concat(out, ": ") }
    end
    return { kind = "system", text = tostring(a) }
end
local CHAT = { ["chat:addMessage"] = true, chatMessage = true }

-- The chat box's command suggestions this resource gave, so they can be
-- taken back when it stops: the chat cannot tell which resource sent one.
-- A resource has up to SUGGESTED_MOST at a time; past that its new ones are
-- not passed on, as the chat box keeps no more than that either.
local SUGGESTED_MOST = 256
local suggestion_name = __chat_suggestion_name
local suggested, suggested_count = {}, 0
local function suggestion(name, a)
    a = suggestion_name(a)
    if a == nil then return false end
    if name == "chat:removeSuggestion" then
        if suggested[a] then
            suggested[a] = nil
            suggested_count -= 1
        end
    elseif not suggested[a] then
        if suggested_count >= SUGGESTED_MOST then return false end
        suggested[a] = true
        suggested_count += 1
    end
    return true
end

local function dispatch(name, ...)
    run(name, source, ...)
    if CHAT[name] and not SIDE_SERVER then
        host.others("chat:add", chat_line(name, ...))
    elseif (name == "chat:addSuggestion" or name == "chat:removeSuggestion") and not SIDE_SERVER then
        if suggestion(name, (...)) then
            host.others(name, cleaned(...))
        else
            -- The chat cap bounds only what chat consumes. The same
            -- event is still delivered once to every other listener.
            host.others_except("chat", name, cleaned(...))
        end
    else
        host.others(name, cleaned(...))
    end
end

-- Only synchronous handlers can change this call's result. A nested
-- trigger publishes its own status without replacing its caller's flag.
local last_cancelled = false
function TriggerEvent(name, ...)
    local outer = cancelled
    cancelled, last_cancelled = false, false
    local ok, err = pcall(dispatch, name, ...)
    last_cancelled, cancelled = cancelled, outer
    if not ok then error(err, 0) end
    return not last_cancelled
end
function CancelEvent() cancelled, last_cancelled = true, true end
function WasEventCanceled() return last_cancelled end

if SIDE_SERVER then
    function TriggerClientEvent(name, target, ...)
        target = tonumber(target) or error(`TriggerClientEvent("{name}"): who to? (a player's id, or -1)`, 2)
        if CHAT[name] then sixm_net.emit(target, "chat:add", chat_line(name, ...)) end
        sixm_net.emit(target, name, cleaned(...))
    end
    function TriggerLatentClientEvent(name, target, _, ...) TriggerClientEvent(name, target, ...) end
else
    function TriggerServerEvent(name, ...) sixm_net.emit(name, cleaned(...)) end
    function TriggerLatentServerEvent(name, _, ...) TriggerServerEvent(name, ...) end
end

-- commands and keys -------------------------------------------------------

local commands = {}
function RegisterCommand(name, f, restricted)
    commands[name:lower()] = f
    sixm_register(name, function(src, args, raw)
        spawn("/" .. name, if SIDE_SERVER then src else "", f, if SIDE_SERVER then src else 0, args, raw)
    end, { restricted = restricted == true, help = "" })
end
function ExecuteCommand(line) sixm_execute(line) end

-- resource facts and what a resource keeps --------------------------------

local MAIN_CO = {}
local self_invoking = setmetatable({}, { __mode = "k" })
local function push_self_invoking()
    local key = running() or MAIN_CO
    local frames = self_invoking[key]
    if not frames then
        frames = {}
        self_invoking[key] = frames
    end
    local _, depth = host.invoking()
    table.insert(frames, depth)
    return key, frames
end
local function finish_self_export(key, frames, ok, ...)
    table.remove(frames)
    if #frames == 0 then self_invoking[key] = nil end
    if not ok then error((...), 2) end
    return ...
end
function GetCurrentResourceName() return me_name end
function GetInvokingResource()
    local inv, depth = host.invoking()
    local frames = self_invoking[running() or MAIN_CO]
    local top = frames and frames[#frames]
    if top ~= nil and top >= depth then return me_name end
    return inv
end
local function nonneg_int(v)
    local n = tonumber(v)
    return if n and n >= 0 and n % 1 == 0 and n <= 0x7fffffff then n else nil
end
function GetNumResources() return host.resource_count() end
function GetResourceByFindIndex(i)
    local n = nonneg_int(i)
    return if n then host.resource_by_index(n) else nil
end
function GetResourceMetadata(res, key, i)
    if raw_type(res) ~= "string" or raw_type(key) ~= "string" then return nil end
    local idx = if i == nil then 0 else nonneg_int(i)
    if not idx then return nil end
    if res == me_name then
        local list = host.meta[key]
        return if list then list[idx + 1] else nil
    end
    return host.resource_meta(res, key, idx)
end
function GetNumResourceMetadata(res, key)
    if raw_type(res) ~= "string" or raw_type(key) ~= "string" then return 0 end
    if res == me_name then
        local list = host.meta[key]
        return if list then #list else 0
    end
    return host.resource_meta_count(res, key)
end
function GetResourceState(res)
    if res == me_name then return "started" end
    return host.resource_state(tostring(res))
end
function GetResourcePath(res) return res end
function LoadResourceFile(res, path)
    if raw_type(res) ~= "string" or raw_type(path) ~= "string" then return nil end
    if SIDE_SERVER then return host.read(res, path) end
    return if res == me_name then sixm_files.read(path) else nil
end
function SaveResourceFile(res, path, data)
    return SIDE_SERVER and res == me_name and host.write(path, tostring(data))
end

local function kvp_number(key)
    local v = host.kvp_get(key)
    return if raw_type(v) == "number" then v else 0
end
function GetResourceKvpString(key)
    local v = host.kvp_get(key)
    return if raw_type(v) == "string" then v else nil
end
function GetResourceKvpInt(key) return math.floor(kvp_number(key)) end
function GetResourceKvpFloat(key) return kvp_number(key) end
function SetResourceKvp(key, v) host.kvp_set(key, tostring(v)) end
function SetResourceKvpInt(key, v) host.kvp_set(key, math.floor(tonumber(v) or 0)) end
function SetResourceKvpFloat(key, v) host.kvp_set(key, tonumber(v) or 0) end
function DeleteResourceKvp(key) host.kvp_set(key, nil) end
SetResourceKvpNoSync, SetResourceKvpIntNoSync, SetResourceKvpFloatNoSync, DeleteResourceKvpNoSync =
    SetResourceKvp, SetResourceKvpInt, SetResourceKvpFloat, DeleteResourceKvp
function FlushResourceKvp() end
local finds, next_find = {}, 0
function StartFindKvp(prefix)
    local keys = {}
    for _, k in host.kvp_keys() do
        if k:sub(1, #prefix) == prefix then table.insert(keys, k) end
    end
    next_find += 1
    finds[next_find] = keys
    return next_find
end
function FindKvp(h) return if finds[h] then table.remove(finds[h], 1) else nil end
function EndFindKvp(h) if finds[h] then finds[h] = nil end end

-- The server's [convars] (the game's copy leaves out the server-only ones).
function GetConvar(name, default)
    local v = host.convars[name]
    return if v == nil then default else v
end
-- A value that is no finite number (`inf`, `nan`) is no number here.
local function convar_number(name)
    local n = tonumber(host.convars[name])
    return if n and n - n == 0 then n else nil
end
function GetConvarFloat(name, default)
    return convar_number(name) or default
end
function GetConvarInt(name, default)
    local n = convar_number(name)
    return if n then math.floor(n) else default
end
function GetConvarBool(name, default)
    local v = host.convars[name]
    v = if v then v:lower() else v
    if v == "true" or v == "1" then return true end
    if v == "false" or v == "0" then return false end
    return default
end
function SetConvar() end
function SetConvarReplicated() end
function GetGameTimer() return math.floor(sixm_now() * 1000) end
function GetCloudTimeAsInt() return os.time() end
function GetPosixTime()
    local t = os.date("!*t")
    return t.year, t.month, t.day, t.hour, t.min, t.sec
end
function GetUtcTime()
    local t = os.date("!*t")
    return t.year, t.month, t.day, t.hour, t.min, t.sec
end
function GetLocalTime()
    local t = os.date("*t")
    return t.year, t.month, t.day, t.hour, t.min, t.sec
end
function IsDuplicityVersion() return SIDE_SERVER end
function GetGameName() return "sixm" end
-- Not GTA V's: scripts that check a minimum build see 0 and take their
-- oldest path.
function GetGameBuildNumber() return 0 end

-- Distances and random numbers: plain maths, nothing kept between calls.
local function numbers(name, ...)
    for i = 1, select("#", ...) do
        if raw_type((select(i, ...))) ~= "number" then error(`{name}: argument {i} must be a number`, 3) end
    end
end
function GetDistanceBetweenCoords(x1, y1, z1, x2, y2, z2, use_z)
    numbers("GetDistanceBetweenCoords", x1, y1, z1, x2, y2, z2)
    local dz = if use_z then z2 - z1 else 0
    return math.sqrt((x2 - x1) ^ 2 + (y2 - y1) ^ 2 + dz ^ 2)
end
function Vdist(x1, y1, z1, x2, y2, z2)
    numbers("Vdist", x1, y1, z1, x2, y2, z2)
    return math.sqrt((x2 - x1) ^ 2 + (y2 - y1) ^ 2 + (z2 - z1) ^ 2)
end
function Vdist2(x1, y1, z1, x2, y2, z2)
    numbers("Vdist2", x1, y1, z1, x2, y2, z2)
    return (x2 - x1) ^ 2 + (y2 - y1) ^ 2 + (z2 - z1) ^ 2
end
function GetHeadingFromVector_2d(dx, dy)
    numbers("GetHeadingFromVector_2d", dx, dy)
    if dx == 0 and dy == 0 then return 0 end
    return math.deg(math.atan2(-dx, dy)) % 360
end
function GetAngleBetween_2dVectors(x1, y1, x2, y2)
    numbers("GetAngleBetween_2dVectors", x1, y1, x2, y2)
    local m1, m2 = math.sqrt(x1 * x1 + y1 * y1), math.sqrt(x2 * x2 + y2 * y2)
    if m1 == 0 or m2 == 0 then return 0 end
    return math.deg(math.acos(math.clamp((x1 * x2 + y1 * y2) / (m1 * m2), -1, 1)))
end
function IsPointInAngledArea(x, y, z, x1, y1, z1, x2, y2, z2, width, _, include_z)
    numbers("IsPointInAngledArea", x, y, z, x1, y1, z1, x2, y2, z2, width)
    if include_z and (z < math.min(z1, z2) or z > math.max(z1, z2)) then return false end
    local dx, dy = x2 - x1, y2 - y1
    local len = math.sqrt(dx * dx + dy * dy)
    if len == 0 then return false end
    local ux, uy = dx / len, dy / len
    local px, py = x - x1, y - y1
    local along = px * ux + py * uy
    if along < 0 or along > len then return false end
    local perp = math.abs(px * (-uy) + py * ux)
    return perp <= math.abs(width) * 0.5
end
-- An empty range (`b <= a`) gives `a`, not an error.
function GetRandomIntInRange(a, b)
    numbers("GetRandomIntInRange", a, b)
    a, b = math.floor(a), math.floor(b)
    return if b > a then a + math.floor(math.random() * (b - a)) else a
end
function GetRandomFloatInRange(a, b)
    numbers("GetRandomFloatInRange", a, b)
    if not (b > a) then return a end
    local v = a + math.random() * (b - a)
    return if v < b then v else a
end

function joaat(text)
    local h = 0
    for i = 1, #text do
        local c = text:byte(i)
        if c >= 65 and c <= 90 then c += 32 end
        h = bit32.band(h + c, 0xffffffff)
        h = bit32.band(h + bit32.lshift(h, 10), 0xffffffff)
        h = bit32.bxor(h, bit32.rshift(h, 6))
    end
    h = bit32.band(h + bit32.lshift(h, 3), 0xffffffff)
    h = bit32.bxor(h, bit32.rshift(h, 11))
    h = bit32.band(h + bit32.lshift(h, 15), 0xffffffff)
    return if h >= 0x80000000 then h - 0x100000000 else h
end
function GetHashKey(text) return if raw_type(text) == "number" then text else joaat(tostring(text)) end

-- On the server, `http.request` when the host gives it: only to the hosts
-- server.toml's [network] allows, status 0 when refused or failed. Elsewhere
-- the request fails, as it would with no connection.
local sixm_request = SIDE_SERVER and raw_type(http) == "table" and http.request or nil
local told = false
function PerformHttpRequest(url, cb, method, data, headers, options)
    if sixm_request then
        -- FiveM's `followLocation = false` follows none. Left out, or true,
        -- only redirects to the same origin are followed: another origin
        -- needs `redirect = "follow"`.
        local redirect = nil
        if raw_type(options) == "table" then
            redirect = if options.followLocation == false then "manual" else options.redirect
        end
        sixm_request({
            url = tostring(url),
            method = method,
            headers = if raw_type(headers) == "table" then headers else nil,
            body = if data == nil or data == "" then nil else tostring(data),
            redirect = redirect,
        }, function(status, body, answer, err)
            if cb then Citizen.CreateThread(function() cb(status, body, answer, err) end) end
        end)
        return
    end
    if not told then
        told = true
        sixm_print("web requests are off here: answering as if there was no connection")
    end
    if cb then Citizen.SetTimeout(0, function() cb(0, nil, {}) end) end
end

-- exports: this resource's own are also provided to the other resources of
-- its side, which reach them with `exports[res]:name(...)`. A name sixm does
-- not provide (too long, or past the most) stays this resource's own.
local mine = {}
local function own_export(name)
    return mine[name] or (table.find(host.exports, name) and host.env[name]) or nil
end
local function offer(name, f)
    local ok, why = pcall(sixm_provide, name, f)
    if not ok then host.report(`export {name} is for this resource only: {why}`) end
end
for _, name in host.exports do
    offer(name, function(...)
        local f = host.env[name]
        if not f then error(`export {name} is not defined`, 2) end
        return f(...)
    end)
end
exports = setmetatable({}, {
    __call = function(_, name, f)
        mine[name] = f
        offer(name, f)
    end,
    __index = function(_, res)
        return setmetatable({}, {
            __index = function(_, name)
                return function(_, ...)
                    if res == me_name then
                        local f = own_export(name)
                        if not f then error(`no export {name} in resource {res}`, 2) end
                        local key, frames = push_self_invoking()
                        return finish_self_export(key, frames, pcall(f, ...))
                    end
                    return host.call(res, name, ...)
                end
            end,
        })
    end,
})

-- the server's players ----------------------------------------------------

-- A player id as the host's `player` takes it: a whole number from 0. FiveM
-- scripts pass -1, 0, nil or text for "nobody": those find nobody, never raise.
local function player_id(id)
    local n = tonumber(id)
    return if n and n >= 0 and n <= 0xffffffff and n % 1 == 0 then n else nil
end

-- state bags --------------------------------------------------------------

-- A player's state bag (`Player(id).state`, `LocalPlayer.state`) is sixm's
-- player data. What a server script sets replicated (`state.key = v` is) goes
-- to every game, as `player_data.set` sends it, and every resource on the
-- server reads it. What it sets not replicated stays in this resource: no
-- game sees it, as in FiveM. A game's own sets stay in that game. A value
-- kept in a game hides the shared one until the next shared change of that
-- key, which replaces it. On the server a resource's kept value hides the
-- shared one until that resource sets the key replicated: other resources'
-- sets don't reach it. Values, handlers' included, are copies, and a
-- player's are forgotten when they leave.
-- `GlobalState` is the same, on player 0: the server's own data, which no
-- player has. Entities' bags are not here yet.
do
    local sixm_data, own = player_data, me
    local handlers, cookie, kept, said = {}, 0, {}, false

    -- A value as a new table each time, as a set and a read pass it.
    local function copy(v)
        if raw_type(v) ~= "table" then return v end
        return revive(sixm_json.decode(sixm_json.encode(clean(v))))
    end
    local function changed(bag, key, value, replicated)
        for _, h in table.clone(handlers) do
            if (h.key == nil or h.key == "" or h.key == key) and (h.bag == nil or h.bag == "" or h.bag == bag) then
                spawn("state bag change", source, h.f, bag, key, copy(value), 0, replicated)
            end
        end
    end
    function AddStateBagChangeHandler(key, bag, f)
        if raw_type(f) ~= "function" then error("AddStateBagChangeHandler: a function is needed", 2) end
        cookie += 1
        handlers[cookie] = { key = key, bag = bag, f = f }
        return cookie
    end
    function RemoveStateBagChangeHandler(c) handlers[c] = nil end

    local function bag_name(id) return if id == 0 then "global" else `player:{id}` end

    local function read(id, key)
        if id == nil then return nil end
        local here = kept[id] and kept[id][key]
        if here ~= nil then return copy(here) end
        return if sixm_data then revive(sixm_data.get(id, key)) else nil
    end
    local function write(id, key, value, replicated)
        if id == nil then return end
        key = tostring(key)
        replicated = replicated == true
        value = copy(value)
        if replicated and SIDE_SERVER and sixm_data then
            -- Refused (no such player): nothing changes, and nobody is told.
            if not sixm_data.set(id, key, if value == nil then nil else clean(value)) then return end
            if kept[id] then kept[id][key] = nil end
        else
            if replicated and not said then
                said = true
                sixm_print("state bags: a game's own changes stay in that game here")
            end
            replicated = false
            kept[id] = kept[id] or {}
            kept[id][key] = value
        end
        changed(bag_name(id), key, value, replicated)
    end
    local function bag(id)
        return setmetatable({}, {
            __index = function(_, key)
                if key == "set" then
                    return function(_, k, v, replicated) write(id, k, v, replicated) end
                end
                return read(id, key)
            end,
            __newindex = function(_, key, value) write(id, key, value, SIDE_SERVER) end,
        })
    end
    local players = {}
    function Player(id)
        local n = player_id(id)
        -- 0 is the server's own data (`GlobalState`), never a player's.
        if n == 0 then n = nil end
        local p = n and players[n]
        if not p then
            p = { state = bag(n) }
            if n then players[n] = p end
        end
        return p
    end
    function GetPlayerFromStateBagName(name)
        local n = raw_type(name) == "string" and name:match("^player:(%d+)$")
        return if n then tonumber(n) else 0
    end
    function GetStateBagValue(name, key)
        if name == "global" then return read(0, key) end
        local n = raw_type(name) == "string" and tonumber(name:match("^player:(%d+)$"))
        return if n and n ~= 0 then read(n, key) else nil
    end
    -- The server's own data: every game reads it, the server's scripts set it.
    GlobalState = bag(0)

    -- The game's own player.
    LocalPlayer = if SIDE_SERVER then nil else setmetatable({}, {
        __index = function(_, k)
            if k ~= "state" then return nil end
            local m = own and own()
            return Player(if m then m.id else -1).state
        end,
    })
    -- What the server's scripts set, as it reaches this game: it replaces
    -- this game's own value of that key.
    if not SIDE_SERVER and sixm_data then
        sixm_on("player_data", function(id, key, value)
            if kept[id] then kept[id][key] = nil end
            changed(bag_name(id), key, revive(value), true)
        end)
    end
    -- A player who leaves takes their values and their bag with them. In a
    -- game, `player_left` is also someone going out of view: their shared
    -- values come back from the player data; this game's own go.
    sixm_on("player_left", function(p)
        local id = raw_type(p) == "table" and tonumber(p.id)
        if id then kept[id], players[id] = nil, nil end
    end)
end

if SIDE_SERVER then
    local sixm_players, sixm_player, sixm_kick, sixm_admin = players, player, kick, is_admin
    players, player, kick = nil, nil, nil
    function GetPlayers()
        local out = {}
        for _, p in sixm_players() do table.insert(out, tostring(p.id)) end
        return out
    end
    function GetNumPlayerIndices() return #sixm_players() end
    function GetPlayerFromIndex(i)
        local p = sixm_players()[i + 1]
        return if p then tostring(p.id) else nil
    end
    -- Players joining, not in yet (`playerConnecting`), by the `source` they
    -- have until then: as FiveM's, above 0xFFFF.
    local JOINING, joining = 0x10000, {}
    local function who(id)
        local j = joining[tonumber(id) or -1]
        if j then return j.p end
        local n = player_id(id)
        return if n then sixm_player(n) else nil
    end
    function DoesPlayerExist(id)
        return who(id) ~= nil
    end
    function GetPlayerName(id)
        local p = who(id)
        return if p then p.name else nil
    end
    function GetPlayerIdentifiers(id)
        local p = who(id)
        if not p then return {} end
        -- A guest who is joining has no proven key yet.
        local out = if p.key then { "license:" .. p.key } else {}
        -- A player signed in with Fluxer also has their account id, as `player(id).fluxer.id`
        -- gives it: the form `ban` takes. Only digits, as there.
        local account = p.fluxer
        if account and raw_type(account.id) == "string" and account.id:match("^%d+$") then
            table.insert(out, "fluxer:" .. account.id)
        end
        return out
    end
    function GetNumPlayerIdentifiers(id) return #GetPlayerIdentifiers(id) end
    function GetPlayerIdentifier(id, i) return GetPlayerIdentifiers(id)[(i or 0) + 1] end
    function GetPlayerIdentifierByType(id, kind)
        local prefix = kind .. ":"
        for _, one in GetPlayerIdentifiers(id) do
            if one:sub(1, #prefix) == prefix then return one end
        end
        return nil
    end
    function GetPlayerEndpoint() return "" end
    function GetPlayerPing(id)
        local p = who(id)
        return if p and p.ping then p.ping else 0
    end
    -- Whole seconds since they came in, as FiveM gives it.
    function GetPlayerTimeOnline(id)
        local p = who(id)
        return if p and p.online then p.online else 0
    end
    function DropPlayer(id, why) return sixm_kick(tonumber(id) or 0, why) end
    function IsPlayerAceAllowed(id) return sixm_admin(tonumber(id) or -1) end
    function IsPrincipalAceAllowed() return false end
    -- A player's ped, as the server knows it: where they are.
    function GetPlayerPed(id) return if who(id) then 0x10000 + tonumber(id) else 0 end

    -- A shared car on the server is VEHICLE + its object id, and its network
    -- ID is the object id: the one `NetToVeh` takes in the game.
    local VEHICLE = 0x40000000
    local sixm_object, sixm_objects, sixm_remove = object, objects, remove_object
    local function car_of(e)
        if raw_type(e) ~= "number" or e <= VEHICLE or not sixm_object then return nil end
        local o = sixm_object(e - VEHICLE)
        return if o and o.kind == "vehicle" then o else nil
    end
    local function ped_of(e)
        return if raw_type(e) == "number" and e > 0x10000 and e < VEHICLE then who(e - 0x10000) else nil
    end
    function DoesEntityExist(e) return ped_of(e) ~= nil or car_of(e) ~= nil end
    function IsPedAPlayer(e) return ped_of(e) ~= nil end
    function GetEntityCoords(e)
        local at = (ped_of(e) or car_of(e) or {}).pos
        return if at then vector3(at.x, at.y, at.z) else vector3(0, 0, 0)
    end
    function GetEntityType(e) return if ped_of(e) then 1 elseif car_of(e) then 2 else 0 end
    function NetworkGetEntityFromNetworkId(net)
        local n = tonumber(net)
        return if n and n > 0 and car_of(VEHICLE + n) then VEHICLE + n else 0
    end
    function NetworkGetNetworkIdFromEntity(e) return if car_of(e) then e - VEHICLE else 0 end
    -- Whose game runs it: a car's owner, a ped's own player.
    function NetworkGetEntityOwner(e)
        local p = ped_of(e)
        if p then return p.id end
        local o = car_of(e)
        return if o then o.owner else -1
    end
    -- The shared car a player is in, by the seat their game last reported.
    -- A car taken away since that report is none.
    function GetVehiclePedIsIn(ped)
        local p = ped_of(ped)
        local veh = if p and p.car then VEHICLE + p.car.object else 0
        return if veh ~= 0 and car_of(veh) then veh else 0
    end
    -- The driver only: the server keeps no other seat numbers.
    function GetPedInVehicleSeat(veh, seat)
        if tonumber(seat) ~= -1 or not car_of(veh) then return 0 end
        for _, p in sixm_players() do
            if p.car and p.car.driver and VEHICLE + p.car.object == veh then return 0x10000 + p.id end
        end
        return 0
    end
    function GetAllVehicles()
        local out = {}
        for _, o in (if sixm_objects then sixm_objects() else {}) do
            if o.kind == "vehicle" then table.insert(out, VEHICLE + o.id) end
        end
        return out
    end
    function GetAllPeds()
        local out = {}
        for _, p in sixm_players() do table.insert(out, 0x10000 + p.id) end
        return out
    end
    function DeleteEntity(e)
        if car_of(e) and sixm_remove then sixm_remove(e - VEHICLE) end
    end
    -- FiveM's entityCreated and entityRemoved, for the shared cars the
    -- server's entities are: sixm follows its objects only once a handler
    -- for either is added.
    local following = false
    local function follow()
        if following then return end
        following = true
        sixm_on("object_created", function(o)
            if raw_type(o) == "table" and o.kind == "vehicle" then run("entityCreated", 0, VEHICLE + o.id) end
        end)
        sixm_on("object_removed", function(id, kind)
            if kind == "vehicle" and tonumber(id) then run("entityRemoved", 0, VEHICLE + id) end
        end)
    end
    on_first_handler.entityCreated, on_first_handler.entityRemoved = follow, follow

    -- Routing buckets are sixm's zones: players in one see and hear only each other.
    local sixm_set_zone, sixm_zone_ambient = set_zone, set_zone_ambient
    -- A bucket that is no whole number from 0 is an error: never bucket 0,
    -- which would take a player out of the one they were put in.
    local function bucket(n, what)
        local b = tonumber(n)
        if not b or b % 1 ~= 0 or b < 0 or b > 0xffffffff then
            error(`{what}: a routing bucket is a whole number from 0 (got {tostring(n)})`, 3)
        end
        return b
    end
    function SetPlayerRoutingBucket(id, n)
        local b = bucket(n, "SetPlayerRoutingBucket")
        local p = player_id(id)
        if p and sixm_set_zone then sixm_set_zone(p, b) end
    end
    function GetPlayerRoutingBucket(id)
        local p = who(id)
        return if p and p.zone then p.zone else 0
    end
    -- Only a player's ped is an entity the server has.
    function SetEntityRoutingBucket(e, n)
        local b = bucket(n, "SetEntityRoutingBucket")
        if ped_of(e) then SetPlayerRoutingBucket(e - 0x10000, b) end
    end
    function GetEntityRoutingBucket(e)
        local o = car_of(e)
        if o then return o.zone or 0 end
        return if raw_type(e) == "number" and e > 0x10000 then GetPlayerRoutingBucket(e - 0x10000) else 0
    end
    if sixm_zone_ambient then
        -- Off: nobody in the bucket shares their people, traffic or parked cars.
        function SetRoutingBucketPopulationEnabled(n, on)
            sixm_zone_ambient(bucket(n, "SetRoutingBucketPopulationEnabled"), on and true or false)
        end
    end

    -- A player's game sends no hardware tokens to a sixm server.
    function GetNumPlayerTokens() return 0 end
    function GetPlayerToken() return nil end
    -- No hardware tokens: an empty list, as ban scripts loop over it.
    function GetPlayerTokens() return {} end
    -- Their key, as `license:` has it.
    function GetPlayerGuid(id)
        local p = who(id)
        return if p then p.key else nil
    end
    -- The weapon in a player's hand as their game said, as a number (0 for none known).
    -- Which way a player's ped faces and how fast it moves, by their last
    -- state: their vehicle's when in one.
    function GetEntityHeading(e)
        local p = raw_type(e) == "number" and e > 0x10000 and who(e - 0x10000)
        return if p and p.heading then p.heading + 0.0 else 0.0
    end
    function GetEntityVelocity(e)
        local p = raw_type(e) == "number" and e > 0x10000 and who(e - 0x10000)
        local v = p and p.velocity
        return if v then vector3(v.x, v.y, v.z) else vector3(0, 0, 0)
    end
    function GetEntitySpeed(e)
        local v = GetEntityVelocity(e)
        return math.sqrt(v.x * v.x + v.y * v.y + v.z * v.z)
    end
    function GetSelectedPedWeapon(e)
        local p = raw_type(e) == "number" and who(e - 0x10000)
        local w = p and raw_type(p.weapon) == "string" and tonumber(p.weapon, 16)
        return w or 0
    end
    -- Every resource's commands on this server, as FiveM lists them.
    if host.commands then
        function GetRegisteredCommands()
            local out = {}
            for _, c in host.commands() do
                table.insert(out, { name = c.name, arity = -1, resource = c.resource or "" })
            end
            return out
        end
    end
    -- What the server list shows in FiveM: sixm's list shows the server's own words.
    function SetGameType() end
    function SetMapName() end
    function SetConvarServerInfo() end

    -- FiveM's `playerConnecting(name, setKickReason, deferrals)`, from sixm's
    -- `player_connecting`: CancelEvent, or `deferrals.done(why)`, refuses them.
    -- Each handler has its own deferrals: the join waits for every handler
    -- that deferred, and any one's refusal refuses it.
    local sixm_connecting = connecting
    if sixm_connecting then
        sixm_on("player_connecting", function(c)
            local list = handlers.playerConnecting
            if not list then return end
            local src = JOINING + c.join
            local p = { name = c.name, key = c.key, fluxer = if c.fluxer then { id = c.fluxer } else nil }
            -- Kept until the attempt ends (`player_joined` or
            -- `player_connecting_failed`): `source` stays theirs meanwhile.
            joining[src] = { p = p }
            local reason, held, over, refused = nil, false, false, nil
            -- Handlers deferred and not done yet; `starting` while they are
            -- being called, so one's early `done` can't let the join go.
            local waiting, starting = 0, true
            local function finish(why)
                if over then return end
                if why then
                    over = true
                    if held then sixm_connecting.done(c, why) else refused = why end
                elseif waiting == 0 and not starting then
                    over = true
                    if held then sixm_connecting.done(c) end
                end
            end
            local outer = cancelled
            cancelled = false
            for _, entry in table.clone(list) do
                local deferred, finished = false, false
                local deferrals = {}
                function deferrals.defer()
                    if deferred or finished or over then return end
                    deferred, waiting = true, waiting + 1
                    if not held then held = sixm_connecting.hold(c) end
                end
                -- The joining game shows no words or cards from the server yet.
                function deferrals.update() end
                function deferrals.presentCard() end
                function deferrals.handover() end
                function deferrals.done(why)
                    if finished then return end
                    finished = true
                    if deferred then waiting -= 1 end
                    why = if why ~= nil and why ~= false then tostring(why) else nil
                    if why or deferred then finish(why) end
                end
                spawn("playerConnecting", src, entry.f, c.name, function(r) reason = tostring(r) end, deferrals)
            end
            starting = false
            local cancel = cancelled
            cancelled = outer
            if cancel then finish(reason or "Connection rejected") end
            finish(nil)
            if refused then return false, refused end
            return nil
        end)
        sixm_on("player_connecting_failed", function(n)
            joining[JOINING + (tonumber(n) or 0)] = nil
        end)
    end
    sixm_on("player_joined", function(p)
        -- `oldID` is the `source` they had while joining.
        local old = if p.join then JOINING + p.join else p.id
        joining[old] = nil
        run("playerJoining", p.id, tostring(old))
    end)
    -- Why they went, in the words FiveM's scripts look for.
    local DROPPED = { quit = "Exiting", crashed = "Game crashed", timeout = "Timed out", kicked = "Kicked",
        stopped = "Server shutting down" }
    sixm_on("player_left", function(p, why) run("playerDropped", p.id, DROPPED[why] or "Disconnected") end)
    -- FiveM's `chatMessage` (source, author, text): a line said to everyone,
    -- as the chat resource tells once it has let it through. The line is
    -- already shown, so CancelEvent can't hold it back.
    sixm_on("chat:said", function(src, kind, text)
        if kind ~= "say" then return end
        local p = who(src)
        run("chatMessage", src, src, if p then p.name else "", text)
    end)
    -- FiveM's `weaponDamageEvent` (sender, data): a player's hit on another
    -- player or on a shared object, before it is passed on; CancelEvent in
    -- a handler (before any Wait) stops it, as sixm's `impact` veto does.
    on_first_handler.weaponDamageEvent = function()
        sixm_on("impact", function(from, hit)
            if raw_type(hit) ~= "table" or (tonumber(hit.damage) or 0) <= 0 then return end
            local target = hit.target or {}
            local at = hit.at or { 0, 0, 0 }
            local data = {
                weaponType = tonumber(hit.weapon) or 0,
                weaponDamage = tonumber(hit.damage) or 0,
                hitComponent = tonumber(hit.bone) or -1,
                -- A shared object's network ID (its object id); 0 for a
                -- player, who is `hitPlayer` instead.
                hitGlobalId = tonumber(target.object) or 0,
                hitGlobalIds = { tonumber(target.object) or 0 },
                hitPlayer = tonumber(target.player),
                localPosX = at[1], localPosY = at[2], localPosZ = at[3],
                willKill = false,
                silenced = false,
                damageType = 0,
            }
            local outer = cancelled
            cancelled = false
            run("weaponDamageEvent", from, from, data)
            local stop = cancelled
            cancelled = outer
            if stop then return false end
        end)
    end
    -- baseevents' deaths, which FiveM's own scripts send to the server.
    sixm_on("player_died", function(p, death)
        local killer = death and tonumber(death.killer)
        if killer then
            run("baseevents:onPlayerKilled", p.id, killer, { weaponhash = death.weapon or 0 })
        else
            local at = p.pos or (who(p.id) or {}).pos
            run("baseevents:onPlayerDied", p.id, -1, if at then { at.x, at.y, at.z } else { 0, 0, 0 })
        end
    end)
    -- baseevents' cars: the network ID is the shared car's object ID
    -- (`NetToVeh` in the game), the vehicle the server's entity for it, the
    -- object ID plus 0x40000000. The seat is -1 for the driver, 0 for anyone
    -- else, and there is no display name.
    sixm_on("player_car", function(p, now, before)
        local was = if before then before.object else nil
        local is = if now then now.object else nil
        if was == is then return end
        if before then run("baseevents:leftVehicle", p.id, 0x40000000 + was, if before.driver then -1 else 0, "", was) end
        if now then run("baseevents:enteredVehicle", p.id, 0x40000000 + is, if now.driver then -1 else 0, "", is) end
    end)
end
-- baseevents' deaths in the player's own game, as FiveM's deathevents
-- raise them there too (the server's come from `player_died`): killed by
-- another player, or died with no player to blame (`killerType` -1).
if not SIDE_SERVER then
    sixm_on("own_died", function(death)
        if raw_type(death) ~= "table" then return end
        local killer = tonumber(death.killer)
        if killer then
            run("baseevents:onPlayerKilled", "", killer, { weaponhash = tonumber(death.weapon) or 0 })
        else
            local x, y, z = tonumber(death.x), tonumber(death.y), tonumber(death.z)
            run("baseevents:onPlayerDied", "", -1, if x and y and z then { x, y, z } else { 0, 0, 0 })
        end
    end)
end

sixm_on("resource_started", function(name)
    run("onResourceStart", source, name)
    run("onResourceStarting", source, name)
    run(if SIDE_SERVER then "onServerResourceStart" else "onClientResourceStart", source, name)
    if not SIDE_SERVER then run("playerSpawned", source, {}) end
end)
sixm_on("resource_stopping", function()
    for name in next, suggested do host.others("chat:removeSuggestion", name) end
    run("onResourceStop", source, me_name)
    run(if SIDE_SERVER then "onServerResourceStop" else "onClientResourceStop", source, me_name)
end)

if SIDE_SERVER then return end

-- the game's side ---------------------------------------------------------

local KEYS = { RETURN = "enter", BACK = "backspace", OEM_3 = "grave", LMENU = "lalt", LCONTROL = "ctrl", LSHIFT = "shift",
    PAGEUP = "pageup", PAGEDOWN = "pagedown", ADD = "numpadadd", SUBTRACT = "numpadsubtract", MULTIPLY = "numpadmultiply",
    DIVIDE = "numpaddivide", DECIMAL = "numpaddecimal" }
local maps = {}
function RegisterKeyMapping(command, _, mapper, key)
    if tostring(mapper):lower() ~= "keyboard" or raw_type(key) ~= "string" or key == "" then return end
    local name = KEYS[key:upper()] or key:lower()
    if not sixm_input.has_key(name) then
        sixm_print(`/{command}: sixm has no key called {key}, so it has no key here (type the command instead)`)
        return
    end
    maps[command:lower()] = { key = name, command = command, held = false }
end
local function press(line)
    local f = commands[line:lower()]
    if f then spawn("/" .. line, "", f, 0, {}, line) else sixm_execute(line) end
end
sixm_on("tick", function()
    local busy = sixm_input.overlay_busy()
    for _, b in maps do
        if b.command:sub(1, 1) == "+" then
            local down = not busy and sixm_input.down(b.key)
            if down ~= b.held then
                b.held = down
                press((if down then "+" else "-") .. b.command:sub(2))
            end
        elseif not busy and sixm_input.pressed(b.key) then
            press(b.command)
        end
    end
end)

local page_send, page_on = SendNUIMessage, RegisterNUICallback
if page_send then
    function SendNUIMessage(v) return page_send(clean(v)) end
    function SendNuiMessage(text) return page_send(clean(json.decode(text))) end
    function RegisterNUICallback(name, f)
        page_on(name, function(data, cb)
            spawn("page " .. name, "", f, revive(data), function(v) cb(clean(if v == nil then {} else v)) end)
        end)
    end
    function RegisterNuiCallbackType(name)
        RegisterNUICallback(name, function(data, cb) run("__cfx_nui:" .. name, "", data, cb) end)
    end
    RegisterNuiCallback, RegisterNUICallbackType = RegisterNUICallback, RegisterNuiCallbackType
else
    -- No page: what would go to one goes nowhere.
    function SendNUIMessage() return false end
    SendNuiMessage = SendNUIMessage
    function RegisterNUICallback() end
    RegisterNuiCallback, RegisterNuiCallbackType = RegisterNUICallback, RegisterNUICallback
    function SetNuiFocus() end
    function SetNuiFocusKeepInput() end
    function IsNuiFocused() return false end
end

-- Notices: FiveM builds them from parts; sixm shows the text.
local note, last_note, last_at = "", "", -10
local function plain(text) return (text:gsub("~[%w_]-~", "")) end
local function show_note(ms)
    local text = plain(note)
    note = ""
    -- Scripts draw a help line every frame: say it once.
    if text == "" or (text == last_note and sixm_now() - last_at < 3) then
        if text == last_note then last_at = sixm_now() end
        return
    end
    last_note, last_at = text, sixm_now()
    sixm_ui.notify(text, ms)
end
local function begin_note() note = "" end
local function add_note(text) note ..= tostring(text) end
SetNotificationTextEntry, BeginTextCommandThefeedPost, BeginTextCommandDisplayHelp, SetTextComponentFormat = begin_note, begin_note, begin_note, begin_note
BeginTextCommandPrint = begin_note
AddTextComponentSubstringPlayerName, AddTextComponentString, AddTextComponentSubstringTextLabel, AddTextComponentInteger = add_note, add_note, add_note, add_note
function DrawNotification() show_note(5000) end
EndTextCommandThefeedPostTicker, EndTextCommandThefeedPostMessagetext = DrawNotification, DrawNotification
function EndTextCommandDisplayHelp() show_note(4000) end
DisplayHelpTextFromStringLabel = EndTextCommandDisplayHelp
function EndTextCommandPrint(ms) show_note(ms) end

-- Text drawn on the screen each frame: not shown yet, and not an error.
local function nothing() end
for _, name in { "SetTextFont", "SetTextProportional", "SetTextScale", "SetTextColour", "SetTextDropShadow", "SetTextEdge",
    "SetTextCentre", "SetTextOutline", "SetTextDropshadow", "SetTextWrap", "SetTextRightJustify", "SetTextJustification" } do
    host.env[name] = nothing
end
SetTextEntry, BeginTextCommandDisplayText = begin_note, begin_note
DrawText, EndTextCommandDisplayText = begin_note, begin_note

-- Players: a player's index is their id on the server.
local sixm_me, sixm_players, sixm_player = me, players, player
me, players, player = nil, nil, nil
function PlayerId()
    local m = sixm_me()
    return if m then m.id else 0
end
function GetPlayerServerId(i) return if i and i >= 0 then i else 0 end
local function who(id)
    local n = player_id(id)
    return if n then sixm_player(n) else nil
end
function GetPlayerFromServerId(id)
    local n = player_id(id)
    return if n and sixm_player(n) then n else -1
end
function GetActivePlayers()
    local out = {}
    for _, p in sixm_players() do table.insert(out, p.id) end
    return out
end
function NetworkIsPlayerActive(i) return who(i) ~= nil end
function GetPlayerName(i)
    local p = who(i)
    return if p then p.name else "**Invalid**"
end
function NetworkIsSessionStarted() return sixm_me() ~= nil end

-- FiveM's spawnmanager, whose exports spawn scripts call
-- (`exports.spawnmanager:spawnPlayer(...)`). FasterMP answers them itself:
-- the resource uses game calls sixm doesn't have, so no copy of it is asked.
-- Spawn points are this resource's own.
do
    local sixm_health, sixm_teleport = health, teleport
    local points, next_point, auto, after_death = {}, 0, true, nil
    -- The hold asked for, the one the game has (nil: none yet), on which
    -- ped, and whether that ped was dead at the last frame.
    local used, held, held_on, was_dead = false, false, nil, false
    local function game_ped()
        local g = host.game
        return if g and g.PlayerPedId then g.PlayerPedId() else nil
    end
    -- The player's ped as the game shows it: "dead", "alive", or nil when it
    -- can't tell (no ped, or a read that failed: the game's reads give false
    -- and 0 then, which is never taken for life). Alive needs the ped to
    -- exist, not be dead, and have health above 0, in one sample.
    local function life()
        local g, ped = host.game, game_ped()
        if not (g and ped and ped ~= 0 and g.DoesEntityExist and g.IsEntityDead and g.GetEntityHealth) then return nil, nil end
        if g.DoesEntityExist(ped) ~= true then return nil, nil end
        if g.IsEntityDead(ped) == true then return "dead", ped end
        local hp = tonumber(g.GetEntityHealth(ped))
        if hp and hp > 0 then return "alive", ped end
        return nil, nil
    end
    local function is_dead() return life() == "dead" end
    -- Alive, and for a point there: coordinates read from that same ped with
    -- the layer's own `_coords`, which gives nil when the game didn't answer
    -- (the scripts' GetEntityCoords gives zeros then), finite, within 5 m.
    local function alive_at(at)
        local state, ped = life()
        if state ~= "alive" then return false end
        if not at then return true end
        local g = host.game
        local read = g._coords and g._coords(ped)
        if raw_type(read) ~= "table" then return false end
        local x, y, z = tonumber(read[1]), tonumber(read[2]), tonumber(read[3])
        if not (x and y and z) or x ~= x or y ~= y or z ~= z then return false end
        if g.DoesEntityExist(ped) ~= true then return false end
        local dx, dy, dz = x - at.x, y - at.y, z - at.z
        return dx * dx + dy * dy + dz * dz < 25
    end
    -- The game lets a hold go when there is no player yet or the ped changes:
    -- it is asked again then, each frame until it holds.
    local function hold()
        used = true
        local want = not auto or after_death ~= nil
        local ped = game_ped()
        if want == held and ped == held_on then return end
        if not want and not held then
            held_on = ped
            return
        end
        if not (sixm_health and sixm_health.hold) then return end
        if sixm_health.hold(want) ~= false then held, held_on = want, ped end
    end
    local function point(at)
        if raw_type(at) ~= "table" then return nil end
        local x, y, z = tonumber(at.x), tonumber(at.y), tonumber(at.z)
        if not (x and y and z) then return nil end
        return { x = x, y = y, z = z, heading = tonumber(at.heading) or 0, model = at.model, skipFade = at.skipFade == true }
    end
    -- Puts the player at `at` (or back on their feet where they are); true
    -- once the game shows them alive there (both read from one ped), within 10 s.
    local asked = 0
    local function place(at, mine)
        -- Taken over before it started: it never touches the game.
        if mine ~= asked then return false end
        if at then
            if not (sixm_health and sixm_health.revive(at.x, at.y, at.z)) then
                if is_dead() or not sixm_teleport then return false end
                if not pcall(sixm_teleport.to, at.x, at.y, at.z, false, { exact = true }) then return false end
            end
        elseif sixm_health then
            sixm_health.revive()
        end
        local until_ms = GetGameTimer() + 10000
        repeat
            -- A newer spawn takes over: this one is never heard.
            if mine ~= asked then return false end
            if alive_at(at) then return true end
            Citizen.Wait(0)
        until GetGameTimer() > until_ms
        return false
    end
    local manager = {}
    manager.addSpawnPoint = function(at)
        local p = point(at)
        if not p then error("addSpawnPoint: a spawn needs x, y and z", 2) end
        next_point += 1
        p.idx = next_point
        points[next_point] = p
        return next_point
    end
    manager.removeSpawnPoint = function(i) points[tonumber(i) or -1] = nil end
    manager.loadSpawns = function(text)
        local data = json.decode(tostring(text))
        if raw_type(data) ~= "table" or raw_type(data.spawns) ~= "table" then error("loadSpawns: no spawns in it", 2) end
        for _, at in data.spawns do manager.addSpawnPoint(at) end
    end
    manager.setAutoSpawn = function(on)
        auto = on == true
        hold()
    end
    manager.setAutoSpawnCallback = function(f)
        after_death = if raw_type(f) == "function" then f else nil
        hold()
    end
    -- A point by its number, the one given, or one of the points at random;
    -- with none, where the player is. In a thread, as FiveM's: playerSpawned
    -- and the callback come once the game shows the player there.
    manager.spawnPlayer = function(which, done)
        used = true
        local at
        if raw_type(which) == "table" then
            at = point(which)
            if not at then
                sixm_print("spawnmanager: a spawn needs x, y and z")
                return
            end
        elseif which ~= nil then
            at = points[tonumber(which) or -1]
            if not at then
                sixm_print(`spawnmanager: there is no spawn point {which}`)
                return
            end
        else
            local all = {}
            for _, p in next, points do table.insert(all, p) end
            at = if #all > 0 then all[math.random(#all)] else nil
        end
        asked += 1
        local mine = asked
        Citizen.CreateThread(function()
            if not place(at, mine) then
                sixm_print("spawnmanager: the player could not be spawned")
                return
            end
            local spawned = at or {}
            TriggerEvent("playerSpawned", spawned)
            if raw_type(done) == "function" then done(spawned) end
        end)
    end
    manager.forceRespawn = function() manager.spawnPlayer() end

    local call = host.call
    host.call = function(res, name, ...)
        local f = res == "spawnmanager" and manager[name]
        if f then return f(...) end
        return call(res, name, ...)
    end
    -- Once the resource has used spawnmanager: keep the hold it asked for,
    -- and run the callback when the player dies while it is set and spawning
    -- is on. Deaths are followed either way, so turning it on after a death
    -- doesn't count that death again.
    sixm_on("tick", function()
        if not used then return end
        hold()
        -- A sample the game couldn't give keeps the last one, so a failed
        -- read between two "dead" ones is no new death.
        local state = life()
        if state == nil then return end
        local dead = state == "dead"
        if dead and not was_dead and auto and after_death then spawn("spawnmanager", "", after_death) end
        was_dead = dead
    end)
end

-- Marks on entities: kept in this game only, other players don't see them yet.
local decor, marks = {}, {}
function DecorRegister(name, kind) decor[name] = kind end
function DecorIsRegisteredAsType(name, kind) return decor[name] == kind end
function DecorExistOn(e, name) return marks[e] ~= nil and marks[e][name] ~= nil end
function DecorRemove(e, name)
    if marks[e] then marks[e][name] = nil end
    return true
end
local function set_mark(e, name, v)
    if decor[name] == nil or not e or e == 0 then return false end
    marks[e] = marks[e] or {}
    marks[e][name] = v
    return true
end
DecorSetBool, DecorSetInt, DecorSetFloat = set_mark, set_mark, set_mark
local function get_mark(default)
    return function(e, name)
        local v = marks[e] and marks[e][name]
        return if v == nil then default else v
    end
end
DecorGetBool, DecorGetInt, DecorGetFloat = get_mark(false), get_mark(0), get_mark(0)

-- What FiveM scripts ask of the game that sixm does its own way. Each takes
-- FiveM's arguments and calls sixm's function for it; what sixm can't do is
-- left out, so the missing-function check still names it.
do
    local sixm_map, sixm_waypoint = map, waypoint

    -- Map parts (IPLs): sixm's map.load takes the same names.
    if sixm_map then
        function RequestIpl(name) sixm_map.load(tostring(name)) end
        function RemoveIpl(name) sixm_map.unload(tostring(name)) end
        function IsIplActive(name) return sixm_map.loaded(tostring(name)) == true end
        -- The waypoint on the map. FiveM's has no height: the map's own is used.
        function SetNewWaypoint(x, y) sixm_map.waypoint(tonumber(x) or 0, tonumber(y) or 0, 0) end
        function SetWaypointOff() sixm_map.waypoint() end
    end
    if sixm_waypoint then
        function IsWaypointActive() return sixm_waypoint() ~= nil end
    end

    if sixm_input then
        -- Controls: a GTA V control number stands for the key it has by default
        -- on a keyboard. A control on the mouse, or one sixm has no key for, is
        -- never pressed.
        local CONTROLS = {
            [0] = "v", [10] = "pageup", [11] = "pagedown", [18] = "enter", [19] = "lalt", [20] = "z", [21] = "shift",
            [22] = "space", [23] = "f", [26] = "c", [27] = "up", [29] = "b", [32] = "w", [33] = "s", [34] = "a", [35] = "d",
            [36] = "ctrl", [37] = "tab", [38] = "e", [44] = "q", [45] = "r", [46] = "e", [47] = "g", [48] = "z", [49] = "f",
            [51] = "e", [52] = "q", [56] = "f9", [57] = "f10", [58] = "g", [63] = "a", [64] = "d", [71] = "w", [72] = "s",
            [73] = "x", [74] = "h", [75] = "f", [81] = "period", [82] = "comma", [83] = "equals", [84] = "minus", [85] = "q",
            [86] = "e", [101] = "h", [104] = "h", [137] = "capital", [140] = "r", [157] = "1", [158] = "2", [159] = "6",
            [160] = "3", [161] = "7", [162] = "8", [163] = "9", [164] = "4", [165] = "5", [166] = "f5", [167] = "f6",
            [168] = "f7", [169] = "f8", [170] = "f3", [172] = "up", [173] = "down", [174] = "left", [175] = "right",
            [176] = "enter", [177] = "backspace", [178] = "delete", [179] = "space", [182] = "l", [183] = "g", [184] = "e",
            [187] = "down", [188] = "up", [189] = "left", [190] = "right", [191] = "enter", [194] = "backspace", [199] = "p",
            [200] = "escape", [201] = "enter", [202] = "backspace", [203] = "space", [204] = "tab", [205] = "q", [206] = "e",
            [207] = "pagedown", [208] = "pageup", [209] = "shift", [210] = "ctrl", [211] = "tab", [212] = "home", [213] = "home",
            [214] = "delete", [215] = "enter", [217] = "capital", [243] = "grave", [244] = "m", [245] = "t", [246] = "y",
            [249] = "n", [288] = "f1", [289] = "f2", [303] = "u", [311] = "k", [322] = "escape", [344] = "f11",
        }
        local function key(control)
            local name = CONTROLS[tonumber(control) or -1]
            return if name and sixm_input.has_key(name) then name else nil
        end
        -- Held now and at the frame before, for the keys scripts have asked about.
        local held, before = {}, {}
        sixm_on("tick", function()
            local busy = sixm_input.overlay_busy()
            for name in next, held do
                before[name] = held[name]
                held[name] = not busy and sixm_input.down(name)
            end
        end)
        local function down(control)
            local name = key(control)
            if not name then return false, nil end
            if held[name] == nil then held[name], before[name] = false, false end
            return not sixm_input.overlay_busy() and sixm_input.down(name), name
        end
        function IsControlPressed(_, control) return (down(control)) end
        function IsControlJustPressed(_, control)
            local name = key(control)
            return name ~= nil and not sixm_input.overlay_busy() and sixm_input.pressed(name)
        end
        function IsControlJustReleased(_, control)
            local _, name = down(control)
            return name ~= nil and before[name] == true and held[name] == false
        end
        function IsControlReleased(_, control) return not (down(control)) end
        function IsDisabledControlPressed(group, control) return IsControlPressed(group, control) end
        function IsDisabledControlJustPressed(group, control) return IsControlJustPressed(group, control) end
        function IsDisabledControlJustReleased(group, control) return IsControlJustReleased(group, control) end
        function IsDisabledControlReleased(group, control) return IsControlReleased(group, control) end
        function GetControlNormal(group, control) return if IsControlPressed(group, control) then 1.0 else 0.0 end
        function GetDisabledControlNormal(group, control) return GetControlNormal(group, control) end
        function GetControlUnboundNormal(group, control) return GetControlNormal(group, control) end
        function GetDisabledControlUnboundNormal(group, control) return GetControlNormal(group, control) end

        -- Turning a control off lasts a frame in FiveM, so scripts ask every
        -- frame: sixm's block is kept while they do and given back once they stop.
        -- Only the controls sixm can block; the rest stay on.
        local BLOCKS = { [22] = "jump", [23] = "enter", [24] = "attack", [25] = "aim", [140] = "punch", [141] = "punch",
            [142] = "punch", [257] = "attack", [263] = "punch", [264] = "punch", [37] = "wheel" }
        -- Each kind of block is its own claim (`input.block`'s third
        -- argument), so the per-frame blocks, the player-control lock and
        -- the script's own `input.block` calls never give back each other's.
        local FRAME, LOCK = "fivem frame", "fivem lock"
        local blocked, asked = {}, {}
        if sixm_input.block then
            -- `disable` false (a menu passing whether it is open) asks for
            -- nothing: a block it made goes a frame later as usual.
            function DisableControlAction(_, control, disable)
                if disable == false then return end
                local name = BLOCKS[tonumber(control) or -1]
                if not name then return end
                asked[name] = true
                -- Kept only once the host took it: a block refused for room
                -- is asked again on the next call.
                if not blocked[name] then
                    sixm_input.block(name, true, FRAME)
                    blocked[name] = true
                end
            end
            function EnableControlAction(_, control)
                local name = BLOCKS[tonumber(control) or -1]
                if name and blocked[name] then
                    blocked[name], asked[name] = nil, nil
                    sixm_input.block(name, false, FRAME)
                end
            end
            -- `SetPlayerControl(PlayerId(), false)`: walking, attacking,
            -- aiming, jumping and getting into cars stay blocked until it is
            -- given back with true, whatever the other blocks do.
            local LOCKED = { "INPUT_MOVE_UD", "INPUT_MOVE_LR", "INPUT_MOVE_UP_ONLY", "attack", "aim", "punch", "jump", "enter" }
            local locked, said_full = false, false
            -- All the claims or none: one the host refuses (its limit of
            -- blocks) gives back those this call took, and control stays on,
            -- so a later call tries again.
            local function lock()
                local took = {}
                for _, name in LOCKED do
                    local ok, why = pcall(sixm_input.block, name, true, LOCK)
                    if not ok then
                        for _, back in took do
                            pcall(sixm_input.block, back, false, LOCK)
                        end
                        if not said_full then
                            said_full = true
                            sixm_print(`SetPlayerControl: control stays on, {why}`)
                        end
                        return false
                    end
                    table.insert(took, name)
                end
                return true
            end
            function SetPlayerControl(player, on)
                if tonumber(player) ~= PlayerId() then return end
                local off = not (on == true or on == 1)
                if off == locked then return end
                if off then
                    locked = lock()
                    return
                end
                locked = false
                for _, name in LOCKED do
                    sixm_input.block(name, false, LOCK)
                end
            end
            function IsPlayerControlOn(player)
                return not (locked and tonumber(player) == PlayerId())
            end
            sixm_on("tick", function()
                for name in next, blocked do
                    if not asked[name] then
                        blocked[name] = nil
                        sixm_input.block(name, false, FRAME)
                    end
                end
                asked = {}
            end)
        end
    end
end

-- FiveM's `DrawMarker` draws one marker for one frame, and scripts call it
-- every frame they want it; sixm's `marker.set` keeps one. The n-th call of a
-- frame is marker "fivem:n", and the markers a frame did not draw again are
-- taken down at the next. sixm makes a changed marker anew, a few a frame:
-- so a marker that moves keeps its last place until its turn, at most
-- RESPEC a frame, the longest waiting first.
local sixm_marker = marker
if not SIDE_SERVER and raw_type(sixm_marker) == "table" and sixm_marker.set then
    -- The colours sixm's markers have, by their tone.
    local TONES = { red = { 255, 0, 0 }, blue = { 0, 0, 255 }, green = { 0, 255, 0 }, yellow = { 255, 255, 0 },
        white = { 255, 255, 255 } }
    -- FiveM's arrows and chevrons; the rest (cylinders, rings, circles) stand as a cylinder.
    local CHEVRONS = { [0] = true, [2] = true, [3] = true, [4] = true, [20] = true, [21] = true, [22] = true,
        [26] = true, [29] = true, [30] = true, [36] = true, [39] = true }
    -- sixm keeps 32 markers a resource, and makes 4 a frame for everyone.
    local MOST, RESPEC = 32, 2
    local FIELDS = { "x", "y", "z", "kind", "colour", "scale", "rx", "ry", "rz", "alpha" }
    -- This frame's draws, what sixm has for each place, and how long each
    -- has waited for a change to go out.
    local wanted, kept, waits, drawn, shown = {}, {}, {}, 0, 0
    -- The refusals already said, so a script asking every frame says each once.
    local said, says = {}, 0
    local function tone(r, g, b)
        local best, far = "red", math.huge
        for name, t in TONES do
            local d = (r - t[1]) ^ 2 + (g - t[2]) ^ 2 + (b - t[3]) ^ 2
            if d < far then best, far = name, d end
        end
        return best
    end
    local function num(v, default)
        v = tonumber(v)
        return if v and v == v and math.abs(v) < math.huge then v else default
    end
    local function same(a, b)
        for _, f in FIELDS do
            if a[f] ~= b[f] then return false end
        end
        return true
    end
    local function id(i) return `fivem:{i}` end
    local function put(i)
        local ok, why = pcall(sixm_marker.set, id(i), wanted[i])
        if ok then
            kept[i], waits[i] = wanted[i], nil
            return
        end
        -- Refused: nothing stands for this draw, not the one before it.
        if kept[i] then sixm_marker.clear(id(i)) end
        kept[i], waits[i] = nil, nil
        why = tostring(why)
        if not said[why] and says < 16 then
            said[why], says = true, says + 1
            sixm_print(`DrawMarker: {why}`)
        end
    end
    function DrawMarker(kind, x, y, z, _, _, _, rx, ry, rz, sx, sy, _, r, g, b, a)
        x, y, z = num(x), num(y), num(z)
        if not (x and y and z) or drawn >= MOST then return end
        drawn += 1
        wanted[drawn] = {
            x = x, y = y, z = z,
            kind = if CHEVRONS[num(kind, 1)] then "chevron" else "cylinder",
            colour = tone(num(r, 255), num(g, 0), num(b, 0)),
            scale = math.clamp(math.max(num(sx, 1), num(sy, 1)), 0.1, 10),
            rx = num(rx, 0) % 360, ry = num(ry, 0) % 360, rz = num(rz, 0) % 360,
            alpha = math.clamp(num(a, 255) / 255, 0, 1),
        }
        -- A new place stands at once; a change waits for its turn.
        if not kept[drawn] then put(drawn) end
    end
    DrawMarker_2 = DrawMarker
    sixm_on("tick", function()
        local late = {}
        for i = 1, drawn do
            if kept[i] and not same(kept[i], wanted[i]) then
                waits[i] = (waits[i] or 0) + 1
                table.insert(late, i)
            end
        end
        table.sort(late, function(p, q) return waits[p] > waits[q] or (waits[p] == waits[q] and p < q) end)
        for k = 1, math.min(RESPEC, #late) do put(late[k]) end
        for i = drawn + 1, shown do
            if kept[i] then sixm_marker.clear(id(i)) end
            wanted[i], kept[i], waits[i] = nil, nil, nil
        end
        shown, drawn = drawn, 0
    end)
end

-- The game's own functions, given by the host when it has them: plain
-- numbers in and out, made into FiveM's shapes here.
local game = host.game
if not game then return end
for name, f in game do
    if name:sub(1, 1) ~= "_" then host.env[name] = f end
end
for _, name in { "GetEntityCoords", "GetEntityVelocity", "GetEntityRotation", "GetOffsetFromEntityInWorldCoords",
        "GetOffsetFromEntityGivenWorldCoords", "GetEntityForwardVector",
        "GetGameplayCamCoord", "GetGameplayCamRot", "GetFinalRenderedCamCoord", "GetFinalRenderedCamRot" } do
    local f = game[name]
    if f then
        host.env[name] = function(...)
            local x, y, z = f(...)
            return vector3(x, y, z)
        end
    end
end
do
    local function entity_basis(e)
        local pos = if host.env.GetEntityCoords then host.env.GetEntityCoords(e) else vector3(0, 0, 0)
        local rot = if host.env.GetEntityRotation then host.env.GetEntityRotation(e, 2)
            elseif host.env.GetEntityHeading then vector3(0, 0, host.env.GetEntityHeading(e))
            else vector3(0, 0, 0)
        local rx, ry, rz = math.rad(rot.x), math.rad(rot.y), math.rad(rot.z)
        local cx, sx = math.cos(rx), math.sin(rx)
        local cy, sy = math.cos(ry), math.sin(ry)
        local cz, sz = math.cos(rz), math.sin(rz)
        local forward = vector3(-cx * sz, cx * cz, sx)
        local right = vector3(cy * cz - sx * sy * sz, cy * sz + sx * sy * cz, -cx * sy)
        local up = vector3(sy * cz + sx * cy * sz, sy * sz - sx * cy * cz, cx * cy)
        return forward, right, up, pos
    end
    if game.GetEntityMatrix then
        local f = game.GetEntityMatrix
        function GetEntityMatrix(e)
            local fx, fy, fz, rx, ry, rz, ux, uy, uz, px, py, pz = f(e)
            return vector3(fx, fy, fz), vector3(rx, ry, rz), vector3(ux, uy, uz), vector3(px, py, pz)
        end
    elseif game.GetEntityCoords then
        function GetEntityMatrix(e) return entity_basis(e) end
    end
    if not host.env.GetOffsetFromEntityGivenWorldCoords and game.GetEntityCoords then
        function GetOffsetFromEntityGivenWorldCoords(e, wx, wy, wz)
            local forward, right, up, pos = entity_basis(e)
            local d = vector3(wx, wy, wz) - pos
            return vector3(
                d.x * right.x + d.y * right.y + d.z * right.z,
                d.x * forward.x + d.y * forward.y + d.z * forward.z,
                d.x * up.x + d.y * up.y + d.z * up.z
            )
        end
    end
end
if game.IsEntityDead then
    -- The game's own dead-or-dying when the mod gives it; else dead.
    if not game.IsPedDeadOrDying then
        function IsPedDeadOrDying(ped) return game.IsEntityDead(ped) end
    end
    if game.PlayerPedId then
        function IsPlayerDead(player) return if player == PlayerId() then game.IsEntityDead(game.PlayerPedId()) else false end
    end
end
-- Whether a ped sits in a car, from the game's own vehicle read: FiveM's
-- other spellings of IsPedInAnyVehicle and GetVehiclePedIsIn.
if game.IsPedInAnyVehicle and game.GetVehiclePedIsIn then
    local function in_car(ped)
        local v = game.GetVehiclePedIsIn(ped, false)
        return if v and v ~= 0 then v else nil
    end
    function IsPedSittingInAnyVehicle(ped) return in_car(ped) ~= nil end
    function IsPedSittingInVehicle(ped, veh) return veh ~= nil and veh ~= 0 and in_car(ped) == veh end
    function IsPedInVehicle(ped, veh) return veh ~= nil and veh ~= 0 and in_car(ped) == veh end
    -- On foot: a ped that exists and sits in no car.
    function IsPedOnFoot(ped)
        if game.DoesEntityExist and game.DoesEntityExist(ped) ~= true then return false end
        return in_car(ped) == nil
    end
end
-- What kind of vehicle a ped sits in, from the model of the one the game
-- has them in.
if game.GetVehiclePedIsIn and game.GetEntityModel then
    local function vehicle_of(ped)
        local v = game.GetVehiclePedIsIn(ped, false)
        return if v and v ~= 0 then v else nil
    end
    local function in_kind(...)
        local tests = {}
        for _, name in { ... } do
            if game[name] then table.insert(tests, game[name]) end
        end
        if #tests == 0 then return nil end
        return function(ped)
            local v = vehicle_of(ped)
            if not v then return false end
            local model = game.GetEntityModel(v)
            for _, test in tests do
                if test(model) == true then return true end
            end
            return false
        end
    end
    IsPedInAnyHeli = in_kind("IsThisModelAHeli")
    IsPedInAnyPlane = in_kind("IsThisModelAPlane")
    IsPedInAnyBoat = in_kind("IsThisModelABoat", "IsThisModelAJetski")
    if game.GetVehicleClass then
        -- Motorcycles (8) and bicycles (13), as FiveM's classes number them.
        function IsPedOnAnyBike(ped)
            local v = vehicle_of(ped)
            if not v then return false end
            local class = game.GetVehicleClass(v)
            return class == 8 or class == 13
        end
    end
end
if game.GetPlayerPed and game.IsEntityDead then
    -- Playing: the player has a character, and it is alive.
    function IsPlayerPlaying(player)
        local ped = game.GetPlayerPed(player)
        return ped ~= nil and ped ~= 0 and game.IsEntityDead(ped) ~= true
    end
end
if game.GetModelDimensions then
    function GetModelDimensions(model)
        local a, b, c, x, y, z = game.GetModelDimensions(model)
        return vector3(a, b, c), vector3(x, y, z)
    end
end
if game.StartShapeTestRay and not game.StartShapeTestLosProbe then
    function StartShapeTestLosProbe(x1, y1, z1, x2, y2, z2, radius, mask, e)
        return game.StartShapeTestRay(x1, y1, z1, x2, y2, z2, radius, mask, e)
    end
end
if game.GetShapeTestResult then
    function GetShapeTestResult(ray)
        local state, hit, x, y, z, a, b, c, entity = game.GetShapeTestResult(ray)
        return state, hit, vector3(x, y, z), vector3(a, b, c), entity
    end
    function GetShapeTestResultIncludingMaterial(ray)
        local state, hit, pos, up, entity = GetShapeTestResult(ray)
        return state, hit, pos, up, 0, entity
    end
end
local POOLS = { CVehicle = "_vehicles", CPed = "_peds", CObject = "_objects" }
function GetGamePool(name)
    local f = POOLS[name] and game[POOLS[name]]
    return if f then f() else {}
end
local walks = {}
local function walk(pool)
    local function first()
        local list = GetGamePool(pool)
        local h = #walks + 1
        walks[h] = { list = list, at = 1 }
        return h, list[1] or 0
    end
    local function following(h)
        local w = walks[h]
        if not w then return false, 0 end
        w.at += 1
        local e = w.list[w.at]
        return e ~= nil, e or 0
    end
    return first, following, function(h) walks[h] = nil end
end
FindFirstVehicle, FindNextVehicle, EndFindVehicle = walk("CVehicle")
FindFirstPed, FindNextPed, EndFindPed = walk("CPed")
FindFirstObject, FindNextObject, EndFindObject = walk("CObject")

-- What FiveM scripts change on the player's own character, done with sixm's
-- functions. Another entity is left as it is, as on FiveM a script can't
-- move what its game doesn't own; it is said once in the console.
do
    local sixm_teleport, sixm_seat, sixm_weapon, sixm_ammo, sixm_health = teleport, seat, weapon, ammo, health
    local sixm_car = car
    local sixm_ped = if raw_type(ped) == "table" then ped else nil
    local own_player = PlayerId
    local player_ped, to_net = game.PlayerPedId, game.VehToNet
    local ped_in, in_seat = game.GetVehiclePedIsIn, game.GetPedInVehicleSeat
    local said = {}
    local function only_mine(what)
        if said[what] then return end
        said[what] = true
        sixm_print(`{what}: sixm does this for the player's own character only`)
    end
    local function mine(ped, what)
        if player_ped and ped ~= nil and ped ~= 0 and ped == player_ped() then return true end
        only_mine(what)
        return false
    end

    if sixm_teleport then
        -- At once, where it says, as FiveM puts an entity.
        local function put(what, ped, x, y, z)
            if mine(ped, what) then sixm_teleport.to(x, y, z, false, { exact = true }) end
        end
        function SetEntityCoords(ped, x, y, z) put("SetEntityCoords", ped, x, y, z) end
        function SetEntityCoordsNoOffset(ped, x, y, z) put("SetEntityCoordsNoOffset", ped, x, y, z) end
        function SetPedCoordsKeepVehicle(ped, x, y, z) put("SetPedCoordsKeepVehicle", ped, x, y, z) end
        -- A trip: the game loads the place first.
        function StartPlayerTeleport(_, x, y, z) sixm_teleport.to(x, y, z, false, { direct = true }) end
        function IsPlayerTeleportActive() return sixm_teleport.busy() == true end
    end
    if sixm_health then
        -- Back on their feet where it says, the way FiveM's spawn scripts bring a player back.
        function NetworkResurrectLocalPlayer(x, y, z)
            if sixm_health.revive(x, y, z) then return end
            if sixm_teleport then sixm_teleport.to(x, y, z, false, { exact = true }) end
        end
        function SetEntityHealth(ped, n)
            if mine(ped, "SetEntityHealth") then sixm_health.set(math.clamp(tonumber(n) or 0, 0, 100000)) end
        end
    end

    if sixm_ped then
        -- Held still, kept from harm and turned: sixm's own holds,
        -- given back when the resource stops.
        local function on(v) return v == true or v == 1 end
        if sixm_ped.set then
            function FreezeEntityPosition(ped, frozen)
                if mine(ped, "FreezeEntityPosition") then sixm_ped.set({ frozen = on(frozen) }) end
            end
            local invincible_own = false
            function SetEntityInvincible(ped, yes)
                local flag = on(yes)
                if mine(ped, "SetEntityInvincible") then
                    invincible_own = flag
                    sixm_ped.set({ invincible = flag })
                end
            end
            function SetPlayerInvincible(player, yes)
                if player == -1 or player == own_player() then
                    local flag = on(yes)
                    invincible_own = flag
                    sixm_ped.set({ invincible = flag })
                else
                    only_mine("SetPlayerInvincible")
                end
            end
            function GetPlayerInvincible(player)
                if game.GetPlayerInvincible then return game.GetPlayerInvincible(player) == true end
                return (player == -1 or player == own_player()) and invincible_own
            end
        end
        if sixm_ped.face then
            function SetEntityHeading(ped, heading)
                local h = tonumber(heading)
                if h and mine(ped, "SetEntityHeading") then sixm_ped.face(h % 360) end
            end
        end
    end

    -- Seats: only a car the server shares can be sat in this way. FiveM's -2
    -- is any free seat.
    if sixm_seat and to_net then
        local function sit(what, ped, car, seat)
            if not mine(ped, what) then return end
            local id = to_net(car)
            if not id or id == 0 then
                if not said[what .. " car"] then
                    said[what .. " car"] = true
                    sixm_print(`{what}: sixm seats a player only in a car the server shares (spawn_car on the server)`)
                end
                return
            end
            seat = tonumber(seat)
            sixm_seat.put(id, if seat == nil or seat < -1 then nil else seat)
        end
        function SetPedIntoVehicle(ped, car, seat) sit("SetPedIntoVehicle", ped, car, seat) end
        function TaskWarpPedIntoVehicle(ped, car, seat) sit("TaskWarpPedIntoVehicle", ped, car, seat) end
        function TaskEnterVehicle(ped, car, _, seat) sit("TaskEnterVehicle", ped, car, seat) end
        local function leave(what, ped) if mine(ped, what) then sixm_seat.leave() end end
        function TaskLeaveVehicle(ped) leave("TaskLeaveVehicle", ped) end
        function TaskLeaveAnyVehicle(ped) leave("TaskLeaveAnyVehicle", ped) end
    end

    -- The car the player is in, and the one they drive: sixm's car functions
    -- work on that car only. Another is said once in the console.
    local function in_car(veh, what)
        if veh ~= nil and veh ~= 0 and player_ped and ped_in and ped_in(player_ped(), false) == veh then return true end
        if what then
            local key = what .. " car"
            if not said[key] then
                said[key] = true
                sixm_print(`{what}: sixm does this for the car the player is in only`)
            end
        end
        return false
    end
    local function driving(veh, what)
        return in_car(veh, what) and in_seat ~= nil and in_seat(veh, -1) == player_ped()
    end
    if sixm_car and sixm_car.engine then
        -- On or off, held as FiveM's scripts expect: off stays off.
        function SetVehicleEngineOn(veh, on)
            if driving(veh, "SetVehicleEngineOn") then sixm_car.engine(on == true or on == 1) end
        end
    end
    if sixm_car and sixm_car.repair then
        function SetVehicleFixed(veh)
            if driving(veh, "SetVehicleFixed") then sixm_car.repair() end
        end
        function SetVehicleDeformationFixed(veh) SetVehicleFixed(veh) end
    end
    if sixm_car and sixm_car.health then
        -- 0 to 1000 as on FiveM; a car the player isn't in reads whole.
        function GetVehicleBodyHealth(veh)
            local h = if in_car(veh) then sixm_car.health() else nil
            return if h then h.body * 1000 else 1000.0
        end
    end

    -- Doors: FiveM numbers them front left, front right, rear left, rear
    -- right, hood, boot; sixm names them. The car you are in, or a shared
    -- car by its network ID; another is said once.
    if sixm_car and sixm_car.door then
        local DOOR = { [0] = "front_left", "front_right", "rear_left", "rear_right", "hood", "boot" }
        local function which(veh, what)
            if in_car(veh) then return true, nil end
            local id = if to_net and veh ~= nil and veh ~= 0 then to_net(veh) else 0
            if id and id > 0 then return true, id end
            in_car(veh, what)
            return false
        end
        local function door(what, veh, index, open)
            local name = DOOR[tonumber(index) or -1]
            if not name then return end
            local ok, id = which(veh, what)
            if ok then sixm_car.door(id, name, open) end
        end
        function SetVehicleDoorOpen(veh, index) door("SetVehicleDoorOpen", veh, index, true) end
        function SetVehicleDoorShut(veh, index) door("SetVehicleDoorShut", veh, index, false) end
        function SetVehicleDoorsShut(veh)
            for i = 0, 5 do door("SetVehicleDoorsShut", veh, i, false) end
        end
        if sixm_car.doors then
            -- 1.0 for a door the game reads open, else 0.0: sixm tells open
            -- from shut, not how far.
            function GetVehicleDoorAngleRatio(veh, index)
                local name = DOOR[tonumber(index) or -1]
                local ok, id = which(veh)
                local open = if name and ok then sixm_car.doors(id) else nil
                return if open and table.find(open, name) then 1.0 else 0.0
            end
        end
    end

    -- Lights: `car.lights` holds every part a call names and lets go of the
    -- rest, so a FiveM call, which sets one part, sends the parts this
    -- resource holds now (`car.lights_held`) with its own changed. Nothing
    -- is kept here: what is held ends as the host's hold does (released,
    -- taken, or the driver's seat left).
    if sixm_car and sixm_car.lights and sixm_car.lights_held then
        local function send(what, veh, part, value)
            if not driving(veh, what) then return end
            local parts = sixm_car.lights_held()
            parts[part] = value
            sixm_car.lights(parts)
        end
        -- FiveM's turn signal 0 is the right, 1 the left; both are hazards.
        local SIDES = { hazard = { left = true, right = true }, left = { left = true }, right = { right = true } }
        function SetVehicleIndicatorLights(veh, signal, on)
            if not driving(veh, "SetVehicleIndicatorLights") then return end
            local now = sixm_car.lights_held().indicators
            local sides = table.clone(SIDES[now] or {})
            sides[if tonumber(signal) == 1 then "left" else "right"] = on == true or on == 1
            local l, r = sides.left, sides.right
            send("SetVehicleIndicatorLights", veh, "indicators",
                if l and r then "hazard" elseif l then "left" elseif r then "right" else "off")
        end
        -- 0 the game's own, 1 off, 2 on.
        function SetVehicleLights(veh, state)
            local n = tonumber(state)
            send("SetVehicleLights", veh, "headlights", if n == 1 then false elseif n == 2 then true else nil)
        end
        function SetVehicleFullbeam(veh, on) send("SetVehicleFullbeam", veh, "high_beams", on == true or on == 1) end
        -- The emergency lights; the sound stays the driver's own button.
        function SetVehicleSiren(veh, on)
            send("SetVehicleSiren", veh, "siren", if on == true or on == 1 then 1 else 0)
        end
        -- `car.lights()` reads the car the player drives.
        local function now(veh)
            return if driving(veh) then sixm_car.lights() else nil
        end
        function IsVehicleSirenOn(veh)
            local l = now(veh)
            return l ~= nil and (l.siren or 0) > 0
        end
        -- `local ok, lightsOn, highbeamsOn = GetVehicleLightsState(veh)`
        function GetVehicleLightsState(veh)
            local l = now(veh)
            if not l then return false, false, false end
            return true, l.headlights == true, l.high_beams == true
        end
    end

    -- Weapons: sixm names one as hex text, FiveM as a number.
    local function hex(hash)
        hash = tonumber(hash)
        if not hash or hash % 1 ~= 0 then return nil end
        if hash < 0 then hash += 0x100000000 end
        return string.format("%08x", hash)
    end
    local function in_hand()
        local w = sixm_weapon and sixm_weapon.current()
        return if w then tonumber(w, 16) else nil
    end
    if sixm_weapon then
        function GetSelectedPedWeapon(ped)
            return if mine(ped, "GetSelectedPedWeapon") then in_hand() or 0 else 0
        end
        -- Bare hands, as `weapon.current` names them.
        local UNARMED = 0x5595784f
        -- `local ok, hash = GetCurrentPedWeapon(ped, true)`: ok is false
        -- for bare hands, as on FiveM.
        function GetCurrentPedWeapon(ped)
            local w = if mine(ped, "GetCurrentPedWeapon") then in_hand() else nil
            if not w then return false, UNARMED end
            return w ~= UNARMED, w
        end
        -- Anything but bare hands in them; FiveM's flags (melee, guns) are
        -- not told apart here.
        function IsPedArmed(ped)
            local w = if mine(ped, "IsPedArmed") then in_hand() else nil
            return w ~= nil and w ~= UNARMED
        end
        function RemoveWeaponFromPed(ped, hash)
            local w = hex(hash)
            if w and mine(ped, "RemoveWeaponFromPed") then sixm_weapon.remove(w) end
        end
    end
    -- Ammo is known for the weapon in the player's hands only, and only goes up.
    if sixm_ammo and sixm_weapon then
        local function holding(ped, hash, what)
            local w = in_hand()
            return mine(ped, what) and w ~= nil and hex(hash) == hex(w)
        end
        function GetAmmoInPedWeapon(ped, hash)
            if not holding(ped, hash, "GetAmmoInPedWeapon") then return 0 end
            return sixm_ammo.count() or 0
        end
        function SetPedAmmo(ped, hash, n)
            if holding(ped, hash, "SetPedAmmo") then sixm_ammo.fill(math.clamp(math.floor(tonumber(n) or 0), 0, 9999)) end
        end
        function AddAmmoToPed(ped, hash, n)
            if not holding(ped, hash, "AddAmmoToPed") then return end
            local have = sixm_ammo.count() or 0
            sixm_ammo.fill(math.clamp(math.floor(have + (tonumber(n) or 0)), 0, 9999))
        end
    end

    -- Animations on the player's own character, with sixm's anim: the clip
    -- loads by itself, so a dictionary is always ready. Asked about and
    -- stopped by its names, as sixm plays it: a clip still loading is not
    -- the one playing.
    local sixm_anim = anim
    if sixm_anim then
        function RequestAnimDict() end
        function RemoveAnimDict() end
        function HasAnimDictLoaded() return true end
        function DoesAnimDictExist(dict) return raw_type(dict) == "string" and dict ~= "" end
        -- FiveM's flag 1 loops; without it the clip plays once. A duration
        -- above 0 is the most it runs. Upper-body (16) and moving (32) clips
        -- take the whole body here: the player stands while it plays.
        function TaskPlayAnim(ped, dict, clip, _, _, duration, flag)
            if not mine(ped, "TaskPlayAnim") then return end
            local opts = { mode = if bit32.btest(math.floor(tonumber(flag) or 0), 1) then "loop" else "once" }
            local ms = math.floor(tonumber(duration) or -1)
            if ms > 0 then opts.duration = math.min(ms, 600000) end
            -- A name sixm can't take is a clip that doesn't play, as on FiveM.
            local ok, why = pcall(sixm_anim.play, tostring(dict), tostring(clip), opts)
            if not ok then sixm_print(`TaskPlayAnim: {why}`) end
        end
        local function blend_of(b) return math.clamp(tonumber(b) or 1, 0, 10) end
        function StopAnimTask(ped, dict, clip, blend)
            if not mine(ped, "StopAnimTask") then return end
            if sixm_anim.is then
                sixm_anim.stop(blend_of(blend), tostring(dict), tostring(clip))
            end
        end
        function ClearPedTasks(ped) if mine(ped, "ClearPedTasks") then sixm_anim.stop(1) end end
        function ClearPedSecondaryTask(ped) if mine(ped, "ClearPedSecondaryTask") then sixm_anim.stop(1) end end
        function ClearPedTasksImmediately(ped) if mine(ped, "ClearPedTasksImmediately") then sixm_anim.stop(0) end end
        function IsEntityPlayingAnim(ped, dict, clip)
            if not mine(ped, "IsEntityPlayingAnim") or not sixm_anim.is then return false end
            return sixm_anim.is(tostring(dict), tostring(clip)) == "playing"
        end
    end

    -- The screen fading to black and back, with sixm's own cover, answered
    -- from the cover as it is drawn: one that could not be drawn, or that
    -- lifted by itself, is not black.
    local sixm_screen = screen
    if sixm_screen and sixm_screen.fade and sixm_screen.faded then
        local said = false
        local function to(level, ms)
            ms = math.clamp(math.floor(tonumber(ms) or 0), 0, 10000)
            if not sixm_screen.fade(level, ms) and level > 0 and not said then
                said = true
                sixm_print("DoScreenFadeOut: this game can't draw the cover now, the screen stays as it is")
            end
        end
        function DoScreenFadeOut(ms) to(1, ms) end
        function DoScreenFadeIn(ms) to(0, ms) end
        function IsScreenFadedOut() local a = sixm_screen.faded() return a >= 1 end
        function IsScreenFadedIn() local a = sixm_screen.faded() return a <= 0 end
        function IsScreenFadingOut() local a, going = sixm_screen.faded() return a < 1 and going > a end
        function IsScreenFadingIn() local a, going = sixm_screen.faded() return a > 0 and going < a end
    end

    -- Screen effects by name (`screen.effect` hashes it; one it doesn't take
    -- changes nothing and isn't counted as running). A timed one that doesn't
    -- loop stops after `ms`, unless it was started, stopped or started again
    -- meanwhile: each start has its own number, never used again.
    if sixm_screen and sixm_screen.effect and sixm_screen.effect_stop then
        -- Kept by the name as the host hashes it (case doesn't count), so
        -- "Rampage" and "rampage" are the one effect here as on the screen.
        -- A timed effect keeps its end time with it, and one frame handler
        -- ends those that are due: no timer each, so a start again, a stop
        -- or stopping them all replaces or drops that end with the effect,
        -- and nothing runs out of timers.
        local runs = {}
        local function key(name) return if raw_type(name) == "string" then string.lower(name) else nil end
        local function play(name, ms, looped)
            if raw_type(name) ~= "string" or name == "" then return end
            if sixm_screen.effect(name) == false then return end
            ms = tonumber(ms) or 0
            local timed = ms > 0 and not (looped == true or looped == 1)
            runs[key(name)] = { name = name, ends = if timed then GetGameTimer() + ms else nil }
        end
        sixm_on("tick", function()
            if next(runs) == nil then return end
            local now = GetGameTimer()
            for k, run in next, runs do
                if run.ends and now >= run.ends then
                    runs[k] = nil
                    sixm_screen.effect_stop(run.name)
                end
            end
        end)
        local function stop(name)
            if raw_type(name) ~= "string" then return end
            runs[key(name)] = nil
            sixm_screen.effect_stop(name)
        end
        local function stop_all()
            table.clear(runs)
            sixm_screen.effect_stop()
        end
        function StartScreenEffect(name, ms, looped) play(name, ms, looped) end
        function AnimpostfxPlay(name, ms, looped) play(name, ms, looped) end
        function StopScreenEffect(name) stop(name) end
        function AnimpostfxStop(name) stop(name) end
        function StopAllScreenEffects() stop_all() end
        function AnimpostfxStopAll() stop_all() end
        function AnimpostfxIsRunning(name)
            local k = key(name)
            return k ~= nil and runs[k] ~= nil
        end
    end
    -- The colour filter by name (`screen.filter`; one it doesn't take changes
    -- nothing, and the filter before it stays the one strength applies to).
    if sixm_screen and sixm_screen.filter then
        local current, strength = nil, 1
        function SetTimecycleModifier(name)
            if raw_type(name) ~= "string" or name == "" then return end
            if sixm_screen.filter(name, { strength = 1 }) ~= false then current, strength = name, 1 end
        end
        function SetTimecycleModifierStrength(s)
            local want = math.clamp(tonumber(s) or 1, 0, 1)
            if not current then
                strength = want
                return
            end
            if sixm_screen.filter(current, { strength = want }) ~= false then strength = want end
        end
        function ClearTimecycleModifier()
            current = nil
            sixm_screen.filter(nil)
        end
    end

    -- The player's own wanted level, with sixm's wanted.
    local sixm_wanted = wanted
    if sixm_wanted then
        local function me(player) return tonumber(player) == PlayerId() end
        function GetPlayerWantedLevel(player) return if me(player) then sixm_wanted.get() or 0 else 0 end
        function SetPlayerWantedLevel(player, level)
            if me(player) then sixm_wanted.set(math.clamp(math.floor(tonumber(level) or 0), 0, 6)) end
        end
        SetPlayerWantedLevelNoDrop = SetPlayerWantedLevel
        -- sixm sets it at once.
        function SetPlayerWantedLevelNow() end
        function ClearPlayerWantedLevel(player) if me(player) then sixm_wanted.clear() end end
        function SetMaxWantedLevel(level) sixm_wanted.set_max(math.clamp(math.floor(tonumber(level) or 6), 0, 6)) end
    end

    -- The game's loading screen is sixm's to close: nothing to do.
    function ShutdownLoadingScreen() end
    function ShutdownLoadingScreenNui() end

    -- The waypoint as FiveM's scripts find it: the first blip of sprite 8.
    local WAYPOINT = 0x7ffffff8
    local sixm_waypoint, blip_exists, remove_blip = waypoint, game.DoesBlipExist, game.RemoveBlip
    if sixm_waypoint then
        function GetFirstBlipInfoId(sprite)
            return if tonumber(sprite) == 8 and sixm_waypoint() ~= nil then WAYPOINT else 0
        end
        -- Only the waypoint's place is known: another blip that exists is an
        -- error, not the origin. One that doesn't is the zero vector, as in FiveM.
        function GetBlipInfoIdCoord(blip)
            if blip ~= WAYPOINT then
                if blip_exists and blip_exists(blip) then
                    error("GetBlipInfoIdCoord: sixm knows the place of the waypoint's blip only", 2)
                end
                return vector3(0, 0, 0)
            end
            local x, y, z = sixm_waypoint()
            return vector3(x or 0, y or 0, z or 0)
        end
        function DoesBlipExist(blip)
            if blip == WAYPOINT then return sixm_waypoint() ~= nil end
            return blip_exists ~= nil and blip_exists(blip)
        end
        if remove_blip then
            function RemoveBlip(blip)
                if blip == WAYPOINT then
                    if SetWaypointOff then SetWaypointOff() end
                    return
                end
                return remove_blip(blip)
            end
        end
    end
    -- The set-up scripts give a blip after AddBlipForCoord. sixm's blips have
    -- no name, display mode, category, flashing or short range: these change
    -- nothing, so the script goes on.
    function BeginTextCommandSetBlipName() begin_note() end
    function EndTextCommandSetBlipName() begin_note() end
    function SetBlipDisplay() end
    function SetBlipAsShortRange() end
    function SetBlipCategory() end
    function SetBlipHighDetail() end
    function SetBlipFlashes() end
    function SetBlipRouteColour() end
    -- Where this resource put its blips: their place reads back, and a
    -- route to one is the waypoint there.
    local add_blip = game.AddBlipForCoord
    local sixm_wp = if map and map.waypoint_release and map.route then map.route else nil
    local wp_release = if sixm_wp then map.waypoint_release else nil
    if add_blip then
        -- The routed blip, and the number `map.waypoint` gave its waypoint.
        local places, routed, route_token = {}, nil, nil
        function AddBlipForCoord(x, y, z)
            local b = add_blip(x, y, z)
            if b and b ~= 0 then places[b] = { tonumber(x) or 0, tonumber(y) or 0, tonumber(z) or 0 } end
            return b
        end
        local coord = GetBlipInfoIdCoord
        function GetBlipInfoIdCoord(blip)
            local at = places[blip]
            if at then return vector3(at[1], at[2], at[3]) end
            if coord then return coord(blip) end
            return vector3(0, 0, 0)
        end
        -- A route's waypoint is taken off again only while it is still the
        -- one this route set (`map.waypoint_release` with the number its
        -- `map.waypoint` gave): never one the player, another resource or
        -- this resource's own `map.waypoint` set since.
        if sixm_wp then
            function SetBlipRoute(blip, on)
                local at = places[blip]
                if not at then return end
                if on == true or on == 1 then
                    local ok, token = sixm_wp(at[1], at[2], at[3])
                    if ok then routed, route_token = blip, token end
                elseif routed == blip then
                    routed = nil
                    wp_release(route_token)
                end
            end
        end
        local remove = RemoveBlip
        if remove then
            function RemoveBlip(blip)
                if places[blip] then
                    places[blip] = nil
                    if routed == blip then
                        routed = nil
                        wp_release(route_token)
                    end
                end
                return remove(blip)
            end
        end
    end
end
