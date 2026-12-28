//! Colors an email set for a light page, remapped so they still read on a dark one. Hue stays; lightness flips
//! when the authored color would disappear into the dark background.

/// An sRGB color, with alpha 0–255.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rgba {
  red: u8,
  green: u8,
  blue: u8,
  alpha: u8,
}

/// What a remapped color is used for, which decides when it flips.
#[derive(Clone, Copy)]
enum Role {
  Foreground,
  Background,
  Border,
}

/// The email HTML with colors that only read on white remapped for a dark page.
pub fn for_dark_page(html: &str) -> String {
  let mut out = String::with_capacity(html.len());
  let mut at = 0;
  while at < html.len() {
    let Some(rest) = html.get(at..) else {
      break;
    };
    if rest.starts_with("<!--") {
      let end = rest.find("-->").map_or(html.len(), |n| at + n + 3);
      out.push_str(html.get(at..end).unwrap_or_default());
      at = end;
      continue;
    }
    if rest.as_bytes().first() == Some(&b'<') {
      let end = tag_end(html, at).unwrap_or(html.len());
      let tag = html.get(at..end).unwrap_or_default();
      if is_style_open(tag) {
        out.push_str(&rewrite_tag(tag));
        at = end;
        let close = find_style_close(html, at).unwrap_or(html.len());
        out.push_str(&rewrite_css(html.get(at..close).unwrap_or_default()));
        at = close;
        continue;
      }
      out.push_str(&rewrite_tag(tag));
      at = end;
      continue;
    }
    let next = rest.find('<').map_or(html.len(), |n| at + n);
    out.push_str(html.get(at..next).unwrap_or_default());
    at = next;
  }
  out
}

/// Byte after the tag that starts at `start` (`<…>`), or `None` when it never closes.
fn tag_end(html: &str, start: usize) -> Option<usize> {
  let bytes = html.as_bytes();
  let mut at = start.saturating_add(1);
  let mut quote = None;
  while let Some(&byte) = bytes.get(at) {
    match quote {
      Some(q) if byte == q => quote = None,
      Some(_) => {},
      None if byte == b'"' || byte == b'\'' => quote = Some(byte),
      None if byte == b'>' => return Some(at + 1),
      None => {},
    }
    at += 1;
  }
  None
}

/// Whether `tag` opens a `<style>` element.
fn is_style_open(tag: &str) -> bool {
  let lower = tag.to_ascii_lowercase();
  lower.starts_with("<style") && lower.as_bytes().get(6).is_none_or(|b| !b.is_ascii_alphanumeric())
}

/// Byte of `</style` from `from`, or `None`.
fn find_style_close(html: &str, from: usize) -> Option<usize> {
  html.get(from..)?.to_ascii_lowercase().find("</style").map(|n| from + n)
}

/// A tag with its color attributes and `style` remapped.
fn rewrite_tag(tag: &str) -> String {
  if !tag.starts_with('<') || tag.starts_with("</") || tag.starts_with("<!") {
    return tag.to_string();
  }
  let mut out = String::with_capacity(tag.len());
  let bytes = tag.as_bytes();
  let mut at = 0;
  // Copy `<` and the name.
  while let Some(&byte) = bytes.get(at) {
    out.push(char::from(byte));
    at += 1;
    if byte.is_ascii_whitespace() || byte == b'>' || byte == b'/' {
      break;
    }
  }
  while at < tag.len() {
    let Some(rest) = tag.get(at..) else {
      break;
    };
    if rest.starts_with('>') || rest.starts_with("/>") {
      out.push_str(rest);
      break;
    }
    if rest.as_bytes().first().is_some_and(u8::is_ascii_whitespace) {
      out.push(rest.chars().next().unwrap_or(' '));
      at += 1;
      continue;
    }
    let (consumed, rewritten) = rewrite_attribute(rest);
    out.push_str(&rewritten);
    at += consumed;
  }
  out
}

/// One attribute at the start of `rest`: how many bytes it took, and the rewritten text.
fn rewrite_attribute(rest: &str) -> (usize, String) {
  let bytes = rest.as_bytes();
  let mut at = 0;
  while bytes
    .get(at)
    .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'=' && *b != b'>' && *b != b'/')
  {
    at += 1;
  }
  let name = rest.get(..at).unwrap_or_default();
  let mut cursor = at;
  while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
    cursor += 1;
  }
  if bytes.get(cursor) != Some(&b'=') {
    return (at.max(1), rest.get(..at.max(1)).unwrap_or_default().to_string());
  }
  cursor += 1;
  while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
    cursor += 1;
  }
  let (value_start, value_end, end) = attribute_value_span(rest, cursor);
  let value = rest.get(value_start..value_end).unwrap_or_default();
  let rewritten_value = rewrite_attr_value(name, value);
  let mut out = rest.get(..value_start).unwrap_or_default().to_string();
  out.push_str(&rewritten_value);
  out.push_str(rest.get(value_end..end).unwrap_or_default());
  (end, out)
}

/// Start, end, and the byte after an attribute value that begins at `cursor`.
fn attribute_value_span(rest: &str, cursor: usize) -> (usize, usize, usize) {
  let bytes = rest.as_bytes();
  match bytes.get(cursor) {
    Some(&quote @ (b'"' | b'\'')) => {
      let start = cursor + 1;
      let end = rest
        .get(start..)
        .and_then(|s| s.find(char::from(quote)))
        .map_or(rest.len(), |n| start + n);
      let after = if end < rest.len() {
        end + 1
      } else {
        rest.len()
      };
      (start, end, after)
    },
    Some(_) => {
      let end = rest
        .get(cursor..)
        .and_then(|s| s.find(|c: char| c.is_ascii_whitespace() || c == '>'))
        .map_or(rest.len(), |n| cursor + n);
      (cursor, end, end)
    },
    None => (cursor, cursor, cursor),
  }
}

/// The attribute value remapped when the name is a color or a style.
fn rewrite_attr_value(name: &str, value: &str) -> String {
  let lower = name.to_ascii_lowercase();
  if lower == "style" {
    return rewrite_css(value);
  }
  let role = match lower.as_str() {
    "color" | "text" | "link" | "vlink" | "alink" | "fill" | "stroke" => Role::Foreground,
    "bgcolor" => Role::Background,
    _ => return value.to_string(),
  };
  remap_token(value, role).unwrap_or_else(|| value.to_string())
}

/// CSS with color values remapped.
fn rewrite_css(css: &str) -> String {
  let mut out = String::with_capacity(css.len());
  let bytes = css.as_bytes();
  let mut at = 0;
  while at < css.len() {
    if css.get(at..).is_some_and(|s| s.starts_with("/*")) {
      let end = css
        .get(at + 2..)
        .and_then(|s| s.find("*/"))
        .map_or(css.len(), |n| at + 2 + n + 2);
      out.push_str(css.get(at..end).unwrap_or_default());
      at = end;
      continue;
    }
    if let Some(quote) = bytes.get(at).copied().filter(|b| *b == b'"' || *b == b'\'') {
      let end = skip_quoted(css, at, quote);
      out.push_str(css.get(at..end).unwrap_or_default());
      at = end;
      continue;
    }
    if let Some((prop_end, value_start, value_end, role)) = declaration_at(css, at) {
      out.push_str(css.get(at..value_start).unwrap_or_default());
      out.push_str(&rewrite_value(css.get(value_start..value_end).unwrap_or_default(), role));
      at = value_end;
      let _ = prop_end;
      continue;
    }
    let ch = css.get(at..).and_then(|s| s.chars().next()).unwrap_or('\0');
    out.push(ch);
    at += ch.len_utf8();
  }
  out
}

/// After a quoted CSS string that starts at `at`.
fn skip_quoted(css: &str, at: usize, quote: u8) -> usize {
  let bytes = css.as_bytes();
  let mut i = at + 1;
  while let Some(&byte) = bytes.get(i) {
    i += 1;
    if byte == b'\\' {
      i = i.saturating_add(1);
      continue;
    }
    if byte == quote {
      break;
    }
  }
  i
}

/// A color declaration starting at `at`: property end, value start, value end, role.
fn declaration_at(css: &str, at: usize) -> Option<(usize, usize, usize, Role)> {
  let bytes = css.as_bytes();
  let first = *bytes.get(at)?;
  if !(first.is_ascii_alphabetic() || first == b'-') {
    return None;
  }
  if at > 0 {
    let prev = *bytes.get(at - 1)?;
    if prev.is_ascii_alphanumeric() || prev == b'-' || prev == b'_' {
      return None;
    }
  }
  let mut end = at;
  while bytes.get(end).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'-') {
    end += 1;
  }
  let role = role_of(css.get(at..end)?)?;
  let mut colon = end;
  while bytes.get(colon).is_some_and(u8::is_ascii_whitespace) {
    colon += 1;
  }
  if bytes.get(colon) != Some(&b':') {
    return None;
  }
  let value_start = colon + 1;
  let value_end = value_end(css, value_start);
  Some((end, value_start, value_end, role))
}

/// End of a CSS value that starts at `from`.
fn value_end(css: &str, from: usize) -> usize {
  let bytes = css.as_bytes();
  let mut at = from;
  let mut depth = 0i32;
  let mut quote = None;
  while let Some(&byte) = bytes.get(at) {
    match quote {
      Some(q) if byte == q => quote = None,
      Some(_) => {},
      None if byte == b'"' || byte == b'\'' => quote = Some(byte),
      None if byte == b'(' => depth += 1,
      None if byte == b')' => depth = depth.saturating_sub(1),
      None if depth == 0 && (byte == b';' || byte == b'}') => break,
      None => {},
    }
    at += 1;
  }
  at
}

/// The role of a CSS property, when it paints a color.
fn role_of(property: &str) -> Option<Role> {
  let lower = property.to_ascii_lowercase();
  if matches!(
    lower.as_str(),
    "color" | "fill" | "stroke" | "caret-color" | "text-decoration-color" | "-webkit-text-fill-color"
  ) {
    return Some(Role::Foreground);
  }
  if lower == "background"
    || lower == "background-color"
    || lower.starts_with("background-") && lower != "background-image"
  {
    return Some(Role::Background);
  }
  if lower.contains("border") || lower.contains("outline") || lower.contains("shadow") || lower == "column-rule-color" {
    return Some(Role::Border);
  }
  None
}

/// `value` with each color token remapped for `role`. `url(…)` is left alone.
fn rewrite_value(value: &str, role: Role) -> String {
  let mut out = String::with_capacity(value.len());
  let bytes = value.as_bytes();
  let mut at = 0;
  while at < value.len() {
    if value
      .get(at..)
      .is_some_and(|s| s.len() >= 4 && s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("url(")))
    {
      let end = value_end_paren(value, at + 3);
      out.push_str(value.get(at..end).unwrap_or_default());
      at = end;
      continue;
    }
    if let Some((token, end)) = color_token(value, at) {
      if let Some(remapped) = remap_token(token, role) {
        out.push_str(&keep_space_prefix(token, &remapped));
      } else {
        out.push_str(token);
      }
      at = end;
      continue;
    }
    let ch = value.get(at..).and_then(|s| s.chars().next()).unwrap_or('\0');
    out.push(ch);
    at += ch.len_utf8();
    let _ = bytes;
  }
  out
}

/// After the `)` that closes a `(` at `open`.
fn value_end_paren(text: &str, open: usize) -> usize {
  let bytes = text.as_bytes();
  let mut at = open;
  let mut depth = 0i32;
  while let Some(&byte) = bytes.get(at) {
    if byte == b'(' {
      depth += 1;
    } else if byte == b')' {
      depth -= 1;
      if depth == 0 {
        return at + 1;
      }
    }
    at += 1;
  }
  text.len()
}

/// A color token at `at`, and the byte after it.
fn color_token(value: &str, at: usize) -> Option<(&str, usize)> {
  let rest = value.get(at..)?;
  if rest.starts_with('#') {
    let hex = rest.get(1..)?.bytes().take_while(u8::is_ascii_hexdigit).count();
    if matches!(hex, 3 | 4 | 6 | 8) {
      let end = at + 1 + hex;
      return value.get(at..end).map(|token| (token, end));
    }
  }
  let ident_len = ident_len(rest);
  if ident_len == 0 {
    return None;
  }
  let ident = rest.get(..ident_len)?;
  let after = rest.get(ident_len..).unwrap_or_default();
  let lower = ident.to_ascii_lowercase();
  if matches!(lower.as_str(), "rgb" | "rgba" | "hsl" | "hsla") && after.starts_with('(') {
    let end = at + ident_len + (value_end_paren(value, at + ident_len) - (at + ident_len));
    return value.get(at..end).map(|token| (token, end));
  }
  if named(&lower).is_some() || lower == "transparent" {
    return value.get(at..at + ident_len).map(|token| (token, at + ident_len));
  }
  None
}

/// Length of a CSS identifier at the start of `text`.
fn ident_len(text: &str) -> usize {
  text.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'-').count()
}

/// `token` remapped, or `None` when it is not a color we change.
fn remap_token(token: &str, role: Role) -> Option<String> {
  let trimmed = token.trim();
  let color = parse_color(trimmed)?;
  let remapped = remap(color, role)?;
  Some(format_color(remapped))
}

/// Leading space of `token` kept in front of `remapped`.
fn keep_space_prefix(token: &str, remapped: &str) -> String {
  let spaces = token.len() - token.trim_start().len();
  let mut out = token.get(..spaces).unwrap_or_default().to_string();
  out.push_str(remapped);
  let trail = token.len() - token.trim_end().len();
  if trail > 0 && !token.trim().is_empty() {
    out.push_str(token.get(token.trim_end().len()..).unwrap_or_default());
  }
  out
}

/// The remapped color, or `None` when it already reads on a dark page.
fn remap(color: Rgba, role: Role) -> Option<Rgba> {
  if color.alpha == 0 {
    return None;
  }
  let bright = brightness(color);
  let (threshold, lighten) = match role {
    Role::Foreground if bright < 158_000 => (158_000, true),
    Role::Background if bright > 128_000 => (128_000, false),
    Role::Border if bright < 90_000 => (90_000, true),
    Role::Foreground | Role::Background | Role::Border => return None,
  };
  Some(lift_until(invert_lightness(color), threshold, lighten))
}

/// `color` moved in lightness until it clears `threshold` (above when `lighten`, else below).
fn lift_until(color: Rgba, threshold: u32, lighten: bool) -> Rgba {
  let (hue, sat, mut light) = rgb_to_hsl(color.red, color.green, color.blue);
  let mut current = color;
  for _ in 0..20 {
    let bright = brightness(current);
    if lighten && bright >= threshold || !lighten && bright <= threshold {
      return current;
    }
    light = if lighten {
      (light + 0.05).min(1.)
    } else {
      (light - 0.05).max(0.)
    };
    let (red, green, blue) = hsl_to_rgb(hue, sat, light);
    current = Rgba { red, green, blue, alpha: color.alpha };
  }
  current
}

/// Perceived brightness, same weights as `mail_page`.
fn brightness(color: Rgba) -> u32 {
  u32::from(color.red) * 299 + u32::from(color.green) * 587 + u32::from(color.blue) * 114
}

/// `color` with lightness inverted, hue and saturation kept.
fn invert_lightness(color: Rgba) -> Rgba {
  let (hue, sat, light) = rgb_to_hsl(color.red, color.green, color.blue);
  let (red, green, blue) = hsl_to_rgb(hue, sat, 1.0 - light);
  Rgba { red, green, blue, alpha: color.alpha }
}

fn rgb_to_hsl(red: u8, green: u8, blue: u8) -> (f32, f32, f32) {
  let r = f32::from(red) / 255.;
  let g = f32::from(green) / 255.;
  let b = f32::from(blue) / 255.;
  let max = r.max(g).max(b);
  let min = r.min(g).min(b);
  let light = f32::midpoint(max, min);
  let delta = max - min;
  if delta <= f32::EPSILON {
    return (0., 0., light);
  }
  let sat = if light > 0.5 {
    delta / (2. - max - min)
  } else {
    delta / (max + min)
  };
  let hue = if (max - r).abs() <= f32::EPSILON {
    (g - b) / delta + if g < b { 6. } else { 0. }
  } else if (max - g).abs() <= f32::EPSILON {
    (b - r) / delta + 2.
  } else {
    (r - g) / delta + 4.
  };
  (hue / 6., sat, light)
}

fn hsl_to_rgb(hue: f32, sat: f32, light: f32) -> (u8, u8, u8) {
  if sat <= f32::EPSILON {
    let v = to_u8(light * 255.);
    return (v, v, v);
  }
  let q = if light < 0.5 {
    light * (1. + sat)
  } else {
    light.mul_add(-sat, light + sat)
  };
  let p = 2.0f32.mul_add(light, -q);
  (
    to_u8(hue_channel(p, q, hue + 1. / 3.) * 255.),
    to_u8(hue_channel(p, q, hue) * 255.),
    to_u8(hue_channel(p, q, hue - 1. / 3.) * 255.),
  )
}

fn hue_channel(p: f32, q: f32, mut t: f32) -> f32 {
  if t < 0. {
    t += 1.;
  }
  if t > 1. {
    t -= 1.;
  }
  if t < 1. / 6. {
    ((q - p) * 6.).mul_add(t, p)
  } else if t < 0.5 {
    q
  } else if t < 2. / 3. {
    ((q - p) * (2. / 3. - t)).mul_add(6., p)
  } else {
    p
  }
}

fn to_u8(value: f32) -> u8 {
  let target = value.round().clamp(0., 255.);
  let mut n = 0u8;
  while f32::from(n) + 0.5 < target && n < u8::MAX {
    n = n.saturating_add(1);
  }
  n
}

fn parse_color(text: &str) -> Option<Rgba> {
  let text = text.trim();
  if text.eq_ignore_ascii_case("transparent") {
    return Some(Rgba { red: 0, green: 0, blue: 0, alpha: 0 });
  }
  if let Some(hex) = text.strip_prefix('#') {
    return parse_hex(hex);
  }
  let lower = text.to_ascii_lowercase();
  if let Some(rgb) = named(&lower) {
    return Some(Rgba {
      red: channel(rgb, 16),
      green: channel(rgb, 8),
      blue: channel(rgb, 0),
      alpha: 255,
    });
  }
  parse_fn(&lower)
}

fn parse_hex(hex: &str) -> Option<Rgba> {
  match hex.len() {
    3 | 4 => {
      let n = |i: usize| {
        let d = hex.get(i..i + 1)?;
        let v = u8::from_str_radix(d, 16).ok()?;
        Some(v * 16 + v)
      };
      Some(Rgba {
        red: n(0)?,
        green: n(1)?,
        blue: n(2)?,
        alpha: if hex.len() == 4 { n(3)? } else { 255 },
      })
    },
    6 | 8 => Some(Rgba {
      red: u8::from_str_radix(hex.get(0..2)?, 16).ok()?,
      green: u8::from_str_radix(hex.get(2..4)?, 16).ok()?,
      blue: u8::from_str_radix(hex.get(4..6)?, 16).ok()?,
      alpha: if hex.len() == 8 {
        u8::from_str_radix(hex.get(6..8)?, 16).ok()?
      } else {
        255
      },
    }),
    _ => None,
  }
}

fn parse_fn(text: &str) -> Option<Rgba> {
  let (name, args) = text.split_once('(')?;
  let args = args.strip_suffix(')')?;
  let parts = split_args(args);
  match name {
    "rgb" | "rgba" => parse_rgb(&parts),
    "hsl" | "hsla" => parse_hsl(&parts),
    _ => None,
  }
}

fn split_args(args: &str) -> Vec<String> {
  args
    .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .collect()
}

fn parse_rgb(parts: &[String]) -> Option<Rgba> {
  let red = parse_rgb_channel(parts.first()?)?;
  let green = parse_rgb_channel(parts.get(1)?)?;
  let blue = parse_rgb_channel(parts.get(2)?)?;
  let alpha = parts.get(3).map_or(Some(255), |a| parse_alpha(a))?;
  Some(Rgba { red, green, blue, alpha })
}

fn parse_rgb_channel(text: &str) -> Option<u8> {
  if let Some(pct) = text.strip_suffix('%') {
    let n: f32 = pct.parse().ok()?;
    return Some(to_u8(n * 255. / 100.));
  }
  let n: f32 = text.parse().ok()?;
  Some(to_u8(n))
}

fn parse_alpha(text: &str) -> Option<u8> {
  if let Some(pct) = text.strip_suffix('%') {
    let n: f32 = pct.parse().ok()?;
    return Some(to_u8(n * 255. / 100.));
  }
  let n: f32 = text.parse().ok()?;
  Some(to_u8(n * 255.))
}

fn parse_hsl(parts: &[String]) -> Option<Rgba> {
  let hue = parse_hue(parts.first()?)?;
  let sat = parse_percent(parts.get(1)?)?;
  let light = parse_percent(parts.get(2)?)?;
  let alpha = parts.get(3).map_or(Some(255), |a| parse_alpha(a))?;
  let (red, green, blue) = hsl_to_rgb(hue, sat, light);
  Some(Rgba { red, green, blue, alpha })
}

fn parse_hue(text: &str) -> Option<f32> {
  let n: f32 = text.trim_end_matches("deg").parse().ok()?;
  Some((n / 360.).rem_euclid(1.))
}

fn parse_percent(text: &str) -> Option<f32> {
  let n: f32 = text.strip_suffix('%').unwrap_or(text).parse().ok()?;
  Some((n / 100.).clamp(0., 1.))
}

fn format_color(color: Rgba) -> String {
  if color.alpha == 255 {
    format!("#{:02x}{:02x}{:02x}", color.red, color.green, color.blue)
  } else {
    format!("#{:02x}{:02x}{:02x}{:02x}", color.red, color.green, color.blue, color.alpha)
  }
}

fn channel(color: u32, shift: u32) -> u8 {
  u8::try_from((color >> shift) & 0xff).unwrap_or(u8::MAX)
}

fn named(name: &str) -> Option<u32> {
  NAMED.iter().find(|(n, _)| *n == name).map(|(_, rgb)| *rgb)
}

/// CSS named colors, lowercase.
const NAMED: &[(&str, u32)] = &[
  ("aliceblue", 0xf0f8ff),
  ("antiquewhite", 0xfaebd7),
  ("aqua", 0x00ffff),
  ("aquamarine", 0x7fffd4),
  ("azure", 0xf0ffff),
  ("beige", 0xf5f5dc),
  ("bisque", 0xffe4c4),
  ("black", 0x000000),
  ("blanchedalmond", 0xffebcd),
  ("blue", 0x0000ff),
  ("blueviolet", 0x8a2be2),
  ("brown", 0xa52a2a),
  ("burlywood", 0xdeb887),
  ("cadetblue", 0x5f9ea0),
  ("chartreuse", 0x7fff00),
  ("chocolate", 0xd2691e),
  ("coral", 0xff7f50),
  ("cornflowerblue", 0x6495ed),
  ("cornsilk", 0xfff8dc),
  ("crimson", 0xdc143c),
  ("cyan", 0x00ffff),
  ("darkblue", 0x00008b),
  ("darkcyan", 0x008b8b),
  ("darkgoldenrod", 0xb8860b),
  ("darkgray", 0xa9a9a9),
  ("darkgreen", 0x006400),
  ("darkgrey", 0xa9a9a9),
  ("darkkhaki", 0xbdb76b),
  ("darkmagenta", 0x8b008b),
  ("darkolivegreen", 0x556b2f),
  ("darkorange", 0xff8c00),
  ("darkorchid", 0x9932cc),
  ("darkred", 0x8b0000),
  ("darksalmon", 0xe9967a),
  ("darkseagreen", 0x8fbc8f),
  ("darkslateblue", 0x483d8b),
  ("darkslategray", 0x2f4f4f),
  ("darkslategrey", 0x2f4f4f),
  ("darkturquoise", 0x00ced1),
  ("darkviolet", 0x9400d3),
  ("deeppink", 0xff1493),
  ("deepskyblue", 0x00bfff),
  ("dimgray", 0x696969),
  ("dimgrey", 0x696969),
  ("dodgerblue", 0x1e90ff),
  ("firebrick", 0xb22222),
  ("floralwhite", 0xfffaf0),
  ("forestgreen", 0x228b22),
  ("fuchsia", 0xff00ff),
  ("gainsboro", 0xdcdcdc),
  ("ghostwhite", 0xf8f8ff),
  ("gold", 0xffd700),
  ("goldenrod", 0xdaa520),
  ("gray", 0x808080),
  ("green", 0x008000),
  ("greenyellow", 0xadff2f),
  ("grey", 0x808080),
  ("honeydew", 0xf0fff0),
  ("hotpink", 0xff69b4),
  ("indianred", 0xcd5c5c),
  ("indigo", 0x4b0082),
  ("ivory", 0xfffff0),
  ("khaki", 0xf0e68c),
  ("lavender", 0xe6e6fa),
  ("lavenderblush", 0xfff0f5),
  ("lawngreen", 0x7cfc00),
  ("lemonchiffon", 0xfffacd),
  ("lightblue", 0xadd8e6),
  ("lightcoral", 0xf08080),
  ("lightcyan", 0xe0ffff),
  ("lightgoldenrodyellow", 0xfafad2),
  ("lightgray", 0xd3d3d3),
  ("lightgreen", 0x90ee90),
  ("lightgrey", 0xd3d3d3),
  ("lightpink", 0xffb6c1),
  ("lightsalmon", 0xffa07a),
  ("lightseagreen", 0x20b2aa),
  ("lightskyblue", 0x87cefa),
  ("lightslategray", 0x778899),
  ("lightslategrey", 0x778899),
  ("lightsteelblue", 0xb0c4de),
  ("lightyellow", 0xffffe0),
  ("lime", 0x00ff00),
  ("limegreen", 0x32cd32),
  ("linen", 0xfaf0e6),
  ("magenta", 0xff00ff),
  ("maroon", 0x800000),
  ("mediumaquamarine", 0x66cdaa),
  ("mediumblue", 0x0000cd),
  ("mediumorchid", 0xba55d3),
  ("mediumpurple", 0x9370db),
  ("mediumseagreen", 0x3cb371),
  ("mediumslateblue", 0x7b68ee),
  ("mediumspringgreen", 0x00fa9a),
  ("mediumturquoise", 0x48d1cc),
  ("mediumvioletred", 0xc71585),
  ("midnightblue", 0x191970),
  ("mintcream", 0xf5fffa),
  ("mistyrose", 0xffe4e1),
  ("moccasin", 0xffe4b5),
  ("navajowhite", 0xffdead),
  ("navy", 0x000080),
  ("oldlace", 0xfdf5e6),
  ("olive", 0x808000),
  ("olivedrab", 0x6b8e23),
  ("orange", 0xffa500),
  ("orangered", 0xff4500),
  ("orchid", 0xda70d6),
  ("palegoldenrod", 0xeee8aa),
  ("palegreen", 0x98fb98),
  ("paleturquoise", 0xafeeee),
  ("palevioletred", 0xdb7093),
  ("papayawhip", 0xffefd5),
  ("peachpuff", 0xffdab9),
  ("peru", 0xcd853f),
  ("pink", 0xffc0cb),
  ("plum", 0xdda0dd),
  ("powderblue", 0xb0e0e6),
  ("purple", 0x800080),
  ("rebeccapurple", 0x663399),
  ("red", 0xff0000),
  ("rosybrown", 0xbc8f8f),
  ("royalblue", 0x4169e1),
  ("saddlebrown", 0x8b4513),
  ("salmon", 0xfa8072),
  ("sandybrown", 0xf4a460),
  ("seagreen", 0x2e8b57),
  ("seashell", 0xfff5ee),
  ("sienna", 0xa0522d),
  ("silver", 0xc0c0c0),
  ("skyblue", 0x87ceeb),
  ("slateblue", 0x6a5acd),
  ("slategray", 0x708090),
  ("slategrey", 0x708090),
  ("snow", 0xfffafa),
  ("springgreen", 0x00ff7f),
  ("steelblue", 0x4682b4),
  ("tan", 0xd2b48c),
  ("teal", 0x008080),
  ("thistle", 0xd8bfd8),
  ("tomato", 0xff6347),
  ("turquoise", 0x40e0d0),
  ("violet", 0xee82ee),
  ("wheat", 0xf5deb3),
  ("white", 0xffffff),
  ("whitesmoke", 0xf5f5f5),
  ("yellow", 0xffff00),
  ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
  use super::*;

  fn lum(hex: &str) -> u32 {
    brightness(parse_color(hex).unwrap())
  }

  #[test]
  fn dark_text_and_light_backgrounds_flip_on_a_dark_page() {
    let html = "<div style=\"color:#333333;background:#ffffff\">Jordan Park</div>\
                <span style=\"color:#666666\">Designer</span>\
                <font color=\"black\">Riley Brooks</font>\
                <td bgcolor=\"#f4f1ea\" style=\"color:rgb(43, 42, 39)\">Issue</td>";
    let out = for_dark_page(html);
    assert!(!out.contains("#333333") && !out.contains("#666666") && !out.contains("#f4f1ea"));
    assert!(!out.to_ascii_lowercase().contains("color=\"black\""));
    assert!(out.contains("Jordan Park") && out.contains("Riley Brooks"));
    // Remapped text is light; remapped paper is dark.
    let text = style_color(&out, "color:");
    assert!(lum(&text) > 158_000, "{text} in {out}");
    let paper = attr_value(&out, "bgcolor");
    assert!(lum(&paper) < 128_000, "{paper} in {out}");
    let background = style_color(&out, "background:");
    assert!(lum(&background) < 128_000, "{background} in {out}");
  }

  #[test]
  fn colors_that_already_read_on_dark_stay() {
    let html = "<p style=\"color:#f5f5f5;background:#202124\">Already dark</p>\
                <a style=\"color:#8ab4f8\">link</a>";
    assert_eq!(for_dark_page(html), html);
  }

  #[test]
  fn style_blocks_and_named_colors_are_remapped() {
    let html = "<style>.sig { color: black; background: white }</style><div class=\"sig\">Hi</div>";
    let out = for_dark_page(html);
    assert!(!out.contains("color: black") && !out.contains("background: white"));
    assert!(out.contains(".sig"));
  }

  #[test]
  fn urls_and_text_that_look_like_colors_stay() {
    let html = "<p>Set color:#333 in the file</p>\
                <td style=\"background:url(https://images.example.com/black.png) #ffffff\">x</td>";
    let out = for_dark_page(html);
    assert!(out.contains("Set color:#333 in the file"));
    assert!(out.contains("url(https://images.example.com/black.png)"));
    assert!(!out.contains("#ffffff"));
  }

  #[test]
  fn hue_is_kept_when_a_dark_accent_is_lightened() {
    let remapped = remap_token("#b5542f", Role::Foreground).unwrap();
    let color = parse_color(&remapped).unwrap();
    assert!(color.red > color.green && color.green > color.blue, "{remapped}");
    assert!(brightness(color) > 158_000, "{remapped}");
  }

  fn style_color(html: &str, key: &str) -> String {
    let at = html.find(key).unwrap() + key.len();
    html
      .get(at..)
      .unwrap()
      .split([';', '"', '\''])
      .next()
      .unwrap()
      .trim()
      .to_string()
  }

  fn attr_value(html: &str, name: &str) -> String {
    let key = format!("{name}=\"");
    let at = html.find(&key).unwrap() + key.len();
    html.get(at..).unwrap().split('"').next().unwrap().to_string()
  }
}
