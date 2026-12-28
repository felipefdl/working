//! What the Mail view changes in Gmail: a thread marked unread, archived (with an Undo bar for a moment), moved to
//! the Trash, and a reply written in a box under the thread's emails. The core applies each change to the lists at
//! once and answers `MailWritten`; the view keeps only the reply drafts, per thread, while the app runs. The
//! one-letter keys (`c`, `u`, `e`, `r`, `a`), Delete, and Shift with the arrows work while the view itself has the
//! keyboard, never while a field has it. With several threads selected, unread, archive, and Trash act on them all.

use std::time::Duration;

use gchat_core::{MailAddress, MailBody, MailReply, RestoreFrom};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::calendar::pill;
use crate::keys;
use crate::mail::{MailView, ids};
use crate::mail_logic::{MailKey, ThreadAction, adds_people, after_removal, offers, reply_line};
use crate::meet::solid_button;
use crate::theme::{ACCENT, BORDER, FONT_LG, FONT_MD, FONT_SM, MUTED, POPOVER, RADIUS_LG, RED, ROW_HOVER, TEXT, rgb};
use crate::ui::{Icon, icon};

/// How long the Undo bar of an archive stays.
const UNDO_FOR: Duration = Duration::from_secs(8);

const ACTION_SIZE: f32 = 28.;

/// The reply being written under the thread open.
pub struct ReplyBox {
  /// The thread it answers.
  thread: String,
  /// Reply all: everyone the newest email reached, not only its sender.
  all: bool,
  editor: Entity<TextareaState>,
  /// The user left Gmail's signature out of this answer.
  sig_off: bool,
  _sub: Subscription,
}

/// A reply put aside when its thread closed, for when it opens again.
pub struct Draft {
  all: bool,
  text: String,
}

/// The threads just archived, while their Undo bar shows.
pub struct Archived {
  threads: Vec<String>,
  _expire: Task<()>,
}

impl MailView {
  /// The threads an action goes to: those picked together, or else the one open, or else the one selected.
  fn targets(&self, cx: &App) -> Vec<String> {
    if self.selection.is_many() {
      return self.selection.picked(&ids(&self.threads(cx)));
    }
    self
      .store
      .read(cx)
      .mail
      .open
      .clone()
      .or_else(|| self.selection.cursor().map(str::to_string))
      .into_iter()
      .collect()
  }

  /// Closes the thread open when it is one of `threads`.
  fn close_among(&mut self, threads: &[String], window: &mut Window, cx: &mut Context<Self>) {
    if self
      .store
      .read(cx)
      .mail
      .open
      .as_ref()
      .is_some_and(|open| threads.contains(open))
    {
      self.close_thread(window, cx);
    }
  }

  /// Marks threads unread in Gmail and goes back to the list: open, the view would read them again.
  fn mark_unread(&mut self, threads: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
    self.archived = None;
    self.close_among(&threads, window, cx);
    self.store.update(cx, |store, cx| {
      for thread in threads {
        store.mark_mail(thread, false, cx);
      }
    });
  }

  /// Archives threads of the inbox, closes the one open among them, and selects the one after them (before them at
  /// the end) without opening it: opening would mark that one read. Enter opens it. An Undo bar puts the archived
  /// ones back for a moment.
  fn archive(&mut self, threads: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
    if !offers(&self.mailbox, ThreadAction::Archive) || threads.is_empty() {
      return;
    }
    let next = after_removal(&ids(&self.threads(cx)), &threads);
    self.close_among(&threads, window, cx);
    self.store.update(cx, |store, cx| {
      for thread in &threads {
        store.archive_mail(thread.clone(), true, cx);
      }
    });
    self.selection.set(next);
    let expire = cx.spawn(async move |this, cx| {
      cx.background_executor().timer(UNDO_FOR).await;
      this
        .update(cx, |this, cx| {
          this.archived = None;
          cx.notify();
        })
        .ok();
    });
    self.archived = Some(Archived { threads, _expire: expire });
    cx.notify();
  }

  /// Undo: the threads just archived go back into the inbox.
  fn undo_archive(&mut self, cx: &mut Context<Self>) {
    if let Some(archived) = self.archived.take() {
      self.store.update(cx, |store, cx| {
        for thread in archived.threads {
          store.archive_mail(thread, false, cx);
        }
      });
    }
  }

  /// Moves threads to Trash, or back to the inbox from Trash or Spam, and goes to the one after them (before them at
  /// the end). The thread open alone opens that one, closing the pane only when the list has no other; threads
  /// selected in the list select it without opening it, as an archive does. Gmail empties its Trash after 30 days;
  /// nothing here deletes for good.
  fn move_threads(
    &mut self,
    threads: Vec<String>,
    from: Option<RestoreFrom>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    if threads.is_empty() {
      return;
    }
    self.archived = None;
    let next = after_removal(&ids(&self.threads(cx)), &threads);
    let reading = matches!(threads.as_slice(), [thread] if self.store.read(cx).mail.open.as_ref() == Some(thread));
    self.store.update(cx, |store, cx| {
      for thread in threads {
        store.move_mail(thread, from, cx);
      }
    });
    match next {
      Some(next) if reading => self.open_thread(next, window, cx),
      next => {
        self.close_thread(window, cx);
        self.selection.set(next);
      },
    }
    cx.notify();
  }

  /// Who a reply to the newest email of the thread open reaches, `(to, cc)`, and that email's id.
  fn reply_target(&self, all: bool, cx: &App) -> Option<(Vec<MailAddress>, Vec<MailAddress>, String)> {
    let store = self.store.read(cx);
    let newest = store.mail.messages.as_ref()?.last()?;
    let me = store.me.as_ref().map_or("", |me| me.email.as_str());
    let (to, cc) = gchat_core::reply_recipients(newest, me, all);
    Some((to, cc, newest.id.clone()))
  }

  /// Whether Reply all would reach someone Reply does not.
  fn reply_all_adds(&self, cx: &App) -> bool {
    match (self.reply_target(false, cx), self.reply_target(true, cx)) {
      (Some((to, cc, _)), Some((all_to, all_cc, _))) => adds_people((&to, &cc), (&all_to, &all_cc)),
      _ => false,
    }
  }

  /// Opens the reply box under the thread open (Reply all with `all`), with its draft when one was put aside, gives it
  /// the keyboard, and scrolls it into view.
  pub(crate) fn open_reply(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
    let Some(thread) = self.store.read(cx).mail.open.clone() else {
      return;
    };
    if self
      .store
      .read(cx)
      .mail
      .messages
      .as_ref()
      .is_none_or(|messages| messages.is_empty())
    {
      return;
    }
    let all = all && self.reply_all_adds(cx);
    if let Some(reply) = self.reply.as_mut().filter(|reply| reply.thread == thread) {
      reply.all = all;
    } else {
      let text = self.drafts.remove(&thread).map_or_default(|draft| draft.text);
      self.reply = Some(self.reply_box(thread, all, &text, window, cx));
    }
    if let Some(reply) = &self.reply {
      reply.editor.update(cx, |state, cx| state.focus(window, cx));
    }
    self.reader_scroll.scroll_to_bottom();
    cx.notify();
  }

  fn reply_box(&self, thread: String, all: bool, text: &str, window: &mut Window, cx: &mut Context<Self>) -> ReplyBox {
    let editor = cx.new(|cx| {
      TextareaState::new(window, cx)
        .auto_grow(3, 12)
        .placeholder(tr!("mail.write_reply"))
    });
    editor.update(cx, |state, cx| state.set_value(text.to_string(), window, cx));
    let sub = cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| match event {
      // The Send key (`secondary-enter`): the kit's text field answers it as a secondary Enter.
      InputEvent::PressEnter { secondary: true, .. } => this.send_reply(window, cx),
      InputEvent::Change => cx.notify(),
      _ => {},
    });
    ReplyBox {
      thread,
      all,
      editor,
      sig_off: false,
      _sub: sub,
    }
  }

  /// Leaves Gmail's signature out of this answer, or puts it back.
  fn toggle_reply_signature(&mut self, cx: &mut Context<Self>) {
    if let Some(reply) = self.reply.as_mut() {
      reply.sig_off = !reply.sig_off;
      cx.notify();
    }
  }

  /// The text of the reply box, without the blank around it.
  fn reply_text(&self, cx: &App) -> Option<String> {
    let text = self.reply.as_ref()?.editor.read(cx).value().trim().to_string();
    (!text.is_empty()).then_some(text)
  }

  /// Sends the reply, unless it is blank or a send is on its way. Its box stays until the core says it went.
  fn send_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.reply_text(cx).is_none() || self.store.read(cx).mail.sending {
      return;
    }
    let settings = cx.global::<crate::settings::Settings>();
    let always = settings.rewrite_always && settings.rewrite != crate::settings::RewriteTool::Off;
    let editor = self.reply.as_ref().map(|reply| reply.editor.clone());
    if always && !editor.is_some_and(|editor| crate::rewrite::unmark(&editor, window, cx)) {
      self.rewrite_body(true, window, cx);
      return;
    }
    self.dispatch_reply(cx);
  }

  fn dispatch_reply(&mut self, cx: &mut Context<Self>) {
    let (Some(reply), Some(text)) = (self.reply.as_ref(), self.reply_text(cx)) else {
      return;
    };
    if self.store.read(cx).mail.sending {
      return;
    }
    let (thread, all) = (reply.thread.clone(), reply.all);
    let Some((to, cc, message)) = self.reply_target(all, cx) else {
      return;
    };
    self.archived = None;
    // Rewrite only ever sees the body: the signature goes on in the core, as Gmail adds it.
    let signature =
      !self.reply.as_ref().is_some_and(|reply| reply.sig_off) && self.store.read(cx).mail.signature_reply.is_some();
    let reply = MailReply {
      thread,
      message,
      to,
      cc,
      body: MailBody::Text(text),
      files: Vec::new(),
      signature,
    };
    self.store.update(cx, |store, cx| store.reply_mail(reply, cx));
  }

  /// Discard: the box closes and its draft goes.
  fn discard_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(reply) = self.reply.take() {
      self.drafts.remove(&reply.thread);
    }
    window.focus(&self.focus, cx);
    cx.notify();
  }

  /// The thread open changed: the box of the one left is put aside as a draft, unless it is blank.
  pub(crate) fn stash_reply(&mut self, cx: &App) {
    let Some(reply) = self.reply.take() else {
      return;
    };
    let text = reply.editor.read(cx).value().to_string();
    if text.trim().is_empty() {
      self.drafts.remove(&reply.thread);
    } else {
      self.drafts.insert(reply.thread, Draft { all: reply.all, text });
    }
  }

  /// The thread open changed: its draft, when it has one, comes back in its box.
  pub(crate) fn restore_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !offers(&self.mailbox, ThreadAction::Respond) {
      return;
    }
    let Some(thread) = self.store.read(cx).mail.open.clone() else {
      return;
    };
    if let Some(draft) = self.drafts.remove(&thread) {
      self.reply = Some(self.reply_box(thread, draft.all, &draft.text, window, cx));
    }
  }

  /// A send went: the reply box or the new-email form that it belonged to closes.
  pub(crate) fn take_sent_reply(&mut self, cx: &mut Context<Self>) {
    match self.store.update(cx, |store, _| store.take_sent()) {
      Some(crate::store::MailSent::Reply) => {
        if let Some(reply) = self.reply.take() {
          self.drafts.remove(&reply.thread);
        }
      },
      Some(crate::store::MailSent::Compose) => {
        self.compose = None;
        self.compose_draft = None;
      },
      None => {},
    }
  }

  /// Escape from the reply box's text: the view takes the keyboard back and the box stays. Answers whether it had it.
  pub(crate) fn leave_reply(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let typing = self
      .reply
      .as_ref()
      .is_some_and(|reply| reply.editor.read(cx).focus_handle(cx).is_focused(window));
    if typing {
      window.focus(&self.focus, cx);
    }
    typing
  }

  /// The view's own keys, while the view itself has the keyboard: those of `MailKey`, and Shift with the arrows to
  /// select a range of threads. Delete held down moves one selection to Trash, not the whole list.
  pub(crate) fn on_mail_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
    let stroke = &event.keystroke;
    if stroke.modifiers.platform || stroke.modifiers.control || stroke.modifiers.alt {
      return;
    }
    if self.menu.is_some() || !self.focus.is_focused(window) {
      return;
    }
    if stroke.modifiers.shift {
      if matches!(stroke.key.as_str(), "down" | "up") {
        self.select_step(stroke.key == "down", true, window, cx);
        cx.stop_propagation();
      }
      return;
    }
    let Some(key) = MailKey::parse(&stroke.key) else {
      return;
    };
    if (key == MailKey::Trash && event.is_held) || self.mail_key(key, window, cx) {
      cx.stop_propagation();
    }
  }

  /// Does what `key` asks. Answers whether it did anything.
  fn mail_key(&mut self, key: MailKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
    let targets = self.targets(cx);
    match key {
      MailKey::Compose => self.open_compose(window, cx),
      MailKey::Unread if offers(&self.mailbox, ThreadAction::MarkUnread) && !targets.is_empty() => {
        self.mark_unread(targets, window, cx);
      },
      MailKey::Archive if offers(&self.mailbox, ThreadAction::Archive) && !targets.is_empty() => {
        self.archive(targets, window, cx);
      },
      MailKey::Trash
        if self.compose.is_none()
          && self.menu.is_none()
          && offers(&self.mailbox, ThreadAction::Trash)
          && !targets.is_empty() =>
      {
        self.move_threads(targets, None, window, cx);
      },
      MailKey::Reply | MailKey::ReplyAll
        if offers(&self.mailbox, ThreadAction::Respond) && self.store.read(cx).mail.open.is_some() =>
      {
        self.open_reply(key == MailKey::ReplyAll, window, cx);
      },
      _ => return false,
    }
    true
  }

  /// The Rewrite key: the new-email body if that form is open, else the reply box.
  pub(crate) fn rewrite_hotkey(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    self.rewrite_body(false, window, cx);
  }

  /// Rewrites the email body in place. With `then_send`, a successful rewrite goes out right away.
  pub(crate) fn rewrite_body(&mut self, then_send: bool, window: &mut Window, cx: &mut Context<Self>) {
    if self.rewrite_task.is_some() {
      return;
    }
    let tool = cx.global::<crate::settings::Settings>().rewrite;
    if tool == crate::settings::RewriteTool::Off {
      return;
    }
    let composing = self.compose.is_some();
    let composer = if let Some(form) = &self.compose {
      form.body.clone()
    } else if let Some(reply) = &self.reply {
      reply.editor.clone()
    } else {
      return;
    };
    // A click on an empty reply writes the answer to the thread. Send never does: nothing goes out unread.
    let answer = !then_send && !composing && crate::rewrite::answers(&composer.read(cx).value(), cx);
    if !answer && crate::rewrite::nothing_to_rewrite(&composer.read(cx).value()) {
      if then_send {
        if composing {
          self.dispatch_compose(cx);
        } else {
          self.dispatch_reply(cx);
        }
      }
      return;
    }
    // A new email answers nothing: only a reply has a conversation.
    let context = if composing {
      Vec::new()
    } else {
      let store = self.store.read(cx);
      let me = store.me.as_ref().map_or("", |me| me.email.as_str());
      crate::rewrite::earlier(
        store
          .mail
          .messages
          .iter()
          .flat_map(|messages| messages.iter().rev())
          .filter(|message| !message.draft)
          .map(|message| {
            let from = &message.from;
            let from = if crate::mail_logic::is_me(from, me) {
              crate::rewrite::ME
            } else if from.name.trim().is_empty() {
              from.email.as_str()
            } else {
              from.name.as_str()
            };
            (from, message.text.as_str())
          }),
      )
    };
    if answer && context.is_empty() {
      return;
    }
    self.rewrite_error = None;
    self.rewriting = true;
    self.rewrite_task = Some(crate::rewrite::spawn(
      composer,
      crate::rewrite::Kind::Mail,
      context,
      window,
      cx,
      move |this, result, _, cx| {
        this.rewrite_task = None;
        this.rewriting = false;
        if then_send && result.is_ok() {
          if composing {
            this.dispatch_compose(cx);
          } else {
            this.dispatch_reply(cx);
          }
        }
        if let Err(error) = result {
          let error = if then_send {
            tr!("mail.not_sent", error = error)
          } else {
            error
          };
          this.rewrite_error = Some(error);
          this._rewrite_error_clear = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
              this.rewrite_error = None;
              cx.notify();
            });
          }));
        }
        cx.notify();
      },
    ));
    cx.notify();
  }

  /// Send failures take priority over Rewrite and the reason a new email cannot be sent.
  pub(crate) fn send_status(&self, blocker: Option<&'static str>, cx: &App) -> Div {
    let slot = div().flex_1().min_w_0().text_size(FONT_SM);
    let (text, tone): (SharedString, _) = if let Some(error) = &self.store.read(cx).mail.send_error {
      (error.clone().into(), RED)
    } else if self.rewriting {
      let name = cx.global::<crate::settings::Settings>().rewrite.label();
      (tr!("mail.rewriting", name = name).into(), MUTED)
    } else if let Some(error) = &self.rewrite_error {
      (error.clone().into(), RED)
    } else if let Some(reason) = blocker {
      (reason.into(), RED)
    } else {
      return slot;
    };
    let line = if text.contains(['\r', '\n']) {
      text.replace(['\r', '\n'], " ").into()
    } else {
      text.clone()
    };
    slot.child(
      div()
        .id("mail-send-status")
        .truncate()
        .text_color(rgb(tone))
        .tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
        .child(line),
    )
  }

  // Drawing.

  /// Mark as unread, and in the inbox Archive: on the reading pane's head and on the selected row.
  pub(crate) fn thread_actions(&self, thread: &str, cx: &Context<Self>) -> Option<Div> {
    if !offers(&self.mailbox, ThreadAction::MarkUnread) {
      return None;
    }
    let unread = thread.to_string();
    Some(
      h_flex()
        .flex_shrink_0()
        .gap_0p5()
        .items_center()
        .child(
          action_button(
            "mail-unread",
            Icon::Mail,
            format!("{} ({})", tr!("mail.mark_unread"), keys::text("u")),
          )
          .on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.mark_unread(vec![unread.clone()], window, cx);
          })),
        )
        .when(offers(&self.mailbox, ThreadAction::Archive), |actions| {
          let archived = thread.to_string();
          actions.child(
            action_button(
              "mail-archive",
              Icon::Archive,
              format!("{} ({})", tr!("mail.archive"), keys::text("e")),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
              cx.stop_propagation();
              this.archive(vec![archived.clone()], window, cx);
            })),
          )
        }),
    )
  }

  /// The reader's last action keeps its size and position across thread changes.
  pub(crate) fn move_button(&self, thread: &str, cx: &Context<Self>) -> Option<Stateful<Div>> {
    let (id, glyph, tip, from) = if offers(&self.mailbox, ThreadAction::MoveToInbox) {
      (
        "mail-move-to-inbox",
        Icon::Inbox,
        tr!("mail.move_to_inbox"),
        Some(RestoreFrom::Trash),
      )
    } else if offers(&self.mailbox, ThreadAction::NotSpam) {
      (
        "mail-not-spam",
        Icon::ShieldCheck,
        tr!("mail.not_spam"),
        Some(RestoreFrom::Spam),
      )
    } else if offers(&self.mailbox, ThreadAction::Trash) {
      ("mail-trash", Icon::Trash, tr!("mail.trash"), None)
    } else {
      return None;
    };
    let thread = thread.to_string();
    Some(
      action_button(id, glyph, tip.into()).on_click(cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        this.move_threads(vec![thread.clone()], from, window, cx);
      })),
    )
  }

  /// Under the list while several threads are selected, so the rows stay where they are: how many, and the actions
  /// that go to them all.
  pub(crate) fn selection_bar(&self, cx: &Context<Self>) -> Option<Div> {
    if !self.selection.is_many() {
      return None;
    }
    let act = |id: &'static str, glyph: Icon, tip: String, key: MailKey| {
      action_button(id, glyph, tip).on_click(cx.listener(move |this, _, window, cx| {
        window.focus(&this.focus, cx);
        this.mail_key(key, window, cx);
      }))
    };
    let clear = action_button(
      "mail-selection-clear",
      Icon::X,
      format!("{} ({})", tr!("mail.clear_selection"), keys::text("escape")),
    )
    .on_click(cx.listener(|this, _, window, cx| {
      window.focus(&this.focus, cx);
      this.selection.collapse();
      cx.notify();
    }));
    let mut bar = h_flex()
      .flex_shrink_0()
      .h(px(44.))
      .px_3()
      .gap_0p5()
      .items_center()
      .border_t_1()
      .border_color(rgb(BORDER))
      .child(clear)
      .child(
        div()
          .flex_1()
          .min_w_0()
          .px_1()
          .truncate()
          .text_size(FONT_MD)
          .text_color(rgb(TEXT))
          .child(trn!("mail.selected", self.selection.many())),
      );
    if offers(&self.mailbox, ThreadAction::MarkUnread) {
      bar = bar.child(act(
        "mail-selection-unread",
        Icon::Mail,
        format!("{} ({})", tr!("mail.mark_unread"), keys::text("u")),
        MailKey::Unread,
      ));
    }
    if offers(&self.mailbox, ThreadAction::Archive) {
      bar = bar.child(act(
        "mail-selection-archive",
        Icon::Archive,
        format!("{} ({})", tr!("mail.archive"), keys::text("e")),
        MailKey::Archive,
      ));
    }
    if offers(&self.mailbox, ThreadAction::MoveToInbox) {
      bar = bar.child(
        action_button("mail-selection-move-to-inbox", Icon::Inbox, tr!("mail.move_to_inbox").into()).on_click(
          cx.listener(|this, _, window, cx| {
            window.focus(&this.focus, cx);
            let targets = this.targets(cx);
            this.move_threads(targets, Some(RestoreFrom::Trash), window, cx);
          }),
        ),
      );
    } else if offers(&self.mailbox, ThreadAction::NotSpam) {
      bar = bar.child(
        action_button("mail-selection-not-spam", Icon::ShieldCheck, tr!("mail.not_spam").into()).on_click(cx.listener(
          |this, _, window, cx| {
            window.focus(&this.focus, cx);
            let targets = this.targets(cx);
            this.move_threads(targets, Some(RestoreFrom::Spam), window, cx);
          },
        )),
      );
    } else if offers(&self.mailbox, ThreadAction::Trash) {
      bar = bar.child(act("mail-selection-trash", Icon::Trash, trash_tip(), MailKey::Trash));
    }
    Some(bar)
  }

  /// Under the thread's emails: the reply box while it is open, else Reply and, when it reaches someone more, Reply
  /// all.
  pub(crate) fn reply_area(&self, cx: &Context<Self>) -> AnyElement {
    let open = self.store.read(cx).mail.open.clone();
    let Some(reply) = self.reply.as_ref().filter(|reply| Some(&reply.thread) == open.as_ref()) else {
      let all = self.reply_all_adds(cx);
      let start = |id: &'static str, glyph: Icon, label: &'static str, key: &str, all: bool| {
        pill(id)
          .gap_1p5()
          .child(icon(glyph, 14., TEXT))
          .child(label)
          .tooltip({
            let tip = format!("{label} ({})", keys::text(key));
            move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
          })
          .on_click(cx.listener(move |this, _, window, cx| this.open_reply(all, window, cx)))
      };
      return h_flex()
        .gap_2()
        .child(start("mail-reply", Icon::Reply, tr!("common.reply"), "r", false))
        .when(all, |row| {
          row.child(start("mail-reply-all", Icon::ReplyAll, tr!("mail.reply_all"), "a", true))
        })
        .into_any_element();
    };
    let store = self.store.read(cx);
    let sending = store.mail.sending;
    let line = self
      .reply_target(reply.all, cx)
      .map_or_else(String::new, |(to, cc, _)| reply_line(&to, &cc));
    let ready = !sending && !self.rewriting && self.reply_text(cx).is_some();
    let send = solid_button("mail-send", Icon::Reply, send_label(sending), ready)
      .tooltip({
        let tip = format!("{} ({})", tr!("common.send"), keys::text("secondary-enter"));
        move |window, cx| Tooltip::new(tip.clone()).build(window, cx)
      })
      .when(ready, |button| {
        button.on_click(cx.listener(|this, _, window, cx| this.send_reply(window, cx)))
      });
    let settings = cx.global::<crate::settings::Settings>();
    let rewrite = settings.rewrite != crate::settings::RewriteTool::Off;
    let always = settings.rewrite_always;
    v_flex()
      .id("mail-reply-box")
      .p_3()
      .gap_2()
      .rounded(RADIUS_LG)
      .border_1()
      .border_color(rgb(ACCENT))
      .child(
        h_flex()
          .gap_2()
          .items_center()
          .text_size(FONT_SM)
          .text_color(rgb(MUTED))
          .child(icon(
            if reply.all {
              Icon::ReplyAll
            } else {
              Icon::Reply
            },
            13.,
            MUTED,
          ))
          .child(div().min_w_0().truncate().child(line)),
      )
      .child(
        h_flex()
          .w_full()
          .items_end()
          .gap_2()
          .child(
            div().flex_1().min_w_0().px_1().text_size(FONT_LG).child(
              Textarea::new(&reply.editor)
                .appearance(false)
                .bordered(false)
                .disabled(sending || self.rewriting),
            ),
          )
          .when(rewrite, |row| {
            row.child(crate::rewrite::button(
              "mail-reply-rewrite",
              "mail-reply-rewrite-pulse",
              self.rewriting,
              always,
              crate::rewrite::answers(&reply.editor.read(cx).value(), cx),
              cx,
              |this, _, window, cx| this.rewrite_body(false, window, cx),
            ))
          }),
      )
      .children(store.mail.signature_reply.as_ref().map(|sig| {
        signature_note(
          &sig.text,
          reply.sig_off,
          "mail-reply-signature",
          cx.listener(|this, _, _, cx| this.toggle_reply_signature(cx)),
        )
      }))
      .child(
        h_flex()
          .gap_2()
          .items_center()
          .child(self.send_status(None, cx))
          .child(
            pill("mail-discard")
              .child(tr!("mail.discard"))
              .text_color(rgb(MUTED))
              .on_click(cx.listener(|this, _, window, cx| this.discard_reply(window, cx))),
          )
          .child(send),
      )
      .into_any_element()
  }

  /// The bar leaves room for both thread actions and their insets even with a long translation.
  pub(crate) fn undo_bar(&self, cx: &Context<Self>) -> Option<AnimationElement<Div>> {
    let count = self.archived.as_ref()?.threads.len();
    let bar = h_flex()
      .absolute()
      .left_3()
      .bottom_3()
      .right(px(2. * ACTION_SIZE))
      .mr_8()
      .child(
        h_flex()
          .min_w_0()
          .h(px(40.))
          .px_4()
          .gap_3()
          .items_center()
          .rounded(RADIUS_LG)
          .bg(rgb(POPOVER))
          .border_1()
          .border_color(rgb(BORDER))
          .shadow_md()
          .occlude()
          .text_size(FONT_MD)
          .text_color(rgb(TEXT))
          .child(div().min_w_0().truncate().child(trn!("mail.archived", count)))
          .child(
            pill("mail-undo")
              .child(tr!("mail.undo"))
              .text_color(rgb(ACCENT))
              .on_click(cx.listener(|this, _, _, cx| this.undo_archive(cx))),
          ),
      );
    Some(crate::ui::appear("mail-undo-bar", bar))
  }
}

/// The tooltip of Move to Trash, with its key.
fn trash_tip() -> String {
  format!("{} ({})", tr!("mail.trash"), keys::text("delete"))
}

pub(crate) fn send_label(sending: bool) -> Div {
  let send = tr!("common.send");
  let busy = tr!("mail.sending");
  if sending {
    crate::ui::steady_label(busy, send)
  } else {
    crate::ui::steady_label(send, busy)
  }
}

/// A round button of a thread's actions, with its tooltip.
fn action_button(id: &'static str, glyph: Icon, tip: String) -> Stateful<Div> {
  div()
    .id(id)
    .size(px(ACTION_SIZE))
    .flex()
    .flex_shrink_0()
    .items_center()
    .justify_center()
    .rounded_full()
    .cursor_pointer()
    .hover(|s| s.bg(rgb(ROW_HOVER)))
    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    .child(icon(glyph, 15., MUTED))
}

/// Gmail's signature under an email's body, as it will be sent: its plain text dimmed, four lines at most, with a
/// control to leave it out of this one email or put it back.
pub(crate) fn signature_note(
  text: &str,
  off: bool,
  id: &'static str,
  toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
  let control = pill(id)
    .text_size(FONT_SM)
    .text_color(rgb(MUTED))
    .child(if off {
      tr!("mail.add_signature")
    } else {
      tr!("mail.omit_signature")
    })
    .on_click(toggle);
  let body = if off {
    div().text_size(FONT_SM).text_color(rgb(MUTED)).child(tr!("mail.no_signature"))
  } else {
    div()
      .text_size(FONT_SM)
      .text_color(rgb(MUTED))
      .opacity(0.8)
      .whitespace_normal()
      .child(crate::mail_logic::signature_preview(text, 4))
  };
  h_flex()
    .w_full()
    .px_1()
    .gap_2()
    .items_start()
    .child(div().flex_1().min_w_0().child(body))
    .child(control)
}
