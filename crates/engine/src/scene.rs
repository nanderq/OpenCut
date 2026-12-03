//! Builds the compositor's frame for a point in time: a port of
//! `services/renderer/scene-builder.ts` (what's drawn, in which order),
//! `resolve.ts` (animated values, source frames) and
//! `compositor/frame-descriptor.ts` (layers, textures, masks).
//!
//! Frames can be built smaller than the project canvas (the preview); `scale`
//! is render size / canvas size and every pixel quantity is scaled by it.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use compositor::{
    BlendMode as CompositorBlend, CanvasClearDescriptor, EffectPassDescriptor, FrameDescriptor, FrameItemDescriptor,
    LayerDescriptor, LayerMaskDescriptor, QuadTransformDescriptor,
};
use editor::animation::{self, element_local_time};
use editor::{
    Background, BlendMode, Effect, Element, ElementKind, MediaTime, ParamValue, ParamValues, Project, Track, Transform,
    TransitionKind, param_f64,
};
use media::Frame;
use raster::tiny_skia::{self, Pixmap};

use crate::sources::MediaCache;

/// What a texture holds.
pub enum TextureContent {
    /// Straight-alpha BGRA, e.g. a decoded video frame.
    Frame(Arc<Frame>),
    /// Premultiplied RGBA from tiny-skia.
    Pixmap(Pixmap),
}

impl TextureContent {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Frame(frame) => (frame.width, frame.height),
            Self::Pixmap(pixmap) => (pixmap.width(), pixmap.height()),
        }
    }
}

pub struct TextureUpload {
    pub id: String,
    pub hash: u64,
    pub content: TextureContent,
}

pub struct BuiltFrame {
    pub frame: FrameDescriptor,
    pub uploads: Vec<TextureUpload>,
    /// Every texture id the frame uses (uploaded now or earlier).
    pub texture_ids: Vec<String>,
}

/// Preview images are capped at this size (`PREVIEW_MAX_IMAGE_SIZE`).
pub const PREVIEW_MAX_IMAGE_SIZE: u32 = 2048;

fn hash_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn hash_json(value: &impl serde::Serialize) -> u64 {
    hash_of(&serde_json::to_string(value).unwrap_or_default())
}

pub(crate) fn to_compositor_blend(mode: BlendMode) -> CompositorBlend {
    match mode {
        BlendMode::Normal => CompositorBlend::Normal,
        BlendMode::Darken => CompositorBlend::Darken,
        BlendMode::Multiply => CompositorBlend::Multiply,
        BlendMode::ColorBurn => CompositorBlend::ColorBurn,
        BlendMode::Lighten => CompositorBlend::Lighten,
        BlendMode::Screen => CompositorBlend::Screen,
        BlendMode::PlusLighter => CompositorBlend::PlusLighter,
        BlendMode::ColorDodge => CompositorBlend::ColorDodge,
        BlendMode::Overlay => CompositorBlend::Overlay,
        BlendMode::SoftLight => CompositorBlend::SoftLight,
        BlendMode::HardLight => CompositorBlend::HardLight,
        BlendMode::Difference => CompositorBlend::Difference,
        BlendMode::Exclusion => CompositorBlend::Exclusion,
        BlendMode::Hue => CompositorBlend::Hue,
        BlendMode::Saturation => CompositorBlend::Saturation,
        BlendMode::Color => CompositorBlend::Color,
        BlendMode::Luminosity => CompositorBlend::Luminosity,
    }
}

// ---------------------------------------------------------------------------
// Effects (`effects/definitions/blur.ts`)
// ---------------------------------------------------------------------------

const MAX_SINGLE_PASS_SIGMA: f64 = 10.0;
const MAX_STEP: f64 = 4.0;
const MAX_EFFECTIVE_SIGMA: f64 = MAX_SINGLE_PASS_SIGMA * MAX_STEP;
const MAX_ITERATIONS: f64 = 8.0;
const INTENSITY_TO_SIGMA_DIVISOR: f64 = 5.0;

pub fn intensity_to_sigma(intensity: f64, resolution: f64, reference: f64) -> f64 {
    (intensity / INTENSITY_TO_SIGMA_DIVISOR) * (resolution / reference)
}

fn blur_pass(sigma: f64, step: f64, direction: [f32; 2]) -> EffectPassDescriptor {
    use compositor::EffectUniformValueDescriptor as U;
    let mut uniforms = std::collections::HashMap::new();
    uniforms.insert("u_sigma".to_string(), U::Number(sigma as f32));
    uniforms.insert("u_step".to_string(), U::Number(step as f32));
    uniforms.insert("u_direction".to_string(), U::Vector(direction.to_vec()));
    EffectPassDescriptor { shader: "gaussian-blur".into(), uniforms }
}

pub fn gaussian_blur_passes(sigma_x: f64, sigma_y: f64) -> Vec<EffectPassDescriptor> {
    let max_sigma = sigma_x.max(sigma_y);
    if max_sigma < 0.001 {
        return Vec::new();
    }
    let iterations = ((max_sigma * max_sigma) / (MAX_EFFECTIVE_SIGMA * MAX_EFFECTIVE_SIGMA)).ceil().clamp(1.0, MAX_ITERATIONS);
    let per_x = sigma_x / iterations.sqrt();
    let per_y = sigma_y / iterations.sqrt();
    let step_x = (per_x / MAX_SINGLE_PASS_SIGMA).max(1.0);
    let step_y = (per_y / MAX_SINGLE_PASS_SIGMA).max(1.0);
    let mut passes = Vec::new();
    for _ in 0..iterations as usize {
        passes.push(blur_pass(per_x, step_x, [1.0, 0.0]));
        passes.push(blur_pass(per_y, step_y, [0.0, 1.0]));
    }
    passes
}

/// Passes for one effect (`resolveEffectPasses`).
pub fn effect_passes(effect_type: &str, params: &ParamValues, width: f64, height: f64) -> Vec<EffectPassDescriptor> {
    match effect_type {
        "blur" => {
            let intensity = param_f64(params, "intensity", 15.0);
            gaussian_blur_passes(intensity_to_sigma(intensity, width, 1920.0), intensity_to_sigma(intensity, height, 1080.0))
        }
        _ => Vec::new(),
    }
}

/// Effect param values at `local_time` (`effect-param-channel.ts`).
fn resolve_effect_params(effect: &Effect, element: &Element, local_time: MediaTime) -> ParamValues {
    let mut params = effect.params.clone();
    for (key, value) in params.iter_mut() {
        if let ParamValue::Number(number) = value {
            let path = format!("effects.{}.params.{key}", effect.id);
            *number = animation::resolve_number(element.animations.as_ref(), &path, local_time, *number);
        }
    }
    params
}

fn effect_groups(element: &Element, effects: &[Effect], local_time: MediaTime, width: f64, height: f64) -> Vec<Vec<EffectPassDescriptor>> {
    effects
        .iter()
        .filter(|effect| effect.enabled)
        .map(|effect| effect_passes(&effect.effect_type, &resolve_effect_params(effect, element, local_time), width, height))
        .collect()
}

/// Graphic params at `local_time` (`graphic-param-channel.ts`).
pub fn resolve_graphic_params(element: &Element, params: &ParamValues, local_time: MediaTime) -> ParamValues {
    let mut resolved = params.clone();
    for (key, value) in resolved.iter_mut() {
        match value {
            ParamValue::Number(number) => {
                *number = animation::resolve_number(element.animations.as_ref(), &format!("params.{key}"), local_time, *number);
            }
            ParamValue::Text(text) if editor::color::parse_color(text).is_some() => {
                *text = animation::resolve_color(element.animations.as_ref(), &format!("params.{key}"), local_time, text);
            }
            _ => {}
        }
    }
    resolved
}

// ---------------------------------------------------------------------------
// Building
// ---------------------------------------------------------------------------

struct Builder<'a> {
    project: &'a Project,
    time: MediaTime,
    width: u32,
    height: u32,
    scale: f64,
    cache: &'a mut MediaCache,
    is_current: &'a dyn Fn(&str, u64) -> bool,
    items: Vec<FrameItemDescriptor>,
    uploads: Vec<TextureUpload>,
    texture_ids: Vec<String>,
    /// The transition the element being built is in: kind, progress 0..1,
    /// and whether it's the outgoing clip.
    transition: Option<(TransitionKind, f64, bool)>,
    /// Texture ids whose pixels are all opaque.
    opaque_textures: std::collections::HashSet<String>,
}

/// What a transition does to a layer.
enum Adjust {
    Skip,
    /// Draw, then cover with black at this opacity (dip to black).
    Draw { black: f64 },
}

fn full_canvas(width: u32, height: u32) -> QuadTransformDescriptor {
    QuadTransformDescriptor {
        center_x: width as f32 / 2.0,
        center_y: height as f32 / 2.0,
        width: width as f32,
        height: height as f32,
        rotation_degrees: 0.0,
        flip_x: false,
        flip_y: false,
    }
}

/// Where a source of `source_w` x `source_h` lands: contained in the canvas,
/// then scaled and moved by the element transform (`computeVisualTransform`).
pub fn visual_quad(width: u32, height: u32, scale: f64, transform: &Transform, source_w: f64, source_h: f64) -> QuadTransformDescriptor {
    let contain = (width as f64 / source_w).min(height as f64 / source_h);
    let scaled_w = source_w * contain * transform.scale_x;
    let scaled_h = source_h * contain * transform.scale_y;
    QuadTransformDescriptor {
        center_x: (width as f64 / 2.0 + transform.position.x * scale) as f32,
        center_y: (height as f64 / 2.0 + transform.position.y * scale) as f32,
        width: scaled_w.abs() as f32,
        height: scaled_h.abs() as f32,
        rotation_degrees: transform.rotate as f32,
        flip_x: scaled_w < 0.0,
        flip_y: scaled_h < 0.0,
    }
}

/// Draws an element-space pixmap onto a canvas-size one at `quad`
/// (`drawTransformedCanvas`).
fn draw_transformed(source: &Pixmap, quad: &QuadTransformDescriptor, width: u32, height: u32) -> Pixmap {
    let mut canvas = Pixmap::new(width.max(1), height.max(1)).expect("canvas size");
    let sx = quad.width / source.width() as f32 * if quad.flip_x { -1.0 } else { 1.0 };
    let sy = quad.height / source.height() as f32 * if quad.flip_y { -1.0 } else { 1.0 };
    let transform = tiny_skia::Transform::from_translate(quad.center_x, quad.center_y)
        .pre_rotate(quad.rotation_degrees)
        .pre_scale(sx, sy)
        .pre_translate(-(source.width() as f32) / 2.0, -(source.height() as f32) / 2.0);
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
    canvas.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
    canvas
}

impl Builder<'_> {
    fn texture(&mut self, id: String, hash: u64, make: impl FnOnce(&mut MediaCache) -> Option<TextureContent>) -> Option<String> {
        if !(self.is_current)(&id, hash) {
            let content = make(self.cache)?;
            self.uploads.push(TextureUpload { id: id.clone(), hash, content });
        }
        self.texture_ids.push(id.clone());
        Some(id)
    }

    fn push_layer(&mut self, texture_id: String, transform: QuadTransformDescriptor, opacity: f64, blend: Option<BlendMode>, effects: Vec<Vec<EffectPassDescriptor>>, mask: Option<LayerMaskDescriptor>) {
        let opaque = self.opaque_textures.contains(&texture_id);
        self.items.push(FrameItemDescriptor::Layer(LayerDescriptor {
            opaque,
            texture_id,
            transform,
            opacity: opacity.clamp(0.0, 1.0) as f32,
            blend_mode: to_compositor_blend(blend.unwrap_or_default()),
            effect_pass_groups: effects,
            mask,
        }));
    }

    fn background(&mut self) {
        match &self.project.settings.background {
            Background::Color { color } if color.trim() != "transparent" => {
                let (w, h) = (self.width, self.height);
                let css = color.clone();
                let hash = hash_of(&("color", &css, w, h));
                if let Some(id) = self.texture("background:color".into(), hash, move |_| {
                    let mut pixmap = raster::gradients::render_css_background(&css, w, h).or_else(|| {
                        let [r, g, b, a] = editor::color::parse_rgba8(&css, [0, 0, 0, 255]);
                        let mut pixmap = Pixmap::new(w, h)?;
                        pixmap.fill(tiny_skia::Color::from_rgba8(r, g, b, a));
                        Some(pixmap)
                    })?;
                    if pixmap.width() != w || pixmap.height() != h {
                        pixmap = Pixmap::new(w, h)?;
                    }
                    Some(TextureContent::Pixmap(pixmap))
                }) {
                    if editor::color::parse_rgba8(color, [0, 0, 0, 0])[3] == 255 {
                        self.opaque_textures.insert(id.clone());
                    }
                    self.push_layer(id, full_canvas(w, h), 1.0, None, Vec::new(), None);
                }
            }
            Background::Color { .. } => {}
            Background::Blur { blur_intensity } => {
                let intensity = *blur_intensity;
                let main = &self.project.tracks().main;
                if main.is_hidden() {
                    return;
                }
                for element in visible_sorted(main) {
                    if !self.is_active(element) {
                        continue;
                    }
                    let Some((id, source_w, source_h)) = self.visual_source(element, "blur-background") else { continue };
                    // Cover the canvas (`BlurBackgroundNode`), then blur.
                    let cover = (self.width as f64 / source_w).max(self.height as f64 / source_h);
                    let quad = QuadTransformDescriptor {
                        center_x: self.width as f32 / 2.0,
                        center_y: self.height as f32 / 2.0,
                        width: (source_w * cover) as f32,
                        height: (source_h * cover) as f32,
                        rotation_degrees: 0.0,
                        flip_x: false,
                        flip_y: false,
                    };
                    let passes = gaussian_blur_passes(
                        intensity_to_sigma(intensity, self.width as f64, 1920.0),
                        intensity_to_sigma(intensity, self.height as f64, 1080.0),
                    );
                    self.push_layer(id, quad, 1.0, None, vec![passes], None);
                }
            }
        }
    }

    fn is_active(&self, element: &Element) -> bool {
        let clip = self.time - element.start_time;
        clip >= MediaTime::ZERO && clip < element.duration
    }

    /// Uploads (if needed) the source texture of a video or image element at
    /// the current time. Returns (texture id, source width, source height).
    fn visual_source(&mut self, element: &Element, suffix: &str) -> Option<(String, f64, f64)> {
        let project = self.project;
        let media_id = element.media_id()?;
        let asset = project.media(media_id)?;
        let clip = self.time - element.start_time;
        let frame = match &element.kind {
            ElementKind::Video(_) => {
                let rate = editor::retime::rate(element.retime());
                let source = element.trim_start + editor::retime::source_span(clip, rate);
                self.cache.video_frame(&element.id, asset, source.to_seconds_f64())?
            }
            ElementKind::Image(_) => {
                let image = self.cache.image(asset)?;
                let local = element_local_time(self.time, element);
                // Animated images loop from trimStart + clip-local time.
                image.frame_at((element.trim_start + local).to_seconds_f64()).clone()
            }
            _ => return None,
        };
        // Report the source's true size so placement doesn't change when the
        // preview decodes a smaller copy.
        let (source_w, source_h) = match (&element.kind, asset.width, asset.height) {
            (ElementKind::Video(_), Some(w), Some(h)) => (w as f64, h as f64),
            (ElementKind::Image(_), Some(w), Some(h)) => (w as f64, h as f64),
            _ => (frame.width as f64, frame.height as f64),
        };
        let id = format!("{}:{suffix}", element.id);
        if frame.opaque {
            self.opaque_textures.insert(id.clone());
        }
        let hash = hash_of(&(Arc::as_ptr(&frame) as usize, frame.width, frame.height));
        let frame_for_upload = frame.clone();
        self.texture(id, hash, move |_| Some(TextureContent::Frame(frame_for_upload)))
            .map(|id| (id, source_w, source_h))
    }

    /// Applies the current transition to a layer (`editor::transitions`).
    fn transition_adjust(&mut self, element: &Element, quad: &mut QuadTransformDescriptor, opacity: &mut f64, mask: &mut Option<LayerMaskDescriptor>) -> Adjust {
        let Some((kind, p, outgoing)) = self.transition else { return Adjust::Draw { black: 0.0 } };
        let w = self.width as f32;
        match kind {
            TransitionKind::Fade => {
                // The incoming clip draws over the outgoing one, fading in.
                if !outgoing {
                    *opacity *= p;
                }
            }
            TransitionKind::DipToBlack => {
                return match (outgoing, p < 0.5) {
                    (true, true) => Adjust::Draw { black: p * 2.0 },
                    (false, false) => Adjust::Draw { black: (1.0 - p) * 2.0 },
                    _ => Adjust::Skip,
                };
            }
            TransitionKind::WipeLeft | TransitionKind::WipeRight if !outgoing && mask.is_none() => {
                let (x0, x1) = if kind == TransitionKind::WipeLeft { ((1.0 - p) as f32 * w, w) } else { (0.0, p as f32 * w) };
                let (cw, ch) = (self.width, self.height);
                let hash = hash_of(&(x0.to_bits(), x1.to_bits(), cw, ch));
                if let Some(texture_id) = self.texture(format!("{}:wipe", element.id), hash, move |_| {
                    let mut pixmap = Pixmap::new(cw, ch)?;
                    if let Some(rect) = tiny_skia::Rect::from_ltrb(x0, 0.0, x1.max(x0 + 0.01), ch as f32) {
                        let mut paint = tiny_skia::Paint::default();
                        paint.set_color(tiny_skia::Color::WHITE);
                        pixmap.fill_rect(rect, &paint, tiny_skia::Transform::identity(), None);
                    }
                    Some(TextureContent::Pixmap(pixmap))
                }) {
                    *mask = Some(LayerMaskDescriptor { texture_id, feather: 0.0, inverted: false });
                }
            }
            TransitionKind::WipeLeft | TransitionKind::WipeRight => {}
            TransitionKind::SlideLeft => quad.center_x += if outgoing { -(p as f32) * w } else { (1.0 - p as f32) * w },
            TransitionKind::SlideRight => quad.center_x += if outgoing { p as f32 * w } else { -(1.0 - p as f32) * w },
        }
        Adjust::Draw { black: 0.0 }
    }

    fn black_overlay(&mut self, opacity: f64) {
        if opacity <= 0.0 {
            return;
        }
        if let Some(id) = self.texture("transition:black".into(), 0, |_| {
            let mut pixmap = Pixmap::new(2, 2)?;
            pixmap.fill(tiny_skia::Color::BLACK);
            Some(TextureContent::Pixmap(pixmap))
        }) {
            let (w, h) = (self.width, self.height);
            self.push_layer(id, full_canvas(w, h), opacity, None, Vec::new(), None);
        }
    }

    fn element(&mut self, element: &Element) {
        if element.is_hidden() || !(self.is_active(element) || self.transition.is_some()) {
            return;
        }
        let local = element_local_time(self.time, element);
        match &element.kind {
            ElementKind::Effect(effect) => {
                let passes = effect_passes(&effect.effect_type, &effect.params, self.width as f64, self.height as f64);
                if !passes.is_empty() {
                    self.items.push(FrameItemDescriptor::SceneEffect { effect_pass_groups: vec![passes] });
                }
            }
            ElementKind::Audio(_) => {}
            ElementKind::Text(text) => self.text(element, text, local),
            ElementKind::Video(_) | ElementKind::Image(_) | ElementKind::Sticker(_) | ElementKind::Graphic(_) => {
                self.visual(element, local)
            }
        }
    }

    fn visual(&mut self, element: &Element, local: MediaTime) {
        let visual = element.visual().expect("visual element");
        let animations = element.animations.as_ref();
        let transform = animation::resolve_transform(animations, &visual.transform, local);
        let opacity = animation::resolve_number(animations, animation::OPACITY, local, visual.opacity);
        let source = match &element.kind {
            ElementKind::Video(_) | ElementKind::Image(_) => self.visual_source(element, "source"),
            ElementKind::Sticker(sticker) => {
                let sticker_id = sticker.sticker_id.clone();
                let size = 1024;
                let id = format!("{}:sticker", element.id);
                let hash = hash_of(&(&sticker_id, size));
                let intrinsic = sticker.intrinsic_width.zip(sticker.intrinsic_height);
                let mut rendered_size = None;
                let texture = self.texture(id, hash, |_| {
                    let (pixmap, w, h) = raster::stickers::render_sticker(&sticker_id, size)?;
                    rendered_size = Some((w, h));
                    Some(TextureContent::Pixmap(pixmap))
                });
                let (w, h) = intrinsic
                    .or(rendered_size)
                    .or_else(|| raster::stickers::render_sticker(&sticker_id, 16).map(|(_, w, h)| (w, h)))
                    .unwrap_or((raster::stickers::STICKER_INTRINSIC_SIZE_FALLBACK, raster::stickers::STICKER_INTRINSIC_SIZE_FALLBACK));
                texture.map(|id| (id, w, h))
            }
            ElementKind::Graphic(graphic) => {
                let params = resolve_graphic_params(element, &graphic.params, local);
                let size = raster::graphics::DEFAULT_GRAPHIC_SOURCE_SIZE;
                let id = format!("{}:graphic", element.id);
                let hash = hash_json(&(&graphic.definition_id, &params));
                let definition = graphic.definition_id.clone();
                self.texture(id, hash, move |_| raster::graphics::render_graphic(&definition, &params, size).map(TextureContent::Pixmap))
                    .map(|id| (id, size as f64, size as f64))
            }
            _ => None,
        };
        let Some((texture_id, source_w, source_h)) = source else { return };
        let quad = visual_quad(self.width, self.height, self.scale, &transform, source_w, source_h);
        let effects = effect_groups(element, &visual.effects, local, quad.width.round() as f64, quad.height.round() as f64);
        let (mut mask, stroke) = self.mask(element, &quad);
        let (mut quad, mut opacity) = (quad, opacity);
        let Adjust::Draw { black } = self.transition_adjust(element, &mut quad, &mut opacity, &mut mask) else { return };
        self.push_layer(texture_id, quad, opacity, visual.blend_mode, effects, mask);
        if let Some(stroke) = stroke {
            self.push_layer(stroke, full_canvas(self.width, self.height), 1.0, None, Vec::new(), None);
        }
        self.black_overlay(black);
    }

    /// The first mask's texture and stroke layer (`buildMaskArtifacts`).
    fn mask(&mut self, element: &Element, quad: &QuadTransformDescriptor) -> (Option<LayerMaskDescriptor>, Option<String>) {
        let Some(mask) = element.visual().and_then(|visual| visual.masks.first()) else { return (None, None) };
        if !element.is_maskable() || !raster::masks::is_active(mask) {
            return (None, None);
        }
        let mut mask = mask.clone();
        mask.params.stroke_width *= self.scale;
        let (w, h) = (self.width, self.height);
        let element_w = quad.width.round().max(1.0) as u32;
        let element_h = quad.height.round().max(1.0) as u32;
        let geometry = (quad.center_x.to_bits(), quad.center_y.to_bits(), quad.width.to_bits(), quad.height.to_bits(), quad.rotation_degrees.to_bits(), quad.flip_x, quad.flip_y);
        let hash = hash_of(&(hash_json(&mask), geometry, w, h));
        let quad_copy = quad.clone();
        let mask_for_render = mask.clone();
        let mut feather = None;
        let mask_id = self.texture(format!("{}:mask", element.id), hash, |_| {
            let (pixmap, remaining) = raster::masks::render_mask(&mask_for_render, element_w, element_h);
            feather = Some(remaining);
            Some(TextureContent::Pixmap(draw_transformed(&pixmap, &quad_copy, w, h)))
        });
        // When the texture was cached we didn't render, so recompute the
        // feather choice cheaply: definitions that handle feather themselves
        // (split) report 0.
        let feather = feather.unwrap_or_else(|| {
            if mask.mask_type == editor::MaskType::Split && mask.params.feather > 0.0 { 0.0 } else { mask.params.feather as f32 }
        });
        let stroke = if mask.params.stroke_width > 0.0 {
            let quad_copy = quad.clone();
            self.texture(format!("{}:mask-stroke", element.id), hash, move |_| {
                let pixmap = raster::masks::render_mask_stroke(&mask, element_w, element_h)?;
                Some(TextureContent::Pixmap(draw_transformed(&pixmap, &quad_copy, w, h)))
            })
        } else {
            None
        };
        let descriptor = mask_id.map(|texture_id| LayerMaskDescriptor {
            texture_id,
            feather: feather * self.scale as f32,
            inverted: element.visual().and_then(|v| v.masks.first()).is_some_and(|m| m.params.inverted),
        });
        (descriptor, stroke)
    }

    fn text(&mut self, element: &Element, text: &editor::TextData, local: MediaTime) {
        let animations = element.animations.as_ref();
        let transform = animation::resolve_transform(animations, &text.visual.transform, local);
        let opacity = animation::resolve_number(animations, animation::OPACITY, local, text.visual.opacity);
        let mut background = text.background.clone();
        for (path, value) in [
            ("background.paddingX", &mut background.padding_x),
            ("background.paddingY", &mut background.padding_y),
            ("background.offsetX", &mut background.offset_x),
            ("background.offsetY", &mut background.offset_y),
            ("background.cornerRadius", &mut background.corner_radius),
        ] {
            *value = animation::resolve_number(animations, path, local, *value);
        }
        let mut resolved = raster::text::ResolvedText {
            transform,
            color: animation::resolve_color(animations, animation::COLOR, local, &text.color),
            background_color: animation::resolve_color(animations, animation::BACKGROUND_COLOR, local, &text.background.color),
            background,
        };
        // Scale pixel quantities for a smaller render.
        let mut scaled = text.clone();
        if self.scale != 1.0 {
            let s = self.scale;
            resolved.transform.position.x *= s;
            resolved.transform.position.y *= s;
            resolved.background.padding_x *= s;
            resolved.background.padding_y *= s;
            resolved.background.offset_x *= s;
            resolved.background.offset_y *= s;
            scaled.letter_spacing = scaled.letter_spacing.map(|v| v * s);
        }
        let (w, h) = (self.width, self.height);
        let hash = hash_json(&(&scaled.content, &scaled.font_family, scaled.font_size, &resolved.color, &resolved.background_color, &resolved.background, &scaled.text_align, &scaled.font_weight, &scaled.font_style, &scaled.text_decoration, scaled.letter_spacing, scaled.line_height, &resolved.transform, w, h));
        let effects = effect_groups(element, &text.visual.effects, local, w as f64, h as f64);
        if !effects.is_empty() {
            // Effects (blur) spread past the ink: keep the full-canvas layer.
            let id = format!("{}:text-full", element.id);
            if let Some(id) = self.texture(id, hash, move |_| Some(TextureContent::Pixmap(raster::text::render_text_layer(&scaled, &resolved, w, h)))) {
                let (mut quad, mut opacity, mut mask) = (full_canvas(w, h), opacity, None);
                let Adjust::Draw { black } = self.transition_adjust(element, &mut quad, &mut opacity, &mut mask) else { return };
                self.push_layer(id, quad, opacity, text.visual.blend_mode, effects, mask);
                self.black_overlay(black);
            }
            return;
        }
        let id = format!("{}:text", element.id);
        // The text texture is cropped to its ink, so the compositor only
        // touches those pixels; the bounds are cached with the texture.
        let mut bounds = self.cache.text_bounds.get(&id).filter(|(h, _)| *h == hash).map(|(_, b)| *b);
        let id_for_cache = id.clone();
        let texture = self.texture(id, hash, |cache| {
            let full = raster::text::render_text_layer(&scaled, &resolved, w, h);
            let (pixmap, rect) = crop_to_content(&full);
            cache.text_bounds.insert(id_for_cache, (hash, rect));
            bounds = Some(rect);
            pixmap.map(TextureContent::Pixmap)
        });
        if let (Some(id), Some([x, y, bw, bh])) = (texture, bounds)
            && bw > 0
            && bh > 0
        {
            let mut quad = QuadTransformDescriptor {
                center_x: x as f32 + bw as f32 / 2.0,
                center_y: y as f32 + bh as f32 / 2.0,
                width: bw as f32,
                height: bh as f32,
                rotation_degrees: 0.0,
                flip_x: false,
                flip_y: false,
            };
            let (mut opacity, mut mask) = (opacity, None);
            let Adjust::Draw { black } = self.transition_adjust(element, &mut quad, &mut opacity, &mut mask) else { return };
            self.push_layer(id, quad, opacity, text.visual.blend_mode, Vec::new(), mask);
            self.black_overlay(black);
        }
    }
}

/// Crops a pixmap to its non-transparent pixels. Returns the crop (None
/// when empty) and its rect `[x, y, w, h]` in the original.
fn crop_to_content(pixmap: &Pixmap) -> (Option<Pixmap>, [u32; 4]) {
    let (w, h) = (pixmap.width(), pixmap.height());
    let data = pixmap.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        let row = &data[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        let Some(first) = row.as_chunks::<4>().0.iter().position(|p| p[3] != 0) else { continue };
        let last = row.as_chunks::<4>().0.iter().rposition(|p| p[3] != 0).unwrap_or(first);
        x0 = x0.min(first as u32);
        x1 = x1.max(last as u32 + 1);
        y0 = y0.min(y);
        y1 = y + 1;
    }
    if x1 <= x0 || y1 <= y0 {
        return (None, [0, 0, 0, 0]);
    }
    let rect = tiny_skia::IntRect::from_xywh(x0 as i32, y0 as i32, x1 - x0, y1 - y0).expect("non-empty");
    (pixmap.clone_rect(rect), [x0, y0, x1 - x0, y1 - y0])
}

fn visible_sorted(track: &Track) -> Vec<&Element> {
    let mut elements: Vec<&Element> = track.elements.iter().filter(|e| !e.is_hidden()).collect();
    elements.sort_by(|a, b| a.start_time.cmp(&b.start_time).then_with(|| a.id.cmp(&b.id)));
    elements
}

/// Builds the frame at `time`, rendered at `width` x `height` (the canvas
/// size, or smaller for the preview). `is_current(id, hash)` says whether
/// the renderer already holds that texture, so unchanged textures aren't
/// rebuilt.
pub fn build_frame(
    project: &Project,
    time: MediaTime,
    width: u32,
    height: u32,
    cache: &mut MediaCache,
    is_current: &dyn Fn(&str, u64) -> bool,
) -> BuiltFrame {
    let canvas = project.settings.canvas_size;
    let scale = width as f64 / canvas.width.max(1) as f64;
    let mut builder = Builder {
        project,
        time,
        width,
        height,
        scale,
        cache,
        is_current,
        items: Vec::new(),
        uploads: Vec::new(),
        texture_ids: Vec::new(),
        transition: None,
        opaque_textures: Default::default(),
    };
    builder.background();
    let tracks = project.tracks();
    // Overlay tracks are listed top-first; draw bottom to top, main last-but-
    // under the overlays.
    let mut visible: Vec<&Track> = tracks
        .overlay
        .iter()
        .filter(|t| !t.is_hidden())
        .chain(std::iter::once(&tracks.main).filter(|t| !t.is_hidden()))
        .collect();
    visible.reverse();
    for track in visible {
        for element in visible_sorted(track) {
            builder.transition = editor::transitions::active(track, &element.id, time).map(|(t, p, outgoing)| (t.kind, p, outgoing));
            builder.element(element);
        }
    }
    BuiltFrame {
        frame: FrameDescriptor {
            width,
            height,
            clear: CanvasClearDescriptor { color: [0.0, 0.0, 0.0, 1.0] },
            items: builder.items,
        },
        uploads: builder.uploads,
        texture_ids: builder.texture_ids,
    }
}

/// Elements whose texture ids a frame used, for cache pruning.
pub fn ids_by_element(ids: &[String]) -> BTreeMap<&str, Vec<&str>> {
    let mut map: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for id in ids {
        if let Some((element, _)) = id.split_once(':') {
            map.entry(element).or_default().push(id);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_passes_match_web() {
        assert!(gaussian_blur_passes(0.0, 0.0).is_empty());
        // 15 intensity at 1920x1080 → sigma 3 both ways: one iteration.
        let passes = effect_passes("blur", &ParamValues::from([("intensity".into(), ParamValue::Number(15.0))]), 1920.0, 1080.0);
        assert_eq!(passes.len(), 2);
        // Huge sigma splits into several iterations, capped at 8.
        assert_eq!(gaussian_blur_passes(1000.0, 1000.0).len(), 16);
    }

    #[test]
    fn contain_and_transform() {
        let mut transform = Transform::default();
        let quad = visual_quad(1920, 1080, 1.0, &transform, 1280.0, 720.0);
        assert_eq!((quad.width, quad.height), (1920.0, 1080.0));
        transform.scale_x = -0.5;
        transform.position.x = 100.0;
        let quad = visual_quad(960, 540, 0.5, &transform, 1280.0, 720.0);
        assert_eq!((quad.width, quad.center_x, quad.flip_x), (480.0, 530.0, true));
    }
}
