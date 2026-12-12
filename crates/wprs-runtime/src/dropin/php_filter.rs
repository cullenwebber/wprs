use wprs_php::{PhpArray, Value};

type Transform = fn(&Value) -> Option<Value>;

pub(super) fn resolve(name: &str) -> Option<Transform> {
    match name {
        "strtoupper" => Some(|input| string(input, |bytes| bytes.to_ascii_uppercase())),
        "strtolower" => Some(|input| string(input, |bytes| bytes.to_ascii_lowercase())),
        "trim" => Some(|input| {
            string(input, |bytes| {
                wprs_php::functions::trim_default(bytes).to_vec()
            })
        }),
        "__return_true" => Some(|_| Some(Value::Bool(true))),
        "__return_false" => Some(|_| Some(Value::Bool(false))),
        "__return_zero" => Some(|_| Some(Value::Int(0))),
        "__return_null" => Some(|_| Some(Value::Null)),
        "__return_empty_string" => Some(|_| Some(Value::String(Vec::new()))),
        "__return_empty_array" => Some(|_| Some(Value::Array(PhpArray::new()))),
        _ => None,
    }
}

fn string(input: &Value, transform: fn(&[u8]) -> Vec<u8>) -> Option<Value> {
    let Value::String(bytes) = input else {
        return None;
    };
    std::str::from_utf8(bytes).ok()?;
    Some(Value::String(transform(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_php_string_semantics_and_falls_back_for_coercions() {
        for (name, input, expected) in [
            ("strtoupper", "café straße", "CAFé STRAßE"),
            ("strtolower", "ÄBC", "Äbc"),
            ("trim", "\0\t\u{b}hello\u{c}\n ", "hello\u{c}"),
        ] {
            let transform = resolve(name).unwrap();
            assert_eq!(
                transform(&Value::String(input.into())),
                Some(Value::String(expected.into()))
            );
            assert!(transform(&Value::Int(123)).is_none());
            assert!(transform(&Value::String(vec![255])).is_none());
        }
        assert!(resolve("custom_filter").is_none());
        assert_eq!(
            resolve("__return_false").unwrap()(&Value::Null),
            Some(Value::Bool(false))
        );
        assert_eq!(
            resolve("__return_null").unwrap()(&Value::Int(1)),
            Some(Value::Null)
        );
    }
}
