// WPRS Guest SDK for C# / .NET (WebAssembly Component Model / WASI 0.2).
//
// Targets `wit/wprs.wit` (`package wprs:extension@1.0.0; world plugin;`) via
// `BytecodeAlliance.Componentize.DotNet.Wasm.SDK` (NativeAOT-LLVM).

using System;
using System.Collections.Generic;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Wprs;

public static class WprsHost
{
    /// <summary>
    /// Wired automatically by the generated `PluginWorldImpl` bridge to
    /// `PluginWorld.wit.imports.wprs.extension.v1_0_0.HostInterop.HostCall`.
    /// </summary>
    public static Func<string, string>? RawHostCall { get; set; }

    public static JsonNode? Call(JsonObject payload)
    {
        if (RawHostCall is null)
        {
            throw new InvalidOperationException("WprsHost.RawHostCall is not wired to WIT host-call.");
        }

        var raw = RawHostCall(payload.ToJsonString());
        var resp = JsonNode.Parse(raw)?.AsObject()
            ?? throw new InvalidOperationException("Invalid JSON returned from host-call.");

        var ok = resp["ok"]?.GetValue<bool>() ?? false;
        if (!ok)
        {
            throw new InvalidOperationException(resp["error"]?.GetValue<string>() ?? "wprs host-call failed");
        }

        return resp["data"];
    }

    public static void Log(string level, string message) =>
        Call(new JsonObject { ["op"] = "log", ["level"] = level, ["message"] = message });

    public static string SiteUrl() =>
        Call(new JsonObject { ["op"] = "site_url" })?.GetValue<string>() ?? "";

    public static void DoAction(string hook, params object?[] args)
    {
        var arr = new JsonArray();
        foreach (var a in args) arr.Add(JsonSerializer.SerializeToNode(a));
        Call(new JsonObject { ["op"] = "do_action", ["hook"] = hook, ["args"] = arr });
    }

    public static JsonNode? ApplyFilters(string hook, object? value, params object?[] args)
    {
        var arr = new JsonArray();
        foreach (var a in args) arr.Add(JsonSerializer.SerializeToNode(a));
        return Call(new JsonObject
        {
            ["op"] = "apply_filters",
            ["hook"] = hook,
            ["value"] = JsonSerializer.SerializeToNode(value),
            ["args"] = arr,
        });
    }

    public static string? GetOption(string name) =>
        Call(new JsonObject { ["op"] = "get_option", ["name"] = name })?.GetValue<string>();

    public static void UpdateOption(string name, string value) =>
        Call(new JsonObject { ["op"] = "update_option", ["name"] = name, ["value"] = value });

    public static void DeleteOption(string name) =>
        Call(new JsonObject { ["op"] = "delete_option", ["name"] = name });

    public static JsonArray DbQuery(string sql, params object?[] sqlParams)
    {
        var arr = new JsonArray();
        foreach (var p in sqlParams) arr.Add(JsonSerializer.SerializeToNode(p));
        return Call(new JsonObject { ["op"] = "db_query", ["sql"] = sql, ["params"] = arr })?.AsArray()
            ?? new JsonArray();
    }

    public static long DbExecute(string sql, params object?[] sqlParams)
    {
        var arr = new JsonArray();
        foreach (var p in sqlParams) arr.Add(JsonSerializer.SerializeToNode(p));
        return Call(new JsonObject { ["op"] = "db_execute", ["sql"] = sql, ["params"] = arr })?.GetValue<long>() ?? 0;
    }

    public static JsonObject? GetPost(long id) =>
        Call(new JsonObject { ["op"] = "get_post", ["id"] = id })?.AsObject();

    /// <summary>
    /// Fetch post metadata for multiple post IDs in a single host call.
    /// Pass null or an empty sequence for <paramref name="keys"/> to fetch all meta keys.
    /// </summary>
    public static Dictionary<string, Dictionary<string, string>> GetPostMetaBatch(
        IEnumerable<long> postIds,
        IEnumerable<string>? keys = null)
    {
        var idsArr = new JsonArray();
        if (postIds is not null)
        {
            foreach (var id in postIds) idsArr.Add(id);
        }

        var keysArr = new JsonArray();
        if (keys is not null)
        {
            foreach (var key in keys) keysArr.Add(key);
        }

        var data = Call(new JsonObject
        {
            ["op"] = "get_post_meta_batch",
            ["post_ids"] = idsArr,
            ["keys"] = keysArr,
        }) as JsonObject;

        var result = new Dictionary<string, Dictionary<string, string>>(StringComparer.Ordinal);
        if (data is null) return result;

        foreach (var (postId, metaNode) in data)
        {
            var metaMap = new Dictionary<string, string>(StringComparer.Ordinal);
            if (metaNode is JsonObject metaObj)
            {
                foreach (var (k, v) in metaObj)
                {
                    if (v is JsonValue jv && jv.TryGetValue<string>(out var s))
                    {
                        metaMap[k] = s;
                    }
                    else if (v is not null)
                    {
                        metaMap[k] = v.ToJsonString();
                    }
                }
            }
            result[postId] = metaMap;
        }

        return result;
    }

    public static string RenderView(string template, JsonObject? context = null) =>
        Call(new JsonObject
        {
            ["op"] = "render_view",
            ["template"] = template,
            ["context"] = context ?? new JsonObject(),
        })?.GetValue<string>() ?? "";

    public static void SseEmit(string? eventName, string data)
    {
        var obj = new JsonObject { ["op"] = "sse_emit", ["data"] = data };
        if (!string.IsNullOrEmpty(eventName)) obj["event"] = eventName;
        Call(obj);
    }

    public static JsonNode? ScfGetField(long postId, string name) =>
        Call(new JsonObject { ["op"] = "scf_get_field", ["post_id"] = postId, ["name"] = name });

    public static JsonObject? CommerceGetProduct(long id) =>
        Call(new JsonObject { ["op"] = "commerce_get_product", ["id"] = id })?.AsObject();

    public static JsonObject? HttpRequest(string method, string url, JsonObject? headers = null, string? body = null) =>
        Call(new JsonObject
        {
            ["op"] = "http_request",
            ["method"] = method,
            ["url"] = url,
            ["headers"] = headers ?? new JsonObject(),
            ["body"] = body,
        })?.AsObject();
}

public sealed class WprsApp
{
    public const int AbiVersion = 1;

    private int _nextId;
    private readonly Dictionary<string, Func<JsonObject, JsonNode?>> _handlers = new();
    private readonly JsonObject _manifest;

    private WprsApp(string kind, string slug, string name, string version)
    {
        _manifest = new JsonObject
        {
            ["abi_version"] = AbiVersion,
            ["kind"] = kind,
            ["slug"] = slug,
            ["name"] = name,
            ["version"] = version,
            ["actions"] = new JsonArray(),
            ["filters"] = new JsonArray(),
            ["rest_routes"] = new JsonArray(),
            ["ajax_actions"] = new JsonArray(),
            ["admin_pages"] = new JsonArray(),
            ["shortcodes"] = new JsonArray(),
            ["cron_tasks"] = new JsonArray(),
            ["frontend_routes"] = new JsonArray(),
            ["dynamic_blocks"] = new JsonArray(),
            ["block_bindings"] = new JsonArray(),
            ["cli_commands"] = new JsonArray(),
            ["template_controllers"] = new JsonArray(),
            ["template_renderers"] = new JsonArray(),
            ["product_types"] = new JsonArray(),
            ["payment_gateways"] = new JsonArray(),
        };
    }

    public static WprsApp Plugin(string slug, string name, string version) =>
        new("plugin", slug, name, version);

    public static WprsApp Theme(string slug, string name, string version) =>
        new("theme", slug, name, version);

    public static JsonObject RestJson(int status, JsonNode? body, JsonObject? headers = null)
    {
        var obj = new JsonObject { ["status"] = status, ["body"] = body };
        if (headers is not null) obj["headers"] = headers;
        return obj;
    }

    public static JsonObject AdminHtml(string title, string html) =>
        new() { ["title"] = title, ["html"] = html };

    public static JsonObject ThemeHtml(string html, int status = 200, JsonObject? headers = null) =>
        new() { ["status"] = status, ["html"] = html, ["headers"] = headers ?? new JsonObject() };

    private string Register(string prefix, Func<JsonObject, JsonNode?> fn)
    {
        var id = $"{prefix}_{++_nextId}";
        _handlers[id] = fn;
        return id;
    }

    public WprsApp OnActivate(Func<JsonObject, JsonNode?> fn)
    {
        _manifest["has_activate"] = true;
        _handlers["activate"] = fn;
        return this;
    }

    public WprsApp OnDeactivate(Func<JsonObject, JsonNode?> fn)
    {
        _manifest["has_deactivate"] = true;
        _handlers["deactivate"] = fn;
        return this;
    }

    public WprsApp AddAction(string hook, int priority, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("action", fn);
        _manifest["actions"]!.AsArray().Add(new JsonObject
        {
            ["hook"] = hook,
            ["priority"] = priority,
            ["handler"] = id,
        });
        return this;
    }

    public WprsApp AddFilter(string hook, int priority, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("filter", fn);
        _manifest["filters"]!.AsArray().Add(new JsonObject
        {
            ["hook"] = hook,
            ["priority"] = priority,
            ["handler"] = id,
        });
        return this;
    }

    public WprsApp AddRestRoute(string ns, string route, string[] methods, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("rest", fn);
        var mArr = new JsonArray();
        foreach (var m in methods) mArr.Add(m);
        _manifest["rest_routes"]!.AsArray().Add(new JsonObject
        {
            ["namespace"] = ns,
            ["route"] = route,
            ["methods"] = mArr,
            ["handler"] = id,
        });
        return this;
    }

    public WprsApp AddShortcode(string tag, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("shortcode", fn);
        _manifest["shortcodes"]!.AsArray().Add(new JsonObject
        {
            ["tag"] = tag,
            ["handler"] = id,
        });
        return this;
    }

    public WprsApp AddAdminPage(string slug, string pageTitle, string menuTitle, string capability, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("admin", fn);
        _manifest["admin_pages"]!.AsArray().Add(new JsonObject
        {
            ["slug"] = slug,
            ["page_title"] = pageTitle,
            ["menu_title"] = menuTitle,
            ["capability"] = capability,
            ["handler"] = id,
        });
        return this;
    }

    public WprsApp AddTemplateController(string template, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("ctrl", fn);
        _manifest["template_controllers"]!.AsArray().Add(new JsonObject
        {
            ["template"] = template,
            ["handler"] = id,
        });
        return this;
    }

    public WprsApp AddTemplateRenderer(string template, Func<JsonObject, JsonNode?> fn)
    {
        var id = Register("render", fn);
        _manifest["template_renderers"]!.AsArray().Add(new JsonObject
        {
            ["template"] = template,
            ["handler"] = id,
        });
        return this;
    }

    public string ManifestJson() => _manifest.ToJsonString();

    public string DispatchJson(string requestJson)
    {
        try
        {
            var req = JsonNode.Parse(requestJson)?.AsObject() ?? new JsonObject();
            var handler = req["handler"]?.GetValue<string>() ?? "";
            var payload = req["payload"] as JsonObject ?? new JsonObject();
            if (!_handlers.TryGetValue(handler, out var fn))
            {
                return new JsonObject
                {
                    ["ok"] = false,
                    ["error"] = $"unknown handler: {handler}",
                }.ToJsonString();
            }

            var data = fn(payload);
            return new JsonObject
            {
                ["ok"] = true,
                ["data"] = data,
            }.ToJsonString();
        }
        catch (Exception ex)
        {
            return new JsonObject
            {
                ["ok"] = false,
                ["error"] = ex.Message,
            }.ToJsonString();
        }
    }
}

public readonly record struct SafeHtml(string Html)
{
    public override string ToString() => Html;
    public static implicit operator string(SafeHtml s) => s.Html;
}

public static class WprsHtml
{
    private static readonly HashSet<string> VoidTags = new(StringComparer.OrdinalIgnoreCase)
    {
        "area", "base", "br", "col", "embed", "hr", "img", "input",
        "link", "meta", "param", "source", "track", "wbr",
    };

    public static SafeHtml Raw(string? html) => new(html ?? "");

    public static string E(object? value) =>
        System.Net.WebUtility.HtmlEncode(value?.ToString() ?? "");

    public static SafeHtml El(string tag, params object?[] children) =>
        El(tag, null, children);

    public static SafeHtml El(string tag, IDictionary<string, object?>? attrs, params object?[] children)
    {
        var sb = new System.Text.StringBuilder();
        sb.Append('<').Append(tag);
        if (attrs is not null)
        {
            foreach (var (k, v) in attrs)
            {
                if (v is null || v is false) continue;
                var attrName = k.Replace('_', '-');
                if (v is true) sb.Append(' ').Append(attrName);
                else sb.Append(' ').Append(attrName).Append("=\"").Append(E(v)).Append('"');
            }
        }
        if (VoidTags.Contains(tag))
        {
            sb.Append(" />");
            return new SafeHtml(sb.ToString());
        }
        sb.Append('>');
        foreach (var child in children) AppendChild(sb, child);
        sb.Append("</").Append(tag).Append('>');
        return new SafeHtml(sb.ToString());
    }

    private static void AppendChild(System.Text.StringBuilder sb, object? child)
    {
        if (child is null || child is false || child is true) return;
        if (child is SafeHtml safe) { sb.Append(safe.Html); return; }
        if (child is IEnumerable<object?> list)
        {
            foreach (var item in list) AppendChild(sb, item);
            return;
        }
        sb.Append(E(child));
    }

    public static string Page(JsonObject? context, object? body, string? title = null, string lang = "en")
    {
        var post = context?["post"] as JsonObject;
        var site = context?["site"] as JsonObject;
        if (title is null)
        {
            var pt = post?["title"]?.GetValue<string>() ?? "";
            var sn = site?["name"]?.GetValue<string>() ?? "";
            title = !string.IsNullOrEmpty(pt) && !string.IsNullOrEmpty(sn) ? $"{pt} — {sn}" : (!string.IsNullOrEmpty(pt) ? pt : sn);
        }
        var bodyClass = context?["body_class"]?.GetValue<string>() ?? "";
        var wpHead = context?["wp_head"]?.GetValue<string>() ?? "";
        var wpFooter = context?["wp_footer"]?.GetValue<string>() ?? "";
        var bodySb = new System.Text.StringBuilder();
        AppendChild(bodySb, body);
        return $"<!doctype html><html lang=\"{E(lang)}\"><head><meta charset=\"utf-8\" /><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\" /><title>{E(title)}</title>{wpHead}</head><body class=\"{E(bodyClass)}\">{bodySb}{wpFooter}</body></html>";
    }
}
