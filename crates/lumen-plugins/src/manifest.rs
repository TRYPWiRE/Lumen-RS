//! What a plugin is and what it adds to Lumen's menus.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// Oldest Lumen it works with.
    #[serde(default)]
    pub min_app: String,
    #[serde(default = "one")]
    pub abi: i32,
    #[serde(default)]
    pub commands: Vec<Command>,
    /// Extra memory the plugin may use on top of the picture, in MB (capped by Lumen).
    #[serde(default)]
    pub extra_memory_mb: u32,
    /// Catalogue section, e.g. "Filters", "Adjustments", "AI".
    #[serde(default)]
    pub category: String,
    /// What the plugin may use beyond pictures. Lumen lists these and asks before installing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
    /// A window Lumen provides for this plugin (e.g. "web-images"); the plugin supplies its logic.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub panel: String,
}

/// Permissions a plugin can ask for, and how Lumen explains them before installing.
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("browser", "Open web pages in a browser window (Microsoft Edge or Chrome, using its own Lumen profile), read the pages you open there, and download their images"),
];

/// Windows Lumen can provide for plugins, and the permission each needs.
pub const PANELS: &[(&str, &str)] = &[("web-images", "browser")];

pub fn permission_text(p: &str) -> &'static str {
    PERMISSIONS.iter().find(|(k, _)| *k == p).map(|(_, t)| *t).unwrap_or("Something this Lumen doesn't know about")
}

/// Top-level menus a plugin may add to. Anything else goes under Plugins.
pub const MENUS: &[&str] = &["Filter", "Image", "Layer", "Select", "Plugins"];

fn one() -> i32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Command {
    pub id: String,
    pub name: String,
    /// Where it goes, e.g. "Filter/Blur" or "Image/Adjustments".
    #[serde(default = "filter_menu")]
    pub menu: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: Vec<Param>,
    /// Live preview while the dialog is open (default on).
    #[serde(default = "yes")]
    pub preview: bool,
    /// Settings used for the catalogue's preview animation (stronger than the defaults so the change shows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demo: Option<serde_json::Map<String, serde_json::Value>>,
}

fn filter_menu() -> String {
    "Filter".into()
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Param {
    pub id: String,
    pub label: String,
    #[serde(flatten)]
    pub kind: ParamKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ParamKind {
    Float { min: f64, max: f64, default: f64, #[serde(default)] step: f64, #[serde(default)] unit: String },
    Int { min: i64, max: i64, default: i64, #[serde(default)] unit: String },
    Bool { default: bool },
    Choice { options: Vec<String>, #[serde(default)] default: usize },
    Color { default: String },
}

impl Param {
    /// The default value as JSON (what the plugin gets if the user changes nothing).
    pub fn default_value(&self) -> serde_json::Value {
        match &self.kind {
            ParamKind::Float { default, .. } => (*default).into(),
            ParamKind::Int { default, .. } => (*default).into(),
            ParamKind::Bool { default } => (*default).into(),
            ParamKind::Choice { default, .. } => (*default).into(),
            ParamKind::Color { default } => default.clone().into(),
        }
    }
}

impl Command {
    /// The menu path to put this under, e.g. ["Filter", "Blur"]; unknown top-level menus go under Plugins.
    pub fn menu_path(&self) -> Vec<String> {
        let mut parts: Vec<String> = self.menu.split('/').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        if parts.is_empty() || !MENUS.contains(&parts[0].as_str()) {
            parts.insert(0, "Plugins".into());
        }
        parts
    }
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> crate::Result<Manifest> {
        let m: Manifest = serde_json::from_slice(bytes).map_err(|e| crate::Error::Invalid(format!("The plugin's manifest is damaged: {e}")))?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> crate::Result<()> {
        let ok_id = |s: &str| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !ok_id(&self.id) {
            return Err(crate::Error::Invalid(format!("“{}” isn't a valid plugin id.", self.id)));
        }
        if self.name.trim().is_empty() || self.name.len() > 80 {
            return Err(crate::Error::Invalid("The plugin needs a name.".into()));
        }
        if self.abi != 1 {
            return Err(crate::Error::Invalid(format!("{} needs a newer Lumen (plugin format {}).", self.name, self.abi)));
        }
        if self.commands.len() > 100 {
            return Err(crate::Error::Invalid("Too many commands.".into()));
        }
        if self.author.len() > 80 || self.description.len() > 2000 || self.category.len() > 40 || self.min_app.len() > 32 {
            return Err(crate::Error::Invalid("The plugin's details are too long.".into()));
        }
        if let Some(p) = self.permissions.iter().find(|p| !PERMISSIONS.iter().any(|(k, _)| k == p)) {
            return Err(crate::Error::Invalid(format!("The plugin asks for “{p}”, which this Lumen doesn't offer - update Lumen.")));
        }
        if !self.panel.is_empty() {
            match PANELS.iter().find(|(k, _)| *k == self.panel) {
                None => return Err(crate::Error::Invalid(format!("The plugin needs a newer Lumen (window “{}”).", self.panel))),
                Some((_, need)) if !self.permissions.iter().any(|p| p == need) =>
                    return Err(crate::Error::Invalid("The plugin's window needs a permission it doesn't ask for.".into())),
                _ => {}
            }
        }
        if self.version.trim().is_empty() || self.version.len() > 32 {
            return Err(crate::Error::Invalid("The plugin needs a version.".into()));
        }
        let mut seen = std::collections::HashSet::new();
        for c in &self.commands {
            let bad = |why: &str| crate::Error::Invalid(format!("Command “{}” is invalid: {why}.", c.id));
            if !ok_id(&c.id) || c.name.trim().is_empty() || c.name.len() > 80 || c.params.len() > 32 || !seen.insert(&c.id) {
                return Err(bad("id, name or parameter count"));
            }
            if c.description.len() > 1000 {
                return Err(bad("description too long"));
            }
            if c.menu.len() > 120 || c.menu.split('/').count() > 4 || c.menu.split('/').any(|p| p.trim().is_empty()) {
                return Err(bad("menu path"));
            }
            let mut pids = std::collections::HashSet::new();
            for p in &c.params {
                if !ok_id(&p.id) || p.label.len() > 80 || !pids.insert(&p.id) {
                    return Err(bad("parameter id"));
                }
                let ok = match &p.kind {
                    ParamKind::Float { min, max, default, step, .. } => min.is_finite() && max.is_finite() && min <= max
                        && (*min..=*max).contains(default) && step.is_finite() && *step >= 0.0,
                    ParamKind::Int { min, max, default, .. } => min <= max && (*min..=*max).contains(default),
                    ParamKind::Bool { .. } => true,
                    ParamKind::Choice { options, default } => !options.is_empty() && options.len() <= 64 && *default < options.len(),
                    ParamKind::Color { default } => {
                        let h = default.trim_start_matches('#');
                        h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit())
                    }
                };
                if !ok {
                    return Err(bad(&format!("parameter “{}” has bad limits", p.id)));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_params() {
        let json = r##"{"id":"basic-filters","name":"Basic Filters","version":"1.0.0","commands":[
            {"id":"blur","name":"Gaussian Blur…","menu":"Filter/Blur","params":[
                {"id":"radius","label":"Radius","kind":"float","min":0.1,"max":250,"default":3,"unit":"px"},
                {"id":"mono","label":"Monochromatic","kind":"bool","default":false},
                {"id":"edge","label":"Edges","kind":"choice","options":["Wrap","Repeat"]},
                {"id":"tint","label":"Tint","kind":"color","default":"#ff0000"}]}]}"##;
        let m = Manifest::parse(json.as_bytes()).unwrap();
        assert_eq!(m.commands[0].params.len(), 4);
        assert_eq!(m.commands[0].params[0].default_value(), serde_json::json!(3.0));
        assert!(m.commands[0].preview);
        assert!(Manifest::parse(br#"{"id":"Bad Id","name":"x","version":"1"}"#).is_err());
        assert!(Manifest::parse(br#"{"id":"ok","name":"x","version":"1","abi":2}"#).is_err());
        assert!(Manifest::parse(br#"{"id":"ok","name":"x","version":"1","commands":[{"id":"a","name":"A","params":[
            {"id":"r","label":"R","kind":"int","min":5,"max":1,"default":3}]}]}"#).is_err(), "min > max");
        assert!(Manifest::parse(br#"{"id":"ok","name":"x","version":"1","commands":[{"id":"a","name":"A"},{"id":"a","name":"B"}]}"#).is_err());
        assert!(Manifest::parse(br#"{"id":"ok","name":"x","version":"1","permissions":["files"]}"#).is_err(), "unknown permission");
        assert!(Manifest::parse(br#"{"id":"ok","name":"x","version":"1","panel":"web-images"}"#).is_err(), "panel without permission");
        assert!(Manifest::parse(br#"{"id":"ok","name":"x","version":"1","panel":"web-images","permissions":["browser"]}"#).is_ok());
        let c = Command { id: "x".into(), name: "X".into(), menu: "Edit/Danger".into(), description: String::new(), params: vec![], preview: true, demo: None };
        assert_eq!(c.menu_path(), vec!["Plugins", "Edit", "Danger"]);
    }
}
