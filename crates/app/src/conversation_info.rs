//! A conversation's info panel, opened from its title menu (`menu::title_items`): its members, and for a space its
//! details, or a group chat's rename. Drawn by the window root over the dimmed window; it shows what
//! `Store::info` holds for the open conversation and writes through `Store::write_info`, each control waiting for its
//! `Event::Info`. What it offers and sends is plain code in `info_logic.rs`.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use gchat_core::{Command, GroupId, GroupInfo, GroupKind, MemberRole, User};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::conversation::modal_size;
use crate::emoji_font;
use crate::info_logic::{Entry, details_save, filter_members, member_count, new_name, role_label};
use crate::menu::{self, MenuItem};
use crate::new_chat::{self, Purpose};
use crate::store::{InfoWrite, OpenInfo, Store, View};
use crate::theme::{
  ACCENT, ACCENT_BG, BORDER, FONT_LG, FONT_MD, FONT_SM, FONT_XL, MUTED, POPOVER, RADIUS_LG, RADIUS_MD, RADIUS_SM, RED,
  ROW_HOVER, ROW_INSET, TEXT, control_fill, rgb,
};
use crate::ui::{Icon, avatar, group_avatar, icon, plain_button, primary_button, steady_label, switch};

/// The smallest and the largest the panel gets as the window's size changes (`modal_size`).
const SIZE: (Size<f32>, Size<f32>) = (Size { width: 420.0, height: 420.0 }, Size { width: 560.0, height: 720.0 });
/// A member's row: avatar, name, and email.
const ROW: f32 = 52.0;

/// What the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
  Members,
  /// A space's name, description, guidelines, and history.
  Details,
  /// A group chat's name.
  Rename,
}

struct Shown {
  group: GroupId,
  page: Page,
  /// What had the keyboard before the panel took it, given back when it closes.
  previous_focus: Option<FocusHandle>,
}

pub struct ConversationInfo {
  store: Entity<Store>,
  /// Holds the panel's focus trap, so Tab stays in it.
  focus: FocusHandle,
  shown: Option<Shown>,
  filter: Entity<InputState>,
  name: Entity<InputState>,
  description: Entity<TextareaState>,
  guidelines: Entity<TextareaState>,
  /// The fields of Details or Rename hold what the conversation had: filled once as the page opens or, when the
  /// info was not known then, as it comes, and never again over what the user types.
  filled: bool,
  scroll: UniformListScrollHandle,
  _subs: Vec<Subscription>,
}

/// The window's info panel, reachable from any click handler.
pub struct InfoHandle(pub Entity<ConversationInfo>);

impl Global for InfoHandle {}

/// Opens the panel on `page` for the open conversation `group`.
pub fn show(group: GroupId, page: Page, window: &mut Window, cx: &mut App) {
  let panel = cx.global::<InfoHandle>().0.clone();
  panel.update(cx, |panel, cx| panel.open(group, page, window, cx));
}

impl ConversationInfo {
  pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("details.filter_members")));
    let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("details.name")));
    let description = cx.new(|cx| {
      TextareaState::new(window, cx)
        .auto_grow(2, 6)
        .placeholder(tr!("details.describe_space"))
    });
    let guidelines = cx.new(|cx| {
      TextareaState::new(window, cx)
        .auto_grow(2, 8)
        .placeholder(tr!("details.add_guidelines"))
    });
    let subs = vec![
      // The member rows and the Save buttons follow what is typed.
      cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
          cx.notify();
        }
      }),
      cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| match event {
        InputEvent::Change => cx.notify(),
        InputEvent::PressEnter { .. } => this.save(cx),
        _ => {},
      }),
      cx.subscribe(&description, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
          cx.notify();
        }
      }),
      cx.subscribe(&guidelines, |_, _, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
          cx.notify();
        }
      }),
      cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx)),
    ];
    Self {
      store,
      focus: cx.focus_handle(),
      shown: None,
      filter,
      name,
      description,
      guidelines,
      filled: false,
      scroll: UniformListScrollHandle::new(),
      _subs: subs,
    }
  }

  pub const fn is_open(&self) -> bool {
    self.shown.is_some()
  }

  fn open(&mut self, group: GroupId, page: Page, window: &mut Window, cx: &mut Context<Self>) {
    if self.store.read(cx).view.conversation() != Some(&group) {
      return;
    }
    let previous_focus = match self.shown.take() {
      Some(shown) => shown.previous_focus,
      None => window.focused(cx),
    };
    self.store.update(cx, |store, _| store.want_info(&group));
    self.shown = Some(Shown { group, page, previous_focus });
    self.filter.update(cx, |state, cx| state.set_value("", window, cx));
    self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
    self.filled = false;
    self.fill(window, cx);
    // Again once the click is over: the menu closing moves focus after this runs.
    let focus = self.page_focus(cx);
    window.focus(&focus, cx);
    window.defer(cx, move |window, cx| window.focus(&focus, cx));
    cx.notify();
  }

  /// Closes the panel and gives the keyboard back.
  pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = self.shown.take() else {
      return;
    };
    if let Some(handle) = shown.previous_focus {
      window.focus(&handle, cx);
    }
    cx.notify();
  }

  /// Gives the keyboard back to the page, once a picker over the panel closes.
  pub fn refocus(&self, window: &mut Window, cx: &mut Context<Self>) {
    let focus = self.page_focus(cx);
    window.focus(&focus, cx);
  }

  /// What takes the keyboard on a page: the members' filter, the name field where it can be changed, else the panel.
  fn page_focus(&self, cx: &App) -> FocusHandle {
    let editable = self.info(cx).is_some_and(|info| info.can_edit);
    match self.shown.as_ref().map(|shown| shown.page) {
      Some(Page::Members) => self.filter.focus_handle(cx),
      Some(Page::Rename) => self.name.focus_handle(cx),
      Some(Page::Details) if editable => self.name.focus_handle(cx),
      Some(Page::Details) | None => self.focus.clone(),
    }
  }

  fn set_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = &mut self.shown else {
      return;
    };
    if shown.page == page {
      return;
    }
    shown.page = page;
    // What was typed on Details stays while the tabs switch.
    if !self.filled {
      self.fill(window, cx);
    }
    let focus = self.page_focus(cx);
    window.focus(&focus, cx);
    cx.notify();
  }

  /// The store changed: the panel closes once its conversation is no longer on screen, and fills its fields from the
  /// info that just came.
  fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = &self.shown else {
      return;
    };
    if self.store.read(cx).view != View::Conversation(shown.group.clone()) {
      self.close(window, cx);
      return;
    }
    if !self.filled {
      self.fill(window, cx);
    }
    cx.notify();
  }

  fn editable_name<'a>(&self, group: &GroupId, cx: &'a App) -> &'a str {
    self.store.read(cx).group(group).map_or("", |conv| conv.g.editable_name())
  }

  /// Puts the conversation's name, and on Details its description and guidelines, in the fields, once what they hold
  /// is known.
  fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = &self.shown else {
      return;
    };
    let details = match shown.page {
      Page::Members => return,
      Page::Rename => None,
      Page::Details => {
        let Some(info) = self.info(cx) else {
          return;
        };
        Some((info.description.clone(), info.guidelines.clone()))
      },
    };
    let name = self.editable_name(&shown.group, cx).to_owned();
    self.filled = true;
    self.name.update(cx, |state, cx| state.set_value(name, window, cx));
    if let Some((description, guidelines)) = details {
      self
        .description
        .update(cx, |state, cx| state.set_value(description, window, cx));
      self.guidelines.update(cx, |state, cx| state.set_value(guidelines, window, cx));
    }
  }

  /// What the store holds for the panel's conversation.
  fn held<'a>(&self, cx: &'a App) -> Option<&'a OpenInfo> {
    let group = &self.shown.as_ref()?.group;
    self.store.read(cx).info.as_ref().filter(|held| held.group == *group)
  }

  fn info(&self, cx: &App) -> Option<Arc<GroupInfo>> {
    self.held(cx)?.known().cloned()
  }

  fn waiting(&self, write: &InfoWrite, cx: &App) -> bool {
    self.held(cx).is_some_and(|held| held.waiting(write))
  }

  fn write(&self, write: InfoWrite, command: Command, cx: &mut Context<Self>) {
    self.store.update(cx, |store, cx| store.write_info(write, command, cx));
  }

  /// Save on Details or Rename: what changed goes out, each command waiting for its answer.
  fn save(&mut self, cx: &mut Context<Self>) {
    let Some(shown) = &self.shown else {
      return;
    };
    let group = shown.group.clone();
    let current = self.editable_name(&group, cx);
    let typed = self.name.read(cx).value().to_string();
    match shown.page {
      Page::Members => {},
      Page::Rename => {
        if let Some(name) = new_name(current, &typed)
          && !self.waiting(&InfoWrite::Rename, cx)
        {
          self.write(InfoWrite::Rename, Command::Rename { group, name }, cx);
        }
      },
      Page::Details => {
        let Some(info) = self.info(cx).filter(|info| info.can_edit) else {
          return;
        };
        if self.waiting(&InfoWrite::Rename, cx) || self.waiting(&InfoWrite::Details, cx) {
          return;
        }
        let description = self.description.read(cx).value().to_string();
        let guidelines = self.guidelines.read(cx).value().to_string();
        for command in details_save((current, &info), (&typed, &description, &guidelines)).commands(&group) {
          let write = match command {
            Command::Rename { .. } => InfoWrite::Rename,
            _ => InfoWrite::Details,
          };
          self.write(write, command, cx);
        }
      },
    }
  }

  /// Opens the chat with a member and closes the panel.
  fn open_person(&mut self, user_id: &str, window: &mut Window, cx: &mut Context<Self>) {
    self.close(window, cx);
    self.store.update(cx, |store, cx| store.open_person(user_id, window, cx));
  }

  fn add_people(&self, info: &GroupInfo, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(shown) = &self.shown {
      add_people(shown.group.clone(), info, window, cx);
    }
  }

  // Drawing.

  /// Members, and Details beside it for a space, as a row of choices of which one is selected.
  fn tabs(&self, page: Page, cx: &Context<Self>) -> Div {
    let mut tabs = h_flex()
      .flex_shrink_0()
      .mx_5()
      .mb_3()
      .p(px(3.))
      .gap_1()
      .rounded(RADIUS_MD)
      .bg(control_fill());
    for (tab, id, label) in [
      (Page::Members, "Members", tr!("details.members")),
      (Page::Details, "Details", tr!("details.tab")),
    ] {
      let selected = tab == page;
      tabs = tabs.child(
        div()
          .id(id)
          .px_3()
          .py_1()
          .rounded(RADIUS_SM)
          .text_size(FONT_SM)
          .text_color(rgb(if selected { TEXT } else { MUTED }))
          .cursor_pointer()
          .border_1()
          .border_color(if selected {
            rgb(ACCENT)
          } else {
            transparent_black().into()
          })
          .when(selected, |option| option.bg(rgb(ACCENT_BG)))
          .on_click(cx.listener(move |this, _, window, cx| this.set_page(tab, window, cx)))
          .child(label),
      );
    }
    tabs
  }

  /// Why the info could not be read, with Retry; or that it is on its way.
  fn unknown(&self, cx: &Context<Self>) -> Div {
    let held = self.held(cx);
    let error = held.and_then(|held| held.info.as_ref()?.as_ref().err().cloned());
    let body = v_flex().flex_1().px_5().pt_3().gap_3().text_size(FONT_MD);
    match error {
      Some(error) if !held.is_some_and(OpenInfo::loading) => {
        body.child(div().text_color(rgb(RED)).child(error)).child(div().child(
          plain_button("info-retry", tr!("common.retry")).on_click(cx.listener(|this, _, _, cx| {
            if let Some(shown) = &this.shown {
              let group = shown.group.clone();
              this.store.update(cx, |store, cx| {
                store.load_info(group);
                cx.notify();
              });
            }
          })),
        ))
      },
      _ => body.text_color(rgb(MUTED)).child(tr!("common.loading")),
    }
  }

  fn members_page(&self, info: &Arc<GroupInfo>, cx: &Context<Self>) -> Div {
    let adding = self.waiting(&InfoWrite::Add, cx);
    let query = self.filter.read(cx).value().to_string();
    let count = filter_members(&info.members, &query).len();
    let list = if count == 0 {
      div()
        .flex_1()
        .px_5()
        .pt_3()
        .text_size(FONT_MD)
        .text_color(rgb(MUTED))
        .child(tr!("details.no_members"))
        .into_any_element()
    } else {
      uniform_list(
        "info-members",
        count,
        cx.processor(|this, range: Range<usize>, _, cx| this.member_rows(range, cx)),
      )
      .track_scroll(&self.scroll)
      .flex_1()
      .min_h_0()
      .into_any_element()
    };
    let add_info = info.clone();
    v_flex()
      .flex_1()
      .min_h_0()
      .child(
        h_flex()
          .mx_5()
          .mb_2()
          .h(px(32.))
          .flex_shrink_0()
          .items_center()
          .justify_between()
          .child(
            div()
              .text_size(FONT_MD)
              .text_color(rgb(MUTED))
              .child(member_count(info.members.len())),
          )
          .when(info.can_add, |line| {
            let label = if adding {
              steady_label(tr!("details.adding"), tr!("common.add"))
            } else {
              steady_label(tr!("common.add"), tr!("details.adding"))
            };
            line.child(primary_button("info-add", label, !adding).when(!adding, |button| {
              button.on_click(cx.listener(move |this, _, window, cx| this.add_people(&add_info, window, cx)))
            }))
          }),
      )
      .child(
        h_flex()
          .mx_4()
          .mb_2()
          .h(px(36.))
          .px_3()
          .gap_2()
          .flex_shrink_0()
          .items_center()
          .rounded_full()
          .bg(control_fill())
          .child(icon(Icon::Search, 15., MUTED))
          .child(
            div()
              .flex_1()
              .min_w_0()
              .child(Input::new(&self.filter).appearance(false).bordered(false)),
          ),
      )
      .child(list)
  }

  fn member_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
    let Some(info) = self.info(cx) else {
      return Vec::new();
    };
    let Some(shown) = &self.shown else {
      return Vec::new();
    };
    let store = self.store.read(cx);
    let space = store.group(&shown.group).is_some_and(|conv| conv.g.kind == GroupKind::Space);
    let (me, images) = (store.me_id(), store.images.clone());
    let query = self.filter.read(cx).value().to_string();
    let group = shown.group.clone();
    filter_members(&info.members, &query)
      .into_iter()
      .enumerate()
      .skip(range.start)
      .take(range.len())
      .map(|(ix, member)| {
        let user = &member.user;
        let mine = user.id == me;
        let removing = self.waiting(&InfoWrite::Remove(user.id.clone()), cx);
        let setting = self.waiting(&InfoWrite::Role(user.id.clone()), cx);
        let manage = space && info.can_manage && !mine && !removing;
        let name: SharedString = if mine {
          tr!("details.self_member", name = user.name).into()
        } else {
          user.name.clone().into()
        };
        let person = user.id.clone();
        let row = h_flex()
          .id(("info-member", ix))
          .size_full()
          .px_3()
          .gap_3()
          .items_center()
          .rounded(RADIUS_MD)
          .when(removing, |row| row.opacity(0.5))
          .when(!mine && !removing, |row| {
            row
              .cursor_pointer()
              .hover(|style| style.bg(rgb(ROW_HOVER)))
              .on_click(cx.listener(move |this, _, window, cx| this.open_person(&person, window, cx)))
          })
          .child(avatar(&images, cx, user.avatar_url.as_deref(), None, &user.name, 32.))
          .child(
            v_flex()
              .flex_1()
              .min_w_0()
              .child(
                div()
                  .truncate()
                  .text_size(FONT_LG)
                  .text_color(rgb(TEXT))
                  .child(emoji_font::text(name)),
              )
              .when(!user.email.is_empty(), |text| {
                text.child(
                  div()
                    .truncate()
                    .text_size(FONT_SM)
                    .text_color(rgb(MUTED))
                    .child(user.email.clone()),
                )
              }),
          )
          .when(removing, |row| row.child(note(tr!("details.removing"))))
          .when(space && !manage && !removing, |row| row.child(note(role_label(member.role))))
          .when(manage && setting, |row| row.child(note(tr!("details.saving"))))
          .when(manage && !setting, |row| {
            row.child(self.role_picker(ix, &group, user.id.clone(), member.role, cx))
          })
          .when(manage, |row| {
            row.child(self.remove_button(ix, &group, user.id.clone(), user.name.clone(), cx))
          });
        // The list sizes its items to their content: the row takes the list's width less a margin each side.
        div().w_full().h(px(ROW)).px_2().py(ROW_INSET).child(row).into_any_element()
      })
      .collect()
  }

  /// A member's role as a dropdown: the window's menu with the three roles, the one held checked.
  fn role_picker(
    &self,
    ix: usize,
    group: &GroupId,
    user_id: String,
    role: MemberRole,
    cx: &Context<Self>,
  ) -> Stateful<Div> {
    let (group, panel) = (group.clone(), cx.weak_entity());
    h_flex()
      .id(("info-role", ix))
      .h(px(28.))
      .px_2()
      .gap_1()
      .flex_shrink_0()
      .items_center()
      .rounded(RADIUS_SM)
      .text_size(FONT_SM)
      .text_color(rgb(TEXT))
      .cursor_pointer()
      .hover(|style| style.bg(rgb(ROW_HOVER)))
      .child(role_label(role))
      .child(icon(Icon::ChevronDown, 12., MUTED))
      .on_click(move |event, window, cx| {
        cx.stop_propagation();
        let items = [MemberRole::Owner, MemberRole::Manager, MemberRole::Member]
          .into_iter()
          .map(|choice| {
            let (group, user_id, panel) = (group.clone(), user_id.clone(), panel.clone());
            MenuItem::new(role_label(choice), move |_, cx| {
              if choice == role {
                return;
              }
              let command = Command::SetRole {
                group: group.clone(),
                user_id: user_id.clone(),
                role: choice,
              };
              let write = InfoWrite::Role(user_id.clone());
              panel.update(cx, |panel, cx| panel.write(write, command, cx)).ok();
            })
            .checked(choice == role)
          })
          .collect();
        menu::show(event.position(), items, window, cx);
      })
  }

  /// Removes a member from the space, once the menu's question is answered.
  fn remove_button(
    &self,
    ix: usize,
    group: &GroupId,
    user_id: String,
    name: String,
    cx: &Context<Self>,
  ) -> Stateful<Div> {
    let (group, panel) = (group.clone(), cx.weak_entity());
    div()
      .id(("info-remove", ix))
      .size(px(28.))
      .flex()
      .flex_shrink_0()
      .items_center()
      .justify_center()
      .rounded_full()
      .cursor_pointer()
      .hover(|style| style.bg(rgb(ROW_HOVER)))
      .child(icon(Icon::X, 14., MUTED))
      .on_click(move |event, window, cx| {
        cx.stop_propagation();
        let (group, user_id, panel) = (group.clone(), user_id.clone(), panel.clone());
        let confirm = MenuItem::new(tr!("common.remove"), move |_, cx| {
          let command = Command::RemoveMember {
            group: group.clone(),
            user_id: user_id.clone(),
          };
          let write = InfoWrite::Remove(user_id.clone());
          panel.update(cx, |panel, cx| panel.write(write, command, cx)).ok();
        });
        let question = tr!("details.confirm_remove", name = name);
        menu::ask(event.position(), question, confirm, window, cx);
      })
  }

  fn details_page(&self, info: &GroupInfo, cx: &Context<Self>) -> Stateful<Div> {
    let Some(shown) = &self.shown else {
      return div().id("info-details");
    };
    let name = self.editable_name(&shown.group, cx);
    let mut page = v_flex()
      .id("info-details")
      .flex_1()
      .min_h_0()
      .px_5()
      .pb_4()
      .gap_3()
      .overflow_y_scroll();
    if info.can_edit {
      let saving = self.waiting(&InfoWrite::Rename, cx) || self.waiting(&InfoWrite::Details, cx);
      let typed = (
        self.name.read(cx).value().to_string(),
        self.description.read(cx).value().to_string(),
        self.guidelines.read(cx).value().to_string(),
      );
      let changed = !details_save((name, info), (&typed.0, &typed.1, &typed.2)).is_empty();
      let enabled = changed && !saving;
      page = page
        .child(labeled(
          tr!("details.name"),
          field().child(Input::new(&self.name).appearance(false).bordered(false)),
        ))
        .child(labeled(
          tr!("details.description"),
          field()
            .py_1()
            .child(Textarea::new(&self.description).appearance(false).bordered(false)),
        ))
        .child(labeled(
          tr!("details.guidelines"),
          field()
            .py_1()
            .child(Textarea::new(&self.guidelines).appearance(false).bordered(false)),
        ))
        .child(
          h_flex().justify_end().child(
            primary_button("info-save", save_label(saving), enabled)
              .when(enabled, |button| button.on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
          ),
        );
    } else {
      let text = |value: &str, empty: &'static str| {
        if value.trim().is_empty() {
          div().text_color(rgb(MUTED)).child(empty)
        } else {
          div().text_color(rgb(TEXT)).child(emoji_font::text(value.to_string()))
        }
      };
      page = page
        .child(labeled(tr!("details.name"), text(name, tr!("details.no_name"))))
        .child(labeled(
          tr!("details.description"),
          text(&info.description, tr!("details.no_description")),
        ))
        .child(labeled(
          tr!("details.guidelines"),
          text(&info.guidelines, tr!("details.no_guidelines")),
        ));
    }
    if info.can_set_history
      && let Some(on) = info.history
    {
      let waiting = self.waiting(&InfoWrite::History, cx);
      let group = shown.group.clone();
      page = page.child(
        h_flex()
          .id("info-history")
          .pt_2()
          .gap_3()
          .items_center()
          .border_t_1()
          .border_color(rgb(BORDER))
          .child(
            v_flex()
              .flex_1()
              .min_w_0()
              .child(div().text_size(FONT_MD).text_color(rgb(TEXT)).child(tr!("details.history")))
              .child(div().text_size(FONT_SM).text_color(rgb(MUTED)).child(if on {
                tr!("details.history_on")
              } else {
                tr!("details.history_off")
              })),
          )
          .child(switch(on, 20.).when(waiting, |knob| knob.opacity(0.5)))
          .when(!waiting, |line| {
            line.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
              let command = Command::SetHistory { group: group.clone(), on: !on };
              this.write(InfoWrite::History, command, cx);
            }))
          }),
      );
    }
    page
  }

  fn rename_page(&self, cx: &Context<Self>) -> Div {
    let Some(shown) = &self.shown else {
      return div();
    };
    let current = self.editable_name(&shown.group, cx);
    let saving = self.waiting(&InfoWrite::Rename, cx);
    let enabled = !saving && new_name(current, &self.name.read(cx).value()).is_some();
    v_flex()
      .flex_1()
      .px_5()
      .gap_3()
      .child(labeled(
        tr!("details.name"),
        field().child(Input::new(&self.name).appearance(false).bordered(false)),
      ))
      .child(
        h_flex().justify_end().child(
          primary_button("info-rename", save_label(saving), enabled)
            .when(enabled, |button| button.on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
        ),
      )
  }
}

fn save_label(saving: bool) -> Div {
  if saving {
    steady_label(tr!("details.saving"), tr!("common.save"))
  } else {
    steady_label(tr!("common.save"), tr!("details.saving"))
  }
}

/// Muted text at the end of a member's row: a role, or a write on its way.
fn note(text: &'static str) -> Div {
  div()
    .flex_shrink_0()
    .px_2()
    .text_size(FONT_SM)
    .text_color(rgb(MUTED))
    .child(text)
}

/// The filled box a text field sits in.
pub fn field() -> Div {
  div()
    .min_h(px(34.))
    .px_2()
    .flex()
    .items_center()
    .rounded(RADIUS_MD)
    .bg(control_fill())
}

/// A field or a read-only value under its label.
pub fn labeled(label: &'static str, body: Div) -> Div {
  v_flex()
    .gap_1()
    .text_size(FONT_MD)
    .child(div().text_size(FONT_SM).text_color(rgb(MUTED)).child(label))
    .child(body)
}

impl Render for ConversationInfo {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let Some(shown) = &self.shown else {
      return div().into_any_element();
    };
    let page = shown.page;
    let store = self.store.read(cx);
    let Some(group) = store.group(&shown.group).map(|conv| conv.g.clone()) else {
      return div().into_any_element();
    };
    let images = store.images.clone();
    let failed = self.held(cx).and_then(|held| held.failed.clone());
    let info = self.info(cx);
    let (width, height) = modal_size(window.viewport_size(), SIZE, (0.5, 0.8));
    let tabbed = group.kind == GroupKind::Space && page != Page::Rename;
    let title = match page {
      Page::Rename => tr!("details.name_chat").into_any_element(),
      Page::Members | Page::Details => emoji_font::text(group.name.clone()).into_any_element(),
    };
    let body = match (&info, page) {
      (None, _) => self.unknown(cx).into_any_element(),
      (Some(info), Page::Members) => self.members_page(info, cx).into_any_element(),
      (Some(info), Page::Details) => self.details_page(info, cx).into_any_element(),
      (Some(_), Page::Rename) => self.rename_page(cx).into_any_element(),
    };

    let surface = div()
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .flex()
      .items_center()
      .justify_center()
      .bg(rgba(0x0000_0073))
      .occlude()
      .on_action(cx.listener(|this, _: &Escape, window, cx| {
        this.close(window, cx);
        cx.stop_propagation();
      }))
      .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close(window, cx)))
      .child(
        v_flex()
          .w(width)
          .h(height)
          .rounded(RADIUS_LG)
          .bg(rgb(POPOVER))
          .border_1()
          .border_color(rgb(BORDER))
          .shadow_lg()
          .overflow_hidden()
          .text_color(rgb(TEXT))
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .child(
            h_flex()
              .px_5()
              .pt_4()
              .pb_3()
              .gap_3()
              .flex_shrink_0()
              .items_center()
              .child(group_avatar(&images, cx, &group, 36.))
              .child(
                div()
                  .flex_1()
                  .min_w_0()
                  .truncate()
                  .text_size(FONT_XL)
                  .font_weight(FontWeight::SEMIBOLD)
                  .child(title),
              )
              .child(
                div()
                  .id("info-close")
                  .size(px(28.))
                  .flex()
                  .items_center()
                  .justify_center()
                  .rounded_full()
                  .cursor_pointer()
                  .hover(|style| style.bg(rgb(ROW_HOVER)))
                  .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                  .child(icon(Icon::X, 16., MUTED)),
              ),
          )
          .when(tabbed, |panel| panel.child(self.tabs(page, cx)))
          .child(body)
          .when_some(failed, |panel, failed| {
            panel.child(
              div()
                .flex_shrink_0()
                .mx_5()
                .mb_2()
                .text_size(FONT_SM)
                .text_color(rgb(RED))
                .child(failed),
            )
          })
          .focus_trap("conversation-info", &self.focus),
      );
    crate::ui::appear("info-in", surface).into_any_element()
  }
}

/// The people picker, adding to `group`, offering none of its members.
fn add_people(group: GroupId, info: &GroupInfo, window: &mut Window, cx: &mut App) {
  let members: HashSet<String> = info.members.iter().map(|member| member.user.id.clone()).collect();
  let purpose = Purpose::Add { group, members: Arc::new(members) };
  new_chat::show(Vec::new(), purpose, window, cx);
}

/// What picking `entry` in `group`'s title menu does: the panel on its page, or the New chat picker.
pub fn run(entry: Entry, group: &GroupId, store: &Entity<Store>, window: &mut Window, cx: &mut App) {
  let page = match entry {
    Entry::ViewMembers | Entry::ManageMembers => Page::Members,
    Entry::SpaceDetails => Page::Details,
    Entry::NameChat => Page::Rename,
    Entry::AddPeople => {
      let held = store.read(cx).info.as_ref().filter(|held| held.group == *group);
      if let Some(info) = held.and_then(OpenInfo::known).cloned() {
        add_people(group.clone(), &info, window, cx);
      }
      return;
    },
    Entry::StartChat => {
      let store = store.read(cx);
      let Some(conv) = store.group(group) else {
        return;
      };
      let Some(id) = conv.g.member_ids.first() else {
        return;
      };
      // The directory knows most people; one it does not is named as the chat is.
      let person = store
        .people
        .iter()
        .find(|user| user.id == *id)
        .cloned()
        .unwrap_or_else(|| User {
          id: id.clone(),
          name: conv.g.name.clone(),
          avatar_url: conv.g.avatar_url.clone(),
          ..User::default()
        });
      new_chat::show(vec![person], Purpose::Start, window, cx);
      return;
    },
  };
  show(group.clone(), page, window, cx);
}
