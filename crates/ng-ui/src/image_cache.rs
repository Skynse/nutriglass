//! JPEG/PNG decoding and egui texture caching.
//!
//! Session frames and analysis PNGs are decoded once, downscaled to a sane width and uploaded as
//! textures. The cache keeps a bounded number of entries (least-recently-used eviction) so browsing
//! many sessions cannot grow GPU memory without bound. The live camera frame has its own single slot.

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::imageops::FilterType;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Maximum width of a cached file image, so a 4K annotated frame does not become a 4K texture.
const MAX_WIDTH: u32 = 640;
/// The live camera is VGA; keep a little more detail for the preview.
const LIVE_MAX_WIDTH: u32 = 640;
/// How many file textures to keep before evicting the least-recently-used one.
const CAP: usize = 48;

#[derive(Default)]
pub struct ImageCache {
    entries: HashMap<PathBuf, Entry>,
    live: Option<(u64, TextureHandle)>,
    live_error: Option<String>,
    clock: u64,
}

struct Entry {
    texture: Option<TextureHandle>,
    error: Option<String>,
    used: u64,
}

impl ImageCache {
    /// The texture for a JPEG/PNG on disk, decoding and uploading it on first use.
    pub fn texture(&mut self, ctx: &Context, path: &Path) -> Option<TextureHandle> {
        self.clock += 1;
        let clock = self.clock;
        let key = path.to_path_buf();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = clock;
            return entry.texture.clone();
        }
        let (texture, error) = match std::fs::read(path) {
            Ok(bytes) => match decode(&bytes, MAX_WIDTH) {
                Ok(image) => (Some(upload(ctx, &key, image)), None),
                Err(e) => (None, Some(e)),
            },
            Err(e) => (None, Some(format!("cannot read {}: {e}", path.display()))),
        };
        self.entries.insert(key, Entry { texture: texture.clone(), error, used: clock });
        self.evict();
        texture
    }

    /// Why a path could not be turned into a texture, if it was requested before.
    pub fn error(&self, path: &Path) -> Option<&str> {
        self.entries.get(path).and_then(|entry| entry.error.as_deref())
    }

    /// Decodes the latest camera frame. The sequence number makes this a no-op until a new frame arrives.
    pub fn live(&mut self, ctx: &Context, seq: u64, jpeg: &[u8]) -> Option<TextureHandle> {
        if let Some((cached_seq, texture)) = &self.live && *cached_seq == seq {
            return Some(texture.clone());
        }
        match decode(jpeg, LIVE_MAX_WIDTH) {
            Ok(image) => {
                let texture = ctx.load_texture(format!("ng-live-{seq}"), image, TextureOptions::LINEAR);
                self.live = Some((seq, texture.clone()));
                self.live_error = None;
                Some(texture)
            }
            Err(e) => {
                self.live = None;
                self.live_error = Some(e);
                None
            }
        }
    }

    /// Why the latest live frame failed to decode, if it did.
    pub fn live_error(&self) -> Option<&str> {
        self.live_error.as_deref()
    }

    fn evict(&mut self) {
        while self.entries.len() > CAP {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.used)
                .map(|(path, _)| path.clone());
            let Some(oldest) = oldest else { break };
            self.entries.remove(&oldest);
        }
    }
}

fn upload(ctx: &Context, key: &Path, image: ColorImage) -> TextureHandle {
    ctx.load_texture(format!("ng-img:{}", key.display()), image, TextureOptions::LINEAR)
}

fn decode(bytes: &[u8], max_width: u32) -> Result<ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| format!("decode: {e}"))?;
    let (width, height) = (image.width(), image.height());
    let image = if width > max_width {
        let scaled_height = ((height as f32 * max_width as f32 / width as f32).round() as u32).max(1);
        image.resize_exact(max_width, scaled_height, FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}
