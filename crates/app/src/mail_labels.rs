//! The Mail view's label tree, filter and fold controls. The folder menu shares its pill, panel and navigation.

use gchat_core::Mailbox;
use gpui_kit::component::h_flex;
use gpui_kit::component::input::Input;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::keys;
use crate::mail::MailView;
use crate::mail_folders::{MailMenu, menu_badge, menu_name};
use crate::mail_logic::{LabelRow, label_rows, leaf_name};
use crate::theme::{FONT_MD, MUTED, RADIUS_MD, RADIUS_XS, ROW_GAP, ROW_HOVER, control_fill, data_color, rgb};
use crate::ui::{Icon, icon};

/// How far each level of the tree is indented.
const INDENT: f32 = 16.0;

impl MailView {
  /// The rows the popover lists: the tree, or what the filter field's text matches.
  pub(crate) fn shown_labels(&self, cx: &App) -> Vec<LabelRow> {
    let filter = self.label_filter.read(cx).value();
    label_rows(&self.store.read(cx).mail.labels, &filter, &self.label_folded)
  }

  /// The Labels shortcut toggles the same menu as the toolbar pill.
  pub(crate) fn toggle_labels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.toggle_menu(MailMenu::Labels, window, cx);
  }

  /// Folds the labels under a parent, or shows them again.
  fn toggle_fold(&mut self, id: &str, cx: &mut Context<Self>) {
    if !self.label_folded.remove(id) {
      self.label_folded.insert(id.to_string());
    }
    self.menu_pick = None;
    cx.notify();
  }

  /// The control beside the switcher: `Labels`, or the label on screen by its own name, selected as the switcher's
  /// entries are, with its whole path in the tooltip, and the popover under it while it is open. Absent while the
  /// account has no labels.
  pub(crate) fn labels_control(&self, cx: &Context<Self>) -> Option<Div> {
    let labels = &self.store.read(cx).mail.labels;
    if labels.is_empty() {
      return None;
    }
    let picked = match &self.mailbox {
      Mailbox::Label(id) => labels.iter().find(|label| label.id == *id),
      _ => None,
    };
    let (name, path): (SharedString, &str) = if let Some(label) = picked {
      (leaf_name(&label.name).to_owned().into(), label.name.as_str())
    } else {
      let title = tr!("mail.labels");
      (title.into(), title)
    };
    let tip: SharedString = format!("{path} ({})", keys::text(keys::MAIL_LABELS)).into();
    Some(self.menu_control(MailMenu::Labels, name, tip, picked.is_some(), cx))
  }

  pub(crate) fn labels_panel(&self, cx: &Context<Self>) -> Div {
    let rows = self.shown_labels(cx);
    let filtering = !self.label_filter.read(cx).value().trim().is_empty();
    let list: AnyElement = if rows.is_empty() {
      div()
        .px_3()
        .py_2()
        .text_size(FONT_MD)
        .text_color(rgb(MUTED))
        .child(tr!("mail.no_matching_labels"))
        .into_any_element()
    } else {
      v_flex()
        .gap(ROW_GAP)
        .children(rows.iter().enumerate().map(|(ix, row)| self.label_row(ix, row, filtering, cx)))
        .into_any_element()
    };
    let field = h_flex()
      .flex_shrink_0()
      .h(px(32.))
      .px_2p5()
      .gap_2()
      .items_center()
      .rounded(RADIUS_MD)
      .bg(control_fill())
      .child(icon(Icon::Search, 14., MUTED))
      .child(
        div()
          .flex_1()
          .child(Input::new(&self.label_filter).appearance(false).bordered(false)),
      );
    self.menu_panel(Some(field), list)
  }

  /// One label: its fold toggle when it is a parent in the tree, its color, its name (bold while it has unread
  /// threads), and the count of those.
  fn label_row(&self, ix: usize, row: &LabelRow, filtering: bool, cx: &Context<Self>) -> AnyElement {
    let fold: AnyElement = if row.parent && !filtering {
      let id = row.id.clone();
      div()
        .id(("mail-label-fold", ix))
        .size(px(16.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(RADIUS_XS)
        .hover(|s| s.bg(rgb(ROW_HOVER)))
        .on_click(cx.listener(move |this, _, _, cx| {
          cx.stop_propagation();
          this.toggle_fold(&id, cx);
        }))
        .child(icon(
          if row.folded {
            Icon::ChevronRight
          } else {
            Icon::ChevronDown
          },
          12.,
          MUTED,
        ))
        .into_any_element()
    } else {
      div().w(px(16.)).flex_shrink_0().into_any_element()
    };
    let dot = div().size(px(8.)).flex_shrink_0().rounded_full().map(|dot| match row.color {
      Some(color) => dot.bg(data_color(color)),
      None => dot.border_1().border_color(rgb(MUTED)),
    });
    self
      .menu_row(ix, cx)
      .pl(px(INDENT.mul_add(row.depth as f32, 4.)))
      .child(fold)
      .child(dot)
      .child(menu_name(row.name.clone(), row.unread))
      .child(menu_badge(row.unread))
      .into_any_element()
  }
}
