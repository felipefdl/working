//! Insert link: the small popover over a composer that puts a labeled link in its text, as Google Chat's own does.
//! The link goes in as the marker `[label](address)`, which the core reads on send like `*bold*`
//! (`gchat_core::typed_links`). What the two fields make, and which marker the caret is on, is plain code here
//! with tests (`decide`, `link_at`).

use std::ops::Range;

use gchat_core::{Chip, link_address, typed_links};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::conversation::ConversationView;
use crate::conversation_info::{field, labeled};
use crate::theme::{BORDER, POPOVER, RADIUS_LG, TEXT, rgb};
use crate::ui::{plain_button, primary_button};

/// What the dialog's Text and Link put in the composer, or None while Insert cannot act. Both are trimmed. A link
/// whose Text is empty or its own address goes in as the address alone; any other goes in as `[label](address)`, only
/// when the core reads that back as this one link (a `]` in the label would end it early). An empty Link takes the
/// link off a marker being changed (`changing`), leaving its text.
pub fn decide(text: &str, url: &str, changing: bool) -> Option<String> {
  let label = text.trim();
  if url.trim().is_empty() {
    return (changing && !label.is_empty()).then(|| label.to_string());
  }
  let address = link_address(url)?;
  if label.is_empty() || label == address {
    return Some(address);
  }
  let marker = format!("[{label}]({address})");
  let reads_back = matches!(
    typed_links(&marker, &[]).as_slice(),
    [link] if link.range == (0..marker.len())
      && marker.get(link.label.clone()) == Some(label)
      && marker.get(link.url.clone()) == Some(address.as_str())
  );
  reads_back.then_some(marker)
}

/// The link marker the composer's `selection` is on, in its `text` with its `chips`: the marker's range, and its
/// label and address as typed. A caret is on a marker inside it or right at its end; a selection, inside it.
pub fn link_at(text: &str, chips: &[Chip], selection: &Range<usize>) -> Option<(Range<usize>, (String, String))> {
  typed_links(text, chips).into_iter().find_map(|link| {
    let on = if selection.is_empty() {
      link.range.start < selection.start && selection.end <= link.range.end
    } else {
      link.range.start <= selection.start && selection.end <= link.range.end
    };
    let fields = (text.get(link.label)?.to_string(), text.get(link.url)?.to_string());
    on.then_some((link.range, fields))
  })
}

/// The open dialog of one composer.
pub struct LinkPrompt {
  pub in_thread: bool,
  /// The composer's range Insert takes the place of: its selection as the dialog opened, or the link marker it
  /// changes.
  pub range: Range<usize>,
  /// The dialog changes the link marker over `range`.
  pub changing: bool,
  text: Entity<InputState>,
  url: Entity<InputState>,
  /// Holds the dialog's focus trap, so Tab stays in it.
  focus: FocusHandle,
  _subs: Vec<Subscription>,
}

impl LinkPrompt {
  /// The dialog with its fields filled. The keyboard goes to Link when Text has something or a link is being changed,
  /// else to Text; changing a link selects its whole address, so typing replaces it.
  pub fn new(
    in_thread: bool,
    range: Range<usize>,
    changing: bool,
    (label, url): (String, String),
    window: &mut Window,
    cx: &mut Context<ConversationView>,
  ) -> Self {
    let filled = !label.is_empty();
    let text = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder(tr!("conversation.link_text"))
        .default_value(label)
    });
    let url = cx.new(|cx| {
      InputState::new(window, cx)
        .placeholder(tr!("conversation.link"))
        .default_value(url)
    });
    let on_event =
      |this: &mut ConversationView, event: &InputEvent, window: &mut Window, cx: &mut Context<ConversationView>| {
        match event {
          InputEvent::Change => cx.notify(),
          InputEvent::PressEnter { .. } => this.insert_link(window, cx),
          _ => {},
        }
      };
    let subs = vec![
      cx.subscribe_in(&text, window, move |this, _, event, window, cx| {
        on_event(this, event, window, cx)
      }),
      cx.subscribe_in(&url, window, move |this, _, event, window, cx| {
        on_event(this, event, window, cx)
      }),
    ];
    // Once the key or click that opened it is over, which would otherwise leave the keyboard with the composer.
    let first = if filled || changing {
      url.clone()
    } else {
      text.clone()
    };
    window.defer(cx, move |window, cx| {
      first.update(cx, |state, cx| {
        state.focus(window, cx);
        if changing {
          state.select_all(window, cx);
        }
      })
    });
    Self {
      in_thread,
      range,
      changing,
      text,
      url,
      focus: cx.focus_handle(),
      _subs: subs,
    }
  }

  /// What Insert would put in the composer now.
  pub fn decided(&self, cx: &App) -> Option<String> {
    decide(&self.text.read(cx).value(), &self.url.read(cx).value(), self.changing)
  }

  /// The dialog, to sit above its composer.
  pub fn render(&self, cx: &mut Context<ConversationView>) -> impl IntoElement + use<> {
    let enabled = self.decided(cx).is_some();
    let id = usize::from(self.in_thread);
    let input = |state: &Entity<InputState>| field().child(Input::new(state).appearance(false).bordered(false));
    v_flex()
      .id(("link-prompt", id))
      .w(px(360.))
      .rounded(RADIUS_LG)
      .bg(rgb(POPOVER))
      .border_1()
      .border_color(rgb(BORDER))
      .shadow_lg()
      .overflow_hidden()
      .text_color(rgb(TEXT))
      .occlude()
      .on_action(cx.listener(|this, _: &Escape, window, cx| {
        this.close_link(true, window, cx);
        cx.stop_propagation();
      }))
      .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_link(false, window, cx)))
      .child(
        v_flex()
          .px_4()
          .pt_4()
          .pb_3()
          .gap_3()
          .child(labeled(tr!("conversation.link_text"), input(&self.text)))
          .child(labeled(tr!("conversation.link"), input(&self.url))),
      )
      .child(
        h_flex()
          .h(px(52.))
          .px_3()
          .gap_2()
          .items_center()
          .justify_end()
          .border_t_1()
          .border_color(rgb(BORDER))
          .child(
            plain_button(("link-prompt-cancel", id), tr!("common.cancel"))
              .on_click(cx.listener(|this, _, window, cx| this.close_link(true, window, cx))),
          )
          .child(
            primary_button(("link-prompt-insert", id), tr!("conversation.insert"), enabled).when(enabled, |button| {
              button.on_click(cx.listener(|this, _, window, cx| this.insert_link(window, cx)))
            }),
          ),
      )
      .focus_trap(("link-prompt-trap", id), &self.focus)
  }
}

#[cfg(test)]
mod tests {
  use super::{decide, link_at};

  #[test]
  fn text_and_address_make_a_marker_with_the_address_the_core_sends() {
    assert_eq!(
      decide(" the plan ", "example.com/plan", false),
      Some("[the plan](https://example.com/plan)".to_string())
    );
    assert_eq!(
      decide("write me", "mailto:jpark@example.com", false),
      Some("[write me](mailto:jpark@example.com)".to_string())
    );
  }

  #[test]
  fn a_link_whose_text_is_its_address_is_plain_text() {
    assert_eq!(decide("", "example.com", false), Some("https://example.com".to_string()));
    assert_eq!(
      decide("https://example.com", " https://example.com ", false),
      Some("https://example.com".to_string())
    );
  }

  #[test]
  fn an_empty_address_takes_a_link_off_only_while_changing_one() {
    assert_eq!(decide("the plan", "", true), Some("the plan".to_string()));
    assert_eq!(decide("the plan", "", false), None);
    assert_eq!(decide("", " ", true), None);
  }

  #[test]
  fn an_address_or_a_label_the_core_would_not_read_keeps_insert_off() {
    assert_eq!(decide("the plan", "example.com/a plan", false), None);
    assert_eq!(decide("the plan", "https://", false), None);
    assert_eq!(decide("a](b", "example.com", false), None, "a label that ends the marker early");
  }

  #[test]
  fn an_address_of_any_other_scheme_keeps_insert_off() {
    assert_eq!(decide("the plan", "ftp://example.com/plan", false), None);
    assert_eq!(decide("run", "javascript:alert(1)", false), None);
    assert_eq!(decide("", "file:///etc/passwd", false), None);
    assert_eq!(decide("the plan", "data:text/html,hi", true), None);
    assert_eq!(
      decide("call me", "tel:+15551234567", false),
      Some("[call me](tel:+15551234567)".to_string())
    );
  }

  #[test]
  fn the_marker_under_the_caret_or_the_selection_is_found() {
    let text = "see [the plan](example.com/plan) now";
    let found = Some((4..32, ("the plan".to_string(), "example.com/plan".to_string())));
    assert_eq!(link_at(text, &[], &(8..8)), found, "inside the label");
    assert_eq!(link_at(text, &[], &(32..32)), found, "right at its end");
    assert_eq!(link_at(text, &[], &(5..13)), found, "the label selected");
    assert_eq!(link_at(text, &[], &(4..32)), found, "the whole marker selected");
    assert_eq!(link_at(text, &[], &(4..4)), None, "right before it");
    assert_eq!(link_at(text, &[], &(0..8)), None, "a selection that starts outside");
    assert_eq!(link_at(text, &[], &(34..34)), None);
  }
}
