//! Renders frames with the shared GPU compositor (`core/managers/
//! renderer-manager.ts`, `services/renderer/gpu-renderer.ts`) and reads them
//! back for the preview and the encoder.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use compositor::Compositor;
use editor::{MediaTime, Project};
use gpu::{GpuContext, wgpu};
use media::Frame;

use crate::scene::{TextureContent, build_frame};
use crate::sources::MediaCache;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("no GPU adapter: {0}")]
    Gpu(String),
    #[error("compositor: {0}")]
    Compositor(String),
}

/// Time spent in each stage, summed over renders (for profiling).
#[derive(Debug, Default, Clone)]
pub struct RenderStats {
    pub frames: u32,
    pub build: std::time::Duration,
    pub upload: std::time::Duration,
    pub composite: std::time::Duration,
    pub readback: std::time::Duration,
    pub gpu_wait: std::time::Duration,
}

pub struct Renderer {
    pub stats: RenderStats,
    /// Reused between frames of the same size.
    readback_buffer: Option<(wgpu::Buffer, u64)>,
    context: GpuContext,
    compositor: Compositor,
    uploaded: HashMap<String, u64>,
    /// Source textures by id, rewritten in place when the size matches.
    textures: HashMap<String, (wgpu::Texture, u32, u32)>,
    pub cache: MediaCache,
}

impl Renderer {
    pub fn new(cache: MediaCache) -> Result<Self, RenderError> {
        // Some Vulkan drivers (lavapipe among them) crash when two devices
        // are created at the same moment, e.g. preview and export starting
        // together.
        static CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = CREATE.lock().unwrap_or_else(|e| e.into_inner());
        let context = pollster::block_on(GpuContext::new()).map_err(|e| RenderError::Gpu(e.to_string()));
        drop(guard);
        let context = context?;
        let info = context.adapter().get_info();
        log::info!("renderer on {} ({:?})", info.name, info.backend);
        let compositor = Compositor::new(&context);
        Ok(Self { stats: RenderStats::default(), readback_buffer: None, context, compositor, uploaded: HashMap::new(), textures: HashMap::new(), cache })
    }

    pub fn adapter_name(&self) -> String {
        self.context.adapter().get_info().name
    }

    fn upload(&mut self, id: &str, content: &TextureContent) {
        let (width, height) = content.size();
        let format = self.context.texture_format();
        let bgra_target = format == wgpu::TextureFormat::Bgra8Unorm;
        let bytes: Cow<[u8]> = match content {
            TextureContent::Frame(frame) => {
                if bgra_target {
                    Cow::Borrowed(&frame.bgra)
                } else {
                    Cow::Owned(frame.to_rgba())
                }
            }
            TextureContent::Pixmap(pixmap) => {
                // tiny-skia is premultiplied RGBA; the compositor expects
                // straight alpha.
                let mut out = Vec::with_capacity(pixmap.data().len());
                for pixel in pixmap.pixels() {
                    let color = pixel.demultiply();
                    let (r, g, b, a) = (color.red(), color.green(), color.blue(), color.alpha());
                    if bgra_target {
                        out.extend_from_slice(&[b, g, r, a]);
                    } else {
                        out.extend_from_slice(&[r, g, b, a]);
                    }
                }
                Cow::Owned(out)
            }
        };
        let reuse = self.textures.get(id).filter(|(_, w, h)| (*w, *h) == (width, height)).map(|(t, _, _)| t.clone());
        let texture = reuse.clone().unwrap_or_else(|| self.context.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("opencut-source"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        }));
        self.context.queue().write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        if reuse.is_none() {
            self.textures.insert(id.to_string(), (texture.clone(), width, height));
            self.compositor.upsert_texture(id.to_string(), texture);
        }
    }

    /// Renders `project` at `time` into a `width` x `height` BGRA frame.
    pub fn render(&mut self, project: &Project, time: MediaTime, width: u32, height: u32) -> Result<Frame, RenderError> {
        let t0 = std::time::Instant::now();
        let uploaded = std::mem::take(&mut self.uploaded);
        let built = build_frame(project, time, width, height, &mut self.cache, &|id, hash| uploaded.get(id) == Some(&hash));
        self.uploaded = uploaded;
        let t1 = std::time::Instant::now();
        for upload in &built.uploads {
            self.upload(&upload.id, &upload.content);
            self.uploaded.insert(upload.id.clone(), upload.hash);
        }
        // Release textures this frame didn't use.
        let used: HashSet<&String> = built.texture_ids.iter().collect();
        let stale: Vec<String> = self.uploaded.keys().filter(|id| !used.contains(id)).cloned().collect();
        for id in stale {
            self.compositor.release_texture(&id);
            self.textures.remove(&id);
            self.uploaded.remove(&id);
        }
        let t2 = std::time::Instant::now();
        let texture = self
            .compositor
            .render_frame_to_texture(&self.context, &built.frame)
            .map_err(|e| RenderError::Compositor(e.to_string()))?;
        let t3 = std::time::Instant::now();
        let frame = self.read_back(&texture, width, height);
        let t4 = std::time::Instant::now();
        self.cache.finish_render(project, time);
        self.stats.frames += 1;
        self.stats.build += t1 - t0;
        self.stats.upload += t2 - t1;
        self.stats.composite += t3 - t2;
        self.stats.readback += t4 - t3;
        Ok(frame)
    }

    fn read_back(&mut self, texture: &wgpu::Texture, width: u32, height: u32) -> Frame {
        let device = self.context.device();
        let unpadded = width * 4;
        let padded = unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let size = (padded * height) as u64;
        if self.readback_buffer.as_ref().is_none_or(|(_, s)| *s != size) {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("opencut-readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.readback_buffer = Some((buffer, size));
        }
        let buffer = self.readback_buffer.as_ref().expect("buffer").0.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("opencut-readback") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(height) },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.context.queue().submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        let wait = std::time::Instant::now();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let _ = receiver.recv();
        self.stats.gpu_wait += wait.elapsed();
        let data = slice.get_mapped_range();
        let bgra_source = self.context.texture_format() == wgpu::TextureFormat::Bgra8Unorm;
        let mut bgra = if padded == unpadded {
            data.to_vec()
        } else {
            let mut bgra = Vec::with_capacity((unpadded * height) as usize);
            for row in 0..height {
                let start = (row * padded) as usize;
                bgra.extend_from_slice(&data[start..start + unpadded as usize]);
            }
            bgra
        };
        drop(data);
        buffer.unmap();
        if !bgra_source {
            for pixel in bgra.as_chunks_mut::<4>().0.iter_mut() {
                pixel.swap(0, 2);
            }
        }
        // The composite is always opaque (cleared to opaque black).
        Frame::new_opaque(width, height, bgra)
    }
}
