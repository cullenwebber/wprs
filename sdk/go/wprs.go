// Package wprs provides the Go guest SDK for drop-in WPRS WASM plugins and themes.
//
// Build with standard Go 1.24+ (no TinyGo required):
//
//	GOOS=wasip1 GOARCH=wasm go build -buildmode=c-shared -o plugin.wasm .
package wprs

import (
	"bytes"
	"encoding/json"
	"fmt"
	stdhtml "html"
	"html/template"
	"unsafe"
)

const ABIVersion uint32 = 1

// Handler handles a single WPRS dispatch callback (hook, filter, REST, shortcode, admin page, etc.).
type Handler func(payload map[string]any) (any, error)

// Manifest is returned once by wprs_manifest() so WPRS wires only the hooks/routes this extension uses.
type Manifest struct {
	ABIVersion          uint32                       `json:"abi_version"`
	Kind                string                       `json:"kind"`
	Slug                string                       `json:"slug"`
	Name                string                       `json:"name"`
	Version             string                       `json:"version"`
	HasActivate         bool                         `json:"has_activate,omitempty"`
	HasDeactivate       bool                         `json:"has_deactivate,omitempty"`
	Actions             []HookSubscription           `json:"actions,omitempty"`
	Filters             []HookSubscription           `json:"filters,omitempty"`
	RestRoutes          []RestRouteSpec              `json:"rest_routes,omitempty"`
	AjaxActions         []AjaxSpec                   `json:"ajax_actions,omitempty"`
	AdminPages          []AdminPageSpec              `json:"admin_pages,omitempty"`
	MetaBoxes           []MetaBoxSpec                `json:"meta_boxes,omitempty"`
	Shortcodes          []ShortcodeSpec              `json:"shortcodes,omitempty"`
	CronTasks           []CronSpec                   `json:"cron_tasks,omitempty"`
	FrontendRoutes      []FrontendRouteSpec          `json:"frontend_routes,omitempty"`
	DynamicBlocks       []DynamicBlockSpec           `json:"dynamic_blocks,omitempty"`
	BlockBindings       []BlockBindingSpec           `json:"block_bindings,omitempty"`
	RestPostFields      []RestPostFieldSpec          `json:"rest_post_fields,omitempty"`
	CliCommands         []CliCommandSpec             `json:"cli_commands,omitempty"`
	TemplateControllers []TemplateControllerSpec     `json:"template_controllers,omitempty"`
	TemplateRenderers   []TemplateRendererSpec       `json:"template_renderers,omitempty"`
	ProductTypes        []ProductTypeRegistration    `json:"product_types,omitempty"`
	PaymentGateways     []PaymentGatewayRegistration `json:"payment_gateways,omitempty"`
	ShippingProviders   []ShippingProviderSpec       `json:"shipping_providers,omitempty"`
	TaxProviders        []TaxProviderSpec            `json:"tax_providers,omitempty"`
}

type HookSubscription struct {
	Hook     string `json:"hook"`
	Priority int32  `json:"priority"`
	Handler  string `json:"handler"`
}

type RestRouteSpec struct {
	Namespace string   `json:"namespace"`
	Route     string   `json:"route"`
	Methods   []string `json:"methods"`
	Handler   string   `json:"handler"`
	Streaming bool     `json:"streaming,omitempty"`
}

type AjaxSpec struct {
	Action  string `json:"action"`
	Nopriv  bool   `json:"nopriv,omitempty"`
	Handler string `json:"handler"`
}

type AdminPageSpec struct {
	Slug       string `json:"slug"`
	ParentSlug string `json:"parent_slug,omitempty"`
	PageTitle  string `json:"page_title"`
	MenuTitle  string `json:"menu_title"`
	Capability string `json:"capability"`
	Icon       string `json:"icon,omitempty"`
	Position   *int32 `json:"position,omitempty"`
	Handler    string `json:"handler"`
}

type MetaBoxSpec struct {
	ID            string   `json:"id"`
	Title         string   `json:"title"`
	PostTypes     []string `json:"post_types"`
	Context       string   `json:"context,omitempty"`
	Priority      string   `json:"priority,omitempty"`
	RenderHandler string   `json:"render_handler"`
	SaveHandler   string   `json:"save_handler,omitempty"`
}

type ShortcodeSpec struct {
	Tag     string `json:"tag"`
	Handler string `json:"handler"`
}

type CronSpec struct {
	Hook         string `json:"hook"`
	IntervalSecs uint64 `json:"interval_secs"`
	Handler      string `json:"handler"`
}

type FrontendRouteSpec struct {
	Prefix  string `json:"prefix"`
	Handler string `json:"handler"`
}

type DynamicBlockSpec struct {
	Name    string `json:"name"`
	Title   string `json:"title"`
	Handler string `json:"handler"`
}

type BlockBindingSpec struct {
	Name    string `json:"name"`
	Label   string `json:"label"`
	Handler string `json:"handler"`
}

type RestPostFieldSpec struct {
	Name          string   `json:"name"`
	PostTypes     []string `json:"post_types,omitempty"`
	GetHandler    string   `json:"get_handler"`
	UpdateHandler string   `json:"update_handler,omitempty"`
}

type CliCommandSpec struct {
	Name        string `json:"name"`
	Description string `json:"description,omitempty"`
	Handler     string `json:"handler"`
}

type TemplateControllerSpec struct {
	Template string `json:"template"`
	Handler  string `json:"handler"`
}

type TemplateRendererSpec struct {
	Template string `json:"template"`
	Handler  string `json:"handler"`
}

type ProductTypeRegistration struct {
	Slug  string `json:"slug"`
	Label string `json:"label"`
}

type PaymentGatewayRegistration struct {
	ID             string   `json:"id"`
	Title          string   `json:"title"`
	Description    string   `json:"description,omitempty"`
	Supports       []string `json:"supports,omitempty"`
	ProcessHandler string   `json:"process_handler"`
	RefundHandler  string   `json:"refund_handler,omitempty"`
}

type ShippingProviderSpec struct {
	ID      string `json:"id"`
	Title   string `json:"title"`
	Handler string `json:"handler"`
}

type TaxProviderSpec struct {
	ID      string `json:"id"`
	Title   string `json:"title"`
	Handler string `json:"handler"`
}

// App registers WordPress hooks, routes, blocks, shortcodes, and Commerce extensions.
type App struct {
	manifest Manifest
	handlers map[string]Handler
	nextID   int
}

// NewPlugin creates a new drop-in WPRS plugin registration builder.
func NewPlugin(slug, name, version string) *App {
	return newApp("plugin", slug, name, version)
}

// NewTheme creates a new drop-in WPRS theme registration builder.
func NewTheme(slug, name, version string) *App {
	return newApp("theme", slug, name, version)
}

func newApp(kind, slug, name, version string) *App {
	return &App{
		manifest: Manifest{
			ABIVersion: ABIVersion,
			Kind:       kind,
			Slug:       slug,
			Name:       name,
			Version:    version,
		},
		handlers: make(map[string]Handler),
	}
}

func (a *App) registerHandler(prefix string, fn Handler) string {
	a.nextID++
	name := fmt.Sprintf("%s_%d", prefix, a.nextID)
	a.handlers[name] = fn
	return name
}

// OnActivate registers the plugin activation callback.
func (a *App) OnActivate(fn Handler) *App {
	a.manifest.HasActivate = true
	a.handlers["__activate"] = fn
	return a
}

// OnDeactivate registers the plugin deactivation callback.
func (a *App) OnDeactivate(fn Handler) *App {
	a.manifest.HasDeactivate = true
	a.handlers["__deactivate"] = fn
	return a
}

// AddAction subscribes to any WordPress, plugin, or custom action hook.
func (a *App) AddAction(hook string, priority int32, fn Handler) *App {
	h := a.registerHandler("action", fn)
	a.manifest.Actions = append(a.manifest.Actions, HookSubscription{
		Hook:     hook,
		Priority: priority,
		Handler:  h,
	})
	return a
}

// AddFilter subscribes to any WordPress, plugin, or custom filter hook.
func (a *App) AddFilter(hook string, priority int32, fn Handler) *App {
	h := a.registerHandler("filter", fn)
	a.manifest.Filters = append(a.manifest.Filters, HookSubscription{
		Hook:     hook,
		Priority: priority,
		Handler:  h,
	})
	return a
}

// AddRestRoute registers a WP REST API route (`/wp-json/<namespace><route>`).
func (a *App) AddRestRoute(namespace, route string, methods []string, fn Handler) *App {
	h := a.registerHandler("rest", fn)
	a.manifest.RestRoutes = append(a.manifest.RestRoutes, RestRouteSpec{
		Namespace: namespace,
		Route:     route,
		Methods:   methods,
		Handler:   h,
	})
	return a
}

// AddStreamingRestRoute registers an SSE-streaming WP REST API route.
func (a *App) AddStreamingRestRoute(namespace, route string, methods []string, fn Handler) *App {
	h := a.registerHandler("sse", fn)
	a.manifest.RestRoutes = append(a.manifest.RestRoutes, RestRouteSpec{
		Namespace: namespace,
		Route:     route,
		Methods:   methods,
		Handler:   h,
		Streaming: true,
	})
	return a
}

// AddAjax registers a `wp-admin/admin-ajax.php` action handler.
func (a *App) AddAjax(action string, nopriv bool, fn Handler) *App {
	h := a.registerHandler("ajax", fn)
	a.manifest.AjaxActions = append(a.manifest.AjaxActions, AjaxSpec{
		Action:  action,
		Nopriv:  nopriv,
		Handler: h,
	})
	return a
}

// AddAdminPage registers a top-level wp-admin page.
func (a *App) AddAdminPage(slug, pageTitle, menuTitle, capability string, fn Handler) *App {
	h := a.registerHandler("admin", fn)
	a.manifest.AdminPages = append(a.manifest.AdminPages, AdminPageSpec{
		Slug:       slug,
		PageTitle:  pageTitle,
		MenuTitle:  menuTitle,
		Capability: capability,
		Handler:    h,
	})
	return a
}

// AddShortcode registers a WordPress `[tag]` shortcode callback.
func (a *App) AddShortcode(tag string, fn Handler) *App {
	h := a.registerHandler("shortcode", fn)
	a.manifest.Shortcodes = append(a.manifest.Shortcodes, ShortcodeSpec{
		Tag:     tag,
		Handler: h,
	})
	return a
}

// AddCron registers a recurring WP-Cron task.
func (a *App) AddCron(hook string, intervalSecs uint64, fn Handler) *App {
	h := a.registerHandler("cron", fn)
	a.manifest.CronTasks = append(a.manifest.CronTasks, CronSpec{
		Hook:         hook,
		IntervalSecs: intervalSecs,
		Handler:      h,
	})
	return a
}

// AddFrontendRoute registers a frontend URL prefix handler.
func (a *App) AddFrontendRoute(prefix string, fn Handler) *App {
	h := a.registerHandler("route", fn)
	a.manifest.FrontendRoutes = append(a.manifest.FrontendRoutes, FrontendRouteSpec{
		Prefix:  prefix,
		Handler: h,
	})
	return a
}

// AddDynamicBlock registers a server-rendered Gutenberg block.
func (a *App) AddDynamicBlock(name, title string, fn Handler) *App {
	h := a.registerHandler("block", fn)
	a.manifest.DynamicBlocks = append(a.manifest.DynamicBlocks, DynamicBlockSpec{
		Name:    name,
		Title:   title,
		Handler: h,
	})
	return a
}

// AddBlockBinding registers a Block Bindings API source.
func (a *App) AddBlockBinding(name, label string, fn Handler) *App {
	h := a.registerHandler("binding", fn)
	a.manifest.BlockBindings = append(a.manifest.BlockBindings, BlockBindingSpec{
		Name:    name,
		Label:   label,
		Handler: h,
	})
	return a
}

// AddCliCommand registers a `wprs wp <name>` CLI subcommand.
func (a *App) AddCliCommand(name, description string, fn Handler) *App {
	h := a.registerHandler("cli", fn)
	a.manifest.CliCommands = append(a.manifest.CliCommands, CliCommandSpec{
		Name:        name,
		Description: description,
		Handler:     h,
	})
	return a
}

// AddTemplateController registers a MiniJinja theme template controller (`"*"` or template filename).
func (a *App) AddTemplateController(template string, fn Handler) *App {
	h := a.registerHandler("ctrl", fn)
	a.manifest.TemplateControllers = append(a.manifest.TemplateControllers, TemplateControllerSpec{
		Template: template,
		Handler:  h,
	})
	return a
}

// AddTemplateRenderer registers a direct WASM theme HTML renderer for a WordPress template
// hierarchy slug (`"front-page"`, `"single"`, `"single-product"`, `"page"`, `"404"`, `"index"`, or `"*"`).
func (a *App) AddTemplateRenderer(template string, fn Handler) *App {
	h := a.registerHandler("render", fn)
	a.manifest.TemplateRenderers = append(a.manifest.TemplateRenderers, TemplateRendererSpec{
		Template: template,
		Handler:  h,
	})
	return a
}

// RegisterProductType registers a custom Commerce product type.
func (a *App) RegisterProductType(slug, label string) *App {
	a.manifest.ProductTypes = append(a.manifest.ProductTypes, ProductTypeRegistration{
		Slug:  slug,
		Label: label,
	})
	return a
}

// RegisterPaymentGateway registers a Commerce payment gateway.
func (a *App) RegisterPaymentGateway(id, title, description string, processFn Handler) *App {
	h := a.registerHandler("gw_process", processFn)
	a.manifest.PaymentGateways = append(a.manifest.PaymentGateways, PaymentGatewayRegistration{
		ID:             id,
		Title:          title,
		Description:    description,
		Supports:       []string{"products"},
		ProcessHandler: h,
	})
	return a
}

// Export activates this App as the global WASM module handler. Call once from `init()`.
func (a *App) Export() {
	activeApp = a
}

// RestJSON constructs a standard REST handler JSON response envelope.
func RestJSON(status int, body any) map[string]any {
	return map[string]any{
		"status": status,
		"body":   body,
	}
}

// AdminHTML constructs a standard WP-Admin page response envelope.
func AdminHTML(title, html string) map[string]any {
	return map[string]any{
		"title": title,
		"html":  html,
	}
}

// ThemeHTML constructs a direct WASM theme HTML response envelope with custom HTTP status.
func ThemeHTML(status int, html string) map[string]any {
	return map[string]any{
		"status": status,
		"html":   html,
	}
}

// --- Low-level wprs_v1 ABI & GC-pinned linear memory allocator ---

var (
	activeApp *App
	pinned    = map[uint32][]byte{}
)

func pinBytes(b []byte) uint64 {
	if len(b) == 0 {
		return 0
	}
	ptr := uint32(uintptr(unsafe.Pointer(&b[0])))
	pinned[ptr] = b
	return (uint64(ptr) << 32) | uint64(len(b))
}

//go:wasmexport wprs_alloc
func wprsAlloc(size uint32) uint32 {
	if size == 0 {
		return 0
	}
	buf := make([]byte, size)
	ptr := uint32(uintptr(unsafe.Pointer(&buf[0])))
	pinned[ptr] = buf
	return ptr
}

//go:wasmexport wprs_free
func wprsFree(ptr, _ uint32) {
	delete(pinned, ptr)
}

//go:wasmexport wprs_manifest
func wprsManifest() uint64 {
	if activeApp == nil {
		return pinBytes([]byte(`{"abi_version":1,"kind":"plugin","slug":"","name":"","version":"0.0.0"}`))
	}
	b, err := json.Marshal(activeApp.manifest)
	if err != nil {
		return 0
	}
	return pinBytes(b)
}

type dispatchRequest struct {
	Handler string         `json:"handler"`
	Payload map[string]any `json:"payload"`
}

type dispatchResponse struct {
	OK    bool   `json:"ok"`
	Data  any    `json:"data,omitempty"`
	Error string `json:"error,omitempty"`
}

//go:wasmexport wprs_dispatch
func wprsDispatch(ptr, length uint32) uint64 {
	raw, ok := pinned[ptr]
	if !ok || uint32(len(raw)) < length {
		return writeDispatchResp(dispatchResponse{OK: false, Error: "invalid guest buffer pointer"})
	}
	raw = raw[:length]
	var req dispatchRequest
	if err := json.Unmarshal(raw, &req); err != nil {
		return writeDispatchResp(dispatchResponse{OK: false, Error: "decode request: " + err.Error()})
	}
	if activeApp == nil {
		return writeDispatchResp(dispatchResponse{OK: false, Error: "wprs.App.Export() was not called in init()"})
	}
	fn, ok := activeApp.handlers[req.Handler]
	if !ok {
		return writeDispatchResp(dispatchResponse{OK: false, Error: "unknown handler: " + req.Handler})
	}
	if req.Payload == nil {
		req.Payload = map[string]any{}
	}
	data, err := fn(req.Payload)
	if err != nil {
		return writeDispatchResp(dispatchResponse{OK: false, Error: err.Error()})
	}
	return writeDispatchResp(dispatchResponse{OK: true, Data: data})
}

func writeDispatchResp(resp dispatchResponse) uint64 {
	b, err := json.Marshal(resp)
	if err != nil {
		return pinBytes([]byte(`{"ok":false,"error":"encode dispatch response"}`))
	}
	return pinBytes(b)
}

// RenderTemplate renders a Go `html/template` string with automatic context-aware
// XSS escaping and a built-in `safe` helper for trusted WordPress HTML (`wp_head`,
// `wp_footer`, `post.content`).
func RenderTemplate(tmplText string, data any) (string, error) {
	funcs := template.FuncMap{
		"safe": func(s any) template.HTML {
			if s == nil {
				return ""
			}
			return template.HTML(fmt.Sprint(s))
		},
	}
	t, err := template.New("wprs").Funcs(funcs).Parse(tmplText)
	if err != nil {
		return "", fmt.Errorf("parse html/template: %w", err)
	}
	var buf bytes.Buffer
	if err := t.Execute(&buf, data); err != nil {
		return "", fmt.Errorf("execute html/template: %w", err)
	}
	return buf.String(), nil
}

// Page wraps body HTML in a full WordPress HTML5 document with `<title>`,
// `wp_head`, `body_class`, and `wp_footer` wired automatically from `req["context"]`.
func Page(context map[string]any, body string) string {
	site, _ := context["site"].(map[string]any)
	post, _ := context["post"].(map[string]any)
	pt, _ := post["title"].(string)
	sn, _ := site["name"].(string)
	title := sn
	if pt != "" && sn != "" {
		title = pt + " — " + sn
	} else if pt != "" {
		title = pt
	}
	bodyClass, _ := context["body_class"].(string)
	wpHead, _ := context["wp_head"].(string)
	wpFooter, _ := context["wp_footer"].(string)
	return fmt.Sprintf(
		`<!doctype html><html lang="en"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" /><title>%s</title>%s</head><body class="%s">%s%s</body></html>`,
		stdhtml.EscapeString(title),
		wpHead,
		stdhtml.EscapeString(bodyClass),
		body,
		wpFooter,
	)
}
