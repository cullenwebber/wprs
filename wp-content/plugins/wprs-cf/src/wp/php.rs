//! PHP language helpers over `wprs_php::Value`, so ports read like the PHP.

pub use wprs_php::{Key, PhpArray, Value};

/// A PHP string value.
pub fn s(text: &str) -> Value {
    Value::String(text.as_bytes().to_vec())
}

/// A PHP array key from a string, with PHP's integer-key conversion.
pub fn key(text: &str) -> Key {
    Key::from_bytes(text.as_bytes().to_vec())
}

/// PHP `(string)` of a value, lossy UTF-8.
pub fn str_of(value: &Value) -> String {
    String::from_utf8_lossy(&value.to_string_bytes()).into_owned()
}

/// `$array[$k]` when `$array` is an array.
pub fn get<'a>(array: &'a Value, k: &str) -> Option<&'a Value> {
    match array {
        Value::Array(a) => a.get_bytes(k.as_bytes()),
        _ => None,
    }
}

/// `$array[$k]` with a Key.
pub fn get_key<'a>(array: &'a Value, k: &Key) -> Option<&'a Value> {
    match array {
        Value::Array(a) => a.get(k),
        _ => None,
    }
}

/// `$array[$k] ?? null`.
pub fn at(array: &Value, k: &str) -> Value {
    get(array, k).cloned().unwrap_or(Value::Null)
}

/// `(string) ( $array[$k] ?? '' )`.
pub fn at_str(array: &Value, k: &str) -> String {
    get(array, k).map(str_of).unwrap_or_default()
}

/// `$array[$k] = $v`; a non-array becomes an array first, as PHP does for null.
pub fn set(array: &mut Value, k: &str, v: Value) {
    if !matches!(array, Value::Array(_)) {
        *array = Value::Array(PhpArray::new());
    }
    if let Value::Array(a) = array {
        a.insert(key(k), v);
    }
}

/// `unset( $array[$k] )`.
pub fn unset(array: &mut Value, k: &str) -> Option<Value> {
    match array {
        Value::Array(a) => a.remove_bytes(k.as_bytes()),
        _ => None,
    }
}

/// `isset( $array[$k] )`.
pub fn isset(array: &Value, k: &str) -> bool {
    get(array, k).is_some_and(|v| !matches!(v, Value::Null))
}

/// `array_key_exists( $k, $array )`.
pub fn key_exists(array: &Value, k: &str) -> bool {
    get(array, k).is_some()
}

/// `empty( $array[$k] )`.
pub fn empty_at(array: &Value, k: &str) -> bool {
    get(array, k).is_none_or(|v| !v.to_bool())
}

/// `empty( $value )`.
pub fn empty(value: &Value) -> bool {
    !value.to_bool()
}

/// `$array[] = $v` (next integer key after the largest integer key).
pub fn push(array: &mut PhpArray, v: Value) {
    let next = array
        .iter()
        .filter_map(|(k, _)| match k {
            Key::Int(n) => Some(*n),
            Key::String(_) => None,
        })
        .max()
        .map_or(0, |n| n + 1);
    array.insert(Key::Int(next), v);
}

/// `$array[] = $v` on a Value (makes an array of a non-array).
pub fn push_value(array: &mut Value, v: Value) {
    if !matches!(array, Value::Array(_)) {
        *array = Value::Array(PhpArray::new());
    }
    if let Value::Array(a) = array {
        push(a, v);
    }
}

/// A PHP list (`array( a, b, c )`).
pub fn list(values: impl IntoIterator<Item = Value>) -> Value {
    let mut a = PhpArray::new();
    for (i, v) in values.into_iter().enumerate() {
        a.insert(Key::Int(i as i64), v);
    }
    Value::Array(a)
}

/// An empty PHP array.
pub fn empty_array() -> Value {
    Value::Array(PhpArray::new())
}

/// `array( 'k' => v, ... )` from string keys in order.
pub fn assoc<'a>(pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    let mut a = PhpArray::new();
    for (k, v) in pairs {
        a.insert(key(k), v);
    }
    Value::Array(a)
}

/// `is_array()`.
pub fn is_array(v: &Value) -> bool {
    matches!(v, Value::Array(_))
}

/// `is_string()`.
pub fn is_string(v: &Value) -> bool {
    matches!(v, Value::String(_))
}

/// `is_scalar()`.
pub fn is_scalar(v: &Value) -> bool {
    matches!(
        v,
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::String(_)
    )
}

/// `(array) $value`.
pub fn to_array(value: Value) -> PhpArray {
    match value {
        Value::Array(a) => a,
        Value::Null => PhpArray::new(),
        Value::Object { properties, .. } => properties,
        other => {
            let mut a = PhpArray::new();
            a.insert(Key::Int(0), other);
            a
        }
    }
}

/// The array inside a Value, or an empty one.
pub fn as_array(value: &Value) -> PhpArray {
    match value {
        Value::Array(a) => a.clone(),
        _ => PhpArray::new(),
    }
}

/// PHP 8 `is_numeric()`.
pub fn is_numeric(value: &Value) -> bool {
    match value {
        Value::Int(_) | Value::Float(_) => true,
        Value::String(bytes) => is_numeric_bytes(bytes),
        _ => false,
    }
}

/// PHP 8 numeric-string test: optional leading whitespace, sign, digits with
/// an optional fraction and exponent, optional trailing whitespace.
pub fn is_numeric_bytes(bytes: &[u8]) -> bool {
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'\x0b' | b'\x0c');
    let mut i = 0;
    while i < bytes.len() && ws(bytes[i]) {
        i += 1;
    }
    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
        i += 1;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let f = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - f;
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        let mut j = i + 1;
        if j < bytes.len() && matches!(bytes[j], b'+' | b'-') {
            j += 1;
        }
        let e = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > e {
            i = j;
        }
    }
    while i < bytes.len() && ws(bytes[i]) {
        i += 1;
    }
    i == bytes.len()
}

/// `intval()` / `(int)`.
pub fn intval(value: &Value) -> i64 {
    value.to_int()
}

/// `strval( intval( $v ) ) === $v` for a string.
pub fn is_int_string(bytes: &[u8]) -> bool {
    let v = Value::String(bytes.to_vec());
    v.to_int().to_string().as_bytes() == bytes
}

/// `array_merge( $a, $b )`: integer keys renumbered, string keys overwritten.
pub fn array_merge(a: &PhpArray, b: &PhpArray) -> PhpArray {
    let mut out = PhpArray::new();
    for src in [a, b] {
        for (k, v) in src.iter() {
            match k {
                Key::Int(_) => push(&mut out, v.clone()),
                Key::String(_) => out.insert(k.clone(), v.clone()),
            }
        }
    }
    out
}

/// `wp_parse_args( $args, $defaults )` for an array or a query string.
pub fn wp_parse_args(args: &Value, defaults: &PhpArray) -> Value {
    let parsed = match args {
        Value::Array(a) => a.clone(),
        Value::Object { properties, .. } => properties.clone(),
        Value::String(s) => wprs_php::functions::parse_str_arrays(s),
        _ => PhpArray::new(),
    };
    Value::Array(array_merge(defaults, &parsed))
}

/// `array_filter( $array )` (falsy values removed, keys kept).
pub fn array_filter(value: &Value) -> Value {
    let mut out = PhpArray::new();
    if let Value::Array(a) = value {
        for (k, v) in a.iter() {
            if v.to_bool() {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Array(out)
}

/// `array_values( $array )`.
pub fn array_values(value: &Value) -> Value {
    match value {
        Value::Array(a) => list(a.iter().map(|(_, v)| v.clone())),
        _ => empty_array(),
    }
}

/// `array_map( $fn, $array )` for a single array (keys kept, as PHP does).
pub fn array_map(value: &Value, mut f: impl FnMut(&Value) -> Value) -> Value {
    let mut out = PhpArray::new();
    if let Value::Array(a) = value {
        for (k, v) in a.iter() {
            out.insert(k.clone(), f(v));
        }
    }
    Value::Array(out)
}

/// `count()` of an array (0 for non-arrays, as `count( (array) ... )` is not implied).
pub fn count(value: &Value) -> usize {
    match value {
        Value::Array(a) => a.len(),
        _ => 0,
    }
}

/// The values of an array in order.
pub fn values(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(a) => a.iter().map(|(_, v)| v.clone()).collect(),
        _ => Vec::new(),
    }
}

/// PHP `===` on values (arrays compare keys, order and values strictly).
pub fn identical(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y.iter())
                    .all(|((ka, va), (kb, vb))| ka == kb && identical(va, vb))
        }
        _ => false,
    }
}

/// `trim()` with PHP's default character list.
pub fn trim(bytes: &[u8]) -> Vec<u8> {
    wprs_php::functions::trim_default(bytes).to_vec()
}

/// `maybe_serialize()`.
pub fn maybe_serialize(value: &Value) -> Vec<u8> {
    match wprs_php::functions_php::maybe_serialize(value) {
        Value::String(b) => b,
        other => other.to_string_bytes(),
    }
}

/// `maybe_unserialize()`.
pub fn maybe_unserialize(bytes: &[u8]) -> Value {
    wprs_php::storage::maybe_unserialize_php(bytes)
}

/// `maybe_serialize()` for options and meta: wprs's stored form (SPEC §5.3,
/// structured values as JSON).
pub fn store_encode(value: &Value) -> Vec<u8> {
    wprs_php::storage::encode_stored(value).unwrap_or_default()
}

/// `maybe_unserialize()` for options and meta: wprs's stored form.
pub fn store_decode(bytes: &[u8]) -> Value {
    wprs_php::storage::decode_stored(bytes)
}

/// `serialize()`.
pub fn serialize(value: &Value) -> Vec<u8> {
    wprs_php::storage::php_serialize(value).unwrap_or_default()
}

/// `wp_slash()` on a value.
pub fn wp_slash(value: Value) -> Value {
    wprs_formatting::deep::wp_slash(value)
}

/// `wp_unslash()` on a value.
pub fn wp_unslash(value: Value) -> Value {
    wprs_formatting::deep::wp_unslash(value)
}
