//! includes/fields/class-acf-field-password.php.

use super::class_acf_field::{AcfField, FieldTypeInfo, Method, type_info};
use crate::wp::ScfContext;
use crate::wp::php::{self, Value, s};

pub struct Password;

impl<C: ScfContext> AcfField<C> for Password {
    fn info(&self, cx: &mut C) -> FieldTypeInfo {
        type_info(
            cx,
            "password",
            "Password",
            "basic",
            "An input for providing a password using a masked field.",
            "password",
        )
    }

    fn defaults(&self) -> Value {
        php::assoc([
            ("placeholder", s("")),
            ("prepend", s("")),
            ("append", s("")),
        ])
    }

    fn methods(&self) -> &'static [Method] {
        &[]
    }
}
