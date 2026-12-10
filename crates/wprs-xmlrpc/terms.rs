//! XML-RPC term, tag, and category methods:
//! `_prepare_term`, `get_term_custom_fields`, `set_term_custom_fields`,
//! `wp_getTerm`, `wp_getTerms`, `wp_newTerm`, `wp_editTerm`, `wp_deleteTerm`,
//! `wp_getTags`, `wp_newCategory`, `wp_deleteCategory`, `wp_suggestCategories`,
//! `mw_getCategories` (`wp.getCategories` / `metaWeblog.getCategories`),
//! `mt_getCategoryList`.

use super::ixr_server::{
    CallOutcome, IxrError, is_wp_error, key, text, wp_error_code, wp_error_data, wp_error_message,
};
use super::server::{WpXmlrpcServer, extract_credentials};
use wprs_auth::capabilities::current_user_can;
use wprs_feeds::permalinks::{get_category_feed_link, get_tag_feed_link, get_term_link};
use wprs_formatting::deep::wp_unslash;
use wprs_formatting::escaping::esc_html;
use wprs_hooks::{apply_filters, do_action};
use wprs_model::meta::{self, MetaType};
use wprs_model::registry::taxonomy as core_taxonomy;
use wprs_model::taxonomy_api::TaxonomyRegistry;
use wprs_php::functions_php::maybe_serialize;
use wprs_php::{Key, PhpArray, Value};
use wprs_query::taxonomy_functions::{
    Output, add_term_meta, get_categories, get_tags, get_term, get_terms, has_term_meta,
};
use wprs_query::term_admin::wp_insert_category;
use wprs_query::term_writes::{wp_delete_term, wp_insert_term, wp_update_term};
use wprs_query::{QueryContext, Row};
use wprs_runtime::Ctx;

fn php_trim_bytes(bytes: &[u8]) -> &[u8] {
    wprs_auth::pluggable::php_trim(bytes)
}

fn php_empty_val(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) | Value::Int(0) => true,
        Value::Float(f) => *f == 0.0,
        Value::String(s) => s.is_empty() || s == b"0",
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn php_empty_bytes(bytes: &[u8]) -> bool {
    bytes.is_empty() || bytes == b"0"
}

fn row_field(row: &Row, col: &str) -> Vec<u8> {
    row.iter()
        .find(|(k, _)| k == col)
        .and_then(|(_, v)| v.clone())
        .unwrap_or_default()
}

fn term_prop(term: &Value, name: &str) -> Value {
    match term {
        Value::Array(a) => a.get(&key(name)).cloned().unwrap_or(Value::Null),
        Value::Object { properties, .. } => {
            properties.get(&key(name)).cloned().unwrap_or(Value::Null)
        }
        _ => Value::Null,
    }
}

fn term_to_row(term: &Value) -> Row {
    let cols = [
        "term_id",
        "name",
        "slug",
        "term_group",
        "term_taxonomy_id",
        "taxonomy",
        "description",
        "parent",
        "count",
    ];
    cols.iter()
        .map(|col| {
            (
                (*col).to_string(),
                Some(term_prop(term, col).to_string_bytes()),
            )
        })
        .collect()
}

/// `wp_xmlrpc_server::get_term_custom_fields( $term_id )`.
pub fn get_term_custom_fields(ctx: &mut Ctx, term_id: i64) -> Result<Value, String> {
    let rows = has_term_meta(ctx, term_id).map_err(|e| format!("{e:?}"))?;
    let mut custom_fields = PhpArray::new();
    let mut idx = 0_i64;
    if let Value::Array(list) = rows {
        for (_, meta) in list.iter() {
            if let Value::Array(m) = meta {
                let meta_key = m
                    .get(&key("meta_key"))
                    .map(Value::to_string_bytes)
                    .unwrap_or_default();
                let can = current_user_can(
                    ctx,
                    b"edit_term_meta",
                    &[Value::Int(term_id), Value::String(meta_key)],
                )
                .map_err(|e| format!("{e:?}"))?;
                if !can {
                    continue;
                }
                let mut item = PhpArray::new();
                item.insert(
                    key("id"),
                    m.get(&key("meta_id")).cloned().unwrap_or(Value::Null),
                );
                item.insert(
                    key("key"),
                    m.get(&key("meta_key")).cloned().unwrap_or(Value::Null),
                );
                item.insert(
                    key("value"),
                    m.get(&key("meta_value")).cloned().unwrap_or(Value::Null),
                );
                custom_fields.insert(Key::Int(idx), Value::Array(item));
                idx += 1;
            }
        }
    }
    Ok(Value::Array(custom_fields))
}

fn maybe_serialize_bytes(value: &Value) -> Vec<u8> {
    maybe_serialize(value).to_string_bytes()
}

fn tax_cap_bytes(ctx: &mut Ctx, tax_name: &str, cap: &str) -> Result<Vec<u8>, String> {
    let Some(obj) = wprs_rest::taxonomy_object(ctx, tax_name).map_err(|e| format!("{e:?}"))? else {
        return Ok(Vec::new());
    };
    Ok(match &obj.cap {
        Value::Object { properties, .. } | Value::Array(properties) => properties
            .get(&key(cap))
            .map(Value::to_string_bytes)
            .unwrap_or_default(),
        _ => Vec::new(),
    })
}

/// `wp_xmlrpc_server::set_term_custom_fields( $term_id, $fields )`.
pub fn set_term_custom_fields(
    ctx: &mut Ctx,
    reg: &TaxonomyRegistry,
    term_id: i64,
    fields: &Value,
) -> Result<(), String> {
    let Value::Array(list) = fields else {
        return Ok(());
    };
    let prefix = ctx.table_prefix();
    for (_, entry) in list.iter() {
        let Value::Array(meta) = entry else {
            continue;
        };
        if let Some(id_val) = meta.get(&key("id"))
            && !matches!(id_val, Value::Null)
        {
            let mid = id_val.to_int();
            let rows = if mid > 0 {
                ctx.query_rows(&format!(
                    "SELECT meta_id, term_id, meta_key, meta_value FROM {prefix}termmeta WHERE meta_id = {mid} LIMIT 1"
                ))
                .map_err(|e| e.to_string())?
            } else {
                Vec::new()
            };
            let Some(row) = rows.first() else {
                continue;
            };
            let row_term_id = Value::String(row_field(row, "term_id")).to_int();
            if row_term_id != term_id {
                continue;
            }
            let row_meta_key = row_field(row, "meta_key");
            if let Some(meta_key_val) = meta.get(&key("key"))
                && !matches!(meta_key_val, Value::Null)
            {
                let unslashed_key = wp_unslash(meta_key_val.clone()).to_string_bytes();
                if unslashed_key != row_meta_key {
                    continue;
                }
                let raw_val = meta.get(&key("value")).cloned().unwrap_or(Value::Null);
                let unslashed_val = wp_unslash(raw_val);
                if current_user_can(
                    ctx,
                    b"edit_term_meta",
                    &[Value::Int(term_id), Value::String(unslashed_key)],
                )
                .map_err(|e| format!("{e:?}"))?
                {
                    let stored = maybe_serialize_bytes(&unslashed_val);
                    let escaped = String::from_utf8_lossy(&wprs_db::esc_sql(&stored)).into_owned();
                    ctx.query_execute(&format!(
                        "UPDATE {prefix}termmeta SET meta_value = '{escaped}' WHERE meta_id = {mid}"
                    ))
                    .map_err(|e| e.to_string())?;
                    let _ = ctx.cache.delete(&Value::Int(row_term_id), b"term_meta");
                }
            } else if current_user_can(
                ctx,
                b"delete_term_meta",
                &[Value::Int(term_id), Value::String(row_meta_key)],
            )
            .map_err(|e| format!("{e:?}"))?
            {
                let _ =
                    meta::delete_by_mid(ctx, MetaType::Term, mid).map_err(|e| format!("{e:?}"))?;
                let _ = ctx.cache.delete(&Value::Int(row_term_id), b"term_meta");
            }
        } else {
            let meta_key = meta
                .get(&key("key"))
                .map(Value::to_string_bytes)
                .unwrap_or_default();
            if current_user_can(
                ctx,
                b"add_term_meta",
                &[Value::Int(term_id), Value::String(meta_key.clone())],
            )
            .map_err(|e| format!("{e:?}"))?
            {
                let meta_value = meta.get(&key("value")).cloned().unwrap_or(Value::Null);
                let _ = add_term_meta(
                    ctx,
                    reg,
                    &Value::Int(term_id),
                    &meta_key,
                    &meta_value,
                    false,
                )
                .map_err(|e| format!("{e:?}"))?;
            }
        }
    }
    Ok(())
}

/// `wp_xmlrpc_server::_prepare_term( $term )`.
pub fn prepare_term(ctx: &mut Ctx, term: &Value) -> Result<Value, String> {
    let mut map = match term {
        Value::Array(a) => a.clone(),
        Value::Object { properties, .. } => properties.clone(),
        _ => return Err("unexpected term value".into()),
    };

    let term_id = map.get(&key("term_id")).map_or(0, Value::to_int);
    for field_name in ["term_id", "term_group", "term_taxonomy_id", "parent"] {
        let s = map
            .get(&key(field_name))
            .map(Value::to_string_bytes)
            .unwrap_or_default();
        map.insert(key(field_name), Value::String(s));
    }
    let count = map.get(&key("count")).map_or(0, Value::to_int);
    map.insert(key("count"), Value::Int(count));
    let custom_fields = get_term_custom_fields(ctx, term_id)?;
    map.insert(key("custom_fields"), custom_fields);

    Ok(apply_filters(
        ctx,
        "xmlrpc_prepare_term",
        Value::Array(map),
        std::slice::from_ref(term),
    ))
}

/// `wp_xmlrpc_server::wp_getTerm( $args )`.
pub fn wp_get_term(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 5) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (taxonomy_bytes, term_id) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            arr.get(&Key::Int(4)).map_or(0, Value::to_int),
        ),
        _ => (Vec::new(), 0),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getTerm"), args.clone()]);

    let Some(tax) = core_taxonomy(&taxonomy_bytes) else {
        return CallOutcome::Fault(IxrError::new(403, "Invalid taxonomy."));
    };

    let reg = TaxonomyRegistry::with_core_defaults();
    let term = match get_term(
        ctx,
        &reg,
        &Value::Int(term_id),
        tax.name.as_bytes(),
        Output::ArrayA,
        b"raw",
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if is_wp_error(&term) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&term)));
    }
    if php_empty_val(&term) {
        return CallOutcome::Fault(IxrError::new(404, "Invalid term ID."));
    }

    match current_user_can(ctx, b"assign_term", &[Value::Int(term_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to assign this term.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    match prepare_term(ctx, &term) {
        Ok(v) => CallOutcome::Value(v),
        Err(e) => CallOutcome::Unsupported(e),
    }
}

/// `wp_xmlrpc_server::wp_getTerms( $args )`.
pub fn wp_get_terms(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 4) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (taxonomy_bytes, filter) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            match arr.get(&Key::Int(4)) {
                Some(Value::Array(f)) => f.clone(),
                _ => PhpArray::new(),
            },
        ),
        _ => (Vec::new(), PhpArray::new()),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.getTerms"), args.clone()]);

    let Some(tax) = core_taxonomy(&taxonomy_bytes) else {
        return CallOutcome::Fault(IxrError::new(403, "Invalid taxonomy."));
    };

    let assign_cap = match tax_cap_bytes(ctx, tax.name, "assign_terms") {
        Ok(c) => c,
        Err(e) => return CallOutcome::Unsupported(e),
    };
    match current_user_can(ctx, &assign_cap, &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to assign terms in this taxonomy.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let mut query = PhpArray::new();
    query.insert(key("taxonomy"), text(tax.name));

    if let Some(number) = filter.get(&key("number"))
        && !matches!(number, Value::Null)
    {
        query.insert(key("number"), Value::Int(number.to_int().saturating_abs()));
    }
    if let Some(offset) = filter.get(&key("offset"))
        && !matches!(offset, Value::Null)
    {
        query.insert(key("offset"), Value::Int(offset.to_int().saturating_abs()));
    }
    if let Some(orderby) = filter.get(&key("orderby"))
        && !matches!(orderby, Value::Null)
    {
        query.insert(key("orderby"), orderby.clone());
        if let Some(order) = filter.get(&key("order"))
            && !matches!(order, Value::Null)
        {
            query.insert(key("order"), order.clone());
        }
    }
    if let Some(hide_empty) = filter.get(&key("hide_empty"))
        && !matches!(hide_empty, Value::Null)
    {
        query.insert(key("hide_empty"), hide_empty.clone());
    } else {
        query.insert(key("get"), text("all"));
    }
    if let Some(search) = filter.get(&key("search"))
        && !matches!(search, Value::Null)
    {
        query.insert(key("search"), search.clone());
    }

    let reg = TaxonomyRegistry::with_core_defaults();
    let terms = match get_terms(ctx, &reg, &Value::Array(query), &Value::String(Vec::new())) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if is_wp_error(&terms) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&terms)));
    }

    let mut out = PhpArray::new();
    if let Value::Array(list) = terms {
        for (idx, (_, term)) in (0_i64..).zip(list.iter()) {
            match prepare_term(ctx, term) {
                Ok(prepared) => out.insert(Key::Int(idx), prepared),
                Err(e) => return CallOutcome::Unsupported(e),
            }
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::wp_newTerm( $args )`.
pub fn wp_new_term(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 4) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let content_struct = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(s)) => s.clone(),
            _ => PhpArray::new(),
        },
        _ => PhpArray::new(),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.newTerm"), args.clone()]);

    let taxonomy_bytes = content_struct
        .get(&key("taxonomy"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let Some(tax) = core_taxonomy(&taxonomy_bytes) else {
        return CallOutcome::Fault(IxrError::new(403, "Invalid taxonomy."));
    };

    let edit_cap = match tax_cap_bytes(ctx, tax.name, "edit_terms") {
        Ok(c) => c,
        Err(e) => return CallOutcome::Unsupported(e),
    };
    match current_user_can(ctx, &edit_cap, &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to create terms in this taxonomy.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let mut term_data = PhpArray::new();
    let raw_name = content_struct
        .get(&key("name"))
        .map(Value::to_string_bytes)
        .unwrap_or_default();
    let trimmed_name = php_trim_bytes(&raw_name).to_vec();
    if php_empty_bytes(&trimmed_name) {
        return CallOutcome::Fault(IxrError::new(403, "The term name cannot be empty."));
    }
    term_data.insert(key("name"), Value::String(trimmed_name.clone()));

    let reg = TaxonomyRegistry::with_core_defaults();
    if let Some(parent_val) = content_struct.get(&key("parent"))
        && !matches!(parent_val, Value::Null)
    {
        if !tax.hierarchical {
            return CallOutcome::Fault(IxrError::new(403, "This taxonomy is not hierarchical."));
        }
        let parent_term_id = parent_val.to_int();
        let parent_term = match get_term(
            ctx,
            &reg,
            &Value::Int(parent_term_id),
            tax.name.as_bytes(),
            Output::Object,
            b"raw",
        ) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        if is_wp_error(&parent_term) {
            return CallOutcome::Fault(IxrError::new(500, wp_error_message(&parent_term)));
        }
        if php_empty_val(&parent_term) {
            return CallOutcome::Fault(IxrError::new(403, "Parent term does not exist."));
        }
        term_data.insert(key("parent"), parent_val.clone());
    }

    if let Some(desc) = content_struct.get(&key("description"))
        && !matches!(desc, Value::Null)
    {
        term_data.insert(key("description"), desc.clone());
    }
    if let Some(slug) = content_struct.get(&key("slug"))
        && !matches!(slug, Value::Null)
    {
        term_data.insert(key("slug"), slug.clone());
    }

    let term = match wp_insert_term(
        ctx,
        &reg,
        &Value::String(trimmed_name),
        tax.name.as_bytes(),
        &Value::Array(term_data),
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if is_wp_error(&term) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&term)));
    }
    if php_empty_val(&term) {
        return CallOutcome::Fault(IxrError::new(500, "Sorry, the term could not be created."));
    }

    let new_term_id = term_prop(&term, "term_id").to_int();
    if let Some(custom_fields) = content_struct.get(&key("custom_fields"))
        && !matches!(custom_fields, Value::Null)
        && let Err(e) = set_term_custom_fields(ctx, &reg, new_term_id, custom_fields)
    {
        return CallOutcome::Unsupported(e);
    }

    CallOutcome::Value(Value::String(new_term_id.to_string().into_bytes()))
}

/// `wp_xmlrpc_server::wp_editTerm( $args )`.
pub fn wp_edit_term(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 5) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (term_id, content_struct) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).map_or(0, Value::to_int),
            match arr.get(&Key::Int(4)) {
                Some(Value::Array(s)) => s.clone(),
                _ => PhpArray::new(),
            },
        ),
        _ => (0, PhpArray::new()),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.editTerm"), args.clone()]);

    let Some(tax_val) = content_struct
        .get(&key("taxonomy"))
        .filter(|v| !matches!(v, Value::Null))
    else {
        return CallOutcome::Fault(IxrError::new(403, "Invalid taxonomy."));
    };
    let taxonomy_bytes = tax_val.to_string_bytes();
    let Some(tax) = core_taxonomy(&taxonomy_bytes) else {
        return CallOutcome::Fault(IxrError::new(403, "Invalid taxonomy."));
    };

    let reg = TaxonomyRegistry::with_core_defaults();
    let existing = match get_term(
        ctx,
        &reg,
        &Value::Int(term_id),
        tax.name.as_bytes(),
        Output::Object,
        b"raw",
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if is_wp_error(&existing) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&existing)));
    }
    if php_empty_val(&existing) {
        return CallOutcome::Fault(IxrError::new(404, "Invalid term ID."));
    }

    match current_user_can(ctx, b"edit_term", &[Value::Int(term_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to edit this term.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let mut term_data = PhpArray::new();
    if let Some(name_val) = content_struct.get(&key("name"))
        && !matches!(name_val, Value::Null)
    {
        let trimmed = php_trim_bytes(&name_val.to_string_bytes()).to_vec();
        if php_empty_bytes(&trimmed) {
            return CallOutcome::Fault(IxrError::new(403, "The term name cannot be empty."));
        }
        term_data.insert(key("name"), Value::String(trimmed));
    }

    if let Some(parent_val) = content_struct.get(&key("parent"))
        && !php_empty_val(parent_val)
    {
        if !tax.hierarchical {
            return CallOutcome::Fault(IxrError::new(
                403,
                "Cannot set parent term, taxonomy is not hierarchical.",
            ));
        }
        let parent_term_id = parent_val.to_int();
        let parent_term = match get_term(
            ctx,
            &reg,
            &Value::Int(parent_term_id),
            tax.name.as_bytes(),
            Output::Object,
            b"raw",
        ) {
            Ok(v) => v,
            Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
        };
        if is_wp_error(&parent_term) {
            return CallOutcome::Fault(IxrError::new(500, wp_error_message(&parent_term)));
        }
        if php_empty_val(&parent_term) {
            return CallOutcome::Fault(IxrError::new(403, "Parent term does not exist."));
        }
        term_data.insert(key("parent"), parent_val.clone());
    }

    if let Some(desc) = content_struct.get(&key("description"))
        && !matches!(desc, Value::Null)
    {
        term_data.insert(key("description"), desc.clone());
    }
    if let Some(slug) = content_struct.get(&key("slug"))
        && !matches!(slug, Value::Null)
    {
        term_data.insert(key("slug"), slug.clone());
    }

    let updated = match wp_update_term(
        ctx,
        &reg,
        term_id,
        tax.name.as_bytes(),
        &Value::Array(term_data),
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if is_wp_error(&updated) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&updated)));
    }
    if php_empty_val(&updated) {
        return CallOutcome::Fault(IxrError::new(500, "Sorry, editing the term failed."));
    }

    if let Some(custom_fields) = content_struct.get(&key("custom_fields"))
        && !matches!(custom_fields, Value::Null)
        && let Err(e) = set_term_custom_fields(ctx, &reg, term_id, custom_fields)
    {
        return CallOutcome::Unsupported(e);
    }

    CallOutcome::Value(Value::Bool(true))
}

/// `wp_xmlrpc_server::wp_deleteTerm( $args )`.
pub fn wp_delete_term_method(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    if let Err(err) = server.minimum_args(&args, 5) {
        return CallOutcome::Fault(err);
    }
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (taxonomy_bytes, term_id) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3))
                .map(Value::to_string_bytes)
                .unwrap_or_default(),
            arr.get(&Key::Int(4)).map_or(0, Value::to_int),
        ),
        _ => (Vec::new(), 0),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.deleteTerm"), args.clone()]);

    let Some(tax) = core_taxonomy(&taxonomy_bytes) else {
        return CallOutcome::Fault(IxrError::new(403, "Invalid taxonomy."));
    };

    let reg = TaxonomyRegistry::with_core_defaults();
    let existing = match get_term(
        ctx,
        &reg,
        &Value::Int(term_id),
        tax.name.as_bytes(),
        Output::Object,
        b"raw",
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };
    if is_wp_error(&existing) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&existing)));
    }
    if php_empty_val(&existing) {
        return CallOutcome::Fault(IxrError::new(404, "Invalid term ID."));
    }

    match current_user_can(ctx, b"delete_term", &[Value::Int(term_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to delete this term.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let result = match wp_delete_term(
        ctx,
        &reg,
        term_id,
        tax.name.as_bytes(),
        &Value::Array(PhpArray::new()),
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if is_wp_error(&result) {
        return CallOutcome::Fault(IxrError::new(500, wp_error_message(&result)));
    }
    if !result.to_bool() {
        return CallOutcome::Fault(IxrError::new(500, "Sorry, deleting the term failed."));
    }

    CallOutcome::Value(result)
}

/// `wp_xmlrpc_server::wp_getTags( $args )`.
pub fn wp_get_tags(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you must be able to edit posts on this site in order to view tags.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    // Legacy action name in wp-includes/class-wp-xmlrpc-server.php.
    do_action(ctx, "xmlrpc_call", &[text("wp.getKeywords"), args.clone()]);

    let reg = TaxonomyRegistry::with_core_defaults();
    let all_tags = match get_tags(ctx, &reg, &Value::String(Vec::new())) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut tags = PhpArray::new();
    if let Value::Array(list) = all_tags {
        for (idx, (_, tag)) in (0_i64..).zip(list.iter()) {
            let tid = term_prop(tag, "term_id").to_int();
            let row = term_to_row(tag);
            let html_url = match get_term_link(ctx, &row) {
                Ok(u) => match esc_html(ctx, &u) {
                    Ok(v) => v.to_string_bytes(),
                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                },
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            };
            let rss_url = match get_tag_feed_link(ctx, tid) {
                Ok(Some(u)) => match esc_html(ctx, &u) {
                    Ok(v) => v.to_string_bytes(),
                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                },
                Ok(None) => Vec::new(),
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            };

            let mut entry = PhpArray::new();
            entry.insert(key("tag_id"), Value::Int(tid));
            entry.insert(
                key("name"),
                Value::String(term_prop(tag, "name").to_string_bytes()),
            );
            entry.insert(key("count"), Value::Int(term_prop(tag, "count").to_int()));
            entry.insert(
                key("slug"),
                Value::String(term_prop(tag, "slug").to_string_bytes()),
            );
            entry.insert(key("html_url"), Value::String(html_url));
            entry.insert(key("rss_url"), Value::String(rss_url));
            tags.insert(Key::Int(idx), Value::Array(entry));
        }
    }

    CallOutcome::Value(Value::Array(tags))
}

/// `wp_xmlrpc_server::wp_newCategory( $args )`.
pub fn wp_new_category(server: &mut WpXmlrpcServer, ctx: &mut Ctx, mut args: Value) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let category = match &args {
        Value::Array(arr) => match arr.get(&Key::Int(3)) {
            Some(Value::Array(c)) => c.clone(),
            _ => PhpArray::new(),
        },
        _ => PhpArray::new(),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(ctx, "xmlrpc_call", &[text("wp.newCategory"), args.clone()]);

    match current_user_can(ctx, b"manage_categories", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to add a category.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let slug = match category.get(&key("slug")) {
        Some(v) if !php_empty_val(v) => v.clone(),
        _ => text(""),
    };
    let parent_id = match category.get(&key("parent_id")) {
        Some(v) if !matches!(v, Value::Null) => v.clone(),
        _ => text(""),
    };
    let description = match category.get(&key("description")) {
        Some(v) if !php_empty_val(v) => v.clone(),
        _ => text(""),
    };
    let name = category
        .get(&key("name"))
        .cloned()
        .unwrap_or_else(|| text(""));

    let mut new_category = PhpArray::new();
    new_category.insert(key("cat_name"), name);
    new_category.insert(key("category_nicename"), slug);
    new_category.insert(key("category_parent"), parent_id);
    new_category.insert(key("category_description"), description);

    let reg = TaxonomyRegistry::with_core_defaults();
    let cat_id = match wp_insert_category(ctx, &reg, &Value::Array(new_category), true) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if is_wp_error(&cat_id) {
        if wp_error_code(&cat_id).as_deref() == Some(b"term_exists") {
            let existing_id = wp_error_data(&cat_id).map_or(0, |v| v.to_int());
            return CallOutcome::Value(Value::Int(existing_id));
        }
        return CallOutcome::Fault(IxrError::new(
            500,
            "Sorry, the category could not be created.",
        ));
    }

    let id = cat_id.to_int();
    if id == 0 {
        return CallOutcome::Fault(IxrError::new(
            500,
            "Sorry, the category could not be created.",
        ));
    }

    do_action(
        ctx,
        "xmlrpc_call_success_wp_newCategory",
        &[Value::Int(id), args],
    );

    CallOutcome::Value(Value::Int(id))
}

/// `wp_xmlrpc_server::wp_deleteCategory( $args )`.
pub fn wp_delete_category(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let category_id = match &args {
        Value::Array(arr) => arr.get(&Key::Int(3)).map_or(0, Value::to_int),
        _ => 0,
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.deleteCategory"), args.clone()],
    );

    match current_user_can(ctx, b"delete_term", &[Value::Int(category_id)]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you are not allowed to delete this category.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    let reg = TaxonomyRegistry::with_core_defaults();
    let status = match wp_delete_term(
        ctx,
        &reg,
        category_id,
        b"category",
        &Value::Array(PhpArray::new()),
    ) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    if status == Value::Bool(true) {
        do_action(
            ctx,
            "xmlrpc_call_success_wp_deleteCategory",
            &[Value::Int(category_id), args],
        );
    }

    CallOutcome::Value(status)
}

/// `wp_xmlrpc_server::wp_suggestCategories( $args )`.
pub fn wp_suggest_categories(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);
    let (category, max_results) = match &args {
        Value::Array(arr) => (
            arr.get(&Key::Int(3)).cloned().unwrap_or_else(|| text("")),
            arr.get(&Key::Int(4)).map_or(0, Value::to_int),
        ),
        _ => (text(""), 0),
    };

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you must be able to edit posts on this site in order to view categories.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("wp.suggestCategories"), args.clone()],
    );

    let mut query = PhpArray::new();
    query.insert(key("get"), text("all"));
    query.insert(key("number"), Value::Int(max_results));
    query.insert(key("name__like"), category);

    let reg = TaxonomyRegistry::with_core_defaults();
    let cats = match get_categories(ctx, &reg, &Value::Array(query)) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut suggestions = PhpArray::new();
    if let Value::Array(list) = cats {
        for (idx, (_, cat)) in (0_i64..).zip(list.iter()) {
            let mut entry = PhpArray::new();
            entry.insert(
                key("category_id"),
                Value::Int(term_prop(cat, "term_id").to_int()),
            );
            entry.insert(
                key("category_name"),
                Value::String(term_prop(cat, "name").to_string_bytes()),
            );
            suggestions.insert(Key::Int(idx), Value::Array(entry));
        }
    }
    CallOutcome::Value(Value::Array(suggestions))
}

/// `wp_xmlrpc_server::mw_getCategories( $args )` (`wp.getCategories` & `metaWeblog.getCategories`).
pub fn mw_get_categories(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you must be able to edit posts on this site in order to view categories.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("metaWeblog.getCategories"), args.clone()],
    );

    let mut query = PhpArray::new();
    query.insert(key("get"), text("all"));

    let reg = TaxonomyRegistry::with_core_defaults();
    let cats = match get_categories(ctx, &reg, &Value::Array(query)) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut out = PhpArray::new();
    if let Value::Array(list) = cats {
        for (idx, (_, cat)) in (0_i64..).zip(list.iter()) {
            let cid = term_prop(cat, "term_id").to_int();
            let parent_id = term_prop(cat, "parent").to_int();
            let name = term_prop(cat, "name").to_string_bytes();
            let description = term_prop(cat, "description").to_string_bytes();
            let row = term_to_row(cat);

            let html_url = match get_term_link(ctx, &row) {
                Ok(u) => match esc_html(ctx, &u) {
                    Ok(v) => v.to_string_bytes(),
                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                },
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            };
            let rss_url = match get_category_feed_link(ctx, cid) {
                Ok(Some(u)) => match esc_html(ctx, &u) {
                    Ok(v) => v.to_string_bytes(),
                    Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
                },
                Ok(None) => Vec::new(),
                Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
            };

            let mut entry = PhpArray::new();
            entry.insert(key("categoryId"), Value::Int(cid));
            entry.insert(key("parentId"), Value::Int(parent_id));
            entry.insert(key("description"), Value::String(name.clone()));
            entry.insert(key("categoryDescription"), Value::String(description));
            entry.insert(key("categoryName"), Value::String(name));
            entry.insert(key("htmlUrl"), Value::String(html_url));
            entry.insert(key("rssUrl"), Value::String(rss_url));
            out.insert(Key::Int(idx), Value::Array(entry));
        }
    }
    CallOutcome::Value(Value::Array(out))
}

/// `wp_xmlrpc_server::mt_getCategoryList( $args )`.
pub fn mt_get_category_list(
    server: &mut WpXmlrpcServer,
    ctx: &mut Ctx,
    mut args: Value,
) -> CallOutcome {
    WpXmlrpcServer::escape(&mut args);
    let (username, password) = extract_credentials(&args, 1, 2);

    if let Err(fail) = server.login(ctx, &username, &password) {
        return fail.into_outcome();
    }

    match current_user_can(ctx, b"edit_posts", &[]) {
        Ok(true) => {}
        Ok(false) => {
            return CallOutcome::Fault(IxrError::new(
                401,
                "Sorry, you must be able to edit posts on this site in order to view categories.",
            ));
        }
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    }

    do_action(
        ctx,
        "xmlrpc_call",
        &[text("mt.getCategoryList"), args.clone()],
    );

    let mut query = PhpArray::new();
    query.insert(key("hide_empty"), Value::Int(0));
    query.insert(key("hierarchical"), Value::Int(0));

    let reg = TaxonomyRegistry::with_core_defaults();
    let cats = match get_categories(ctx, &reg, &Value::Array(query)) {
        Ok(v) => v,
        Err(e) => return CallOutcome::Unsupported(format!("{e:?}")),
    };

    let mut out = PhpArray::new();
    if let Value::Array(list) = cats {
        for (idx, (_, cat)) in (0_i64..).zip(list.iter()) {
            let mut entry = PhpArray::new();
            entry.insert(
                key("categoryId"),
                Value::Int(term_prop(cat, "term_id").to_int()),
            );
            entry.insert(
                key("categoryName"),
                Value::String(term_prop(cat, "name").to_string_bytes()),
            );
            out.insert(Key::Int(idx), Value::Array(entry));
        }
    }
    CallOutcome::Value(Value::Array(out))
}
