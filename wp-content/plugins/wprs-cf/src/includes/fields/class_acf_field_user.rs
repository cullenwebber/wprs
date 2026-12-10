//! includes/fields/class-acf-field-user.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::includes::api::api_helpers::{acf_get_array, acf_idval, acf_is_sequential_array};
use crate::wp::meta::{MetaType, get_metadata};
use crate::wp::php::{self, PhpArray, Value, s};
use crate::wp::{ScfContext, db};

pub struct User;

fn load_user_row<C: ScfContext>(cx: &mut C, user_id: i64) -> Option<Value> {
    let sql = format!(
        "SELECT ID, user_login, user_nicename, user_email, user_url, user_registered, display_name FROM {} WHERE ID = {user_id} LIMIT 1",
        db::table(cx, "users")
    );
    let row = db::rows(cx, &sql).into_iter().next()?;
    let id: i64 = db::col(&row, "ID").parse().unwrap_or(0);
    let fname = php::str_of(&get_metadata(cx, MetaType::User, id, "first_name", true));
    let lname = php::str_of(&get_metadata(cx, MetaType::User, id, "last_name", true));
    let nick = php::str_of(&get_metadata(cx, MetaType::User, id, "nickname", true));
    let desc = php::str_of(&get_metadata(cx, MetaType::User, id, "description", true));
    Some(php::assoc([
        ("ID", Value::Int(id)),
        ("user_firstname", s(&fname)),
        ("user_lastname", s(&lname)),
        ("nickname", s(&nick)),
        ("user_nicename", s(&db::col(&row, "user_nicename"))),
        ("display_name", s(&db::col(&row, "display_name"))),
        ("user_email", s(&db::col(&row, "user_email"))),
        ("user_url", s(&db::col(&row, "user_url"))),
        ("user_registered", s(&db::col(&row, "user_registered"))),
        ("user_description", s(&desc)),
        ("user_avatar", s("")),
    ]))
}

impl<C: ScfContext> AcfField<C> for User {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "user",
            "User",
            "relational",
            "Allows the selection of one or more users which can be used to create relationships between data objects.",
            "user",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("role", s("")),
            ("multiple", Value::Int(0)),
            ("allow_null", Value::Int(0)),
            ("return_format", s("array")),
            ("bidirectional_target", php::empty_array()),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[Method::LoadValue, Method::FormatValue, Method::UpdateValue]
    }

    /// `acf_field_user::load_value()`.
    fn load_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::identical(&value, &s("null")) {
            return Value::Bool(false);
        }
        value
    }

    /// `acf_field_user::update_value()`.
    fn update_value(&self, _cx: &mut C, value: Value, _post_id: &Value, _field: &Value) -> Value {
        if php::empty(&value) {
            return value;
        }
        if acf_is_sequential_array(&value) {
            let ids: Vec<Value> = php::values(&value)
                .iter()
                .map(|v| s(&acf_idval(v).to_string()))
                .collect();
            php::list(ids)
        } else {
            Value::Int(acf_idval(&value))
        }
    }

    /// `acf_field_user::format_value()`.
    fn format_value(
        &self,
        cx: &mut C,
        value: Value,
        _post_id: &Value,
        field: &Value,
        _escape_html: bool,
    ) -> Value {
        if !value.to_bool() {
            return Value::Bool(false);
        }
        let ids: Vec<i64> = php::values(&acf_get_array(&value, ""))
            .iter()
            .map(Value::to_int)
            .collect();
        let fmt = php::at_str(field, "return_format");
        let mut out = Vec::new();
        for id in ids {
            let Some(arr) = load_user_row(cx, id) else {
                continue;
            };
            let item = match fmt.as_str() {
                "array" => arr,
                "object" => {
                    let mut props = PhpArray::new();
                    props.insert(php::key("ID"), Value::Int(id));
                    props.insert(php::key("display_name"), php::at(&arr, "display_name"));
                    props.insert(php::key("user_email"), php::at(&arr, "user_email"));
                    Value::Object {
                        class: "WP_User".into(),
                        properties: props,
                    }
                }
                _ => Value::Int(id),
            };
            out.push(item);
        }
        if out.is_empty() {
            return Value::Bool(false);
        }
        if php::empty_at(field, "multiple") {
            out.into_iter().next().unwrap_or(Value::Bool(false))
        } else {
            php::list(out)
        }
    }
}
