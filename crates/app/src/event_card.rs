//! An event's card: what it is, when, where, who is invited, and what can be done with it. It floats beside the event
//! it is about (`calendar_layout::card_place`), over the whole window; a press outside closes it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gchat_core::{Calendar, CalendarEvent, Command, EditScope, EventKind, Guest, Reminder, Rsvp, Visibility};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::calendar::{CardSpot, ask_scope};
use crate::calendar_layout::{CARD_MARGIN, Rect, card_place, when_line};
use crate::conv_list::hint;
use crate::menu::{self, MenuItem};
use crate::store::Store;
use crate::theme::{
  ACCENT, ACCENT_BG, BG, BORDER, FONT_MD, FONT_SM, FONT_TITLE, FONT_XS, GREEN, MUTED, POPOVER, RADIUS_LG, RADIUS_XS,
  RED, ROW_HOVER, TEXT, data_color, rgb,
};
use crate::ui::{Icon, icon};

const WIDTH: f32 = 380.0;
/// Guests listed before the rest are counted.
const GUESTS_SHOWN: usize = 8;

pub enum CardEvent {
  Close,
  /// Edit the event, or with `EditScope::All` its whole series.
  Edit(EditScope),
}

pub struct EventCard {
  store: Entity<Store>,
  event: CalendarEvent,
  calendar: Option<Calendar>,
  /// The color the event is painted in.
  color: u32,
  /// The piece of the event the card stays beside, and where it is drawn.
  spot: Rc<RefCell<CardSpot>>,
  /// The card's size as last drawn; `None` before its first frame.
  size: Rc<Cell<Option<Size<Pixels>>>>,
  /// Has the keyboard while the card is open, and keeps Tab inside it.
  focus: FocusHandle,
}

impl EventEmitter<CardEvent> for EventCard {}

/// A line of the card: an icon, then what it says.
fn line(glyph: Icon) -> Div {
  h_flex()
    .gap_3()
    .items_start()
    .child(div().h(px(20.)).flex().items_center().child(icon(glyph, 16., MUTED)))
}

fn body(text: impl Into<SharedString>) -> Div {
  div()
    .flex_1()
    .min_w_0()
    .text_size(FONT_MD)
    .line_height(px(20.))
    .text_color(rgb(TEXT))
    .child(text.into())
}

fn action(id: &'static str, glyph: Icon, tip: &'static str) -> Stateful<Div> {
  div()
    .id(id)
    .size(px(30.))
    .flex()
    .items_center()
    .justify_center()
    .rounded_full()
    .cursor_pointer()
    .hover(|style| style.bg(rgb(ROW_HOVER)))
    .tooltip(hint(tip))
    .child(icon(glyph, 16., TEXT))
}

/// `3 guests: 2 yes, 1 awaiting`.
fn guest_summary(guests: &[Guest]) -> String {
  let (mut yes, mut no, mut maybe, mut awaiting) = (0_usize, 0_usize, 0_usize, 0_usize);
  for guest in guests {
    match guest.rsvp {
      Rsvp::Accepted => yes += 1,
      Rsvp::Declined => no += 1,
      Rsvp::Tentative => maybe += 1,
      Rsvp::NeedsAction => awaiting += 1,
    }
  }
  let parts: Vec<_> = [
    (yes, "calendar.guests_yes"),
    (no, "calendar.guests_no"),
    (maybe, "calendar.guests_maybe"),
    (awaiting, "calendar.guests_awaiting"),
  ]
  .into_iter()
  .filter(|(count, _)| *count > 0)
  .map(|(count, key)| tr!(key, count = count))
  .collect();
  trn!("calendar.guests", guests.len(), responses = parts.join(", "))
}

fn reminder_text(reminder: Reminder) -> Option<String> {
  let Reminder::Minutes(minutes) = reminder else {
    return None;
  };
  Some(crate::calendar_layout::reminder_time(minutes))
}

impl EventCard {
  pub fn new(
    store: Entity<Store>,
    event: CalendarEvent,
    calendar: Option<Calendar>,
    color: u32,
    spot: Rc<RefCell<CardSpot>>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    Self {
      store,
      event,
      calendar,
      color,
      spot,
      size: Rc::default(),
      focus,
    }
  }

  pub const fn event(&self) -> &CalendarEvent {
    &self.event
  }

  /// The user organizes it and others are invited: deleting it can email them.
  fn hosts_guests(&self) -> bool {
    let mine = self.event.guests.iter().any(|guest| guest.me && guest.organizer);
    mine && self.event.guests.iter().any(|guest| !guest.me)
  }

  fn delete(&self, scope: EditScope, notify: bool, cx: &mut Context<Self>) {
    let command = Command::DeleteEvent {
      calendar_id: self.event.calendar_id.clone(),
      event_id: self.event.id.clone(),
      scope,
      notify,
    };
    self.store.update(cx, |store, cx| store.write_calendar(command, cx));
    cx.emit(CardEvent::Close);
  }

  fn respond(&self, rsvp: Rsvp, scope: EditScope, cx: &mut Context<Self>) {
    let command = Command::RespondEvent {
      calendar_id: self.event.calendar_id.clone(),
      event_id: self.event.id.clone(),
      scope,
      rsvp,
    };
    self.store.update(cx, |store, cx| store.write_calendar(command, cx));
    cx.emit(CardEvent::Close);
  }

  /// Deletes after asking what a recurring event needs (this one or all) and what an event with guests needs (email
  /// them or not).
  fn ask_delete(&self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
    let (card, hosts) = (cx.entity(), self.hosts_guests());
    ask_scope(&self.event, at, window, cx, move |scope, window, cx| {
      if !hosts {
        card.update(cx, |this, cx| this.delete(scope, false, cx));
        return;
      }
      let choice = |label: &'static str, notify: bool| {
        let card = card.clone();
        MenuItem::new(label, move |_, cx| card.update(cx, |this, cx| this.delete(scope, notify, cx)))
      };
      let items = vec![
        choice(tr!("calendar.delete_notify"), true),
        choice(tr!("calendar.delete_silent"), false),
      ];
      menu::show(at, items, window, cx);
    });
  }

  fn actions(&self, cx: &Context<Self>) -> Div {
    let link = self.event.link.clone();
    h_flex()
      .justify_end()
      .when(self.event.can_edit, |row| {
        row.child(action("event-edit", Icon::Pencil, tr!("common.edit")).on_mouse_down(
          MouseButton::Left,
          cx.listener(|this, event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let card = cx.entity();
            ask_scope(&this.event, event.position, window, cx, move |scope, _, cx| {
              card.update(cx, |_, cx| cx.emit(CardEvent::Edit(scope)));
            });
          }),
        ))
      })
      .when(self.event.can_delete, |row| {
        row.child(action("event-delete", Icon::Trash, tr!("common.delete")).on_mouse_down(
          MouseButton::Left,
          cx.listener(|this, event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.ask_delete(event.position, window, cx);
          }),
        ))
      })
      .when(!link.is_empty(), |row| {
        row.child(
          action("event-open", Icon::ExternalLink, tr!("calendar.open_google"))
            .on_click(move |_, _, cx| cx.open_url(&link)),
        )
      })
      .child(
        action("event-close", Icon::X, tr!("common.close"))
          .on_click(cx.listener(|_, _, _, cx| cx.emit(CardEvent::Close))),
      )
  }

  fn heading(&self) -> Div {
    let kind = match self.event.kind {
      EventKind::Event => None,
      EventKind::OutOfOffice => Some(tr!("calendar.out_of_office")),
      EventKind::FocusTime => Some(tr!("calendar.focus_time")),
      EventKind::WorkingLocation => Some(tr!("calendar.working_location")),
      EventKind::Birthday => Some(tr!("calendar.birthday")),
    };
    let when = when_line(&self.event);
    h_flex()
      .gap_3()
      .items_start()
      .child(
        div()
          .h(px(26.))
          .w(px(16.))
          .flex()
          .items_center()
          .child(div().size(px(14.)).rounded(RADIUS_XS).bg(data_color(self.color))),
      )
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .gap_0p5()
          .child(
            div()
              .text_size(FONT_TITLE)
              .line_height(px(26.))
              .text_color(rgb(TEXT))
              .child(crate::calendar_layout::event_title(&self.event.title).to_owned()),
          )
          .child(div().text_size(FONT_MD).text_color(rgb(MUTED)).child(when))
          .children(kind.map(|kind| div().text_size(FONT_SM).text_color(rgb(ACCENT)).child(kind))),
      )
  }

  fn meet(url: &str) -> Div {
    let (join, copy) = (url.to_string(), url.to_string());
    let shown = url.trim_start_matches("https://").to_string();
    line(Icon::Video).items_center().child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
          h_flex()
            .gap_1()
            .items_center()
            .child(
              div()
                .id("event-join")
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .rounded_full()
                .bg(rgb(ACCENT))
                .text_size(FONT_MD)
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(BG))
                .cursor_pointer()
                .hover(|style| style.opacity(0.9))
                .on_click(move |_, _, cx| crate::call::open(&join, cx))
                .child(tr!("calendar.join_google")),
            )
            .child(
              action("event-copy-meet", Icon::Copy, tr!("calendar.copy_meeting_link"))
                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))),
            ),
        )
        .child(div().truncate().text_size(FONT_SM).text_color(rgb(MUTED)).child(shown)),
    )
  }

  fn guests(&self) -> Div {
    let guests = &self.event.guests;
    let mut list = v_flex().flex_1().min_w_0().child(body(guest_summary(guests)));
    for guest in guests.iter().take(GUESTS_SHOWN) {
      let name = if guest.name.is_empty() {
        guest.email.clone()
      } else {
        guest.name.clone()
      };
      let mark = match guest.rsvp {
        Rsvp::Accepted => icon(Icon::Check, 13., GREEN).into_any_element(),
        Rsvp::Declined => icon(Icon::X, 13., RED).into_any_element(),
        Rsvp::Tentative => div().text_size(FONT_SM).text_color(rgb(MUTED)).child("?").into_any_element(),
        Rsvp::NeedsAction => div().into_any_element(),
      };
      list = list.child(
        h_flex()
          .h(px(24.))
          .gap_2()
          .items_center()
          .child(div().w(px(14.)).flex().justify_center().child(mark))
          .child(div().min_w_0().truncate().text_size(FONT_MD).text_color(rgb(TEXT)).child(name))
          .when(guest.organizer, |row| {
            row.child(
              div()
                .flex_shrink_0()
                .text_size(FONT_XS)
                .text_color(rgb(MUTED))
                .child(tr!("calendar.organizer")),
            )
          })
          .when(guest.optional, |row| {
            row.child(
              div()
                .flex_shrink_0()
                .text_size(FONT_XS)
                .text_color(rgb(MUTED))
                .child(tr!("calendar.optional")),
            )
          }),
      );
    }
    if guests.len() > GUESTS_SHOWN {
      list = list.child(
        div()
          .h(px(24.))
          .pl(px(22.))
          .flex()
          .items_center()
          .text_size(FONT_SM)
          .text_color(rgb(MUTED))
          .child(tr!("calendar.more_guests", count = guests.len() - GUESTS_SHOWN)),
      );
    }
    line(Icon::Users).child(list)
  }

  /// Where it is kept, and what the calendar shows of it.
  fn calendar_line(&self) -> Div {
    let mut parts = Vec::new();
    if let Some(calendar) = &self.calendar {
      parts.push(calendar.name.clone());
    }
    if !self.event.organizer.is_empty() && self.event.guests.is_empty() && self.calendar.is_none() {
      parts.push(self.event.organizer.clone());
    }
    if !self.event.busy && !self.event.all_day {
      parts.push(tr!("calendar.free").into());
    }
    if self.event.visibility == Visibility::Private {
      parts.push(tr!("calendar.private").into());
    }
    line(Icon::Calendar).child(body(parts.join(" ⋅ ")))
  }

  /// The user's answer to the invitation: the one given is marked, and a press changes it.
  fn answer(&self, cx: &Context<Self>) -> Div {
    let given = self.event.my_rsvp;
    let choice = |id: &'static str, label: &'static str, rsvp: Rsvp| {
      let on = given == Some(rsvp);
      div()
        .id(id)
        .h(px(30.))
        .px_3()
        .flex()
        .items_center()
        .rounded_full()
        .text_size(FONT_MD)
        .cursor_pointer()
        .when(on, |choice| choice.bg(rgb(ACCENT_BG)).text_color(rgb(ACCENT)))
        .when(!on, |choice| {
          choice
            .border_1()
            .border_color(rgb(BORDER))
            .text_color(rgb(TEXT))
            .hover(|style| style.bg(rgb(ROW_HOVER)))
        })
        .on_mouse_down(
          MouseButton::Left,
          cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let card = cx.entity();
            ask_scope(&this.event, event.position, window, cx, move |scope, _, cx| {
              card.update(cx, |this, cx| this.respond(rsvp, scope, cx));
            });
          }),
        )
        .child(label)
    };
    h_flex()
      .pt_3()
      .gap_2()
      .items_center()
      .border_t_1()
      .border_color(rgb(BORDER))
      .child(
        div()
          .flex_1()
          .text_size(FONT_MD)
          .text_color(rgb(MUTED))
          .child(tr!("calendar.going")),
      )
      .child(choice("event-yes", tr!("calendar.yes"), Rsvp::Accepted))
      .child(choice("event-no", tr!("calendar.no"), Rsvp::Declined))
      .child(choice("event-maybe", tr!("calendar.maybe"), Rsvp::Tentative))
  }
}

impl Render for EventCard {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let event = &self.event;
    let viewport = window.viewport_size();
    let max_height = (viewport.height - px(2. * CARD_MARGIN)).max(px(200.));
    let room = (viewport.width.as_f32(), viewport.height.as_f32());
    // Before its first frame the card's height is unknown: the window's snap keeps that frame inside it.
    let height = self.size.get().map_or(0., |size| size.height.as_f32());
    let (x, y) = match self.spot.borrow().bounds {
      // Its event is not drawn yet (a reminder's): the middle of the window until it is.
      None => ((room.0 - WIDTH) / 2., (room.1 - height) / 2.),
      Some(drawn) => {
        let event = Rect {
          x: drawn.origin.x.as_f32(),
          y: drawn.origin.y.as_f32(),
          width: drawn.size.width.as_f32(),
          height: drawn.size.height.as_f32(),
        };
        card_place(event, (WIDTH, height), room)
      },
    };
    let size = self.size.clone();
    let measure = canvas(
      move |bounds, window, _| {
        if size.get() != Some(bounds.size) {
          size.set(Some(bounds.size));
          window.on_next_frame(|window, _| window.refresh());
        }
      },
      |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    let details = v_flex()
      .id("event-details")
      .px_4()
      .pb_4()
      .gap_3()
      .overflow_y_scroll()
      .child(self.heading())
      .when(event.series.is_some(), |card| {
        card.child(line(Icon::Repeat).child(body(tr!("calendar.repeats"))))
      })
      .children(event.meet_url.as_deref().map(Self::meet))
      .when(!event.location.is_empty(), |card| {
        card.child(line(Icon::MapPin).child(body(event.location.clone())))
      })
      .when(!event.guests.is_empty(), |card| card.child(self.guests()))
      .when(!event.description.is_empty(), |card| {
        card.child(line(Icon::Text).child(body(event.description.clone())))
      })
      .children(reminder_text(event.reminder).map(|text| line(Icon::Bell).child(body(text))))
      .child(self.calendar_line())
      .when(event.my_rsvp.is_some(), |card| card.child(self.answer(cx)));

    div()
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .occlude()
      .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(CardEvent::Close)))
      .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.emit(CardEvent::Close)))
      // The card has the keyboard, so the calendar's keys no longer see Escape.
      .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
        if event.keystroke.key == "escape" {
          cx.emit(CardEvent::Close);
          cx.stop_propagation();
        }
      }))
      .child(
        anchored()
          .position(point(px(x), px(y)))
          .snap_to_window_with_margin(px(CARD_MARGIN))
          .child(
            v_flex()
              .w(px(WIDTH))
              .max_h(max_height)
              .rounded(RADIUS_LG)
              .bg(rgb(POPOVER))
              .border_1()
              .border_color(rgb(BORDER))
              .shadow_lg()
              .overflow_hidden()
              .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
              .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
              .child(measure)
              .child(self.actions(cx).px_2().pt_2().bg(rgb(POPOVER)))
              .child(details),
          ),
      )
      .focus_trap("event-card", &self.focus)
  }
}
