//! Working: native Google Chat client for macOS, Linux, and Windows.
// The release build is a GUI program on Windows, so no console window opens beside it; `console::attach` hands its
// log to the terminal it was started from.
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![allow(
  clippy::unreadable_literal,
  clippy::needless_pass_by_ref_mut,
  clippy::needless_pass_by_value,
  clippy::too_many_lines,
  clippy::too_many_arguments,
  clippy::as_conversions,
  clippy::cast_precision_loss,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  clippy::indexing_slicing,
  clippy::string_slice,
  clippy::used_underscore_binding,
  clippy::unused_self,
  clippy::type_complexity,
  clippy::struct_excessive_bools,
  clippy::similar_names,
  clippy::semicolon_if_nothing_returned,
  clippy::option_if_let_else,
  clippy::derive_partial_eq_without_eq,
  clippy::unnecessary_sort_by,
  clippy::cast_possible_wrap,
  clippy::assigning_clones,
  clippy::match_same_arms,
  clippy::or_fun_call,
  reason = "GPUI view signatures, theme hex colors, and layout math"
)]

#[macro_use(tr, trn)]
extern crate gchat_core;

mod about;
mod agent_dialog;
mod calendar;
mod calendar_grid;
mod calendar_layout;
#[cfg(target_os = "macos")]
mod call;
#[cfg(target_os = "macos")]
mod call_audio;
#[cfg(target_os = "macos")]
mod call_camera;
#[cfg(target_os = "macos")]
mod call_chat;
#[cfg(target_os = "macos")]
mod call_people;
/// The call window is macOS's: its voice goes through Apple's voice processing and its engine is built only
/// there. Elsewhere a meeting opens in the default browser.
#[cfg(not(target_os = "macos"))]
mod call {
  pub fn open(url: &str, cx: &mut gpui_kit::App) {
    cx.open_url(url);
  }

  /// No call window, so no notification is a call's.
  pub const fn show_chat(_: &str, _: &mut gpui_kit::App) -> bool {
    false
  }
}
mod changelog;
mod choice_picker;
mod chrome;
mod clock;
mod completion;
#[cfg(target_os = "windows")]
mod console;
mod conv_list;
mod conversation;
mod conversation_info;
mod dates;
#[cfg(target_os = "linux")]
mod desktop_entry;
mod drafts;
mod emoji_font;
mod emoji_picker;
mod event_card;
mod event_editor;
mod format_logic;
mod forward;
mod home;
mod images;
mod info_logic;
mod keys;
mod link_prompt;
mod listen_dialog;
mod mail;
mod mail_body;
mod mail_compose;
mod mail_folders;
mod mail_labels;
mod mail_lists;
mod mail_logic;
mod mail_page;
mod mail_write;
mod meet;
mod meet_body;
mod meet_logic;
mod menu;
mod message;
mod new_chat;
mod notify;
#[cfg(target_os = "macos")]
mod permissions;
mod rail;
mod receipt_logic;
mod rewrite;
mod root;
#[cfg(target_os = "macos")]
mod screen;
mod section_dialog;
mod section_logic;
mod session;
mod settings;
mod settings_view;
mod shortcut;
mod sidebar;
mod status;
mod status_menu;
mod store;
mod switcher;
mod text_panel;
mod theme;
mod theme_picker;
mod ui;
mod updater;
mod util;
mod viewer;
mod voice;
mod webview;
mod welcome;

use gchat_core::Core;
use gpui_kit::assets::Assets;
use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::images::Images;
use crate::root::{Quit, RootView, TOP_BAR_HEIGHT};
use crate::settings::Settings;
use crate::store::Store;

/// The main window and the view in it. The window's own root is the kit's `Root`, which wraps the view, so the
/// handle does not downcast to the view: it is kept beside the handle, weakly, since the window owns it.
#[derive(Clone)]
struct MainWindow {
  window: AnyWindowHandle,
  root: WeakEntity<RootView>,
}

impl MainWindow {
  /// Runs `run` on the view, in its window. Nothing runs once the window is closed.
  fn update(&self, cx: &mut App, run: impl FnOnce(&mut RootView, &mut Window, &mut Context<RootView>)) {
    let root = self.root.clone();
    let _ = self
      .window
      .update(cx, |_, window, cx| root.update(cx, |root, cx| run(root, window, cx)));
  }
}

/// What it takes to bring the main window back: the window itself, and what a new one is made from.
#[cfg(target_os = "macos")]
struct Main {
  /// Empty once the window is closed, which leaves the app running, and while it opens.
  open: Option<MainWindow>,
  /// What runs on the main window once it has opened: `Some` only while it opens.
  waiting: Option<Vec<OnMain>>,
  core: Core,
  store: Entity<Store>,
}

/// Something to do with the main window once it is open.
#[cfg(target_os = "macos")]
type OnMain = Box<dyn FnOnce(&MainWindow, &mut App)>;

#[cfg(target_os = "macos")]
impl Global for Main {}

#[cfg(target_os = "macos")]
impl Main {
  /// Whether the app is running with its main window closed, as it does while a call window stays open.
  fn closed(cx: &App) -> bool {
    cx.try_global::<Self>()
      .is_some_and(|main| main.open.is_none() && main.waiting.is_none())
  }

  /// The main window was closed, if `closed` is its id: observers of `Main` hear of it.
  fn on_closed(closed: WindowId, cx: &mut App) {
    let is_main = cx
      .try_global::<Self>()
      .and_then(|main| main.open.as_ref())
      .is_some_and(|open| open.window.window_id() == closed);
    if is_main {
      cx.global_mut::<Self>().open = None;
    }
  }

  /// The main window has opened: it is kept, and what waited for it runs on it, in order.
  fn opened(open: &MainWindow, cx: &mut App) {
    let main = cx.global_mut::<Self>();
    main.open = Some(open.clone());
    for run in main.waiting.take().into_iter().flatten() {
      run(open, cx);
    }
  }

  /// Runs `run` on the main window: at once when it is open, once it has opened otherwise, opening it again first
  /// when it was closed.
  fn with(cx: &mut App, run: impl FnOnce(&MainWindow, &mut App) + 'static) {
    let Some(main) = cx.try_global::<Self>() else {
      return;
    };
    if let Some(open) = main.open.clone() {
      run(&open, cx);
      return;
    }
    let main = cx.global_mut::<Self>();
    if let Some(waiting) = &mut main.waiting {
      waiting.push(Box::new(run));
      return;
    }
    main.waiting = Some(vec![Box::new(run)]);
    let (core, store) = (main.core.clone(), main.store.clone());
    open_main(core, store, cx, |open, cx| Self::opened(&open, cx));
  }
}

/// A click on the Dock icon, Working in the Window menu, or the button of a call window: the main window comes
/// forward, or opens again after it was closed.
#[cfg(target_os = "macos")]
fn reopen(cx: &mut App) {
  let closed = Main::closed(cx);
  Main::with(cx, move |open, cx| {
    let store = cx.global::<Main>().store.clone();
    let _ = open.window.update(cx, |_, window, cx| {
      if closed {
        // The new window shows what the closed one did.
        store.update(cx, |store, cx| store.show_again(window, cx));
      } else {
        window.activate_window();
      }
    });
  });
  cx.activate(true);
}

/// Runs a menu bar command on the main window whatever has the focus, bringing the window forward (or back) first.
/// It runs after the current update: a key pressed in the main window while nothing in it has the focus arrives in
/// the middle of that window's own update, when the window can be neither brought forward nor handed the command.
#[cfg(target_os = "macos")]
fn on_main(cx: &mut App, run: root::MenuCommand) {
  cx.defer(move |cx| {
    reopen(cx);
    Main::with(cx, move |open, cx| {
      open.update(cx, move |root, window, cx| root.run_menu_command(run, window, cx));
    });
  });
}

fn main() {
  #[cfg(target_os = "windows")]
  {
    console::attach();
    notify::set_app_id();
  }
  // Only the app's own crates trace: the HTTP stack's debug lines print `Set-Cookie` values.
  let filter = if std::env::var("WORKING_TRACE").is_ok_and(|value| value == "1") {
    "warn,working=debug,gchat_core=debug,gchat_meet=debug"
  } else {
    "warn"
  };
  let _ = tracing_subscriber::fmt()
    .with_env_filter(filter)
    .with_writer(std::io::stderr)
    .try_init();
  let _ = std::fs::remove_dir_all(gchat_core::scratch_dir());
  let settings = Settings::load();
  gchat_core::language::initialize(settings.language.as_deref());
  clock::warm();
  let core = Core::start();
  // The webviews (sign-in, the viewer, Mail's emails) are WebKitGTK, which runs on X11 only: a Wayland session runs the app through
  // XWayland.
  #[cfg(target_os = "linux")]
  let app = gpui_kit::platform::linux(WindowingModes::X11).with_assets(Assets);
  #[cfg(not(target_os = "linux"))]
  let app = application().with_assets(Assets);
  #[cfg(target_os = "macos")]
  app.on_reopen(reopen);
  app.run(move |cx| {
    init(cx);
    #[cfg(target_os = "linux")]
    emoji_font::register(cx);
    cx.set_global(settings);
    let whats_new = changelog::after_update(cx);
    #[cfg(target_os = "linux")]
    desktop_entry::start(cx);
    settings::apply_appearance(cx);
    settings::keep_mcp(core.clone(), cx);
    cx.set_global(status::DndState::default());
    status::keep_presence(core.clone(), cx);
    cx.set_global(status::Mine::default());

    keys::bind(cx);
    cx.on_action(|_: &Quit, cx| cx.quit());
    #[cfg(target_os = "macos")]
    {
      use crate::root::{CloseWindow, Hide, HideOthers, Minimize, ShowAll, ShowMain, Zoom, bind_menu_commands, menus};
      cx.on_action(|_: &Hide, cx| cx.hide());
      cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
      cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
      // The window commands run after the current update: a key pressed in a window arrives in the middle of that
      // window's own update, when it can be neither minimized, zoomed, nor closed.
      cx.on_action(|_: &Minimize, cx| {
        cx.defer(|cx| {
          if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| window.minimize_window());
          }
        });
      });
      cx.on_action(|_: &Zoom, cx| {
        cx.defer(|cx| {
          if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |_, window, _| window.zoom_window());
          }
        });
      });
      // Closing a call window leaves the call, so Command-W asks first there; the window's own close button does not.
      cx.on_action(|_: &CloseWindow, cx| {
        cx.defer(|cx| {
          if let Some(window) = cx.active_window()
            && !call::close_window(window, cx)
          {
            let _ = window.update(cx, |_, window, _| window.remove_window());
          }
        });
      });
      cx.on_action(|_: &ShowMain, cx| cx.defer(reopen));
      bind_menu_commands(cx, on_main);
      // Only macOS has a menu bar of its own: elsewhere the main window's top bar has a button with these menus.
      let install_menus = |cx: &mut App| {
        cx.set_menus(menus(cx));
        gpui_kit::component::menu::set_window_menu(tr!("shell.menu.window"), cx);
      };
      install_menus(cx);
      // The menu bar shows each view's number key, and Calendar, Meet, and Mail only while each is on: it is written
      // again when the keys change hands or a feature goes on or off.
      let shown = |settings: &Settings| (settings.hotkeys.clone(), settings.features());
      let mut written = shown(cx.global::<Settings>());
      cx.observe_global::<Settings>(move |cx| {
        let now = shown(cx.global::<Settings>());
        if now != written {
          written = now;
          install_menus(cx);
        }
      })
      .detach();
    }
    updater::start(cx);

    let images = Images::new(core.clone(), cx);
    cx.set_global(images.clone());
    let store = cx.new(|_| Store::new(core.clone(), images));
    // Quitting sends the drafts not saved yet, then stops the core, which writes them and the history changes it still
    // holds back to the disk cache. The wait sits before GPUI's own short wait on quit handlers, and is bounded so a
    // stuck disk never holds the quit up.
    cx.on_app_quit({
      let (core, store) = (core.clone(), store.clone());
      move |cx| {
        store.update(cx, |store, _| store.save_drafts());
        core.shutdown(std::time::Duration::from_millis(1500));
        async {}
      }
    })
    .detach();
    #[cfg(target_os = "macos")]
    {
      cx.set_global(Main {
        open: None,
        waiting: Some(Vec::new()),
        core: core.clone(),
        store: store.clone(),
      });
      cx.on_window_closed(|cx, closed| Main::on_closed(closed, cx)).detach();
      open_main(core, store, cx, move |open, cx| {
        Main::opened(&open, cx);
        started(&open, whats_new, cx);
      });
    }
    // Only macOS brings a closed main window back (from the Dock): elsewhere closing it quits.
    #[cfg(not(target_os = "macos"))]
    open_main(core, store, cx, move |open, cx| {
      let id = open.window.window_id();
      cx.on_window_closed(move |cx, closed| {
        if closed == id {
          cx.quit();
        }
      })
      .detach();
      started(&open, whats_new, cx);
    });
    cx.activate(true);
  });
}

/// What follows the first opening of the main window.
fn started(open: &MainWindow, whats_new: bool, cx: &mut App) {
  // The first run after an update shows what changed, once.
  if whats_new {
    open.update(cx, RootView::open_whats_new);
  }
  // `Working https://meet.google.com/<code>` also opens that meeting.
  if let Some(url) = std::env::args()
    .nth(1)
    .filter(|arg| arg.starts_with("https://meet.google.com/"))
  {
    call::open(&url, cx);
  }
}

/// Opens the main window, then runs `then` on it. Windows open asynchronously; the app exits when this one cannot.
fn open_main(core: Core, store: Entity<Store>, cx: &mut App, then: impl FnOnce(MainWindow, &mut App) + 'static) {
  let mut options = TitleBar::window_options();
  chrome::set_title_bar(&mut options, "Working", TOP_BAR_HEIGHT);
  options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1280.), px(800.)), cx)));
  options.window_min_size = Some(size(px(800.), px(500.)));
  let opening = open_window(options, cx, |window, cx| cx.new(|cx| RootView::new(core, store, window, cx)));
  cx.spawn(async move |cx| {
    let Ok((window, root)) = opening.await else {
      tracing::error!("failed to open the main window");
      std::process::exit(1);
    };
    cx.update(|cx| then(MainWindow { window, root: root.downgrade() }, cx));
  })
  .detach();
}
