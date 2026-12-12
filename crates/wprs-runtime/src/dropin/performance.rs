use super::html_escape;
use crate::Ctx;
use std::fmt::Write;
use std::sync::Arc;
use wprs_sdk::{AdminPageMeta, AdminPageRegistration, AdminPageResponse};
use wprs_wasm::{ExtensionKind, LoadedWasmModule, engine::DispatchStats};

#[derive(Default)]
struct ActiveModules(Vec<(ExtensionKind, Arc<LoadedWasmModule>)>);

pub(super) fn register(ctx: &mut Ctx, kind: ExtensionKind, module: Arc<LoadedWasmModule>) {
    let modules = ctx.theme.features.get_mut::<ActiveModules>();
    modules.0.push((kind, module));
    if modules.0.len() == 1 {
        wprs_sdk::register_admin_page(ctx, page());
    }
}

fn page() -> AdminPageRegistration<Ctx> {
    AdminPageRegistration {
        meta: AdminPageMeta {
            slug: "wprs-wasm-performance".into(),
            parent_slug: Some("tools.php".into()),
            page_title: "WASM Performance".into(),
            menu_title: "WASM Performance".into(),
            capability: "manage_options".into(),
            position: 90,
            ..Default::default()
        },
        handler: Arc::new(|ctx, _| {
            let modules = ctx.theme.features.get_mut::<ActiveModules>();
            AdminPageResponse::Html(render(
                modules
                    .0
                    .iter()
                    .map(|(kind, module)| (*kind, module.slug.as_str(), module.dispatch_stats())),
            ))
        }),
    }
}

fn render<'a>(rows: impl Iterator<Item = (ExtensionKind, &'a str, DispatchStats)>) -> String {
    let mut html = String::from(
        r#"<div class="wrap"><h1>WASM Performance</h1>
<p>Active plugins and themes on this server process. Timings include host calls and failed dispatches. Counters reset when a module reloads or the server restarts.</p>
<table class="widefat striped"><thead><tr><th scope="col">Extension</th><th scope="col">Type</th><th scope="col">Calls</th><th scope="col">Errors</th><th scope="col">Total (ms)</th><th scope="col">Average (ms)</th><th scope="col">Slowest (ms)</th></tr></thead><tbody>"#,
    );
    for (kind, slug, stats) in rows {
        let label = match kind {
            ExtensionKind::Plugin => "Plugin",
            ExtensionKind::Theme => "Theme",
        };
        let total = stats.total.as_secs_f64() * 1000.0;
        let average = total / stats.calls.max(1) as f64;
        let slowest = stats.slowest.as_secs_f64() * 1000.0;
        write!(
            html,
            r#"<tr><th scope="row">{}</th><td>{label}</td><td>{}</td><td>{}</td><td>{total:.3}</td><td>{average:.3}</td><td>{slowest:.3}</td></tr>"#,
            html_escape(slug),
            stats.calls,
            stats.errors,
        )
        .expect("writing to String");
    }
    html.push_str("</tbody></table></div>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tools_page_requires_manage_options() {
        let meta = page().meta;
        assert_eq!(meta.parent_slug.as_deref(), Some("tools.php"));
        assert_eq!(meta.capability, "manage_options");
    }

    #[test]
    fn same_slug_plugin_and_theme_have_separate_escaped_rows() {
        let stats = DispatchStats {
            calls: 2,
            errors: 1,
            total: Duration::from_micros(3500),
            slowest: Duration::from_millis(3),
        };
        let html = render(
            [
                (ExtensionKind::Plugin, "<shared>", stats),
                (ExtensionKind::Theme, "<shared>", DispatchStats::default()),
            ]
            .into_iter(),
        );
        assert_eq!(html.matches("&lt;shared&gt;").count(), 2);
        assert!(!html.contains("<shared>"));
        assert!(html.contains(
            "<td>Plugin</td><td>2</td><td>1</td><td>3.500</td><td>1.750</td><td>3.000</td>"
        ));
        assert!(html.contains("<td>Theme</td><td>0</td><td>0</td><td>0.000</td>"));
    }
}
