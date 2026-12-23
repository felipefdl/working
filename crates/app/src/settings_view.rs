//! The Settings modal over the main window: sections on the left, their options on the right.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use gchat_core::{Command, Core, DndSchedule, DndSchedules, McpStatus};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::searchable_list::{SearchableListDelegate, SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::{FocusTrapElement as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent_dialog::{AgentDialog, AgentEvent};
use crate::keys;
use crate::listen_dialog::{ListenDialog, ListenEvent};
#[cfg(target_os = "macos")]
use crate::notify;
#[cfg(target_os = "macos")]
use crate::permissions::{self, Status};
use crate::rewrite::{self, Model};
use crate::settings::{
  self, ActivityStatus, Appearance, CallCamera, DEFAULT_REWRITE_INSTRUCTION, Layout, ListWindow, McpState,
  MessageStyle, RewriteChoice, RewriteTool, Settings, SidebarMode, SidebarSide, Sound, ThreadView,
};
use crate::status::{self, DndState};
use crate::theme::{
  ACCENT, ACCENT_BG, BG, BORDER, BUBBLE, FONT_LG, FONT_MD, FONT_SM, FONT_TITLE, GREEN, MUTED, POPOVER, RADIUS_LG,
  RADIUS_MD, RADIUS_SM, RADIUS_XS, RED, ROW_HOVER, TEXT, THEMES, Tone, WHITE, control_fill, rgb,
};
use crate::ui::{Icon, icon, switch};

#[cfg(target_os = "macos")]
pub const CAMERA_PANE: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera";
#[cfg(target_os = "macos")]
const MICROPHONE_PANE: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
#[cfg(target_os = "macos")]
const NOTIFICATIONS_PANE: &str = "x-apple.systempreferences:com.apple.Notifications-Settings.extension";
/// How long typing in the rewrite instructions pauses before they are saved.
const INSTRUCTION_SAVE_DELAY: Duration = Duration::from_millis(500);
/// The least and the most the Settings window measures as the main window grows.
const SETTINGS_SIZE: (Size<f32>, Size<f32>) =
  (Size { width: 780.0, height: 500.0 }, Size { width: 1120.0, height: 860.0 });
/// The width of the sections sidebar.
const SECTIONS_WIDTH: f32 = 200.;
/// The width of a layout preview card, and the gap between two.
const LAYOUT_CARD_WIDTH: f32 = 150.;
const LAYOUT_CARD_GAP: f32 = 24.;

/// Explain why a feature's settings are disabled without changing its description.
fn feature_off(feature: &str, description: &str) -> String {
  tr!("settings.feature_off", description = description, feature = feature)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
  Features,
  Appearance,
  Layout,
  Messages,
  Status,
  Notifications,
  Calls,
  Rewrite,
  Agents,
  /// What macOS lets the app use. Other OSes keep no such list the app can read or open.
  #[cfg(target_os = "macos")]
  Permissions,
}

impl Section {
  #[cfg(target_os = "macos")]
  const ALL: [Self; 10] = [
    Self::Features,
    Self::Appearance,
    Self::Layout,
    Self::Messages,
    Self::Status,
    Self::Notifications,
    Self::Calls,
    Self::Rewrite,
    Self::Agents,
    Self::Permissions,
  ];
  #[cfg(not(target_os = "macos"))]
  const ALL: [Self; 9] = [
    Self::Features,
    Self::Appearance,
    Self::Layout,
    Self::Messages,
    Self::Status,
    Self::Notifications,
    Self::Calls,
    Self::Rewrite,
    Self::Agents,
  ];

  fn title(self) -> &'static str {
    match self {
      Self::Features => tr!("settings.features"),
      Self::Appearance => tr!("settings.appearance"),
      Self::Layout => tr!("settings.layout"),
      Self::Messages => tr!("settings.messages"),
      Self::Status => tr!("settings.activity"),
      Self::Notifications => tr!("settings.notifications"),
      Self::Calls => tr!("settings.calls"),
      Self::Rewrite => tr!("settings.rewrite"),
      Self::Agents => tr!("settings.agents"),
      #[cfg(target_os = "macos")]
      Self::Permissions => tr!("settings.permissions"),
    }
  }

  const fn icon(self) -> Icon {
    match self {
      Self::Features => Icon::LayoutGrid,
      Self::Appearance => Icon::Monitor,
      Self::Layout => Icon::PanelLeft,
      Self::Messages => Icon::Thread,
      Self::Status => Icon::Activity,
      Self::Notifications => Icon::Bell,
      Self::Calls => Icon::Video,
      Self::Rewrite => Icon::Sparkles,
      Self::Agents => Icon::Bot,
      #[cfg(target_os = "macos")]
      Self::Permissions => Icon::Shield,
    }
  }
}

/// One group of the MCP server's tools, each switched on by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tools {
  Chat,
  Mail,
  Calendar,
  Meet,
}

impl Tools {
  /// Its place among the groups, for the ids of its switches.
  const fn ix(self) -> usize {
    match self {
      Self::Chat => 0,
      Self::Mail => 1,
      Self::Calendar => 2,
      Self::Meet => 3,
    }
  }
}

/// What an agent's settings need to reach the MCP server, each copied by a button of its own. The setup for a
/// particular agent is in `agent_dialog`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
  /// One address with the token in it.
  Link,
  /// The token the server takes.
  Token,
}

impl Access {
  /// The text, for an agent reaching the server at `reach` (`Settings::mcp_reach`).
  fn text(self, reach: SocketAddr) -> std::io::Result<String> {
    let token = gchat_core::mcp::token()?;
    Ok(match self {
      Self::Link => format!("http://{reach}/mcp/{token}"),
      Self::Token => token,
    })
  }
}

/// What macOS allows right now. `notifications` is `None` when the app runs outside its bundle, where macOS
/// offers no notifications at all.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Allowed {
  camera: Status,
  microphone: Status,
  notifications: Option<Status>,
}

pub enum SettingsEvent {
  Close,
}

pub struct SettingsView {
  core: Core,
  section: Section,
  /// Holds the dialog's focus trap: it takes the keyboard on opening, so Tab stays in the dialog.
  focus: FocusHandle,
  #[cfg(target_os = "macos")]
  allowed: Allowed,
  /// What was just copied: its button says so for a moment.
  copied: Option<Access>,
  /// The dialog that changes the MCP server's address and port, while it is open.
  listen: Option<(Entity<ListenDialog>, Subscription)>,
  /// The dialog that adds the MCP server to an agent, while it is open.
  agent: Option<(Entity<AgentDialog>, Subscription)>,
  /// The do-not-disturb schedule whose days and times are open for changing.
  editing: Option<usize>,
  rewrite_instruction: Entity<TextareaState>,
  /// The instructions' reset button was clicked once: a second click within a few seconds resets them.
  reset_armed: bool,
  _reset_disarm: Option<Task<()>>,
  /// Saves the instructions once typing pauses. While it waits, closing or quitting saves them instead.
  instruction_save: Option<Task<()>>,
  _pending_saves: [Subscription; 2],
  language: Entity<SelectState<Vec<LanguageChoice>>>,
  dark_theme: Entity<SelectState<Vec<ThemeChoice>>>,
  light_theme: Entity<SelectState<Vec<ThemeChoice>>>,
  font: Entity<SelectState<SearchableVec<FontChoice>>>,
  mono_font: Entity<SelectState<SearchableVec<FontChoice>>>,
  list_window: Entity<SelectState<Vec<ListWindow>>>,
  thread_view: Entity<SelectState<Vec<ThreadView>>>,
  /// The models listed for one tool, kept until another tool's are listed. A failure keeps its message.
  rewrite_models: Option<(RewriteTool, Result<Arc<Vec<Model>>, String>)>,
  /// The listing on its way, and for which tool. Replacing it cancels the one before.
  rewrite_load: Option<(RewriteTool, Task<()>)>,
  rewrite_model: Entity<SelectState<SearchableVec<ModelChoice>>>,
  rewrite_effort: Entity<SelectState<Vec<EffortChoice>>>,
  /// What the Model and Effort selects were last filled from: they are filled again only when it changes.
  rewrite_shown: Option<RewriteShown>,
  /// The current model offers efforts: the Effort row shows.
  rewrite_has_efforts: bool,
  _copied_reset: Option<Task<()>>,
  #[cfg(target_os = "macos")]
  _refresh: Task<()>,
  _globals: [Subscription; 3],
  _rewrite_sub: Subscription,
  _language_sub: Subscription,
  _theme_subs: [Subscription; 2],
  _font_subs: [Subscription; 2],
  _list_window_sub: Subscription,
  _thread_view_sub: Subscription,
  _rewrite_choice_subs: [Subscription; 2],
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl SettingsView {
  pub fn new(core: Core, window: &mut Window, cx: &mut Context<Self>) -> Self {
    // Google Chat is where the schedules live: show what it has now.
    core.send(Command::LoadDnd);
    // The user changes these in System Settings while this is open: keep the list current.
    #[cfg(target_os = "macos")]
    let refresh = cx.spawn(async move |this, cx| {
      loop {
        let notifications = match notify::authorization().recv_async().await {
          Ok(Some(true)) => Some(Status::Allowed),
          Ok(Some(false)) => Some(Status::Denied),
          Ok(None) => Some(Status::NotAsked),
          Err(_) => None,
        };
        let allowed = Allowed { notifications, ..Self::read_allowed() };
        let updated = this.update(cx, |this, cx| {
          if this.allowed != allowed {
            this.allowed = allowed;
            cx.notify();
          }
        });
        if updated.is_err() {
          break;
        }
        cx.background_executor().timer(Duration::from_secs(2)).await;
      }
    });
    let instruction = cx.global::<Settings>().rewrite_instruction.clone();
    // No row cap: the box grows with the text, so the settings page is the only thing that scrolls.
    let rewrite_instruction = cx.new(|cx| {
      TextareaState::new(window, cx)
        .auto_grow(6, usize::MAX)
        .placeholder(tr!("settings.rewrite_hint"))
    });
    rewrite_instruction.update(cx, |state, cx| state.set_value(instruction, window, cx));
    // Each keystroke applies the instructions; the file is saved once typing pauses, and on closing or quitting.
    let rewrite_sub = cx.subscribe_in(&rewrite_instruction, window, |this, field, event: &InputEvent, _, cx| {
      if matches!(event, InputEvent::Change) {
        let text = field.read(cx).value().to_string();
        if Settings::preview(cx, |settings| settings.rewrite_instruction = text) {
          this.save_instruction(cx);
        }
      }
    });
    let pending_saves = [
      cx.on_release(|this: &mut Self, cx| {
        if this.instruction_save.take().is_some() {
          Settings::commit(cx);
        }
      }),
      cx.on_app_quit(|this, cx| {
        let save = this.instruction_save.take().map(|_| Settings::save(cx));
        async move {
          if let Some(save) = save {
            save.await;
          }
        }
      }),
    ];
    let (language, language_sub) = Self::language_select(window, cx);
    let dark_theme = Self::theme_select(true, window, cx);
    let light_theme = Self::theme_select(false, window, cx);
    let theme_subs = [&dark_theme, &light_theme].map(|select| {
      cx.subscribe(select, |_, _, event: &SelectEvent<Vec<ThemeChoice>>, cx| {
        let SelectEvent::Confirm(Some(index)) = event else {
          return;
        };
        let index = *index;
        Settings::update(cx, |settings| settings.pick_theme(index));
      })
    });
    let font = Self::font_select(false, window, cx);
    let mono_font = Self::font_select(true, window, cx);
    let font_subs = [(&font, false), (&mono_font, true)].map(|(select, mono)| {
      cx.subscribe(select, move |_, _, event: &SelectEvent<SearchableVec<FontChoice>>, cx| {
        let SelectEvent::Confirm(Some(family)) = event else {
          return;
        };
        let family = family.clone();
        Settings::update(cx, |settings| {
          if mono {
            settings.mono_font = family;
          } else {
            settings.font = family;
          }
        });
      })
    });
    let (list_window, list_window_sub) = Self::list_window_select(window, cx);
    let (thread_view, thread_view_sub) = Self::thread_view_select(window, cx);
    let (rewrite_model, rewrite_effort, rewrite_choice_subs) = Self::rewrite_selects(window, cx);
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    Self {
      core,
      section: Section::Features,
      focus,
      #[cfg(target_os = "macos")]
      allowed: Self::read_allowed(),
      copied: None,
      listen: None,
      agent: None,
      editing: None,
      rewrite_instruction,
      reset_armed: false,
      _reset_disarm: None,
      instruction_save: None,
      _pending_saves: pending_saves,
      language,
      dark_theme,
      light_theme,
      font,
      mono_font,
      list_window,
      thread_view,
      rewrite_models: None,
      rewrite_load: None,
      rewrite_model,
      rewrite_effort,
      rewrite_shown: None,
      rewrite_has_efforts: false,
      _copied_reset: None,
      #[cfg(target_os = "macos")]
      _refresh: refresh,
      _globals: [
        cx.observe_global::<McpState>(|_, cx| cx.notify()),
        cx.observe_global::<DndState>(|_, cx| cx.notify()),
        // ⌘⇧T picks themes too: keep both selects on the saved ones. A new rewrite tool lists its models.
        cx.observe_global_in::<Settings>(window, |this, window, cx| {
          this.sync_theme_selects(window, cx);
          this.sync_rewrite(window, cx);
        }),
      ],
      _rewrite_sub: rewrite_sub,
      _language_sub: language_sub,
      _theme_subs: theme_subs,
      _font_subs: font_subs,
      _list_window_sub: list_window_sub,
      _thread_view_sub: thread_view_sub,
      _rewrite_choice_subs: rewrite_choice_subs,
    }
  }

  /// Opens on Notifications, for the status button.
  pub fn at_notifications(core: Core, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let mut view = Self::new(core, window, cx);
    view.section = Section::Notifications;
    view
  }

  fn copy(&mut self, access: Access, cx: &mut Context<Self>) {
    match access.text(cx.global::<Settings>().mcp_reach()) {
      Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
      Err(error) => {
        tracing::warn!("could not read the MCP token: {error}");
        return;
      },
    }
    self.copied = Some(access);
    self._copied_reset = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(Duration::from_millis(1500)).await;
      this
        .update(cx, |this, cx| {
          this.copied = None;
          cx.notify();
        })
        .ok();
    }));
    cx.notify();
  }

  /// Opens the dialog that adds the MCP server to an agent. Closing it gives the keyboard back to the settings.
  fn open_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let reach = cx.global::<Settings>().mcp_reach();
    let dialog = cx.new(|cx| AgentDialog::new(reach, window, cx));
    let sub = cx.subscribe_in(&dialog, window, |this, _, _: &AgentEvent, window, cx| {
      this.agent = None;
      window.focus(&this.focus, cx);
      cx.notify();
    });
    self.agent = Some((dialog, sub));
    cx.notify();
  }

  /// Opens the dialog that changes where the MCP server listens. Closing it gives the keyboard back to the settings.
  fn open_listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let dialog = cx.new(|cx| ListenDialog::new(window, cx));
    let sub = cx.subscribe_in(&dialog, window, |this, _, _: &ListenEvent, window, cx| {
      this.listen = None;
      window.focus(&this.focus, cx);
      cx.notify();
    });
    self.listen = Some((dialog, sub));
    cx.notify();
  }

  /// A small button at the end of a row.
  fn pill(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
      .id(id)
      .px_3()
      .py_1()
      .flex_shrink_0()
      .rounded_full()
      .bg(control_fill())
      .text_size(FONT_SM)
      .cursor_pointer()
      .hover(|button| button.opacity(0.85))
      .child(label)
  }

  /// Everything that can be read at once; notifications answer through a callback.
  #[cfg(target_os = "macos")]
  fn read_allowed() -> Allowed {
    Allowed {
      camera: permissions::camera(),
      microphone: permissions::microphone(),
      notifications: None,
    }
  }

  fn group(title: &'static str, card: Div) -> Div {
    v_flex()
      .gap_2()
      .child(div().text_size(FONT_LG).font_weight(FontWeight::SEMIBOLD).child(title))
      .child(card)
  }

  fn card() -> Div {
    v_flex().px_4().rounded(RADIUS_LG).bg(rgb(BUBBLE))
  }

  fn row(title: impl Into<SharedString>, detail: impl Into<SharedString>, first: bool) -> Div {
    Self::tinted_row(title, detail, MUTED, first)
  }

  /// A row whose description is in `tone`.
  fn tinted_row(title: impl Into<SharedString>, detail: impl Into<SharedString>, tone: Tone, first: bool) -> Div {
    h_flex()
      .py_3()
      .gap_4()
      .items_center()
      .when(!first, |row| row.border_t_1().border_color(rgb(BORDER)))
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .gap_0p5()
          .child(div().text_size(FONT_LG).child(title.into()))
          .child(div().text_size(FONT_SM).text_color(rgb(tone)).child(detail.into())),
      )
  }

  /// A select at a fixed width. The select fills its parent, so without the wrapper it would take the row
  /// and squeeze the title into a one-letter column.
  fn select_field<D>(select: Select<D>) -> Div
  where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
  {
    div().w(px(220.)).flex_shrink_0().child(select.w_full().menu_max_h(px(320.)))
  }

  fn toggle(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    switch(on, 24.).id(id).cursor_pointer()
  }

  /// A switch that flips `flip` while `enabled`, and is dimmed and does nothing while not (its feature is off).
  fn gated_toggle(
    id: impl Into<ElementId>,
    on: bool,
    enabled: bool,
    flip: impl Fn(&mut Settings) + 'static,
  ) -> Stateful<Div> {
    let switch = Self::toggle(id, on);
    if enabled {
      switch.on_click(move |_, _, cx| Settings::update(cx, &flip))
    } else {
      switch.opacity(0.4).cursor_default()
    }
  }

  /// Calendar, Meet, and Mail, each on or off as a whole.
  fn features(settings: &Settings) -> Div {
    let feature =
      |id: &'static str, title: &'static str, detail: &'static str, on: bool, first: bool, flip: fn(&mut Settings)| {
        Self::row(title, detail, first).child(Self::toggle(id, on).on_click(move |_, _, cx| Settings::update(cx, flip)))
      };
    Self::group(
      tr!("settings.features"),
      Self::card()
        .child(feature(
          "feature-calendar",
          tr!("common.calendar"),
          tr!("settings.calendar_detail"),
          settings.calendar,
          true,
          |settings| settings.calendar.toggle(),
        ))
        .child(feature(
          "feature-meet",
          tr!("common.meet"),
          tr!("settings.meet_detail"),
          settings.meet,
          false,
          |settings| settings.meet.toggle(),
        ))
        .child(feature(
          "feature-mail",
          tr!("common.mail"),
          tr!("settings.mail_detail"),
          settings.mail,
          false,
          |settings| settings.mail.toggle(),
        )),
    )
  }

  fn appearance_picker(current: Appearance) -> Div {
    Self::segmented(
      &[
        ("appearance-system", tr!("common.system"), Appearance::System),
        ("appearance-light", tr!("settings.light"), Appearance::Light),
        ("appearance-dark", tr!("settings.dark"), Appearance::Dark),
      ],
      current,
      |settings, value| settings.appearance = value,
    )
  }

  fn side_picker(current: SidebarSide) -> Div {
    Self::segmented(
      &[
        ("sidebar-left", tr!("settings.left"), SidebarSide::Left),
        ("sidebar-right", tr!("settings.right"), SidebarSide::Right),
      ],
      current,
      |settings, value| settings.sidebar_side = value,
    )
  }

  /// A row of short choices, one selected: picking one writes it with `set`.
  fn segmented<T: Copy + PartialEq + 'static>(
    choices: &[(&'static str, &'static str, T)],
    current: T,
    set: fn(&mut Settings, T),
  ) -> Div {
    let mut picker = h_flex().flex_shrink_0().p(px(3.)).gap_1().rounded(RADIUS_MD).bg(control_fill());
    for &(id, label, value) in choices {
      let selected = value == current;
      picker = picker.child(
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
          .on_click(move |_, _, cx| Settings::update(cx, |settings| set(settings, value)))
          .child(label),
      );
    }
    picker
  }

  fn rewrite_picker(current: RewriteTool) -> Div {
    let mut picker = h_flex()
      .flex_shrink_0()
      .flex_wrap()
      .p(px(3.))
      .gap_1()
      .rounded(RADIUS_MD)
      .bg(control_fill());
    for value in RewriteTool::ALL {
      let selected = value == current;
      picker = picker.child(
        div()
          .id(("rewrite-tool", value as usize))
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
          .on_click(move |_, _, cx| Settings::update(cx, |settings| settings.rewrite = value))
          .child(value.label()),
      );
    }
    picker
  }

  /// A message style choice: a small drawing of the rows over its label, as in Google Chat.
  fn message_style_option(value: MessageStyle, current: MessageStyle) -> Stateful<Div> {
    let selected = value == current;
    let (id, label) = match value {
      MessageStyle::Comfortable => ("comfortable", tr!("settings.comfortable")),
      MessageStyle::Compact => ("compact", tr!("settings.compact")),
      MessageStyle::Irc => ("irc", "IRC"),
    };
    let line = |width: f32, strong: bool| {
      div()
        .h(px(7.))
        .w(px(width))
        .rounded_full()
        .bg(rgb(if strong { TEXT } else { MUTED }))
        .opacity(if strong { 0.85 } else { 0.4 })
    };
    let left = |width: f32, strong: bool| {
      h_flex()
        .gap_1p5()
        .items_center()
        .child(line(7., strong))
        .child(line(width, strong))
    };
    let right = |width: f32| h_flex().justify_end().child(line(width, false));
    let frame = v_flex()
      .w(px(140.))
      .h(px(104.))
      .p_3()
      .gap_1p5()
      .justify_center()
      .rounded(RADIUS_LG)
      .border_2()
      .border_color(rgb(if selected { ACCENT } else { BORDER }))
      .bg(rgb(BG));
    let drawing = match value {
      MessageStyle::Comfortable => frame
        .child(left(52., true))
        .child(right(64.))
        .child(right(40.))
        .child(left(44., true))
        .child(right(48.)),
      MessageStyle::Compact => frame
        .child(left(20., false))
        .child(left(52., true))
        .child(left(64., false))
        .child(left(44., true))
        .child(left(28., false)),
      // Time, the sender right-aligned against a rule that runs down the rows, then the text.
      MessageStyle::Irc => {
        let column = |widths: [f32; 5], strong: bool, end: bool| {
          v_flex()
            .flex_shrink_0()
            .gap_1p5()
            .when(end, gpui_kit::Styled::items_end)
            .children(widths.map(|width| line(width, strong)))
        };
        frame.child(
          h_flex()
            .gap_1p5()
            .child(column([12.; 5], false, false))
            .child(
              div()
                .w(px(22.))
                .flex_shrink_0()
                .child(column([18., 12., 22., 18., 14.], true, true)),
            )
            .child(div().w(px(1.5)).flex_shrink_0().self_stretch().bg(rgb(MUTED)).opacity(0.6))
            .child(column([44., 30., 50., 38., 46.], false, false)),
        )
      },
    };
    Self::preview_option(id, drawing, label, selected)
      .on_click(move |_, _, cx| Settings::update(cx, |settings| settings.message_style = value))
  }

  /// A preview card over its label: the card's accent border alone marks the choice, and the label under it turns
  /// accent. The border is drawn in both states, so picking one moves nothing.
  fn preview_option(id: &'static str, drawing: Div, label: &'static str, selected: bool) -> Stateful<Div> {
    v_flex().id(id).gap_2().items_center().cursor_pointer().child(drawing).child(
      div()
        .text_size(FONT_MD)
        .font_weight(if selected {
          FontWeight::SEMIBOLD
        } else {
          FontWeight::NORMAL
        })
        .text_color(rgb(if selected { ACCENT } else { TEXT }))
        .child(label),
    )
  }

  /// A layout choice: a schematic of the window arrangement over its label.
  fn layout_option(value: Layout, current: Layout) -> Stateful<Div> {
    let selected = value == current;
    let id = match value {
      Layout::GoogleChat => "layout-google-chat",
      Layout::Messages => "layout-messages",
      Layout::Rail => "layout-rail",
      Layout::Irc => "layout-irc",
    };
    let line = |width: f32, strong: bool| {
      div()
        .h(px(5.))
        .w(px(width))
        .rounded_full()
        .flex_shrink_0()
        .bg(rgb(if strong { TEXT } else { MUTED }))
        .opacity(if strong { 0.85 } else { 0.4 })
    };
    // One list row: an avatar dot and two text lines.
    let row = || {
      h_flex()
        .gap_1()
        .items_center()
        .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(rgb(MUTED)).opacity(0.5))
        .child(v_flex().gap(px(2.)).child(line(22., true)).child(line(14., false)))
    };
    let sidebar = || {
      v_flex()
        .w(px(36.))
        .flex_shrink_0()
        .gap_1p5()
        .child(line(30., true))
        .child(line(22., false))
        .child(line(28., false))
        .child(line(20., false))
    };
    let list = || {
      v_flex()
        .w(px(40.))
        .flex_shrink_0()
        .gap_1()
        .child(row())
        .child(row())
        .child(row())
    };
    let rail = || {
      v_flex()
        .w(px(10.))
        .flex_shrink_0()
        .gap_1p5()
        .items_center()
        .children((0..4).map(|_| div().size(px(7.)).rounded(RADIUS_XS).bg(rgb(MUTED)).opacity(0.5)))
    };
    // IRC: a column of single short lines, no avatars; the buffer list is wider than the nick list.
    let names = |width: f32, lengths: [f32; 5]| {
      v_flex()
        .w(px(width))
        .flex_shrink_0()
        .gap(px(4.))
        .children(lengths.into_iter().enumerate().map(|(ix, length)| line(length, ix == 1)))
    };
    let panel = || {
      v_flex()
        .flex_1()
        .h_full()
        .p_1p5()
        .gap_1p5()
        .rounded(RADIUS_XS)
        .bg(rgb(BUBBLE))
        .child(line(30., true))
        .child(line(46., false))
        .child(line(38., false))
    };
    let frame = h_flex()
      .w(px(LAYOUT_CARD_WIDTH))
      .h(px(92.))
      .p_2()
      .gap_1p5()
      .rounded(RADIUS_LG)
      .border_2()
      .border_color(rgb(if selected { ACCENT } else { BORDER }))
      .bg(rgb(BG));
    let drawing = match value {
      Layout::GoogleChat => frame.child(sidebar()).child(panel()),
      Layout::Messages => frame.child(list()).child(panel()),
      Layout::Rail => frame.child(rail()).child(list()).child(panel()),
      Layout::Irc => frame
        .child(names(26., [20., 26., 16., 22., 18.]))
        .child(panel())
        .child(names(18., [16., 12., 18., 14., 10.])),
    };
    Self::preview_option(id, drawing, value.label(), selected)
      .on_click(move |_, _, cx| Settings::update(cx, |settings| settings.layout = value))
  }

  /// A line of the permissions list: its state, and a button that asks macOS or opens the right pane of
  /// System Settings.
  #[cfg(target_os = "macos")]
  fn permission(
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    status: Option<Status>,
    first: bool,
    act: impl Fn(&mut App) + 'static,
  ) -> Div {
    let (color, state) = match status {
      Some(Status::Allowed) => (GREEN, tr!("settings.permissions.allowed")),
      Some(Status::Denied) => (RED, tr!("settings.permissions.denied")),
      Some(Status::NotAsked) => (MUTED, tr!("settings.permissions.not_asked")),
      None => (MUTED, tr!("settings.permissions.unavailable")),
    };
    let button = status.map(|status| {
      div()
        .id(id)
        .px_3()
        .py_1()
        .flex_shrink_0()
        .rounded_full()
        .bg(control_fill())
        .text_size(FONT_SM)
        .cursor_pointer()
        .hover(|button| button.opacity(0.85))
        .on_click(move |_, _, cx| act(cx))
        .child(if status == Status::NotAsked {
          tr!("settings.permissions.ask")
        } else {
          tr!("settings.permissions.open")
        })
    });
    Self::row(title, detail, first)
      .child(
        h_flex()
          .w(px(110.))
          .flex_shrink_0()
          .gap_1p5()
          .items_center()
          .child(if status == Some(Status::Allowed) {
            icon(Icon::Check, 14., color).into_any_element()
          } else {
            div().size(px(8.)).rounded_full().bg(rgb(color)).into_any_element()
          })
          .child(div().text_size(FONT_SM).text_color(rgb(color)).child(state)),
      )
      .child(div().w(px(108.)).flex_shrink_0().flex().justify_end().children(button))
  }

  /// Show the saved choice, not the language still in use until the next launch.
  fn language_select(
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> (Entity<SelectState<Vec<LanguageChoice>>>, Subscription) {
    let choices: Vec<_> = std::iter::once(LanguageChoice { tag: None, name: tr!("common.system") })
      .chain(
        gchat_core::language::choices()
          .iter()
          .map(|&(tag, name)| LanguageChoice { tag: Some(tag), name }),
      )
      .collect();
    let saved = cx.global::<Settings>().language.as_deref();
    let selected = IndexPath::new(choices.iter().position(|choice| choice.tag == saved).unwrap_or(0));
    let select = cx.new(|cx| SelectState::new(choices, Some(selected), window, cx));
    let sub = cx.subscribe(&select, |_, _, event: &SelectEvent<Vec<LanguageChoice>>, cx| {
      if let SelectEvent::Confirm(Some(tag)) = event {
        Settings::update(cx, |settings| settings.language = tag.map(str::to_owned));
      }
    });
    (select, sub)
  }

  /// The themes of one appearance, the saved one selected.
  fn theme_select(dark: bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<SelectState<Vec<ThemeChoice>>> {
    let choices = ThemeChoice::of(dark);
    let selected = Self::saved_theme_row(&choices, dark, cx);
    cx.new(|cx| SelectState::new(choices, selected, window, cx))
  }

  /// Where the saved theme of one appearance sits in its select.
  fn saved_theme_row(choices: &[ThemeChoice], dark: bool, cx: &App) -> Option<IndexPath> {
    let settings = cx.global::<Settings>();
    let saved = crate::theme::find(
      if dark {
        &settings.dark_theme
      } else {
        &settings.light_theme
      },
      dark,
    );
    choices.iter().position(|choice| choice.index == saved).map(IndexPath::new)
  }

  fn sync_theme_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    for (select, dark) in [(self.dark_theme.clone(), true), (self.light_theme.clone(), false)] {
      let saved = Self::saved_theme_row(&ThemeChoice::of(dark), dark, cx);
      if select.read(cx).selected_index(cx) != saved {
        select.update(cx, |select, cx| select.set_selected_index(saved, window, cx));
      }
    }
  }

  /// The interface fonts, or the system monospaced font, with the saved family selected. A saved family that is no
  /// longer installed shows System, as the windows draw it.
  fn font_select(
    mono: bool,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> Entity<SelectState<SearchableVec<FontChoice>>> {
    let settings = cx.global::<Settings>();
    let shown = if mono {
      settings.shown_mono_font(cx)
    } else {
      settings.shown_font(cx)
    };
    let choices = FontChoice::all(cx);
    let selected = choices
      .iter()
      .position(|choice| choice.family.as_deref() == shown.as_deref())
      .map(IndexPath::new);
    cx.new(|cx| SelectState::new(SearchableVec::new(choices), selected, window, cx).searchable(true))
  }

  fn fonts(&self) -> Div {
    let field = |select: &Entity<SelectState<SearchableVec<FontChoice>>>, id: &'static str| {
      Self::select_field(
        Select::new(select)
          .id(id)
          .search_placeholder(tr!("settings.search_fonts"))
          .menu_width(px(260.)),
      )
    };
    Self::group(
      tr!("settings.fonts"),
      Self::card()
        .child(Self::row(tr!("settings.font"), tr!("settings.font_detail"), true).child(field(&self.font, "font")))
        .child(
          Self::row(tr!("settings.mono_font"), tr!("settings.mono_detail"), false)
            .child(field(&self.mono_font, "mono-font")),
        ),
    )
  }

  /// The windows of activity the conversation list keeps, the saved one selected, and what picking one writes.
  fn list_window_select(
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> (Entity<SelectState<Vec<ListWindow>>>, Subscription) {
    let saved = cx.global::<Settings>().list_window;
    let selected = ListWindow::ALL.iter().position(|choice| *choice == saved).map(IndexPath::new);
    let select = cx.new(|cx| SelectState::new(ListWindow::ALL.to_vec(), selected, window, cx));
    let sub = cx.subscribe(&select, |_, _, event: &SelectEvent<Vec<ListWindow>>, cx| {
      let SelectEvent::Confirm(Some(choice)) = event else {
        return;
      };
      let choice = *choice;
      Settings::update(cx, |settings| settings.list_window = choice);
    });
    (select, sub)
  }

  /// Where a thread opens, the saved one selected, and what picking one writes.
  fn thread_view_select(
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> (Entity<SelectState<Vec<ThreadView>>>, Subscription) {
    let saved = cx.global::<Settings>().thread_view;
    let selected = ThreadView::ALL.iter().position(|choice| *choice == saved).map(IndexPath::new);
    let select = cx.new(|cx| SelectState::new(ThreadView::ALL.to_vec(), selected, window, cx));
    let sub = cx.subscribe(&select, |_, _, event: &SelectEvent<Vec<ThreadView>>, cx| {
      let SelectEvent::Confirm(Some(choice)) = event else {
        return;
      };
      let choice = *choice;
      Settings::update(cx, |settings| settings.thread_view = choice);
    });
    (select, sub)
  }

  /// Where a thread opens.
  fn threads_row(&self) -> Div {
    Self::row(tr!("settings.threads"), tr!("settings.thread_detail"), true)
      .child(Self::select_field(Select::new(&self.thread_view).id("thread-view")))
  }

  fn appearance(&self, settings: Settings) -> Div {
    v_flex()
      .gap_5()
      .child(Self::group(
        tr!("settings.language"),
        Self::card().child(
          Self::row(tr!("settings.display_language"), tr!("settings.restart_language"), true)
            .child(Self::select_field(Select::new(&self.language).id("language"))),
        ),
      ))
      .child(Self::group(
        tr!("settings.theme"),
        Self::card()
          .child(
            Self::row(tr!("settings.color_mode"), tr!("settings.color_detail"), true)
              .child(Self::appearance_picker(settings.appearance)),
          )
          .child(
            Self::row(
              tr!("settings.dark_theme"),
              tr!("settings.preview", shortcut = keys::text("secondary-shift-t")),
              false,
            )
            .child(Self::select_field(Select::new(&self.dark_theme).id("dark-theme"))),
          )
          .child(
            Self::row(tr!("settings.light_theme"), tr!("settings.light_detail"), false)
              .child(Self::select_field(Select::new(&self.light_theme).id("light-theme"))),
          ),
      ))
      .child(self.fonts())
  }

  /// How messages are drawn, and where a thread opens.
  fn messages(&self, settings: Settings) -> Div {
    v_flex()
      .gap_5()
      .child(Self::group(
        tr!("settings.message_style"),
        Self::card().py_4().child(
          h_flex()
            .gap_4()
            .child(Self::message_style_option(MessageStyle::Comfortable, settings.message_style))
            .child(Self::message_style_option(MessageStyle::Compact, settings.message_style))
            .child(Self::message_style_option(MessageStyle::Irc, settings.message_style)),
        ),
      ))
      .child(Self::group(tr!("settings.threads"), Self::card().child(self.threads_row())))
  }

  /// How the window is arranged: the layout and its sidebar, which conversations the list shows, and the view buttons.
  /// `per_row` is how many layout cards share a row: all of them when the pane is wide enough, else two.
  fn layout(&self, settings: Settings, per_row: usize) -> Div {
    v_flex()
      .gap_5()
      .child(Self::group(
        tr!("settings.layout"),
        Self::card()
          // Whole rows rather than a wrap, so no card is left on a row by itself.
          .child(
            v_flex().gap_4().py_4().children(Layout::ALL.chunks(per_row).map(|cards| {
              h_flex()
                .gap(px(LAYOUT_CARD_GAP))
                .children(cards.iter().map(|value| Self::layout_option(*value, settings.layout)))
            })),
          )
          .child(
            Self::row(
              tr!("settings.auto_hide"),
              tr!("settings.auto_hide_detail"),
              false,
            )
            .child(Self::toggle("sidebar-autohide", settings.sidebar == SidebarMode::AutoHide).on_click(|_, _, cx| {
              Settings::update(cx, |settings| {
                settings.sidebar = if settings.sidebar == SidebarMode::AutoHide {
                  SidebarMode::Open
                } else {
                  SidebarMode::AutoHide
                };
              });
            })),
          )
          .child(
            Self::row(
              tr!("settings.sidebar_position"),
              tr!("settings.sidebar_detail"),
              false,
            )
            .child(Self::side_picker(settings.sidebar_side)),
          ),
      ))
      .child(Self::group(
        tr!("settings.list"),
        Self::card().child(
          Self::row(tr!("settings.spaces"), tr!("settings.spaces_detail"), true)
            .child(Self::select_field(Select::new(&self.list_window).id("list-window"))),
        ),
      ))
      .child(Self::group(
        tr!("settings.view_buttons"),
        Self::card()
          .child(
            Self::row(tr!("settings.show_mentions"), tr!("settings.mentions_detail"), true).child(
              Self::toggle("show-mentions", settings.show_mentions)
                .on_click(|_, _, cx| Settings::update(cx, |settings| settings.show_mentions.toggle())),
            ),
          )
          .child(
            Self::row(tr!("settings.show_starred"), tr!("settings.starred_detail"), false).child(
              Self::toggle("show-starred", settings.show_starred)
                .on_click(|_, _, cx| Settings::update(cx, |settings| settings.show_starred.toggle())),
            ),
          ),
      ))
  }

  /// Linux: the switch for the app's own desktop entry, while the app is an `AppImage` that may add one or has one to
  /// remove (`desktop_entry.rs`).
  #[cfg(target_os = "linux")]
  fn desktop(cx: &App) -> Option<Div> {
    if !cx.try_global::<crate::desktop_entry::Integration>()?.switch() {
      return None;
    }
    let on = cx.global::<Settings>().desktop_entry == crate::desktop_entry::Choice::Yes;
    Some(Self::group(
      tr!("settings.desktop"),
      Self::card().child(
        Self::row(tr!("settings.show_desktop"), tr!("settings.desktop_detail"), true)
          .child(Self::toggle("desktop-entry", on).on_click(move |_, _, cx| crate::desktop_entry::set(!on, cx))),
      ),
    ))
  }

  /// Only an `AppImage` on Linux installs a desktop entry of its own.
  #[cfg(not(target_os = "linux"))]
  const fn desktop(_: &App) -> Option<Div> {
    None
  }

  fn calls(settings: Settings) -> Div {
    // Only macOS has a call window (elsewhere meetings open in the browser), so its switch shows only there.
    let call_window = cfg!(target_os = "macos");
    v_flex()
      .gap_5()
      .child(Self::group(
        tr!("common.meet"),
        Self::card()
          .when(call_window, |card| {
            card.child(
              Self::row(
                tr!("settings.builtin_meet"),
                if settings.meet {
                  tr!("settings.builtin_detail").to_string()
                } else {
                  feature_off(tr!("common.meet"), tr!("settings.meet_disabled"))
                },
                true,
              )
              .child(Self::gated_toggle(
                "meet-builtin",
                settings.meet_builtin,
                settings.meet,
                |settings| {
                  settings.meet_builtin.toggle();
                },
              )),
            )
          })
          .child(
            Self::row(tr!("settings.auto_join"), tr!("settings.auto_join_detail"), !call_window).child(
              Self::toggle("meet-auto-open", settings.meet_auto_open)
                .on_click(|_, _, cx| Settings::update(cx, |settings| settings.meet_auto_open.toggle())),
            ),
          ),
      ))
      .when(call_window, |calls| {
        let options = [
          (
            CallCamera::StartOff,
            "camera-start-off",
            tr!("settings.camera_start_off"),
            tr!("settings.camera_start_off_detail"),
          ),
          (
            CallCamera::StartOn,
            "camera-start-on",
            tr!("settings.camera_start_on"),
            tr!("settings.camera_start_on_detail"),
          ),
          (
            CallCamera::AlwaysOff,
            "camera-always-off",
            tr!("settings.camera_off"),
            tr!("settings.camera_off_detail"),
          ),
        ];
        let mut choices = Self::card();
        for (ix, (value, id, title, detail)) in options.into_iter().enumerate() {
          choices = choices.child(
            Self::row(title, detail, ix == 0)
              .id(id)
              .cursor_pointer()
              .on_click(move |_, _, cx| Settings::update(cx, |settings| settings.call_camera = value))
              .child(Self::radio(value == settings.call_camera)),
          );
        }
        calls.child(Self::group(tr!("settings.camera"), choices))
      })
  }

  fn radio(selected: bool) -> Div {
    div()
      .size(px(16.))
      .flex()
      .flex_shrink_0()
      .items_center()
      .justify_center()
      .rounded_full()
      .border_2()
      .border_color(rgb(if selected { ACCENT } else { MUTED }))
      .when(selected, |radio| radio.child(div().size(px(8.)).rounded_full().bg(rgb(ACCENT))))
  }

  /// A time of day with a button on each side that moves it half an hour.
  fn stepper(id: &str, minute: u16, change: impl Fn(u16, &mut App) + Clone + 'static) -> Div {
    let step = |id: String, label: &'static str, to: u16| {
      let change = change.clone();
      div()
        .id(SharedString::from(id))
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(control_fill())
        .text_size(FONT_LG)
        .cursor_pointer()
        .hover(|button| button.opacity(0.85))
        .on_click(move |_, _, cx| change(to, cx))
        .child(label)
    };
    h_flex()
      .flex_shrink_0()
      .gap_2()
      .items_center()
      .child(step(format!("{id}-earlier"), "−", (minute + 1440 - 30) % 1440))
      .child(div().w(px(76.)).text_size(FONT_MD).text_center().child(status::clock(minute)))
      .child(step(format!("{id}-later"), "+", (minute + 30) % 1440))
  }

  fn status(settings: Settings) -> Div {
    let options = [
      (
        ActivityStatus::Automatic,
        "status-automatic",
        tr!("settings.status.automatic"),
        tr!("settings.status.automatic_detail"),
      ),
      (
        ActivityStatus::AutomaticInHours,
        "status-automatic-hours",
        tr!("settings.status.automatic_hours"),
        tr!("settings.status.automatic_hours_detail"),
      ),
      (
        ActivityStatus::OnlineInHours,
        "status-online-hours",
        tr!("settings.status.online_hours"),
        tr!("settings.status.online_hours_detail"),
      ),
      (
        ActivityStatus::AlwaysOnline,
        "status-online",
        tr!("settings.status.always_online"),
        tr!("settings.status.online_detail"),
      ),
      (
        ActivityStatus::AlwaysOffline,
        "status-offline",
        tr!("settings.status.always_offline"),
        tr!("settings.status.offline_detail"),
      ),
    ];
    let mut choices = Self::card();
    for (ix, (value, id, title, detail)) in options.into_iter().enumerate() {
      choices = choices.child(
        Self::row(title, detail, ix == 0)
          .id(id)
          .cursor_pointer()
          .on_click(move |_, _, cx| Settings::update(cx, |settings| settings.status = value))
          .child(Self::radio(value == settings.status)),
      );
    }
    let out = v_flex().gap_5().child(Self::group(tr!("settings.status.show"), choices));
    if !matches!(
      settings.status,
      ActivityStatus::AutomaticInHours | ActivityStatus::OnlineInHours
    ) {
      return out;
    }
    let hours = Self::card()
      .child(
        Self::row(tr!("settings.status.from"), tr!("settings.status.from_detail"), true).child(Self::stepper(
          "hours-start",
          settings.hours_start,
          |minute, cx| Settings::update(cx, |settings| settings.hours_start = minute),
        )),
      )
      .child(
        Self::row(tr!("settings.status.to"), tr!("settings.status.to_detail"), false).child(Self::stepper(
          "hours-end",
          settings.hours_end,
          |minute, cx| Settings::update(cx, |settings| settings.hours_end = minute),
        )),
      );
    out.child(Self::group(tr!("settings.status.hours"), hours))
  }

  /// Changes the do-not-disturb schedules here and in Google Chat.
  fn change_dnd(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut DndSchedules)) {
    let Some(mut schedules) = cx.global::<DndState>().0.clone() else {
      return;
    };
    change(&mut schedules);
    cx.set_global(DndState(Some(schedules.clone())));
    self.core.send(Command::SaveDnd(schedules));
  }

  fn notifications(&self, settings: Settings, cx: &mut Context<Self>) -> Div {
    let mut sounds = h_flex().flex_wrap().gap_2().py_3();
    for sound in Sound::ALL {
      let selected = sound == settings.sound.resolved();
      sounds = sounds.child(
        div()
          .id(("notification-sound", sound as usize))
          .px_3()
          .py_1()
          .rounded_full()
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
          .text_size(FONT_SM)
          .cursor_pointer()
          .hover(|button| button.opacity(0.85))
          .on_click(move |_, _, cx| {
            Settings::update(cx, |settings| settings.sound = sound);
            #[cfg(target_os = "macos")]
            sound.preview();
          })
          .child(sound.label()),
      );
    }
    let mail = Self::row(
      tr!("settings.new_mail"),
      if settings.mail {
        tr!("settings.new_mail_detail").to_string()
      } else {
        feature_off(tr!("common.mail"), tr!("settings.mail_disabled"))
      },
      true,
    )
    .child(Self::gated_toggle(
      "mail-notify",
      settings.mail_notify,
      settings.mail,
      |settings| {
        settings.mail_notify.toggle();
      },
    ));
    let out = v_flex()
      .gap_5()
      .child(Self::group(tr!("settings.notification_sound"), Self::card().child(sounds)))
      .child(Self::group(tr!("common.mail"), Self::card().child(mail)))
      .child(Self::group(
        tr!("common.calendar"),
        Self::card().child(
          Self::row(
            tr!("settings.event_reminders"),
            if settings.calendar {
              tr!("settings.reminders_detail").to_string()
            } else {
              feature_off(tr!("common.calendar"), tr!("settings.reminders_detail"))
            },
            true,
          )
          .child(Self::gated_toggle(
            "event-reminders",
            settings.event_reminders,
            settings.calendar,
            |settings| {
              settings.event_reminders.toggle();
            },
          )),
        ),
      ));

    let Some(dnd) = cx.global::<DndState>().0.clone() else {
      let waiting = Self::row(tr!("settings.schedule_reading"), tr!("settings.schedule_waiting"), true);
      return out.child(Self::group(tr!("settings.schedules"), Self::card().child(waiting)));
    };
    let mut list = Self::card();
    for (ix, schedule) in dnd.schedules.iter().enumerate() {
      let editing = self.editing == Some(ix);
      let times = status::schedule_range(schedule.start, schedule.end);
      list = list.child(
        Self::row(times, status::days_text(&schedule.days), ix == 0)
          .child(
            Self::pill(
              ("dnd-edit", ix),
              if editing {
                tr!("common.done")
              } else {
                tr!("common.edit")
              },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
              this.editing = (!editing).then_some(ix);
              cx.notify();
            })),
          )
          .child(
            Self::pill(("dnd-delete", ix), tr!("common.delete")).on_click(cx.listener(move |this, _, _, cx| {
              this.editing = None;
              this.change_dnd(cx, |dnd| {
                if ix < dnd.schedules.len() {
                  dnd.schedules.remove(ix);
                }
              });
            })),
          )
          .child(
            Self::toggle(("dnd-on", ix), schedule.enabled).on_click(cx.listener(move |this, _, _, cx| {
              this.change_dnd(cx, |dnd| {
                if let Some(schedule) = dnd.schedules.get_mut(ix) {
                  schedule.enabled.toggle();
                }
              });
            })),
          ),
      );
      if editing {
        list = list.child(self.schedule_editor(ix, schedule, cx));
      }
    }
    list = list
      .child(
        Self::row(
          tr!("settings.new_schedule"),
          tr!("settings.new_schedule_detail"),
          dnd.schedules.is_empty(),
        )
        .child(Self::pill("dnd-new", tr!("settings.create_schedule")).on_click(cx.listener(
          |this, _, _, cx| {
            let mut added = None;
            this.change_dnd(cx, |dnd| {
              dnd.schedules.push(DndSchedule {
                days: vec![1, 2, 3, 4, 5],
                start: 19 * 60,
                end: 7 * 60,
                enabled: true,
              });
              added = Some(dnd.schedules.len() - 1);
            });
            this.editing = added;
          },
        ))),
      )
      .child(
        Self::row(
          tr!("settings.schedule_zone"),
          tr!("settings.device_zone", zone = gchat_core::device_time_zone()),
          false,
        )
        .child(
          Self::toggle("dnd-zone", dnd.match_time_zone).on_click(cx.listener(|this, _, _, cx| {
            this.change_dnd(cx, |dnd| dnd.match_time_zone.toggle());
          })),
        ),
      );
    out.child(Self::group(tr!("settings.schedules"), list))
  }

  /// The days and the two times of one schedule, under its row.
  fn schedule_editor(&self, ix: usize, schedule: &DndSchedule, cx: &mut Context<Self>) -> Div {
    let mut days = h_flex().gap_1p5();
    // The display order is regional, but Google Chat always numbers Monday as 1 and Sunday as 7.
    for weekday in crate::dates::first_weekday().cycle_forward().take(7) {
      let day = weekday.to_monday_one_offset() as u8;
      let on = schedule.days.contains(&day);
      days = days.child(
        div()
          .id(("dnd-day", ix * 10 + day as usize))
          .w(px(44.))
          .py_1()
          .flex()
          .justify_center()
          .rounded_full()
          .border_1()
          .border_color(if on {
            rgb(ACCENT)
          } else {
            transparent_black().into()
          })
          .bg(if on { rgb(ACCENT_BG) } else { control_fill() })
          .text_size(FONT_SM)
          .text_color(rgb(if on { TEXT } else { MUTED }))
          .cursor_pointer()
          .on_click(cx.listener(move |this, _, _, cx| {
            this.change_dnd(cx, |dnd| {
              let Some(schedule) = dnd.schedules.get_mut(ix) else {
                return;
              };
              match schedule.days.iter().position(|held| *held == day) {
                // A schedule keeps at least one day.
                Some(_) if schedule.days.len() == 1 => {},
                Some(at) => drop(schedule.days.remove(at)),
                None => schedule.days.push(day),
              }
            });
          }))
          .child(crate::dates::weekday_name(weekday)),
      );
    }
    let time = |id: String, start: bool, minute: u16| {
      let view = cx.weak_entity();
      Self::stepper(&id, minute, move |minute, cx| {
        view
          .update(cx, |this, cx| {
            this.change_dnd(cx, |dnd| {
              let Some(schedule) = dnd.schedules.get_mut(ix) else {
                return;
              };
              *(if start {
                &mut schedule.start
              } else {
                &mut schedule.end
              }) = minute;
            });
          })
          .ok();
      })
    };
    let label = |text: &'static str| div().text_size(FONT_SM).text_color(rgb(MUTED)).child(text);
    v_flex().pb_3().gap_3().child(days).child(
      h_flex()
        .gap_3()
        .items_center()
        .child(label(tr!("settings.status.range_from")))
        .child(time(format!("dnd-start-{ix}"), true, schedule.start))
        .child(label(tr!("settings.status.until")))
        .child(time(format!("dnd-end-{ix}"), false, schedule.end)),
    )
  }

  #[cfg(target_os = "macos")]
  fn permissions(&self) -> Div {
    let Allowed { camera, microphone, notifications } = self.allowed;
    Self::group(
      tr!("settings.permissions.mac"),
      Self::card()
        .child(Self::permission(
          "camera",
          tr!("settings.camera"),
          tr!("settings.permissions.camera"),
          Some(camera),
          true,
          move |cx: &mut App| match camera {
            Status::NotAsked => permissions::request_camera(),
            _ => cx.open_url(CAMERA_PANE),
          },
        ))
        .child(Self::permission(
          "microphone",
          tr!("settings.microphone"),
          tr!("settings.permissions.microphone"),
          Some(microphone),
          false,
          move |cx: &mut App| match microphone {
            Status::NotAsked => permissions::request_microphone(),
            _ => cx.open_url(MICROPHONE_PANE),
          },
        ))
        .child(Self::permission(
          "notifications",
          tr!("settings.notifications"),
          tr!("settings.permissions.notifications"),
          notifications,
          false,
          move |cx| match notifications {
            Some(Status::NotAsked) => notify::request(),
            _ => cx.open_url(NOTIFICATIONS_PANE),
          },
        )),
    )
  }

  /// The reset button's two clicks: the first arms it for a few seconds, the second puts the default back.
  fn reset_instruction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !self.reset_armed {
      self.reset_armed = true;
      self._reset_disarm = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(Duration::from_secs(4)).await;
        let _ = this.update(cx, |this, cx| {
          this.reset_armed = false;
          cx.notify();
        });
      }));
      cx.notify();
      return;
    }
    self.reset_armed = false;
    self._reset_disarm = None;
    self
      .rewrite_instruction
      .update(cx, |state, cx| state.set_value(DEFAULT_REWRITE_INSTRUCTION, window, cx));
    Settings::update(cx, |settings| settings.rewrite_instruction = DEFAULT_REWRITE_INSTRUCTION.into());
    cx.notify();
  }

  /// Saves the instructions once typing has paused for a moment, instead of on every keystroke.
  fn save_instruction(&mut self, cx: &mut Context<Self>) {
    self.instruction_save = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(INSTRUCTION_SAVE_DELAY).await;
      let _ = this.update(cx, |this, cx| {
        this.instruction_save = None;
        Settings::commit(cx);
      });
    }));
  }

  /// Rewrite's Model and Effort selects, holding only Harness default until `sync_rewrite` fills them, and what
  /// picking one writes. A new model drops a saved effort it does not offer.
  fn rewrite_selects(
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> (
    Entity<SelectState<SearchableVec<ModelChoice>>>,
    Entity<SelectState<Vec<EffortChoice>>>,
    [Subscription; 2],
  ) {
    let model = cx.new(|cx| {
      SelectState::new(
        SearchableVec::new(vec![ModelChoice::harness_default()]),
        Some(IndexPath::new(0)),
        window,
        cx,
      )
      .searchable(true)
    });
    let effort = cx.new(|cx| SelectState::new(vec![EffortChoice::new(None)], Some(IndexPath::new(0)), window, cx));
    let subs = [
      cx.subscribe(&model, |this, _, event: &SelectEvent<SearchableVec<ModelChoice>>, cx| {
        let SelectEvent::Confirm(Some(model)) = event else {
          return;
        };
        let model = model.clone();
        let tool = cx.global::<Settings>().rewrite;
        let efforts = rewrite::efforts(tool, this.listed_models(tool), model.as_deref());
        Settings::update(cx, |settings| {
          let choice = settings.rewrite_choices.entry(tool).or_default();
          if choice.effort.as_ref().is_some_and(|effort| !efforts.contains(effort)) {
            choice.effort = None;
          }
          choice.model = model;
        });
      }),
      cx.subscribe(&effort, |_, _, event: &SelectEvent<Vec<EffortChoice>>, cx| {
        let SelectEvent::Confirm(Some(effort)) = event else {
          return;
        };
        let effort = effort.clone();
        Settings::update(cx, |settings| {
          let tool = settings.rewrite;
          settings.rewrite_choices.entry(tool).or_default().effort = effort;
        });
      }),
    ];
    (model, effort, subs)
  }

  /// What listing `tool`'s models answered, if it has.
  fn rewrite_listing(&self, tool: RewriteTool) -> Option<&Result<Arc<Vec<Model>>, String>> {
    self
      .rewrite_models
      .as_ref()
      .filter(|(listed, _)| *listed == tool)
      .map(|(_, models)| models)
  }

  /// `tool`'s models, none while they are not listed or listing them failed.
  fn listed_models(&self, tool: RewriteTool) -> &[Model] {
    match self.rewrite_listing(tool) {
      Some(Ok(models)) => models,
      _ => &[],
    }
  }

  /// Lists the current tool's models off the UI thread, unless they are listed or on their way. `retry` lists them
  /// again after a failure, for coming back to the section.
  fn load_rewrite_models(&mut self, retry: bool, window: &mut Window, cx: &mut Context<Self>) {
    let tool = cx.global::<Settings>().rewrite;
    let listed = match self.rewrite_listing(tool) {
      Some(Ok(_)) => true,
      Some(Err(_)) => !retry,
      None => false,
    };
    let on_its_way = self.rewrite_load.as_ref().is_some_and(|(loading, _)| *loading == tool);
    if tool == RewriteTool::Off || listed || on_its_way {
      return;
    }
    let task = cx.spawn_in(window, async move |this, cx| {
      let listed = cx.background_executor().spawn(async move { rewrite::models(tool) }).await;
      let _ = this.update_in(cx, |this, window, cx| {
        this.rewrite_load = None;
        this.rewrite_models = Some((tool, listed.map(Arc::new)));
        this.sync_rewrite(window, cx);
        cx.notify();
      });
    });
    self.rewrite_load = Some((tool, task));
  }

  /// Keeps the Model and Effort selects on the current tool's models and saved choice, and lists the models while
  /// the section is on screen and the tool has none yet. The items are made again only when one of those changed.
  fn sync_rewrite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.section == Section::Rewrite {
      self.load_rewrite_models(false, window, cx);
    }
    let settings = cx.global::<Settings>();
    let tool = settings.rewrite;
    let shown = RewriteShown {
      tool,
      models: self.rewrite_listing(tool).cloned(),
      choice: settings.rewrite_choice(),
    };
    if self.rewrite_shown.as_ref() == Some(&shown) {
      return;
    }
    let models = self.listed_models(tool);
    let RewriteChoice { model, effort } = &shown.choice;
    // A saved model the tool no longer lists still shows, by its id, instead of reading as Harness default.
    let mut model_items = vec![ModelChoice::harness_default()];
    if let Some(id) = model
      && !models.iter().any(|listed| listed.id == *id)
    {
      model_items.push(ModelChoice { id: Some(id.clone()), label: id.clone() });
    }
    model_items.extend(models.iter().map(|listed| ModelChoice {
      id: Some(listed.id.clone()),
      label: listed.label.clone(),
    }));
    let efforts = rewrite::efforts(tool, models, model.as_deref());
    self.rewrite_has_efforts = !efforts.is_empty();
    let mut effort_items = vec![EffortChoice::new(None)];
    if let Some(saved) = effort
      && self.rewrite_has_efforts
      && !efforts.contains(saved)
    {
      effort_items.push(EffortChoice::new(Some(saved.clone())));
    }
    effort_items.extend(efforts.into_iter().map(|effort| EffortChoice::new(Some(effort))));
    self.rewrite_model.update(cx, |select, cx| {
      select.set_items(SearchableVec::new(model_items), window, cx);
      select.set_selected_value(model, window, cx);
    });
    self.rewrite_effort.update(cx, |select, cx| {
      select.set_items(effort_items, window, cx);
      select.set_selected_value(effort, window, cx);
    });
    self.rewrite_shown = Some(shown);
  }

  /// The Model row: what listing the models is doing, or why it failed, under its title.
  fn rewrite_model_row(&self, tool: RewriteTool) -> Div {
    let loading = self.rewrite_load.as_ref().is_some_and(|(loading, _)| *loading == tool);
    let (detail, tone): (SharedString, Tone) = match self.rewrite_listing(tool) {
      _ if loading => (tr!("settings.models_loading").into(), MUTED),
      None => (tr!("settings.models_loading").into(), MUTED),
      Some(Err(error)) => (error.clone().into(), RED),
      Some(Ok(_)) => (tr!("settings.model_detail").into(), MUTED),
    };
    Self::tinted_row(tr!("settings.model"), detail, tone, false).child(Self::select_field(
      Select::new(&self.rewrite_model)
        .id("rewrite-model")
        .search_placeholder(tr!("settings.model_search"))
        .menu_width(px(320.)),
    ))
  }

  fn rewrite(&self, settings: Settings, cx: &mut Context<Self>) -> Div {
    let customized = settings.rewrite_instruction != DEFAULT_REWRITE_INSTRUCTION;
    let armed = self.reset_armed;
    Self::card()
      .child(
        Self::row(tr!("settings.tool"), tr!("settings.tool_detail"), true)
          .child(Self::rewrite_picker(settings.rewrite)),
      )
      .when(settings.rewrite != RewriteTool::Off, |card| {
        card
          .child(self.rewrite_model_row(settings.rewrite))
          .when(self.rewrite_has_efforts, |card| {
            card.child(
              Self::row(tr!("settings.effort"), tr!("settings.effort_detail"), false)
                .child(Self::select_field(Select::new(&self.rewrite_effort).id("rewrite-effort"))),
            )
          })
      })
      .child(
        Self::row(tr!("settings.always"), tr!("settings.always_detail"), false).child(
          Self::toggle("rewrite-always", settings.rewrite_always)
            .on_click(|_, _, cx| Settings::update(cx, |settings| settings.rewrite_always.toggle())),
        ),
      )
      .child(
        Self::row(tr!("settings.context"), tr!("settings.context_detail"), false).child(
          Self::toggle("rewrite-context", settings.rewrite_context)
            .on_click(|_, _, cx| Settings::update(cx, |settings| settings.rewrite_context.toggle())),
        ),
      )
      .child(
        v_flex()
          .py_3()
          .gap_1()
          .border_t_1()
          .border_color(rgb(BORDER))
          .child(
            h_flex()
              .gap_4()
              .items_start()
              .child(
                v_flex()
                  .flex_1()
                  .min_w_0()
                  .gap_1()
                  .child(div().text_size(FONT_LG).child(tr!("settings.instructions")))
                  .child(
                    div()
                      .text_size(FONT_SM)
                      .text_color(rgb(MUTED))
                      .child(tr!("settings.instructions_detail")),
                  ),
              )
              .when(customized, |header| {
                header.child(
                  div()
                    .id("reset-instruction")
                    .h(px(28.))
                    .px_3()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .rounded(RADIUS_MD)
                    .text_size(FONT_SM)
                    .cursor_pointer()
                    .when(armed, |button| button.bg(rgb(RED)).text_color(rgb(WHITE)))
                    .when(!armed, |button| {
                      button
                        .bg(control_fill())
                        .text_color(rgb(MUTED))
                        .hover(|style| style.bg(rgb(ROW_HOVER)))
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.reset_instruction(window, cx)))
                    .child(if armed {
                      tr!("settings.reset_again")
                    } else {
                      tr!("settings.reset")
                    }),
                )
              }),
          )
          .child(
            div()
              .mt_1()
              .px_2()
              .py_1()
              .rounded(RADIUS_MD)
              .bg(control_fill())
              .child(Textarea::new(&self.rewrite_instruction).appearance(false).bordered(false)),
          ),
      )
  }

  fn agents(&self, settings: Settings, cx: &mut Context<Self>) -> Div {
    let out = v_flex()
      .gap_5()
      .child(Self::tools_group(
        &settings,
        Tools::Chat,
        tr!("common.chat"),
        tr!("settings.agent.chat").into(),
        Some((tr!("settings.agent.allow_chat"), tr!("settings.agent.allow_chat_detail"))),
      ))
      .child(Self::tools_group(
        &settings,
        Tools::Mail,
        tr!("common.mail"),
        tr!("settings.agent.mail").into(),
        Some((tr!("settings.agent.allow_mail"), tr!("settings.agent.allow_mail_detail"))),
      ))
      .child(Self::tools_group(
        &settings,
        Tools::Calendar,
        tr!("common.calendar"),
        tr!("settings.agent.calendar").into(),
        Some((
          tr!("settings.agent.allow_calendar"),
          tr!("settings.agent.allow_calendar_detail"),
        )),
      ))
      .child(Self::tools_group(
        &settings,
        Tools::Meet,
        tr!("common.meet"),
        // Only macOS has a call window, and so a call to act in.
        if cfg!(target_os = "macos") {
          tr!("settings.agent.meet_call")
        } else {
          tr!("settings.agent.meet")
        }
        .into(),
        Some((
          tr!("settings.agent.allow_meet"),
          if cfg!(target_os = "macos") {
            tr!("settings.agent.allow_meet_call_detail")
          } else {
            tr!("settings.agent.allow_meet_detail")
          },
        )),
      ));
    if !settings.any_mcp() {
      return out;
    }

    let (color, state) = match &cx.global::<McpState>().0 {
      McpStatus::Running { address } => (
        GREEN,
        if address.ip().is_loopback() {
          tr!("settings.server.running_local", address = address)
        } else {
          tr!("settings.server.running", address = address)
        },
      ),
      McpStatus::Failed(error) => (
        RED,
        tr!(
          "settings.server.failed",
          address = SocketAddr::new(settings.mcp_address, settings.mcp_port),
          error = error
        ),
      ),
      McpStatus::Off => (MUTED, tr!("settings.server.off").to_string()),
    };
    let listen = SocketAddr::new(settings.mcp_address, settings.mcp_port);
    let listen = if settings.mcp_address.is_loopback() {
      tr!("settings.server.local", address = listen)
    } else {
      listen.to_string()
    };
    let reach = settings.mcp_reach();
    let copy = |access: Access, id: &'static str, label: &'static str, cx: &mut Context<Self>| {
      Self::pill(
        id,
        if self.copied == Some(access) {
          tr!("settings.copied")
        } else {
          label
        },
      )
      .on_click(cx.listener(move |this, _, _, cx| this.copy(access, cx)))
    };
    let status = Self::card()
      .child(
        Self::row(tr!("settings.server.status"), state, true)
          .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(rgb(color))),
      )
      .child(Self::row(tr!("settings.server.address"), listen, false).child(
        Self::pill("change-listen", tr!("settings.server.change")).on_click(cx.listener(|this, _, window, cx| {
          this.open_listen(window, cx);
        })),
      ))
      .child(
        Self::row(
          tr!("settings.server.link"),
          tr!("settings.server.link_detail", address = reach),
          false,
        )
        .child(copy(Access::Link, "copy-link", tr!("settings.server.copy_link"), cx)),
      )
      .child(
        Self::row(tr!("settings.agent.add"), tr!("settings.agent.add_detail"), false).child(
          Self::pill("add-agent", tr!("settings.agent.choose")).on_click(cx.listener(|this, _, window, cx| {
            this.open_agent(window, cx);
          })),
        ),
      )
      .child(
        Self::row(tr!("settings.server.token"), tr!("settings.server.token_detail"), false).child(copy(
          Access::Token,
          "copy-token",
          tr!("settings.server.copy_token"),
          cx,
        )),
      )
      .child(
        Self::row(tr!("settings.server.new_token"), tr!("settings.server.new_token_detail"), false).child(
          Self::pill("new-token", tr!("settings.server.replace")).on_click(|_, _, cx| settings::replace_mcp_token(cx)),
        ),
      );
    out.child(Self::group(tr!("settings.server"), status))
  }

  /// One group of the MCP server's tools: its switch with what agents get, and its write switch when it has one
  /// (off while the group is).
  fn tools_group(
    settings: &Settings,
    tools: Tools,
    title: &'static str,
    detail: String,
    write: Option<(&'static str, &'static str)>,
  ) -> Div {
    let on = match tools {
      Tools::Chat => settings.mcp_chat,
      Tools::Mail => settings.mcp_mail,
      Tools::Calendar => settings.mcp_calendar,
      Tools::Meet => settings.mcp_meet,
    };
    // A group whose feature is off is not served, whatever its switches say.
    let feature = match tools {
      Tools::Chat => true,
      Tools::Mail => settings.mail,
      Tools::Calendar => settings.calendar,
      Tools::Meet => settings.meet,
    };
    let detail = if feature {
      detail
    } else {
      feature_off(title, &detail)
    };
    let flip = move |settings: &mut Settings| match tools {
      Tools::Chat => settings.mcp_chat.toggle(),
      Tools::Mail => settings.mcp_mail.toggle(),
      Tools::Calendar => settings.mcp_calendar.toggle(),
      Tools::Meet => settings.mcp_meet.toggle(),
    };
    let mut card = Self::card().child(
      Self::row(tr!("settings.agent.tools", feature = title), detail, true).child(Self::gated_toggle(
        ("mcp-tools", tools.ix()),
        on,
        feature,
        flip,
      )),
    );
    if let Some((label, what)) = write {
      let allowed = match tools {
        Tools::Calendar => settings.mcp_calendar_write,
        Tools::Mail => settings.mcp_mail_write,
        Tools::Meet => settings.mcp_meet_write,
        Tools::Chat => settings.mcp_send,
      };
      // Off while its group is, or its feature: there is nothing to allow.
      let switch = Self::gated_toggle(("mcp-write", tools.ix()), allowed, on && feature, move |settings| match tools {
        Tools::Calendar => settings.mcp_calendar_write.toggle(),
        Tools::Mail => settings.mcp_mail_write.toggle(),
        Tools::Meet => settings.mcp_meet_write.toggle(),
        Tools::Chat => settings.mcp_send.toggle(),
      });
      card = card.child(Self::row(label, what, false).child(switch));
    }
    Self::group(title, card)
  }
}

impl Render for SettingsView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let settings = cx.global::<Settings>().clone();
    let (width, height) = crate::conversation::modal_size(window.viewport_size(), SETTINGS_SIZE, (0.62, 0.78));

    // The cards' row, inside the content pane's and the card's padding.
    let cards = Layout::ALL.len() as f32;
    let one_row =
      width - px(SECTIONS_WIDTH + 48. + 32.) >= px((cards - 1.).mul_add(LAYOUT_CARD_GAP, cards * LAYOUT_CARD_WIDTH));
    let per_row = if one_row { Layout::ALL.len() } else { 2 };

    let mut sections = v_flex()
      .w(px(SECTIONS_WIDTH))
      .h_full()
      .flex_shrink_0()
      .p_3()
      .gap_1()
      .bg(rgb(BG))
      .child(
        div()
          .id("close-settings")
          .size(px(26.))
          .mb_2()
          .flex()
          .items_center()
          .justify_center()
          .rounded_full()
          .cursor_pointer()
          .hover(|button| button.bg(rgb(ROW_HOVER)))
          .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)))
          .child(icon(Icon::X, 15., MUTED)),
      );
    for section in Section::ALL {
      let selected = section == self.section;
      sections = sections.child(
        h_flex()
          .id(("settings-section", section as usize))
          .h(px(36.))
          .px_2()
          .gap_2p5()
          .items_center()
          .rounded(RADIUS_MD)
          .text_size(FONT_LG)
          .cursor_pointer()
          .when(selected, |item| item.bg(rgb(ACCENT_BG)))
          .when(!selected, |item| item.hover(|item| item.bg(rgb(ROW_HOVER))))
          .on_click(cx.listener(move |this, _, window, cx| {
            this.section = section;
            if section == Section::Rewrite {
              this.load_rewrite_models(true, window, cx);
              this.sync_rewrite(window, cx);
            }
            cx.notify();
          }))
          .child(icon(section.icon(), 16., if selected { TEXT } else { MUTED }))
          .child(section.title()),
      );
    }
    // The version opens What's New, which the window root draws over Settings.
    sections = sections.child(div().flex_1()).child(
      div()
        .id("settings-version")
        .px_3()
        .text_size(FONT_SM)
        .text_color(rgb(MUTED))
        .cursor_pointer()
        .hover(|version| version.text_color(rgb(TEXT)))
        .on_click(|_, window, cx| window.dispatch_action(Box::new(crate::root::OpenWhatsNew), cx))
        .child(concat!("Working ", env!("CARGO_PKG_VERSION"))),
    );

    let body = match self.section {
      Section::Features => Self::features(&settings),
      Section::Appearance => self.appearance(settings).children(Self::desktop(cx)),
      Section::Layout => self.layout(settings, per_row),
      Section::Messages => self.messages(settings),
      Section::Status => Self::status(settings),
      Section::Notifications => self.notifications(settings, cx),
      Section::Calls => Self::calls(settings),
      Section::Rewrite => self.rewrite(settings, cx),
      Section::Agents => self.agents(settings, cx),
      #[cfg(target_os = "macos")]
      Section::Permissions => self.permissions(),
    };
    // The kit's scrollbar, as its dialogs and selects show one; each section keeps its own scroll position.
    let content = v_flex()
      .flex_1()
      .h_full()
      .min_w_0()
      .p_6()
      .pb_10()
      .gap_5()
      .overflow_y_scrollbar()
      .id(("settings-content", self.section as usize))
      .child(
        div()
          .text_size(FONT_TITLE)
          .font_weight(FontWeight::SEMIBOLD)
          .child(self.section.title()),
      )
      .child(body);

    let surface = div()
      .absolute()
      .top_0()
      .left_0()
      .size_full()
      .flex()
      .items_center()
      .justify_center()
      .bg(rgba(0x00000073))
      .occlude()
      .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)))
      .child(
        h_flex()
          .w(width)
          .h(height)
          .rounded(RADIUS_LG)
          .bg(rgb(POPOVER))
          .border_1()
          .border_color(rgb(BORDER))
          .overflow_hidden()
          .text_color(rgb(TEXT))
          .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
          .child(sections.overflow_y_scrollbar())
          .child(content),
      )
      .children(self.listen.as_ref().map(|(dialog, _)| dialog.clone().into_any_element()))
      .children(self.agent.as_ref().map(|(dialog, _)| dialog.clone().into_any_element()))
      .focus_trap("settings-trap", &self.focus);
    crate::ui::appear("settings-in", surface)
  }
}

#[derive(Clone)]
struct LanguageChoice {
  tag: Option<&'static str>,
  name: &'static str,
}

impl SelectItem for LanguageChoice {
  type Value = Option<&'static str>;

  fn title(&self) -> SharedString {
    self.name.into()
  }

  fn value(&self) -> &Self::Value {
    &self.tag
  }
}

/// One theme in a theme select; its value is the index into [`THEMES`].
#[derive(Clone)]
struct ThemeChoice {
  index: usize,
  name: &'static str,
}

impl ThemeChoice {
  fn of(dark: bool) -> Vec<Self> {
    THEMES
      .iter()
      .enumerate()
      .filter(|(_, theme)| theme.dark == dark)
      .map(|(index, theme)| Self { index, name: theme.name })
      .collect()
  }
}

impl SelectItem for ThemeChoice {
  type Value = usize;

  fn title(&self) -> SharedString {
    self.name.into()
  }

  fn value(&self) -> &usize {
    &self.index
  }
}

impl SelectItem for ListWindow {
  type Value = Self;

  fn title(&self) -> SharedString {
    self.label().into()
  }

  fn value(&self) -> &Self {
    self
  }
}

impl SelectItem for ThreadView {
  type Value = Self;

  fn title(&self) -> SharedString {
    self.label().into()
  }

  fn value(&self) -> &Self {
    self
  }
}

/// One family in a font select; `None` is System. Titles show in the interface font: no preview of each family.
#[derive(Clone)]
struct FontChoice {
  family: Option<String>,
}

impl FontChoice {
  /// System, then every installed family.
  fn all(cx: &App) -> Vec<Self> {
    std::iter::once(None)
      .chain(settings::installed_fonts(cx).iter().cloned().map(Some))
      .map(|family| Self { family })
      .collect()
  }
}

impl SelectItem for FontChoice {
  type Value = Option<String>;

  fn title(&self) -> SharedString {
    self
      .family
      .as_ref()
      .map_or_else(|| tr!("common.system").into(), |family| family.clone().into())
  }

  fn value(&self) -> &Option<String> {
    &self.family
  }
}

/// What Rewrite's Model and Effort selects were filled from.
#[derive(PartialEq)]
struct RewriteShown {
  tool: RewriteTool,
  /// `Arc` compares by pointer first, so a list already shown costs nothing to compare.
  models: Option<Result<Arc<Vec<Model>>, String>>,
  choice: RewriteChoice,
}

/// One model in Rewrite's Model select; `None` is Harness default.
#[derive(Clone)]
struct ModelChoice {
  id: Option<String>,
  label: String,
}

impl ModelChoice {
  fn harness_default() -> Self {
    Self {
      id: None,
      label: tr!("settings.harness_default").into(),
    }
  }
}

impl SelectItem for ModelChoice {
  type Value = Option<String>;

  fn title(&self) -> SharedString {
    self.label.clone().into()
  }

  fn value(&self) -> &Option<String> {
    &self.id
  }
}

/// One effort in the select. The label is localized, the saved value is the CLI argument.
#[derive(Clone)]
struct EffortChoice {
  effort: Option<String>,
  label: SharedString,
}

impl EffortChoice {
  fn new(effort: Option<String>) -> Self {
    let label = match effort.as_deref() {
      None => tr!("settings.harness_default").into(),
      Some("off") => tr!("common.off").into(),
      Some("none") => tr!("common.none").into(),
      Some("minimal") => tr!("settings.effort.minimal").into(),
      Some("low") => tr!("settings.effort.low").into(),
      Some("medium") => tr!("settings.effort.medium").into(),
      Some("high") => tr!("settings.effort.high").into(),
      Some("xhigh") => tr!("settings.effort.xhigh").into(),
      Some("max") => tr!("settings.effort.max").into(),
      Some(other) => other.to_owned().into(),
    };
    Self { effort, label }
  }
}

impl SelectItem for EffortChoice {
  type Value = Option<String>;

  fn title(&self) -> SharedString {
    self.label.clone()
  }

  fn value(&self) -> &Option<String> {
    &self.effort
  }
}
