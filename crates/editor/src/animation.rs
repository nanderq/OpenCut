//! Keyframe animation, ported from `apps/web/src/animation/`.
//!
//! An element's animations are a set of *bindings* (one per animated
//! property path, e.g. `transform.positionX` or `color`) whose components
//! each point at a *channel* of keys. Numbers are one scalar channel, colours
//! four (linear-light RGBA), discrete values one discrete channel.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::MediaTime;

use crate::color::{format_linear_rgba, parse_color_linear};
use crate::model::{Element, ElementKind, Transform, new_id};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurveHandle {
    pub dt: f64,
    pub dv: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegmentType {
    Step,
    #[default]
    Linear,
    Bezier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TangentMode {
    Auto,
    Aligned,
    Broken,
    #[default]
    Flat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Interpolation {
    Linear,
    Hold,
    Bezier,
}

impl Interpolation {
    fn segment(self) -> SegmentType {
        match self {
            Self::Linear => SegmentType::Linear,
            Self::Hold => SegmentType::Step,
            Self::Bezier => SegmentType::Bezier,
        }
    }
}

impl SegmentType {
    pub fn interpolation(self) -> Interpolation {
        match self {
            Self::Step => Interpolation::Hold,
            Self::Linear => Interpolation::Linear,
            Self::Bezier => Interpolation::Bezier,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScalarKey {
    pub id: String,
    pub time: MediaTime,
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_handle: Option<CurveHandle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_handle: Option<CurveHandle>,
    #[serde(default)]
    pub segment_to_next: SegmentType,
    #[serde(default)]
    pub tangent_mode: TangentMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiscreteValue {
    Bool(bool),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscreteKey {
    pub id: String,
    pub time: MediaTime,
    pub value: DiscreteValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Extrapolation {
    Hold,
    Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtrapolationModes {
    pub before: Extrapolation,
    pub after: Extrapolation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Channel {
    Scalar {
        keys: Vec<ScalarKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        extrapolation: Option<ExtrapolationModes>,
    },
    Discrete {
        keys: Vec<DiscreteKey>,
    },
}

impl Channel {
    pub fn key_times(&self) -> Vec<(String, MediaTime)> {
        match self {
            Self::Scalar { keys, .. } => keys.iter().map(|key| (key.id.clone(), key.time)).collect(),
            Self::Discrete { keys } => keys.iter().map(|key| (key.id.clone(), key.time)).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Scalar { keys, .. } => keys.is_empty(),
            Self::Discrete { keys } => keys.is_empty(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BindingKind {
    Number,
    Vector2,
    Color,
    Discrete,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindingComponent {
    pub key: String,
    pub channel_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub path: String,
    pub kind: BindingKind,
    pub components: Vec<BindingComponent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_space: Option<String>,
}

impl Binding {
    pub fn new(path: &str, kind: BindingKind) -> Self {
        let keys: &[&str] = match kind {
            BindingKind::Vector2 => &["x", "y"],
            BindingKind::Color => &["r", "g", "b", "a"],
            BindingKind::Number | BindingKind::Discrete => &["value"],
        };
        Self {
            path: path.to_string(),
            kind,
            components: keys
                .iter()
                .map(|key| BindingComponent { key: key.to_string(), channel_id: format!("{path}:{key}") })
                .collect(),
            color_space: (kind == BindingKind::Color).then(|| "srgb-linear".to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ElementAnimations {
    pub bindings: BTreeMap<String, Binding>,
    pub channels: BTreeMap<String, Channel>,
}

/// A property value as animation sees it.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimValue {
    Number(f64),
    Color(String),
    Discrete(DiscreteValue),
}

// ---------------------------------------------------------------------------
// Property registry (`animation/property-registry.ts`)
// ---------------------------------------------------------------------------

pub const POSITION_X: &str = "transform.positionX";
pub const POSITION_Y: &str = "transform.positionY";
pub const SCALE_X: &str = "transform.scaleX";
pub const SCALE_Y: &str = "transform.scaleY";
pub const ROTATE: &str = "transform.rotate";
pub const OPACITY: &str = "opacity";
pub const VOLUME: &str = "volume";
pub const COLOR: &str = "color";
pub const BACKGROUND_COLOR: &str = "background.color";

pub const MIN_TRANSFORM_SCALE: f64 = 0.01;

pub struct NumericSpec {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

pub fn property_kind(path: &str) -> BindingKind {
    match path {
        COLOR | BACKGROUND_COLOR => BindingKind::Color,
        _ => BindingKind::Number,
    }
}

pub fn numeric_spec(path: &str) -> NumericSpec {
    let spec = |min, max, step| NumericSpec { min, max, step };
    match path {
        POSITION_X | POSITION_Y => spec(None, None, Some(1.0)),
        SCALE_X | SCALE_Y => spec(Some(MIN_TRANSFORM_SCALE), None, Some(0.01)),
        ROTATE => spec(Some(-360.0), Some(360.0), Some(1.0)),
        OPACITY => spec(Some(0.0), Some(1.0), Some(0.01)),
        VOLUME => spec(Some(-60.0), Some(20.0), Some(0.01)),
        "background.paddingX" | "background.paddingY" => spec(Some(0.0), None, Some(1.0)),
        "background.offsetX" | "background.offsetY" => spec(None, None, Some(1.0)),
        "background.cornerRadius" => spec(Some(0.0), Some(100.0), Some(1.0)),
        _ => spec(None, None, None),
    }
}

fn coerce_number(path: &str, value: f64) -> Option<f64> {
    if value.is_nan() {
        return None;
    }
    let spec = numeric_spec(path);
    let mut value = value;
    if let Some(step) = spec.step {
        value = (value / step).round() * step;
    }
    if let Some(min) = spec.min {
        value = value.max(min);
    }
    if let Some(max) = spec.max {
        value = value.min(max);
    }
    Some(value)
}

/// Whether `path` can be animated on `element`.
pub fn supports_property(element: &Element, path: &str) -> bool {
    match path {
        POSITION_X | POSITION_Y | SCALE_X | SCALE_Y | ROTATE | OPACITY => element.visual().is_some(),
        VOLUME => element.volume().is_some(),
        COLOR | BACKGROUND_COLOR => matches!(element.kind, ElementKind::Text(_)),
        p if p.starts_with("background.") => matches!(element.kind, ElementKind::Text(_)),
        p if p.starts_with("params.") => matches!(element.kind, ElementKind::Graphic(_)),
        p if p.starts_with("effects.") => element.visual().is_some(),
        _ => false,
    }
}

/// The element's own (un-animated) value for a property.
pub fn base_value(element: &Element, path: &str) -> Option<AnimValue> {
    let visual = element.visual();
    let number = |value: f64| Some(AnimValue::Number(value));
    match path {
        POSITION_X => number(visual?.transform.position.x),
        POSITION_Y => number(visual?.transform.position.y),
        SCALE_X => number(visual?.transform.scale_x),
        SCALE_Y => number(visual?.transform.scale_y),
        ROTATE => number(visual?.transform.rotate),
        OPACITY => number(visual?.opacity),
        VOLUME => number(element.volume()?),
        _ => match &element.kind {
            ElementKind::Text(text) => match path {
                COLOR => Some(AnimValue::Color(text.color.clone())),
                BACKGROUND_COLOR => Some(AnimValue::Color(text.background.color.clone())),
                "background.paddingX" => number(text.background.padding_x),
                "background.paddingY" => number(text.background.padding_y),
                "background.offsetX" => number(text.background.offset_x),
                "background.offsetY" => number(text.background.offset_y),
                "background.cornerRadius" => number(text.background.corner_radius),
                _ => None,
            },
            ElementKind::Graphic(graphic) => {
                let key = path.strip_prefix("params.")?;
                graphic.params.get(key).and_then(|value| value.as_f64()).map(AnimValue::Number)
            }
            _ => None,
        },
    }
}

/// Writes a base value into the element (used when a property without
/// keyframes is edited).
pub fn set_base_value(element: &mut Element, path: &str, value: &AnimValue) {
    let number = match value {
        AnimValue::Number(number) => Some(*number),
        _ => None,
    };
    if let (Some(number), Some(visual)) = (number, element.visual_mut()) {
        match path {
            POSITION_X => return visual.transform.position.x = number,
            POSITION_Y => return visual.transform.position.y = number,
            SCALE_X => return visual.transform.scale_x = number,
            SCALE_Y => return visual.transform.scale_y = number,
            ROTATE => return visual.transform.rotate = number,
            OPACITY => return visual.opacity = number,
            _ => {}
        }
    }
    match (&mut element.kind, path, value) {
        (ElementKind::Audio(audio), VOLUME, AnimValue::Number(v)) => audio.volume = *v,
        (ElementKind::Video(video), VOLUME, AnimValue::Number(v)) => video.volume = Some(*v),
        (ElementKind::Text(text), COLOR, AnimValue::Color(c)) => text.color = c.clone(),
        (ElementKind::Text(text), BACKGROUND_COLOR, AnimValue::Color(c)) => text.background.color = c.clone(),
        (ElementKind::Text(text), "background.paddingX", AnimValue::Number(v)) => text.background.padding_x = *v,
        (ElementKind::Text(text), "background.paddingY", AnimValue::Number(v)) => text.background.padding_y = *v,
        (ElementKind::Text(text), "background.offsetX", AnimValue::Number(v)) => text.background.offset_x = *v,
        (ElementKind::Text(text), "background.offsetY", AnimValue::Number(v)) => text.background.offset_y = *v,
        (ElementKind::Text(text), "background.cornerRadius", AnimValue::Number(v)) => {
            text.background.corner_radius = *v
        }
        (ElementKind::Graphic(graphic), p, AnimValue::Number(v)) if p.starts_with("params.") => {
            graphic.params.insert(p["params.".len()..].to_string(), crate::model::ParamValue::Number(*v));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Interpolation (`animation/interpolation.ts`, `bezier.ts`)
// ---------------------------------------------------------------------------

const BEZIER_SOLVE_ITERATIONS: usize = 20;

fn bezier_point(t: f64, p0: f64, p1: f64, p2: f64, p3: f64) -> f64 {
    let mt = 1.0 - t;
    mt * mt * mt * p0 + 3.0 * mt * mt * t * p1 + 3.0 * mt * t * t * p2 + t * t * t * p3
}

fn default_right_handle(left: &ScalarKey, right: &ScalarKey) -> CurveHandle {
    let span = (right.time.as_ticks() - left.time.as_ticks()) as f64;
    CurveHandle { dt: span / 3.0, dv: (right.value - left.value) / 3.0 }
}

fn default_left_handle(left: &ScalarKey, right: &ScalarKey) -> CurveHandle {
    let span = (right.time.as_ticks() - left.time.as_ticks()) as f64;
    CurveHandle { dt: -span / 3.0, dv: -(right.value - left.value) / 3.0 }
}

fn handles(left: &ScalarKey, right: &ScalarKey) -> (CurveHandle, CurveHandle) {
    (
        left.right_handle.unwrap_or_else(|| default_right_handle(left, right)),
        right.left_handle.unwrap_or_else(|| default_left_handle(left, right)),
    )
}

fn solve_bezier_progress(time: f64, left: &ScalarKey, right: &ScalarKey) -> f64 {
    let (rh, lh) = handles(left, right);
    let (lt, rt) = (left.time.as_ticks() as f64, right.time.as_ticks() as f64);
    let (mut lower, mut upper) = (0.0, 1.0);
    for _ in 0..BEZIER_SOLVE_ITERATIONS {
        let mid = (lower + upper) / 2.0;
        if bezier_point(mid, lt, lt + rh.dt, rt + lh.dt, rt) < time {
            lower = mid;
        } else {
            upper = mid;
        }
    }
    (lower + upper) / 2.0
}

fn sorted_scalar(keys: &[ScalarKey]) -> Vec<ScalarKey> {
    let mut keys = keys.to_vec();
    keys.sort_by_key(|key| key.time);
    keys
}

/// Value of a scalar channel at `time` (ticks, element-local).
pub fn scalar_value_at(keys: &[ScalarKey], extrapolation: Option<ExtrapolationModes>, time: f64, fallback: f64) -> f64 {
    if keys.is_empty() {
        return fallback;
    }
    let keys = sorted_scalar(keys);
    let first = &keys[0];
    let last = &keys[keys.len() - 1];
    let edge = |mode: Extrapolation, edge: &ScalarKey, neighbor: Option<&ScalarKey>| {
        let Some(neighbor) = neighbor.filter(|_| mode == Extrapolation::Linear) else {
            return edge.value;
        };
        let span = (neighbor.time.as_ticks() - edge.time.as_ticks()) as f64;
        if span == 0.0 {
            return edge.value;
        }
        edge.value + ((time - edge.time.as_ticks() as f64) / span) * (neighbor.value - edge.value)
    };
    let first_t = first.time.as_ticks() as f64;
    let last_t = last.time.as_ticks() as f64;
    if time < first_t {
        return edge(extrapolation.map_or(Extrapolation::Hold, |e| e.before), first, keys.get(1));
    }
    if time == first_t {
        return first.value;
    }
    if time > last_t {
        let neighbor = keys.len().checked_sub(2).and_then(|index| keys.get(index));
        return edge(extrapolation.map_or(Extrapolation::Hold, |e| e.after), last, neighbor);
    }
    if time == last_t {
        return last.value;
    }
    for pair in keys.windows(2) {
        let (left, right) = (&pair[0], &pair[1]);
        let (lt, rt) = (left.time.as_ticks() as f64, right.time.as_ticks() as f64);
        if time == rt {
            return right.value;
        }
        if time < lt || time > rt {
            continue;
        }
        if left.segment_to_next == SegmentType::Step {
            return left.value;
        }
        let span = rt - lt;
        if span == 0.0 {
            return right.value;
        }
        let progress = ((time - lt) / span).clamp(0.0, 1.0);
        if left.segment_to_next == SegmentType::Linear {
            return left.value + (right.value - left.value) * progress;
        }
        let t = solve_bezier_progress(time, left, right);
        let (rh, lh) = handles(left, right);
        return bezier_point(t, left.value, left.value + rh.dv, right.value + lh.dv, right.value);
    }
    last.value
}

fn discrete_value_at(keys: &[DiscreteKey], time: f64, fallback: DiscreteValue) -> DiscreteValue {
    let mut sorted: Vec<&DiscreteKey> = keys.iter().collect();
    sorted.sort_by_key(|key| key.time);
    let mut current = fallback;
    for key in sorted {
        if time < key.time.as_ticks() as f64 {
            break;
        }
        current = key.value.clone();
    }
    current
}

/// Element-local time: timeline time minus element start, clamped to the
/// element's duration.
pub fn element_local_time(timeline_time: MediaTime, element: &Element) -> MediaTime {
    let local = timeline_time - element.start_time;
    local.clamp(MediaTime::ZERO, element.duration.max(MediaTime::ZERO))
}

fn decompose(kind: BindingKind, value: &AnimValue) -> Option<BTreeMap<String, ComponentValue>> {
    let mut map = BTreeMap::new();
    match (kind, value) {
        (BindingKind::Number, AnimValue::Number(number)) => {
            map.insert("value".into(), ComponentValue::Number(*number));
        }
        (BindingKind::Color, AnimValue::Color(color)) => {
            let [r, g, b, a] = parse_color_linear(color)?;
            for (key, value) in [("r", r), ("g", g), ("b", b), ("a", a)] {
                map.insert(key.into(), ComponentValue::Number(value));
            }
        }
        (BindingKind::Discrete, AnimValue::Discrete(value)) => {
            map.insert("value".into(), ComponentValue::Discrete(value.clone()));
        }
        _ => return None,
    }
    Some(map)
}

#[derive(Debug, Clone, PartialEq)]
enum ComponentValue {
    Number(f64),
    Discrete(DiscreteValue),
}

/// Resolves the value of `path` at `local_time`, falling back to `fallback`
/// (the element's base value) when the property isn't animated.
pub fn resolve_value(animations: Option<&ElementAnimations>, path: &str, local_time: MediaTime, fallback: AnimValue) -> AnimValue {
    let Some(animations) = animations else { return fallback };
    let Some(binding) = animations.bindings.get(path) else { return fallback };
    let Some(fallback_components) = decompose(binding.kind, &fallback) else { return fallback };
    let time = local_time.as_ticks().max(0) as f64;
    let mut values = BTreeMap::new();
    for component in &binding.components {
        let channel = animations.channels.get(&component.channel_id);
        let fallback_component = fallback_components.get(&component.key).cloned();
        let value = match (channel, fallback_component) {
            (Some(Channel::Scalar { keys, extrapolation }), Some(ComponentValue::Number(fb))) => {
                ComponentValue::Number(scalar_value_at(keys, *extrapolation, time, fb))
            }
            (Some(Channel::Discrete { keys }), Some(ComponentValue::Discrete(fb))) => {
                ComponentValue::Discrete(discrete_value_at(keys, time, fb))
            }
            (_, Some(fb)) => fb,
            (_, None) => return fallback,
        };
        values.insert(component.key.clone(), value);
    }
    let number = |key: &str| match values.get(key) {
        Some(ComponentValue::Number(value)) => Some(*value),
        _ => None,
    };
    match binding.kind {
        BindingKind::Number | BindingKind::Vector2 => number("value").map(AnimValue::Number).unwrap_or(fallback),
        BindingKind::Color => match (number("r"), number("g"), number("b"), number("a")) {
            (Some(r), Some(g), Some(b), Some(a)) => AnimValue::Color(format_linear_rgba([r, g, b, a])),
            _ => fallback,
        },
        BindingKind::Discrete => match values.get("value") {
            Some(ComponentValue::Discrete(value)) => AnimValue::Discrete(value.clone()),
            _ => fallback,
        },
    }
}

pub fn resolve_number(animations: Option<&ElementAnimations>, path: &str, local_time: MediaTime, base: f64) -> f64 {
    match resolve_value(animations, path, local_time, AnimValue::Number(base)) {
        AnimValue::Number(value) => value,
        _ => base,
    }
}

pub fn resolve_color(animations: Option<&ElementAnimations>, path: &str, local_time: MediaTime, base: &str) -> String {
    match resolve_value(animations, path, local_time, AnimValue::Color(base.to_string())) {
        AnimValue::Color(value) => value,
        _ => base.to_string(),
    }
}

pub fn resolve_transform(animations: Option<&ElementAnimations>, base: &Transform, local_time: MediaTime) -> Transform {
    let mut transform = *base;
    transform.position.x = resolve_number(animations, POSITION_X, local_time, base.position.x);
    transform.position.y = resolve_number(animations, POSITION_Y, local_time, base.position.y);
    transform.scale_x = resolve_number(animations, SCALE_X, local_time, base.scale_x);
    transform.scale_y = resolve_number(animations, SCALE_Y, local_time, base.scale_y);
    transform.rotate = resolve_number(animations, ROTATE, local_time, base.rotate);
    transform
}

/// The property's value on `element` at `local_time`, keyframes applied.
pub fn element_value_at(element: &Element, path: &str, local_time: MediaTime) -> Option<AnimValue> {
    let base = base_value(element, path)?;
    Some(resolve_value(element.animations.as_ref(), path, local_time, base))
}

// ---------------------------------------------------------------------------
// Editing (`animation/keyframes.ts`)
// ---------------------------------------------------------------------------

fn normalize_scalar(keys: &mut [ScalarKey]) {
    keys.sort_by_key(|key| key.time);
    let len = keys.len();
    for index in 0..len {
        let previous = index.checked_sub(1).map(|i| keys[i].time);
        let next = keys.get(index + 1).map(|key| key.time);
        let time = keys[index].time;
        let key = &mut keys[index];
        key.left_handle = match (previous, key.left_handle) {
            (Some(prev), Some(handle)) => {
                let span = (time.as_ticks() - prev.as_ticks()).max(1) as f64;
                Some(CurveHandle { dt: handle.dt.clamp(-span, 0.0), dv: handle.dv })
            }
            _ => None,
        };
        key.right_handle = match (next, key.right_handle) {
            (Some(next), Some(handle)) => {
                let span = (next.as_ticks() - time.as_ticks()).max(1) as f64;
                Some(CurveHandle { dt: handle.dt.clamp(0.0, span), dv: handle.dv })
            }
            _ => None,
        };
    }
}

fn prune(animations: ElementAnimations) -> Option<ElementAnimations> {
    let channels: BTreeMap<_, _> =
        animations.channels.into_iter().filter(|(_, channel)| !channel.is_empty()).collect();
    let bindings: BTreeMap<_, _> = animations
        .bindings
        .into_iter()
        .filter(|(_, binding)| binding.components.iter().any(|c| channels.contains_key(&c.channel_id)))
        .collect();
    if bindings.is_empty() || channels.is_empty() {
        None
    } else {
        Some(ElementAnimations { bindings, channels })
    }
}

/// The primary channel of the binding at `path`.
pub fn primary_channel<'a>(animations: Option<&'a ElementAnimations>, path: &str) -> Option<&'a Channel> {
    let animations = animations?;
    let binding = animations.bindings.get(path)?;
    animations.channels.get(&binding.components.first()?.channel_id)
}

/// Keyframe (id, time) pairs of the property at `path`.
pub fn keyframes_of(animations: Option<&ElementAnimations>, path: &str) -> Vec<(String, MediaTime)> {
    primary_channel(animations, path).map(Channel::key_times).unwrap_or_default()
}

pub fn has_keyframe_at(animations: Option<&ElementAnimations>, path: &str, time: MediaTime) -> Option<String> {
    keyframes_of(animations, path).into_iter().find(|(_, t)| *t == time).map(|(id, _)| id)
}

/// Inserts or updates a keyframe for `path` at `time` with `value`.
pub fn upsert_keyframe(
    animations: Option<&ElementAnimations>,
    path: &str,
    time: MediaTime,
    value: &AnimValue,
    interpolation: Option<Interpolation>,
) -> Option<ElementAnimations> {
    let kind = match value {
        AnimValue::Number(_) => BindingKind::Number,
        AnimValue::Color(_) => BindingKind::Color,
        AnimValue::Discrete(_) => BindingKind::Discrete,
    };
    let value = match value {
        AnimValue::Number(number) => AnimValue::Number(coerce_number(path, *number)?),
        other => other.clone(),
    };
    let components = decompose(kind, &value)?;
    let mut next = animations.cloned().unwrap_or_default();
    let binding = match next.bindings.get(path) {
        Some(existing) if existing.kind == kind => existing.clone(),
        _ => Binding::new(path, kind),
    };
    // Reuse the id of a key already at this time so every component stays
    // in step.
    let key_id = keyframes_of(animations, path)
        .into_iter()
        .find(|(_, t)| *t == time)
        .map(|(id, _)| id)
        .unwrap_or_else(new_id);
    for component in &binding.components {
        let Some(component_value) = components.get(&component.key) else { continue };
        let channel = next.channels.remove(&component.channel_id);
        let channel = match (channel, component_value) {
            (Some(Channel::Scalar { mut keys, extrapolation }), ComponentValue::Number(v)) => {
                upsert_scalar(&mut keys, &key_id, time, *v, interpolation);
                Channel::Scalar { keys, extrapolation }
            }
            (_, ComponentValue::Number(v)) => {
                let mut keys = Vec::new();
                upsert_scalar(&mut keys, &key_id, time, *v, interpolation);
                Channel::Scalar { keys, extrapolation: None }
            }
            (Some(Channel::Discrete { mut keys }), ComponentValue::Discrete(v)) => {
                upsert_discrete(&mut keys, &key_id, time, v.clone());
                Channel::Discrete { keys }
            }
            (_, ComponentValue::Discrete(v)) => {
                let mut keys = Vec::new();
                upsert_discrete(&mut keys, &key_id, time, v.clone());
                Channel::Discrete { keys }
            }
        };
        next.channels.insert(component.channel_id.clone(), channel);
    }
    next.bindings.insert(path.to_string(), binding);
    prune(next)
}

fn upsert_scalar(keys: &mut Vec<ScalarKey>, id: &str, time: MediaTime, value: f64, interpolation: Option<Interpolation>) {
    if let Some(existing) = keys.iter_mut().find(|key| key.time == time) {
        existing.value = value;
        if let Some(interpolation) = interpolation {
            existing.segment_to_next = interpolation.segment();
        }
    } else {
        keys.push(ScalarKey {
            id: id.to_string(),
            time,
            value,
            left_handle: None,
            right_handle: None,
            segment_to_next: interpolation.unwrap_or(Interpolation::Linear).segment(),
            tangent_mode: TangentMode::Flat,
        });
    }
    normalize_scalar(keys);
}

fn upsert_discrete(keys: &mut Vec<DiscreteKey>, id: &str, time: MediaTime, value: DiscreteValue) {
    if let Some(existing) = keys.iter_mut().find(|key| key.time == time) {
        existing.value = value;
    } else {
        keys.push(DiscreteKey { id: id.to_string(), time, value });
    }
    keys.sort_by_key(|key| key.time);
}

/// Removes the keyframe with `key_id` from every component of `path`.
pub fn remove_keyframe(animations: Option<&ElementAnimations>, path: &str, key_id: &str) -> Option<ElementAnimations> {
    let mut next = animations?.clone();
    let binding = next.bindings.get(path)?.clone();
    for component in &binding.components {
        if let Some(channel) = next.channels.get_mut(&component.channel_id) {
            match channel {
                Channel::Scalar { keys, .. } => {
                    keys.retain(|key| key.id != key_id);
                    normalize_scalar(keys);
                }
                Channel::Discrete { keys } => keys.retain(|key| key.id != key_id),
            }
        }
    }
    prune(next)
}

/// Removes all animation of `path`.
pub fn clear_property(animations: Option<&ElementAnimations>, path: &str) -> Option<ElementAnimations> {
    let mut next = animations?.clone();
    if let Some(binding) = next.bindings.remove(path) {
        for component in binding.components {
            next.channels.remove(&component.channel_id);
        }
    }
    prune(next)
}

/// Moves keyframe `key_id` of `path` to `time`.
pub fn retime_keyframe(animations: Option<&ElementAnimations>, path: &str, key_id: &str, time: MediaTime) -> Option<ElementAnimations> {
    let mut next = animations?.clone();
    let binding = next.bindings.get(path)?.clone();
    for component in &binding.components {
        match next.channels.get_mut(&component.channel_id) {
            Some(Channel::Scalar { keys, .. }) => {
                keys.iter_mut().filter(|key| key.id == key_id).for_each(|key| key.time = time);
                normalize_scalar(keys);
            }
            Some(Channel::Discrete { keys }) => {
                keys.iter_mut().filter(|key| key.id == key_id).for_each(|key| key.time = time);
                keys.sort_by_key(|key| key.time);
            }
            None => {}
        }
    }
    prune(next)
}

/// Sets the interpolation of the segment leaving keyframe `key_id`.
pub fn set_keyframe_interpolation(
    animations: Option<&ElementAnimations>,
    path: &str,
    key_id: &str,
    interpolation: Interpolation,
) -> Option<ElementAnimations> {
    let mut next = animations?.clone();
    let binding = next.bindings.get(path)?.clone();
    for component in &binding.components {
        if let Some(Channel::Scalar { keys, .. }) = next.channels.get_mut(&component.channel_id) {
            keys.iter_mut()
                .filter(|key| key.id == key_id)
                .for_each(|key| key.segment_to_next = interpolation.segment());
        }
    }
    prune(next)
}

fn lerp_point(a: (f64, f64), b: (f64, f64), t: f64) -> (f64, f64) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn split_scalar(
    keys: &[ScalarKey],
    extrapolation: Option<ExtrapolationModes>,
    split: MediaTime,
    left_id: &str,
    right_id: &str,
) -> (Option<Channel>, Option<Channel>) {
    if keys.is_empty() {
        return (None, None);
    }
    let keys = sorted_scalar(keys);
    let shift = |key: &ScalarKey| ScalarKey { time: key.time - split, ..key.clone() };
    let mut left: Vec<ScalarKey> = keys.iter().filter(|key| key.time <= split).cloned().collect();
    let mut right: Vec<ScalarKey> = keys.iter().filter(|key| key.time >= split).map(shift).collect();
    let has_left_boundary = left.iter().any(|key| key.time == split);
    let has_right_boundary = right.iter().any(|key| key.time == MediaTime::ZERO);
    let wrap = |mut keys: Vec<ScalarKey>| {
        if keys.is_empty() {
            None
        } else {
            normalize_scalar(&mut keys);
            Some(Channel::Scalar { keys, extrapolation })
        }
    };
    if has_left_boundary && has_right_boundary {
        return (wrap(left), wrap(right));
    }
    let split_f = split.as_ticks() as f64;
    if let Some(pair) = keys.windows(2).find(|pair| split > pair[0].time && split < pair[1].time) {
        let (lk, rk) = (&pair[0], &pair[1]);
        let boundary = scalar_value_at(&keys, extrapolation, split_f, lk.value);
        if lk.segment_to_next == SegmentType::Bezier {
            // De Casteljau split of the segment, so both halves keep its shape.
            let (rh, lh) = handles(lk, rk);
            let t = solve_bezier_progress(split_f, lk, rk);
            let (lt, rt) = (lk.time.as_ticks() as f64, rk.time.as_ticks() as f64);
            let p0 = (lt, lk.value);
            let p1 = (lt + rh.dt, lk.value + rh.dv);
            let p2 = (rt + lh.dt, rk.value + lh.dv);
            let p3 = (rt, rk.value);
            let q0 = lerp_point(p0, p1, t);
            let q1 = lerp_point(p1, p2, t);
            let q2 = lerp_point(p2, p3, t);
            let r0 = lerp_point(q0, q1, t);
            let r1 = lerp_point(q1, q2, t);
            let s = lerp_point(r0, r1, t);
            left = keys.iter().filter(|key| key.time < split).cloned().collect();
            if let Some(last) = left.last_mut() {
                last.right_handle = Some(CurveHandle { dt: (q0.0 - p0.0).round(), dv: q0.1 - p0.1 });
            }
            left.push(ScalarKey {
                id: left_id.into(),
                time: split,
                value: boundary,
                left_handle: Some(CurveHandle { dt: (r0.0 - s.0).round(), dv: r0.1 - s.1 }),
                right_handle: None,
                segment_to_next: lk.segment_to_next,
                tangent_mode: lk.tangent_mode,
            });
            right = vec![
                ScalarKey {
                    id: right_id.into(),
                    time: MediaTime::ZERO,
                    value: boundary,
                    left_handle: None,
                    right_handle: Some(CurveHandle { dt: (r1.0 - s.0).round(), dv: r1.1 - s.1 }),
                    segment_to_next: SegmentType::Bezier,
                    tangent_mode: lk.tangent_mode,
                },
                ScalarKey {
                    time: rk.time - split,
                    left_handle: Some(CurveHandle { dt: (q2.0 - p3.0).round(), dv: q2.1 - p3.1 }),
                    ..rk.clone()
                },
            ];
            right.extend(keys.iter().filter(|key| key.time > rk.time).map(shift));
        } else {
            left.push(ScalarKey {
                id: left_id.into(),
                time: split,
                value: boundary,
                left_handle: None,
                right_handle: None,
                segment_to_next: SegmentType::Linear,
                tangent_mode: TangentMode::Flat,
            });
            right.insert(
                0,
                ScalarKey {
                    id: right_id.into(),
                    time: MediaTime::ZERO,
                    value: boundary,
                    left_handle: None,
                    right_handle: None,
                    segment_to_next: lk.segment_to_next,
                    tangent_mode: TangentMode::Flat,
                },
            );
        }
    }
    (wrap(left), wrap(right))
}

fn split_discrete(keys: &[DiscreteKey], split: MediaTime, left_id: &str, right_id: &str) -> (Option<Channel>, Option<Channel>) {
    if keys.is_empty() {
        return (None, None);
    }
    let mut sorted = keys.to_vec();
    sorted.sort_by_key(|key| key.time);
    let boundary = discrete_value_at(&sorted, split.as_ticks() as f64, sorted[0].value.clone());
    let mut left: Vec<DiscreteKey> = sorted.iter().filter(|key| key.time <= split).cloned().collect();
    let mut right: Vec<DiscreteKey> = sorted
        .iter()
        .filter(|key| key.time >= split)
        .map(|key| DiscreteKey { time: key.time - split, ..key.clone() })
        .collect();
    if !left.iter().any(|key| key.time == split) {
        left.push(DiscreteKey { id: left_id.into(), time: split, value: boundary.clone() });
    }
    if !right.iter().any(|key| key.time == MediaTime::ZERO) {
        right.insert(0, DiscreteKey { id: right_id.into(), time: MediaTime::ZERO, value: boundary });
    }
    (Some(Channel::Discrete { keys: left }), Some(Channel::Discrete { keys: right }))
}

/// Splits animations at element-local `split` into the left part (same
/// times) and the right part (times relative to the split point).
pub fn split_animations(animations: Option<&ElementAnimations>, split: MediaTime) -> (Option<ElementAnimations>, Option<ElementAnimations>) {
    let Some(animations) = animations else { return (None, None) };
    let mut left = ElementAnimations::default();
    let mut right = ElementAnimations::default();
    for (path, binding) in &animations.bindings {
        let (left_id, right_id) = (new_id(), new_id());
        let (mut has_left, mut has_right) = (false, false);
        for component in &binding.components {
            let (l, r) = match animations.channels.get(&component.channel_id) {
                Some(Channel::Scalar { keys, extrapolation }) => split_scalar(keys, *extrapolation, split, &left_id, &right_id),
                Some(Channel::Discrete { keys }) => split_discrete(keys, split, &left_id, &right_id),
                None => (None, None),
            };
            if let Some(l) = l {
                left.channels.insert(component.channel_id.clone(), l);
                has_left = true;
            }
            if let Some(r) = r {
                right.channels.insert(component.channel_id.clone(), r);
                has_right = true;
            }
        }
        if has_left {
            left.bindings.insert(path.clone(), binding.clone());
        }
        if has_right {
            right.bindings.insert(path.clone(), binding.clone());
        }
    }
    (prune(left), prune(right))
}

/// Drops keys past `duration` (keeping a boundary key at the end).
pub fn clamp_to_duration(animations: Option<&ElementAnimations>, duration: MediaTime) -> Option<ElementAnimations> {
    if duration <= MediaTime::ZERO {
        return None;
    }
    split_animations(animations, duration).0
}

/// Shifts every key by `-offset` and drops keys before zero (used when the
/// left edge of an element is trimmed).
pub fn shift_keys(animations: Option<&ElementAnimations>, offset: MediaTime) -> Option<ElementAnimations> {
    if offset == MediaTime::ZERO {
        return animations.cloned();
    }
    if offset > MediaTime::ZERO {
        return split_animations(animations, offset).1;
    }
    let mut next = animations?.clone();
    for channel in next.channels.values_mut() {
        match channel {
            Channel::Scalar { keys, .. } => keys.iter_mut().for_each(|key| key.time = key.time - offset),
            Channel::Discrete { keys } => keys.iter_mut().for_each(|key| key.time = key.time - offset),
        }
    }
    prune(next)
}

/// Gives every key and the split boundaries fresh ids (for pasted copies).
pub fn regenerate_ids(animations: Option<&ElementAnimations>) -> Option<ElementAnimations> {
    let mut next = animations?.clone();
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for channel in next.channels.values_mut() {
        let ids: Vec<&mut String> = match channel {
            Channel::Scalar { keys, .. } => keys.iter_mut().map(|key| &mut key.id).collect(),
            Channel::Discrete { keys } => keys.iter_mut().map(|key| &mut key.id).collect(),
        };
        for id in ids {
            *id = map.entry(id.clone()).or_insert_with(new_id).clone();
        }
    }
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::secs;

    fn number(animations: &Option<ElementAnimations>, path: &str, t: f64) -> f64 {
        resolve_number(animations.as_ref(), path, secs(t), -1.0)
    }

    #[test]
    fn linear_interpolation_between_keys() {
        let a = upsert_keyframe(None, OPACITY, secs(0.0), &AnimValue::Number(0.0), None);
        let a = upsert_keyframe(a.as_ref(), OPACITY, secs(2.0), &AnimValue::Number(1.0), None);
        assert_eq!(number(&a, OPACITY, 0.0), 0.0);
        assert!((number(&a, OPACITY, 1.0) - 0.5).abs() < 1e-9);
        assert_eq!(number(&a, OPACITY, 5.0), 1.0);
    }

    #[test]
    fn hold_and_bezier_segments() {
        let a = upsert_keyframe(None, POSITION_X, secs(0.0), &AnimValue::Number(0.0), Some(Interpolation::Hold));
        let a = upsert_keyframe(a.as_ref(), POSITION_X, secs(1.0), &AnimValue::Number(100.0), None);
        assert_eq!(number(&a, POSITION_X, 0.99), 0.0);
        assert_eq!(number(&a, POSITION_X, 1.0), 100.0);
        let id = keyframes_of(a.as_ref(), POSITION_X)[0].0.clone();
        let b = set_keyframe_interpolation(a.as_ref(), POSITION_X, &id, Interpolation::Bezier);
        let mid = number(&b, POSITION_X, 0.5);
        assert!((mid - 50.0).abs() < 1.0, "default bezier handles are linear-ish, got {mid}");
    }

    #[test]
    fn colors_interpolate_in_linear_light() {
        let a = upsert_keyframe(None, COLOR, secs(0.0), &AnimValue::Color("#000000".into()), None);
        let a = upsert_keyframe(a.as_ref(), COLOR, secs(1.0), &AnimValue::Color("#ffffff".into()), None);
        let mid = resolve_color(a.as_ref(), COLOR, secs(0.5), "#ff0000");
        assert_eq!(mid, "#bcbcbc");
    }

    #[test]
    fn upsert_at_same_time_replaces_and_remove_prunes() {
        let a = upsert_keyframe(None, OPACITY, secs(1.0), &AnimValue::Number(0.2), None);
        let a = upsert_keyframe(a.as_ref(), OPACITY, secs(1.0), &AnimValue::Number(0.4), None);
        let keys = keyframes_of(a.as_ref(), OPACITY);
        assert_eq!(keys.len(), 1);
        assert_eq!(number(&a, OPACITY, 3.0), 0.4);
        assert!(remove_keyframe(a.as_ref(), OPACITY, &keys[0].0).is_none());
    }

    #[test]
    fn split_keeps_values_on_both_sides() {
        let a = upsert_keyframe(None, POSITION_X, secs(0.0), &AnimValue::Number(0.0), None);
        let a = upsert_keyframe(a.as_ref(), POSITION_X, secs(4.0), &AnimValue::Number(400.0), None);
        let (left, right) = split_animations(a.as_ref(), secs(1.0));
        assert_eq!(number(&left, POSITION_X, 1.0), 100.0);
        assert_eq!(number(&right, POSITION_X, 0.0), 100.0);
        assert_eq!(number(&right, POSITION_X, 3.0), 400.0);
        assert!((number(&right, POSITION_X, 1.0) - 200.0).abs() < 1e-9);
    }

    #[test]
    fn bezier_split_preserves_curve() {
        let a = upsert_keyframe(None, POSITION_X, secs(0.0), &AnimValue::Number(0.0), Some(Interpolation::Bezier));
        let a = upsert_keyframe(a.as_ref(), POSITION_X, secs(2.0), &AnimValue::Number(200.0), None);
        let before = number(&a, POSITION_X, 1.5);
        let (_, right) = split_animations(a.as_ref(), secs(1.0));
        let after = number(&right, POSITION_X, 0.5);
        assert!((before - after).abs() < 0.5, "{before} vs {after}");
    }

    #[test]
    fn reads_web_animation_json() {
        let json = r#"{"bindings":{"opacity":{"path":"opacity","kind":"number","components":[{"key":"value","channelId":"opacity:value"}]}},
            "channels":{"opacity:value":{"kind":"scalar","keys":[
              {"id":"a","time":0,"value":0,"segmentToNext":"linear","tangentMode":"flat"},
              {"id":"b","time":120000,"value":1,"segmentToNext":"linear","tangentMode":"flat"}]}}}"#;
        let animations: ElementAnimations = serde_json::from_str(json).unwrap();
        assert!((resolve_number(Some(&animations), OPACITY, secs(0.25), 1.0) - 0.25).abs() < 1e-9);
    }
}
