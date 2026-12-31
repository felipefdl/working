//! New chat: pick people, open their DM, or create a group DM when that set does not exist. The same picker adds
//! people to a space or group chat for the info panel (`Purpose::Add`).

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gchat_core::fuzzy::Fuzzy;
use gchat_core::{Command, GroupId, GroupKind, User};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::store::{InfoWrite, Store};
use crate::theme::{
  ACCENT, BORDER, FIELD, FONT_MD, FONT_SM, FONT_XS, MUTED, POPOVER, RADIUS_LG, RADIUS_MD, ROW_GAP, ROW_HOVER,
  ROW_SELECTED, TEXT, WHITE, rgb,
};
use crate::ui::{Icon, avatar, icon};

actions!(working, [OpenNewChat]);

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 520.0;
const ROW: f32 = 44.0;
const CHIP: f32 = 28.0;

pub enum NewChatEvent {
  Close,
  Open(GroupId),
}

/// What the people picked are for.
#[derive(Clone)]
pub enum Purpose {
  /// Their one-to-one chat or group chat opens, made first when there is none.
  Start,
  /// They join `group`, which `members` are in already, so none of them is offered.
  Add {
    group: GroupId,
    members: Arc<HashSet<String>>,
  },
  /// They are handed back, the chips as they are when Done is pressed: the Create a space dialog's people.
  Pick(Rc<dyn Fn(Vec<User>, &mut Window, &mut App)>),
}

impl Purpose {
  /// The confirming button's label.
  fn action(&self) -> &'static str {
    match self {
      Self::Start => tr!("details.start_chat"),
      Self::Add { .. } => tr!("common.add"),
      Self::Pick(_) => tr!("common.done"),
    }
  }
}

/// Opens the picker over the window, with `picked` already chosen. The window root sets it.
pub struct NewChatOpener(pub Rc<dyn Fn(Vec<User>, Purpose, &mut Window, &mut App)>);

impl Global for NewChatOpener {}

/// Opens the picker for `purpose`, with `picked` already chosen, from any click handler.
pub fn show(picked: Vec<User>, purpose: Purpose, window: &mut Window, cx: &mut App) {
  let open = cx.global::<NewChatOpener>().0.clone();
  open(picked, purpose, window, cx);
}

pub struct NewChat {
  store: Entity<Store>,
  /// Holds the panel's focus trap, so Tab stays in the dialog.
  focus: FocusHandle,
  input: Entity<InputState>,
  selected: Vec<User>,
  chip_scroll: ScrollHandle,
  purpose: Purpose,
  results: Vec<Arc<User>>,
  selected_row: usize,
  _sub: Subscription,
}

impl EventEmitter<NewChatEvent> for NewChat {}

/// The people to offer for `query`, best match first, without those `skip` leaves out. With no query, the people the
/// user has a one-to-one chat with come first, then the rest by name.
pub fn match_people(store: &Store, query: &str, skip: impl Fn(&User) -> bool) -> Vec<Arc<User>> {
  let offered = store.people.shared().filter(|user| !skip(user));
  if query.is_empty() {
    let dms: HashSet<&str> = store
      .all
      .iter()
      .filter(|conv| conv.g.kind == GroupKind::Dm)
      .flat_map(|conv| conv.g.member_ids.iter().map(String::as_str))
      .collect();
    let mut people: Vec<Arc<User>> = offered.cloned().collect();
    people.sort_by_cached_key(|user| (!dms.contains(user.id.as_str()), user.name.to_lowercase()));
    return people;
  }
  let mut fuzzy = Fuzzy::new(query);
  let mut hits: Vec<(u32, Arc<User>)> = offered
    .filter_map(|user| {
      let score = fuzzy.score(&user.name).into_iter().chain(fuzzy.score(&user.email)).max();
      score.map(|score| (score, user.clone()))
    })
    .collect();
  hits.sort_by(|a, b| b.0.cmp(&a.0));
  hits.into_iter().map(|(_, user)| user).collect()
}

impl NewChat {
  pub fn new(
    store: Entity<Store>,
    picked: Vec<User>,
    purpose: Purpose,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Self {
    let placeholder = match purpose {
      Purpose::Start => tr!("details.add_one_or_more"),
      Purpose::Add { .. } | Purpose::Pick(_) => tr!("details.add_by_name"),
    };
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
      InputEvent::Change => this.refresh(cx),
      InputEvent::PressEnter { .. } => this.on_enter(window, cx),
      _ => {},
    });
    input.update(cx, |state, cx| state.focus(window, cx));
    let mut view = Self {
      store,
      focus: cx.focus_handle(),
      input,
      selected: picked,
      chip_scroll: ScrollHandle::new(),
      purpose,
      results: Vec::new(),
      selected_row: 0,
      _sub: sub,
    };
    view.refresh(cx);
    view
  }

  fn query(&self, cx: &App) -> String {
    self.input.read(cx).value().trim().to_string()
  }

  fn refresh(&mut self, cx: &mut Context<Self>) {
    let store = self.store.read(cx);
    let members = match &self.purpose {
      Purpose::Start | Purpose::Pick(_) => None,
      Purpose::Add { members, .. } => Some(members),
    };
    self.results = match_people(store, &self.query(cx), |user| {
      members.is_some_and(|members| members.contains(&user.id))
    });
    if self.selected_row >= self.results.len() {
      self.selected_row = self.results.len().saturating_sub(1);
    }
    cx.notify();
  }

  fn pick(&mut self, user: User) {
    self.chip_scroll.scroll_to_item(self.selected.len());
    self.selected.push(user);
  }

  fn toggle(&mut self, user: &User, cx: &mut Context<Self>) {
    if let Some(ix) = self.selected.iter().position(|held| held.id == user.id) {
      self.selected.remove(ix);
    } else {
      self.pick(user.clone());
    }
    cx.notify();
  }

  fn add_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let Some(user) = self.results.get(self.selected_row) else {
      return false;
    };
    if !self.selected.iter().any(|held| held.id == user.id) {
      self.pick((**user).clone());
    }
    self.input.update(cx, |state, cx| state.set_value("", window, cx));
    self.selected_row = 0;
    self.refresh(cx);
    true
  }

  fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !self.query(cx).is_empty() {
      self.add_highlighted(window, cx);
      return;
    }
    if !self.selected.is_empty() || matches!(self.purpose, Purpose::Pick(_)) {
      self.start(window, cx);
      return;
    }
    self.add_highlighted(window, cx);
  }

  fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Purpose::Pick(done) = &self.purpose {
      let (done, picked) = (done.clone(), self.selected.clone());
      cx.emit(NewChatEvent::Close);
      done(picked, window, cx);
      return;
    }
    if self.selected.is_empty() {
      return;
    }
    let ids: Vec<String> = self.selected.iter().map(|user| user.id.clone()).collect();
    if let Purpose::Add { group, .. } = &self.purpose {
      let command = Command::AddMembers { group: group.clone(), user_ids: ids };
      self.store.update(cx, |store, cx| store.write_info(InfoWrite::Add, command, cx));
      cx.emit(NewChatEvent::Close);
      return;
    }
    let store = self.store.read(cx);
    if let Some(id) = store.existing_chat(&ids) {
      cx.emit(NewChatEvent::Open(id));
      return;
    }
    store.core.send(Command::CreateChat { user_ids: ids });
    cx.emit(NewChatEvent::Close);
  }

  fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    match event.keystroke.key.as_str() {
      "escape" => cx.emit(NewChatEvent::Close),
      "up" => {
        if self.selected_row > 0 {
          self.selected_row -= 1;
          cx.notify();
        }
      },
      "down" => {
        if self.selected_row + 1 < self.results.len() {
          self.selected_row += 1;
          cx.notify();
        }
      },
      "backspace" if self.query(cx).is_empty() => {
        self.selected.pop();
        cx.notify();
      },
      _ => return,
    }
    cx.stop_propagation();
    let _ = window;
  }
}

impl Render for NewChat {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let images = self.store.read(cx).images.clone();
    // Picking for another dialog is done with nobody picked too.
    let can_start = !self.selected.is_empty() || matches!(self.purpose, Purpose::Pick(_));
    // Enter on an empty field starts the chat once someone is picked, so don't tint a row as if it would be added.
    let arm_row = self.query(cx).is_empty() && can_start;

    let mut chips = h_flex()
      .id("picked-people")
      .gap_1()
      .h(px(CHIP))
      .flex_shrink_0()
      .w_full()
      .overflow_x_scroll()
      .track_scroll(&self.chip_scroll);
    for (ix, user) in self.selected.iter().enumerate() {
      let id = user.id.clone();
      chips = chips.child(
        h_flex()
          .id(("chip", ix))
          .h(px(CHIP))
          .flex_shrink_0()
          .whitespace_nowrap()
          .pl_1()
          .pr_2()
          .gap_1()
          .items_center()
          .rounded_full()
          .bg(rgb(FIELD))
          .child(avatar(&images, cx, user.avatar_url.as_deref(), None, &user.name, 20.))
          .child(div().text_size(FONT_SM).child(user.name.clone()))
          .child(
            div()
              .id(("chip-x", ix))
              .cursor_pointer()
              .on_click(cx.listener(move |this, _, _, cx| {
                this.selected.retain(|user| user.id != id);
                cx.notify();
              }))
              .child(icon(Icon::X, 12., MUTED)),
          ),
      );
    }

    let mut list = v_flex().p_1().gap(ROW_GAP);
    if self.results.is_empty() {
      list = list.child(
        div()
          .h(px(ROW))
          .px_3()
          .flex()
          .items_center()
          .text_color(rgb(MUTED))
          .child(tr!("details.no_people")),
      );
    }
    let picked: HashSet<&str> = self.selected.iter().map(|user| user.id.as_str()).collect();
    for (ix, user) in self.results.iter().enumerate() {
      let highlighted = !arm_row && ix == self.selected_row;
      let checked = picked.contains(user.id.as_str());
      let person = user.clone();
      list = list.child(
        h_flex()
          .id(("person", ix))
          .h(px(ROW))
          .px_3()
          .gap_3()
          .items_center()
          .rounded(RADIUS_MD)
          .cursor_pointer()
          .when(highlighted, |d| d.bg(rgb(ROW_SELECTED)))
          .when(!highlighted, |d| d.hover(|s| s.bg(rgb(ROW_HOVER))))
          .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            this.selected_row = ix;
            if event.click_count() >= 2 && !matches!(this.purpose, Purpose::Pick(_)) {
              this.selected.clear();
              this.selected.push((*person).clone());
              this.start(window, cx);
            } else {
              this.toggle(&person, cx);
            }
          }))
          .child(avatar(&images, cx, user.avatar_url.as_deref(), None, &user.name, 28.))
          .child(
            v_flex()
              .flex_1()
              .min_w_0()
              .child(
                div()
                  .text_size(FONT_MD)
                  .text_color(rgb(TEXT))
                  .truncate()
                  .child(user.name.clone()),
              )
              .when(!user.email.is_empty(), |d| {
                d.child(
                  div()
                    .text_size(FONT_XS)
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(user.email.clone()),
                )
              }),
          )
          .child(
            div()
              .size(px(16.))
              .flex_shrink_0()
              .children(checked.then(|| icon(Icon::Check, 16., ACCENT))),
          ),
      );
    }

    let surface = div()
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .flex()
      .justify_center()
      .items_start()
      .pt(px(80.))
      .bg(rgba(0x00000073))
      .occlude()
      .on_action(cx.listener(|_, _: &Escape, _, cx| {
        cx.emit(NewChatEvent::Close);
        cx.stop_propagation();
      }))
      .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(NewChatEvent::Close)))
      .child(
        v_flex()
          .w(px(WIDTH))
          .h(px(HEIGHT))
          .rounded(RADIUS_LG)
          .bg(rgb(POPOVER))
          .border_1()
          .border_color(rgb(BORDER))
          .overflow_hidden()
          .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .child(
            v_flex()
              .px_3()
              .py_2()
              .gap_2()
              .border_b_1()
              .border_color(rgb(BORDER))
              .child(chips)
              .child(
                div()
                  .h(px(32.))
                  .flex()
                  .items_center()
                  .child(Input::new(&self.input).appearance(false).bordered(false)),
              ),
          )
          .child(div().id("people-list").flex_1().min_h_0().overflow_y_scroll().child(list))
          .child(
            h_flex()
              .h(px(48.))
              .px_3()
              .justify_end()
              .items_center()
              .border_t_1()
              .border_color(rgb(BORDER))
              .child(
                div()
                  .id("start-chat")
                  .h(px(30.))
                  .px_3()
                  .flex()
                  .items_center()
                  .rounded(RADIUS_MD)
                  .text_size(FONT_MD)
                  .when(can_start, |d| {
                    d.bg(rgb(ACCENT))
                      .text_color(rgb(WHITE))
                      .cursor_pointer()
                      .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
                  })
                  .when(!can_start, |d| d.bg(rgb(FIELD)).text_color(rgb(MUTED)))
                  .child(self.purpose.action()),
              ),
          )
          .focus_trap("new-chat", &self.focus),
      );
    crate::ui::appear("new-chat-in", surface)
  }
}
