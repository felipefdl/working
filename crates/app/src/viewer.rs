//! In-app media viewer: a full-window modal for images (zoom, pan, context menu) and for files, which are
//! downloaded to the scratch folder and shown in an embedded web view (video, PDF, text) or as an info card.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gchat_core::{Attachment, AttachmentKind, Core};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_webview::WebView;

use crate::images::{self, Images};
use crate::menu::{self, MenuItem};
use crate::theme::{
  ACCENT, ACCENT_BG, BORDER, FONT_LG, FONT_MD, FONT_SM, FONT_XL, MUTED, PANEL, RADIUS_LG, ROW_HOVER, TEXT, WHITE, rgb,
};
use crate::ui::{Icon, icon};
use crate::webview;

/// Same height as the top bar, so the name sits beside the traffic lights.
const TOOLBAR_HEIGHT: f32 = crate::root::TOP_BAR_HEIGHT;
/// Decoded originals are bounded so a huge image stays within GPU texture limits.
const MAX_DIMENSION: u32 = 8192;
const ZOOM_STEP: f32 = 1.25;
/// Largest slice of a file answered to one range request.
const CHUNK: u64 = 4 * 1024 * 1024;

/// The window's viewer, reachable from any click handler.
pub struct ViewerHandle(pub Entity<Viewer>);

impl Global for ViewerHandle {}

/// Opens an attachment the way the user expects: images and files in the viewer, Meet links in the call window or
/// the browser, and what the viewer cannot show (`opens_in_app`) in the browser.
pub fn open_attachment(att: &Attachment, window: &mut Window, cx: &mut App) {
  if att.kind == AttachmentKind::Meet {
    crate::call::open(&att.url, cx);
  } else if opens_in_app(att) {
    let (att, viewer) = (att.clone(), cx.global::<ViewerHandle>().0.clone());
    viewer.update(cx, |viewer, cx| viewer.open(att, window, cx));
  } else {
    cx.open_url(&att.url);
  }
}

/// Whether a click on the attachment stays in the app: the viewer shows it, or its card when it has no preview. A
/// Meet link, a link without a picture, and a Drive file the viewer cannot show leave the app.
pub fn opens_in_app(att: &Attachment) -> bool {
  match att.kind {
    AttachmentKind::Meet => false,
    AttachmentKind::Drive => previews_drive(att),
    AttachmentKind::LinkPreview => att.thumb_url.is_some(),
    _ => true,
  }
}

/// The icon of a file's chip: the kind of file it is, as the viewer shows it, else by its type or its name's ending.
pub fn file_icon(att: &Attachment) -> Icon {
  let mime = att.mime.to_ascii_lowercase();
  let ext = extension(&att.name);
  let ext = ext.as_str();
  match classify(att) {
    Class::Image => Icon::FileImage,
    Class::Video => Icon::FilePlay,
    Class::Audio => Icon::FileMusic,
    Class::Document if mime == "text/csv" || ext == "csv" => Icon::FileSpreadsheet,
    Class::Document => Icon::FileText,
    Class::Other if mime.contains("spreadsheet") || mime.contains("excel") => Icon::FileSpreadsheet,
    Class::Other if matches!(ext, "xls" | "xlsx" | "ods" | "numbers") => Icon::FileSpreadsheet,
    Class::Other
      if mime.ends_with("google-apps.document")
        || mime.contains("wordprocessingml")
        || matches!(mime.as_str(), "application/msword" | "application/rtf" | "text/markdown")
        || matches!(ext, "doc" | "docx" | "odt" | "rtf" | "md" | "pages") =>
    {
      Icon::FileText
    },
    Class::Other
      if matches!(mime.as_str(), "application/zip" | "application/gzip" | "application/x-tar")
        || matches!(ext, "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar") =>
    {
      Icon::FileArchive
    },
    Class::Other => Icon::File,
  }
}

/// Whether the attachment is a sound: a recording or a song, by its type or its name's ending.
pub fn is_audio(att: &Attachment) -> bool {
  classify(att) == Class::Audio
}

/// Whether the attachment is a video (shown as a poster tile with a play button).
pub fn is_video(att: &Attachment) -> bool {
  classify(att) == Class::Video
}

/// Poster image of a video: the attachment's own thumbnail, else the thumbnail endpoint of the same upload.
pub fn poster_url(att: &Attachment) -> Option<String> {
  if att.thumb_url.is_some() {
    return att.thumb_url.clone();
  }
  att
    .url
    .contains("url_type=DOWNLOAD_URL")
    .then(|| format!("{}&sz=w1024", att.url.replace("url_type=DOWNLOAD_URL", "url_type=FIFE_URL")))
}

/// Context menu of an image: copy, save, open in the browser.
pub fn image_menu(core: &Core, att: &Attachment, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
  let (copy_core, copy_att) = (core.clone(), att.clone());
  let (save_core, save_att) = (core.clone(), att.clone());
  let url = att.url.clone();
  let items = vec![
    MenuItem::new(tr!("details.viewer.copy_image"), move |_, cx| {
      copy_image(&copy_core, &copy_att, cx)
    }),
    MenuItem::new(tr!("details.viewer.save_image"), move |_, cx| {
      save_attachment(&save_core, &save_att, cx)
    }),
    MenuItem::new(tr!("details.viewer.browser"), move |_, cx| cx.open_url(&url)),
  ];
  menu::show(at, items, window, cx);
}

/// Keep the file actions available beside the inline audio player, even for an unsupported codec.
pub fn audio_menu(core: &Core, att: &Attachment, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
  let (save_core, save_att) = (core.clone(), att.clone());
  let (system_core, system_att) = (core.clone(), att.clone());
  let url = att.url.clone();
  let items = vec![
    MenuItem::new(tr!("details.viewer.save_as"), move |_, cx| {
      save_attachment(&save_core, &save_att, cx)
    }),
    MenuItem::new(tr!("details.viewer.default_app"), move |_, cx| {
      crate::voice::stop(cx);
      open_in_system(&system_core, &system_att, cx);
    }),
    MenuItem::new(tr!("details.viewer.browser"), move |_, cx| cx.open_url(&url)),
  ];
  menu::show(at, items, window, cx);
}

// Shared actions.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
  Image,
  Video,
  Audio,
  /// Rendered by the web view as is (PDF, plain text).
  Document,
  Other,
}

fn extension(name: &str) -> String {
  name.rsplit_once('.').map_or_default(|(_, ext)| ext.to_ascii_lowercase())
}

fn classify(att: &Attachment) -> Class {
  let mime = att.mime.to_ascii_lowercase();
  let ext = extension(&att.name);
  if att.kind == AttachmentKind::Image || att.kind == AttachmentKind::LinkPreview || mime.starts_with("image/") {
    Class::Image
  } else if att.kind == AttachmentKind::Video
    || mime.starts_with("video/")
    // A recording can share its container with video (`voice.webm`, `audio/webm`): its type says which it is.
    || (!mime.starts_with("audio/") && matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "webm"))
  {
    Class::Video
  } else if mime.starts_with("audio/")
    || matches!(ext.as_str(), "mp3" | "m4a" | "wav" | "aac" | "ogg" | "oga" | "opus" | "flac")
  {
    Class::Audio
  } else if matches!(
    mime.as_str(),
    "application/pdf" | "text/plain" | "text/csv" | "application/json"
  ) || matches!(ext.as_str(), "pdf" | "txt" | "csv" | "json" | "log")
  {
    Class::Document
  } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp") {
    Class::Image
  } else {
    Class::Other
  }
}

/// Whether a Drive attachment opens in the viewer: a file kept in Drive of a kind the viewer shows. Docs, Sheets,
/// Slides, and Forms have no file to download, and the rest would only get a card, so both open in the browser.
fn previews_drive(att: &Attachment) -> bool {
  !att.mime.starts_with("application/vnd.google-apps") && classify(att) != Class::Other
}

/// Content type served to the web view, which the class decides, never the attachment alone: a document is a
/// PDF or plain text, so a file that calls itself HTML is shown as its text and runs nothing; a video keeps
/// its media type, else the one of its extension.
fn content_type(att: &Attachment, class: Class) -> String {
  let mime = att.mime.to_ascii_lowercase();
  let ext = extension(&att.name);
  if class == Class::Document {
    let text = matches!(mime.as_str(), "text/plain" | "text/csv" | "application/json");
    return if mime == "application/pdf" || (ext == "pdf" && !text) {
      "application/pdf"
    } else {
      "text/plain; charset=utf-8"
    }
    .to_string();
  }
  if mime.starts_with("video/") {
    return mime;
  }
  match ext.as_str() {
    "mp4" | "m4v" => "video/mp4",
    "mov" => "video/quicktime",
    "webm" => "video/webm",
    _ => "application/octet-stream",
  }
  .to_string()
}

/// Where the full-resolution image comes from: the download URL, or for a link preview its image.
fn image_sources(att: &Attachment) -> Vec<String> {
  let mut sources = Vec::with_capacity(2);
  if att.kind == AttachmentKind::LinkPreview {
    sources.extend(att.thumb_url.clone());
  } else {
    sources.push(att.url.clone());
    sources.extend(att.thumb_url.clone().filter(|thumb| *thumb != att.url));
  }
  sources
}

/// Bytes of the best image available: the original, else the thumbnail.
async fn fetch_image_bytes(core: &Core, att: &Attachment) -> Option<Arc<Vec<u8>>> {
  for url in image_sources(att) {
    match core.fetch(url).await {
      Ok(bytes) if image::guess_format(&bytes).is_ok() => return Some(bytes),
      Ok(_) => tracing::warn!("attachment is not an image: {}", att.name),
      Err(err) => tracing::warn!("attachment fetch failed: {err}"),
    }
  }
  None
}

/// Image data in a format other apps paste: PNG and JPEG as they are, anything else re-encoded as PNG.
fn clipboard_image(bytes: &[u8]) -> Option<Image> {
  match image::guess_format(bytes).ok()? {
    image::ImageFormat::Png => Some(Image::from_bytes(ImageFormat::Png, bytes.to_vec())),
    image::ImageFormat::Jpeg => Some(Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec())),
    _ => {
      let decoded = image::load_from_memory(bytes).ok()?;
      let mut out = std::io::Cursor::new(Vec::new());
      decoded.write_to(&mut out, image::ImageFormat::Png).ok()?;
      Some(Image::from_bytes(ImageFormat::Png, out.into_inner()))
    },
  }
}

pub fn copy_image(core: &Core, att: &Attachment, cx: &mut App) {
  let (core, att) = (core.clone(), att.clone());
  cx.spawn(async move |cx| {
    let Some(bytes) = fetch_image_bytes(&core, &att).await else {
      return;
    };
    let image = cx.background_executor().spawn(async move { clipboard_image(&bytes) }).await;
    if let Some(image) = image {
      cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
    }
  })
  .detach();
}

/// The attachment's own bytes: an image's best copy, else the file.
async fn attachment_bytes(core: &Core, att: &Attachment) -> Option<Arc<Vec<u8>>> {
  if classify(att) == Class::Image {
    return fetch_image_bytes(core, att).await;
  }
  core
    .fetch(att.url.clone())
    .await
    .map_err(|err| tracing::warn!("attachment fetch failed: {err}"))
    .ok()
}

/// Asks where to save with the native panel (named after the attachment), then writes the file.
pub fn save_attachment(core: &Core, att: &Attachment, cx: &mut App) {
  let downloads = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_default();
  let name = if att.name.is_empty() {
    tr!("details.viewer.attachment")
  } else {
    att.name.as_str()
  };
  let choice = cx.prompt_for_new_path(&downloads, Some(name));
  let (core, att) = (core.clone(), att.clone());
  cx.spawn(async move |cx| {
    let Ok(Ok(Some(path))) = choice.await else {
      return;
    };
    let Some(bytes) = attachment_bytes(&core, &att).await else {
      return;
    };
    let written = cx
      .background_executor()
      .spawn(async move { std::fs::write(&path, bytes.as_slice()) })
      .await;
    if let Err(err) = written {
      tracing::warn!("saving the attachment failed: {err}");
    }
  })
  .detach();
}

/// Opens the attachment in the app the system opens its kind of file with, such as Preview for a PDF on macOS.
pub fn open_in_system(core: &Core, att: &Attachment, cx: &mut App) {
  let (core, att) = (core.clone(), att.clone());
  cx.spawn(async move |cx| {
    let Some(bytes) = attachment_bytes(&core, &att).await else {
      return;
    };
    let written = cx.background_executor().spawn(async move { system_file(&att, &bytes) }).await;
    match written {
      Ok(path) => cx.update(|cx| cx.open_with_system(&path)),
      Err(err) => tracing::warn!("writing the attachment for another app failed: {err}"),
    }
  })
  .detach();
}

/// A copy of the attachment under its own name, for another app to open. It has a folder of its own in the scratch
/// folder, so the viewer closing never deletes it under that app; the app empties the scratch folder when it starts.
fn system_file(att: &Attachment, bytes: &[u8]) -> std::io::Result<PathBuf> {
  let mut hasher = DefaultHasher::new();
  att.url.hash(&mut hasher);
  let name: String = att
    .name
    .chars()
    .map(|c| {
      if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
        '_'
      } else {
        c
      }
    })
    .collect();
  let name = if name.trim_matches(['.', ' ']).is_empty() {
    "attachment"
  } else {
    name.as_str()
  };
  let path = gchat_core::scratch_dir()
    .join("open")
    .join(format!("{:016x}", hasher.finish()))
    .join(name);
  gchat_core::write_private(&path, bytes)?;
  Ok(path)
}

fn human_size(bytes: u64) -> String {
  const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
  let mut value = bytes as f64;
  let mut unit = 0;
  while value >= 1024. && unit + 1 < UNITS.len() {
    value /= 1024.;
    unit += 1;
  }
  if unit == 0 {
    format!("{bytes} B")
  } else {
    let size = gchat_core::language::tenths((value * 10.).round_ties_even() as u64);
    format!("{size} {}", UNITS[unit])
  }
}

// Files in the web view.

fn temp_file(att: &Attachment, bytes: &[u8]) -> std::io::Result<PathBuf> {
  let mut hasher = DefaultHasher::new();
  att.url.hash(&mut hasher);
  let name: String = att
    .name
    .chars()
    .map(|c| {
      if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
        c
      } else {
        '_'
      }
    })
    .collect();
  let path = gchat_core::scratch_dir().join(format!("{:016x}-{name}", hasher.finish()));
  if std::fs::metadata(&path).ok().map(|meta| meta.len()) != Some(bytes.len() as u64) {
    gchat_core::write_private(&path, bytes)?;
  }
  Ok(path)
}

const VIDEO_PAGE: &str = concat!(
  "<!doctype html><meta charset=utf-8><style>html,body{margin:0;height:100%;background:#000;overflow:hidden}",
  "video{width:100%;height:100%;object-fit:contain;background:#000;outline:none}</style>",
  "<video controls autoplay playsinline src=\"/media\"></video>"
);

fn parse_range(header: &str, len: u64) -> Option<(u64, u64)> {
  let (from, to) = header.strip_prefix("bytes=")?.split_once('-')?;
  let (start, end) = if from.is_empty() {
    (len.saturating_sub(to.parse().ok()?), len.checked_sub(1)?)
  } else {
    (
      from.parse().ok()?,
      if to.is_empty() {
        len.checked_sub(1)?
      } else {
        to.parse().ok()?
      },
    )
  };
  if start >= len || end < start {
    return None;
  }
  Some((start, end.min(len - 1).min(start + CHUNK - 1)))
}

fn read_range(path: &Path, start: u64, end: u64) -> std::io::Result<Vec<u8>> {
  let mut file = std::fs::File::open(path)?;
  file.seek(SeekFrom::Start(start))?;
  let mut out = Vec::with_capacity((end - start + 1) as usize);
  file.take(end - start + 1).read_to_end(&mut out)?;
  Ok(out)
}

/// Serves the page and the file (with byte ranges, which video seeking needs) under `media://localhost/`.
fn serve(
  path: PathBuf,
  len: u64,
  content_type: String,
  page: Option<&'static str>,
) -> impl Fn(wry::WebViewId, wry::http::Request<Vec<u8>>) -> wry::http::Response<Cow<'static, [u8]>> + 'static {
  move |_, request| {
    let response = wry::http::Response::builder();
    match request.uri().path() {
      "/index.html" if page.is_some() => response
        .header("Content-Type", "text/html; charset=utf-8")
        .body(Cow::Borrowed(page.unwrap_or_default().as_bytes())),
      "/media" => {
        let range = request
          .headers()
          .get("range")
          .and_then(|value| value.to_str().ok())
          .and_then(|value| parse_range(value, len));
        let (status, start, end) = match range {
          Some((start, end)) => (206, start, end),
          None => (200, 0, len.saturating_sub(1)),
        };
        let body = if len == 0 {
          Ok(Vec::new())
        } else {
          read_range(&path, start, end)
        };
        match body {
          Ok(body) => {
            let response = response
              .status(status)
              .header("Content-Type", content_type.as_str())
              .header("X-Content-Type-Options", "nosniff")
              .header("Accept-Ranges", "bytes");
            let response = if status == 206 {
              response.header("Content-Range", format!("bytes {start}-{end}/{len}"))
            } else {
              response
            };
            response.body(Cow::Owned(body))
          },
          Err(_) => response.status(500).body(Cow::Borrowed(&[][..])),
        }
      },
      _ => response.status(404).body(Cow::Borrowed(&[][..])),
    }
    .unwrap_or_else(|_| wry::http::Response::new(Cow::Borrowed(&[][..])))
  }
}

// State.

struct ImageView {
  /// The window's pixels per point when the image opened, which its stand-in stays decoded for.
  scale_factor: f32,
  full: Option<Arc<RenderImage>>,
  loading: bool,
  /// Natural size in logical pixels; filled from the attachment, else from the first decoded image.
  natural: Option<(f32, f32)>,
  /// Display scale where 1.0 is natural size; None fits the window.
  scale: Option<f32>,
  /// Offset of the image center from the viewport center.
  pan: (f32, f32),
  /// Pointer and pan at the start of a drag.
  drag: Option<((f32, f32), (f32, f32))>,
}

enum FileState {
  Loading,
  Failed(String),
  /// Cannot be previewed.
  Info {
    len: u64,
  },
  /// `web` is empty until the webview is built.
  Preview {
    web: Option<Entity<WebView>>,
    _escape: Task<()>,
  },
}

enum Body {
  Image(ImageView),
  File(FileState),
}

struct Open {
  att: Attachment,
  generation: u64,
  body: Body,
  temp: Option<PathBuf>,
}

pub struct Viewer {
  core: Core,
  images: Images,
  state: Option<Open>,
  generation: u64,
  focus: FocusHandle,
  previous_focus: Option<FocusHandle>,
  /// The translation key of the toolbar button under the pointer.
  hint: Option<&'static str>,
}

fn fit_scale(natural: (f32, f32), viewport: (f32, f32)) -> f32 {
  (viewport.0 / natural.0).min(viewport.1 / natural.1).min(1.0)
}

/// The picture the conversation draws for the attachment, shown until the original is there.
fn stand_in(images: &Images, att: &Attachment, scale_factor: f32, cx: &App) -> Option<Arc<RenderImage>> {
  images.attachment(att, crate::message::THUMB_MAX, scale_factor, cx)
}

/// Whether the stand-in is already the whole animation at its own size, so the original has nothing to add.
fn plays_in_full(image: &RenderImage, att: &Attachment) -> bool {
  let (Some(width), Some(height)) = (att.width, att.height) else {
    return false;
  };
  let size = image.size(0);
  image.frame_count() > 1
    && i64::from(size.width.0) >= i64::from(width)
    && i64::from(size.height.0) >= i64::from(height)
}

/// The image to show: the original, unless it is a still (the poster, when the original did not load) and the
/// stand-in plays.
fn best_image(full: Option<Arc<RenderImage>>, stand_in: Option<Arc<RenderImage>>) -> Option<Arc<RenderImage>> {
  match (full, stand_in) {
    (Some(full), Some(stand_in)) if full.frame_count() == 1 && stand_in.frame_count() > 1 => Some(stand_in),
    (full, stand_in) => full.or(stand_in),
  }
}

impl Viewer {
  pub fn new(core: Core, images: Images, cx: &mut Context<Self>) -> Self {
    Self {
      core,
      images,
      state: None,
      generation: 0,
      focus: cx.focus_handle(),
      previous_focus: None,
      hint: None,
    }
  }

  pub const fn is_open(&self) -> bool {
    self.state.is_some()
  }

  pub fn open(&mut self, att: Attachment, window: &mut Window, cx: &mut Context<Self>) {
    if is_video(&att) {
      crate::voice::stop(cx);
    }
    if self.state.is_none() {
      self.previous_focus = window.focused(cx);
    }
    self.drop_state(window, cx);
    self.generation += 1;
    let generation = self.generation;
    window.focus(&self.focus, cx);
    if classify(&att) == Class::Image {
      self.open_image(att, generation, window, cx);
    } else {
      self.open_file(att, generation, window, cx);
    }
    cx.notify();
  }

  pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.state.is_none() {
      return;
    }
    self.drop_state(window, cx);
    if let Some(handle) = self.previous_focus.take() {
      window.focus(&handle, cx);
    }
    cx.notify();
  }

  /// Drops the open item, stopping any playback first, takes its full-size image out of the windows' sprite atlases,
  /// and deletes its temp file in the background.
  fn drop_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.hint = None;
    let Some(open) = self.state.take() else {
      return;
    };
    match &open.body {
      Body::Image(ImageView { full: Some(full), .. }) => cx.drop_image(full.clone(), Some(window)),
      Body::File(FileState::Preview { web: Some(web), .. }) => {
        let raw = web.read(cx).raw();
        raw
          .evaluate_script(
            "document.querySelectorAll('video').forEach(function(m){m.pause();m.removeAttribute('src');m.load();});",
          )
          .ok();
        raw.load_url("about:blank").ok();
      },
      _ => {},
    }
    if let Some(path) = open.temp {
      cx.background_executor()
        .spawn(async move { std::fs::remove_file(path).ok() })
        .detach();
    }
  }

  fn open_image(&mut self, att: Attachment, generation: u64, window: &mut Window, cx: &mut Context<Self>) {
    let scale_factor = window.scale_factor();
    let natural = match (att.width, att.height) {
      (Some(w), Some(h)) => Some((w as f32 / scale_factor, h as f32 / scale_factor)),
      _ => None,
    };
    let complete = stand_in(&self.images, &att, scale_factor, cx).is_some_and(|image| plays_in_full(&image, &att));
    let view = ImageView {
      scale_factor,
      full: None,
      loading: !complete,
      natural,
      scale: None,
      pan: (0., 0.),
      drag: None,
    };
    self.state = Some(Open {
      att: att.clone(),
      generation,
      body: Body::Image(view),
      temp: None,
    });
    if complete {
      return;
    }
    let core = self.core.clone();
    cx.spawn_in(window, async move |this, cx| {
      let mut original = None;
      for url in image_sources(&att) {
        let Ok(bytes) = core.fetch(url).await else {
          continue;
        };
        original = cx
          .background_executor()
          .spawn(async move { images::decode(&bytes, MAX_DIMENSION) })
          .await;
        if original.is_some() {
          break;
        }
      }
      cx.update(|window, cx| this.update(cx, |this, cx| this.original_ready(generation, original, window, cx)))
        .ok();
    })
    .detach();
  }

  fn original_ready(
    &mut self,
    generation: u64,
    image: Option<Arc<RenderImage>>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Some(Open {
      att,
      generation: current,
      body: Body::Image(view),
      ..
    }) = &mut self.state
    else {
      return;
    };
    if *current != generation {
      return;
    }
    // Drive did not give the file (no access, or a page in its place): its own page says why.
    if image.is_none() && att.kind == AttachmentKind::Drive {
      cx.open_url(&att.url);
      self.close(window, cx);
      return;
    }
    view.loading = false;
    if let Some(old) = std::mem::replace(&mut view.full, image) {
      cx.drop_image(old, Some(window));
    }
    cx.notify();
  }

  fn open_file(&mut self, att: Attachment, generation: u64, window: &mut Window, cx: &mut Context<Self>) {
    self.state = Some(Open {
      att: att.clone(),
      generation,
      body: Body::File(FileState::Loading),
      temp: None,
    });
    let core = self.core.clone();
    let background = cx.background_executor().clone();
    cx.spawn_in(window, async move |this, cx| {
      let downloaded = match core.fetch(att.url.clone()).await.map_err(|err| err.to_string()) {
        Ok(bytes) => {
          let att = att.clone();
          background
            .spawn(async move {
              temp_file(&att, &bytes)
                .map(|path| (path, bytes.len() as u64))
                .map_err(|err| err.to_string())
            })
            .await
        },
        Err(err) => Err(err),
      };
      cx.update(|window, cx| this.update(cx, |this, cx| this.file_ready(generation, downloaded, window, cx)))
        .ok();
    })
    .detach();
  }

  fn file_ready(
    &mut self,
    generation: u64,
    downloaded: Result<(PathBuf, u64), String>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    let Some(open) = &mut self.state else { return };
    if open.generation != generation {
      return;
    }
    // Drive did not give the file (no access, too large to scan, or a page in its place): its own page says why.
    if downloaded.is_err() && open.att.kind == AttachmentKind::Drive {
      cx.open_url(&open.att.url);
      self.close(window, cx);
      return;
    }
    let state = match downloaded {
      Err(err) => FileState::Failed(err),
      Ok((path, len)) => {
        open.temp = Some(path.clone());
        match classify(&open.att) {
          Class::Other | Class::Audio => FileState::Info { len },
          class => self.preview(&path, len, class, window, cx),
        }
      },
    };
    if let Some(Open { body, .. }) = &mut self.state {
      *body = Body::File(state);
    }
    cx.notify();
  }

  /// Starts building the preview's webview; the state stays a preview without one until it is there, or becomes
  /// `Info` when it cannot be built.
  fn preview(&self, path: &Path, len: u64, class: Class, window: &Window, cx: &mut Context<Self>) -> FileState {
    let Some(open) = &self.state else {
      return FileState::Info { len };
    };
    let generation = open.generation;
    let page = (class == Class::Video).then_some(VIDEO_PAGE);
    let url = if page.is_some() {
      "media://localhost/index.html"
    } else {
      "media://localhost/media"
    };
    let (escape_tx, escape_rx) = flume::unbounded::<()>();
    let serve = serve(path.to_path_buf(), len, content_type(&open.att, class), page);
    webview::build(
      move |builder| {
        builder
          .with_autoplay(true)
          .with_background_color((0, 0, 0, 255))
          .with_custom_protocol("media".into(), serve)
          .with_ipc_handler(move |_| {
            let _ = escape_tx.send(());
          })
          .with_initialization_script(
            "window.addEventListener('keydown',function(e){if(e.key==='Escape'){window.ipc.postMessage('close');}},true);",
          )
          .with_url(url)
      },
      window,
      cx,
      move |this, web, _, cx| this.preview_ready(generation, len, web, cx),
    );
    let escape = cx.spawn_in(window, async move |this, cx| {
      while escape_rx.recv_async().await.is_ok() {
        cx.update(|window, cx| this.update(cx, |this, cx| this.close(window, cx))).ok();
      }
    });
    FileState::Preview { web: None, _escape: escape }
  }

  fn preview_ready(&mut self, generation: u64, len: u64, web: wry::Result<WebView>, cx: &mut Context<Self>) {
    let Some(Open {
      generation: current,
      body: Body::File(state @ FileState::Preview { web: None, .. }),
      ..
    }) = &mut self.state
    else {
      return;
    };
    if *current != generation {
      return;
    }
    match web {
      Ok(web) => {
        web.set_theme(wry::Theme::Dark).ok();
        if let FileState::Preview { web: slot, .. } = state {
          *slot = Some(cx.new(|_| web));
        }
      },
      Err(err) => {
        tracing::warn!("web view preview failed: {err}");
        *state = FileState::Info { len };
      },
    }
    cx.notify();
  }

  // Zoom.

  fn viewport(window: &Window) -> (f32, f32) {
    let size = window.viewport_size();
    (f32::from(size.width), f32::from(size.height) - TOOLBAR_HEIGHT)
  }

  /// Offset of `position` from the viewport center.
  fn pivot(position: Point<Pixels>, viewport: (f32, f32)) -> (f32, f32) {
    (
      f32::from(position.x) - viewport.0 / 2.,
      f32::from(position.y) - TOOLBAR_HEIGHT - viewport.1 / 2.,
    )
  }

  const fn image_view(&mut self) -> Option<&mut ImageView> {
    match &mut self.state {
      Some(Open { body: Body::Image(view), .. }) => Some(view),
      _ => None,
    }
  }

  /// Sets the display scale, keeping the image point under `pivot` (relative to the viewport center) in place.
  fn zoom_to(&mut self, target: f32, pivot: (f32, f32), window: &Window, cx: &mut Context<Self>) {
    let viewport = Self::viewport(window);
    let Some(view) = self.image_view() else {
      return;
    };
    let Some(natural) = view.natural else { return };
    let fit = fit_scale(natural, viewport);
    let old = view.scale.unwrap_or(fit);
    let new = target.clamp(fit, (fit * 16.).max(8.));
    if new <= fit * 1.001 {
      view.scale = None;
      view.pan = (0., 0.);
    } else {
      let ratio = new / old;
      view.pan = (
        (pivot.0 - view.pan.0).mul_add(-ratio, pivot.0),
        (pivot.1 - view.pan.1).mul_add(-ratio, pivot.1),
      );
      view.scale = Some(new);
      clamp_pan(view, natural, viewport);
    }
    cx.notify();
  }

  fn zoom_by(&mut self, factor: f32, pivot: (f32, f32), window: &Window, cx: &mut Context<Self>) {
    let viewport = Self::viewport(window);
    let Some(view) = self.image_view() else {
      return;
    };
    let Some(natural) = view.natural else { return };
    let current = view.scale.unwrap_or(fit_scale(natural, viewport));
    self.zoom_to(current * factor, pivot, window, cx);
  }

  fn zoom_fit(&mut self, cx: &mut Context<Self>) {
    if let Some(view) = self.image_view() {
      view.scale = None;
      view.pan = (0., 0.);
      cx.notify();
    }
  }

  fn toggle_zoom(&mut self, pivot: (f32, f32), window: &Window, cx: &mut Context<Self>) {
    let viewport = Self::viewport(window);
    let Some(view) = self.image_view() else {
      return;
    };
    let Some(natural) = view.natural else { return };
    if view.scale.is_some() {
      self.zoom_fit(cx);
    } else {
      let fit = fit_scale(natural, viewport);
      self.zoom_to(if fit < 0.999 { 1.0 } else { 2.0 }, pivot, window, cx);
    }
  }

  fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    let modifiers = event.keystroke.modifiers;
    if modifiers.platform || modifiers.control || modifiers.alt {
      return;
    }
    match event.keystroke.key.as_str() {
      "escape" => self.close(window, cx),
      "+" | "=" => self.zoom_by(ZOOM_STEP, (0., 0.), window, cx),
      "-" => self.zoom_by(1. / ZOOM_STEP, (0., 0.), window, cx),
      "0" => self.zoom_fit(cx),
      "1" => self.zoom_to(1.0, (0., 0.), window, cx),
      _ => return,
    }
    cx.stop_propagation();
  }

  fn on_wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
    if self.image_view().is_none() {
      return;
    }
    let dy = f32::from(event.delta.pixel_delta(px(18.)).y);
    let pivot = Self::pivot(event.position, Self::viewport(window));
    self.zoom_by((dy * 0.004).exp(), pivot, window, cx);
    cx.stop_propagation();
  }

  fn on_pinch(&mut self, event: &PinchEvent, window: &mut Window, cx: &mut Context<Self>) {
    if self.image_view().is_none() {
      return;
    }
    let pivot = Self::pivot(event.position, Self::viewport(window));
    self.zoom_by((1. + event.delta).max(0.1), pivot, window, cx);
    cx.stop_propagation();
  }

  fn on_drag(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
    let viewport = Self::viewport(window);
    let Some(view) = self.image_view() else {
      return;
    };
    let Some((start, start_pan)) = view.drag else {
      return;
    };
    if event.pressed_button != Some(MouseButton::Left) {
      view.drag = None;
      return;
    }
    let Some(natural) = view.natural else { return };
    view.pan = (
      start_pan.0 + f32::from(event.position.x) - start.0,
      start_pan.1 + f32::from(event.position.y) - start.1,
    );
    clamp_pan(view, natural, viewport);
    cx.notify();
  }

  // Rendering.

  /// Shows the hint for `key` while the pointer is on `button`. A tooltip would open under the bar, where a file's
  /// web view draws over everything the window paints.
  fn named(button: Stateful<Div>, key: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
    button.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
      if *hovered {
        this.hint = Some(key);
      } else if this.hint == Some(key) {
        this.hint = None;
      }
      cx.notify();
    }))
  }

  fn button(id: &'static str, glyph: Icon, key: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
    let button = div()
      .id(id)
      .size(px(36.))
      .flex()
      .items_center()
      .justify_center()
      .rounded_full()
      .cursor_pointer()
      .hover(|s| s.bg(rgba(0xffffff1f)))
      .child(icon(glyph, 18., WHITE));
    Self::named(button, key, cx)
  }

  fn toolbar(&self, zoom_percent: Option<u32>, cx: &mut Context<Self>) -> Div {
    let Some(open) = &self.state else {
      return div();
    };
    let name = if open.att.name.is_empty() {
      open.att.url.clone()
    } else {
      open.att.name.clone()
    };
    let is_image = matches!(open.body, Body::Image(_));
    let (core, att) = (self.core.clone(), open.att.clone());
    let (copy_core, copy_att) = (core.clone(), att.clone());
    let (system_core, system_att) = (core.clone(), att.clone());
    // A link's picture is no file of its own to hand to another app.
    let has_file = att.kind != AttachmentKind::LinkPreview;
    let url = att.url.clone();

    h_flex()
      .h(px(TOOLBAR_HEIGHT))
      .w_full()
      .flex_shrink_0()
      .pl(px(80.))
      .pr_4()
      .bg(gpui_kit::rgb(0x0b0b0c))
      .gap_1()
      .items_center()
      .text_color(gpui_kit::rgb(0xffffff))
      .child(
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_size(FONT_LG)
          .font_weight(FontWeight::MEDIUM)
          .child(name),
      )
      .children(self.hint.map(|key| {
        div()
          .flex_shrink_0()
          .px_2()
          .text_size(FONT_SM)
          .text_color(rgba(0xffffffb3))
          .child(tr!(key))
      }))
      .when_some(zoom_percent, |bar, percent| {
        let actual = div()
          .id("zoom-100")
          .h(px(36.))
          .px_2()
          .flex()
          .items_center()
          .rounded_full()
          .cursor_pointer()
          .text_size(FONT_SM)
          .hover(|s| s.bg(rgba(0xffffff1f)))
          .on_click(cx.listener(|this, _, window, cx| this.zoom_to(1.0, (0., 0.), window, cx)))
          .child(format!("{percent}%"));
        bar
          .child(
            Self::button("zoom-out", Icon::ZoomOut, "details.viewer.zoom_out", cx)
              .on_click(cx.listener(|this, _, window, cx| this.zoom_by(1. / ZOOM_STEP, (0., 0.), window, cx))),
          )
          .child(Self::named(actual, "details.viewer.actual_size", cx))
          .child(
            Self::button("zoom-in", Icon::ZoomIn, "details.viewer.zoom_in", cx)
              .on_click(cx.listener(|this, _, window, cx| this.zoom_by(ZOOM_STEP, (0., 0.), window, cx))),
          )
          .child(
            Self::button("zoom-fit", Icon::Fit, "details.viewer.fit", cx)
              .on_click(cx.listener(|this, _, _, cx| this.zoom_fit(cx))),
          )
          .child(div().w(px(1.)).h(px(20.)).mx_2().bg(rgba(0xffffff33)))
      })
      .when(is_image, |bar| {
        bar.child(
          Self::button("copy", Icon::Copy, "details.viewer.copy_hint", cx)
            .on_click(move |_, _, cx| copy_image(&copy_core, &copy_att, cx)),
        )
      })
      .child(
        Self::button("download", Icon::Download, "details.viewer.save_hint", cx)
          .on_click(move |_, _, cx| save_attachment(&core, &att, cx)),
      )
      .when(has_file, |bar| {
        bar.child(
          Self::button("system", Icon::AppWindow, "details.viewer.default_hint", cx)
            .on_click(move |_, _, cx| open_in_system(&system_core, &system_att, cx)),
        )
      })
      .child(
        Self::button("browser", Icon::ExternalLink, "details.viewer.browser_hint", cx)
          .on_click(move |_, _, cx| cx.open_url(&url)),
      )
      .child(
        Self::button("close", Icon::X, "common.close", cx)
          .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
      )
  }

  fn render_image(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (Option<u32>, AnyElement) {
    let viewport = Self::viewport(window);
    let scale_factor = window.scale_factor();
    let Some(Open { att, body: Body::Image(view), .. }) = &mut self.state else {
      return (None, div().into_any_element());
    };
    let image = best_image(view.full.clone(), stand_in(&self.images, att, view.scale_factor, cx));
    if view.natural.is_none()
      && let Some(image) = &image
    {
      let size = image.size(0);
      view.natural = Some((size.width.0 as f32 / scale_factor, size.height.0 as f32 / scale_factor));
    }
    let message = |text: &'static str| {
      div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgba(0xffffffb3))
        .child(text)
        .into_any_element()
    };
    let (Some(image), Some(natural)) = (image, view.natural) else {
      let text = if view.loading {
        tr!("common.loading")
      } else {
        tr!("details.viewer.image_failed")
      };
      return (None, self.viewport_frame(message(text), cx));
    };

    let fit = fit_scale(natural, viewport);
    let scale = view.scale.unwrap_or(fit);
    let (width, height) = (natural.0 * scale, natural.1 * scale);
    let left = viewport.0 / 2. - width / 2. + view.pan.0;
    let top = viewport.1 / 2. - height / 2. + view.pan.1;
    let loading = view.loading && view.full.is_none();
    let (core, att) = (self.core.clone(), att.clone());

    let picture = div()
      .id("viewer-image")
      .absolute()
      .left(px(left))
      .top(px(top))
      .w(px(width))
      .h(px(height))
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
          cx.stop_propagation();
          if event.click_count == 2 {
            let pivot = Self::pivot(event.position, Self::viewport(window));
            this.toggle_zoom(pivot, window, cx);
          } else if let Some(view) = this.image_view() {
            view.drag = Some(((f32::from(event.position.x), f32::from(event.position.y)), view.pan));
          }
        }),
      )
      .on_mouse_down(MouseButton::Right, move |event, window, cx| {
        cx.stop_propagation();
        image_menu(&core, &att, event.position, window, cx);
      })
      .child(images::media(image).size_full().object_fit(ObjectFit::Fill));

    let mut frame = div().size_full().relative().child(picture);
    if loading {
      frame = frame.child(
        div().absolute().bottom(px(16.)).w_full().flex().justify_center().child(
          div()
            .px_3()
            .py_1()
            .rounded_full()
            .bg(rgba(0x000000a6))
            .text_size(FONT_SM)
            .text_color(rgba(0xffffffcc))
            .child(tr!("details.viewer.full_resolution")),
        ),
      );
    }
    (
      Some((scale * 100.).round() as u32),
      self.viewport_frame(frame.into_any_element(), cx),
    )
  }

  /// The area under the toolbar. A click on empty backdrop closes the viewer; a drag pans a zoomed image.
  fn viewport_frame(&self, content: AnyElement, cx: &mut Context<Self>) -> AnyElement {
    div()
      .flex_1()
      .min_h_0()
      .w_full()
      .relative()
      .overflow_hidden()
      .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close(window, cx)))
      .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.on_drag(event, window, cx)))
      .on_mouse_up(
        MouseButton::Left,
        cx.listener(|this, _, _, _| {
          if let Some(view) = this.image_view() {
            view.drag = None;
          }
        }),
      )
      .child(content)
      .into_any_element()
  }

  fn pill(id: &'static str, label: &'static str, primary: bool) -> Stateful<Div> {
    div()
      .id(id)
      .h(px(34.))
      .px_4()
      .flex()
      .items_center()
      .rounded_full()
      .border_1()
      .border_color(rgb(if primary { ACCENT } else { BORDER }))
      .when(primary, |d| d.bg(rgb(ACCENT_BG)))
      .text_size(FONT_MD)
      .text_color(rgb(TEXT))
      .cursor_pointer()
      .hover(|s| s.bg(rgb(ROW_HOVER)))
      .child(label)
  }

  fn render_file(&mut self, cx: &mut Context<Self>) -> AnyElement {
    let Some(Open { att, body: Body::File(state), .. }) = &self.state else {
      return div().into_any_element();
    };
    let centered = |child: AnyElement| div().size_full().flex().items_center().justify_center().child(child);
    let title = if att.name.is_empty() {
      att.url.clone()
    } else {
      att.name.clone()
    };
    let (core, att) = (self.core.clone(), att.clone());
    let url = att.url.clone();

    let card = |detail: String, with_save: bool| {
      let (core, att, url) = (core.clone(), att.clone(), url.clone());
      v_flex()
        .w(px(400.))
        .p_6()
        .gap_3()
        .items_center()
        .rounded(RADIUS_LG)
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(TEXT))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(file_icon(&att), 40., MUTED))
        .child(
          div()
            .max_w_full()
            .text_size(FONT_XL)
            .font_weight(FontWeight::SEMIBOLD)
            .text_center()
            .child(title.clone()),
        )
        .child(div().text_size(FONT_SM).text_color(rgb(MUTED)).text_center().child(detail))
        .child(
          h_flex()
            .gap_2()
            .pt_2()
            .when(with_save, |row| {
              row.child(
                Self::pill("save-as", tr!("details.viewer.save_as"), true)
                  .on_click(move |_, _, cx| save_attachment(&core, &att, cx)),
              )
            })
            .child(
              Self::pill("open-browser", tr!("details.viewer.browser"), !with_save)
                .on_click(move |_, _, cx| cx.open_url(&url)),
            ),
        )
        .into_any_element()
    };

    let content = match state {
      FileState::Loading => centered(
        div()
          .text_color(rgba(0xffffffb3))
          .text_size(FONT_LG)
          .child(tr!("details.viewer.downloading", title = title))
          .into_any_element(),
      )
      .into_any_element(),
      FileState::Failed(err) => {
        centered(card(tr!("details.viewer.download_failed", error = err), false)).into_any_element()
      },
      FileState::Info { len } => {
        let mime = if att.mime.is_empty() {
          tr!("details.viewer.unknown_type")
        } else {
          att.mime.as_str()
        };
        let detail = tr!("details.viewer.no_preview", mime = mime, size = human_size(*len));
        centered(card(detail, true)).into_any_element()
      },
      FileState::Preview { web, .. } => div().size_full().children(web.clone()).into_any_element(),
    };
    let backdrop_close = !matches!(state, FileState::Preview { .. });
    div()
      .flex_1()
      .min_h_0()
      .w_full()
      .relative()
      .overflow_hidden()
      .when(backdrop_close, |d| {
        d.on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close(window, cx)))
      })
      .child(content)
      .into_any_element()
  }
}

fn clamp_pan(view: &mut ImageView, natural: (f32, f32), viewport: (f32, f32)) {
  let scale = view.scale.unwrap_or_else(|| fit_scale(natural, viewport));
  let max_x = (natural.0.mul_add(scale, -viewport.0) / 2.).max(0.);
  let max_y = (natural.1.mul_add(scale, -viewport.1) / 2.).max(0.);
  view.pan = (view.pan.0.clamp(-max_x, max_x), view.pan.1.clamp(-max_y, max_y));
}

impl Render for Viewer {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let Some(open) = &self.state else {
      return div().into_any_element();
    };
    let (zoom_percent, body) = match open.body {
      Body::Image(_) => self.render_image(window, cx),
      Body::File(_) => (None, self.render_file(cx)),
    };
    let toolbar = self.toolbar(zoom_percent, cx);

    let surface = div()
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .bg(rgba(0x000000e6))
      .occlude()
      .key_context("Viewer")
      .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
      .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| this.on_wheel(event, window, cx)))
      .on_pinch(cx.listener(|this, event: &PinchEvent, window, cx| this.on_pinch(event, window, cx)))
      .child(v_flex().size_full().child(toolbar).child(body))
      .focus_trap("viewer-trap", &self.focus);
    crate::ui::appear("viewer-in", surface).into_any_element()
  }
}

#[cfg(test)]
mod tests {
  use super::{
    Class, best_image, classify, content_type, extension, human_size, parse_range, plays_in_full, poster_url,
  };
  use gchat_core::{Attachment, AttachmentKind};
  use gpui_kit::RenderImage;
  use std::sync::Arc;

  fn att(kind: AttachmentKind, name: &str, mime: &str) -> Attachment {
    Attachment {
      kind,
      name: name.into(),
      mime: mime.into(),
      url: "https://chat.google.com/api/get_attachment_url?url_type=DOWNLOAD_URL&x=1".into(),
      thumb_url: None,
      width: None,
      height: None,
    }
  }

  #[test]
  fn human_size_steps() {
    assert_eq!(human_size(512), "512 B");
    assert_eq!(human_size(1536), "1.5 KB");
    assert_eq!(human_size(1280), "1.2 KB");
    assert_eq!(human_size(1792), "1.8 KB");
    assert_eq!(human_size(1024 * 1024), "1.0 MB");
  }

  #[test]
  fn classify_from_kind_mime_and_extension() {
    assert_eq!(classify(&att(AttachmentKind::Image, "x.bin", "")), Class::Image);
    assert_eq!(classify(&att(AttachmentKind::File, "clip.mp4", "")), Class::Video);
    assert_eq!(classify(&att(AttachmentKind::File, "song.mp3", "audio/mpeg")), Class::Audio);
    assert_eq!(classify(&att(AttachmentKind::File, "Voice.M4A", "")), Class::Audio);
    assert_eq!(
      classify(&att(AttachmentKind::File, "Voice.m4a", "application/octet-stream")),
      Class::Audio
    );
    assert_eq!(classify(&att(AttachmentKind::File, "recording", "Audio/MP4")), Class::Audio);
    // A container that holds either: the type decides, and without one it is a video.
    assert_eq!(classify(&att(AttachmentKind::File, "voice.webm", "audio/webm")), Class::Audio);
    assert_eq!(classify(&att(AttachmentKind::File, "voice.mp4", "audio/mp4")), Class::Audio);
    assert_eq!(classify(&att(AttachmentKind::File, "clip.webm", "")), Class::Video);
    assert_eq!(classify(&att(AttachmentKind::File, "clip.webm", "video/webm")), Class::Video);
    assert_eq!(classify(&att(AttachmentKind::File, "doc.pdf", "")), Class::Document);
    assert_eq!(classify(&att(AttachmentKind::File, "notes.docx", "")), Class::Other);
    assert_eq!(extension("Photo.PNG"), "png");
  }

  #[test]
  fn documents_are_served_as_pdf_or_plain_text() {
    let served = |name: &str, mime: &str| {
      let att = att(AttachmentKind::File, name, mime);
      content_type(&att, classify(&att))
    };
    // The extension makes it a document; what it calls itself never makes it a page.
    assert_eq!(served("notes.txt", "text/html"), "text/plain; charset=utf-8");
    assert_eq!(served("notes.log", "application/xhtml+xml"), "text/plain; charset=utf-8");
    assert_eq!(served("report.pdf", "text/html"), "application/pdf");
    assert_eq!(served("report.pdf", ""), "application/pdf");
    assert_eq!(served("data.json", "application/json"), "text/plain; charset=utf-8");
    assert_eq!(served("scan", "application/pdf"), "application/pdf");
    // Media keeps a media type only.
    assert_eq!(served("clip.mp4", "text/html"), "video/mp4");
    assert_eq!(served("clip.webm", "video/webm"), "video/webm");
  }

  #[test]
  fn parse_range_bytes() {
    assert_eq!(parse_range("bytes=0-10", 100), Some((0, 10)));
    assert_eq!(parse_range("bytes=0-", 100), Some((0, 99)));
    assert_eq!(parse_range("bytes=-10", 100), Some((90, 99)));
    assert_eq!(parse_range("bytes=50-10", 100), None);
    assert_eq!(parse_range("bytes=100-200", 100), None);
    assert_eq!(parse_range("items=0-1", 100), None);
  }

  fn picture(width: u32, height: u32, frames: usize) -> Arc<RenderImage> {
    let frame = image::Frame::new(image::RgbaImage::new(width, height));
    Arc::new(RenderImage::new(vec![frame; frames]))
  }

  #[test]
  fn a_still_original_never_replaces_a_playing_stand_in() {
    let (still, playing) = (picture(8, 8, 1), picture(4, 4, 2));
    let shown = |full: &Arc<RenderImage>, stand_in: &Arc<RenderImage>| {
      best_image(Some(full.clone()), Some(stand_in.clone())).expect("an image")
    };
    assert!(Arc::ptr_eq(&shown(&still, &playing), &playing));
    assert!(Arc::ptr_eq(&shown(&playing, &still), &playing));
    let larger = picture(8, 8, 2);
    assert!(Arc::ptr_eq(&shown(&larger, &playing), &larger));
    let other = picture(4, 4, 1);
    assert!(Arc::ptr_eq(&shown(&still, &other), &still));
  }

  #[test]
  fn only_a_full_size_animation_stands_for_the_original() {
    let mut gif = att(AttachmentKind::Image, "a.gif", "image/gif");
    assert!(!plays_in_full(&picture(8, 6, 2), &gif), "the original's size is unknown");
    (gif.width, gif.height) = (Some(8), Some(6));
    assert!(plays_in_full(&picture(8, 6, 2), &gif));
    assert!(!plays_in_full(&picture(4, 3, 2), &gif), "downscaled");
    assert!(!plays_in_full(&picture(8, 6, 1), &gif), "a still");
  }

  #[test]
  fn poster_url_swaps_download_to_fife() {
    let mut video = att(AttachmentKind::Video, "a.mp4", "video/mp4");
    assert_eq!(
      poster_url(&video).as_deref(),
      Some("https://chat.google.com/api/get_attachment_url?url_type=FIFE_URL&x=1&sz=w1024")
    );
    video.thumb_url = Some("https://thumb".into());
    assert_eq!(poster_url(&video).as_deref(), Some("https://thumb"));
  }
}
