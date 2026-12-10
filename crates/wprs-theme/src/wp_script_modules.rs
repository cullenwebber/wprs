//! class-wp-script-modules.php for the front end of block themes: the
//! modules registered by script-modules.php::wp_default_script_modules()
//! from the pinned asset manifest, the request's queue and printing in
//! wp_head and wp_footer.
use crate::{ThemeContext, ThemeError};
use wprs_html::tag_processor::{AttributeValue, TagProcessor};
use wprs_scripts::modules::{Module, get, registry};

fn unsupported<T>(what: &str) -> Result<T, ThemeError> {
    Err(ThemeError::Unsupported(what.into()))
}

/// wp_enqueue_script_module( $id ) for a registered module.
pub fn enqueue<C: ThemeContext>(ctx: &mut C, id: &str) {
    let queue = &mut ctx.theme_state().script_modules;
    if !queue.iter().any(|q| q == id) {
        queue.push(id.to_string());
    }
}

/// get_dependencies(): breadth first, registered dependencies only.
fn dependencies(ids: &[String], static_only: bool) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut queue: std::collections::VecDeque<String> = ids.iter().cloned().collect();
    while let Some(id) = queue.pop_front() {
        let Some(module) = get(&id) else { continue };
        for (dep, kind) in &module.dependencies {
            if (kind == "static" || !static_only) && !all.contains(dep) && get(dep).is_some() {
                all.push(dep.clone());
                queue.push_back(dep.clone());
            }
        }
    }
    all
}

/// The import map's module ids for a queue.
pub fn import_ids(queue: &[String]) -> Vec<String> {
    dependencies(queue, false)
}

/// get_sorted_dependencies(): each id after its dependencies; ids with
/// missing dependencies are left out.
fn sorted(ids: &[String], static_only: bool) -> Vec<String> {
    fn visit(id: &str, static_only: bool, out: &mut Vec<String>) -> bool {
        if out.iter().any(|o| o == id) {
            return true;
        }
        let Some(module) = get(id) else { return false };
        let deps: Vec<&String> = module
            .dependencies
            .iter()
            .filter(|(_, kind)| kind == "static" || !static_only)
            .map(|(d, _)| d)
            .collect();
        if deps.iter().any(|d| get(d).is_none()) {
            return false;
        }
        for dep in deps {
            if !visit(dep, static_only, out) {
                return false;
            }
        }
        out.push(id.to_string());
        true
    }
    let mut out = Vec::new();
    for id in ids {
        visit(id, static_only, &mut out);
    }
    out
}

/// get_recursive_dependents().
fn recursive_dependents(id: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut queue = std::collections::VecDeque::from([id.to_string()]);
    let mut processed: Vec<String> = Vec::new();
    while let Some(current) = queue.pop_front() {
        if get(&current).is_none() || processed.contains(&current) {
            continue;
        }
        processed.push(current.clone());
        for module in registry() {
            if module.dependencies.iter().any(|(d, _)| *d == current) && !out.contains(&module.id) {
                out.push(module.id.clone());
                queue.push_back(module.id.clone());
            }
        }
    }
    out
}

/// get_highest_fetchpriority() over low < auto < high.
fn highest(ids: &[String]) -> &'static str {
    let rank = |p: &str| match p {
        "low" => 0,
        "auto" => 1,
        _ => 2,
    };
    let mut best = "low";
    for id in ids {
        if let Some(m) = get(id)
            && rank(m.fetchpriority) > rank(best)
        {
            best = m.fetchpriority;
        }
    }
    best
}

fn src<C: ThemeContext>(ctx: &mut C, module: &Module) -> Result<Vec<u8>, ThemeError> {
    let path = module
        .src
        .strip_prefix("{{site_url}}/")
        .expect("pinned module URL");
    let path = match &module.version {
        Some(version) => format!("{path}?ver={version}"),
        None => path.into(),
    };
    crate::page::site_url(ctx, &path)
}

fn json_string(s: &[u8], out: &mut Vec<u8>) -> Result<(), ThemeError> {
    if !s.is_ascii() {
        return unsupported("non-ASCII import map URL");
    }
    out.push(b'"');
    for &c in s {
        match c {
            b'"' => out.extend(b"\\\""),
            b'\\' => out.extend(b"\\\\"),
            b'<' => out.extend(b"\\u003C"),
            b'>' => out.extend(b"\\u003E"),
            c if c < 0x20 => out.extend(format!("\\u{c:04x}").as_bytes()),
            c => out.push(c),
        }
    }
    out.push(b'"');
    Ok(())
}

/// Whether the module prints in wp_head. Enqueued footer dependencies can
/// defer a head module to wp_footer.
fn in_head(id: &str, queue: &[String]) -> bool {
    get(id).is_some_and(|module| !module.in_footer)
        && !dependencies(&[id.to_string()], false)
            .iter()
            .any(|dep| queue.contains(dep) && get(dep).is_some_and(|module| module.in_footer))
}

/// wp_head prints the import map, head modules and static dependency preloads.
pub fn head<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let queue = ctx.theme_state().script_modules.clone();
    if queue.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = import_map(ctx, &queue)?;
    // print_head_enqueued_script_modules.
    for id in sorted(&queue, false) {
        if queue.contains(&id) && in_head(&id, &queue) {
            out.extend(module_tag(ctx, &queue, &id)?);
        }
    }
    out.extend(preloads(ctx, &queue)?);
    Ok(out)
}

/// A classic theme prints everything in wp_footer, since the modules the
/// blocks use are only known after the template rendered: the import map,
/// every enqueued module, then the preloads (add_hooks() positions).
pub fn classic_footer<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let queue = ctx.theme_state().script_modules.clone();
    if queue.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = import_map(ctx, &queue)?;
    for id in sorted(&queue, false) {
        if queue.contains(&id) {
            out.extend(module_tag(ctx, &queue, &id)?);
        }
    }
    out.extend(preloads(ctx, &queue)?);
    Ok(out)
}

/// print_import_map.
fn import_map<C: ThemeContext>(ctx: &mut C, queue: &[String]) -> Result<Vec<u8>, ThemeError> {
    for hook in [
        "script_module_loader_src",
        "wp_script_attributes",
        "wp_inline_script_attributes",
    ] {
        if ctx.hooks().has(hook, None, None).to_bool() {
            return unsupported(&format!("{hook} callbacks for script modules"));
        }
    }
    let mut out = Vec::new();
    // print_import_map: the queue's dependencies (static and dynamic).
    let imports = dependencies(queue, false);
    if imports.iter().any(|id| id == "@wordpress/a11y")
        || queue.iter().any(|id| id == "@wordpress/a11y")
    {
        return unsupported("print_a11y_script_module_html");
    }
    if !imports.is_empty() {
        let mut json = b"{\"imports\":{".to_vec();
        for (i, id) in imports.iter().enumerate() {
            if i > 0 {
                json.push(b',');
            }
            json_string(id.as_bytes(), &mut json)?;
            json.push(b':');
            let module = get(id).expect("registered");
            json_string(&src(ctx, module)?, &mut json)?;
        }
        json.extend(b"}}");
        out.extend(b"<script id=\"wp-importmap\" type=\"importmap\">\n");
        out.extend(json);
        out.extend(b"\n</script>\n");
    }
    Ok(out)
}

/// print_script_module_preloads.
fn preloads<C: ThemeContext>(ctx: &mut C, queue: &[String]) -> Result<Vec<u8>, ThemeError> {
    let mut out = Vec::new();
    for id in sorted(queue, true) {
        if queue.contains(&id) {
            continue;
        }
        let module = get(&id).expect("registered");
        let raw = src(ctx, module)?;
        let href = wprs_feeds::content::esc_url(ctx, &raw)?;
        let dependents: Vec<String> = recursive_dependents(&id)
            .into_iter()
            .filter(|d| queue.contains(d))
            .collect();
        let priority = highest(&dependents);
        out.extend(b"<link rel=\"modulepreload\" href=\"");
        out.extend(href);
        out.extend(b"\" id=\"");
        out.extend(wprs_feeds::content::esc_attr(
            ctx,
            format!("{id}-js-modulepreload").as_bytes(),
        )?);
        out.push(b'"');
        if priority != "auto" {
            out.extend(format!(" fetchpriority=\"{priority}\"").as_bytes());
        }
        if priority != module.fetchpriority && module.fetchpriority != "auto" {
            out.extend(format!(" data-wp-fetchpriority=\"{}\"", module.fetchpriority).as_bytes());
        }
        out.extend(b">\n");
    }
    Ok(out)
}

/// print_enqueued_script_modules at wp_footer.
pub fn footer<C: ThemeContext>(ctx: &mut C) -> Result<Vec<u8>, ThemeError> {
    let queue = ctx.theme_state().script_modules.clone();
    let mut out = Vec::new();
    for id in sorted(&queue, false) {
        if queue.contains(&id) && !in_head(&id, &queue) {
            out.extend(module_tag(ctx, &queue, &id)?);
        }
    }
    Ok(out)
}

fn module_tag<C: ThemeContext>(
    ctx: &mut C,
    queue: &[String],
    id: &str,
) -> Result<Vec<u8>, ThemeError> {
    let module = get(id).expect("registered");
    let src = src(ctx, module)?;
    let dependents: Vec<String> = recursive_dependents(id)
        .into_iter()
        .filter(|d| queue.contains(d))
        .chain(std::iter::once(id.to_string()))
        .collect();
    let priority = highest(&dependents);
    // wp_get_script_tag: attributes set in array order on '<script>'.
    let mut tag = TagProcessor::new(b"<script></script>".to_vec());
    tag.next_tag(None);
    tag.set_attribute(b"type", AttributeValue::Text(b"module".to_vec()));
    tag.set_attribute(b"src", AttributeValue::Text(src));
    tag.set_attribute(
        b"id",
        AttributeValue::Text(format!("{id}-js-module").into_bytes()),
    );
    if priority != "auto" {
        tag.set_attribute(
            b"fetchpriority",
            AttributeValue::Text(priority.as_bytes().to_vec()),
        );
    }
    if priority != module.fetchpriority {
        tag.set_attribute(
            b"data-wp-fetchpriority",
            AttributeValue::Text(module.fetchpriority.as_bytes().to_vec()),
        );
    }
    if id.starts_with("@wordpress/block-library") {
        tag.set_attribute(
            b"data-wp-router-options",
            AttributeValue::Text(b"{\"loadOnClientNavigation\":true}".to_vec()),
        );
    }
    let mut out = tag.get_updated_html();
    out.push(b'\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_navigation_view() {
        let nav = get("@wordpress/block-library/navigation/view").unwrap();
        assert!(nav.src.ends_with("/block-library/navigation/view.min.js"));
        assert_eq!(nav.version.as_deref(), Some("5381c0a3642be76565c7"));
        assert_eq!(
            nav.dependencies,
            vec![("@wordpress/interactivity".to_string(), "static".to_string())]
        );
        assert_eq!(nav.fetchpriority, "low");
        let interactivity = get("@wordpress/interactivity").unwrap();
        assert!(interactivity.src.ends_with("/interactivity/index.min.js"));
        assert_eq!(
            interactivity.version.as_deref(),
            Some("0c838873c424e941c437")
        );
    }
}
