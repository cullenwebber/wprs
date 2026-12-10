//! includes/class-acf-data.php: `ACF_Data`, SCF's keyed store.

use std::collections::HashMap;

use crate::wp::php::{self, Key, PhpArray, Value};

/// `ACF_Data`. Multisite switching is not ported (single site only).
#[derive(Debug, Default, Clone)]
pub struct AcfData {
    pub data: PhpArray,
    /// alias => name.
    pub aliases: HashMap<Key, Key>,
    pub multisite: bool,
}

/// PHP array-key conversion of a value used as `$array[$value]`.
pub fn key_of(value: &Value) -> Key {
    match value {
        Value::Int(n) => Key::Int(*n),
        Value::Bool(b) => Key::Int(i64::from(*b)),
        Value::Float(f) => Key::Int(*f as i64),
        Value::Null => Key::String(Vec::new()),
        Value::String(s) => Key::from_bytes(s.clone()),
        other => Key::from_bytes(other.to_string_bytes()),
    }
}

impl AcfData {
    /// `ACF_Data::_key()`.
    fn resolve(&self, name: &Key) -> Key {
        self.aliases
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.clone())
    }

    /// `ACF_Data::has()` (isset: present and not null).
    pub fn has(&self, name: &Value) -> bool {
        let k = self.resolve(&key_of(name));
        self.data.get(&k).is_some_and(|v| !matches!(v, Value::Null))
    }

    /// `ACF_Data::is()`.
    pub fn is(&self, name: &Value) -> bool {
        self.data
            .get(&key_of(name))
            .is_some_and(|v| !matches!(v, Value::Null))
    }

    /// `ACF_Data::get( $name )` (null when missing).
    pub fn get(&self, name: &Value) -> Value {
        let k = self.resolve(&key_of(name));
        self.data.get(&k).cloned().unwrap_or(Value::Null)
    }

    /// `ACF_Data::get()` with no name: all data.
    pub fn all(&self) -> Value {
        Value::Array(self.data.clone())
    }

    /// `ACF_Data::set( $name, $value )`.
    pub fn set(&mut self, name: &Value, value: Value) {
        self.data.insert(key_of(name), value);
    }

    /// `ACF_Data::set( array )`: array_merge into the data.
    pub fn set_all(&mut self, values: &PhpArray) {
        self.data = php::array_merge(&self.data, values);
    }

    /// `ACF_Data::append()`.
    pub fn append(&mut self, value: Value) {
        php::push(&mut self.data, value);
    }

    /// `ACF_Data::remove()`.
    pub fn remove(&mut self, name: &Value) {
        self.data.remove(&key_of(name));
    }

    /// `ACF_Data::reset()`.
    pub fn reset(&mut self) {
        self.data = PhpArray::new();
        self.aliases.clear();
    }

    /// `ACF_Data::count()`.
    pub fn count(&self) -> usize {
        self.data.len()
    }

    /// `ACF_Data::query( $args, $operator )` (wp_list_filter).
    pub fn query(&self, args: &PhpArray, operator: &str) -> PhpArray {
        wprs_php::functions_php::wp_list_filter(
            &Value::Array(self.data.clone()),
            args,
            operator.as_bytes(),
        )
    }

    /// `ACF_Data::alias( $name, ...$aliases )`.
    pub fn alias(&mut self, name: &Value, aliases: &[Value]) {
        let target = key_of(name);
        for a in aliases {
            self.aliases.insert(key_of(a), target.clone());
        }
    }
}
