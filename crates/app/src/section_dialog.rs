//! The small dialog a sidebar section's menu opens (`menu::section_items`): Create a space (a name, an emoji, and
//! people), Create new section, or Rename section, each one name field in the info panel's style. Drawn by the window
//! root over the dimmed window. A space waits in `Store::space` until it starts or fails; a section write closes the
//! dialog at once, since `Event::Sections` redraws the sidebar.

use std::rc::Rc;

use gchat_core::{Command, User};
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::conversation::modal_size;
use crate::conversation_info::{field, labeled};
use crate::emoji_font;
use crate::emoji_picker;
use crate::info_logic::new_name;
use crate::new_chat::{self, Purpose};
use crate::store::{SpaceAsk, Store};
use crate::theme::{
  BORDER, FIELD, FONT_SM, FONT_TITLE, FONT_XL, MUTED, POPOVER, RADIUS_LG, RADIUS_MD, RED, ROW_HOVER, TEXT, rgb,
};
use crate::ui::{Icon, avatar, icon, plain_button, primary_button};

/// The narrowest and the widest the dialog gets as the window's size changes (`modal_size`); its height follows its
/// content.
const SIZE: (Size<f32>, Size<f32>) = (Size { width: 360.0, height: 0.0 }, Size { width: 440.0, height: 0.0 });
const CHIP: f32 = 28.0;

/// What the dialog asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
  CreateSpace,
  CreateSection,
  /// The custom section `id`, now called `name`.
  Rename {
    id: String,
    name: String,
  },
}

impl Ask {
  fn title(&self) -> &'static str {
    match self {
      Self::CreateSpace => tr!("details.create_space"),
      Self::CreateSection => tr!("details.create_section"),
      Self::Rename { .. } => tr!("details.rename_section"),
    }
  }

  fn action(&self) -> &'static str {
    match self {
      Self::CreateSpace | Self::CreateSection => tr!("details.create"),
      Self::Rename { .. } => tr!("common.save"),
    }
  }
}

struct Shown {
  ask: Ask,
  /// What had the keyboard before the dialog took it, given back when it closes.
  previous_focus: Option<FocusHandle>,
}

pub struct SectionDialog {
  store: Entity<Store>,
  /// Holds the dialog's focus trap, so Tab stays in it.
  focus: FocusHandle,
  shown: Option<Shown>,
  name: Entity<InputState>,
  /// The new space's emoji, once one is picked.
  emoji: Option<String>,
  /// The people the new space invites.
  people: Vec<User>,
  /// This dialog asked for a space (`Store::create_space`), which has not started yet.
  creating: bool,
  _subs: Vec<Subscription>,
}

/// The window's section dialog, reachable from any click handler.
pub struct SectionDialogHandle(pub Entity<SectionDialog>);

impl Global for SectionDialogHandle {}

/// Opens the dialog for `ask`.
pub fn show(ask: Ask, window: &mut Window, cx: &mut App) {
  let dialog = cx.global::<SectionDialogHandle>().0.clone();
  dialog.update(cx, |dialog, cx| dialog.open(ask, window, cx));
}

impl SectionDialog {
  pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("details.name")));
    let subs = vec![
      cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
        InputEvent::Change => cx.notify(),
        InputEvent::PressEnter { .. } => this.submit(window, cx),
        _ => {},
      }),
      cx.observe_in(&store, window, |this, store, window, cx| {
        if !this.creating {
          return;
        }
        match &store.read(cx).space {
          // Still on its way.
          Some(SpaceAsk::Waiting) => {},
          // Why shows in the dialog, which can ask again.
          Some(SpaceAsk::Failed(_)) => this.creating = false,
          // The space started: the conversation it opens takes the screen.
          None => {
            this.creating = false;
            this.close(window, cx);
          },
        }
        cx.notify();
      }),
    ];
    Self {
      store,
      focus: cx.focus_handle(),
      shown: None,
      name,
      emoji: None,
      people: Vec::new(),
      creating: false,
      _subs: subs,
    }
  }

  pub const fn is_open(&self) -> bool {
    self.shown.is_some()
  }

  fn open(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
    let previous_focus = match self.shown.take() {
      Some(shown) => shown.previous_focus,
      None => window.focused(cx),
    };
    let name = match &ask {
      Ask::Rename { name, .. } => name.clone(),
      Ask::CreateSpace | Ask::CreateSection => String::new(),
    };
    self.name.update(cx, |state, cx| state.set_value(name, window, cx));
    self.emoji = None;
    self.people.clear();
    self.creating = false;
    self.store.update(cx, |store, _| store.clear_space());
    self.shown = Some(Shown { ask, previous_focus });
    // Again once the click is over: the menu closing moves focus after this runs.
    self.refocus(window, cx);
    let name = self.name.clone();
    window.defer(cx, move |window, cx| name.update(cx, |state, cx| state.focus(window, cx)));
    cx.notify();
  }

  /// Closes the dialog and gives the keyboard back. A space on its way still starts.
  pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(shown) = self.shown.take() else {
      return;
    };
    self.creating = false;
    self.store.update(cx, |store, _| store.clear_space());
    if let Some(handle) = shown.previous_focus {
      window.focus(&handle, cx);
    }
    cx.notify();
  }

  /// Gives the keyboard to the name field, once a picker over the dialog closes.
  pub fn refocus(&self, window: &mut Window, cx: &mut Context<Self>) {
    self.name.update(cx, |state, cx| state.focus(window, cx));
  }

  /// The name typed, trimmed, when the dialog can act on it: not empty, and for a rename not the name it has.
  fn typed(&self, cx: &App) -> Option<String> {
    let typed = self.name.read(cx).value();
    match &self.shown.as_ref()?.ask {
      Ask::Rename { name, .. } => new_name(name, &typed),
      Ask::CreateSpace | Ask::CreateSection => Some(typed.trim().to_string()).filter(|name| !name.is_empty()),
    }
  }

  fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let (Some(shown), Some(name)) = (&self.shown, self.typed(cx)) else {
      return;
    };
    match shown.ask.clone() {
      Ask::CreateSpace => {
        if self.creating {
          return;
        }
        let command = Command::CreateSpace {
          name,
          emoji: self.emoji.clone(),
          user_ids: self.people.iter().map(|user| user.id.clone()).collect(),
        };
        self.creating = true;
        self.store.update(cx, |store, cx| store.create_space(command, cx));
      },
      Ask::CreateSection => {
        self.store.read(cx).core.send(Command::CreateSection { name });
        self.close(window, cx);
      },
      Ask::Rename { id, .. } => {
        self.store.read(cx).core.send(Command::RenameSection { id, name });
        self.close(window, cx);
      },
    }
  }

  /// The New chat picker with the people picked so far; Done hands them back here.
  fn pick_people(&self, window: &mut Window, cx: &mut Context<Self>) {
    let dialog = cx.weak_entity();
    let done = Rc::new(move |people: Vec<User>, _: &mut Window, cx: &mut App| {
      dialog
        .update(cx, |dialog, cx| {
          dialog.people = people;
          cx.notify();
        })
        .ok();
    });
    new_chat::show(self.people.clone(), Purpose::Pick(done), window, cx);
  }

  fn pick_emoji(&self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
    let dialog = cx.weak_entity();
    let pick: emoji_picker::Pick = Rc::new(move |emoji, _, cx| {
      let emoji = emoji.to_string();
      dialog
        .update(cx, |dialog, cx| {
          dialog.emoji = Some(emoji);
          cx.notify();
        })
        .ok();
    });
    emoji_picker::show(at, pick, window, cx);
  }

  /// The new space's emoji button and name field, then its people as chips with Add people.
  fn space_fields(&self, cx: &Context<Self>) -> Div {
    let images = self.store.read(cx).images.clone();
    let mut chips = h_flex().gap_1().flex_wrap().items_center();
    for (ix, user) in self.people.iter().enumerate() {
      let id = user.id.clone();
      chips = chips.child(
        h_flex()
          .h(px(CHIP))
          .pl_1()
          .pr_2()
          .gap_1()
          .items_center()
          .rounded_full()
          .bg(rgb(FIELD))
          .child(avatar(&images, cx, user.avatar_url.as_deref(), None, &user.name, 20.))
          .child(div().text_size(FONT_SM).child(emoji_font::text(user.name.clone())))
          .child(
            div()
              .id(("space-person-x", ix))
              .cursor_pointer()
              .on_click(cx.listener(move |this, _, _, cx| {
                this.people.retain(|user| user.id != id);
                cx.notify();
              }))
              .child(icon(Icon::X, 12., MUTED)),
          ),
      );
    }
    chips = chips.child(
      plain_button("space-people", tr!("details.add_people"))
        .on_click(cx.listener(|this, _, window, cx| this.pick_people(window, cx))),
    );
    let emoji = div()
      .id("space-emoji")
      .size(px(34.))
      .flex()
      .flex_shrink_0()
      .items_center()
      .justify_center()
      .rounded(RADIUS_MD)
      .bg(rgb(FIELD))
      .cursor_pointer()
      .hover(|style| style.bg(rgb(ROW_HOVER)))
      .on_click(cx.listener(|this, event: &ClickEvent, window, cx| this.pick_emoji(event.position(), window, cx)))
      .map(|button| match &self.emoji {
        Some(emoji) => button.text_size(FONT_TITLE).child(emoji_font::text(emoji.clone())),
        None => button.child(icon(Icon::SmilePlus, 16., MUTED)),
      });
    v_flex()
      .gap_3()
      .child(labeled(
        tr!("details.name"),
        h_flex()
          .gap_2()
          .items_center()
          .child(emoji)
          .child(field().flex_1().child(Input::new(&self.name).appearance(false).bordered(false))),
      ))
      .child(labeled(tr!("details.optional_people"), chips))
  }
}

impl Render for SectionDialog {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let Some(shown) = &self.shown else {
      return div().into_any_element();
    };
    let ask = shown.ask.clone();
    let (width, _) = modal_size(window.viewport_size(), SIZE, (0.4, 0.0));
    let failed = match &self.store.read(cx).space {
      Some(SpaceAsk::Failed(message)) if ask == Ask::CreateSpace => Some(message.clone()),
      _ => None,
    };
    let waiting = self.creating;
    let enabled = !waiting && self.typed(cx).is_some();
    let label = if waiting {
      tr!("details.creating")
    } else {
      ask.action()
    };
    let fields = match ask {
      Ask::CreateSpace => self.space_fields(cx),
      Ask::CreateSection | Ask::Rename { .. } => labeled(
        tr!("details.name"),
        field().child(Input::new(&self.name).appearance(false).bordered(false)),
      ),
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
          .rounded(RADIUS_LG)
          .bg(rgb(POPOVER))
          .border_1()
          .border_color(rgb(BORDER))
          .shadow_lg()
          .overflow_hidden()
          .text_color(rgb(TEXT))
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .child(
            div()
              .px_5()
              .pt_4()
              .pb_3()
              .text_size(FONT_XL)
              .font_weight(FontWeight::SEMIBOLD)
              .child(ask.title()),
          )
          .child(div().px_5().pb_4().child(fields))
          .when_some(failed, |dialog, failed| {
            dialog.child(div().px_5().pb_3().text_size(FONT_SM).text_color(rgb(RED)).child(failed))
          })
          .child(
            h_flex()
              .h(px(56.))
              .px_4()
              .gap_2()
              .items_center()
              .justify_end()
              .border_t_1()
              .border_color(rgb(BORDER))
              .child(
                plain_button("section-dialog-cancel", tr!("common.cancel"))
                  .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
              )
              .child(primary_button("section-dialog-submit", label, enabled).when(enabled, |button| {
                button.on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
              })),
          )
          .focus_trap("section-dialog", &self.focus),
      );
    crate::ui::appear("section-dialog-in", surface).into_any_element()
  }
}
