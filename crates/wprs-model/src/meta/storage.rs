//! wp-includes/meta.php::add_metadata and update_metadata, for user, post,
//! term and comment meta.
//! The metadata object cache, `prev_value` matching and registered-meta
//! defaults are not ported; reads go to the database on each call.
use crate::{Field, ModelError, RowContext, take_deferred};
use wprs_hooks::{HookContext, apply_filters, do_action};
use wprs_php::{Key, PhpArray, Value, decode_stored, encode_stored};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetaType {
    User,
    /// Post meta. Its object subtype is the post's type.
    Post,
    /// Term meta. Its object subtype is the term's taxonomy.
    Term,
    /// Comment meta. Its object subtype is 'comment'.
    Comment,
}
impl MetaType {
    fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Post => "post",
            Self::Term => "term",
            Self::Comment => "comment",
        }
    }
    fn table(self) -> &'static str {
        match self {
            Self::User => "usermeta",
            Self::Post => "postmeta",
            Self::Term => "termmeta",
            Self::Comment => "commentmeta",
        }
    }
    fn object_column(self) -> &'static str {
        match self {
            Self::User => "user_id",
            Self::Post => "post_id",
            Self::Term => "term_id",
            Self::Comment => "comment_id",
        }
    }
    fn id_column(self) -> &'static str {
        match self {
            Self::User => "umeta_id",
            Self::Post | Self::Term | Self::Comment => "meta_id",
        }
    }
}

/// meta.php::get_object_subtype: an existing user's subtype is 'user', a
/// post's is its post type ('' when it does not exist), and a term's is its taxonomy ('' when the term
/// does not exist).
fn subtype<C: RowContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
) -> Result<Vec<u8>, ModelError> {
    Ok(match ty {
        MetaType::User => b"user".to_vec(),
        MetaType::Post => ctx
            .select_column(
                "posts",
                "post_type",
                &[("ID", Field::Int(object_id as i64))],
                "ID",
            )?
            .into_iter()
            .next()
            .unwrap_or_default(),
        MetaType::Comment => b"comment".to_vec(),
        MetaType::Term => ctx
            .select_column(
                "term_taxonomy",
                "taxonomy",
                &[("term_id", Field::Int(object_id as i64))],
                "term_taxonomy_id",
            )?
            .into_iter()
            .next()
            .unwrap_or_default(),
    })
}

pub trait MetaContext: HookContext + RowContext {}
impl<C: HookContext + RowContext> MetaContext for C {}

fn key_name(key: &[u8]) -> Result<&str, ModelError> {
    std::str::from_utf8(key).map_err(|_| ModelError::Unsupported("non-UTF-8 meta key hook names"))
}

/// meta.php::sanitize_meta: the subtype-specific filter wins when registered.
fn sanitize<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Value,
) -> Result<Value, ModelError> {
    let name = key_name(key)?;
    let sub = subtype(ctx, ty, object_id)?;
    let sub_name = String::from_utf8_lossy(&sub);
    let specific = format!("sanitize_{}_meta_{name}_for_{sub_name}", ty.name());
    let hook = if !sub.is_empty() && ctx.hooks().has(&specific, None, None).to_bool() {
        specific
    } else {
        format!("sanitize_{}_meta_{name}", ty.name())
    };
    let args = [
        Value::String(key.to_vec()),
        Value::String(ty.name().into()),
        Value::String(sub),
    ];
    Ok(apply_filters(ctx, &hook, value, &args))
}

/// PHP `empty()`.
fn php_empty(value: &Value) -> bool {
    !value.to_bool()
}

fn stored(value: &Value) -> Result<Vec<u8>, ModelError> {
    encode_stored(value).map_err(|_| ModelError::Storage)
}

/// meta.php::add_metadata. Returns the new meta ID, or None where the source
/// returns false. A non-null `add_{type}_metadata` short-circuit must be an ID.
pub fn add<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Value,
    unique: bool,
) -> Result<Option<u64>, ModelError> {
    if key.is_empty() || object_id == 0 {
        return Ok(None);
    }
    let value = sanitize(ctx, ty, object_id, key, value)?;
    let id = Value::Int(object_id as i64);
    let name = Value::String(key.to_vec());
    let check = apply_filters(
        ctx,
        &format!("add_{}_metadata", ty.name()),
        Value::Null,
        &[id.clone(), name.clone(), value.clone(), Value::Bool(unique)],
    );
    match check {
        Value::Null => {}
        Value::Int(id) if id > 0 => return Ok(Some(id as u64)),
        Value::Bool(false) => return Ok(None),
        _ => return Err(ModelError::Unsupported("non-ID add_metadata short-circuit")),
    }
    if unique && !existing(ctx, ty, object_id, key)?.is_empty() {
        return Ok(None);
    }
    do_action(
        ctx,
        &format!("add_{}_meta", ty.name()),
        &[id.clone(), name.clone(), value.clone()],
    );
    let meta_id = ctx.insert_row(
        ty.table(),
        &[
            (ty.object_column(), Field::Int(object_id as i64)),
            ("meta_key", Field::text(key)),
            ("meta_value", Field::Text(stored(&value)?)),
        ],
    )?;
    do_action(
        ctx,
        &format!("added_{}_meta", ty.name()),
        &[Value::Int(meta_id as i64), id, name, value],
    );
    Ok(Some(meta_id))
}

fn existing<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
) -> Result<Vec<Vec<u8>>, ModelError> {
    ctx.select_column(
        ty.table(),
        ty.id_column(),
        &[
            ("meta_key", Field::text(key)),
            (ty.object_column(), Field::Int(object_id as i64)),
        ],
        ty.id_column(),
    )
}

/// meta.php::update_metadata without `prev_value`. Adds the key when absent;
/// an identical single stored value is a no-op returning false.
pub fn update<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Value,
) -> Result<bool, ModelError> {
    Ok(update_value(ctx, ty, object_id, key, value)?.to_bool())
}

/// meta.php::update_metadata with its exact return: the new meta ID when the
/// key did not exist (add_metadata), `true` after an update, `false` otherwise.
pub fn update_value<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Value,
) -> Result<Value, ModelError> {
    update_value_prev(ctx, ty, object_id, key, value, &Value::String(Vec::new()))
}

/// meta.php::update_metadata with `$prev_value`: when it is not empty only
/// rows holding that value are updated, and the unchanged-value check is
/// skipped. `value` and `prev_value` are already unslashed.
pub fn update_value_prev<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Value,
    prev_value: &Value,
) -> Result<Value, ModelError> {
    if key.is_empty() || object_id == 0 {
        return Ok(Value::Bool(false));
    }
    let raw = value.clone();
    let value = sanitize(ctx, ty, object_id, key, value)?;
    let id = Value::Int(object_id as i64);
    let name = Value::String(key.to_vec());
    let check = apply_filters(
        ctx,
        &format!("update_{}_metadata", ty.name()),
        Value::Null,
        &[id.clone(), name.clone(), value.clone(), prev_value.clone()],
    );
    if !matches!(check, Value::Null) {
        return Ok(Value::Bool(check.to_bool()));
    }
    let has_prev = !php_empty(prev_value);
    if !has_prev {
        let values = ctx.select_column(
            ty.table(),
            "meta_value",
            &[
                ("meta_key", Field::text(key)),
                (ty.object_column(), Field::Int(object_id as i64)),
            ],
            ty.id_column(),
        )?;
        // PHP `===` on the unserialized row: database scalars read back as
        // strings, so a stored "0" is not identical to int 0 (decode_stored agrees).
        if let [old] = values.as_slice()
            && decode_stored(old) == value
        {
            return Ok(Value::Bool(false));
        }
    }
    let ids = existing(ctx, ty, object_id, key)?;
    if ids.is_empty() {
        // The source re-enters add_metadata with the unsanitized value.
        return Ok(match add(ctx, ty, object_id, key, raw, false)? {
            Some(meta_id) => Value::Int(meta_id as i64),
            None => Value::Bool(false),
        });
    }
    let ids = ids
        .iter()
        .map(|id| {
            std::str::from_utf8(id)
                .ok()
                .and_then(|id| id.parse::<i64>().ok())
                .ok_or(ModelError::Database)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let serialized = stored(&value)?;
    for meta_id in &ids {
        do_action(
            ctx,
            &format!("update_{}_meta", ty.name()),
            &[
                Value::Int(*meta_id),
                id.clone(),
                name.clone(),
                value.clone(),
            ],
        );
        if ty == MetaType::Post {
            do_action(
                ctx,
                "update_postmeta",
                &[
                    Value::Int(*meta_id),
                    id.clone(),
                    name.clone(),
                    Value::String(serialized.clone()),
                ],
            );
        }
    }
    let mut filter = vec![
        ("meta_key", Field::text(key)),
        (ty.object_column(), Field::Int(object_id as i64)),
    ];
    if has_prev {
        filter.push(("meta_value", Field::Text(stored(prev_value)?)));
    }
    let changed = ctx.update_rows(
        ty.table(),
        &[("meta_value", Field::Text(serialized.clone()))],
        &filter,
    )?;
    // `$result = $wpdb->update(...); if ( ! $result ) return false;`
    if changed == 0 {
        return Ok(Value::Bool(false));
    }
    for meta_id in &ids {
        do_action(
            ctx,
            &format!("updated_{}_meta", ty.name()),
            &[
                Value::Int(*meta_id),
                id.clone(),
                name.clone(),
                value.clone(),
            ],
        );
        if ty == MetaType::Post {
            do_action(
                ctx,
                "updated_postmeta",
                &[
                    Value::Int(*meta_id),
                    id.clone(),
                    name.clone(),
                    Value::String(serialized.clone()),
                ],
            );
        }
    }
    Ok(Value::Bool(true))
}

/// meta.php::delete_metadata without `meta_value` or `delete_all`: removes
/// every row of the key for the object. Returns false where the source does
/// (nothing to delete, or a short-circuit that says no).
pub fn delete<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
) -> Result<bool, ModelError> {
    delete_matching(ctx, ty, object_id, key, None)
}

/// meta.php::delete_metadata without `delete_all`. `value` is the already
/// unslashed `meta_value`; None (or '', null, false in the source) removes
/// every row of the key. Rows match on the stored text, compared by MySQL.
pub fn delete_matching<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Option<&Value>,
) -> Result<bool, ModelError> {
    let value = value.cloned().unwrap_or(Value::String(Vec::new()));
    delete_metadata(ctx, ty, object_id, key, value, false)
}

/// meta.php::delete_metadata. `value` is the already unslashed
/// `meta_value` ('', null or false match every value); `delete_all` removes
/// the key from every object, matching `value` when one is given.
pub fn delete_metadata<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    object_id: u64,
    key: &[u8],
    value: Value,
    delete_all: bool,
) -> Result<bool, ModelError> {
    if key.is_empty() || (object_id == 0 && !delete_all) {
        return Ok(false);
    }
    let id = Value::Int(object_id as i64);
    let name = Value::String(key.to_vec());
    let check = apply_filters(
        ctx,
        &format!("delete_{}_metadata", ty.name()),
        Value::Null,
        &[
            id.clone(),
            name.clone(),
            value.clone(),
            Value::Bool(delete_all),
        ],
    );
    if !matches!(check, Value::Null) {
        return Ok(check.to_bool());
    }
    // `'' !== $meta_value && null !== $meta_value && false !== $meta_value`
    // after maybe_serialize().
    let match_value =
        !matches!(value, Value::Null | Value::Bool(false)) && value != Value::String(Vec::new());
    let mut filter = vec![("meta_key", Field::text(key))];
    if !delete_all {
        filter.push((ty.object_column(), Field::Int(object_id as i64)));
    }
    if match_value {
        filter.push(("meta_value", Field::Text(stored(&value)?)));
    }
    let ids = ctx.select_column(ty.table(), ty.id_column(), &filter, ty.id_column())?;
    if ids.is_empty() {
        return Ok(false);
    }
    let mut meta_ids = PhpArray::new();
    for (index, meta_id) in ids.iter().enumerate() {
        meta_ids.insert(Key::Int(index as i64), Value::String(meta_id.clone()));
    }
    let meta_ids = Value::Array(meta_ids);
    let args = [meta_ids.clone(), id.clone(), name.clone(), value.clone()];
    do_action(ctx, &format!("delete_{}_meta", ty.name()), &args);
    if ty == MetaType::Post {
        do_action(ctx, "delete_postmeta", std::slice::from_ref(&meta_ids));
    }
    take_deferred(ctx)?;
    let mut count = 0;
    for meta_id in &ids {
        let meta_id = std::str::from_utf8(meta_id)
            .ok()
            .and_then(|id| id.parse::<i64>().ok())
            .ok_or(ModelError::Database)?;
        count += ctx.delete_rows(ty.table(), &[(ty.id_column(), Field::Int(meta_id))])?;
    }
    if count == 0 {
        return Ok(false);
    }
    do_action(ctx, &format!("deleted_{}_meta", ty.name()), &args);
    if ty == MetaType::Post {
        do_action(ctx, "deleted_postmeta", std::slice::from_ref(&meta_ids));
    }
    Ok(true)
}

/// meta.php::delete_metadata_by_mid. A `get_{type}_metadata_by_mid`
/// short-circuit is not ported.
pub fn delete_by_mid<C: MetaContext>(
    ctx: &mut C,
    ty: MetaType,
    meta_id: i64,
) -> Result<bool, ModelError> {
    if meta_id <= 0 {
        return Ok(false);
    }
    let check = apply_filters(
        ctx,
        &format!("delete_{}_metadata_by_mid", ty.name()),
        Value::Null,
        &[Value::Int(meta_id)],
    );
    if !matches!(check, Value::Null) {
        return Ok(check.to_bool());
    }
    if ctx
        .hooks()
        .has(&format!("get_{}_metadata_by_mid", ty.name()), None, None)
        .to_bool()
    {
        return Err(ModelError::Unsupported("a get_metadata_by_mid filter"));
    }
    let condition = [(ty.id_column(), Field::Int(meta_id))];
    let fetch = |ctx: &mut C, column: &str| -> Result<Option<Vec<u8>>, ModelError> {
        Ok(ctx
            .select_column(ty.table(), column, &condition, ty.id_column())?
            .into_iter()
            .next())
    };
    let Some(object_id) = fetch(ctx, ty.object_column())? else {
        return Ok(false);
    };
    let key = fetch(ctx, "meta_key")?.unwrap_or_default();
    let value = decode_stored(&fetch(ctx, "meta_value")?.unwrap_or_default());
    let object_id = std::str::from_utf8(&object_id)
        .ok()
        .and_then(|id| id.parse::<i64>().ok())
        .ok_or(ModelError::Database)?;
    let mut ids = PhpArray::new();
    ids.insert(Key::Int(0), Value::Int(meta_id));
    let args = [
        Value::Array(ids),
        Value::Int(object_id),
        Value::String(key),
        value,
    ];
    do_action(ctx, &format!("delete_{}_meta", ty.name()), &args);
    if ty == MetaType::Post {
        do_action(ctx, "delete_postmeta", &[Value::Int(meta_id)]);
    }
    take_deferred(ctx)?;
    let deleted = ctx.delete_rows(ty.table(), &condition)? > 0;
    do_action(ctx, &format!("deleted_{}_meta", ty.name()), &args);
    if ty == MetaType::Post {
        do_action(ctx, "deleted_postmeta", &[Value::Int(meta_id)]);
    }
    Ok(deleted)
}
