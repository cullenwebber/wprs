-- WPRS Guest SDK for Lua 5.4+ running inside sandboxed WASI (`lua.wasm`).
--
-- 100% pure Lua (zero C extensions required) with built-in RFC 8259 JSON codec.
-- Communicates strictly through the in-memory `/wprs/` virtual mount:
--   - `/wprs/request`   (read-only): incoming JSON manifest/dispatch request
--   - `/wprs/response`  (write-only): outgoing JSON response (isolated from print/stdout)
--   - `/wprs/host_call` (read-write RPC): permission-checked `wprs_v1::host_call`

local M = {}
M.ABI_VERSION = 1

-- Sentinel for JSON `null` and explicit empty arrays/objects.
local NULL = setmetatable({}, { __tostring = function() return "null" end })
local ARRAY_MT = { __wprs_array = true }
local OBJECT_MT = { __wprs_object = true }

M.null = NULL

function M.array(t)
  return setmetatable(t or {}, ARRAY_MT)
end

function M.object(t)
  return setmetatable(t or {}, OBJECT_MT)
end

-- =========================================================================
-- Minimal RFC 8259 JSON Encoder / Decoder
-- =========================================================================

local ESCAPE_MAP = {
  ['"'] = '\\"',
  ['\\'] = '\\\\',
  ['\b'] = '\\b',
  ['\f'] = '\\f',
  ['\n'] = '\\n',
  ['\r'] = '\\r',
  ['\t'] = '\\t',
}

local function encode_string(s)
  return '"' .. s:gsub('[%z\1-\31\\"]', function(c)
    return ESCAPE_MAP[c] or string.format('\\u%04x', string.byte(c))
  end) .. '"'
end

local function is_array_table(t)
  local mt = getmetatable(t)
  if mt == ARRAY_MT then return true end
  if mt == OBJECT_MT then return false end
  local count = 0
  local max_i = 0
  for k, _ in pairs(t) do
    if type(k) ~= "number" or k <= 0 or math.floor(k) ~= k then
      return false
    end
    count = count + 1
    if k > max_i then max_i = k end
  end
  return count > 0 and count == max_i
end

local function json_encode(val)
  if val == nil or val == NULL then
    return "null"
  end
  local tv = type(val)
  if tv == "boolean" then
    return val and "true" or "false"
  elseif tv == "number" then
    if val ~= val or val == math.huge or val == -math.huge then
      return "null"
    end
    if math.type and math.type(val) == "integer" then
      return string.format("%d", val)
    end
    return tostring(val)
  elseif tv == "string" then
    return encode_string(val)
  elseif tv == "table" then
    if is_array_table(val) then
      local parts = {}
      for i = 1, #val do
        parts[i] = json_encode(val[i])
      end
      return "[" .. table.concat(parts, ",") .. "]"
    else
      local parts = {}
      for k, v in pairs(val) do
        parts[#parts + 1] = encode_string(tostring(k)) .. ":" .. json_encode(v)
      end
      return "{" .. table.concat(parts, ",") .. "}"
    end
  end
  return encode_string(tostring(val))
end

local function utf8_from_codepoint(cp)
  if utf8 and utf8.char then
    return utf8.char(cp)
  end
  if cp < 0x80 then
    return string.char(cp)
  elseif cp < 0x800 then
    return string.char(0xC0 + math.floor(cp / 0x40), 0x80 + (cp % 0x40))
  elseif cp < 0x10000 then
    return string.char(
      0xE0 + math.floor(cp / 0x1000),
      0x80 + (math.floor(cp / 0x40) % 0x40),
      0x80 + (cp % 0x40)
    )
  else
    return string.char(
      0xF0 + math.floor(cp / 0x40000),
      0x80 + (math.floor(cp / 0x1000) % 0x40),
      0x80 + (math.floor(cp / 0x40) % 0x40),
      0x80 + (cp % 0x40)
    )
  end
end

local function json_decode(src)
  local pos = 1
  local len = #src

  local function skip_ws()
    while pos <= len do
      local b = string.byte(src, pos)
      if b == 32 or b == 9 or b == 10 or b == 13 then
        pos = pos + 1
      else
        break
      end
    end
  end

  local parse_value

  local function parse_string()
    pos = pos + 1 -- skip opening quote
    local out = {}
    while pos <= len do
      local stop = string.find(src, '["\\]', pos)
      if not stop then
        error("unterminated JSON string")
      end
      if stop > pos then
        out[#out + 1] = string.sub(src, pos, stop - 1)
      end
      local c = string.sub(src, stop, stop)
      pos = stop + 1
      if c == '"' then
        return table.concat(out)
      end
      local esc = string.sub(src, pos, pos)
      pos = pos + 1
      if esc == '"' or esc == '\\' or esc == '/' then
        out[#out + 1] = esc
      elseif esc == 'b' then out[#out + 1] = '\b'
      elseif esc == 'f' then out[#out + 1] = '\f'
      elseif esc == 'n' then out[#out + 1] = '\n'
      elseif esc == 'r' then out[#out + 1] = '\r'
      elseif esc == 't' then out[#out + 1] = '\t'
      elseif esc == 'u' then
        local hex = string.sub(src, pos, pos + 3)
        pos = pos + 4
        local cp = tonumber(hex, 16) or 0
        if cp >= 0xD800 and cp <= 0xDBFF and string.sub(src, pos, pos + 1) == '\\u' then
          local low = tonumber(string.sub(src, pos + 2, pos + 5), 16)
          if low and low >= 0xDC00 and low <= 0xDFFF then
            pos = pos + 6
            cp = 0x10000 + ((cp - 0xD800) * 1024) + (low - 0xDC00)
          end
        end
        out[#out + 1] = utf8_from_codepoint(cp)
      else
        out[#out + 1] = esc
      end
    end
    error("unterminated JSON string")
  end

  local function parse_array()
    pos = pos + 1
    local arr = M.array({})
    skip_ws()
    if string.sub(src, pos, pos) == ']' then
      pos = pos + 1
      return arr
    end
    while true do
      arr[#arr + 1] = parse_value()
      skip_ws()
      local ch = string.sub(src, pos, pos)
      if ch == ']' then
        pos = pos + 1
        return arr
      elseif ch == ',' then
        pos = pos + 1
      else
        error("expected ',' or ']' at position " .. pos)
      end
    end
  end

  local function parse_object()
    pos = pos + 1
    local obj = M.object({})
    skip_ws()
    if string.sub(src, pos, pos) == '}' then
      pos = pos + 1
      return obj
    end
    while true do
      skip_ws()
      if string.sub(src, pos, pos) ~= '"' then
        error("expected object key string at position " .. pos)
      end
      local key = parse_string()
      skip_ws()
      if string.sub(src, pos, pos) ~= ':' then
        error("expected ':' at position " .. pos)
      end
      pos = pos + 1
      local v = parse_value()
      if v ~= NULL then
        obj[key] = v
      end
      skip_ws()
      local ch = string.sub(src, pos, pos)
      if ch == '}' then
        pos = pos + 1
        return obj
      elseif ch == ',' then
        pos = pos + 1
      else
        error("expected ',' or '}' at position " .. pos)
      end
    end
  end

  local function parse_number()
    local s, e = string.find(src, "^%-?%d+%.?%d*[eE]?[%+%-]?%d*", pos)
    if not s then error("invalid JSON number at position " .. pos) end
    local num = tonumber(string.sub(src, s, e))
    if not num then error("invalid JSON number at position " .. pos) end
    pos = e + 1
    return num
  end

  parse_value = function()
    skip_ws()
    if pos > len then error("unexpected end of JSON") end
    local ch = string.sub(src, pos, pos)
    if ch == '{' then return parse_object()
    elseif ch == '[' then return parse_array()
    elseif ch == '"' then return parse_string()
    elseif string.sub(src, pos, pos + 3) == "true" then pos = pos + 4; return true
    elseif string.sub(src, pos, pos + 4) == "false" then pos = pos + 5; return false
    elseif string.sub(src, pos, pos + 3) == "null" then pos = pos + 4; return NULL
    else return parse_number()
    end
  end

  local val = parse_value()
  return val
end

M.json_encode = json_encode
M.json_decode = json_decode

-- =========================================================================
-- Host Call RPC Bridge (`/wprs/host_call`)
-- =========================================================================

local host = {}

function host.call(payload)
  local fh, err = io.open("/wprs/host_call", "r+b")
  if not fh then
    error("failed to open /wprs/host_call: " .. tostring(err))
  end
  fh:write(json_encode(payload))
  fh:flush()
  local raw = fh:read("*a")
  fh:close()
  if not raw or raw == "" then
    error("empty response from /wprs/host_call")
  end
  local resp = json_decode(raw)
  if type(resp) ~= "table" then
    error("invalid JSON from /wprs/host_call")
  end
  if not resp.ok then
    error(tostring(resp.error or "wprs host_call failed"))
  end
  if resp.data == NULL then
    return nil
  end
  return resp.data
end

function host.log(level, message)
  return host.call({ op = "log", level = tostring(level), message = tostring(message) })
end

function host.site_url()
  return tostring(host.call({ op = "site_url" }) or "")
end

function host.do_action(hook, ...)
  return host.call({ op = "do_action", hook = tostring(hook), args = M.array({ ... }) })
end

function host.apply_filters(hook, value, ...)
  return host.call({
    op = "apply_filters",
    hook = tostring(hook),
    value = value,
    args = M.array({ ... }),
  })
end

function host.get_option(name)
  return host.call({ op = "get_option", name = tostring(name) })
end

function host.update_option(name, value)
  return host.call({ op = "update_option", name = tostring(name), value = tostring(value) })
end

function host.delete_option(name)
  return host.call({ op = "delete_option", name = tostring(name) })
end

function host.db_query(sql, params)
  return host.call({ op = "db_query", sql = tostring(sql), params = M.array(params or {}) })
end

function host.db_execute(sql, params)
  return host.call({ op = "db_execute", sql = tostring(sql), params = M.array(params or {}) })
end

function host.get_post(id)
  return host.call({ op = "get_post", id = id })
end

function host.query_posts(args)
  return host.call({ op = "query_posts", args = args or M.object({}) })
end

function host.get_post_meta_batch(post_ids, keys)
  local ids = {}
  if type(post_ids) == "table" then
    for i = 1, #post_ids do
      local n = tonumber(post_ids[i])
      if not n then
        error("post_ids[" .. tostring(i) .. "] must be an integer")
      end
      ids[i] = math.floor(n)
    end
  end
  local key_list = {}
  if type(keys) == "table" then
    for i = 1, #keys do
      key_list[i] = tostring(keys[i])
    end
  end
  local data = host.call({
    op = "get_post_meta_batch",
    post_ids = M.array(ids),
    keys = M.array(key_list),
  })
  if type(data) ~= "table" then
    return M.object({})
  end
  return data
end

function host.render_view(template, context)
  return tostring(host.call({
    op = "render_view",
    template = tostring(template),
    context = context or M.object({}),
  }) or "")
end

function host.sse_emit(event, data)
  local payload = { op = "sse_emit", data = tostring(data) }
  if event then payload.event = tostring(event) end
  return host.call(payload)
end

function host.scf_get_field(post_id, name)
  return host.call({ op = "scf_get_field", post_id = post_id, name = tostring(name) })
end

function host.commerce_get_product(id)
  return host.call({ op = "commerce_get_product", id = id })
end

function host.http_request(method, url, headers, body)
  return host.call({
    op = "http_request",
    method = tostring(method),
    url = tostring(url),
    headers = headers or M.object({}),
    body = body == nil and NULL or body,
  })
end

M.host = host

-- =========================================================================
-- Response Helpers & App Builder
-- =========================================================================

function M.rest_json(status, body, headers)
  local out = { status = status, body = body }
  if headers then out.headers = headers end
  return out
end

function M.admin_html(title, html)
  return { title = tostring(title), html = tostring(html) }
end

function M.theme_html(html, status, headers)
  return { status = status or 200, html = tostring(html), headers = headers or M.object({}) }
end

local App = {}
App.__index = App

local function new_app(kind, slug, name, version)
  return setmetatable({
    _next_id = 0,
    _handlers = {},
    _manifest = {
      abi_version = M.ABI_VERSION,
      kind = kind,
      slug = slug,
      name = name,
      version = version,
      actions = M.array({}),
      filters = M.array({}),
      rest_routes = M.array({}),
      ajax_actions = M.array({}),
      admin_pages = M.array({}),
      shortcodes = M.array({}),
      cron_tasks = M.array({}),
      frontend_routes = M.array({}),
      dynamic_blocks = M.array({}),
      block_bindings = M.array({}),
      cli_commands = M.array({}),
      template_controllers = M.array({}),
      template_renderers = M.array({}),
      product_types = M.array({}),
      payment_gateways = M.array({}),
    },
  }, App)
end

function App.plugin(slug, name, version)
  return new_app("plugin", slug, name, version)
end

function App.theme(slug, name, version)
  return new_app("theme", slug, name, version)
end

function App:_reg(prefix, fn)
  self._next_id = self._next_id + 1
  local id = prefix .. "_" .. tostring(self._next_id)
  self._handlers[id] = fn
  return id
end

function App:on_activate(fn)
  self._manifest.has_activate = true
  self._handlers["activate"] = fn
  return self
end

function App:on_deactivate(fn)
  self._manifest.has_deactivate = true
  self._handlers["deactivate"] = fn
  return self
end

function App:add_action(hook, priority, fn)
  local handler = self:_reg("action", fn)
  local list = self._manifest.actions
  list[#list + 1] = { hook = hook, priority = priority or 10, handler = handler }
  return self
end

function App:add_filter(hook, priority, fn)
  local handler = self:_reg("filter", fn)
  local list = self._manifest.filters
  list[#list + 1] = { hook = hook, priority = priority or 10, handler = handler }
  return self
end

function App:add_rest_route(namespace, route, methods, fn)
  local handler = self:_reg("rest", fn)
  local list = self._manifest.rest_routes
  list[#list + 1] = {
    namespace = namespace,
    route = route,
    methods = M.array(methods or { "GET" }),
    handler = handler,
  }
  return self
end

function App:add_shortcode(tag, fn)
  local handler = self:_reg("shortcode", fn)
  local list = self._manifest.shortcodes
  list[#list + 1] = { tag = tag, handler = handler }
  return self
end

function App:add_admin_page(slug, page_title, menu_title, capability, fn)
  local handler = self:_reg("admin", fn)
  local list = self._manifest.admin_pages
  list[#list + 1] = {
    slug = slug,
    page_title = page_title,
    menu_title = menu_title,
    capability = capability,
    handler = handler,
  }
  return self
end

function App:add_template_controller(template, fn)
  local handler = self:_reg("ctrl", fn)
  local list = self._manifest.template_controllers
  list[#list + 1] = { template = template, handler = handler }
  return self
end

function App:add_template_renderer(template, fn)
  local handler = self:_reg("render", fn)
  local list = self._manifest.template_renderers
  list[#list + 1] = { template = template, handler = handler }
  return self
end

local function write_response(obj)
  local fh = io.open("/wprs/response", "wb")
  if fh then
    fh:write(json_encode(obj))
    fh:close()
  end
end

function App:_dispatch_raw(raw)
  local req = {}
  if raw ~= "" then
    local ok, parsed = pcall(json_decode, raw)
    if ok and type(parsed) == "table" then
      req = parsed
    end
  end
  local handler = tostring(req.handler or "")
  local payload = type(req.payload) == "table" and req.payload or {}
  local fn = self._handlers[handler]
  if not fn then
    write_response({ ok = false, error = "unknown handler: " .. handler })
    return
  end

  local ok, result = pcall(fn, payload)
  if ok then
    if type(result) == "table" and result.__wprs_safe_html then
      result = result.__html
    end
    write_response({ ok = true, data = result == nil and NULL or result })
  else
    write_response({ ok = false, error = tostring(result) })
  end
end

function App:run()
  local mode = os.getenv("WPRS_MODE") or ""
  if mode == "worker" then
    local first_raw = ""
    local rfh = io.open("/wprs/request", "rb")
    if rfh then
      first_raw = rfh:read("*a") or ""
      rfh:close()
    end
    if first_raw ~= "" then
      self:_dispatch_raw(first_raw)
    end
    while true do
      local nfh = io.open("/wprs/next_request", "rb")
      if not nfh then
        break
      end
      local next_raw = nfh:read("*a") or ""
      nfh:close()
      if next_raw == "" then
        break
      end
      self:_dispatch_raw(next_raw)
    end
    return
  end

  local req_raw = ""
  local rfh = io.open("/wprs/request", "rb")
  if rfh then
    req_raw = rfh:read("*a") or ""
    rfh:close()
  end
  local req = {}
  if req_raw ~= "" then
    local ok, parsed = pcall(json_decode, req_raw)
    if ok and type(parsed) == "table" then
      req = parsed
    end
  end

  if mode == "manifest" or req.mode == "manifest" then
    write_response(self._manifest)
    return
  end

  self:_dispatch_raw(req_raw)
end

-- =========================================================================
-- Clean Declarative HTML Builder & Page Wrapper (`local h = wprs.html`)
--
-- Example:
--   local h = wprs.html
--   return h.page(ctx, h.main(
--     h.article({ class = "post" },
--       h.h1(post.title),
--       h.div({ class = "content" }, h.raw(post.content))
--     )
--   ))
-- =========================================================================

local SAFE_HTML_MT = {
  __tostring = function(self) return self.__html end,
}

local VOID_TAGS = {
  area = true, base = true, br = true, col = true, embed = true, hr = true,
  img = true, input = true, link = true, meta = true, param = true,
  source = true, track = true, wbr = true,
}

local function html_escape(val)
  if val == nil or val == NULL then return "" end
  return tostring(val)
    :gsub("&", "&amp;")
    :gsub("<", "&lt;")
    :gsub(">", "&gt;")
    :gsub('"', "&quot;")
    :gsub("'", "&#39;")
end

local function make_safe(s)
  return setmetatable({ __wprs_safe_html = true, __html = tostring(s or "") }, SAFE_HTML_MT)
end

local function render_child(child)
  if child == nil or child == false or child == true or child == NULL then
    return ""
  end
  if type(child) == "table" then
    if child.__wprs_safe_html then
      return child.__html
    end
    local parts = {}
    for i = 1, #child do
      parts[i] = render_child(child[i])
    end
    return table.concat(parts)
  end
  return html_escape(child)
end

local function is_attr_table(t)
  if type(t) ~= "table" or t.__wprs_safe_html then return false end
  if #t > 0 then return false end
  for k, _ in pairs(t) do
    if type(k) == "string" then return true end
  end
  return false
end

local function render_tag(tag_name, ...)
  local args = { ... }
  local n = select("#", ...)
  local start_idx = 1
  local attr_parts = {}
  if n >= 1 and is_attr_table(args[1]) then
    start_idx = 2
    local keys = {}
    for k, _ in pairs(args[1]) do keys[#keys + 1] = k end
    table.sort(keys)
    for _, k in ipairs(keys) do
      local v = args[1][k]
      if v ~= nil and v ~= false and v ~= NULL then
        local attr_key = k:gsub("_", "-")
        if v == true then
          attr_parts[#attr_parts + 1] = " " .. attr_key
        else
          attr_parts[#attr_parts + 1] = " " .. attr_key .. '="' .. html_escape(v) .. '"'
        end
      end
    end
  end
  local attrs = table.concat(attr_parts)
  if VOID_TAGS[tag_name:lower()] then
    return make_safe("<" .. tag_name .. attrs .. " />")
  end
  local body_parts = {}
  for i = start_idx, n do
    body_parts[#body_parts + 1] = render_child(args[i])
  end
  return make_safe("<" .. tag_name .. attrs .. ">" .. table.concat(body_parts) .. "</" .. tag_name .. ">")
end

local html_dsl = {
  e = html_escape,
  raw = make_safe,
  tag = render_tag,
  fragment = function(...)
    local parts = {}
    local n = select("#", ...)
    local args = { ... }
    for i = 1, n do parts[i] = render_child(args[i]) end
    return make_safe(table.concat(parts))
  end,
  page = function(context, body, opts)
    local ctx = type(context) == "table" and context or {}
    local post = type(ctx.post) == "table" and ctx.post or {}
    local site = type(ctx.site) == "table" and ctx.site or {}
    local o = type(opts) == "table" and opts or {}
    local title = o.title
    if not title then
      local pt = post.title and tostring(post.title) or ""
      local sn = site.name and tostring(site.name) or ""
      if pt ~= "" and sn ~= "" then
        title = pt .. " — " .. sn
      else
        title = pt ~= "" and pt or sn
      end
    end
    local lang = tostring(o.lang or "en")
    local body_class = tostring(o.body_class or ctx.body_class or "")
    local wp_head = tostring(ctx.wp_head or "")
    local wp_footer = tostring(ctx.wp_footer or "")
    return '<!doctype html><html lang="' .. html_escape(lang) .. '">'
      .. '<head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" />'
      .. "<title>" .. html_escape(title) .. "</title>"
      .. (o.head and render_child(o.head) or "")
      .. wp_head .. '</head><body class="' .. html_escape(body_class) .. '">'
      .. render_child(body) .. wp_footer .. "</body></html>"
  end,
}

setmetatable(html_dsl, {
  __index = function(_, tag_name)
    return function(...)
      return render_tag(tag_name, ...)
    end
  end,
})

M.html = html_dsl
M.App = App
return M
