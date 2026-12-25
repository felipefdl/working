use std::io::Cursor;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui_kit::RenderImage;

/// Two lossless 2x1 frames, red for 70 ms and blue for 250 ms. The `image` crate only encodes still WebP, so this is
/// `magick -size 2x1 -delay 7 xc:red -delay 25 xc:blue -loop 0 -define webp:lossless=true webp:- | base64`.
const ANIMATED: &str = concat!(
  "UklGRoQAAABXRUJQVlA4WAoAAAACAAAAAQAAAAAAQU5JTQYAAAD/////AABBTk1GKAAAAAAAAAAAAAEAAAAAAEYAAAJWUD",
  "hMDwAAAC8BAAAABxD9j/4HIqL/AQBBTk1GKAAAAAAAAAAAAAEAAAAAAPoAAABWUDhMDwAAAC8BAAAABxDR//4HIqL/AQA=",
);

fn size(image: &RenderImage, frame: usize) -> (i32, i32) {
  let size = image.size(frame);
  (size.width.0, size.height.0)
}

#[test]
fn an_animated_webp_plays_every_frame_with_its_own_delay() {
  let image = super::decode(&STANDARD.decode(ANIMATED).unwrap(), 512).unwrap();
  assert_eq!(image.frame_count(), 2);
  // As GPUI takes them: blue, green, red, alpha.
  for (frame, (color, delay)) in [([0, 0, 255, 255], 70), ([255, 0, 0, 255], 250)].into_iter().enumerate() {
    assert_eq!(size(&image, frame), (2, 1));
    assert_eq!(image.as_bytes(frame).unwrap(), color.repeat(2));
    assert_eq!(Duration::from(image.delay(frame)), Duration::from_millis(delay));
  }
}

#[test]
fn a_still_webp_is_one_frame_with_its_transparency() {
  let mut bytes = Cursor::new(Vec::new());
  image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128])
    .unwrap()
    .write_to(&mut bytes, image::ImageFormat::WebP)
    .unwrap();
  let image = super::decode(bytes.get_ref(), 512).unwrap();
  assert_eq!(image.frame_count(), 1);
  assert_eq!(size(&image, 0), (2, 1));
  assert_eq!(image.as_bytes(0).unwrap(), [0, 0, 255, 255, 255, 0, 0, 128]);
}
