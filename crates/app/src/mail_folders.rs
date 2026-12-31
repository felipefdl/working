//! Mail's built-in folders and the controls, popover and keyboard navigation they share with Labels.

use gchat_core::{MailCategory, Mailbox};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::calendar::TOOLBAR_HEIGHT;
use crate::emoji_font;
use crate::mail::MailView;
use crate::mail_logic::{mailbox_label, step};
use crate::theme::{
  ACCENT, ACCENT_BG, BORDER, FONT_MD, FONT_SM, MUTED, POPOVER, RADIUS_LG, RADIUS_MD, ROW_GAP, ROW_HOVER, ROW_SELECTED,
  TEXT, control_fill, rgb,
};
use crate::ui::{Icon, appear, count_badge, icon};

/// Both pills reserve the same space, including when a long label is selected.
const CONTROL_WIDTH: f32 = 148.;
const ROW_HEIGHT: f32 = 30.;
const POPOVER_WIDTH: f32 = 320.;
const POPOVER_GAP: f32 = 6.;
const WINDOW_MARGIN: f32 = 8.;
const POPOVER_MAX_HEIGHT: f32 = 440.;

/// Only selectable rows have indices. The heading sits above the first category.
const FOLDERS: [(Mailbox, Icon); 11] = [
  (Mailbox::Snoozed, Icon::Clock),
  (Mailbox::Important, Icon::ArrowBigRight),
  (Mailbox::Scheduled, Icon::MailClock),
  (Mailbox::Drafts, Icon::File),
  (Mailbox::Spam, Icon::OctagonAlert),
  (Mailbox::Trash, Icon::Trash),
  (Mailbox::Category(MailCategory::Purchases), Icon::ShoppingBag),
  (Mailbox::Category(MailCategory::Social), Icon::Users),
  (Mailbox::Category(MailCategory::Updates), Icon::Info),
  (Mailbox::Category(MailCategory::Forums), Icon::MessagesSquare),
  (Mailbox::Category(MailCategory::Promotions), Icon::Tag),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MailMenu {
  Folders,
  Labels,
}

impl MailView {
  /// Opens the requested menu in place of the other one or closes the active menu.
  pub(crate) fn toggle_menu(&mut self, menu: MailMenu, window: &mut Window, cx: &mut Context<Self>) {
    if self.menu == Some(menu) {
      self.close_menu(window, cx);
      return;
    }
    if menu == MailMenu::Labels && self.store.read(cx).mail.labels.is_empty() {
      return;
    }
    self.menu = Some(menu);
    self.menu_pick = None;
    match menu {
      MailMenu::Folders => window.focus(&self.menu_focus, cx),
      MailMenu::Labels => self.label_filter.update(cx, |state, cx| {
        state.set_value("", window, cx);
        state.focus(window, cx);
      }),
    }
    self.apply_cover(cx);
    cx.notify();
  }

  /// Returns the keyboard to the view and uncovers its emails when a menu closes.
  pub(crate) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    if self.menu.take().is_none() {
      return false;
    }
    window.focus(&self.focus, cx);
    self.apply_cover(cx);
    cx.notify();
    true
  }

  pub(crate) fn step_menu(&mut self, menu: MailMenu, forward: bool, cx: &mut Context<Self>) {
    let len = match menu {
      MailMenu::Folders => FOLDERS.len(),
      MailMenu::Labels => self.shown_labels(cx).len(),
    };
    self.menu_pick = step(self.menu_pick, len, forward);
    cx.notify();
  }

  /// Chooses the clicked row, or the keyboard pick (the first row before an arrow moves it).
  pub(crate) fn pick_menu(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
    let ix = ix.or(self.menu_pick).unwrap_or_default();
    let mailbox = match self.menu {
      Some(MailMenu::Folders) => FOLDERS.get(ix).map(|(mailbox, _)| mailbox.clone()),
      Some(MailMenu::Labels) => self.shown_labels(cx).get(ix).map(|row| Mailbox::Label(row.id.clone())),
      None => None,
    };
    if let Some(mailbox) = mailbox {
      self.close_menu(window, cx);
      self.pick_mailbox(mailbox, window, cx);
    }
  }

  pub(crate) fn folders_control(&self, cx: &Context<Self>) -> Div {
    let selected = FOLDERS.iter().any(|(mailbox, _)| mailbox == &self.mailbox);
    let name: SharedString = if selected {
      mailbox_label(&self.mailbox).into()
    } else {
      tr!("mail.more").into()
    };
    self.menu_control(MailMenu::Folders, name.clone(), name, selected, cx)
  }

  pub(crate) fn menu_control(
    &self,
    menu: MailMenu,
    name: SharedString,
    tip: SharedString,
    current: bool,
    cx: &Context<Self>,
  ) -> Div {
    let (id, glyph) = match menu {
      MailMenu::Folders => ("mail-folders", Icon::Folder),
      MailMenu::Labels => ("mail-labels", Icon::Tag),
    };
    let open = self.menu == Some(menu);
    let selected = current || open;
    let color = if selected { TEXT } else { MUTED };
    let control = h_flex()
      .id(id)
      .flex_shrink_0()
      .w(px(CONTROL_WIDTH))
      .h(px(30.))
      .px_3()
      .gap_1p5()
      .items_center()
      .rounded(RADIUS_MD)
      .text_size(FONT_SM)
      .text_color(rgb(color))
      .cursor_pointer()
      .border_1()
      .border_color(if selected {
        rgb(ACCENT)
      } else {
        transparent_black().into()
      })
      .bg(if selected {
        rgb(ACCENT_BG)
      } else {
        control_fill()
      })
      .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
      .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
      .on_click(cx.listener(move |this, _, window, cx| this.toggle_menu(menu, window, cx)))
      .child(icon(glyph, 13., color))
      .child(div().flex_1().min_w_0().truncate().child(emoji_font::text(name)))
      .child(icon(Icon::ChevronDown, 12., MUTED));
    div().relative().flex_shrink_0().child(control).when(open, |wrapper| {
      let panel = match menu {
        MailMenu::Folders => self.folders_panel(cx),
        MailMenu::Labels => self.labels_panel(cx),
      };
      wrapper.child(panel)
    })
  }

  /// Anchors the panel to the pill and keeps it inside the window.
  pub(crate) fn menu_panel(&self, field: Option<Div>, list: impl IntoElement) -> Div {
    let panel = v_flex()
      .w(px(POPOVER_WIDTH))
      .max_h(px(POPOVER_MAX_HEIGHT))
      .p_1p5()
      .gap_1p5()
      .rounded(RADIUS_LG)
      .border_1()
      .border_color(rgb(BORDER))
      .bg(rgb(POPOVER))
      .shadow_lg()
      .occlude()
      .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
      .children(field)
      .child(div().id("mail-menu-list").flex_1().min_h_0().overflow_y_scroll().child(list))
      .focus_trap("mail-menu-trap", &self.menu_focus);
    div().absolute().top_full().left_0().mt(px(POPOVER_GAP)).child(
      deferred(
        anchored()
          .snap_to_window_with_margin(px(WINDOW_MARGIN))
          .child(appear("mail-menu-in", panel)),
      )
      .with_priority(1),
    )
  }

  /// Covers the list and reader. The toolbar handles outside presses itself so both pills stay clickable.
  pub(crate) fn menu_backdrop(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
    self.menu.map(|_| {
      div()
        .id("mail-menu-backdrop")
        .absolute()
        .top(px(TOOLBAR_HEIGHT))
        .bottom_0()
        .left_0()
        .right_0()
        .occlude()
        .on_mouse_down(
          MouseButton::Left,
          cx.listener(|this, _, window, cx| {
            this.close_menu(window, cx);
          }),
        )
    })
  }

  pub(crate) fn menu_row(&self, ix: usize, cx: &Context<Self>) -> Stateful<Div> {
    let picked = self.menu_pick == Some(ix);
    h_flex()
      .id(("mail-menu-row", ix))
      .h(px(ROW_HEIGHT))
      .flex_shrink_0()
      .pr_2()
      .gap_2()
      .items_center()
      .rounded(RADIUS_MD)
      .cursor_pointer()
      .when(picked, |row| row.bg(rgb(ROW_SELECTED)))
      .when(!picked, |row| row.hover(|s| s.bg(rgb(ROW_HOVER))))
      .on_click(cx.listener(move |this, _, window, cx| this.pick_menu(Some(ix), window, cx)))
  }

  fn folders_panel(&self, cx: &Context<Self>) -> Div {
    let counts = &self.store.read(cx).mail.folder_unread;
    let mut list = v_flex().gap(ROW_GAP);
    for (ix, (mailbox, glyph)) in FOLDERS.iter().enumerate() {
      if matches!(mailbox, Mailbox::Category(MailCategory::Purchases)) {
        list = list.child(
          h_flex()
            .h(px(ROW_HEIGHT))
            .flex_shrink_0()
            .pl_2()
            .items_center()
            .text_size(FONT_SM)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .child(tr!("mail.categories")),
        );
      }
      let selected = mailbox == &self.mailbox;
      let unread = counts
        .iter()
        .find(|(folder, _)| folder == mailbox)
        .map_or(0, |(_, count)| *count);
      list = list.child(
        self
          .menu_row(ix, cx)
          .pl_2()
          .child(icon(*glyph, 15., if selected { ACCENT } else { MUTED }))
          .child(menu_name(mailbox_label(mailbox), unread))
          .child(
            div()
              .w(px(16.))
              .flex_shrink_0()
              .when(selected, |slot| slot.child(icon(Icon::Check, 14., ACCENT))),
          )
          .child(menu_badge(unread)),
      );
    }
    self.menu_panel(None, list)
  }
}

pub(crate) fn menu_name(name: String, unread: u32) -> Div {
  div()
    .flex_1()
    .min_w_0()
    .truncate()
    .text_size(FONT_MD)
    .text_color(rgb(TEXT))
    .when(unread > 0, |name| name.font_weight(FontWeight::SEMIBOLD))
    .child(emoji_font::text(name))
}

/// Reserves enough room for the badge's widest text, including on rows with no count.
pub(crate) fn menu_badge(unread: u32) -> Div {
  h_flex()
    .w(px(36.))
    .flex_shrink_0()
    .justify_end()
    .when(unread > 0, |slot| slot.child(count_badge(unread as usize)))
}
