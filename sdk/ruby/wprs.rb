# frozen_string_literal: true

# WPRS Guest SDK for Ruby 3.x running inside sandboxed WASI (`ruby-3.2.2-slim.wasm`).
#
# Communicates strictly through the in-memory `/wprs/` virtual mount:
#   - `/wprs/request`   (read-only): incoming JSON manifest/dispatch request
#   - `/wprs/response`  (write-only): outgoing JSON response (isolated from puts/stdout)
#   - `/wprs/host_call` (read-write RPC): permission-checked `wprs_v1::host_call`

module Wprs
  ABI_VERSION = 1

  # Zero-dependency RFC 8259 JSON codec so `ruby-3.2.2-slim.wasm` works without
  # mounting an external Ruby stdlib directory. Uses stdlib `JSON` when available.
  module JsonCodec
    HAS_STDLIB_JSON = begin
      require 'json'
      true
    rescue LoadError
      false
    end

    module_function

    def dump(obj)
      return JSON.generate(obj) if HAS_STDLIB_JSON

      encode_value(obj)
    end

    def parse(str)
      return JSON.parse(str) if HAS_STDLIB_JSON

      parser = Parser.new(str.to_s)
      parser.parse
    end

    def encode_value(val)
      case val
      when nil
        'null'
      when true
        'true'
      when false
        'false'
      when Integer
        val.to_s
      when Float
        val.finite? ? val.to_s : 'null'
      when String, Symbol
        encode_string(val.to_s)
      when Array
        "[#{val.map { |item| encode_value(item) }.join(',')}]"
      when Hash
        pairs = val.map { |k, v| "#{encode_string(k.to_s)}:#{encode_value(v)}" }
        "{#{pairs.join(',')}}"
      else
        encode_string(val.to_s)
      end
    end

    def encode_string(str)
      escaped = str.gsub(/["\\\x00-\x1f]/) do |ch|
        case ch
        when '"'  then '\"'
        when '\\' then '\\\\'
        when "\b" then '\b'
        when "\f" then '\f'
        when "\n" then '\n'
        when "\r" then '\r'
        when "\t" then '\t'
        else format('\u%04x', ch.ord)
        end
      end
      "\"#{escaped}\""
    end

    class Parser
      def initialize(src)
        @src = src
        @len = src.length
        @pos = 0
      end

      def parse
        skip_ws
        val = read_value
        skip_ws
        val
      end

      private

      def skip_ws
        while @pos < @len
          ch = @src[@pos]
          break unless ch == ' ' || ch == "\t" || ch == "\n" || ch == "\r"

          @pos += 1
        end
      end

      def read_value
        skip_ws
        raise 'unexpected end of JSON' if @pos >= @len

        case @src[@pos]
        when '{' then read_object
        when '[' then read_array
        when '"' then read_string
        when 't' then read_literal('true', true)
        when 'f' then read_literal('false', false)
        when 'n' then read_literal('null', nil)
        else read_number
        end
      end

      def read_literal(lit, value)
        raise "invalid JSON literal at #{@pos}" unless @src[@pos, lit.length] == lit

        @pos += lit.length
        value
      end

      def read_object
        @pos += 1
        out = {}
        skip_ws
        if @src[@pos] == '}'
          @pos += 1
          return out
        end
        loop do
          skip_ws
          key = read_string
          skip_ws
          raise "expected ':' at #{@pos}" unless @src[@pos] == ':'

          @pos += 1
          out[key] = read_value
          skip_ws
          ch = @src[@pos]
          if ch == '}'
            @pos += 1
            return out
          elsif ch == ','
            @pos += 1
          else
            raise "expected ',' or '}' at #{@pos}"
          end
        end
      end

      def read_array
        @pos += 1
        out = []
        skip_ws
        if @src[@pos] == ']'
          @pos += 1
          return out
        end
        loop do
          out << read_value
          skip_ws
          ch = @src[@pos]
          if ch == ']'
            @pos += 1
            return out
          elsif ch == ','
            @pos += 1
          else
            raise "expected ',' or ']' at #{@pos}"
          end
        end
      end

      def read_string
        raise "expected '\"' at #{@pos}" unless @src[@pos] == '"'

        @pos += 1
        out = +''
        while @pos < @len
          stop = @src.index(/["\\]/, @pos)
          raise 'unterminated JSON string' if stop.nil?

          out << @src[@pos...stop] if stop > @pos
          ch = @src[stop]
          @pos = stop + 1
          return out if ch == '"'

          esc = @src[@pos]
          @pos += 1
          case esc
          when '"', '\\', '/' then out << esc
          when 'b' then out << "\b"
          when 'f' then out << "\f"
          when 'n' then out << "\n"
          when 'r' then out << "\r"
          when 't' then out << "\t"
          when 'u'
            hex = @src[@pos, 4]
            @pos += 4
            code = hex.to_i(16)
            if code >= 0xD800 && code <= 0xDBFF && @src[@pos, 2] == '\u'
              low_hex = @src[@pos + 2, 4]
              low = low_hex.to_i(16)
              if low >= 0xDC00 && low <= 0xDFFF
                @pos += 6
                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00)
              end
            end
            out << code.chr(Encoding::UTF_8)
          else
            out << esc.to_s
          end
        end
        raise 'unterminated JSON string'
      end

      def read_number
        start = @pos
        @pos += 1 if @src[@pos] == '-'
        while @pos < @len && @src[@pos] >= '0' && @src[@pos] <= '9'
          @pos += 1
        end
        is_float = false
        if @pos < @len && @src[@pos] == '.'
          is_float = true
          @pos += 1
          @pos += 1 while @pos < @len && @src[@pos] >= '0' && @src[@pos] <= '9'
        end
        if @pos < @len && (@src[@pos] == 'e' || @src[@pos] == 'E')
          is_float = true
          @pos += 1
          @pos += 1 if @src[@pos] == '+' || @src[@pos] == '-'
          @pos += 1 while @pos < @len && @src[@pos] >= '0' && @src[@pos] <= '9'
        end
        token = @src[start...@pos]
        raise "invalid JSON number at #{start}" if token.empty? || token == '-'

        is_float ? token.to_f : token.to_i
      end
    end
  end

  module Host
    module_function

    def call(payload)
      raw = nil
      File.open('/wprs/host_call', 'r+b') do |fh|
        fh.write(JsonCodec.dump(payload))
        fh.flush
        raw = fh.read
      end
      raise 'empty response from /wprs/host_call' if raw.nil? || raw.empty?

      resp = JsonCodec.parse(raw)
      raise 'invalid JSON from /wprs/host_call' unless resp.is_a?(Hash)
      raise(resp['error'] || 'wprs host_call failed') unless resp['ok']

      resp['data']
    end

    def log(level, message)
      call({ 'op' => 'log', 'level' => level.to_s, 'message' => message.to_s })
    end

    def site_url
      call({ 'op' => 'site_url' }).to_s
    end

    def do_action(hook, *args)
      call({ 'op' => 'do_action', 'hook' => hook.to_s, 'args' => args })
    end

    def apply_filters(hook, value, *args)
      call({ 'op' => 'apply_filters', 'hook' => hook.to_s, 'value' => value, 'args' => args })
    end

    def get_option(name)
      val = call({ 'op' => 'get_option', 'name' => name.to_s })
      val.nil? ? nil : val.to_s
    end

    def update_option(name, value)
      call({ 'op' => 'update_option', 'name' => name.to_s, 'value' => value.to_s })
    end

    def delete_option(name)
      call({ 'op' => 'delete_option', 'name' => name.to_s })
    end

    def db_query(sql, params = [])
      call({ 'op' => 'db_query', 'sql' => sql.to_s, 'params' => params })
    end

    def db_execute(sql, params = [])
      call({ 'op' => 'db_execute', 'sql' => sql.to_s, 'params' => params })
    end

    def get_post(id)
      call({ 'op' => 'get_post', 'id' => id.to_i })
    end

    def query_posts(args = {})
      call({ 'op' => 'query_posts', 'args' => args })
    end

    def get_post_meta_batch(post_ids, keys = [])
      ids = post_ids ? post_ids.map(&:to_i) : []
      key_list = keys ? keys.map(&:to_s) : []
      data = call({
        'op' => 'get_post_meta_batch',
        'post_ids' => ids,
        'keys' => key_list
      })
      data.is_a?(Hash) ? data : {}
    end

    def render_view(template, context = {})
      call({ 'op' => 'render_view', 'template' => template.to_s, 'context' => context }).to_s
    end

    def sse_emit(event, data)
      payload = { 'op' => 'sse_emit', 'data' => data.to_s }
      payload['event'] = event.to_s unless event.nil?
      call(payload)
    end

    def scf_get_field(post_id, name)
      call({ 'op' => 'scf_get_field', 'post_id' => post_id.to_i, 'name' => name.to_s })
    end

    def commerce_get_product(id)
      call({ 'op' => 'commerce_get_product', 'id' => id.to_i })
    end

    def http_request(method, url, headers = {}, body = nil)
      call({ 'op' => 'http_request', 'method' => method.to_s, 'url' => url.to_s, 'headers' => headers, 'body' => body })
    end
  end

  class App
    def self.plugin(slug, name, version)
      new('plugin', slug, name, version)
    end

    def self.theme(slug, name, version)
      new('theme', slug, name, version)
    end

    def self.rest_json(status, body, headers = nil)
      out = { 'status' => status.to_i, 'body' => body }
      out['headers'] = headers unless headers.nil?
      out
    end

    def self.admin_html(title, html)
      { 'title' => title.to_s, 'html' => html.to_s }
    end

    def self.theme_html(html, status = 200, headers = {})
      { 'status' => status.to_i, 'html' => html.to_s, 'headers' => headers }
    end

    def initialize(kind, slug, name, version)
      @next_id = 0
      @handlers = {}
      @manifest = {
        'abi_version' => ABI_VERSION,
        'kind' => kind,
        'slug' => slug,
        'name' => name,
        'version' => version,
        'actions' => [],
        'filters' => [],
        'rest_routes' => [],
        'ajax_actions' => [],
        'admin_pages' => [],
        'shortcodes' => [],
        'cron_tasks' => [],
        'frontend_routes' => [],
        'dynamic_blocks' => [],
        'block_bindings' => [],
        'cli_commands' => [],
        'template_controllers' => [],
        'template_renderers' => [],
        'product_types' => [],
        'payment_gateways' => []
      }
    end

    def on_activate(&block)
      @manifest['has_activate'] = true
      @handlers['activate'] = block
      self
    end

    def on_deactivate(&block)
      @manifest['has_deactivate'] = true
      @handlers['deactivate'] = block
      self
    end

    def add_action(hook, priority = 10, &block)
      handler = reg('action', block)
      @manifest['actions'] << { 'hook' => hook.to_s, 'priority' => priority.to_i, 'handler' => handler }
      self
    end

    def add_filter(hook, priority = 10, &block)
      handler = reg('filter', block)
      @manifest['filters'] << { 'hook' => hook.to_s, 'priority' => priority.to_i, 'handler' => handler }
      self
    end

    def add_rest_route(namespace, route, methods = ['GET'], &block)
      handler = reg('rest', block)
      @manifest['rest_routes'] << {
        'namespace' => namespace.to_s,
        'route' => route.to_s,
        'methods' => methods.map(&:to_s),
        'handler' => handler
      }
      self
    end

    def add_shortcode(tag, &block)
      handler = reg('shortcode', block)
      @manifest['shortcodes'] << { 'tag' => tag.to_s, 'handler' => handler }
      self
    end

    def add_admin_page(slug, page_title, menu_title, capability, &block)
      handler = reg('admin', block)
      @manifest['admin_pages'] << {
        'slug' => slug.to_s,
        'page_title' => page_title.to_s,
        'menu_title' => menu_title.to_s,
        'capability' => capability.to_s,
        'handler' => handler
      }
      self
    end

    def add_template_controller(template, &block)
      handler = reg('ctrl', block)
      @manifest['template_controllers'] << { 'template' => template.to_s, 'handler' => handler }
      self
    end

    def add_template_renderer(template, &block)
      handler = reg('render', block)
      @manifest['template_renderers'] << { 'template' => template.to_s, 'handler' => handler }
      self
    end

    def run
      mode = ENV['WPRS_MODE'] || ''
      if mode == 'worker'
        first_raw = File.exist?('/wprs/request') ? File.binread('/wprs/request') : ''
        dispatch_raw(first_raw) unless first_raw.empty?
        loop do
          next_raw = begin
            File.open('/wprs/next_request', 'rb', &:read)
          rescue StandardError
            nil
          end
          break if next_raw.nil? || next_raw.empty?

          dispatch_raw(next_raw)
        end
        return
      end

      req_raw = File.exist?('/wprs/request') ? File.binread('/wprs/request') : ''
      req = req_raw.empty? ? {} : JsonCodec.parse(req_raw)
      req = {} unless req.is_a?(Hash)

      if mode == 'manifest' || req['mode'] == 'manifest'
        write_response(@manifest)
        return
      end

      dispatch_req(req)
    end

    private

    def dispatch_raw(raw)
      req = JsonCodec.parse(raw)
      req = {} unless req.is_a?(Hash)
      dispatch_req(req)
    rescue StandardError => e
      write_response({ 'ok' => false, 'error' => e.message })
    end

    def dispatch_req(req)
      handler = req['handler'].to_s
      payload = req['payload'].is_a?(Hash) ? req['payload'] : {}
      fn = @handlers[handler]
      if fn.nil?
        write_response({ 'ok' => false, 'error' => "unknown handler: #{handler}" })
        return
      end

      begin
        data = fn.call(payload)
        write_response({ 'ok' => true, 'data' => data })
      rescue StandardError => e
        write_response({ 'ok' => false, 'error' => e.message })
      end
    end

    def reg(prefix, block)
      @next_id += 1
      id = "#{prefix}_#{@next_id}"
      @handlers[id] = block
      id
    end

    def write_response(obj)
      File.open('/wprs/response', 'wb') { |fh| fh.write(JsonCodec.dump(obj)) }
    end
  end

  # Clean declarative HTML builder & page layout wrapper (auto-escaping).
  #
  # Example:
  #   h = Wprs::Html
  #   h.page(ctx) do
  #     h.main { [h.h1(post['title']), h.div(class: 'content') { h.raw(post['content']) }] }
  #   end
  module Html
    VOID_TAGS = %w[area base br col embed hr img input link meta param source track wbr].freeze

    class Safe
      attr_reader :html

      def initialize(html)
        @html = html.to_s
      end

      def to_s
        @html
      end
    end

    module_function

    def raw(str)
      Safe.new(str.to_s)
    end

    def e(val)
      val.to_s
         .gsub('&', '&amp;')
         .gsub('<', '&lt;')
         .gsub('>', '&gt;')
         .gsub('"', '&quot;')
         .gsub("'", '&#39;')
    end

    def render_child(child)
      case child
      when nil, false, true then ''
      when Safe then child.html
      when Array then child.map { |c| render_child(c) }.join
      else e(child)
      end
    end

    def tag(name, *args, **attrs, &block)
      attr_str = +''
      attrs.each do |k, v|
        next if v.nil? || v == false

        key = k.to_s.tr('_', '-')
        attr_str << (v == true ? " #{key}" : " #{key}=\"#{e(v)}\"")
      end
      tag_name = name.to_s
      return Safe.new("<#{tag_name}#{attr_str} />") if VOID_TAGS.include?(tag_name.downcase)

      children = args.dup
      children << block.call if block
      Safe.new("<#{tag_name}#{attr_str}>#{render_child(children)}</#{tag_name}>")
    end

    def method_missing(name, *args, **attrs, &block)
      tag(name, *args, **attrs, &block)
    end

    def respond_to_missing?(_name, _include_private = false)
      true
    end

    def page(context, body = nil, title: nil, lang: 'en', &block)
      ctx = context.is_a?(Hash) ? context : {}
      post = ctx['post'].is_a?(Hash) ? ctx['post'] : {}
      site = ctx['site'].is_a?(Hash) ? ctx['site'] : {}
      if title.nil?
        pt = post['title'].to_s
        sn = site['name'].to_s
        title = !pt.empty? && !sn.empty? ? "#{pt} — #{sn}" : (pt.empty? ? sn : pt)
      end
      inner = block ? block.call : body
      "<!doctype html><html lang=\"#{e(lang)}\"><head><meta charset=\"utf-8\" />" \
        "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" />" \
        "<title>#{e(title)}</title>#{ctx['wp_head']}</head>" \
        "<body class=\"#{e(ctx['body_class'])}\">#{render_child(inner)}#{ctx['wp_footer']}</body></html>"
    end
  end
end
