//! Parameter definitions for graphics, effects and masks
//! (`apps/web/src/params/`). The inspector renders a field per definition.

use crate::model::{ParamValue, ParamValues};

#[derive(Debug, Clone, PartialEq)]
pub enum ParamKind {
    Number {
        default: f64,
        min: f64,
        max: Option<f64>,
        step: f64,
        /// display = stored * multiplier (e.g. 100 for percentages).
        display_multiplier: Option<f64>,
    },
    Boolean {
        default: bool,
    },
    Color {
        default: String,
    },
    Select {
        default: String,
        options: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamDef {
    pub key: String,
    pub label: String,
    /// "stroke" groups stroke params together in the inspector.
    pub group: Option<String>,
    pub kind: ParamKind,
}

impl ParamDef {
    pub fn number(key: &str, label: &str, default: f64, min: f64, max: Option<f64>, step: f64) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            group: None,
            kind: ParamKind::Number { default, min, max, step, display_multiplier: None },
        }
    }

    pub fn boolean(key: &str, label: &str, default: bool) -> Self {
        Self { key: key.into(), label: label.into(), group: None, kind: ParamKind::Boolean { default } }
    }

    pub fn color(key: &str, label: &str, default: &str) -> Self {
        Self { key: key.into(), label: label.into(), group: None, kind: ParamKind::Color { default: default.into() } }
    }

    pub fn select(key: &str, label: &str, default: &str, options: &[(&str, &str)]) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            group: None,
            kind: ParamKind::Select {
                default: default.into(),
                options: options.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect(),
            },
        }
    }

    pub fn in_group(mut self, group: &str) -> Self {
        self.group = Some(group.into());
        self
    }

    pub fn default_value(&self) -> ParamValue {
        match &self.kind {
            ParamKind::Number { default, .. } => ParamValue::Number(*default),
            ParamKind::Boolean { default } => ParamValue::Bool(*default),
            ParamKind::Color { default } => ParamValue::Text(default.clone()),
            ParamKind::Select { default, .. } => ParamValue::Text(default.clone()),
        }
    }

    /// Clamps a stored number for this param. min/max are in display space
    /// when a display multiplier is set (`params/index.ts`).
    pub fn coerce_number(&self, value: f64) -> f64 {
        match &self.kind {
            ParamKind::Number { min, max, display_multiplier, .. } => {
                let multiplier = display_multiplier.unwrap_or(1.0);
                let display = (value * multiplier).max(*min);
                let display = max.map_or(display, |max| display.min(max));
                display / multiplier
            }
            _ => value,
        }
    }
}

pub fn default_values(defs: &[ParamDef]) -> ParamValues {
    defs.iter().map(|def| (def.key.clone(), def.default_value())).collect()
}

/// Built-in effects (`apps/web/src/effects/definitions/`).
pub struct EffectDef {
    pub effect_type: &'static str,
    pub name: &'static str,
    pub params: Vec<ParamDef>,
}

pub fn effect_definitions() -> Vec<EffectDef> {
    vec![EffectDef {
        effect_type: "blur",
        name: "Blur",
        params: vec![ParamDef::number("intensity", "Intensity", 15.0, 0.0, Some(100.0), 1.0)],
    }]
}

pub fn effect_definition(effect_type: &str) -> Option<EffectDef> {
    effect_definitions().into_iter().find(|def| def.effect_type == effect_type)
}
