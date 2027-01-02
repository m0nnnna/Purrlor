//! `settings.json` beside the app's data: what it does as a program. The same names as the app before this one
//! used, so that on an update they stay as they were.
use std::{fs, path::Path};

use serde_json::{Map, Value, json};

/// The smallest and the largest that everything is drawn.
pub const ZOOMS: (f64, f64) = (0.5, 3.0);

/// This many tenths more or less, or as it was made with none.
pub fn zoomed(zoom: f64, by: i32) -> f64 {
    if by == 0 { 1.0 } else { ((zoom * 10.0).round() + f64::from(by)).clamp(ZOOMS.0 * 10.0, ZOOMS.1 * 10.0) / 10.0 }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub bounds: Option<Bounds>,
    pub maximized: bool,
    pub start_on_login: bool,
    pub close_to_tray: bool,
    pub auto_update: bool,
    /// How large everything is drawn: 1 is as the system has it.
    pub zoom: f64,
    /// It has said once that closing the window keeps it running.
    pub tray_hint_shown: bool,
    /// The server the app before this one was pointed at.
    pub server: Option<String>,
    /// Everything in the file, so that what this doesn't know of stays in it.
    rest: Map<String, Value>,
}

impl Settings {
    pub fn parse(text: &str) -> Self {
        let rest = match serde_json::from_str(text) {
            Ok(Value::Object(all)) => all,
            _ => Map::new(),
        };
        // The first app wrote the names with capitals.
        let get = |name: &str, old: &str| rest.get(name).or_else(|| rest.get(old));
        let flag = |name: &str, old: &str, otherwise: bool| get(name, old).and_then(Value::as_bool).unwrap_or(otherwise);
        let bounds = get("bounds", "Bounds").and_then(|bounds| {
            let side = |name: &str, old: &str| bounds.get(name).or_else(|| bounds.get(old)).and_then(Value::as_f64).filter(|side| side.is_finite());
            Some(Bounds { x: side("x", "X")?, y: side("y", "Y")?, width: side("width", "Width")?, height: side("height", "Height")? })
        });
        Self {
            bounds,
            maximized: flag("maximized", "Maximized", false),
            start_on_login: flag("startOnLogin", "StartWithWindows", false),
            close_to_tray: flag("closeToTray", "CloseToTray", true),
            auto_update: flag("autoUpdate", "AutoUpdate", true),
            zoom: get("zoom", "Zoom").and_then(Value::as_f64).filter(|zoom| (ZOOMS.0..=ZOOMS.1).contains(zoom)).unwrap_or(1.0),
            tray_hint_shown: flag("trayHintShown", "TrayHintShown", false),
            server: get("serverUrl", "ServerUrl").and_then(Value::as_str).filter(|server| !server.is_empty()).map(str::to_owned),
            rest,
        }
    }

    pub fn write(&self) -> String {
        let mut all = self.rest.clone();
        let mut put = |name: &str, value: Value| all.insert(name.to_owned(), value);
        put("version", json!(2));
        put("maximized", json!(self.maximized));
        put("startOnLogin", json!(self.start_on_login));
        put("closeToTray", json!(self.close_to_tray));
        put("autoUpdate", json!(self.auto_update));
        put("zoom", json!(self.zoom));
        put("trayHintShown", json!(self.tray_hint_shown));
        if let Some(Bounds { x, y, width, height }) = self.bounds {
            put("bounds", json!({ "x": x, "y": y, "width": width, "height": height }));
        }
        serde_json::to_string_pretty(&all).unwrap_or_default()
    }

    /// The first of these files that there is.
    pub fn read(places: &[&Path]) -> Self {
        Self::parse(&places.iter().find_map(|place| fs::read_to_string(place).ok()).unwrap_or_default())
    }

    /// Written beside and renamed over, so that a crash can't leave half a file.
    pub fn save(&self, path: &Path) {
        let beside = path.with_extension("tmp");
        if fs::write(&beside, self.write()).is_ok() {
            let _ = fs::rename(&beside, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_or_wrong_is_as_new() {
        for text in ["", "no", "[1]", r#"{"closeToTray":"yes","bounds":{"x":1}}"#] {
            let settings = Settings::parse(text);
            assert!(settings.close_to_tray && settings.auto_update && !settings.start_on_login && settings.bounds.is_none(), "{text}");
        }
    }

    #[test]
    fn keeps_what_the_app_before_wrote() {
        let settings = Settings::parse(r#"{"version":2,"serverUrl":"https://purr.example","startOnLogin":true,"closeToTray":false,"bounds":{"x":10,"y":20,"width":900,"height":600},"migrationNoticePending":false}"#);
        assert_eq!(settings.server.as_deref(), Some("https://purr.example"));
        assert!(settings.start_on_login && !settings.close_to_tray);
        assert_eq!(settings.bounds, Some(Bounds { x: 10.0, y: 20.0, width: 900.0, height: 600.0 }));
        let again = settings.write();
        assert!(again.contains("migrationNoticePending") && again.contains("serverUrl"));
        let read = Settings::parse(&again);
        assert_eq!((read.write(), read.bounds, read.server), (again, settings.bounds, settings.server));
    }

    #[test]
    fn reads_the_first_app() {
        let settings = Settings::parse(r#"{"ServerUrl":"https://a.example","StartWithWindows":true,"Bounds":{"X":1,"Y":2,"Width":3,"Height":4}}"#);
        assert!(settings.start_on_login);
        assert_eq!(settings.bounds.map(|bounds| bounds.height), Some(4.0));
    }

    #[test]
    fn everything_is_drawn_larger_in_steps() {
        assert_eq!((zoomed(1.0, 1), zoomed(1.1, 1), zoomed(1.0, -1), zoomed(1.7, 0)), (1.1, 1.2, 0.9, 1.0));
        assert_eq!((zoomed(3.0, 1), zoomed(0.5, -1)), (3.0, 0.5));
        assert_eq!(Settings::parse(r#"{"zoom": 1.3}"#).zoom, 1.3);
        // Nobody could read the settings to put these right.
        assert_eq!((Settings::parse(r#"{"zoom": 0.01}"#).zoom, Settings::parse("{}").zoom), (1.0, 1.0));
        assert_eq!(Settings::parse(&Settings { zoom: 1.3, ..Settings::parse("{}") }.write()).zoom, 1.3);
    }
}
