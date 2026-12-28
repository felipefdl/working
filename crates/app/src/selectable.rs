//! Message text as a window text-selection participant.
//!
//! The kit's `SelectableText` cannot carry links or the app's font runs, so each drawn run keeps its own
//! `StyledText` / `InteractiveText` and reports that layout to the window selection.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::base::{TextSelectionHandle, TextSelectionRegistration, TextSelectionRun};
use gpui_kit::*;

use crate::theme::{ACCENT_BG, rgb};

/// Narrow no-break spaces drawn inside a mention's highlight. Copy drops them.
const MENTION_PAD: char = '\u{202F}';

/// A drawn run of message text that can be drag-selected and copied.
///
/// `pads` are the byte offsets of mention padding inserted into `shown`. Copy drops U+202F only at those offsets.
pub fn wrap(
  id: impl Into<ElementId>,
  shown: SharedString,
  layout: TextLayout,
  emoji: Vec<(Range<usize>, SharedString)>,
  pads: Vec<usize>,
  child: impl IntoElement,
) -> AnyElement {
  Selectable {
    id: id.into(),
    shown,
    layout,
    emoji,
    pads,
    child: child.into_any_element(),
  }
  .into_any_element()
}

/// Plain text with no extra runs, such as a quote or a code block.
pub fn plain(id: impl Into<ElementId>, text: impl Into<SharedString>) -> AnyElement {
  let text = text.into();
  let styled = StyledText::new(text.clone());
  let layout = styled.layout().clone();
  wrap(id, text, layout, Vec::new(), Vec::new(), styled)
}

struct Selectable {
  id: ElementId,
  shown: SharedString,
  layout: TextLayout,
  emoji: Vec<(Range<usize>, SharedString)>,
  pads: Vec<usize>,
  child: AnyElement,
}

/// What a run keeps between frames: its selection handle, the copy of the last painted range, and the refresh
/// that redraws a cached message list when the selection moves.
struct Retained {
  handle: TextSelectionHandle,
  copy: Rc<RefCell<CopyState>>,
  _refresh: Subscription,
}

/// The last painted selection, as copy reads it.
struct CopyState {
  shown: SharedString,
  range: Range<usize>,
  emoji: Vec<(Range<usize>, SharedString)>,
  pads: Vec<usize>,
}

impl CopyState {
  fn text(&self) -> String {
    copied(&self.shown, &self.range, &self.emoji, &self.pads)
  }
}

impl Element for Selectable {
  type RequestLayoutState = Option<(TextSelectionHandle, Rc<RefCell<CopyState>>)>;
  type PrepaintState = Hitbox;

  fn id(&self) -> Option<ElementId> {
    Some(self.id.clone())
  }

  fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
    None
  }

  fn request_layout(
    &mut self,
    global_id: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    window: &mut Window,
    cx: &mut App,
  ) -> (LayoutId, Self::RequestLayoutState) {
    let state = global_id.map(|global_id| {
      window.with_element_state(global_id, |retained: Option<Retained>, window| {
        let retained = retained.unwrap_or_else(|| {
          let copy = Rc::new(RefCell::new(CopyState {
            shown: self.shown.clone(),
            range: 0..0,
            emoji: self.emoji.clone(),
            pads: self.pads.clone(),
          }));
          let handle = TextSelectionHandle::new("", cx);
          handle.copy_with(
            {
              let copy = copy.clone();
              move |_| copy.borrow().text()
            },
            cx,
          );
          let refresh = handle.refresh_window_on_change(window, cx);
          Retained { handle, copy, _refresh: refresh }
        });
        ((retained.handle.clone(), retained.copy.clone()), retained)
      })
    });
    (self.child.request_layout(window, cx), state)
  }

  fn prepaint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    _: &mut Self::RequestLayoutState,
    window: &mut Window,
    cx: &mut App,
  ) -> Self::PrepaintState {
    self.child.prepaint(window, cx);
    window.insert_hitbox(bounds, HitboxBehavior::Normal)
  }

  fn paint(
    &mut self,
    _: Option<&GlobalElementId>,
    _: Option<&InspectorElementId>,
    bounds: Bounds<Pixels>,
    state: &mut Self::RequestLayoutState,
    hitbox: &mut Self::PrepaintState,
    window: &mut Window,
    cx: &mut App,
  ) {
    if let Some((handle, copy)) = state {
      register(handle, hitbox, bounds, window, cx);
      let projection =
        handle.update_runs(&[TextSelectionRun::new(self.shown.clone(), self.layout.clone(), bounds)], cx);
      let range = projection.ranges().first().cloned().flatten().unwrap_or(0..0);
      {
        let mut copy = copy.borrow_mut();
        copy.shown.clone_from(&self.shown);
        copy.range = range.clone();
        copy.emoji.clone_from(&self.emoji);
        copy.pads.clone_from(&self.pads);
      }
      paint_selection(&self.layout, range, window);
      window.set_cursor_style(CursorStyle::IBeam, hitbox);
    }
    self.child.paint(window, cx);
  }
}

fn register(handle: &TextSelectionHandle, hitbox: &Hitbox, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
  handle.register(
    TextSelectionRegistration::new(hitbox.clone(), bounds)
      .with_text_bounds(vec![bounds])
      .with_rendered_element(handle, window, cx)
      .in_paint_order(),
    window,
    cx,
  );
}

fn paint_selection(layout: &TextLayout, range: Range<usize>, window: &mut Window) {
  if range.start >= range.end {
    return;
  }
  let (Some(start), Some(end)) = (layout.position_for_index(range.start), layout.position_for_index(range.end)) else {
    return;
  };
  let color = rgb(ACCENT_BG);
  for bounds in selection_quads(start, end, layout.bounds(), layout.line_height()) {
    window.paint_quad(fill(bounds, color));
  }
}

fn selection_quads(
  start: Point<Pixels>,
  end: Point<Pixels>,
  bounds: Bounds<Pixels>,
  line_height: Pixels,
) -> Vec<Bounds<Pixels>> {
  if start.y == end.y {
    return vec![Bounds::from_corners(start, Point::new(end.x, end.y + line_height))];
  }
  let mut quads = vec![Bounds::from_corners(start, Point::new(bounds.right(), start.y + line_height))];
  if end.y > start.y + line_height {
    quads.push(Bounds::from_corners(
      Point::new(bounds.left(), start.y + line_height),
      Point::new(bounds.right(), end.y),
    ));
  }
  quads.push(Bounds::from_corners(
    Point::new(bounds.left(), end.y),
    Point::new(end.x, end.y + line_height),
  ));
  quads
}

/// The selected shown text, with inserted mention pads dropped and custom-emoji slots restored to their shortcodes.
fn copied(shown: &str, range: &Range<usize>, emoji: &[(Range<usize>, SharedString)], pads: &[usize]) -> String {
  if range.start >= range.end {
    return String::new();
  }
  let mut out = String::new();
  let mut at = range.start;
  while at < range.end {
    if let Some((slot, shortcode)) = emoji.iter().find(|(slot, _)| at >= slot.start && at < slot.end) {
      out.push_str(shortcode);
      at = slot.end;
      continue;
    }
    let Some(rest) = shown.get(at..range.end) else {
      break;
    };
    let Some(ch) = rest.chars().next() else {
      break;
    };
    if ch != MENTION_PAD || !pads.contains(&at) {
      out.push(ch);
    }
    at += ch.len_utf8();
  }
  out
}

#[cfg(test)]
mod tests {
  use super::copied;
  use gpui_kit::SharedString;

  #[test]
  fn copy_keeps_the_selected_plain_range() {
    assert_eq!(copied("hello world", &(0..5), &[], &[]), "hello");
    assert_eq!(copied("hello world", &(6..11), &[], &[]), "world");
  }

  #[test]
  fn copy_drops_mention_pads() {
    let shown = "hi \u{202F}@Jordan Park\u{202F}";
    let pads = ["hi ".len(), shown.len() - '\u{202F}'.len_utf8()];
    assert_eq!(copied(shown, &(0..shown.len()), &[], &pads), "hi @Jordan Park");
  }

  #[test]
  fn copy_keeps_a_narrow_no_break_space_that_is_not_mention_padding() {
    let shown = "a\u{202F}b";
    assert_eq!(copied(shown, &(0..shown.len()), &[], &[]), shown);
    let mixed = "a\u{202F}b\u{202F}c";
    let pads = ["a\u{202F}b".len()];
    assert_eq!(copied(mixed, &(0..mixed.len()), &[], &pads), "a\u{202F}bc");
  }

  #[test]
  fn copy_restores_a_custom_emoji_shortcode() {
    let shown = "ship \u{2003} today";
    let slot = "ship ".len().."ship \u{2003}".len();
    let emoji = [(slot.clone(), SharedString::from(":launch:"))];
    assert_eq!(copied(shown, &(0..shown.len()), &emoji, &[]), "ship :launch: today");
    assert_eq!(copied(shown, &slot, &emoji, &[]), ":launch:");
  }

  #[test]
  fn an_empty_range_copies_nothing() {
    assert_eq!(copied("hello", &(2..2), &[], &[]), "");
  }
}
