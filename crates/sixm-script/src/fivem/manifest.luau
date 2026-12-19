-- Reads a FiveM resource's manifest: every name is a word that takes a value
-- (or a list of them), kept in order under its singular.
local env, builtins, out = ...
local function singular(key)
    return if key == "dependencies" then "dependency" else (key:gsub("s$", ""))
end
local function add(key, v)
    if type(v) == "table" then
        for _, x in ipairs(v) do add(key, x) end
    elseif v ~= nil then
        table.insert(out, { singular(key), tostring(v) })
    end
end
setmetatable(env, {
    __index = function(_, key)
        local b = builtins[key]
        if b ~= nil then return b end
        return function(v)
            add(key, v)
            return function(extra) add(key .. "_extra", extra) end
        end
    end,
})
