//! What the Meet view shows under its toolbar: the Meetings tab (the day, its week, and its meetings), the Calls tab (the
//! people to call), and the card with the link of a meeting made for later, drawn over them.

use std::ops::Range;

use gchat_core::Calendar;
use gpui_kit::component::date_picker::DatePicker;
use gpui_kit::component::input::Input;
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::civil::Date;

use crate::calendar::{CalendarView, round_button};
use crate::calendar_layout::today;
use crate::conv_list::hint;
use crate::meet::{MeetView, new_button, solid_button};
use crate::meet_logic::{bulk_choices, empty_title, week_of};
use crate::settings::Settings;
use crate::theme::{
  ACCENT, ACCENT_BG, BG, BORDER, FIELD, FONT_LG, FONT_MD, FONT_SM, FONT_TITLE, FONT_XL, FONT_XS, MUTED, POPOVER,
  RADIUS_LG, RADIUS_MD, RADIUS_XS, ROW_GAP, ROW_HOVER, ROW_SELECTED, TEXT, WHITE, data_color, ink_on, rgb,
};
use crate::ui::{Icon, appear, avatar, icon};

/// Widest the day row and the list get, so that a wide window does not pull them apart.
const CONTENT_WIDTH: f32 = 880.0;
/// Least height of what is under the day row and the calendar picker: in a short window the picker gives way, and
/// scrolls.
const LIST_MIN_HEIGHT: f32 = 120.0;
/// Widest the Calls tab gets.
const CALLS_WIDTH: f32 = 560.0;
/// The date and its calendar icon, which open the date picker.
const DATE_WIDTH: f32 = 164.0;
/// One day of the week strip.
const DAY_WIDTH: f32 = 38.0;
/// One person of the Calls list, with the air around its row.
const PERSON_HEIGHT: f32 = 56.0;
const CARD_WIDTH: f32 = 400.0;

impl MeetView {
  // The Meetings tab.

  pub(crate) fn meetings_body(&self, cx: &Context<Self>) -> Div {
    let loaded = self.store.read(cx).meet.loaded;
    // While the day is on its way, the toolbar says so and the list holds back: it is not empty yet.
    let below = if self.meetings.is_empty() {
      loaded.then(|| self.empty_state(cx).into_any_element())
    } else {
      Some(self.meeting_list().into_any_element())
    };
    div().size_full().flex().justify_center().child(
      v_flex()
        .size_full()
        .max_w(px(CONTENT_WIDTH))
        .child(self.day_row(cx))
        .when(self.calendars_open, |body| body.child(self.calendar_picker(cx)))
        .child(v_flex().flex_1().min_h(px(LIST_MIN_HEIGHT)).children(below)),
    )
  }

  /// Which calendars feed the meetings list: the same hide list as the Calendar view.
  fn calendar_picker(&self, cx: &Context<Self>) -> impl IntoElement {
    let calendars = self.store.read(cx).calendar.calendars.clone();
    let hidden = cx.global::<Settings>().calendar_hidden.clone();
    let (mine, others): (Vec<&Calendar>, Vec<&Calendar>) =
      calendars.iter().partition(|calendar| calendar.access.can_write());
    let ids: Vec<String> = calendars.iter().map(|calendar| calendar.id.clone()).collect();
    let (can_select, can_deselect) = bulk_choices(&ids, &hidden);
    let shown_ids = ids.clone();
    appear(
      "meet-calendars",
      v_flex()
        .id("meet-calendar-picker")
        .mx_4()
        .mb_2()
        .p_2()
        .gap_1()
        .max_h(px(280.))
        .overflow_y_scroll()
        .rounded(RADIUS_LG)
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(POPOVER))
        .child(
          h_flex()
            .flex_shrink_0()
            .h(px(26.))
            .px_2()
            .gap_2()
            .items_center()
            .child(
              div()
                .flex_1()
                .text_size(FONT_SM)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(tr!("calendar.meet.calendars")),
            )
            .child(Self::calendar_action(
              "meet-calendars-all",
              tr!("calendar.meet.select_all"),
              can_select,
              move |_, _, cx| CalendarView::set_calendars_hidden(&shown_ids, false, cx),
            ))
            .child(Self::calendar_action(
              "meet-calendars-none",
              tr!("calendar.meet.deselect_all"),
              can_deselect,
              move |_, _, cx| CalendarView::set_calendars_hidden(&ids, true, cx),
            )),
        )
        .when(!mine.is_empty(), |panel| {
          panel.child(Self::calendar_list(tr!("calendar.my_calendars"), &mine, &hidden))
        })
        .when(!others.is_empty(), |panel| {
          panel.child(Self::calendar_list(tr!("calendar.other_calendars"), &others, &hidden))
        }),
    )
  }

  /// Select all or Deselect all. Both always show, so neither moves under the pointer; one with nothing to change is
  /// dimmed and takes no click.
  fn calendar_action(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
  ) -> Stateful<Div> {
    div()
      .id(id)
      .px_2()
      .h(px(26.))
      .flex()
      .items_center()
      .rounded(RADIUS_MD)
      .text_size(FONT_SM)
      .text_color(rgb(if enabled { ACCENT } else { MUTED }))
      .when(enabled, |button| {
        button
          .cursor_pointer()
          .hover(|style| style.bg(rgb(ROW_HOVER)))
          .on_click(on_click)
      })
      .when(!enabled, |button| button.opacity(0.6))
      .child(label)
  }

  fn calendar_list(name: &'static str, calendars: &[&Calendar], hidden: &[String]) -> Div {
    let mut list = v_flex().flex_shrink_0().gap(ROW_GAP).child(
      div()
        .h(px(26.))
        .px_2()
        .flex()
        .items_center()
        .text_size(FONT_SM)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(MUTED))
        .child(name),
    );
    for calendar in calendars {
      let checked = !hidden.contains(&calendar.id);
      let id = calendar.id.clone();
      list = list.child(
        h_flex()
          .id(SharedString::from(format!("meet-calendar-{}", calendar.id)))
          .h(px(30.))
          .px_2()
          .gap_2p5()
          .items_center()
          .rounded(RADIUS_MD)
          .cursor_pointer()
          .hover(|style| style.bg(rgb(ROW_HOVER)))
          .on_click(move |_, _, cx| CalendarView::toggle_calendar(&id, cx))
          .child(
            div()
              .size(px(16.))
              .flex()
              .flex_shrink_0()
              .items_center()
              .justify_center()
              .rounded(RADIUS_XS)
              .border_2()
              .border_color(data_color(calendar.color))
              .when(checked, |bx| {
                bx.bg(data_color(calendar.color))
                  .child(icon(Icon::Check, 12., WHITE).text_color(ink_on(calendar.color)))
              }),
          )
          .child(
            div()
              .flex_1()
              .min_w_0()
              .truncate()
              .text_size(FONT_MD)
              .text_color(rgb(TEXT))
              .child(calendar.name.clone()),
          ),
      );
    }
    list
  }

  /// The date on the left, with the date picker behind it, and the week on the right.
  fn day_row(&self, cx: &Context<Self>) -> Div {
    let week = week_of(self.day);
    h_flex()
      .w_full()
      .flex_shrink_0()
      .px_4()
      .py_3()
      .gap_0p5()
      .items_center()
      .child(
        div()
          .w(px(DATE_WIDTH))
          .flex_shrink_0()
          .child(DatePicker::new(&self.picker).appearance(false)),
      )
      .child(div().flex_1())
      .child(
        round_button("meet-week-previous", Icon::ChevronLeft)
          .tooltip(hint(tr!("calendar.meet.previous_week")))
          .on_click(cx.listener(|this, _, window, cx| this.step_week(false, window, cx))),
      )
      .children(week.into_iter().enumerate().map(|(ix, day)| self.day_cell(ix, day, cx)))
      .child(
        round_button("meet-week-next", Icon::ChevronRight)
          .tooltip(hint(tr!("calendar.meet.next_week")))
          .on_click(cx.listener(|this, _, window, cx| this.step_week(true, window, cx))),
      )
  }

  /// A day of the week strip: the weekday over the day number. The selected day is filled and today is ringed, its
  /// weekday in the accent color.
  fn day_cell(&self, ix: usize, day: Date, cx: &Context<Self>) -> Stateful<Div> {
    let (selected, now) = (day == self.day, day == today());
    v_flex()
      .id(("meet-day", ix))
      .w(px(DAY_WIDTH))
      .py_1()
      .gap_0p5()
      .flex_shrink_0()
      .items_center()
      .rounded(RADIUS_LG)
      .cursor_pointer()
      .when(!selected, |cell| cell.hover(|style| style.bg(rgb(ROW_HOVER))))
      .on_click(cx.listener(move |this, _, window, cx| this.go_to(day, window, cx)))
      .child(
        div()
          .text_size(FONT_XS)
          .text_color(rgb(if now { ACCENT } else { MUTED }))
          .when(now, |label| label.font_weight(FontWeight::MEDIUM))
          .child(crate::dates::weekday(day)),
      )
      .child(
        div()
          .size(px(28.))
          .flex()
          .items_center()
          .justify_center()
          .rounded_full()
          .text_size(FONT_MD)
          .text_color(rgb(TEXT))
          .when(now && !selected, |number| {
            number.border_1().border_color(rgb(ACCENT)).text_color(rgb(ACCENT))
          })
          .when(selected, |number| number.bg(rgb(ACCENT)).text_color(rgb(BG)))
          .child(day.day().to_string()),
      )
  }

  /// The day's meetings, a row each: the time over the title. A click joins.
  fn meeting_list(&self) -> Stateful<Div> {
    let mut list = v_flex()
      .id("meet-list")
      .flex_1()
      .min_h_0()
      .px_4()
      .pb_4()
      .gap_1()
      .overflow_y_scroll();
    for (ix, meeting) in self.meetings.iter().enumerate() {
      let url = meeting.url.clone();
      list = list.child(
        h_flex()
          .id(("meeting", ix))
          .w_full()
          .flex_shrink_0()
          .min_h(px(60.))
          .px_3()
          .py_2()
          .gap_3()
          .items_center()
          .rounded(RADIUS_LG)
          .cursor_pointer()
          .hover(|style| style.bg(rgb(ROW_HOVER)))
          .tooltip(hint(tr!("calendar.meet.join_meeting")))
          .on_click(move |_, _, cx| crate::call::open(&url, cx))
          .child(
            div()
              .size(px(40.))
              .flex()
              .flex_shrink_0()
              .items_center()
              .justify_center()
              .rounded_full()
              .bg(rgb(ACCENT_BG))
              .child(icon(Icon::Video, 18., ACCENT)),
          )
          .child(
            v_flex()
              .flex_1()
              .min_w_0()
              .gap_0p5()
              .child(div().text_size(FONT_SM).text_color(rgb(MUTED)).child(meeting.when.clone()))
              .child(
                div()
                  .truncate()
                  .text_size(FONT_LG)
                  .text_color(rgb(TEXT))
                  .child(meeting.title.clone()),
              ),
          ),
      );
    }
    list
  }

  /// What the list says when it has no meetings, with the way to make one. While calendars are hidden it says so: the
  /// day may have meetings on those.
  fn empty_state(&self, cx: &Context<Self>) -> Stateful<Div> {
    let store = self.store.read(cx);
    let busy = store.meet.creating.is_some();
    let ids: Vec<String> = store.calendar.calendars.iter().map(|calendar| calendar.id.clone()).collect();
    let (title, advice) = match bulk_choices(&ids, &cx.global::<Settings>().calendar_hidden) {
      (true, false) => (tr!("calendar.meet.no_calendars").into(), tr!("calendar.meet.choose_calendars")),
      (true, true) => (
        tr!("calendar.meet.no_meetings_selected").into(),
        tr!("calendar.meet.choose_more_calendars"),
      ),
      (false, _) => (empty_title(self.day, today()), tr!("calendar.meet.free_time")),
    };
    // Auto margins center the text while it fits, and leave its top in reach of the scroll when it does not.
    v_flex().id("meet-empty").flex_1().min_h_0().overflow_y_scroll().child(
      v_flex()
        .my_auto()
        .flex_shrink_0()
        .px_6()
        .gap_2()
        .items_center()
        .text_center()
        .child(div().text_size(FONT_TITLE).text_color(rgb(TEXT)).child(title))
        .child(div().text_size(FONT_LG).text_color(rgb(MUTED)).child(advice))
        .child(div().pt_2().child(new_button("meet-new-empty", cx.entity(), busy))),
    )
  }

  // The Calls tab.

  pub(crate) fn calls_body(&self, cx: &Context<Self>) -> Div {
    let ready = self.picked.is_some() && self.store.read(cx).meet.calling.is_none();
    let field = h_flex()
      .flex_1()
      .min_w_0()
      .h(px(40.))
      .px_3()
      .gap_2()
      .items_center()
      .rounded_full()
      .bg(rgb(FIELD))
      .child(icon(Icon::Search, 15., MUTED))
      .child(div().flex_1().child(Input::new(&self.search).appearance(false).bordered(false)));
    let call = solid_button("meet-call", Icon::Phone, tr!("calendar.meet.call"), ready).when(ready, |button| {
      button.on_click(cx.listener(|this, _, _, cx| this.call_picked(cx)))
    });
    let people = if self.people.is_empty() {
      div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED))
        .child(tr!("calendar.meet.no_matches"))
    } else {
      div().flex_1().min_h_0().child(
        uniform_list(
          "meet-people",
          self.people.len(),
          cx.processor(|this, visible: Range<usize>, _, cx| this.person_rows(visible, cx)),
        )
        .track_scroll(&self.people_scroll)
        .size_full(),
      )
    };
    div().size_full().flex().justify_center().child(
      v_flex()
        .size_full()
        .max_w(px(CALLS_WIDTH))
        .px_4()
        .py_4()
        .gap_3()
        .child(h_flex().gap_2().items_center().child(field).child(call))
        .child(people),
    )
  }

  /// The rows of the people list in `visible`: avatar, name, and email. A click picks the person, a second one calls.
  fn person_rows(&self, visible: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
    let images = self.store.read(cx).images.clone();
    let mut rows = Vec::with_capacity(visible.len());
    for ix in visible {
      let Some(user) = self.people.get(ix) else {
        break;
      };
      let picked = self.picked.as_deref() == Some(user.id.as_str());
      let id = user.id.clone();
      let row = h_flex()
        .id(("person", ix))
        .size_full()
        .px_3()
        .gap_3()
        .items_center()
        .rounded(RADIUS_LG)
        .cursor_pointer()
        .when(picked, |row| row.bg(rgb(ROW_SELECTED)))
        .when(!picked, |row| row.hover(|style| style.bg(rgb(ROW_HOVER))))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
          this.picked = Some(id.clone());
          if event.click_count() >= 2 {
            this.call_picked(cx);
          }
          cx.notify();
        }))
        .child(avatar(&images, cx, user.avatar_url.as_deref(), None, &user.name, 36.))
        .child(
          v_flex()
            .min_w_0()
            .child(
              div()
                .truncate()
                .text_size(FONT_LG)
                .text_color(rgb(TEXT))
                .child(user.name.clone()),
            )
            .when(!user.email.is_empty(), |details| {
              details.child(
                div()
                  .truncate()
                  .text_size(FONT_SM)
                  .text_color(rgb(MUTED))
                  .child(user.email.clone()),
              )
            }),
        );
      rows.push(
        div()
          .id(("meet-person", ix))
          .h(px(PERSON_HEIGHT))
          .w_full()
          .py_0p5()
          .child(row)
          .into_any_element(),
      );
    }
    rows
  }

  // The link card.

  /// The card over the view that shows the link of a meeting made for later: copy it, or join the meeting.
  pub(crate) fn link_card(&self, url: &str, cx: &Context<Self>) -> AnyElement {
    let (copy, join) = (url.to_string(), url.to_string());
    let shown = url.trim_start_matches("https://").to_string();
    let copy_glyph = if self.copied { Icon::Check } else { Icon::Copy };
    let card = div()
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .flex()
      .items_center()
      .justify_center()
      .occlude()
      .on_mouse_down(
        MouseButton::Left,
        cx.listener(|this, _, window, cx| this.close_card(window, cx)),
      )
      .child(
        v_flex()
          .w(px(CARD_WIDTH))
          .p_4()
          .gap_3()
          .rounded(RADIUS_LG)
          .bg(rgb(POPOVER))
          .border_1()
          .border_color(rgb(BORDER))
          .shadow_lg()
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .child(
            h_flex()
              .items_center()
              .gap_2()
              .child(
                div()
                  .flex_1()
                  .text_size(FONT_XL)
                  .font_weight(FontWeight::MEDIUM)
                  .text_color(rgb(TEXT))
                  .child(tr!("calendar.meet.ready")),
              )
              .child(
                round_button("meet-card-close", Icon::X)
                  .tooltip(hint(tr!("common.close")))
                  .on_click(cx.listener(|this, _, window, cx| this.close_card(window, cx))),
              ),
          )
          .child(
            div()
              .text_size(FONT_MD)
              .text_color(rgb(MUTED))
              .child(tr!("calendar.meet.share_link")),
          )
          .child(
            h_flex()
              .h(px(40.))
              .pl_3()
              .pr_1()
              .gap_2()
              .items_center()
              .rounded(RADIUS_LG)
              .bg(rgb(FIELD))
              .child(
                div()
                  .flex_1()
                  .min_w_0()
                  .truncate()
                  .text_size(FONT_MD)
                  .text_color(rgb(TEXT))
                  .child(shown),
              )
              .child(
                round_button("meet-card-copy", copy_glyph)
                  .tooltip(hint(tr!("calendar.copy_meeting_link")))
                  .on_click(cx.listener(move |this, _, _, cx| this.copy_link(&copy, cx))),
              ),
          )
          .child(h_flex().justify_end().child(
            solid_button("meet-card-join", Icon::Video, tr!("calendar.meet.join_now"), true).on_click(cx.listener(
              move |this, _, window, cx| {
                crate::call::open(&join, cx);
                this.close_card(window, cx);
              },
            )),
          )),
      )
      .focus_trap("meet-card", &self.card_focus);
    crate::ui::appear("meet-link-card-in", card).into_any_element()
  }
}
