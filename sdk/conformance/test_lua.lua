-- Conformance tests for wprs/sdk/lua/wprs.lua host.get_post_meta_batch

local script_dir = debug.getinfo(1, "S").source:match("^@(.+)/[^/]+$") or "."
package.path = script_dir .. "/../lua/?.lua;" .. package.path

local wprs = require("wprs")

local function load_file(path)
  local fh, err = io.open(path, "rb")
  assert(fh, "failed to open " .. path .. ": " .. tostring(err))
  local content = fh:read("*a")
  fh:close()
  return content
end

local function deep_equal(a, b)
  if type(a) ~= type(b) then return false end
  if type(a) ~= "table" then return a == b end
  for k, v in pairs(a) do
    if not deep_equal(v, b[k]) then return false end
  end
  for k, v in pairs(b) do
    if not deep_equal(v, a[k]) then return false end
  end
  return true
end

local fixture = wprs.json_decode(load_file(script_dir .. "/post_meta_batch_cases.json"))

local real_io_open = io.open
local calls = {}
local raw_calls = {}
local next_response = { ok = true, data = wprs.object({}) }

io.open = function(path, mode)
  if path == "/wprs/host_call" then
    local buf = ""
    return {
      write = function(_, data) buf = buf .. data end,
      flush = function() end,
      read = function()
        raw_calls[#raw_calls + 1] = buf
        calls[#calls + 1] = wprs.json_decode(buf)
        return wprs.json_encode(next_response)
      end,
      close = function() end,
    }
  end
  return real_io_open(path, mode)
end

for _, tc in ipairs(fixture.cases) do
  calls = {}
  raw_calls = {}
  next_response = { ok = true, data = tc.host_data }
  local res = wprs.host.get_post_meta_batch(tc.post_ids, tc.keys)
  assert(#calls == 1, tc.name .. ": expected 1 host call")
  assert(calls[1].op == "get_post_meta_batch", tc.name .. ": op mismatch")
  assert(deep_equal(calls[1].post_ids, tc.post_ids), tc.name .. ": post_ids mismatch")
  assert(deep_equal(calls[1].keys, tc.keys), tc.name .. ": keys mismatch")
  -- Ensure empty lists encoded as JSON [] (not {})
  if #tc.post_ids == 0 then
    assert(raw_calls[1]:find('"post_ids":%[%s*%]'), tc.name .. ": empty post_ids must serialize as []")
  end
  if #tc.keys == 0 then
    assert(raw_calls[1]:find('"keys":%[%s*%]'), tc.name .. ": empty keys must serialize as []")
  end
  assert(deep_equal(res, tc.host_data), tc.name .. ": decoded result mismatch")
end

-- Omitted (nil) keys sends [] and does not mutate caller table metatable
local caller_ids = { 10 }
calls = {}
raw_calls = {}
next_response = { ok = true, data = { ["10"] = { _a = "1" } } }
local res_default = wprs.host.get_post_meta_batch(caller_ids)
assert(getmetatable(caller_ids) == nil, "caller post_ids table metatable should not be mutated")
assert(raw_calls[1]:find('"keys":%[%s*%]'), "nil keys must serialize as []")
assert(deep_equal(res_default, { ["10"] = { _a = "1" } }))

-- Null data normalizes to empty table
calls = {}
next_response = { ok = true, data = wprs.null }
local res_null = wprs.host.get_post_meta_batch(fixture.null_data_case.post_ids, fixture.null_data_case.keys)
assert(type(res_null) == "table" and next(res_null) == nil, "null data should normalize to {}")

-- Host error propagates as Lua error
calls = {}
next_response = { ok = false, error = fixture.error_case.error }
local ok, err = pcall(wprs.host.get_post_meta_batch, fixture.error_case.post_ids, fixture.error_case.keys)
assert(not ok, "expected Lua error on host error")
assert(tostring(err):find(fixture.error_case.error, 1, true), "unexpected error: " .. tostring(err))

io.open = real_io_open
print(string.format("lua conformance: PASS (%d checks)", #fixture.cases + 3))
