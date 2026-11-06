-- Служебный AIParam: значения и операции ext_AIParamGet/Set/Cmp оригинала.
local function unwrap(v)
    if type(v)=='userdata' and v.internalTag==1000 then return __AIValue(v) end
    if type(v) == 'table' and getmetatable(v) == __AIParamMeta then return rawget(v,1) end
    return v
end
local function number(v, integer)
    if v == nil then return integer and -1 or 0 end
    if type(v) == 'userdata' then return __AINumber(v, integer) end
    if type(v) == 'string' then
        local s = integer and string.match(v, '^%s*([+-]?%d+)') or string.match(v, '^%s*([+-]?[%d%.]+[eE]?[+-]?%d*)')
        v = tonumber(s) or 0
    end
    v = tonumber(v) or 0
    return integer and (v >= 0 and math.floor(v) or math.ceil(v)) or v
end
local function as_string(v)
    if v == nil then return '' end
    if type(v) == 'number' then return string.format('%.3f',v) end
    if type(v) == 'userdata' and v.internalTag == 1001 then return string.format('%.3f %.3f %.3f',v.x,v.y,v.z) end
    if type(v) == 'userdata' and v.internalTag == 1003 then return string.format('%.3f %.3f %.3f %.3f',v.x,v.y,v.z,v.w) end
    if type(v) == 'table' then
        local a = {}; for _,n in pairs(v) do if type(n)=='number' then a[#a+1]=tostring(n) end end
        return table.concat(a,' ')
    end
    return tostring(v)
end
local function equal(a,b)
    if type(a) ~= type(b) then return as_string(a)==as_string(b) end
    if type(a)=='number' then return math.abs(a-b)<0.0001 end
    if type(a)=='userdata' and a.internalTag==b.internalTag then
        return math.abs(a.x-b.x)<0.0001 and math.abs(a.y-b.y)<0.0001 and math.abs(a.z-b.z)<0.0001
            and (a.internalTag~=1003 or math.abs(a.w-b.w)<0.0001)
    end
    if type(a)=='table' then
        local i=0; for k,v in pairs(a) do if b[k]~=v then return false end; i=i+1 end
        local j=0; for _ in pairs(b) do j=j+1 end; return i==j
    end
    return a==b
end
local function less(a,b)
    if a==nil then return b~=nil end
    if type(a)=='string' then return a<as_string(b) end
    if type(a)=='userdata' and a.internalTag==1001 then return a:length()<__AIVector(b):length() end
    if type(a)=='table' then
        local av,bv={},{}; for _,v in pairs(a) do av[#av+1]=v end
        for _,v in pairs(type(b)=='table' and b or {}) do bv[#bv+1]=v end
        if #av~=#bv then return #av<#bv end
        for i=1,#av do if av[i]>=bv[i] then return false end end
        return true
    end
    return number(a,false)<number(b,false)
end
__AIParamMeta = {
    __index = function(p,k)
        local v=rawget(p,1)
        if k=='internalTag' then return 1000 end
        if k=='AsInt' or k=='AsID' then return number(v,true) end
        if k=='AsFloat' then return number(v,false) end
        if k=='AsString' then return as_string(v) end
        if k=='AsVector' then return __AIVector(v) end
        if k=='AsRange' then return __AIRange(v) end
        if k=='AsNumList' then
            local out,i={},0
            if type(v)=='table' then for _,n in pairs(v) do if type(n)=='number' then out[i]=number(n,true); i=i+1 end end
            elseif type(v)=='string' then for n in string.gmatch(v,'[^(), ;\t]+') do out[i]=number(n,true); i=i+1 end end
            return out
        end
        if k=='Cmp' then return function(a,b)
            a,b=unwrap(a),unwrap(b)
            local result=-2
            if less(a,b) then result=-1 end
            if less(b,a) then result=1 end
            if equal(a,b) then result=0 end
            return result
        end end
        return 0
    end,
    __newindex = function(p,k,v)
        if k=='AsInt' or k=='AsID' or k=='AsFloat' or k=='AsString' or k=='AsVector' or k=='AsRange' or k=='AsNumList' then rawset(p,1,unwrap(v)) end
    end,
    __eq = function(a,b) return equal(unwrap(a),unwrap(b)) end,
    __lt = function(a,b) return less(unwrap(a),unwrap(b)) end,
    -- ext_AIParamLe в поставленном движке вызывает operator>, а не <=.
    __le = function(a,b) return less(unwrap(b),unwrap(a)) end,
}
function __AIParam(v) return __AICreate(unwrap(v)) end
