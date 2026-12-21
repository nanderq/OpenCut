//! The project model. Field names and shapes follow the web editor's
//! `TProject` (`apps/web/src/project/types.ts`, `timeline/types.ts`) so a
//! project serialises to the same JSON the web editor stores.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
pub use time::{FrameRate, MediaTime, TICKS_PER_SECOND};

use crate::animation::ElementAnimations;

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn secs(seconds: f64) -> MediaTime {
    MediaTime::from_seconds_f64(seconds).unwrap_or(MediaTime::ZERO)
}

// ---------------------------------------------------------------------------
// Params (graphics, effects)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl ParamValue {
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Text(text) => text.parse().ok(),
            Self::Bool(_) => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

pub type ParamValues = BTreeMap<String, ParamValue>;

pub fn param_f64(params: &ParamValues, key: &str, default: f64) -> f64 {
    params.get(key).and_then(ParamValue::as_f64).unwrap_or(default)
}
pub fn param_bool(params: &ParamValues, key: &str, default: bool) -> bool {
    params.get(key).and_then(ParamValue::as_bool).unwrap_or(default)
}
pub fn param_str<'a>(params: &'a ParamValues, key: &str, default: &'a str) -> &'a str {
    params.get(key).and_then(ParamValue::as_str).unwrap_or(default)
}

// ---------------------------------------------------------------------------
// Visual properties
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transform {
    pub scale_x: f64,
    pub scale_y: f64,
    pub position: Vec2,
    pub rotate: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self { scale_x: 1.0, scale_y: 1.0, position: Vec2 { x: 0.0, y: 0.0 }, rotate: 0.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BlendMode {
    #[default]
    Normal,
    Darken,
    Multiply,
    ColorBurn,
    Lighten,
    Screen,
    PlusLighter,
    ColorDodge,
    Overlay,
    SoftLight,
    HardLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl BlendMode {
    pub const ALL: [BlendMode; 17] = [
        Self::Normal,
        Self::Darken,
        Self::Multiply,
        Self::ColorBurn,
        Self::Lighten,
        Self::Screen,
        Self::PlusLighter,
        Self::ColorDodge,
        Self::Overlay,
        Self::SoftLight,
        Self::HardLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Darken => "Darken",
            Self::Multiply => "Multiply",
            Self::ColorBurn => "Color burn",
            Self::Lighten => "Lighten",
            Self::Screen => "Screen",
            Self::PlusLighter => "Plus lighter",
            Self::ColorDodge => "Color dodge",
            Self::Overlay => "Overlay",
            Self::SoftLight => "Soft light",
            Self::HardLight => "Hard light",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Color => "Color",
            Self::Luminosity => "Luminosity",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: String,
    #[serde(rename = "type")]
    pub effect_type: String,
    pub params: ParamValues,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MaskType {
    Split,
    CinematicBars,
    Rectangle,
    Ellipse,
    Heart,
    Diamond,
    Star,
    Text,
    Custom,
}

impl MaskType {
    pub const ALL: [MaskType; 9] = [
        Self::Split,
        Self::CinematicBars,
        Self::Rectangle,
        Self::Ellipse,
        Self::Heart,
        Self::Diamond,
        Self::Star,
        Self::Text,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Split => "Split",
            Self::CinematicBars => "Cinematic bars",
            Self::Rectangle => "Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Heart => "Heart",
            Self::Diamond => "Diamond",
            Self::Star => "Star",
            Self::Text => "Text",
            Self::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StrokeAlign {
    Inside,
    #[default]
    Center,
    Outside,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomMaskPathPoint {
    pub id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub in_x: f64,
    #[serde(default)]
    pub in_y: f64,
    #[serde(default)]
    pub out_x: f64,
    #[serde(default)]
    pub out_y: f64,
}

/// Union of every mask type's params (`masks/types.ts`); each mask type reads
/// the fields it uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskParams {
    #[serde(default)]
    pub feather: f64,
    #[serde(default)]
    pub inverted: bool,
    #[serde(default = "default_stroke_color")]
    pub stroke_color: String,
    #[serde(default)]
    pub stroke_width: f64,
    #[serde(default)]
    pub stroke_align: StrokeAlign,
    #[serde(default)]
    pub center_x: f64,
    #[serde(default)]
    pub center_y: f64,
    #[serde(default)]
    pub rotation: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<FontWeight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_style: Option<FontStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<Vec<CustomMaskPathPoint>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<bool>,
}

fn default_stroke_color() -> String {
    "#ffffff".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mask {
    pub id: String,
    #[serde(rename = "type")]
    pub mask_type: MaskType,
    pub params: MaskParams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Visual {
    pub transform: Transform,
    pub opacity: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend_mode: Option<BlendMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<Mask>,
}

impl Default for Visual {
    fn default() -> Self {
        Self {
            transform: Transform::default(),
            opacity: 1.0,
            blend_mode: None,
            effects: Vec::new(),
            masks: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Retime {
    pub rate: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintain_pitch: Option<bool>,
}

// ---------------------------------------------------------------------------
// Elements
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoData {
    pub media_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_source_audio_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retime: Option<Retime>,
    #[serde(flatten)]
    pub visual: Visual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageData {
    pub media_id: String,
    #[serde(flatten)]
    pub visual: Visual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontWeight {
    #[default]
    Normal,
    Bold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FontStyle {
    #[default]
    Normal,
    Italic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TextDecoration {
    #[default]
    None,
    Underline,
    LineThrough,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextBackground {
    pub enabled: bool,
    pub color: String,
    #[serde(default)]
    pub corner_radius: f64,
    #[serde(default = "default_padding_x")]
    pub padding_x: f64,
    #[serde(default = "default_padding_y")]
    pub padding_y: f64,
    #[serde(default)]
    pub offset_x: f64,
    #[serde(default)]
    pub offset_y: f64,
}

fn default_padding_x() -> f64 {
    30.0
}
fn default_padding_y() -> f64 {
    42.0
}

impl Default for TextBackground {
    fn default() -> Self {
        Self {
            enabled: false,
            color: "#000000".into(),
            corner_radius: 0.0,
            padding_x: 30.0,
            padding_y: 42.0,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextData {
    pub content: String,
    pub font_size: f64,
    pub font_family: String,
    pub color: String,
    pub background: TextBackground,
    pub text_align: TextAlign,
    pub font_weight: FontWeight,
    pub font_style: FontStyle,
    pub text_decoration: TextDecoration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(flatten)]
    pub visual: Visual,
}

impl Default for TextData {
    fn default() -> Self {
        Self {
            content: "Default text".into(),
            font_size: 15.0,
            font_family: "Arial".into(),
            color: "#ffffff".into(),
            background: TextBackground::default(),
            text_align: TextAlign::Center,
            font_weight: FontWeight::Normal,
            font_style: FontStyle::Normal,
            text_decoration: TextDecoration::None,
            letter_spacing: Some(0.0),
            line_height: Some(1.2),
            visual: Visual::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerData {
    pub sticker_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intrinsic_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intrinsic_height: Option<f64>,
    #[serde(flatten)]
    pub visual: Visual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphicData {
    pub definition_id: String,
    pub params: ParamValues,
    #[serde(flatten)]
    pub visual: Visual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectData {
    pub effect_type: String,
    pub params: ParamValues,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioSourceType {
    #[default]
    Upload,
    Library,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioData {
    #[serde(default)]
    pub source_type: AudioSourceType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub volume: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retime: Option<Retime>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ElementKind {
    Video(VideoData),
    Image(ImageData),
    Text(TextData),
    Sticker(StickerData),
    Graphic(GraphicData),
    Effect(EffectData),
    Audio(AudioData),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ElementType {
    Video,
    Image,
    Text,
    Sticker,
    Graphic,
    Effect,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Element {
    pub id: String,
    pub name: String,
    pub duration: MediaTime,
    pub start_time: MediaTime,
    pub trim_start: MediaTime,
    pub trim_end: MediaTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_duration: Option<MediaTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animations: Option<ElementAnimations>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Elements sharing a link id (a video and its sound) are selected,
    /// moved, trimmed, split and deleted together (desktop addition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_id: Option<String>,
    #[serde(flatten)]
    pub kind: ElementKind,
}

impl Element {
    pub fn new(name: impl Into<String>, start: MediaTime, duration: MediaTime, kind: ElementKind) -> Self {
        Self {
            id: new_id(),
            name: name.into(),
            duration,
            start_time: start,
            trim_start: MediaTime::ZERO,
            trim_end: MediaTime::ZERO,
            source_duration: None,
            animations: None,
            hidden: None,
            link_id: None,
            kind,
        }
    }

    pub fn end_time(&self) -> MediaTime {
        self.start_time + self.duration
    }

    pub fn element_type(&self) -> ElementType {
        match &self.kind {
            ElementKind::Video(_) => ElementType::Video,
            ElementKind::Image(_) => ElementType::Image,
            ElementKind::Text(_) => ElementType::Text,
            ElementKind::Sticker(_) => ElementType::Sticker,
            ElementKind::Graphic(_) => ElementType::Graphic,
            ElementKind::Effect(_) => ElementType::Effect,
            ElementKind::Audio(_) => ElementType::Audio,
        }
    }

    pub fn visual(&self) -> Option<&Visual> {
        match &self.kind {
            ElementKind::Video(data) => Some(&data.visual),
            ElementKind::Image(data) => Some(&data.visual),
            ElementKind::Text(data) => Some(&data.visual),
            ElementKind::Sticker(data) => Some(&data.visual),
            ElementKind::Graphic(data) => Some(&data.visual),
            ElementKind::Effect(_) | ElementKind::Audio(_) => None,
        }
    }

    pub fn visual_mut(&mut self) -> Option<&mut Visual> {
        match &mut self.kind {
            ElementKind::Video(data) => Some(&mut data.visual),
            ElementKind::Image(data) => Some(&mut data.visual),
            ElementKind::Text(data) => Some(&mut data.visual),
            ElementKind::Sticker(data) => Some(&mut data.visual),
            ElementKind::Graphic(data) => Some(&mut data.visual),
            ElementKind::Effect(_) | ElementKind::Audio(_) => None,
        }
    }

    pub fn media_id(&self) -> Option<&str> {
        match &self.kind {
            ElementKind::Video(data) => Some(&data.media_id),
            ElementKind::Image(data) => Some(&data.media_id),
            ElementKind::Audio(data) => data.media_id.as_deref(),
            _ => None,
        }
    }

    pub fn retime(&self) -> Option<Retime> {
        match &self.kind {
            ElementKind::Video(data) => data.retime,
            ElementKind::Audio(data) => data.retime,
            _ => None,
        }
    }

    pub fn set_retime(&mut self, retime: Option<Retime>) -> bool {
        match &mut self.kind {
            ElementKind::Video(data) => data.retime = retime,
            ElementKind::Audio(data) => data.retime = retime,
            _ => return false,
        }
        true
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden.unwrap_or(false)
    }

    pub fn is_maskable(&self) -> bool {
        matches!(self.kind, ElementKind::Video(_) | ElementKind::Image(_) | ElementKind::Graphic(_))
    }

    pub fn is_retimable(&self) -> bool {
        matches!(self.kind, ElementKind::Video(_) | ElementKind::Audio(_))
    }

    /// Whether this element plays sound: audio elements, and video with its
    /// source audio enabled.
    pub fn has_audio(&self) -> bool {
        match &self.kind {
            ElementKind::Audio(_) => true,
            ElementKind::Video(data) => data.is_source_audio_enabled.unwrap_or(true),
            _ => false,
        }
    }

    pub fn volume(&self) -> Option<f64> {
        match &self.kind {
            ElementKind::Audio(data) => Some(data.volume),
            ElementKind::Video(data) => Some(data.volume.unwrap_or(0.0)),
            _ => None,
        }
    }

    pub fn is_muted(&self) -> bool {
        match &self.kind {
            ElementKind::Audio(data) => data.muted.unwrap_or(false),
            ElementKind::Video(data) => data.muted.unwrap_or(false),
            _ => false,
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        match &mut self.kind {
            ElementKind::Audio(data) => data.muted = Some(muted),
            ElementKind::Video(data) => data.muted = Some(muted),
            _ => {}
        }
    }

    /// Duration of the untrimmed source, for elements backed by media.
    pub fn has_finite_source(&self) -> bool {
        matches!(self.kind, ElementKind::Video(_) | ElementKind::Audio(_))
    }
}

// ---------------------------------------------------------------------------
// Tracks & scenes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackType {
    Video,
    Text,
    Audio,
    Graphic,
    Effect,
}

impl TrackType {
    pub fn for_element(element_type: ElementType) -> Self {
        match element_type {
            ElementType::Audio => Self::Audio,
            ElementType::Text => Self::Text,
            ElementType::Sticker | ElementType::Graphic => Self::Graphic,
            ElementType::Effect => Self::Effect,
            ElementType::Video | ElementType::Image => Self::Video,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Text => "Text",
            Self::Audio => "Audio",
            Self::Graphic => "Graphic",
            Self::Effect => "Effect",
        }
    }
}

/// How one clip turns into the next (desktop addition; the web editor's
/// transitions tab is still "coming soon").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    /// Cross-dissolve.
    Fade,
    DipToBlack,
    WipeLeft,
    WipeRight,
    SlideLeft,
    SlideRight,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 6] = [Self::Fade, Self::DipToBlack, Self::WipeLeft, Self::WipeRight, Self::SlideLeft, Self::SlideRight];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fade => "Cross-dissolve",
            Self::DipToBlack => "Dip to black",
            Self::WipeLeft => "Wipe left",
            Self::WipeRight => "Wipe right",
            Self::SlideLeft => "Slide left",
            Self::SlideRight => "Slide right",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
            "fade" | "crossfade" | "cross_dissolve" | "dissolve" => Self::Fade,
            "dip_to_black" | "dip" => Self::DipToBlack,
            "wipe_left" | "wipe" => Self::WipeLeft,
            "wipe_right" => Self::WipeRight,
            "slide_left" | "slide" => Self::SlideLeft,
            "slide_right" => Self::SlideRight,
            _ => return None,
        })
    }
}

/// A transition across the cut between `from_id` (ending) and `to_id`
/// (starting where it ends) on the same track. It's centred on the cut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub kind: TransitionKind,
    pub duration: MediaTime,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub track_type: TrackType,
    pub elements: Vec<Element>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    /// Locked tracks can't be edited (desktop addition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    /// While any track is soloed, only soloed tracks are heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solo: Option<bool>,
}

impl Track {
    pub fn new(track_type: TrackType, name: impl Into<String>) -> Self {
        let (muted, hidden) = match track_type {
            TrackType::Video => (Some(false), Some(false)),
            TrackType::Audio => (Some(false), None),
            _ => (None, Some(false)),
        };
        Self { id: new_id(), name: name.into(), track_type, elements: Vec::new(), transitions: Vec::new(), muted, hidden, locked: None, solo: None }
    }

    pub fn is_muted(&self) -> bool {
        self.muted.unwrap_or(false)
    }
    pub fn is_hidden(&self) -> bool {
        self.hidden.unwrap_or(false)
    }
    pub fn is_locked(&self) -> bool {
        self.locked.unwrap_or(false)
    }
    pub fn is_solo(&self) -> bool {
        self.solo.unwrap_or(false)
    }
    pub fn is_audio(&self) -> bool {
        self.track_type == TrackType::Audio
    }
    pub fn can_have_audio(&self) -> bool {
        matches!(self.track_type, TrackType::Audio | TrackType::Video)
    }
    pub fn can_be_hidden(&self) -> bool {
        self.track_type != TrackType::Audio
    }
    /// Audio tracks take sound; every other track takes any visual element,
    /// like Premiere's video tracks.
    pub fn accepts(&self, element_type: ElementType) -> bool {
        (element_type == ElementType::Audio) == self.is_audio()
    }
    pub fn end_time(&self) -> MediaTime {
        self.elements.iter().map(Element::end_time).max().unwrap_or(MediaTime::ZERO)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneTracks {
    pub overlay: Vec<Track>,
    pub main: Track,
    pub audio: Vec<Track>,
}

pub const MAIN_TRACK_NAME: &str = "Main Track";

/// Video tracks (including the main one, V1) and audio tracks a scene
/// always has, like a new Premiere sequence.
pub const DEFAULT_VIDEO_TRACKS: usize = 3;
pub const DEFAULT_AUDIO_TRACKS: usize = 3;

impl Default for SceneTracks {
    fn default() -> Self {
        let mut tracks = Self { overlay: Vec::new(), main: Track::new(TrackType::Video, MAIN_TRACK_NAME), audio: Vec::new() };
        tracks.ensure_default_tracks();
        tracks
    }
}

impl SceneTracks {
    /// Tracks top to bottom, as the timeline shows them: overlays, main, audio.
    pub fn ordered(&self) -> impl Iterator<Item = &Track> {
        self.overlay.iter().chain(std::iter::once(&self.main)).chain(self.audio.iter())
    }

    pub fn ordered_mut(&mut self) -> impl Iterator<Item = &mut Track> {
        self.overlay.iter_mut().chain(std::iter::once(&mut self.main)).chain(self.audio.iter_mut())
    }

    pub fn len(&self) -> usize {
        self.overlay.len() + 1 + self.audio.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.ordered().find(|track| track.id == id)
    }

    pub fn track_mut(&mut self, id: &str) -> Option<&mut Track> {
        self.ordered_mut().find(|track| track.id == id)
    }

    pub fn track_at(&self, index: usize) -> Option<&Track> {
        self.ordered().nth(index)
    }

    pub fn index_of(&self, track_id: &str) -> Option<usize> {
        self.ordered().position(|track| track.id == track_id)
    }

    pub fn main_index(&self) -> usize {
        self.overlay.len()
    }

    pub fn element(&self, track_id: &str, element_id: &str) -> Option<&Element> {
        self.track(track_id)?.elements.iter().find(|element| element.id == element_id)
    }

    pub fn element_mut(&mut self, track_id: &str, element_id: &str) -> Option<&mut Element> {
        self.track_mut(track_id)?.elements.iter_mut().find(|element| element.id == element_id)
    }

    pub fn find_element(&self, element_id: &str) -> Option<(&Track, &Element)> {
        self.ordered().find_map(|track| {
            track.elements.iter().find(|element| element.id == element_id).map(|element| (track, element))
        })
    }

    pub fn all_elements(&self) -> impl Iterator<Item = (&Track, &Element)> {
        self.ordered().flat_map(|track| track.elements.iter().map(move |element| (track, element)))
    }

    pub fn duration(&self) -> MediaTime {
        self.ordered().map(Track::end_time).max().unwrap_or(MediaTime::ZERO)
    }

    pub fn is_main(&self, track_id: &str) -> bool {
        self.main.id == track_id
    }

    /// Adds empty tracks until there are at least V1–V3 and A1–A3. Tracks
    /// are never removed just for being empty.
    pub fn ensure_default_tracks(&mut self) {
        while self.overlay.len() + 1 < DEFAULT_VIDEO_TRACKS {
            self.overlay.insert(0, Track::new(TrackType::Video, TrackType::Video.label()));
        }
        while self.audio.len() < DEFAULT_AUDIO_TRACKS {
            self.audio.push(Track::new(TrackType::Audio, TrackType::Audio.label()));
        }
    }

    /// Whether a track's sound is heard: not muted, and soloed if any
    /// track is.
    pub fn is_audible(&self, track: &Track) -> bool {
        let any_solo = self.ordered().any(Track::is_solo);
        !track.is_muted() && (!any_solo || track.is_solo())
    }

    /// Premiere-style label: V1 is the main track, counting up through the
    /// overlays; A1 is the first audio track, counting down.
    pub fn label(&self, track_id: &str) -> Option<String> {
        let index = self.index_of(track_id)?;
        let main = self.main_index();
        Some(if index <= main { format!("V{}", main - index + 1) } else { format!("A{}", index - main) })
    }

    /// Elements sharing `link_id`, as (track id, element id).
    pub fn linked(&self, link_id: &str) -> Vec<(String, String)> {
        self.all_elements()
            .filter(|(_, element)| element.link_id.as_deref() == Some(link_id))
            .map(|(track, element)| (track.id.clone(), element.id.clone()))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub time: MediaTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<MediaTime>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scene {
    pub id: String,
    pub name: String,
    pub is_main: bool,
    pub tracks: SceneTracks,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    pub created_at: String,
    pub updated_at: String,
}

impl Scene {
    pub fn new(name: impl Into<String>, is_main: bool) -> Self {
        let now = now_iso();
        Self {
            id: new_id(),
            name: name.into(),
            is_main,
            tracks: SceneTracks::default(),
            bookmarks: Vec::new(),
            created_at: now.clone(),
            updated_at: now,
        }
    }
}

// ---------------------------------------------------------------------------
// Project
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Background {
    Color {
        color: String,
    },
    Blur {
        #[serde(rename = "blurIntensity")]
        blur_intensity: f64,
    },
}

impl Default for Background {
    fn default() -> Self {
        Self::Color { color: "#000000".into() }
    }
}

pub const DEFAULT_BACKGROUND_BLUR_INTENSITY: f64 = 10.0;
pub const BACKGROUND_BLUR_PRESETS: [(&str, f64); 3] = [("Light", 100.0), ("Medium", 200.0), ("Heavy", 500.0)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasSize {
    pub width: u32,
    pub height: u32,
}

pub const CANVAS_PRESETS: [CanvasSize; 4] = [
    CanvasSize { width: 1920, height: 1080 },
    CanvasSize { width: 1080, height: 1920 },
    CanvasSize { width: 1080, height: 1080 },
    CanvasSize { width: 1440, height: 1080 },
];

pub const FPS_PRESETS: [u32; 5] = [24, 25, 30, 60, 120];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CanvasSizeMode {
    Preset,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
    pub fps: FrameRate,
    pub canvas_size: CanvasSize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas_size_mode: Option<CanvasSizeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_custom_canvas_size: Option<CanvasSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_canvas_size: Option<CanvasSize>,
    pub background: Background,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMetadata {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub duration: MediaTime,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineViewState {
    pub zoom_level: f64,
    pub scroll_left: f64,
    pub playhead_time: MediaTime,
}

impl Default for TimelineViewState {
    fn default() -> Self {
        Self { zoom_level: 1.0, scroll_left: 0.0, playhead_time: MediaTime::ZERO }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Video,
    Image,
    Audio,
}

/// A media file the project uses. The web editor keeps these in OPFS; the
/// desktop app references files on disk (relative to the project file when
/// they sit beside it).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaAsset {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub media_type: MediaType,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<MediaTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(default)]
    pub has_audio: bool,
    /// Animated GIF / WebP / PNG: frames play on a loop.
    #[serde(default)]
    pub animated: bool,
}

pub const PROJECT_VERSION: u32 = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub metadata: ProjectMetadata,
    pub scenes: Vec<Scene>,
    pub current_scene_id: String,
    pub settings: ProjectSettings,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_view_state: Option<TimelineViewState>,
    /// Desktop addition: the media library.
    #[serde(default)]
    pub media: Vec<MediaAsset>,
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        let now = now_iso();
        let scene = Scene::new("Main scene", true);
        Self {
            metadata: ProjectMetadata {
                id: new_id(),
                name: name.into(),
                thumbnail: None,
                duration: MediaTime::ZERO,
                created_at: now.clone(),
                updated_at: now,
            },
            current_scene_id: scene.id.clone(),
            scenes: vec![scene],
            settings: ProjectSettings {
                fps: FrameRate::FPS_30,
                canvas_size: CanvasSize { width: 1920, height: 1080 },
                canvas_size_mode: Some(CanvasSizeMode::Preset),
                last_custom_canvas_size: None,
                original_canvas_size: None,
                background: Background::default(),
            },
            version: PROJECT_VERSION,
            timeline_view_state: Some(TimelineViewState::default()),
            media: Vec::new(),
        }
    }

    pub fn scene(&self) -> &Scene {
        self.scenes
            .iter()
            .find(|scene| scene.id == self.current_scene_id)
            .unwrap_or(&self.scenes[0])
    }

    pub fn scene_mut(&mut self) -> &mut Scene {
        let index = self.scenes.iter().position(|scene| scene.id == self.current_scene_id).unwrap_or(0);
        &mut self.scenes[index]
    }

    pub fn tracks(&self) -> &SceneTracks {
        &self.scene().tracks
    }

    pub fn tracks_mut(&mut self) -> &mut SceneTracks {
        &mut self.scene_mut().tracks
    }

    pub fn media(&self, id: &str) -> Option<&MediaAsset> {
        self.media.iter().find(|asset| asset.id == id)
    }

    pub fn duration(&self) -> MediaTime {
        self.tracks().duration()
    }

    pub fn fps(&self) -> FrameRate {
        self.settings.fps
    }

    pub fn touch(&mut self) {
        self.metadata.updated_at = now_iso();
        self.metadata.duration = self.duration();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_round_trips_through_json() {
        let mut project = Project::new("Test");
        let mut element = Element::new(
            "Clip",
            secs(1.0),
            secs(2.0),
            ElementKind::Video(VideoData {
                media_id: "m1".into(),
                volume: None,
                muted: None,
                is_source_audio_enabled: None,
                retime: Some(Retime { rate: 2.0, maintain_pitch: None }),
                visual: Visual { blend_mode: Some(BlendMode::ColorBurn), ..Visual::default() },
            }),
        );
        element.hidden = Some(false);
        project.tracks_mut().main.elements.push(element);
        let json = serde_json::to_string_pretty(&project).unwrap();
        assert!(json.contains("\"type\": \"video\""));
        assert!(json.contains("\"blendMode\": \"color-burn\""));
        assert!(json.contains("\"startTime\": 120000"));
        let back: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(back, project);
    }

    #[test]
    fn reads_web_text_element_json() {
        let json = r##"{
            "id": "t1", "type": "text", "name": "Text", "content": "Hi",
            "fontSize": 15, "fontFamily": "Arial", "color": "#ffffff",
            "background": {"enabled": false, "color": "#000000"},
            "textAlign": "center", "fontWeight": "bold", "fontStyle": "normal",
            "textDecoration": "line-through", "duration": 600000, "startTime": 0,
            "trimStart": 0, "trimEnd": 0,
            "transform": {"scaleX": 1, "scaleY": 1, "position": {"x": 0, "y": 0}, "rotate": 0},
            "opacity": 1
        }"##;
        let element: Element = serde_json::from_str(json).unwrap();
        let ElementKind::Text(text) = &element.kind else { panic!("not text") };
        assert_eq!(text.font_weight, FontWeight::Bold);
        assert_eq!(text.text_decoration, TextDecoration::LineThrough);
        assert_eq!(element.duration, secs(5.0));
    }
}
