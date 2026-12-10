//! WordPress 7.2 Entity Fields API (`WP_Entity_Fields_Registry` and `entity-fields.php`).
//!
//! Ported from WordPress 7.2:
//! - `wp-includes/class-wp-entity-fields-registry.php`
//! - `wp-includes/entity-fields.php`
//!
//! Fields are registered on the `wp_entity_fields_api_init` lifecycle phase and become
//! immutable once initialized. Each field definition stores plain serializable DataViews
//! properties along with an `origin` (`registeredBy` and `updatedBy`) and optional script
//! module associations.

use std::collections::BTreeMap;

use serde_json::{Map as JsonMap, Value as JsonValue};

/// Field types that DataViews provides a control for (`WP_REST_Entity_Fields_Controller`).
pub const SUPPORTED_FIELD_TYPES: &[&str] = &[
    "array",
    "boolean",
    "color",
    "date",
    "datetime",
    "email",
    "integer",
    "media",
    "number",
    "password",
    "telephone",
    "text",
    "time",
    "url",
];

/// Origin metadata attached to every registered entity field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityFieldOrigin {
    pub registered_by: String,
    pub updated_by: Vec<String>,
}

/// A registered entity field definition (serializable subset of the DataViews Field API).
#[derive(Debug, Clone, PartialEq)]
pub struct EntityFieldDefinition {
    pub id: String,
    /// Arbitrary serializable properties (`type`, `label`, `header`, `description`,
    /// `placeholder`, `elements`, `filterBy`, `enableSorting`, `enableHiding`, etc.).
    pub properties: JsonMap<String, JsonValue>,
    pub origin: EntityFieldOrigin,
}

impl EntityFieldDefinition {
    /// Creates a new field definition with the given `id` and optional `type`/`label`.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            properties: JsonMap::new(),
            origin: EntityFieldOrigin {
                registered_by: String::new(),
                updated_by: Vec::new(),
            },
        }
    }

    /// Builder helper to attach a property to this field definition.
    pub fn with_prop(mut self, key: impl Into<String>, value: impl Into<JsonValue>) -> Self {
        self.properties.insert(key.into(), value.into());
        self
    }

    /// Returns the `type` property if set to a string.
    pub fn field_type(&self) -> Option<&str> {
        self.properties.get("type").and_then(JsonValue::as_str)
    }

    /// Returns the `label` property if set to a string.
    pub fn label(&self) -> Option<&str> {
        self.properties.get("label").and_then(JsonValue::as_str)
    }

    /// Serializes this field definition into the exact JSON shape served by
    /// `/wp/v2/entity-fields`.
    pub fn to_json(&self) -> JsonValue {
        let mut obj = self.properties.clone();
        obj.insert("id".to_owned(), JsonValue::String(self.id.clone()));
        let mut origin = JsonMap::new();
        origin.insert(
            "registeredBy".to_owned(),
            JsonValue::String(self.origin.registered_by.clone()),
        );
        origin.insert(
            "updatedBy".to_owned(),
            JsonValue::Array(
                self.origin
                    .updated_by
                    .iter()
                    .cloned()
                    .map(JsonValue::String)
                    .collect(),
            ),
        );
        obj.insert("origin".to_owned(), JsonValue::Object(origin));
        JsonValue::Object(obj)
    }
}

/// Script module entry returned by [`EntityFieldsRegistry::get_registered_field_modules()`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityFieldModule {
    pub id: String,
    pub fields: Vec<String>,
}

/// Rust port of WordPress 7.2's `WP_Entity_Fields_Registry`.
///
/// Maps `(kind, name)` -> ordered field definitions (preserving registration order)
/// and ordered script module associations.
#[derive(Debug, Clone, Default)]
pub struct EntityFieldsRegistry {
    /// `kind -> name -> Vec<EntityFieldDefinition>` (registration order preserved).
    fields: BTreeMap<String, BTreeMap<String, Vec<EntityFieldDefinition>>>,
    /// `kind -> name -> Vec<EntityFieldModule>` (registration order preserved).
    field_modules: BTreeMap<String, BTreeMap<String, Vec<EntityFieldModule>>>,
    initialized: bool,
    initializing: bool,
    diagnostics: Vec<String>,
}

impl EntityFieldsRegistry {
    /// Creates an uninitialized registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs the `wp_entity_fields_api_init` initialization phase once.
    ///
    /// Mutations (`register`, `update`, `unregister`) are only accepted while this
    /// closure is running, matching WordPress 7.2's immutability guarantee.
    pub fn initialize_with<F>(&mut self, init_fn: F)
    where
        F: FnOnce(&mut Self),
    {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.initializing = true;
        init_fn(self);
        self.initializing = false;
    }

    /// Returns whether initialization has completed.
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Returns diagnostic (`_doing_it_wrong`) notices emitted during validation.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }

    /// Clears recorded diagnostics.
    pub fn clear_diagnostics(&mut self) {
        self.diagnostics.clear();
    }

    fn require_initializing(&mut self, method: &str) -> bool {
        if self.initializing {
            return true;
        }
        self.diagnostics.push(format!(
            "{method}: Fields can only be registered, updated, and unregistered on the `wp_entity_fields_api_init` action."
        ));
        false
    }

    fn validate_entity(&mut self, method: &str, kind: &str, name: &str) -> bool {
        if kind.is_empty() || name.is_empty() {
            self.diagnostics.push(format!(
                "{method}: The entity kind and the entity name must be non-empty strings."
            ));
            return false;
        }
        true
    }

    fn validate_arguments(
        &mut self,
        method: &str,
        origin: &str,
        kind: &str,
        name: &str,
        fields: &[EntityFieldDefinition],
        script_module: Option<&str>,
    ) -> bool {
        if !self.require_initializing(method) {
            return false;
        }
        if origin.is_empty() {
            self.diagnostics
                .push(format!("{method}: The origin must be a non-empty string."));
            return false;
        }
        if !self.validate_entity(method, kind, name) {
            return false;
        }
        if fields.is_empty() {
            self.diagnostics.push(format!(
                "{method}: The fields must be a list of non-empty field definitions."
            ));
            return false;
        }
        if let Some(module) = script_module
            && module.is_empty()
        {
            self.diagnostics.push(format!(
                "{method}: The script module must be the id of a script module."
            ));
            return false;
        }
        true
    }

    fn report_unknown_types(
        &mut self,
        method: &str,
        kind: &str,
        name: &str,
        fields: &[EntityFieldDefinition],
    ) {
        let mut unknown = Vec::new();
        for field in fields {
            if let Some(ty_val) = field.properties.get("type") {
                let valid = ty_val
                    .as_str()
                    .is_some_and(|t| SUPPORTED_FIELD_TYPES.contains(&t));
                if !valid {
                    unknown.push(format!("{} (unsupported type: {ty_val})", field.id));
                }
            }
        }
        if !unknown.is_empty() {
            self.diagnostics.push(format!(
                "{method}: These fields of {kind} \"{name}\" have a type DataViews does not provide, so they render without a control: {}",
                unknown.join(", ")
            ));
        }
    }

    /// `WP_Entity_Fields_Registry::register()` / `wp_register_entity_fields()`.
    pub fn register(
        &mut self,
        origin: &str,
        kind: &str,
        name: &str,
        fields: Vec<EntityFieldDefinition>,
        script_module: Option<&str>,
    ) -> Vec<String> {
        let method = "WP_Entity_Fields_Registry::register";
        if !self.validate_arguments(method, origin, kind, name, &fields, script_module) {
            return Vec::new();
        }

        let mut valid = Vec::new();
        let mut invalid_positions = Vec::new();
        for (idx, field) in fields.into_iter().enumerate() {
            if field.id.is_empty() {
                invalid_positions.push(format!("#{}", idx + 1));
            } else {
                valid.push(field);
            }
        }
        if !invalid_positions.is_empty() {
            self.diagnostics.push(format!(
                "{method}: Every field definition must have a non-empty string `id`. Skipped: {}.",
                invalid_positions.join(", ")
            ));
        }
        if valid.is_empty() {
            return Vec::new();
        }

        let existing_ids: Vec<String> = self
            .fields
            .get(kind)
            .and_then(|m| m.get(name))
            .map(|list| list.iter().map(|f| f.id.clone()).collect())
            .unwrap_or_default();

        let mut new_fields: Vec<EntityFieldDefinition> = Vec::new();
        let mut duplicated = Vec::new();
        let mut already_registered = Vec::new();

        for mut field in valid {
            if existing_ids.iter().any(|id| id == &field.id) {
                if !already_registered.contains(&field.id) {
                    already_registered.push(field.id);
                }
            } else if new_fields.iter().any(|f| f.id == field.id) {
                if !duplicated.contains(&field.id) {
                    duplicated.push(field.id);
                }
            } else {
                field.properties.remove("origin");
                field.properties.remove("id");
                field.origin = EntityFieldOrigin {
                    registered_by: origin.to_owned(),
                    updated_by: Vec::new(),
                };
                new_fields.push(field);
            }
        }

        if !duplicated.is_empty() {
            self.diagnostics.push(format!(
                "{method}: A field can only be registered once. Duplicate fields of {kind} \"{name}\": {}.",
                duplicated.join(", ")
            ));
        }
        if !already_registered.is_empty() {
            self.diagnostics.push(format!(
                "{method}: A field can only be registered once. Already registered fields of {kind} \"{name}\": {}.",
                already_registered.join(", ")
            ));
        }
        if new_fields.is_empty() {
            return Vec::new();
        }

        self.report_unknown_types(method, kind, name, &new_fields);

        let registered_ids: Vec<String> = new_fields.iter().map(|f| f.id.clone()).collect();
        self.fields
            .entry(kind.to_owned())
            .or_default()
            .entry(name.to_owned())
            .or_default()
            .extend(new_fields);

        self.add_field_module(kind, name, &registered_ids, script_module);
        registered_ids
    }

    /// `WP_Entity_Fields_Registry::update()` / `wp_update_entity_fields()`.
    pub fn update(
        &mut self,
        origin: &str,
        kind: &str,
        name: &str,
        fields: Vec<EntityFieldDefinition>,
        script_module: Option<&str>,
    ) -> Vec<String> {
        let method = "WP_Entity_Fields_Registry::update";
        if !self.validate_arguments(method, origin, kind, name, &fields, script_module) {
            return Vec::new();
        }

        let mut valid = Vec::new();
        let mut invalid_positions = Vec::new();
        for (idx, field) in fields.into_iter().enumerate() {
            if field.id.is_empty() {
                invalid_positions.push(format!("#{}", idx + 1));
            } else {
                valid.push(field);
            }
        }
        if !invalid_positions.is_empty() {
            self.diagnostics.push(format!(
                "{method}: Every field definition must have a non-empty string `id`. Skipped: {}.",
                invalid_positions.join(", ")
            ));
        }
        if valid.is_empty() {
            return Vec::new();
        }

        self.report_unknown_types(method, kind, name, &valid);

        let mut updated_ids = Vec::new();
        let mut unregistered_ids = Vec::new();

        for mut patch in valid {
            patch.properties.remove("origin");
            patch.properties.remove("id");
            let found = self
                .fields
                .get_mut(kind)
                .and_then(|m| m.get_mut(name))
                .and_then(|list| list.iter_mut().find(|f| f.id == patch.id));
            match found {
                Some(existing) => {
                    for (k, v) in patch.properties {
                        existing.properties.insert(k, v);
                    }
                    if !existing.origin.updated_by.iter().any(|u| u == origin) {
                        existing.origin.updated_by.push(origin.to_owned());
                    }
                    if !updated_ids.contains(&patch.id) {
                        updated_ids.push(patch.id);
                    }
                }
                None => {
                    if !unregistered_ids.contains(&patch.id) {
                        unregistered_ids.push(patch.id);
                    }
                }
            }
        }

        if !unregistered_ids.is_empty() {
            self.diagnostics.push(format!(
                "{method}: Only registered fields can be updated. Skipped unregistered fields of {kind} \"{name}\": {}.",
                unregistered_ids.join(", ")
            ));
        }

        if !updated_ids.is_empty() {
            self.add_field_module(kind, name, &updated_ids, script_module);
        }
        updated_ids
    }

    /// `WP_Entity_Fields_Registry::unregister()` / `wp_unregister_entity_fields()`.
    pub fn unregister(
        &mut self,
        kind: &str,
        name: &str,
        ids: Option<&[&str]>,
    ) -> Vec<EntityFieldDefinition> {
        let method = "WP_Entity_Fields_Registry::unregister";
        if !self.require_initializing(method) || !self.validate_entity(method, kind, name) {
            return Vec::new();
        }

        let Some(ids_slice) = ids else {
            let removed = self
                .fields
                .get_mut(kind)
                .and_then(|m| m.remove(name))
                .unwrap_or_default();
            if let Some(mod_map) = self.field_modules.get_mut(kind) {
                mod_map.remove(name);
            }
            self.forget_empty_entity(kind, name);
            return removed;
        };

        let mut valid_ids = Vec::new();
        let mut invalid_positions = Vec::new();
        for (idx, id) in ids_slice.iter().enumerate() {
            if id.is_empty() {
                invalid_positions.push(format!("#{}", idx + 1));
            } else {
                valid_ids.push(*id);
            }
        }
        if !invalid_positions.is_empty() {
            self.diagnostics.push(format!(
                "{method}: Every field id must be a non-empty string. Skipped: {}.",
                invalid_positions.join(", ")
            ));
        }
        if valid_ids.is_empty() {
            return Vec::new();
        }

        let mut removed = Vec::new();
        if let Some(list) = self.fields.get_mut(kind).and_then(|m| m.get_mut(name)) {
            let mut kept = Vec::with_capacity(list.len());
            for field in std::mem::take(list) {
                if valid_ids.contains(&field.id.as_str()) {
                    removed.push(field);
                } else {
                    kept.push(field);
                }
            }
            *list = kept;
        }
        if removed.is_empty() {
            return Vec::new();
        }

        let removed_ids: Vec<String> = removed.iter().map(|f| f.id.clone()).collect();
        if let Some(modules) = self
            .field_modules
            .get_mut(kind)
            .and_then(|m| m.get_mut(name))
        {
            for module in modules.iter_mut() {
                module.fields.retain(|fid| !removed_ids.contains(fid));
            }
            modules.retain(|m| !m.fields.is_empty());
        }
        self.forget_empty_entity(kind, name);
        removed
    }

    /// `WP_Entity_Fields_Registry::get_registered()` / `wp_get_registered_entity_fields()`.
    pub fn get_registered(&self, kind: &str, name: &str) -> Vec<&EntityFieldDefinition> {
        if kind.is_empty() || name.is_empty() {
            return Vec::new();
        }
        self.fields
            .get(kind)
            .and_then(|m| m.get(name))
            .map(|list| list.iter().collect())
            .unwrap_or_default()
    }

    /// `WP_Entity_Fields_Registry::get_all_registered()`.
    pub fn get_all_registered(
        &self,
    ) -> &BTreeMap<String, BTreeMap<String, Vec<EntityFieldDefinition>>> {
        &self.fields
    }

    /// `WP_Entity_Fields_Registry::get_registered_field_modules()`.
    pub fn get_registered_field_modules(&self, kind: &str, name: &str) -> Vec<&EntityFieldModule> {
        if kind.is_empty() || name.is_empty() {
            return Vec::new();
        }
        self.field_modules
            .get(kind)
            .and_then(|m| m.get(name))
            .map(|list| list.iter().collect())
            .unwrap_or_default()
    }

    /// `WP_Entity_Fields_Registry::get_all_registered_field_modules()`.
    pub fn get_all_registered_field_modules(
        &self,
    ) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
        let mut out: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for (kind, entities) in &self.field_modules {
            let mut kind_map = BTreeMap::new();
            for (name, modules) in entities {
                kind_map.insert(name.clone(), modules.iter().map(|m| m.id.clone()).collect());
            }
            out.insert(kind.clone(), kind_map);
        }
        out
    }

    fn add_field_module(
        &mut self,
        kind: &str,
        name: &str,
        ids: &[String],
        script_module: Option<&str>,
    ) {
        let Some(module_id) = script_module else {
            return;
        };
        let modules = self
            .field_modules
            .entry(kind.to_owned())
            .or_default()
            .entry(name.to_owned())
            .or_default();
        if let Some(existing) = modules.iter_mut().find(|m| m.id == module_id) {
            for id in ids {
                if !existing.fields.contains(id) {
                    existing.fields.push(id.clone());
                }
            }
        } else {
            modules.push(EntityFieldModule {
                id: module_id.to_owned(),
                fields: ids.to_vec(),
            });
        }
    }

    fn forget_empty_entity(&mut self, kind: &str, name: &str) {
        if let Some(entities) = self.fields.get_mut(kind) {
            if entities.get(name).is_some_and(Vec::is_empty) {
                entities.remove(name);
            }
            if entities.is_empty() {
                self.fields.remove(kind);
            }
        }
        if let Some(entities) = self.field_modules.get_mut(kind) {
            if entities.get(name).is_some_and(Vec::is_empty) {
                entities.remove(name);
            }
            if entities.is_empty() {
                self.field_modules.remove(kind);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_update_unregister_and_immutability_lifecycle() {
        let mut reg = EntityFieldsRegistry::new();

        // Mutations outside initialize_with are refused.
        let refused = reg.register(
            "core",
            "postType",
            "page",
            vec![EntityFieldDefinition::new("title").with_prop("type", "text")],
            None,
        );
        assert!(refused.is_empty());
        assert!(!reg.diagnostics().is_empty());
        reg.clear_diagnostics();

        reg.initialize_with(|r| {
            let added = r.register(
                "core",
                "postType",
                "page",
                vec![
                    EntityFieldDefinition::new("title")
                        .with_prop("type", "text")
                        .with_prop("label", "Title"),
                    EntityFieldDefinition::new("date")
                        .with_prop("type", "datetime")
                        .with_prop("label", "Date"),
                    // Duplicate in same call: skipped with diagnostic
                    EntityFieldDefinition::new("title").with_prop("label", "Duplicate"),
                ],
                Some("@wordpress/core-fields/page"),
            );
            assert_eq!(added, vec!["title", "date"]);
            assert_eq!(r.diagnostics().len(), 1);

            // Update merges properties in place and appends origin once.
            let updated = r.update(
                "my-plugin",
                "postType",
                "page",
                vec![EntityFieldDefinition::new("title").with_prop("label", "Page Title")],
                Some("my-plugin/fields"),
            );
            assert_eq!(updated, vec!["title"]);

            // Duplicate update from same origin does not duplicate updated_by.
            r.update(
                "my-plugin",
                "postType",
                "page",
                vec![EntityFieldDefinition::new("title").with_prop("placeholder", "Enter title")],
                None,
            );
        });

        // After init, mutations are refused again.
        assert!(reg.is_initialized());
        assert!(
            reg.register(
                "late-plugin",
                "postType",
                "page",
                vec![EntityFieldDefinition::new("late")],
                None,
            )
            .is_empty()
        );

        let fields = reg.get_registered("postType", "page");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].id, "title");
        assert_eq!(fields[0].label(), Some("Page Title"));
        assert_eq!(fields[0].origin.registered_by, "core");
        assert_eq!(fields[0].origin.updated_by, vec!["my-plugin"]);

        let modules = reg.get_registered_field_modules("postType", "page");
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].id, "@wordpress/core-fields/page");
        assert_eq!(modules[0].fields, vec!["title", "date"]);
        assert_eq!(modules[1].id, "my-plugin/fields");
        assert_eq!(modules[1].fields, vec!["title"]);

        let json = fields[0].to_json();
        assert_eq!(json["id"], "title");
        assert_eq!(json["origin"]["registeredBy"], "core");
        assert_eq!(json["origin"]["updatedBy"][0], "my-plugin");
    }

    #[test]
    fn unregister_prunes_modules_and_forgets_empty_entities() {
        let mut reg = EntityFieldsRegistry::new();
        reg.initialize_with(|r| {
            r.register(
                "my-plugin",
                "postType",
                "post",
                vec![
                    EntityFieldDefinition::new("a").with_prop("type", "text"),
                    EntityFieldDefinition::new("b").with_prop("type", "boolean"),
                ],
                Some("my-plugin/mod"),
            );
            let removed = r.unregister("postType", "post", Some(&["a"]));
            assert_eq!(removed.len(), 1);
            assert_eq!(removed[0].id, "a");
            assert_eq!(
                r.get_registered_field_modules("postType", "post")[0].fields,
                vec!["b"]
            );

            let removed_all = r.unregister("postType", "post", None);
            assert_eq!(removed_all.len(), 1);
            assert_eq!(removed_all[0].id, "b");
        });

        assert!(reg.get_all_registered().is_empty());
        assert!(reg.get_all_registered_field_modules().is_empty());
    }

    #[test]
    fn unknown_field_type_is_reported_and_still_registered() {
        let mut reg = EntityFieldsRegistry::new();
        reg.initialize_with(|r| {
            let ids = r.register(
                "my-plugin",
                "postType",
                "post",
                vec![EntityFieldDefinition::new("custom").with_prop("type", "sparkline")],
                None,
            );
            assert_eq!(ids, vec!["custom"]);
        });
        assert!(
            reg.diagnostics()
                .iter()
                .any(|d| d.contains("DataViews does not provide"))
        );
        assert_eq!(reg.get_registered("postType", "post").len(), 1);
    }
}
