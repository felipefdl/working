//! Fixed-width, virtualized sidebar: New chat, Home, Mentions, Starred, Calendar, Meet, and Mail, then the sections in
//! the user's order (`Store::sections`), each folded header with its count of marked rows, each section's Unread
//! switch and its menu (`menu::section_items`). It scrolls to the row of the open view (a button's row or the open conversation's)
//! whenever a view is asked for or changes.

use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ThemeStyled as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gchat_core::{Group, Shortcut};

use crate::calendar::OpenCalendar;
use crate::conv_list::{hint, key_hint, name_tip};
use crate::emoji_font;
use crate::home::conversation_menu;
use crate::keys;
use crate::mail::OpenMail;
use crate::meet::OpenMeet;
use crate::menu;
use crate::new_chat::OpenNewChat;
use crate::settings::{Layout, Place, Settings};
use crate::store::{Section, SidebarItem, Store, View, notified_mark, shows_unread};
use crate::theme::{
  FONT_MD, FONT_SM, FONT_XS, MUTED, RADIUS_MD, ROW_HOVER, ROW_SELECTED, TEXT, TEXT_DIM, TEXT_STRONG, rgb,
};
use crate::ui::{Icon, count_badge, group_avatar, icon, mark_slot, muted_mark, switch};

const ROW_HEIGHT: f32 = 30.0;
const CONVERSATION_ROW: &str = "sidebar-conversation";
/// Center dots, mentions and counts on the same axis, with room for the widest badge ("99+").
const MARK_WIDTH: Pixels = px(32.);

/// The Google Chat layout's column. The window root draws it as a cached view, so it redraws itself whenever what it
/// draws changes: the store, the settings, an image arriving, or the shortcut modifier changing at the root.
pub struct Sidebar {
  store: Entity<Store>,
  scroll: UniformListScrollHandle,
  /// The view the list last scrolled to, and `Store::view_asks` then.
  followed: Option<(View, u64)>,
  _subs: [Subscription; 3],
}

impl Sidebar {
  pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
    let tick = store.read(cx).images.tick().clone();
    let subs = [
      cx.observe(&store, |_, _, cx| cx.notify()),
      cx.observe_global::<Settings>(|_, cx| cx.notify()),
      cx.observe(&tick, |_, _, cx| cx.notify()),
    ];
    Self {
      store,
      scroll: UniformListScrollHandle::new(),
      followed: None,
      _subs: subs,
    }
  }

  /// Scrolls to the open view's row whenever a view is asked for (`Store::view_asks`), also the one already on
  /// screen, and when the view changes, so a number key, stepping with the keys, or the switcher keeps it in view. A
  /// view without a row (its section folded, its button switched off) scrolls nothing.
  fn follow_open(&mut self, store: &Store) {
    if self
      .followed
      .as_ref()
      .is_some_and(|(view, asks)| *view == store.view && *asks == store.view_asks)
    {
      return;
    }
    if let Some(ix) = view_row(&store.sidebar, &store.view) {
      self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
    }
    self.followed = Some((store.view.clone(), store.view_asks));
  }

  fn rows(
    &mut self,
    range: Range<usize>,
    show_keys: bool,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Vec<AnyElement> {
    let navigation = |place: &Place, unread| {
      let key = if show_keys { key_hint(place, cx) } else { None };
      navigation_marks(key, unread)
    };
    let store = self.store.read(cx);
    let selected_home = store.view == View::Home;
    let selected_shortcut = match &store.view {
      View::Shortcut(shortcut) => Some(*shortcut),
      View::Home | View::Calendar | View::Meet | View::Mail | View::Conversation(_) => None,
    };
    let selected_calendar = store.view == View::Calendar;
    let selected_meet = store.view == View::Meet;
    let selected_mail = store.view == View::Mail;
    let selected_group = match &store.view {
      View::Conversation(id) => Some(id.clone()),
      View::Home | View::Shortcut(_) | View::Calendar | View::Meet | View::Mail => None,
    };
    let mut out = Vec::with_capacity(range.len());
    for ix in range {
      let Some(item) = store.sidebar.get(ix) else {
        break;
      };
      let row = div().id(("sb", ix)).h(px(ROW_HEIGHT)).w_full().px_2();
      let element = match item {
        SidebarItem::Home => {
          let store_handle = self.store.clone();
          row
            .child(
              item_frame(selected_home)
                .tooltip(hint(tr!("common.home")))
                .on_mouse_down(MouseButton::Right, menu::place_menu(&self.store, Place::Home))
                .on_click(move |_, _, cx| store_handle.update(cx, super::store::Store::go_home))
                .child(icon(Icon::House, 16., TEXT))
                .child(label(tr!("common.home"), false).flex_1())
                .child(navigation(&Place::Home, 0)),
            )
            .into_any_element()
        },
        SidebarItem::Shortcut(shortcut) => {
          let shortcut = *shortcut;
          let (glyph, name) = match shortcut {
            Shortcut::Mentions => (Icon::AtSign, tr!("common.mentions")),
            Shortcut::Starred => (Icon::Star, tr!("common.starred")),
          };
          let store_handle = self.store.clone();
          row
            .child(
              item_frame(selected_shortcut == Some(shortcut))
                .tooltip(hint(name))
                .on_mouse_down(MouseButton::Right, menu::place_menu(&self.store, shortcut.into()))
                .on_click(move |_, _, cx| store_handle.update(cx, |s, cx| s.open_shortcut(shortcut, cx)))
                .child(icon(glyph, 16., TEXT))
                .child(label(name, false).flex_1())
                .child(navigation(&shortcut.into(), 0)),
            )
            .into_any_element()
        },
        SidebarItem::Calendar => row
          .child(
            item_frame(selected_calendar)
              .tooltip(hint(tr!("common.calendar")))
              .on_mouse_down(MouseButton::Right, menu::place_menu(&self.store, Place::Calendar))
              .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenCalendar), cx))
              .child(icon(Icon::Calendar, 16., TEXT))
              .child(label(tr!("common.calendar"), false).flex_1())
              .child(navigation(&Place::Calendar, 0)),
          )
          .into_any_element(),
        SidebarItem::Meet => row
          .child(
            item_frame(selected_meet)
              .tooltip(hint(tr!("common.meet")))
              .on_mouse_down(MouseButton::Right, menu::place_menu(&self.store, Place::Meet))
              .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenMeet), cx))
              .child(icon(Icon::Video, 16., TEXT))
              .child(label(tr!("common.meet"), false).flex_1())
              .child(navigation(&Place::Meet, 0)),
          )
          .into_any_element(),
        // Bright and bold while the inbox has unread threads, with their number at the right.
        SidebarItem::Mail => {
          let unread = store.mail.unread as usize;
          row
            .child(
              item_frame(selected_mail)
                .tooltip(hint(tr!("common.mail")))
                .on_mouse_down(MouseButton::Right, menu::place_menu(&self.store, Place::Mail))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenMail), cx))
                .child(icon(Icon::Mail, 16., TEXT))
                .child(label(tr!("common.mail"), unread > 0).flex_1())
                .child(navigation(&Place::Mail, unread)),
            )
            .into_any_element()
        },
        SidebarItem::Header(section) => {
          let section = section.clone();
          let title = section.title().to_string();
          let collapsed = store.is_collapsed(&section);
          let notified = if collapsed && section != Section::Shortcuts {
            store.section_notified(&section)
          } else {
            0
          };
          let store_handle = self.store.clone();
          // Shortcuts is the app's own: it has no menu. Every other section's menu (`menu::section_items`) has its
          // orders, the one place to pick them in this layout.
          let section_menu: Option<Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>> = (section != Section::Shortcuts)
            .then(|| {
              let (handle, section) = (self.store.clone(), section.clone());
              Rc::new(move |at: Point<Pixels>, window: &mut Window, cx: &mut App| {
                let items = menu::section_items(&handle, &section, at, cx);
                menu::show(at, items, window, cx);
              }) as Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>
            });
          let group = format!("hdr-group-{ix}");
          let unread_switch = section_menu
            .is_some()
            .then(|| unread_switch(&self.store, &section, store.section_unread_only(&section), ix, &group));
          let header = h_flex()
            .id(("hdr", ix))
            .group(group.clone())
            .size_full()
            .px_2()
            .gap_1()
            .items_center()
            .rounded(RADIUS_MD)
            .cursor_pointer()
            .hover(|s| s.bg(rgb(ROW_HOVER)))
            .on_click(move |_, _, cx| store_handle.update(cx, |s, cx| s.toggle_collapsed(section.clone(), cx)))
            .child(icon(
              if collapsed {
                Icon::ChevronRight
              } else {
                Icon::ChevronDown
              },
              14.,
              MUTED,
            ))
            .child(
              div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(FONT_SM)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(emoji_font::text(title)),
            );
          let header = match section_menu {
            Some(open) => {
              let right_click = open.clone();
              header
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                  cx.stop_propagation();
                  right_click(event.position, window, cx);
                })
                .children(unread_switch)
                .child(
                  div()
                    .id(("hdr-more", ix))
                    .size(px(22.))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .hover(|s| s.bg(rgb(ROW_SELECTED)))
                    .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                      cx.stop_propagation();
                      open(event.position, window, cx);
                    })
                    .child(icon(Icon::More, 14., MUTED)),
                )
            },
            None => header,
          };
          row.child(header.child(count_slot(notified))).into_any_element()
        },
        SidebarItem::Conv(conv) => {
          let selected = selected_group.as_ref() == Some(&conv.g.id);
          let id = conv.g.id.clone();
          // Keep focus with the conversation, not its position in the virtual list.
          let focus = window.with_global_id(id.key().into(), |key, window| {
            window.with_element_state(key, |focus: Option<FocusHandle>, _| {
              let focus = focus.unwrap_or_else(|| cx.focus_handle().tab_stop(true));
              (focus.clone(), focus)
            })
          });
          let keyboard_focus = focus.is_focused(window) && window.last_input_was_keyboard();
          let right_click = conversation_menu(&self.store, conv.g.id.clone());
          let store_handle = self.store.clone();
          row
            .child(
              item_frame(selected)
                .track_focus(&focus)
                .when(keyboard_focus, |row| row.focus_ring_style(window, cx))
                .when(conv.g.pinned, |row| row.group(CONVERSATION_ROW))
                .tooltip(name_tip(conv.name.clone()))
                .on_click(move |_, window, cx| {
                  let id = id.clone();
                  store_handle.update(cx, |s, cx| s.open(id, window, cx));
                })
                .on_mouse_down(MouseButton::Right, right_click)
                .child(group_avatar(&store.images, cx, &conv.g, 20.))
                .child(
                  h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(label(conv.name.clone(), shows_unread(&conv.g)).min_w_0().truncate())
                    .when(conv.g.muted, |name| {
                      name.child(h_flex().flex_shrink_0().opacity(0.75).child(muted_mark()))
                    }),
                )
                .children(pin_slot(&conv.g, show_keys, keyboard_focus, cx))
                .child(mark_slot(notified_mark(&conv.g)).w(MARK_WIDTH)),
            )
            .into_any_element()
        },
        SidebarItem::Empty => row.child(empty_line(tr!("shell.section.empty"))).into_any_element(),
        SidebarItem::NoUnread => row.child(empty_line(tr!("shell.list.no_unread"))).into_any_element(),
        SidebarItem::Toggle(section) => {
          let section = section.clone();
          let expanded = store.is_expanded(&section);
          let store_handle = self.store.clone();
          row
            .child(
              item_frame(false)
                .on_click(move |_, _, cx| store_handle.update(cx, |s, cx| s.toggle_show_all(section.clone(), cx)))
                .child(div().size(px(20.)).flex().items_center().justify_center().child(icon(
                  if expanded {
                    Icon::ChevronUp
                  } else {
                    Icon::ChevronsUpDown
                  },
                  14.,
                  MUTED,
                )))
                .child(div().text_size(FONT_MD).text_color(rgb(MUTED)).child(if expanded {
                  tr!("shell.section.show_less")
                } else {
                  tr!("shell.section.show_all")
                })),
            )
            .into_any_element()
        },
      };
      out.push(element);
    }
    out
  }
}

/// The index in `items` of the row that shows `view`: the row of its button, or the open conversation's row. `None`
/// when no row shows it.
fn view_row(items: &[SidebarItem], view: &View) -> Option<usize> {
  items.iter().position(|item| match item {
    SidebarItem::Home => *view == View::Home,
    SidebarItem::Shortcut(shortcut) => *view == View::Shortcut(*shortcut),
    SidebarItem::Calendar => *view == View::Calendar,
    SidebarItem::Meet => *view == View::Meet,
    SidebarItem::Mail => *view == View::Mail,
    SidebarItem::Conv(conv) => view.conversation() == Some(&conv.g.id),
    SidebarItem::Header(_) | SidebarItem::Toggle(_) | SidebarItem::Empty | SidebarItem::NoUnread => false,
  })
}

/// The switch on a section's header that keeps only its unread conversations. While off it shows when the header
/// (`group`) is hovered; while on it stays, so a filtered section says so.
fn unread_switch(store: &Entity<Store>, section: &Section, on: bool, ix: usize, group: &str) -> Stateful<Div> {
  let (store, section) = (store.clone(), section.clone());
  let tip = if on {
    tr!("shell.section.show_every")
  } else {
    tr!("shell.section.show_unread")
  };
  div()
    .id(("hdr-unread", ix))
    .h(px(22.))
    .flex()
    .flex_shrink_0()
    .items_center()
    .when(!on, |slot| slot.opacity(0.).group_hover(group.to_owned(), |s| s.opacity(1.)))
    .tooltip(hint(tip))
    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
      cx.stop_propagation();
      store.update(cx, |s, cx| s.toggle_section_unread(section.clone(), cx));
    })
    .child(switch(on, 14.))
}

/// The muted line under an unfolded section that lists nothing.
fn empty_line(text: &'static str) -> Div {
  div()
    .size_full()
    .pl(px(30.))
    .flex()
    .items_center()
    .text_size(FONT_SM)
    .text_color(rgb(MUTED))
    .child(div().min_w_0().truncate().child(text))
}

fn count_slot(count: usize) -> Div {
  h_flex()
    .w(MARK_WIDTH)
    .flex_shrink_0()
    .justify_center()
    .when(count > 0, |slot| slot.child(count_badge(count).flex_shrink_0()))
}

fn navigation_marks(key: Option<Div>, unread: usize) -> Div {
  h_flex().flex_shrink_0().gap_2().children(key).child(count_slot(unread))
}

/// The number key replaces the pin in its reserved slot, leaving mute and unread marks in place.
fn pin_slot(group: &Group, show_keys: bool, keyboard_focus: bool, cx: &App) -> Option<Div> {
  let key = key_hint(&Place::Conversation(group.id.clone()), cx);
  if key.is_none() && !group.pinned {
    return None;
  }
  let slot = h_flex()
    .flex_shrink_0()
    .justify_end()
    .when(key.is_some(), |slot| slot.w(px(40.)));
  if show_keys && let Some(key) = key {
    return Some(slot.child(key));
  }
  Some(slot.when(group.pinned, |slot| {
    slot.child(
      icon(Icon::Pin, 12., MUTED)
        .opacity(if keyboard_focus { 0.75 } else { 0. })
        .group_hover(CONVERSATION_ROW, |pin| pin.opacity(0.75)),
    )
  }))
}

fn item_frame(selected: bool) -> Stateful<Div> {
  h_flex()
    .id("item")
    .size_full()
    .px_2()
    .gap_2()
    .items_center()
    .rounded(RADIUS_MD)
    .cursor_pointer()
    .when(selected, |d| d.bg(rgb(ROW_SELECTED)))
    .when(!selected, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
}

/// A sidebar name: bright and bold when unread, dimmer otherwise, so unread rows stand out. Selection only
/// changes the row's background.
fn label(text: impl Into<SharedString>, bold: bool) -> Div {
  div()
    .text_size(FONT_MD)
    .text_color(rgb(if bold { TEXT_STRONG } else { TEXT_DIM }))
    .when(bold, |d| d.font_weight(FontWeight::SEMIBOLD))
    .child(emoji_font::text(text))
}

impl Render for Sidebar {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let show_keys = window.is_window_active() && window.modifiers().secondary(cx);
    let store = self.store.read(cx);
    self.follow_open(store);
    let count = store.sidebar.len();
    v_flex()
      .w(px(cx.global::<Settings>().column_width(Layout::GoogleChat)))
      .h_full()
      .flex_shrink_0()
      .child(
        div().px_2().pt_2().child(
          item_frame(false)
            .id("new-chat")
            .h(px(ROW_HEIGHT))
            .tooltip(hint(tr!("shell.list.new_chat")))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenNewChat), cx))
            .child(icon(Icon::Plus, 16., TEXT))
            .child(label(tr!("shell.list.new_chat"), false).flex_1())
            .child(navigation_marks(
              show_keys.then(|| {
                div()
                  .flex_shrink_0()
                  .text_size(FONT_XS)
                  .text_color(rgb(MUTED))
                  .child(keys::text("secondary-n"))
              }),
              0,
            )),
        ),
      )
      .child(
        div()
          .relative()
          .flex_1()
          .min_h_0()
          .w_full()
          .child(
            uniform_list(
              "sidebar",
              count,
              cx.processor(move |this, range: Range<usize>, window, cx| this.rows(range, show_keys, window, cx)),
            )
            .track_scroll(&self.scroll)
            .size_full(),
          )
          .vertical_scrollbar(&self.scroll),
      )
  }
}

#[cfg(test)]
mod tests {
  use gchat_core::{GroupId, Shortcut};

  use super::view_row;
  use crate::store::{Section, SidebarItem, View};

  #[test]
  fn every_view_button_is_found_at_its_row() {
    let items = [
      SidebarItem::Header(Section::Shortcuts),
      SidebarItem::Home,
      SidebarItem::Shortcut(Shortcut::Mentions),
      SidebarItem::Shortcut(Shortcut::Starred),
      SidebarItem::Calendar,
      SidebarItem::Meet,
      SidebarItem::Mail,
      SidebarItem::Header(Section::Spaces),
    ];
    assert_eq!(view_row(&items, &View::Home), Some(1));
    assert_eq!(view_row(&items, &View::Shortcut(Shortcut::Mentions)), Some(2));
    assert_eq!(view_row(&items, &View::Shortcut(Shortcut::Starred)), Some(3));
    assert_eq!(view_row(&items, &View::Calendar), Some(4));
    assert_eq!(view_row(&items, &View::Meet), Some(5));
    assert_eq!(view_row(&items, &View::Mail), Some(6));
  }

  #[test]
  fn a_view_without_a_row_has_none() {
    // The Shortcuts section folded: only its header is left.
    let folded = [SidebarItem::Header(Section::Shortcuts), SidebarItem::Header(Section::Spaces)];
    assert_eq!(view_row(&folded, &View::Home), None);
    assert_eq!(view_row(&folded, &View::Mail), None);
    // Starred switched off, Mentions on.
    let no_starred = [SidebarItem::Home, SidebarItem::Shortcut(Shortcut::Mentions)];
    assert_eq!(view_row(&no_starred, &View::Shortcut(Shortcut::Starred)), None);
    assert_eq!(view_row(&no_starred, &View::Conversation(GroupId::Dm("jpark".into()))), None);
  }
}
