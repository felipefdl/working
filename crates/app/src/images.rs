//! One in-memory image cache. Fetching goes through the core (disk cached), decoding runs on the background executor,
//! and each URL is requested at most once per size.
//!
//! Two classes: small images (avatars, card pictures, at most `SMALL_MAX` pixels) are kept for the session; larger
//! ones (message thumbnails) are decoded at the size they are drawn, in buckets, and held in a byte-bounded LRU whose
//! evicted images also leave the windows' sprite atlases.

mod animation;
#[cfg(test)]
mod webp_tests;

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gchat_core::{Attachment, AttachmentKind, Core};
use gpui_kit::*;
use image::ImageDecoder as _;
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;

/// The largest decoded size, in pixels, of the small class, which is never evicted.
const SMALL_MAX: u32 = 256;
/// The decoded sizes of the large class: a request takes the smallest that covers it, else the last.
const BUCKETS: [u32; 3] = [512, 1024, 2048];
/// How many bytes of decoded large images the cache keeps before it evicts the least recently drawn.
const LARGE_BUDGET: usize = 192 * 1024 * 1024;
/// The viewer holds one full-size image outside the thumbnail LRU and drops it on close.
const VIEWER_BUDGET: usize = 256 * 1024 * 1024;

enum Slot {
  Loading,
  Ready(Arc<RenderImage>),
  Failed,
}

/// One image of the large class, with its decoded size and when a view last asked for it.
struct Entry {
  slot: Slot,
  bytes: usize,
  used: Instant,
}

#[derive(Default)]
struct Cache {
  small: HashMap<String, Slot>,
  large: HashMap<(String, u32), Entry>,
  /// The decoded bytes of the ready entries of `large`.
  large_bytes: usize,
  /// Each delivery makes the visible rows ask for their pictures again.
  last_delivery: Option<Instant>,
}

impl Cache {
  /// Divide the free space among pending thumbnails, reserving room for pictures drawn since the last delivery.
  /// Otherwise a row of large GIFs can evict and reload each other on every redraw.
  fn animation_budget(&self, capacity: usize) -> usize {
    let mut available = capacity;
    let mut pending = 0;
    for entry in self.large.values() {
      if matches!(entry.slot, Slot::Loading) {
        pending += 1;
      } else if self.last_delivery.is_none_or(|last| entry.used >= last) {
        available = available.saturating_sub(entry.bytes);
      }
    }
    // Allow progress even when older residents fill the cache. One animation gets at most a third of it.
    (available / pending.max(1)).max(256 * 1024).min(capacity / 3)
  }

  fn store_large(
    &mut self,
    key: (String, u32),
    image: Option<Arc<RenderImage>>,
    capacity: usize,
  ) -> Vec<Arc<RenderImage>> {
    let mut dropped = Vec::new();
    let Some(entry) = self.large.get_mut(&key) else {
      return dropped;
    };
    entry.bytes = image.as_deref().map_or(0, decoded_bytes);
    entry.slot = image.map_or(Slot::Failed, Slot::Ready);
    self.large_bytes += entry.bytes;
    self.last_delivery = Some(Instant::now());
    while self.large_bytes > capacity {
      let oldest = self
        .large
        .iter()
        .filter(|(candidate, entry)| **candidate != key && matches!(entry.slot, Slot::Ready(_)))
        .min_by_key(|(_, entry)| entry.used)
        .map(|(key, _)| key.clone());
      let Some(entry) = oldest.and_then(|key| self.large.remove(&key)) else {
        break;
      };
      self.large_bytes = self.large_bytes.saturating_sub(entry.bytes);
      if let Slot::Ready(image) = entry.slot {
        dropped.push(image);
      }
    }
    dropped
  }
}

/// Notified whenever an image arrives; views that read it redraw.
pub struct Tick;

#[derive(Clone)]
pub struct Images {
  cache: Rc<RefCell<Cache>>,
  tick: Entity<Tick>,
  core: Core,
}

/// The call window draws people's pictures without the `Store`.
impl Global for Images {}

impl Images {
  pub fn new(core: Core, cx: &mut App) -> Self {
    Self {
      cache: Rc::default(),
      tick: cx.new(|_| Tick),
      core,
    }
  }

  /// The entity notified whenever an image arrives: a cached view that draws images observes it to redraw.
  pub const fn tick(&self) -> &Entity<Tick> {
    &self.tick
  }

  /// Returns the decoded image when it is ready. The first call for a URL starts the fetch.
  /// `max_dim` bounds the decoded size (larger images are downscaled off the UI thread). Up to `SMALL_MAX` the image
  /// stays for the session; above it, it is decoded at the bucket that covers `max_dim` and may be evicted.
  pub fn get(&self, url: &str, max_dim: u32, cx: &App) -> Option<Arc<RenderImage>> {
    if max_dim <= SMALL_MAX {
      self.small(url, max_dim, cx)
    } else {
      self.large(url, bucket(max_dim), cx)
    }
  }

  /// A thumbnail drawn at most `logical` points on its longer side, in a window of `scale` pixels per point.
  pub fn thumb(&self, url: &str, logical: f32, scale: f32, cx: &App) -> Option<Arc<RenderImage>> {
    self.get(url, thumb_size(logical, scale), cx)
  }

  /// Use a GIF upload's preview while the original loads, or if it fails.
  pub fn attachment(&self, att: &Attachment, logical: f32, scale: f32, cx: &App) -> Option<Arc<RenderImage>> {
    inline_sources(att).find_map(|url| self.thumb(url, logical, scale, cx))
  }

  fn small(&self, url: &str, max_dim: u32, cx: &App) -> Option<Arc<RenderImage>> {
    let _ = self.tick.read(cx);
    {
      let cache = self.cache.borrow();
      match cache.small.get(url) {
        Some(Slot::Ready(image)) => return Some(image.clone()),
        Some(_) => return None,
        None => {},
      }
    }
    self.cache.borrow_mut().small.insert(url.to_string(), Slot::Loading);
    self.load(url.to_string(), max_dim, cx);
    None
  }

  fn large(&self, url: &str, size: u32, cx: &App) -> Option<Arc<RenderImage>> {
    let _ = self.tick.read(cx);
    let key = (url.to_string(), size);
    {
      let mut cache = self.cache.borrow_mut();
      if let Some(entry) = cache.large.get_mut(&key) {
        entry.used = Instant::now();
        return match &entry.slot {
          Slot::Ready(image) => Some(image.clone()),
          Slot::Loading | Slot::Failed => None,
        };
      }
      cache.large.insert(
        key,
        Entry {
          slot: Slot::Loading,
          bytes: 0,
          used: Instant::now(),
        },
      );
    }
    self.load(url.to_string(), size, cx);
    None
  }

  /// Fetches and decodes `url` at `max_dim`, stores it, then notifies the tick.
  fn load(&self, url: String, max_dim: u32, cx: &App) {
    let cache = self.cache.clone();
    let tick = self.tick.clone();
    let core = self.core.clone();
    cx.spawn(async move |cx| {
      let host = url.split('/').nth(2).unwrap_or("?").to_string();
      let image = match core.fetch(url.clone()).await {
        Ok(bytes) => {
          let len = bytes.len();
          let budget = (max_dim > SMALL_MAX).then(|| cache.borrow().animation_budget(LARGE_BUDGET));
          let decoded = cx
            .background_executor()
            .spawn(async move {
              match budget {
                Some(budget) => decode_with_budget(&bytes, max_dim, budget),
                None => still(&bytes, max_dim),
              }
            })
            .await;
          if decoded.is_none() {
            tracing::warn!("image decode failed: {host} ({len} bytes)");
          }
          decoded
        },
        Err(err) => {
          tracing::warn!("image fetch failed: {host}: {err}");
          None
        },
      };
      cx.update(|cx| {
        if max_dim <= SMALL_MAX {
          cache.borrow_mut().small.insert(url, image.map_or(Slot::Failed, Slot::Ready));
        } else {
          let dropped = cache.borrow_mut().store_large((url, max_dim), image, LARGE_BUDGET);
          for image in dropped {
            cx.drop_image(image, None);
          }
        }
        tick.update(cx, |_, cx| cx.notify());
      });
    })
    .detach();
  }
}

/// GPUI keeps a playback clock only for images with an element id. The enclosing row scopes repeated copies.
pub fn media(image: Arc<RenderImage>) -> Stateful<Img> {
  let id = image.id.0;
  img(image).id(("media", id))
}

/// Never request a link's target automatically. Chat provides the preview media separately from the page.
fn inline_sources(att: &Attachment) -> impl Iterator<Item = &str> {
  let thumb = att.thumb_url.as_deref();
  let original = (att.kind == AttachmentKind::Image
    && (att
      .mime
      .split(';')
      .next()
      .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("image/gif"))
      || att
        .name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("gif"))))
  .then_some(att.url.as_str());
  original.into_iter().chain(thumb.filter(move |url| Some(*url) != original))
}

fn thumb_size(logical: f32, scale: f32) -> u32 {
  let needed = (logical * scale).ceil().max(1.) as u32;
  needed.max(SMALL_MAX + 1)
}

/// The decoded size of the large class that covers `max_dim` pixels.
fn bucket(max_dim: u32) -> u32 {
  BUCKETS
    .iter()
    .copied()
    .find(|bucket| *bucket >= max_dim)
    .unwrap_or(BUCKETS[BUCKETS.len() - 1])
}

/// How many bytes an image's frames take, four per pixel.
fn decoded_bytes(image: &RenderImage) -> usize {
  (0..image.frame_count())
    .map(|frame| {
      let size = image.size(frame);
      (size.width.0 as usize) * (size.height.0 as usize) * 4
    })
    .sum()
}

/// Decode the viewer's image off the UI thread, independently of the space left in the thumbnail cache.
pub fn decode(bytes: &[u8], max_dim: u32) -> Option<Arc<RenderImage>> {
  decode_with_budget(bytes, max_dim, VIEWER_BUDGET)
}

fn decode_with_budget(bytes: &[u8], max_dim: u32, budget: usize) -> Option<Arc<RenderImage>> {
  let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
  let image = match reader.format()? {
    image::ImageFormat::Gif => animation::frames(GifDecoder::new(reader.into_inner()).ok()?, max_dim, budget)?,
    // A preview host can negotiate WebP for a GIF.
    image::ImageFormat::WebP => {
      let decoder = WebPDecoder::new(reader.into_inner()).ok()?;
      if decoder.has_animation() {
        animation::frames(decoder, max_dim, budget)?
      } else {
        image::Limits::default().reserve(decoder.total_bytes()).ok()?;
        single(image::DynamicImage::from_decoder(decoder).ok()?, max_dim)
      }
    },
    _ => single(reader.decode().ok()?, max_dim),
  };
  Some(Arc::new(image))
}

/// Avatars, emoji and composer chips only need one frame and may be kept for the entire session.
pub fn still(bytes: &[u8], max_dim: u32) -> Option<Arc<RenderImage>> {
  Some(Arc::new(single(image::load_from_memory(bytes).ok()?, max_dim)))
}

fn single(image: image::DynamicImage, max_dim: u32) -> RenderImage {
  let frame = image::Frame::new(pixels(image, max_dim));
  RenderImage::new(vec![frame])
}

fn pixels(mut image: image::DynamicImage, max_dim: u32) -> image::RgbaImage {
  if image.width() > max_dim || image.height() > max_dim {
    image = image.thumbnail(max_dim, max_dim);
  }
  bgra(image.into_rgba8())
}

fn bgra(mut rgba: image::RgbaImage) -> image::RgbaImage {
  for pixel in rgba.as_chunks_mut::<4>().0 {
    pixel.swap(0, 2);
  }
  rgba
}

#[cfg(test)]
mod tests {
  use super::{
    Attachment, AttachmentKind, Cache, Entry, Instant, Slot, bucket, decode, decode_with_budget, inline_sources,
  };

  #[test]
  fn four_visible_animations_share_space_without_evicting_each_other() {
    // Each animation fits a third of the cache, but four at full size would evict the first.
    let capacity = 1280 * 1024;
    let mut bytes = Vec::new();
    {
      let mut encoder = gif::Encoder::new(&mut bytes, 256, 128, &[255, 0, 0, 0, 255, 0]).unwrap();
      for color in [0, 1, 0] {
        let frame = gif::Frame::from_indexed_pixels(256, 128, vec![color; 256 * 128], None);
        encoder.write_frame(&frame).unwrap();
      }
    }
    let mut cache = Cache::default();
    let keys = ["one", "two", "three", "four"].map(|name| (name.to_owned(), 512));
    for key in &keys {
      cache.large.insert(
        key.clone(),
        Entry {
          slot: Slot::Loading,
          bytes: 0,
          used: Instant::now(),
        },
      );
    }
    for key in keys {
      let budget = cache.animation_budget(capacity);
      let image = decode_with_budget(&bytes, key.1, budget).unwrap();
      assert_eq!(image.frame_count(), 3);
      assert_eq!(cache.store_large(key, Some(image), capacity), []);
      // A tick redraws all four visible rows before the next download finishes.
      for entry in cache.large.values_mut() {
        entry.used = Instant::now();
      }
    }
    assert!(cache.large_bytes <= capacity);
    let full = decode(&bytes, 8192).unwrap();
    assert_eq!(full.size(0).width.0, 256);
    assert_eq!(full.frame_count(), 3);
  }

  #[test]
  fn animated_uploads_prefer_the_original_but_never_fetch_a_link_target() {
    let mut att = Attachment {
      kind: AttachmentKind::Image,
      name: "wave".into(),
      mime: "image/GIF; charset=binary".into(),
      url: "https://example.com/original".into(),
      thumb_url: Some("https://example.com/preview".into()),
      width: None,
      height: None,
    };
    let sources = |att: &Attachment| inline_sources(att).map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(sources(&att), ["https://example.com/original", "https://example.com/preview"]);
    att.kind = AttachmentKind::LinkPreview;
    assert_eq!(sources(&att), ["https://example.com/preview"]);
    att.kind = AttachmentKind::Image;
    att.mime = "image/png".into();
    assert_eq!(sources(&att), ["https://example.com/preview"]);
    att.mime.clear();
    att.name = "wave.GIF".into();
    att.thumb_url = Some(att.url.clone());
    assert_eq!(sources(&att), ["https://example.com/original"]);
  }

  #[test]
  fn buckets_cover_the_request_up_to_the_largest() {
    assert_eq!(bucket(257), 512);
    assert_eq!(bucket(840), 1024);
    assert_eq!(bucket(1024), 1024);
    assert_eq!(bucket(5000), 2048);
  }
}
