//! A plugin's `plugin.toml`: what it is, where it can be placed and its settings (the
//! settings application builds a form from them, the shell takes their defaults).
//!
//! ```toml
//! version = "1.0.0"
//! title = { en = "Weather", pl = "Pogoda" }
//! description = { en = "The weather and a forecast.", pl = "Pogoda i prognoza." }
//! author = "Jantar"
//! license = "GPL-3.0-or-later"
//! icon = "weather-few-clouds"
//! places = ["panel", "desktop"]   # also "screensaver" (its animation) and "amber"
//! category = "information"       # how lists group it; see `Category`
//! requires = ["curl"]
//!
//! [[settings]]
//! key = "city"
//! type = "string"
//! default = ""
//! label = { en = "City", pl = "Miasto" }
//! ```
//!
//! A plugin for amber, the file manager, says which files it is for and the columns it
//! adds to the panels:
//!
//! ```toml
//! places = ["amber"]
//! match = ["image/*", "*.svg"]   # MIME types or name masks; none: every file
//!
//! [[columns]]
//! id = "size"
//! title = { en = "Dimensions", pl = "Wymiary" }
//! width = 10                     # characters
//! ```
//!
//! `preview = true`: the plugin shows its files in amber's viewer (F3) through its
//! `preview(path, info)`.
//! `details = true`: the plugin tells more about the file under amber's cursor, in the
//! sidebar's details, through its `details(path, info)`.
//!
//! Unknown keys are allowed, so a plugin written for a newer Jantar still loads.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::Lang;

/// A text in several languages (`{ en = "…", pl = "…" }`) or one text for all.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Texts {
    One(String),
    Many(BTreeMap<String, String>),
}

impl Default for Texts {
    fn default() -> Self {
        Texts::One(String::new())
    }
}

impl Texts {
    /// The text in `lang`, else English, else any.
    pub fn get(&self, lang: Lang) -> &str {
        match self {
            Texts::One(s) => s,
            Texts::Many(m) => m
                .get(lang.code())
                .or_else(|| m.get("en"))
                .or_else(|| m.values().next())
                .map_or("", String::as_str),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Texts::One(s) => s.is_empty(),
            Texts::Many(m) => m.values().all(String::is_empty),
        }
    }
}

/// Where a plugin can be shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Panel,
    Desktop,
    /// The screensaver's animation: a board of cells over the whole monitor.
    Screensaver,
    /// amber, the file manager: columns of its panels.
    Amber,
}

/// The group a plugin is listed under (in the settings and on the website). A name
/// this Jantar does not know, or none, lists it under Other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Category {
    /// Others use this computer from afar: first in every list, so that it is never overlooked.
    Remote,
    /// The computer itself: processor, memory, disks, sensors, updates.
    System,
    /// From the internet or the calendar: weather, rates, name days.
    Information,
    /// Things to do: notes, timers.
    Tools,
    /// Players and sound.
    Media,
    /// To look at: the Game of Life, ants, falling sand.
    Fun,
    /// amber: pictures.
    Images,
    /// amber: texts and data files.
    Documents,
    #[default]
    Other,
}

impl Category {
    /// Every category, in the order lists show them.
    pub const ALL: [Category; 9] = [
        Category::Remote,
        Category::System,
        Category::Information,
        Category::Tools,
        Category::Media,
        Category::Fun,
        Category::Images,
        Category::Documents,
        Category::Other,
    ];

    /// The name used in `plugin.toml` and the catalog's index.
    pub fn name(self) -> &'static str {
        match self {
            Category::Remote => "remote",
            Category::System => "system",
            Category::Information => "information",
            Category::Tools => "tools",
            Category::Media => "media",
            Category::Fun => "fun",
            Category::Images => "images",
            Category::Documents => "documents",
            Category::Other => "other",
        }
    }

    /// The category named `name`; an unknown name is Other.
    pub fn from_name(name: &str) -> Category {
        Category::ALL
            .into_iter()
            .find(|c| c.name() == name)
            .unwrap_or_default()
    }
}

impl<'de> Deserialize<'de> for Category {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Category::from_name(&String::deserialize(d)?))
    }
}

/// A column a plugin adds to amber's panels.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Column {
    /// Unique within the plugin: letters, digits, `-` and `_`.
    pub id: String,
    #[serde(default)]
    pub title: Texts,
    /// The column's width in characters.
    #[serde(default = "column_width")]
    pub width: u32,
}

fn column_width() -> u32 {
    10
}

/// The most characters a plugin's column may take.
pub const MAX_COLUMN_WIDTH: u32 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    String,
    Int,
    Float,
    Bool,
    Choice,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Choice {
    pub value: String,
    #[serde(default)]
    pub label: Texts,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Setting {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: SettingKind,
    pub default: Option<toml::Value>,
    #[serde(default)]
    pub label: Texts,
    #[serde(default)]
    pub help: Texts,
    pub min: Option<f64>,
    pub max: Option<f64>,
    #[serde(default)]
    pub choices: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub title: Texts,
    #[serde(default)]
    pub description: Texts,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    pub icon: Option<String>,
    #[serde(default = "panel_only")]
    pub places: Vec<Place>,
    #[serde(default)]
    pub category: Category,
    /// Programs the plugin runs (shown before installing, checked in PATH).
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub settings: Vec<Setting>,
    /// Several desktop tiles at once (e.g. notes), each told apart by its tile id.
    #[serde(default)]
    pub multiple: bool,
    /// amber: the files it is for, as MIME types (`image/*`) or name masks (`*.md`);
    /// empty: every file.
    #[serde(default, rename = "match")]
    pub matches: Vec<String>,
    /// amber: the columns it adds.
    #[serde(default)]
    pub columns: Vec<Column>,
    /// amber: it shows its files in the viewer (F3).
    #[serde(default)]
    pub preview: bool,
    /// amber: it adds lines to the sidebar's details of its files.
    #[serde(default)]
    pub details: bool,
}

fn panel_only() -> Vec<Place> {
    vec![Place::Panel]
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: String::new(),
            title: Texts::default(),
            description: Texts::default(),
            author: String::new(),
            license: String::new(),
            icon: None,
            places: panel_only(),
            category: Category::Other,
            requires: Vec::new(),
            settings: Vec::new(),
            multiple: false,
            matches: Vec::new(),
            columns: Vec::new(),
            preview: false,
            details: false,
        }
    }
}

impl Manifest {
    /// Parse `plugin.toml`; a setting whose default does not fit its type is an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        let m: Manifest = toml::from_str(text).map_err(|e| e.to_string())?;
        for s in &m.settings {
            if s.key.is_empty() {
                return Err("a setting without a key".into());
            }
            if let Some(d) = &s.default
                && !fits(s, d)
            {
                return Err(format!("setting {}: the default does not fit its type", s.key));
            }
            if s.kind == SettingKind::Choice && s.choices.is_empty() {
                return Err(format!("setting {}: a choice without choices", s.key));
            }
        }
        for (i, c) in m.columns.iter().enumerate() {
            if !crate::is_plugin_name(&c.id) {
                return Err(format!("column \"{}\": letters, digits, '-' and '_' only", c.id));
            }
            if m.columns[..i].iter().any(|o| o.id == c.id) {
                return Err(format!("column \"{}\" twice", c.id));
            }
            if !(1..=MAX_COLUMN_WIDTH).contains(&c.width) {
                return Err(format!("column {}: width from 1 to {MAX_COLUMN_WIDTH}", c.id));
            }
        }
        Ok(m)
    }

    /// The settings' defaults, under `[plugins.<name>]`'s own values.
    pub fn merged(&self, own: &toml::Table) -> toml::Table {
        let mut t: toml::Table = self
            .settings
            .iter()
            .filter_map(|s| Some((s.key.clone(), s.default.clone()?)))
            .collect();
        for (k, v) in own {
            t.insert(k.clone(), v.clone());
        }
        t
    }

    pub fn shows_on(&self, place: Place) -> bool {
        self.places.contains(&place)
    }
}

/// A value fits a setting's type (an integer also fits a float).
pub fn fits(s: &Setting, v: &toml::Value) -> bool {
    match (s.kind, v) {
        (SettingKind::String, toml::Value::String(_)) => true,
        (SettingKind::Int, toml::Value::Integer(_)) => true,
        (SettingKind::Float, toml::Value::Float(_) | toml::Value::Integer(_)) => true,
        (SettingKind::Bool, toml::Value::Boolean(_)) => true,
        (SettingKind::Choice, toml::Value::String(x)) => s.choices.iter().any(|c| &c.value == x),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WEATHER: &str = r#"
version = "1.0.0"
title = { en = "Weather", pl = "Pogoda" }
icon = "weather-few-clouds"
places = ["panel", "desktop"]
category = "information"
requires = ["curl"]
future_key = 1

[[settings]]
key = "city"
type = "string"
default = ""
label = { en = "City", pl = "Miasto" }

[[settings]]
key = "units"
type = "choice"
default = "metric"
choices = [{ value = "metric", label = "°C" }, { value = "imperial", label = "°F" }]

[[settings]]
key = "interval"
type = "int"
default = 30
min = 10
"#;

    #[test]
    fn parses_and_merges() {
        let m = Manifest::parse(WEATHER).expect("manifest");
        assert_eq!(m.title.get(Lang::Pl), "Pogoda");
        assert_eq!(m.title.get(Lang::De), "Weather");
        assert!(m.shows_on(Place::Desktop));
        assert_eq!(m.category, Category::Information);
        let own: toml::Table = toml::from_str("city = \"Gdańsk\"\nextra = true").expect("toml");
        let t = m.merged(&own);
        assert_eq!(t["city"].as_str(), Some("Gdańsk"));
        assert_eq!(t["units"].as_str(), Some("metric"));
        assert_eq!(t["interval"].as_integer(), Some(30));
        assert_eq!(t["extra"].as_bool(), Some(true));
    }

    #[test]
    fn defaults_and_errors() {
        let m = Manifest::parse("").expect("empty manifest");
        assert_eq!(m.places, vec![Place::Panel]);
        assert!(Manifest::parse("[[settings]]\nkey = \"a\"\ntype = \"int\"\ndefault = \"x\"").is_err());
        assert!(Manifest::parse("[[settings]]\nkey = \"a\"\ntype = \"choice\"").is_err());
        assert!(Manifest::parse("places = [\"moon\"]").is_err());
    }

    #[test]
    fn amber_columns() {
        let m = Manifest::parse(
            "places = [\"amber\"]\nmatch = [\"image/*\"]\n[[columns]]\nid = \"size\"\ntitle = { pl = \"Wymiary\" }\n[[columns]]\nid = \"date\"\nwidth = 16",
        )
        .expect("manifest");
        assert!(m.shows_on(Place::Amber) && !m.shows_on(Place::Panel));
        assert_eq!(m.matches, vec!["image/*"]);
        assert!(!m.preview && Manifest::parse("preview = true").expect("parses").preview);
        assert!(!m.details && Manifest::parse("details = true").expect("parses").details);
        assert_eq!((m.columns[0].width, m.columns[1].width), (10, 16));
        assert_eq!(m.columns[0].title.get(Lang::Pl), "Wymiary");
        let col = |c: &str| Manifest::parse(&format!("[[columns]]\n{c}"));
        assert!(col("id = \"a b\"").is_err());
        assert!(col("id = \"a\"\nwidth = 0").is_err());
        assert!(Manifest::parse("[[columns]]\nid = \"a\"\n[[columns]]\nid = \"a\"").is_err());
    }

    #[test]
    fn categories_by_name() {
        for c in Category::ALL {
            assert_eq!(Category::from_name(c.name()), c);
        }
        // A category of a newer Jantar, or none at all.
        assert_eq!(
            Manifest::parse("category = \"games\"")
                .expect("manifest")
                .category,
            Category::Other
        );
        assert_eq!(Manifest::parse("").expect("manifest").category, Category::Other);
    }
}
