//! Demo mode (`WORKING_DEMO=1`): a made-up workspace served from memory, so the app runs without a Google
//! account. It never opens a network connection or the disk cache. Commands answer the way the real engine
//! answers them, and the people in it reply to messages, type, and post now and then.

mod calendar;
mod data;
mod image;
mod info;
mod mail;
mod sections;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::time::Instant;

use crate::engine::{FetchReply, Fetcher};
use crate::model::{
  Attachment, AttachmentKind, CardAction, Chip, ChipKind, Command, Connection, DndFor, DndSchedule, DndSchedules,
  Event, Group, GroupId, GroupKind, MailCompose, MailReply, Mailbox, McpConfig, McpStatus, Message, Micros, MyStatus,
  Notify, PersonStatus, Placement, Quote, Quoting, Reaction, ReadReceipt, SearchHit, SectionId, Shortcut, Snippet,
  User,
};
use data::{APPROVE, BUILD_BOT, CANCEL, ME, World};

/// Topics shown when a conversation opens, and added per older page, as the engine pages.
const LATEST_PAGE: usize = 40;
const OLDER_PAGE: usize = 30;
/// Most search hits answered at once.
const SEARCH_LIMIT: usize = 50;
/// First unprompted message after start, then the gap between them.
const FIRST_AMBIENT: Duration = Duration::from_secs(12);
const AMBIENT_EVERY: Duration = Duration::from_secs(75);
/// When the one new email arrives, after the first inbox load.
const MAIL_ARRIVES: Duration = Duration::from_secs(20);
/// When a person answers the user's reply back.
const MAIL_ANSWERS: Duration = Duration::from_secs(15);
/// What a mail command about a thread the demo does not have answers.
const MAIL_GONE: &str = "This email is no longer there.";
/// When the reminder for the event about to start comes, after `Command::WatchEvents(true)`.
const REMINDER_COMES: Duration = Duration::from_secs(30);

/// Starts the demo core thread and returns a handle for image fetches. A message on `stop` ends it; `done` is dropped
/// once the drafts the app sent as it quit are written.
pub fn spawn(
  commands: flume::Receiver<Command>,
  events: flume::Sender<Event>,
  stop: flume::Receiver<()>,
  done: flume::Sender<()>,
) -> Arc<Fetcher> {
  let (requests, fetches) = flume::unbounded();
  std::thread::Builder::new()
    .name("gchat-demo".into())
    .spawn(move || {
      let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap_or_else(|error| {
          tracing::error!("the demo runtime did not start: {error}");
          std::process::exit(1);
        });
      runtime.block_on(run(commands, events, fetches, stop));
      drop(done);
    })
    .unwrap_or_else(|error| {
      tracing::error!("the demo thread did not start: {error}");
      std::process::exit(1);
    });
  Arc::new(Fetcher::new(requests))
}

async fn run(
  commands: flume::Receiver<Command>,
  events: flume::Sender<Event>,
  fetches: flume::Receiver<(String, FetchReply)>,
  stop: flume::Receiver<()>,
) {
  let mut demo = Demo::new(events, now_micros());
  // The demo's `config_dir` is under the temp dir: its drafts never touch a real run's.
  demo.emit(Event::Drafts(crate::drafts::load(&crate::drafts::path())));
  demo.greet();
  demo.schedule(FIRST_AMBIENT, Action::Ambient);
  loop {
    let next = demo.timeline.iter().map(|(at, _)| *at).min();
    let far = Instant::now() + Duration::from_secs(3600);
    tokio::select! {
      _ = stop.recv_async() => {
        crate::drafts::drain(&commands);
        return;
      },
      command = commands.recv_async() => match command {
        Ok(command) => demo.handle(command),
        Err(_) => return,
      },
      fetch = fetches.recv_async() => match fetch {
        Ok((url, reply)) => {
          let _ = reply.send(fetch_bytes(&url).map(Arc::new));
        },
        Err(_) => return,
      },
      () = tokio::time::sleep_until(next.unwrap_or(far)), if next.is_some() => demo.run_due(),
    }
  }
}

fn now_micros() -> Micros {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map_or(0, |elapsed| i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX))
}

/// Bytes for a URL the demo hands out: its embedded photos, its own files, and files the user attached.
fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
  if url.starts_with("demo:image/") {
    return image::photo(url)
      .map(|photo| photo.bytes.to_vec())
      .ok_or_else(|| "The demo has no such photo.".into());
  }
  if let Some(name) = url.strip_prefix("demo:file/") {
    return Ok(mail::file(name).map_or_else(|| data::file_body(name).into_bytes(), <[u8]>::to_vec));
  }
  if let Some(path) = url.strip_prefix("demo:upload/").or_else(|| url.strip_prefix("file://")) {
    return std::fs::read(path).map_err(|error| error.to_string());
  }
  Err("The demo has no network.".into())
}

/// Something the demo does later.
enum Action {
  /// The server accepts a message the user sent: it replaces the pending copy.
  Confirm { local_id: String, message: Message },
  Typing {
    group: GroupId,
    user: String,
    typing: bool,
  },
  /// Someone has read everything in a conversation up to now: the newest message is the last they read.
  Read { group: GroupId, user: String },
  /// Someone else's message arrives.
  Arrive(Message),
  /// A message from someone, unprompted, then the next one scheduled.
  Ambient,
  /// The demo's one new email reaches the inbox.
  MailArrives,
  /// The reminder for the calendar event about to start.
  Remind,
  /// Someone answers the user's reply in a thread.
  MailAnswer { thread: String, from: String },
}

/// Which slice of a conversation's messages the UI holds.
#[derive(Clone, Copy)]
struct Window {
  start: usize,
  /// `None` while the window reaches the newest message.
  end: Option<usize>,
}

struct Demo {
  events: flume::Sender<Event>,
  me: User,
  users: HashMap<String, User>,
  groups: HashMap<GroupId, Group>,
  histories: HashMap<GroupId, Vec<Arc<Message>>>,
  members: HashMap<GroupId, Vec<String>>,
  /// How far each person has read each conversation, by user id: the time of the last message they read.
  read: HashMap<GroupId, HashMap<String, Micros>>,
  windows: HashMap<GroupId, Window>,
  open: Option<GroupId>,
  timeline: Vec<(Instant, Action)>,
  mine: MyStatus,
  dnd: DndSchedules,
  /// Counts ids, canned replies, and unprompted messages.
  serial: usize,
  ambient: usize,
  calendar: calendar::DemoCalendar,
  mail: mail::DemoMail,
  /// The event reminder was delivered: it comes once per run.
  reminded: bool,
  /// Each conversation's roles, details, and history, made when something first asks about it.
  settings: HashMap<GroupId, info::Settings>,
  /// The sidebar's sections, in the user's order.
  sections: Vec<crate::model::SidebarSection>,
}

impl Demo {
  fn new(events: flume::Sender<Event>, now: Micros) -> Self {
    let World {
      me,
      users,
      groups,
      histories,
      members,
      read,
      ..
    } = data::world(now);
    Self {
      events,
      calendar: calendar::DemoCalendar::new(now, &users, &me),
      mail: mail::DemoMail::new(now, &users, &me),
      me,
      users: users.into_iter().map(|user| (user.id.clone(), user)).collect(),
      groups: groups.into_iter().map(|group| (group.id.clone(), group)).collect(),
      histories,
      members,
      read,
      windows: HashMap::new(),
      open: None,
      timeline: Vec::new(),
      mine: MyStatus::default(),
      dnd: DndSchedules {
        match_time_zone: true,
        time_zone: String::new(),
        schedules: vec![DndSchedule {
          days: vec![1, 2, 3, 4, 5],
          start: 18 * 60,
          end: 8 * 60,
          enabled: true,
        }],
      },
      serial: 0,
      ambient: 0,
      reminded: false,
      settings: HashMap::new(),
      sections: sections::seed(),
    }
  }

  fn emit(&self, event: Event) {
    let _ = self.events.send(event);
  }

  fn user(&self, id: &str) -> User {
    self.users.get(id).cloned().unwrap_or_default()
  }

  const fn next_serial(&mut self) -> usize {
    self.serial += 1;
    self.serial
  }

  fn schedule(&mut self, after: Duration, action: Action) {
    self.timeline.push((Instant::now() + after, action));
  }

  /// Everything a fresh sign-in shows.
  fn greet(&self) {
    self.emit(Event::Me(self.me.clone()));
    self.emit(Event::World(Arc::new(self.groups.values().cloned().collect())));
    self.emit_sections();
    let mut people: Vec<User> = self
      .users
      .values()
      .filter(|user| !user.is_bot && user.id != ME)
      .cloned()
      .collect();
    people.sort_by_key(|user| user.name.to_lowercase());
    self.emit(Event::People(people));
    self.emit(Event::Statuses(vec![
      ("demo-jordan".into(), PersonStatus::Active),
      ("demo-riley".into(), PersonStatus::Away),
      ("demo-priya".into(), PersonStatus::DoNotDisturb),
      ("demo-sam".into(), PersonStatus::Active),
    ]));
    self.emit(Event::Mine(self.mine.clone()));
    self.emit(Event::Connection(Connection::Online));
  }

  fn run_due(&mut self) {
    let now = Instant::now();
    let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.timeline).into_iter().partition(|(at, _)| *at <= now);
    self.timeline = later;
    for (_, action) in due {
      match action {
        Action::Confirm { local_id, message } => self.upsert(&Arc::new(message), Some(&local_id)),
        Action::Typing { group, user, typing } => {
          let user_name = self.user(&user).name;
          self.emit(Event::Typing { group, user_id: user, user_name, typing });
        },
        Action::Read { group, user } => self.catch_up(&group, &user),
        Action::Arrive(mut message) => {
          message.time = now_micros();
          message.update_time = message.time;
          self.upsert(&Arc::new(message), None);
        },
        Action::Ambient => self.ambient(),
        Action::MailArrives => self.mail_arrives(),
        Action::Remind => self.remind(),
        Action::MailAnswer { thread, from } => self.mail_answer(&thread, &from),
      }
    }
  }

  #[expect(clippy::too_many_lines, reason = "one arm per command")]
  fn handle(&mut self, command: Command) {
    match command {
      Command::Open(group) => self.open(group),
      Command::Close => self.open = None,
      Command::LoadOlder(group) => self.load_older(&group),
      Command::LoadNewer(group) => self.load_newer(&group),
      Command::Jump { group, message_id, .. } => self.jump(group, &message_id),
      Command::Search { query, group } => self.search(query, group),
      Command::LoadShortcut { shortcut, cursor } => self.shortcut(shortcut, cursor.is_some()),
      Command::Send {
        group,
        topic_id,
        text,
        quote,
        files,
        chips,
      } => {
        if matches!(quote, Some(Quoting::Forward { .. })) && topic_id.is_some() {
          return self.emit(Event::Error("A message can be forwarded only as a new message.".into()));
        }
        let quote = match quote {
          None => None,
          Some(Quoting::Reply(id)) => self.held(&group, &id).map(|quoted| (quoted, None)),
          Some(Quoting::Forward { group: source, message_id }) => {
            let Some(quoted) = self.held(&source, &message_id) else {
              return self.emit(Event::Error("The message to forward is no longer loaded.".into()));
            };
            Some((quoted, self.groups.get(&source).map(|held| held.name.clone())))
          },
        };
        let mut draft = self.draft(&group, topic_id.as_deref(), &text, quote);
        draft.attachments = files.iter().map(|path| local_attachment(path)).collect();
        self.send(draft, &chips);
      },
      Command::StartMeet(group) => self.start_meet(&group),
      Command::CreateMeeting => self.create_meeting(),
      Command::Edit { group, message_id, text, chips } => self.edit(&group, &message_id, &text, &chips),
      Command::Delete { group, message_id } => self.delete(&group, &message_id),
      Command::MarkRead(group) => self.mark_read(&group),
      Command::MarkUnread { group, from } => self.mark_unread(&group, from),
      Command::SetPinned { group, pinned } => self.set_pinned(&group, pinned),
      Command::SetMuted { group, muted } => self.set_muted(&group, muted),
      Command::SetHidden { group, hidden } => self.update_group(&group, |group| group.hidden = hidden),
      Command::SetBlocked { group, blocked } => self.set_blocked(&group, blocked),
      Command::Leave(group) => self.leave(&group),
      Command::DeleteConversation(group) => self.delete_conversation(&group),
      Command::SetNotify { group, notify } => self.set_notify(&group, notify),
      Command::MoveToSection { group, section } => self.move_to_section(&group, section),
      Command::ClickCard { group, message_id, card_id, action, .. } => {
        self.click_card(&group, &message_id, &card_id, &action);
      },
      Command::Star { group, message_id, starred, .. } => {
        self.change_message(&group, &message_id, |message| message.starred = starred);
      },
      Command::React { group, message_id, emoji, add, .. } => {
        self.change_message(&group, &message_id, |message| react(&mut message.reactions, &emoji, add));
      },
      Command::LoadReactors { group, message_id, emoji, .. } => self.load_reactors(group, message_id, emoji),
      Command::LoadMembers(group) => self.load_members(group),
      Command::LoadInfo(group) => self.load_info(group),
      Command::AddMembers { group, user_ids } => self.add_members(group, user_ids),
      Command::RemoveMember { group, user_id } => self.remove_member(group, &user_id),
      Command::SetRole { group, user_id, role } => self.set_role(group, &user_id, role),
      Command::Rename { group, name } => self.rename(group, &name),
      Command::SetDetails { group, description, guidelines } => self.set_details(group, description, guidelines),
      Command::SetHistory { group, on } => self.set_history(group, on),
      Command::LoadSlashCommands(group) => self.load_slash_commands(group),
      Command::CreateSection { name } => self.create_section(&name),
      Command::RenameSection { id, name } => self.rename_section(&id, &name),
      Command::DeleteSection { id } => self.delete_section(&id),
      Command::MoveSection { id, up } => self.move_section(&id, up),
      Command::CreateSpace { name, emoji, user_ids } => self.create_space(&name, emoji, user_ids),
      Command::CreateChat { user_ids } => self.create_chat(user_ids),
      Command::SetMcp(config) => self.emit(Event::Mcp(mcp_status(config.as_ref()))),
      Command::LoadDnd => self.emit(Event::Dnd(self.dnd.clone())),
      Command::SaveDnd(schedules) => {
        self.dnd = schedules;
        self.emit(Event::Dnd(self.dnd.clone()));
      },
      Command::SetDnd(choice) => self.set_dnd(choice),
      Command::SetStatus { emoji, text, until } => self.set_status(emoji, text, until),
      Command::RefreshWorld => self.emit(Event::World(Arc::new(self.groups.values().cloned().collect()))),
      Command::Connect => self.greet(),
      Command::LoadCalendars => self.emit(Event::Calendars(Arc::new(self.calendar.calendars.clone()))),
      Command::LoadEvents { start, end } => {
        self.calendar.range = Some((start, end));
        self.emit_calendar_events();
      },
      Command::SaveEvent(draft) => {
        let result = self.calendar.save(&draft);
        self.calendar_written(result);
      },
      Command::DeleteEvent { event_id, scope, .. } => {
        let result = self.calendar.delete(&event_id, scope);
        self.calendar_written(result);
      },
      Command::RespondEvent { event_id, scope, rsvp, .. } => {
        let result = self.calendar.respond(&event_id, scope, rsvp);
        self.calendar_written(result);
      },
      Command::LoadMail { mailbox, more } => self.load_mail(&mailbox, more),
      Command::OpenMail(thread) => self.open_mail(thread),
      Command::StopMail => self.stop_mail(),
      Command::WatchEvents(on) => self.watch_events(on),
      Command::SaveDrafts(drafts) => crate::drafts::store(&drafts),
      Command::MarkMail { thread, read } => self.write_mail(|mail| mail.mark(&thread, read)),
      Command::ArchiveMail { thread, archive } => self.write_mail(|mail| mail.archive(&thread, archive)),
      Command::TrashMail { thread } => self.write_mail(|mail| mail.trash(&thread)),
      Command::ReplyMail(reply) => self.reply_mail(&reply),
      Command::ComposeMail(compose) => self.compose_mail(&compose),
      Command::SetTyping { .. } | Command::SetPresence(_) => {},
    }
  }

  /// The build bot's slash commands, in a conversation it is a member of.
  fn load_slash_commands(&self, group: GroupId) {
    let has_bot = self.members.get(&group).is_some_and(|ids| ids.iter().any(|id| id == BUILD_BOT));
    let commands = if has_bot {
      data::commands()
    } else {
      Vec::new()
    };
    self.emit(Event::SlashCommands { group, commands: Arc::new(commands) });
  }

  fn set_dnd(&mut self, choice: DndFor) {
    self.mine.dnd = matches!(choice, DndFor::For(_));
    self.mine.dnd_until = match choice {
      DndFor::Off => None,
      DndFor::For(span) => Some(now_micros() + span),
    };
    self.emit(Event::Mine(self.mine.clone()));
  }

  fn set_status(&mut self, emoji: String, text: String, until: Option<Micros>) {
    self.mine.emoji = emoji;
    self.mine.text = text;
    self.mine.status_until = until;
    self.emit(Event::Mine(self.mine.clone()));
  }

  // ---- History windows ----

  fn emit_calendar_events(&self) {
    if let Some((start, end)) = self.calendar.range {
      let events = Arc::new(self.calendar.events(start, end));
      self.emit(Event::CalendarEvents { start, end, events });
    }
  }

  /// Answers a calendar write and, when it went through, sends the range on screen again, as the engine does.
  fn calendar_written(&self, result: Result<(), String>) {
    let written = result.is_ok();
    self.emit(Event::CalendarWritten(result));
    if written {
      self.emit_calendar_events();
    }
  }

  /// Answers `Command::LoadMail`. The first inbox load also says how many threads are unread, sends the labels, and
  /// schedules the demo's one new email, as the engine starts watching the inbox.
  fn load_mail(&mut self, mailbox: &Mailbox, more: bool) {
    let (threads, more) = self.mail.load(mailbox, more);
    self.emit(Event::MailThreads {
      mailbox: mailbox.clone(),
      threads: Arc::new(threads),
      more,
    });
    if *mailbox == Mailbox::Inbox && self.mail.watch() {
      self.emit(Event::MailUnread(self.mail.unread()));
      self.emit(Event::MailLabels(Arc::new(self.mail.labels())));
      let (new, reply) = self.mail.signatures();
      self.emit(Event::MailSignatures { new, reply });
      self.schedule(MAIL_ARRIVES, Action::MailArrives);
    }
  }

  /// Answers `Command::OpenMail`.
  fn open_mail(&self, thread: String) {
    match self.mail.open(&thread) {
      Some(messages) => self.emit(Event::MailMessages { thread, messages: Arc::new(messages) }),
      None => self.emit(Event::MailFailed(MAIL_GONE.into())),
    }
  }

  /// `Command::StopMail`: the new email no longer comes, and the mail held is forgotten.
  fn stop_mail(&mut self) {
    self.timeline.retain(|(_, action)| !matches!(action, Action::MailArrives));
    self.mail.stop();
  }

  /// The new email: a notification, then what it changed.
  fn mail_arrives(&mut self) {
    let before = self.mail.snapshot();
    let Some(thread) = self.mail.arrive(now_micros()) else {
      return;
    };
    self.emit(Event::MailIncoming(thread));
    self.mail_changed(&before);
  }

  /// Sends again what the app holds of the mailbox and a change touched: the lists, the unread count, the labels.
  fn mail_changed(&self, before: &mail::Snapshot) {
    let after = self.mail.snapshot();
    for (mailbox, (threads, more)) in after.pages {
      let same = before
        .pages
        .get(&mailbox)
        .is_some_and(|(old, old_more)| *old == threads && *old_more == more);
      if !same {
        self.emit(Event::MailThreads {
          mailbox,
          threads: Arc::new(threads),
          more,
        });
      }
    }
    if after.unread != before.unread
      && let Some(unread) = after.unread
    {
      self.emit(Event::MailUnread(unread));
    }
    if after.labels != before.labels
      && let Some(labels) = after.labels
    {
      self.emit(Event::MailLabels(Arc::new(labels)));
    }
  }

  /// `Command::MarkMail`, `ArchiveMail`, and `TrashMail`: the change, what it touched, then `MailWritten`.
  fn write_mail(&mut self, write: impl FnOnce(&mut mail::DemoMail) -> bool) {
    let before = self.mail.snapshot();
    if write(&mut self.mail) {
      self.mail_changed(&before);
      self.emit(Event::MailWritten(Ok(())));
    } else {
      self.emit(Event::MailWritten(Err(MAIL_GONE.into())));
    }
  }

  /// `Command::ReplyMail`: the reply, what it touched, the thread, then `MailWritten`. When the person it answers is
  /// one of the workspace's, they answer back a little later, once per thread.
  fn reply_mail(&mut self, reply: &MailReply) {
    let before = self.mail.snapshot();
    let Some((messages, answers)) = self.mail.reply(reply, now_micros()) else {
      self.emit(Event::MailWritten(Err(MAIL_GONE.into())));
      return;
    };
    self.mail_changed(&before);
    self.emit(Event::MailMessages {
      thread: reply.thread.clone(),
      messages: Arc::new(messages),
    });
    self.emit(Event::MailWritten(Ok(())));
    if let Some(from) = answers {
      let thread = reply.thread.clone();
      self.schedule(MAIL_ANSWERS, Action::MailAnswer { thread, from });
    }
  }

  /// `Command::ComposeMail`: the new thread in the lists it belongs in, then `MailWritten`, or the error the real
  /// client gives before sending when nobody, or no address, is named. When its first recipient is one of the
  /// workspace's people, they answer back a little later, once.
  fn compose_mail(&mut self, compose: &MailCompose) {
    if let Err(error) = crate::mail::check_recipients(&compose.to, &compose.cc, &compose.bcc) {
      self.emit(Event::MailWritten(Err(error.to_string())));
      return;
    }
    let before = self.mail.snapshot();
    let (thread, answers) = self.mail.compose(compose, now_micros());
    self.mail_changed(&before);
    self.emit(Event::MailWritten(Ok(())));
    if let Some(from) = answers {
      self.schedule(MAIL_ANSWERS, Action::MailAnswer { thread, from });
    }
  }

  /// Someone's answer to the user's reply: a notification while the inbox is watched, then what it changed.
  fn mail_answer(&mut self, thread: &str, from: &str) {
    let before = self.mail.snapshot();
    let Some(summary) = self.mail.answer(thread, from, now_micros()) else {
      return;
    };
    if before.unread.is_some() {
      self.emit(Event::MailIncoming(summary));
    }
    self.mail_changed(&before);
  }

  /// `Command::WatchEvents`: on schedules the one reminder the demo delivers, unless it came already; off cancels it.
  fn watch_events(&mut self, on: bool) {
    let scheduled = self.timeline.iter().any(|(_, action)| matches!(action, Action::Remind));
    if on && !scheduled && !self.reminded {
      self.schedule(REMINDER_COMES, Action::Remind);
    } else if !on {
      self.timeline.retain(|(_, action)| !matches!(action, Action::Remind));
    }
  }

  /// The reminder for the meeting that starts soon after the demo does.
  fn remind(&mut self) {
    self.reminded = true;
    if let Some(event) = self.calendar.event(calendar::SOON) {
      self.emit(Event::EventReminder { event, minutes: calendar::SOON_MINUTES });
    }
  }

  fn messages(&self, group: &GroupId) -> &[Arc<Message>] {
    self.histories.get(group).map_or(&[], Vec::as_slice)
  }

  /// Moves `index` back to the first message of its topic, so a page never starts inside a thread.
  fn topic_start(&self, group: &GroupId, mut index: usize) -> usize {
    let messages = self.messages(group);
    while index > 0 && messages.get(index).is_some_and(|message| message.is_thread_reply()) {
      index -= 1;
    }
    index
  }

  /// Moves `index` past the replies of the topic before it, so a page never ends inside a thread.
  fn topic_end(&self, group: &GroupId, mut index: usize) -> usize {
    let messages = self.messages(group);
    while messages.get(index).is_some_and(|message| message.is_thread_reply()) {
      index += 1;
    }
    index
  }

  fn emit_history(&self, group: &GroupId, prepended: usize, focus: Option<String>) {
    let messages = self.messages(group);
    let window = self.windows.get(group).copied().unwrap_or(Window { start: 0, end: None });
    let end = window.end.unwrap_or(messages.len()).min(messages.len());
    let start = window.start.min(end);
    self.emit(Event::History {
      group: group.clone(),
      messages: Arc::new(messages.get(start..end).unwrap_or_default().to_vec()),
      reached_start: start == 0,
      reached_end: end == messages.len(),
      prepended,
      focus,
    });
  }

  /// Who has read `group`, as the engine reports it.
  fn emit_receipts(&self, group: &GroupId) {
    let mut receipts: Vec<ReadReceipt> = self
      .read
      .get(group)
      .into_iter()
      .flatten()
      .map(|(id, time)| {
        let user = self.user(id);
        ReadReceipt {
          user_id: id.clone(),
          name: user.name,
          avatar_url: user.avatar_url,
          read_time: *time,
        }
      })
      .collect();
    crate::convert::sort_receipts(&mut receipts);
    // An app does not read, so its conversation has receipts off.
    let enabled = self.groups.get(group).is_none_or(|group| group.kind != GroupKind::App);
    self.emit(Event::ReadReceipts {
      group: group.clone(),
      enabled,
      receipts: Arc::new(receipts),
    });
  }

  fn open(&mut self, group: GroupId) {
    let start = self.topic_start(&group, self.messages(&group).len().saturating_sub(LATEST_PAGE));
    self.windows.insert(group.clone(), Window { start, end: None });
    self.emit_receipts(&group);
    self.emit_history(&group, 0, None);
    self.open = Some(group);
  }

  fn load_older(&mut self, group: &GroupId) {
    let Some(window) = self.windows.get(group).copied() else {
      return;
    };
    let start = self.topic_start(group, window.start.saturating_sub(OLDER_PAGE));
    self.windows.insert(group.clone(), Window { start, ..window });
    self.emit_history(group, window.start - start, None);
  }

  fn load_newer(&mut self, group: &GroupId) {
    let Some(Window { start, end: Some(end) }) = self.windows.get(group).copied() else {
      return;
    };
    let end = self.topic_end(group, end + OLDER_PAGE);
    let end = (end < self.messages(group).len()).then_some(end);
    self.windows.insert(group.clone(), Window { start, end });
    self.emit_history(group, 0, None);
  }

  fn jump(&mut self, group: GroupId, message_id: &str) {
    let Some(index) = self.messages(&group).iter().position(|message| message.id == message_id) else {
      return self.open(group);
    };
    let start = self.topic_start(&group, index.saturating_sub(OLDER_PAGE / 2));
    let end = self.topic_end(&group, index + OLDER_PAGE / 2);
    let end = (end < self.messages(&group).len()).then_some(end);
    self.windows.insert(group.clone(), Window { start, end });
    self.emit_receipts(&group);
    self.emit_history(&group, 0, Some(message_id.into()));
    self.open = Some(group);
  }

  // ---- Messages ----

  /// Adds or replaces a message and tells the UI, as the engine does: a reply joins its topic, anything new
  /// updates the conversation's snippet and unread state.
  fn upsert(&mut self, message: &Arc<Message>, local_id: Option<&str>) {
    let group = message.group.clone();
    let open = self.open.as_ref() == Some(&group);
    // A hidden or blocked conversation does not notify, as in the engine.
    let quiet = self.groups.get(&group).is_some_and(|group| group.hidden || group.blocked);
    let window = self.windows.get(&group).copied();
    let list = self.histories.entry(group.clone()).or_default();
    let found = list
      .iter()
      .position(|held| held.id == message.id || local_id.is_some_and(|local| held.pending && held.id == local));
    let mut replaces = None;
    let mut shown = true;
    let is_new = found.is_none();
    if let Some(slot) = found.and_then(|index| list.get_mut(index)) {
      if slot.id != message.id {
        replaces = Some(slot.id.clone());
      }
      *slot = message.clone();
    } else {
      let topic_end = (!message.topic_id.is_empty())
        .then(|| list.iter().rposition(|held| held.topic_id == message.topic_id))
        .flatten();
      let index = topic_end.map_or(list.len(), |index| index + 1);
      list.insert(index, message.clone());
      if let Some(Window { start, end: Some(end) }) = window {
        // A window into the past grows only when the message lands inside it.
        shown = index < end;
        let end = if shown { end + 1 } else { end };
        self.windows.insert(group.clone(), Window { start, end: Some(end) });
      }
    }
    if shown {
      let incoming = is_new && !message.pending && message.sender_id != ME && !quiet;
      self.emit(Event::MessageUpsert {
        message: message.clone(),
        replaces,
        incoming,
      });
    }
    if is_new {
      self.update_group(&group, |group| {
        let text = message.preview();
        group.sort_time = group.sort_time.max(message.time);
        group.snippet = Some(Snippet {
          sender_id: message.sender_id.clone(),
          sender_name: message.sender_name.clone(),
          text,
          time: message.time,
        });
        // A new message brings a hidden conversation back.
        group.hidden = false;
        if message.sender_id == ME {
          group.unread = false;
        } else if !open {
          group.unread = true;
        }
      });
    }
  }

  /// Changes one conversation and tells the UI when something changed. A hidden or blocked conversation never counts
  /// as unread, and the mention mark follows the messages held, as in the engine.
  fn update_group(&mut self, id: &GroupId, change: impl FnOnce(&mut Group)) {
    let Some(group) = self.groups.get_mut(id) else {
      return;
    };
    let before = group.clone();
    change(group);
    if group.hidden || group.blocked {
      group.unread = false;
    }
    // The demo holds every message, so they alone decide the mark.
    let read = group.last_read_time;
    group.mentioned = group.unread
      && self.histories.get(id).is_some_and(|list| {
        list
          .iter()
          .any(|message| message.time > read && message.sender_id != ME && message.mentions(ME))
      });
    if *group != before {
      let group = group.clone();
      self.emit(Event::GroupUpsert(group));
    }
  }

  fn mark_read(&mut self, group: &GroupId) {
    self.update_group(group, |group| {
      group.unread = false;
      group.last_read_time = now_micros();
    });
  }

  /// Marks a conversation unread from the message sent at `from`, else from its newest, as the engine does: the read
  /// cursor moves to just before it.
  fn mark_unread(&mut self, group: &GroupId, from: Option<Micros>) {
    let time = from
      .or_else(|| self.messages(group).iter().map(|message| message.time).max())
      .unwrap_or(0);
    self.update_group(group, |group| {
      group.unread = true;
      group.last_read_time = crate::convert::marked_cursor(group.last_read_time, time);
    });
  }

  fn set_pinned(&mut self, group: &GroupId, pinned: bool) {
    self.update_group(group, |group| group.pinned = pinned);
  }

  /// Mutes or unmutes a conversation; its notifications follow, as the server sets them.
  fn set_muted(&mut self, group: &GroupId, muted: bool) {
    self.update_group(group, |group| {
      group.muted = muted;
      group.notify = if muted { Notify::Off } else { Notify::All };
    });
  }

  /// Sets what a conversation notifies about; a muted one stays off, as the engine shows it.
  fn set_notify(&mut self, group: &GroupId, notify: Notify) {
    self.update_group(group, |group| group.notify = if group.muted { Notify::Off } else { notify });
  }

  /// Posts a new meeting's link in the conversation, as the call button does.
  fn start_meet(&mut self, group: &GroupId) {
    let code = format!("dem-{:04}-mtg", self.next_serial());
    let mut draft = self.draft(group, None, "", None);
    draft.attachments = vec![data::meet(&code)];
    self.send(draft, &[]);
  }

  fn create_meeting(&mut self) {
    let link = format!("https://meet.google.com/demo-meet-{}", self.next_serial());
    self.emit(Event::MeetingCreated(Ok(link)));
  }

  /// Blocks or unblocks the other person of a DM, which stays listed and marked; blocking a space leaves it.
  fn set_blocked(&mut self, group: &GroupId, blocked: bool) {
    let Some(kind) = self.groups.get(group).map(|held| held.kind) else {
      return;
    };
    match kind {
      GroupKind::Dm => self.update_group(group, |group| group.blocked = blocked),
      GroupKind::Space if blocked => self.remove_group(group),
      GroupKind::Space => self.emit(Event::Error("A space cannot be unblocked here.".into())),
      GroupKind::GroupDm | GroupKind::App => {
        self.emit(Event::Error("Only a person or a space can be blocked.".into()));
      },
    }
  }

  fn leave(&mut self, group: &GroupId) {
    match self.groups.get(group).map(|held| held.kind) {
      Some(GroupKind::Space | GroupKind::GroupDm) => self.remove_group(group),
      Some(GroupKind::Dm | GroupKind::App) => {
        self.emit(Event::Error("Only a space or a group conversation can be left.".into()));
      },
      None => {},
    }
  }

  fn delete_conversation(&mut self, group: &GroupId) {
    match self.groups.get(group).map(|held| held.kind) {
      Some(GroupKind::Space) => self.remove_group(group),
      Some(_) => self.emit(Event::Error("Only a space can be deleted.".into())),
      None => {},
    }
  }

  /// Takes a conversation the user is no longer in off the list and publishes the list without it.
  fn remove_group(&mut self, group: &GroupId) {
    if self.groups.remove(group).is_some() {
      self.histories.remove(group);
      self.members.remove(group);
      self.read.remove(group);
      self.settings.remove(group);
      if self.open.as_ref() == Some(group) {
        self.open = None;
      }
      self.emit(Event::World(Arc::new(self.groups.values().cloned().collect())));
    }
  }

  /// Moves a conversation to one of the user's sections, named as the sidebar names it now, or back to the section of
  /// its kind. A meeting chat is never moved back, as in the engine.
  fn move_to_section(&mut self, group: &GroupId, section: Option<String>) {
    let meeting = self
      .groups
      .get(group)
      .is_some_and(|held| matches!(held.placement, Placement::Meeting));
    if meeting && section.is_none() {
      return;
    }
    let placement = match section {
      None => Placement::ByKind,
      Some(id) => {
        let Some(held) = self
          .sections
          .iter()
          .find(|held| matches!(&held.id, SectionId::Custom(known) if *known == id))
        else {
          return self.emit(Event::Error("That section is no longer there.".into()));
        };
        Placement::Custom { name: held.name.clone(), id }
      },
    };
    self.update_group(group, |group| group.placement = placement);
  }

  fn held(&self, group: &GroupId, message_id: &str) -> Option<Arc<Message>> {
    self.messages(group).iter().find(|message| message.id == message_id).cloned()
  }

  fn change_message(&mut self, group: &GroupId, message_id: &str, change: impl FnOnce(&mut Message)) {
    let Some(held) = self.held(group, message_id) else {
      return;
    };
    let mut message = (*held).clone();
    change(&mut message);
    if message != *held {
      self.upsert(&Arc::new(message), None);
    }
  }

  /// The user's message as it shows before the server answers. An empty `topic_id` starts a topic. `quote` is the
  /// message it carries and, for a forward, the name of the conversation it comes from.
  fn draft(
    &self,
    group: &GroupId,
    topic_id: Option<&str>,
    text: &str,
    quote: Option<(Arc<Message>, Option<String>)>,
  ) -> Message {
    let mut draft = data::message(group, "", topic_id.unwrap_or_default(), &self.me, now_micros(), text);
    draft.quote = quote.map(|(quoted, forwarded_from)| Quote {
      sender_name: quoted.sender_name.clone(),
      origin: forwarded_from.is_none().then(|| crate::model::QuoteOrigin {
        message_id: quoted.id.clone(),
        time: Some(quoted.time),
      }),
      text: quoted.text.clone(),
      forwarded_from,
    });
    draft.pending = true;
    draft
  }

  /// Shows `pending` at once, confirms it a moment later, and lets someone answer. Its text is the message as typed:
  /// the markers in it become formatting, as in the engine.
  fn send(&mut self, mut pending: Message, chips: &[Chip]) {
    let group = pending.group.clone();
    let local_id = format!("working%{}", self.next_serial());
    pending.id.clone_from(&local_id);
    let typed = crate::markup::parse(&pending.text, chips);
    pending.spans = crate::convert::pending_spans(&typed);
    pending.text = typed.text;
    self.upsert(&Arc::new(pending.clone()), None);

    let id = format!("{}-sent-{}", group.key(), self.next_serial());
    let mut sent = pending;
    if sent.topic_id.is_empty() {
      sent.topic_id.clone_from(&id);
    }
    sent.id = id;
    sent.pending = false;
    sent.attachments.iter_mut().for_each(uploaded);
    let (topic, in_thread, text) = (sent.topic_id.clone(), sent.reply, sent.text.clone());
    self.schedule(Duration::from_millis(350), Action::Confirm { local_id, message: sent });
    self.answer(&group, &topic, in_thread, &text, &typed.chips);
  }

  fn edit(&mut self, group: &GroupId, message_id: &str, text: &str, chips: &[Chip]) {
    self.change_message(group, message_id, |message| {
      let typed = crate::markup::reparse(&message.text, &message.spans, text, chips);
      message.spans = crate::convert::pending_spans(&typed);
      message.text = typed.text;
      message.edited = true;
      message.update_time = now_micros();
    });
  }

  fn delete(&mut self, group: &GroupId, message_id: &str) {
    let Some(list) = self.histories.get_mut(group) else {
      return;
    };
    let Some(index) = list.iter().position(|message| message.id == message_id) else {
      return;
    };
    list.remove(index);
    if let Some(window) = self.windows.get_mut(group)
      && let Some(end) = window.end.as_mut()
      && index < *end
    {
      *end -= 1;
    }
    self.emit(Event::MessageDeleted {
      group: group.clone(),
      id: message_id.into(),
    });
  }

  // ---- The other people ----

  /// Someone answers what the user sent: the app answers its commands, a DM's person replies (in the thread when
  /// the user wrote in one), and a person mentioned in a space replies in the thread.
  fn answer(&mut self, group: &GroupId, topic: &str, in_thread: bool, text: &str, chips: &[Chip]) {
    let command = chips.iter().find_map(|chip| match &chip.kind {
      ChipKind::Command { name, .. } => Some(name.clone()),
      _ => None,
    });
    let kind = self.groups.get(group).map(|group| group.kind);
    if let Some(name) = command.or_else(|| (kind == Some(GroupKind::App)).then(|| text.trim().to_string())) {
      return self.bot_reply(group, &name);
    }
    let mentioned = chips.iter().find_map(|chip| match &chip.kind {
      ChipKind::Mention { user_id, bot: false } => Some(user_id.clone()),
      _ => None,
    });
    let members = self.members.get(group).cloned().unwrap_or_default();
    let everyone = chips.iter().any(|chip| chip.kind == ChipKind::MentionAll);
    let (who, thread) = match kind {
      Some(GroupKind::Dm | GroupKind::GroupDm) => (mentioned.or_else(|| members.first().cloned()), in_thread),
      Some(GroupKind::Space) => (mentioned.or_else(|| everyone.then(|| members.first().cloned()).flatten()), true),
      _ => (None, false),
    };
    let Some(who) = who.filter(|id| id != ME) else {
      return;
    };
    let reply = canned(self.next_serial());
    let id = format!("{}-reply-{}", group.key(), self.next_serial());
    let topic = if thread {
      topic.to_string()
    } else {
      id.clone()
    };
    let message = data::message(group, &id, &topic, &self.user(&who), 0, reply);
    self.typed(group, &who, message, Duration::from_millis(900));
  }

  /// `message` arrives after its sender types for a moment.
  fn typed(&mut self, group: &GroupId, who: &str, message: Message, after: Duration) {
    let typing = |typing| Action::Typing {
      group: group.clone(),
      user: who.into(),
      typing,
    };
    self.schedule(after, Action::Read { group: group.clone(), user: who.into() });
    self.schedule(after, typing(true));
    self.schedule(after + Duration::from_millis(2400), typing(false));
    self.schedule(after + Duration::from_millis(2450), Action::Arrive(message));
  }

  /// `user` has read everything in `group` up to now. The receipts follow when that moved them on.
  fn catch_up(&mut self, group: &GroupId, user: &str) {
    let newest = self
      .messages(group)
      .iter()
      .filter(|message| !message.pending)
      .map(|message| message.time)
      .max();
    let Some(newest) = newest else {
      return;
    };
    let read_to = self.read.entry(group.clone()).or_default().entry(user.to_string()).or_insert(0);
    if *read_to < newest {
      *read_to = newest;
      self.emit_receipts(group);
    }
  }

  fn bot_reply(&mut self, group: &GroupId, command: &str) {
    let bot = self.user(BUILD_BOT);
    let id = format!("{}-bot-{}", group.key(), self.next_serial());
    let mut message = data::message(group, &id, &id, &bot, 0, "");
    match command.split_whitespace().next().unwrap_or_default() {
      "/status" => message.cards = vec![data::status_card(&format!("{id}-card"))],
      "/deploy" => message.cards = vec![data::deploy_card(&format!("{id}-card"), "1843", true, "")],
      _ => "I answer /status, /deploy, and /help.".clone_into(&mut message.text),
    }
    self.schedule(Duration::from_millis(1200), Action::Arrive(message));
  }

  fn click_card(&mut self, group: &GroupId, message_id: &str, card_id: &str, action: &CardAction) {
    let build = action
      .parameters
      .iter()
      .find_map(|(key, value)| (key == "build").then(|| value.clone()))
      .unwrap_or_default();
    let approved = action.method == APPROVE;
    if !approved && action.method != CANCEL {
      return;
    }
    let outcome = if approved {
      format!("Approved by {}. Deploying…", self.me.name)
    } else {
      format!("Canceled by {}.", self.me.name)
    };
    self.change_message(group, message_id, |message| {
      for card in message.cards.iter_mut().filter(|card| card.id == card_id) {
        *card = data::deploy_card(card_id, &build, false, &outcome);
      }
    });
    if approved {
      let bot = self.user(BUILD_BOT);
      let id = format!("{}-bot-{}", group.key(), self.next_serial());
      let live = data::message(group, &id, &id, &bot, 0, &format!("Build {build} is live in production."));
      self.schedule(Duration::from_secs(4), Action::Arrive(live));
    }
  }

  /// One unprompted message from the rotation, then the next one scheduled.
  fn ambient(&mut self) {
    const LINES: [(&str, &str, &str); 5] = [
      (
        "demo-jordan-dm",
        "demo-jordan",
        "Also, the customer asked if we can demo on Friday.",
      ),
      ("demo-launch", "demo-mei", "Staging is updated with the final copy."),
      ("demo-trio", "demo-riley", "Adapters: USB-C to HDMI, right?"),
      (
        "demo-priya-dm",
        "demo-priya",
        "Quick question about option B when you have a minute.",
      ),
      ("demo-launch", "demo-sam", "Support macros are reviewed and live ✅"),
    ];
    let (group, who, text) = LINES.get(self.ambient % LINES.len()).copied().unwrap_or(LINES[0]);
    self.ambient += 1;
    if let Some(group) = self
      .groups
      .keys()
      .find(|id| matches!(id, GroupId::Dm(id) | GroupId::Space(id) if id == group))
      .cloned()
    {
      let id = format!("{}-ambient-{}", group.key(), self.next_serial());
      let message = data::message(&group, &id, &id, &self.user(who), 0, text);
      self.typed(&group, who, message, Duration::ZERO);
    }
    self.schedule(AMBIENT_EVERY, Action::Ambient);
  }

  // ---- Lookups ----

  fn load_members(&self, group: GroupId) {
    let mut users: Vec<User> = self
      .members
      .get(&group)
      .into_iter()
      .flatten()
      .filter_map(|id| self.users.get(id).cloned())
      .collect();
    users.sort_by_key(|user| user.name.to_lowercase());
    self.emit(Event::Members { group, users: Arc::new(users) });
  }

  /// Who reacted, made up from the conversation's members (`reactor_ids`).
  fn load_reactors(&self, group: GroupId, message_id: String, emoji: String) {
    let reaction = self
      .held(&group, &message_id)
      .and_then(|message| message.reactions.iter().find(|reaction| reaction.emoji == emoji).cloned());
    let members = self.members.get(&group).map_or(&[][..], Vec::as_slice);
    let users = reaction
      .map_or_else(Vec::new, |reaction| {
        reactor_ids(members, &reaction, &format!("{message_id}{emoji}"))
      })
      .iter()
      .filter_map(|id| {
        if id == ME {
          Some(self.me.clone())
        } else {
          self.users.get(id).cloned()
        }
      })
      .collect();
    self.emit(Event::Reactors {
      group,
      message_id,
      emoji,
      users: Some(Arc::new(users)),
    });
  }

  fn hit(message: &Message) -> SearchHit {
    SearchHit {
      group: message.group.clone(),
      message_id: message.id.clone(),
      topic_id: message.topic_id.clone(),
      sender_id: message.sender_id.clone(),
      sender_name: message.sender_name.clone(),
      sender_avatar: message.sender_avatar.clone(),
      text: message.text.clone(),
      time: message.time,
    }
  }

  /// Every held message that passes `keep`, newest first.
  fn hits(&self, keep: impl Fn(&Message) -> bool) -> Vec<SearchHit> {
    let mut hits: Vec<SearchHit> = self
      .histories
      .values()
      .flatten()
      .filter(|message| !message.pending && keep(message))
      .map(|message| Self::hit(message))
      .collect();
    hits.sort_by_key(|hit| std::cmp::Reverse(hit.time));
    hits
  }

  /// Every held message with the words, in one conversation or in all of them.
  fn search(&self, query: String, group: Option<GroupId>) {
    let needle = query.to_lowercase();
    let mut hits = self.hits(|message| {
      !message.system
        && group.as_ref().is_none_or(|only| message.group == *only)
        && message.text.to_lowercase().contains(&needle)
    });
    hits.truncate(SEARCH_LIMIT);
    self.emit(Event::SearchResults { query, group, hits: Arc::new(hits) });
  }

  fn shortcut(&self, shortcut: Shortcut, appended: bool) {
    let hits = if appended {
      Vec::new()
    } else {
      match shortcut {
        Shortcut::Starred => self.hits(|message| message.starred),
        Shortcut::Mentions => self.hits(|message| message.sender_id != ME && message.mentions(ME)),
      }
    };
    self.emit(Event::Shortcut {
      shortcut,
      hits: Arc::new(hits),
      appended,
      cursor: None,
    });
  }

  fn create_chat(&mut self, user_ids: Vec<String>) {
    let mut ids: Vec<String> = user_ids
      .into_iter()
      .filter(|id| id != ME && self.users.contains_key(id))
      .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
      return self.emit(Event::ChatFailed("Pick at least one person.".into()));
    }
    let kind = if ids.len() == 1 {
      GroupKind::Dm
    } else {
      GroupKind::GroupDm
    };
    let existing = self.groups.values().find(|group| {
      let mut members = group.member_ids.clone();
      members.sort();
      group.kind == kind && members == ids
    });
    if let Some(group) = existing {
      return self.emit(Event::OpenChat(group.id.clone()));
    }
    let names: Vec<User> = ids.iter().map(|id| self.user(id)).collect();
    let name = match names.as_slice() {
      [one] => one.name.clone(),
      many => many.iter().map(|user| user.first_name.as_str()).collect::<Vec<_>>().join(", "),
    };
    let id = GroupId::Dm(format!("demo-new-{}", self.next_serial()));
    let group = Group {
      id: id.clone(),
      kind,
      name,
      avatar_url: None,
      emoji: None,
      member_ids: ids.clone(),
      member_avatars: Vec::new(),
      sort_time: now_micros(),
      last_read_time: now_micros(),
      unread: false,
      mentioned: false,
      pinned: false,
      muted: false,
      notify: Notify::All,
      snippet: None,
      placement: Placement::ByKind,
      hidden: false,
      blocked: false,
      can_delete: false,
      threads: true,
    };
    self.emit(Event::ChatStarting(Group { id: GroupId::starting(), ..group.clone() }));
    self.groups.insert(id.clone(), group.clone());
    self.members.insert(id.clone(), ids);
    self.histories.insert(id.clone(), Vec::new());
    self.emit(Event::GroupUpsert(group));
    self.emit(Event::OpenChat(id));
  }
}

fn mcp_status(config: Option<&McpConfig>) -> McpStatus {
  match config {
    Some(config) if config.chat || config.mail || config.calendar || config.meet => {
      McpStatus::Failed("Agents are off in demo mode".into())
    },
    _ => McpStatus::Off,
  }
}

/// The ids behind a reaction in the demo: the demo user first exactly when it is `mine`, then members other than the
/// demo user up to `count` in all (fewer when the conversation has fewer), starting at a place `seed` picks, so the
/// same reaction always lists the same people.
fn reactor_ids(members: &[String], reaction: &Reaction, seed: &str) -> Vec<String> {
  let others: Vec<&String> = members.iter().filter(|id| *id != ME).collect();
  let start = seed
    .bytes()
    .fold(0_usize, |hash, byte| hash.wrapping_mul(31).wrapping_add(usize::from(byte)))
    .checked_rem(others.len())
    .unwrap_or(0);
  let wanted = usize::try_from(reaction.count).unwrap_or(usize::MAX);
  let mut ids: Vec<String> = Vec::new();
  if reaction.mine && wanted > 0 {
    ids.push(ME.to_string());
  }
  let rest = wanted.saturating_sub(ids.len()).min(others.len());
  ids.extend(others.iter().cycle().skip(start).take(rest).map(|id| (*id).clone()));
  ids
}

/// The signed-in user's reaction toggled on a message.
fn react(reactions: &mut Vec<Reaction>, emoji: &str, add: bool) {
  match (reactions.iter().position(|reaction| reaction.emoji == emoji), add) {
    (Some(index), true) => {
      if let Some(reaction) = reactions.get_mut(index).filter(|reaction| !reaction.mine) {
        reaction.count += 1;
        reaction.mine = true;
      }
    },
    (None, true) => reactions.push(Reaction {
      emoji: emoji.into(),
      count: 1,
      mine: true,
    }),
    (Some(index), false) => {
      if let Some(reaction) = reactions.get_mut(index).filter(|reaction| reaction.mine) {
        reaction.count = reaction.count.saturating_sub(1);
        reaction.mine = false;
      }
      reactions.retain(|reaction| reaction.count > 0);
    },
    (None, false) => {},
  }
}

/// A reply someone sends back, in rotation.
fn canned(serial: usize) -> &'static str {
  const REPLIES: [&str; 6] = [
    "Sounds good, thanks!",
    "On it 👍",
    "Can we talk about this after standup?",
    "Good call. I'll update the doc.",
    "Agreed. Let's ship it.",
    "Looking now, give me five minutes.",
  ];
  REPLIES.get(serial % REPLIES.len()).copied().unwrap_or("👍")
}

/// How a local file shows until it is "uploaded".
fn local_attachment(path: &Path) -> Attachment {
  Attachment {
    kind: AttachmentKind::File,
    name: path.file_name().map_or_default(|name| name.to_string_lossy().into_owned()),
    mime: mime_guess::from_path(path).first_or_octet_stream().essence_str().to_string(),
    url: format!("file://{}", path.display()),
    thumb_url: None,
    width: None,
    height: None,
  }
}

/// An attached local file after upload: it opens from the disk through `fetch_bytes`, and an image shows inline.
fn uploaded(attachment: &mut Attachment) {
  if attachment.mime.starts_with("image/") {
    attachment.kind = AttachmentKind::Image;
  }
  if let Some(path) = attachment.url.strip_prefix("file://") {
    attachment.url = format!("demo:upload/{path}");
  }
  if attachment.kind == AttachmentKind::Image {
    attachment.thumb_url = Some(attachment.url.clone());
  }
}

#[cfg(test)]
mod tests;
