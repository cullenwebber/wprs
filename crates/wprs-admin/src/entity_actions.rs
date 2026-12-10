//! WordPress 7.2 Entity Actions API (`WP_Entity_Actions_Registry` and `entity-actions.php`).
//!
//! Ported from WordPress 7.2:
//! - `wp-includes/class-wp-entity-actions-registry.php`
//! - `wp-includes/entity-actions.php`
//!
//! Actions are registered on the `wp_entity_actions_api_init` lifecycle phase and become
//! immutable once initialized. Script-module-only properties (`callback`, `RenderModal`,
//! `isEligible`) are reported and stripped on registration, while unsupported `context`
//! or `modalSize` values are reported and kept, matching WordPress 7.2.

use std::collections::BTreeMap;

use serde_json::{Map as JsonMap, Value as JsonValue};

/// Values DataViews supports for an action's `context` property.
pub const SUPPORTED_ACTION_CONTEXTS: &[&str] = &["list"];

/// Values DataViews supports for an action's `modalSize` property.
pub const SUPPORTED_ACTION_MODAL_SIZES: &[&str] = &["small", "medium", "large", "fill"];

/// Properties that can only be provided by a client script module and are stripped
/// from server-side registrations.
pub const SCRIPT_MODULE_ONLY_PROPERTIES: &[&str] = &["callback", "RenderModal", "isEligible"];

/// Origin metadata attached to every registered entity action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityActionOrigin {
    pub registered_by: String,
}

/// A registered entity action definition (serializable subset of the DataViews Action API).
#[derive(Debug, Clone, PartialEq)]
pub struct EntityActionDefinition {
    pub id: String,
    /// Arbitrary serializable properties (`label`, `isPrimary`, `supportsBulk`,
    /// `context`, `modalHeader`, `modalSize`, etc.).
    pub properties: JsonMap<String, JsonValue>,
    pub origin: EntityActionOrigin,
}

impl EntityActionDefinition {
    /// Creates a new action definition with the given `id`.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            properties: JsonMap::new(),
            origin: EntityActionOrigin {
                registered_by: String::new(),
            },
        }
    }

    /// Builder helper to attach a property to this action definition.
    pub fn with_prop(mut self, key: impl Into<String>, value: impl Into<JsonValue>) -> Self {
        self.properties.insert(key.into(), value.into());
        self
    }

    /// Returns the `label` property if set to a string.
    pub fn label(&self) -> Option<&str> {
        self.properties.get("label").and_then(JsonValue::as_str)
    }

    /// Serializes this action definition into the JSON shape served by
    /// `/wp/v2/entity-actions`.
    pub fn to_json(&self) -> JsonValue {
        let mut obj = self.properties.clone();
        obj.insert("id".to_owned(), JsonValue::String(self.id.clone()));
        let mut origin = JsonMap::new();
        origin.insert(
            "registeredBy".to_owned(),
            JsonValue::String(self.origin.registered_by.clone()),
        );
        obj.insert("origin".to_owned(), JsonValue::Object(origin));
        JsonValue::Object(obj)
    }
}

/// Script module entry returned by [`EntityActionsRegistry::get_registered_action_modules()`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityActionModule {
    pub id: String,
    pub actions: Vec<String>,
}

/// Rust port of WordPress 7.2's `WP_Entity_Actions_Registry`.
#[derive(Debug, Clone, Default)]
pub struct EntityActionsRegistry {
    actions: BTreeMap<String, BTreeMap<String, Vec<EntityActionDefinition>>>,
    action_modules: BTreeMap<String, BTreeMap<String, Vec<EntityActionModule>>>,
    initialized: bool,
    initializing: bool,
    diagnostics: Vec<String>,
}

impl EntityActionsRegistry {
    /// Creates an uninitialized registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs the `wp_entity_actions_api_init` initialization phase once.
    ///
    /// Mutations (`register`, `unregister`) are only accepted while this closure is running.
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
            "{method}: Actions can only be registered and unregistered on the `wp_entity_actions_api_init` action."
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
        actions: &[EntityActionDefinition],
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
        if actions.is_empty() {
            self.diagnostics.push(format!(
                "{method}: The actions must be a list of non-empty action definitions."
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

    fn report_and_strip_invalid_values(
        &mut self,
        method: &str,
        kind: &str,
        name: &str,
        actions: &mut [EntityActionDefinition],
    ) {
        let mut invalid = Vec::new();
        for action in actions.iter_mut() {
            if let Some(val) = action.properties.get("context")
                && !val
                    .as_str()
                    .is_some_and(|s| SUPPORTED_ACTION_CONTEXTS.contains(&s))
            {
                invalid.push(format!(
                    "{} (context is not one of {}.)",
                    action.id,
                    SUPPORTED_ACTION_CONTEXTS.join(", ")
                ));
            }
            if let Some(val) = action.properties.get("modalSize")
                && !val
                    .as_str()
                    .is_some_and(|s| SUPPORTED_ACTION_MODAL_SIZES.contains(&s))
            {
                invalid.push(format!(
                    "{} (modalSize is not one of {}.)",
                    action.id,
                    SUPPORTED_ACTION_MODAL_SIZES.join(", ")
                ));
            }
            for &prop in SCRIPT_MODULE_ONLY_PROPERTIES {
                if action.properties.remove(prop).is_some() {
                    invalid.push(format!(
                        "{} ({prop} can only come from a script module, so it is removed.)",
                        action.id
                    ));
                }
            }
        }
        if !invalid.is_empty() {
            self.diagnostics.push(format!(
                "{method}: These actions of {kind} \"{name}\" have values DataViews does not support: {}",
                invalid.join(", ")
            ));
        }
    }

    /// `WP_Entity_Actions_Registry::register()` / `wp_register_entity_actions()`.
    pub fn register(
        &mut self,
        origin: &str,
        kind: &str,
        name: &str,
        actions: Vec<EntityActionDefinition>,
        script_module: Option<&str>,
    ) -> Vec<String> {
        let method = "WP_Entity_Actions_Registry::register";
        if !self.validate_arguments(method, origin, kind, name, &actions, script_module) {
            return Vec::new();
        }

        let mut valid = Vec::new();
        let mut invalid_positions = Vec::new();
        for (idx, action) in actions.into_iter().enumerate() {
            if action.id.is_empty() {
                invalid_positions.push(format!("#{}", idx + 1));
            } else {
                valid.push(action);
            }
        }
        if !invalid_positions.is_empty() {
            self.diagnostics.push(format!(
                "{method}: Every action definition must have a non-empty string `id`. Skipped: {}.",
                invalid_positions.join(", ")
            ));
        }
        if valid.is_empty() {
            return Vec::new();
        }

        let existing_ids: Vec<String> = self
            .actions
            .get(kind)
            .and_then(|m| m.get(name))
            .map(|list| list.iter().map(|a| a.id.clone()).collect())
            .unwrap_or_default();

        let mut new_actions: Vec<EntityActionDefinition> = Vec::new();
        let mut duplicated = Vec::new();
        let mut already_registered = Vec::new();

        for mut action in valid {
            if existing_ids.iter().any(|id| id == &action.id) {
                if !already_registered.contains(&action.id) {
                    already_registered.push(action.id);
                }
            } else if new_actions.iter().any(|a| a.id == action.id) {
                if !duplicated.contains(&action.id) {
                    duplicated.push(action.id);
                }
            } else {
                action.properties.remove("origin");
                action.properties.remove("id");
                action.origin = EntityActionOrigin {
                    registered_by: origin.to_owned(),
                };
                new_actions.push(action);
            }
        }

        if !duplicated.is_empty() {
            self.diagnostics.push(format!(
                "{method}: An action can only be registered once. Duplicate actions of {kind} \"{name}\": {}.",
                duplicated.join(", ")
            ));
        }
        if !already_registered.is_empty() {
            self.diagnostics.push(format!(
                "{method}: An action can only be registered once. Already registered actions of {kind} \"{name}\": {}.",
                already_registered.join(", ")
            ));
        }
        if new_actions.is_empty() {
            return Vec::new();
        }

        self.report_and_strip_invalid_values(method, kind, name, &mut new_actions);

        let registered_ids: Vec<String> = new_actions.iter().map(|a| a.id.clone()).collect();
        self.actions
            .entry(kind.to_owned())
            .or_default()
            .entry(name.to_owned())
            .or_default()
            .extend(new_actions);

        self.add_action_module(kind, name, &registered_ids, script_module);
        registered_ids
    }

    /// `WP_Entity_Actions_Registry::unregister()` / `wp_unregister_entity_actions()`.
    pub fn unregister(
        &mut self,
        kind: &str,
        name: &str,
        ids: Option<&[&str]>,
    ) -> Vec<EntityActionDefinition> {
        let method = "WP_Entity_Actions_Registry::unregister";
        if !self.require_initializing(method) || !self.validate_entity(method, kind, name) {
            return Vec::new();
        }

        let Some(ids_slice) = ids else {
            let removed = self
                .actions
                .get_mut(kind)
                .and_then(|m| m.remove(name))
                .unwrap_or_default();
            if let Some(mod_map) = self.action_modules.get_mut(kind) {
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
                "{method}: Every action id must be a non-empty string. Skipped: {}.",
                invalid_positions.join(", ")
            ));
        }
        if valid_ids.is_empty() {
            return Vec::new();
        }

        let mut removed = Vec::new();
        if let Some(list) = self.actions.get_mut(kind).and_then(|m| m.get_mut(name)) {
            let mut kept = Vec::with_capacity(list.len());
            for action in std::mem::take(list) {
                if valid_ids.contains(&action.id.as_str()) {
                    removed.push(action);
                } else {
                    kept.push(action);
                }
            }
            *list = kept;
        }
        if removed.is_empty() {
            return Vec::new();
        }

        let removed_ids: Vec<String> = removed.iter().map(|a| a.id.clone()).collect();
        if let Some(modules) = self
            .action_modules
            .get_mut(kind)
            .and_then(|m| m.get_mut(name))
        {
            for module in modules.iter_mut() {
                module.actions.retain(|aid| !removed_ids.contains(aid));
            }
            modules.retain(|m| !m.actions.is_empty());
        }
        self.forget_empty_entity(kind, name);
        removed
    }

    /// `WP_Entity_Actions_Registry::get_registered()` / `wp_get_registered_entity_actions()`.
    pub fn get_registered(&self, kind: &str, name: &str) -> Vec<&EntityActionDefinition> {
        if kind.is_empty() || name.is_empty() {
            return Vec::new();
        }
        self.actions
            .get(kind)
            .and_then(|m| m.get(name))
            .map(|list| list.iter().collect())
            .unwrap_or_default()
    }

    /// `WP_Entity_Actions_Registry::get_all_registered()`.
    pub fn get_all_registered(
        &self,
    ) -> &BTreeMap<String, BTreeMap<String, Vec<EntityActionDefinition>>> {
        &self.actions
    }

    /// `WP_Entity_Actions_Registry::get_registered_action_modules()`.
    pub fn get_registered_action_modules(
        &self,
        kind: &str,
        name: &str,
    ) -> Vec<&EntityActionModule> {
        if kind.is_empty() || name.is_empty() {
            return Vec::new();
        }
        self.action_modules
            .get(kind)
            .and_then(|m| m.get(name))
            .map(|list| list.iter().collect())
            .unwrap_or_default()
    }

    /// `WP_Entity_Actions_Registry::get_all_registered_action_modules()`.
    pub fn get_all_registered_action_modules(
        &self,
    ) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
        let mut out: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for (kind, entities) in &self.action_modules {
            let mut kind_map = BTreeMap::new();
            for (name, modules) in entities {
                kind_map.insert(name.clone(), modules.iter().map(|m| m.id.clone()).collect());
            }
            out.insert(kind.clone(), kind_map);
        }
        out
    }

    fn add_action_module(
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
            .action_modules
            .entry(kind.to_owned())
            .or_default()
            .entry(name.to_owned())
            .or_default();
        if let Some(existing) = modules.iter_mut().find(|m| m.id == module_id) {
            for id in ids {
                if !existing.actions.contains(id) {
                    existing.actions.push(id.clone());
                }
            }
        } else {
            modules.push(EntityActionModule {
                id: module_id.to_owned(),
                actions: ids.to_vec(),
            });
        }
    }

    fn forget_empty_entity(&mut self, kind: &str, name: &str) {
        if let Some(entities) = self.actions.get_mut(kind) {
            if entities.get(name).is_some_and(Vec::is_empty) {
                entities.remove(name);
            }
            if entities.is_empty() {
                self.actions.remove(kind);
            }
        }
        if let Some(entities) = self.action_modules.get_mut(kind) {
            if entities.get(name).is_some_and(Vec::is_empty) {
                entities.remove(name);
            }
            if entities.is_empty() {
                self.action_modules.remove(kind);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_strips_script_module_only_props_and_reports_invalid_values() {
        let mut reg = EntityActionsRegistry::new();
        reg.initialize_with(|r| {
            let ids = r.register(
                "my-plugin",
                "postType",
                "page",
                vec![
                    EntityActionDefinition::new("duplicate")
                        .with_prop("label", "Duplicate")
                        .with_prop("context", "list")
                        .with_prop("modalSize", "medium")
                        .with_prop("supportsBulk", true),
                    EntityActionDefinition::new("bad-props")
                        .with_prop("label", "Bad")
                        .with_prop("context", "grid")
                        .with_prop("modalSize", "huge")
                        .with_prop("callback", "fn()")
                        .with_prop("RenderModal", "Comp")
                        .with_prop("isEligible", "fn()"),
                ],
                Some("my-plugin/actions"),
            );
            assert_eq!(ids, vec!["duplicate", "bad-props"]);
        });

        let actions = reg.get_registered("postType", "page");
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].origin.registered_by, "my-plugin");
        assert_eq!(actions[0].to_json()["origin"]["registeredBy"], "my-plugin");

        // Script-module-only props were stripped from bad-props.
        assert!(!actions[1].properties.contains_key("callback"));
        assert!(!actions[1].properties.contains_key("RenderModal"));
        assert!(!actions[1].properties.contains_key("isEligible"));
        // Unsupported context / modalSize are kept with diagnostic notice (matching WP 7.2).
        assert_eq!(actions[1].properties["context"], "grid");
        assert_eq!(actions[1].properties["modalSize"], "huge");
        assert!(
            reg.diagnostics()
                .iter()
                .any(|d| d.contains("callback can only come from a script module"))
        );

        let modules = reg.get_registered_action_modules("postType", "page");
        assert_eq!(modules.len(), 1);
        assert_eq!(modules[0].id, "my-plugin/actions");
        assert_eq!(modules[0].actions, vec!["duplicate", "bad-props"]);
    }

    #[test]
    fn unregister_and_immutability_enforced() {
        let mut reg = EntityActionsRegistry::new();
        assert!(
            reg.register(
                "core",
                "postType",
                "post",
                vec![EntityActionDefinition::new("trash")],
                None,
            )
            .is_empty()
        );

        reg.initialize_with(|r| {
            r.register(
                "core",
                "postType",
                "post",
                vec![
                    EntityActionDefinition::new("trash").with_prop("label", "Move to Trash"),
                    EntityActionDefinition::new("view").with_prop("label", "View"),
                ],
                Some("@wordpress/core-actions/post"),
            );
            let removed = r.unregister("postType", "post", Some(&["trash"]));
            assert_eq!(removed.len(), 1);
            assert_eq!(removed[0].id, "trash");
            assert_eq!(
                r.get_registered_action_modules("postType", "post")[0].actions,
                vec!["view"]
            );
        });

        // Cannot unregister after init completes.
        assert!(reg.unregister("postType", "post", None).is_empty());
        assert_eq!(reg.get_registered("postType", "post").len(), 1);
    }
}
