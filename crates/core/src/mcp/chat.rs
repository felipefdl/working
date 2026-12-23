//! The chat tools: Google Chat, with tools shaped so a model does not have to think: few of them, one per thing a
//! person would ask for; a conversation is named the way a person names it (the tool finds it); answers are plain
//! text with names, local times and the exact value to pass to the next call; and a mistake is answered with what to
//! do instead.
#![allow(
  clippy::too_many_lines,
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  clippy::cast_sign_loss,
  clippy::option_if_let_else,
  clippy::needless_pass_by_value,
  clippy::string_slice,
  clippy::indexing_slicing,
  clippy::or_fun_call,
  reason = "tool schemas are verbose JSON and answers slice text on char boundaries"
)]

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::task::JoinSet;

use super::shared::{
  MAX_ANSWER, answer, clip, cursor, keep_end, local, loose_count, loose_flag, loose_text, now_line, parse, read_only,
  stamp, writes,
};
use crate::engine::{Carried, Engine, Page};
use crate::fuzzy::Fuzzy;
use crate::model::{AttachmentKind, Chip, ChipKind, Group, GroupId, GroupKind, Message, Micros, Notify, User};

/// The chat part of the server's instructions: how to name conversations and that reads do not mark messages read.
pub(super) const INSTRUCTIONS: &str = "Google Chat: catch up with inbox. To answer someone the user did not name, \
start with recent_activity. Find a chat with find_conversations, read it with read_conversation, and find a word or \
topic across every chat with search_messages. Wherever a `conversation` is asked for, a name (\"Jordan Park\"), \
part of one, or an id (dm/…, space/…) works. Reading changes nothing: messages stay unread. Each message \
read_conversation shows ends with its #id, which the tools that act on one message take.";

/// Every chat tool `call` runs, `send_message` included (it refuses while sending is off).
const TOOLS: [&str; 6] = [
  "inbox",
  "recent_activity",
  "find_conversations",
  "read_conversation",
  "search_messages",
  "send_message",
];

/// `call` runs a tool of this name.
pub(super) fn owns(name: &str) -> bool {
  TOOLS.contains(&name) || super::chat_messages::owns(name)
}

const MINUTE: Micros = 60_000_000;
/// How far back `recent_activity` looks.
const RECENT: Micros = 24 * 60 * MINUTE;
/// A space counts the people who wrote this recently as talking.
const TALKING: Micros = 2 * 60 * MINUTE;
/// Conversations `recent_activity` loads, most recently active first.
const SCANNED: usize = 25;
/// Messages `recent_activity` shows of each conversation or thread.
const SHOWN_EACH: usize = 6;
/// One-line spaces `recent_activity` lists at most.
const STAMPS: usize = 8;

/// Conversations read with `read_conversation` since the last send, and the messages its reads showed.
/// `send_message` writes only to one of those conversations, so the model has the conversation in front of it when it
/// writes the message; the tools that act on one message find it among those shown when the engine does not hold it.
#[derive(Default)]
pub(super) struct Reads {
  groups: Mutex<HashSet<GroupId>>,
  /// The messages shown, per conversation, the conversation read last at the end.
  seen: Mutex<Vec<(GroupId, Shown)>>,
}

/// The messages reads of one conversation showed, by id.
type Shown = HashMap<String, Arc<Message>>;

/// Conversations whose shown messages `Reads` keeps.
const SEEN_GROUPS: usize = 16;
/// Messages `Reads` keeps of one conversation; past it the older ones go.
const SEEN_EACH: usize = 2000;

impl Reads {
  fn mark(&self, group: &GroupId) {
    self.groups.lock().unwrap_or_else(PoisonError::into_inner).insert(group.clone());
  }

  pub(super) fn has(&self, group: &GroupId) -> bool {
    self.groups.lock().unwrap_or_else(PoisonError::into_inner).contains(group)
  }

  pub(super) fn clear(&self) {
    self.groups.lock().unwrap_or_else(PoisonError::into_inner).clear();
  }

  /// Keeps the messages a read of `group` showed. One still being sent has no id yet and is left out.
  fn saw<'a>(&self, group: &GroupId, messages: impl IntoIterator<Item = &'a Arc<Message>>) {
    let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
    let mut held = match seen.iter().position(|(id, _)| id == group) {
      Some(index) => seen.remove(index).1,
      None => HashMap::new(),
    };
    if held.len() > SEEN_EACH {
      held.clear();
    }
    let shown = messages.into_iter().filter(|message| !message.pending);
    held.extend(shown.map(|message| (message.id.clone(), Arc::clone(message))));
    seen.push((group.clone(), held));
    if seen.len() > SEEN_GROUPS {
      seen.remove(0);
    }
  }

  /// A message of `group` a read showed: by its id, else the first message of the thread of that id.
  pub(super) fn seen(&self, group: &GroupId, reference: &str) -> Option<Arc<Message>> {
    let find = |held: &Shown| {
      held
        .get(reference)
        .or_else(|| held.values().find(|message| !message.reply && message.topic() == reference))
        .cloned()
    };
    let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
    let found = seen.iter().find(|(id, _)| id == group).and_then(|(_, held)| find(held));
    drop(seen);
    found
  }

  /// Drops a message that changed since a read showed it: acting on it again needs a new read.
  pub(super) fn forget(&self, group: &GroupId, id: &str) {
    let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, held)) = seen.iter_mut().find(|(seen, _)| seen == group) {
      held.remove(id);
    }
  }
}

/// The message of `group` that `reference` (a message id, or a thread's) names: as the engine holds it, which is
/// current, else as a read showed it.
pub(super) fn find_message(engine: &Engine, reads: &Reads, group: &GroupId, reference: &str) -> Option<Arc<Message>> {
  engine.message(group, reference).or_else(|| reads.seen(group, reference))
}

/// Tool descriptors. `send_message` is included only when `allow_send` is true.
pub(super) fn list(allow_send: bool) -> Vec<Value> {
  let read_only = read_only();
  let mut tools = vec![
    json!({
      "name": "inbox",
      "title": "Unread chats",
      "description": "Catch up on Google Chat: the unread conversations, newest first, each with its unread \
    messages. Call this first when asked what is new, what was missed, or whether someone wrote. Conversations \
    the user muted or set to mentions-only are counted but left out, unless include_quiet is true. To read more \
    of one conversation, call read_conversation with its id.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "limit": { "type": "integer", "description": "Most conversations to show. Default 10, at most 25." },
          "messages_each": { "type": "integer", "description": "Most messages to show per conversation. Default 5, at most 20." },
          "include_quiet": { "type": "boolean", "description": "Also show unread conversations that are muted or notify for mentions only. Default false." }
        },
        "additionalProperties": false
      },
      "annotations": read_only,
    }),
    json!({
      "name": "recent_activity",
      "title": "Where the user is active",
      "description": "Where the user is active in Google Chat in the last 24 hours: every conversation waiting on \
    a reply from them (a direct message or group chat whose last message is someone else's, or a mention in a space \
    they have not answered), then the ones they recently wrote or reacted in, each with its last few messages and \
    the id and thread send_message takes. Busy spaces that do not involve the user are one line each, without \
    messages. Call this first when the user says to reply, answer, or tell someone without naming the conversation \
    (\"answer back with that\", \"send them the numbers\", \"tell them yes\"), and act as if you were in the chat with \
    them: send to the conversation whose question the request answers, not the newest one, without asking. Ask only \
    when the request fits more than one conversation. Then read that conversation with read_conversation and write \
    the reply to fit it. Write the message in the language and tone that conversation already has with that person, \
    whatever language the user wrote to you in, and pick up where it left off, the way a person in the middle of \
    that chat would. Keep the user's meaning and add nothing they did not say: never add facts, numbers, or \
    promises the user did not give.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "limit": { "type": "integer", "description": "Most conversations and threads to show in full. Default 10, at most 25." }
        },
        "additionalProperties": false
      },
      "annotations": read_only,
    }),
    json!({
      "name": "find_conversations",
      "title": "Find chats",
      "description": "Find conversations (direct messages, group chats, spaces, apps) by name and get their \
    ids. The query is fuzzy: part of a name, the first letters of its words, or a person's email all work \
    (\"jor park\", \"prod team\"). Without a query it lists the most recently active conversations. Use it to \
    learn who and what exists. To read messages call read_conversation, which takes a name directly.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "query": { "type": "string", "description": "Name, part of a name, or email. Leave out to list the most recent conversations." },
          "kind": { "type": "string", "enum": ["any", "dm", "group", "space", "app"], "description": "dm: one person. group: unnamed chat of several people. space: named space. app: a bot. Default any." },
          "unread_only": { "type": "boolean", "description": "Only conversations with unread messages. Default false." },
          "limit": { "type": "integer", "description": "Most conversations to list. Default 15, at most 50." }
        },
        "additionalProperties": false
      },
      "annotations": read_only,
    }),
    json!({
      "name": "read_conversation",
      "title": "Read a chat",
      "description": "Read the messages of one conversation, oldest first, ending at the latest message. \
    Replies in a thread are indented under the message they answer. Each message ends with its #id, which the tools \
    that act on one message take; a top-level message's #id is also its thread (what send_message takes as \
    `thread`). Reactions show as {👍2 ❤️1}, with \"incl. you\" on the user's own. To go further back, pass the \
    `before` value given at the end of the previous answer. To see what surrounds a search result, pass its `around` \
    value. A thread preview can omit replies. Pass its `thread` to read the whole thread. To find a word or topic, \
    call search_messages instead of paging back.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": "The conversation's id (dm/… or space/…) or name. Part of a name works when it points at one conversation." },
          "limit": { "type": "integer", "description": "About how many messages. Default 30, at most 100." },
          "before": { "type": "string", "description": "Read the messages before this point: the value a previous answer gave, or a local date or time such as 2026-11-01 or 2026-11-01T14:30." },
          "around": { "type": "string", "description": "Read the messages around this point: the value a search_messages result gave." },
          "thread": { "type": "string", "description": "Read the whole thread: the #id of its top-level message or a reply, or the thread recent_activity gives. Read the thread you are about to answer." }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": read_only,
    }),
    json!({
      "name": "search_messages",
      "title": "Search messages",
      "description": "Search the text of messages in every conversation, however old. It matches whole \
    words, like the search box of Google Chat: two or three distinctive words work best. Each result says who \
    wrote it, where and when, and gives the read_conversation call that shows the messages around it. To find a \
    conversation by its name, call find_conversations instead.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "query": { "type": "string", "description": "Words to look for." },
          "conversation": { "type": "string", "description": "Only results from this conversation: its id or name." },
          "from": { "type": "string", "description": "Only messages written by this person: a name or part of one, or \"me\"." },
          "limit": { "type": "integer", "description": "Most results. Default 10, at most 20." }
        },
        "required": ["query"],
        "additionalProperties": false
      },
      "annotations": read_only,
    }),
  ];
  if allow_send {
    tools.push(json!({
      "name": "send_message",
      "title": "Send a message",
      "description": "Send a message as the user to one conversation, with text, files from this computer, or both. \
It is posted for real and the people there see it at once: send only what the user asked for. `conversation` \
has to be an id or a full name; with anything less nothing is sent and the matching conversations are listed. \
With `thread` the message is a reply inside that thread; without it, it goes to the main conversation. \
With `quote` it quotes one message of the conversation in a reply, as \"Quote in reply\" does; to send a message \
to another conversation, call forward_message. \
Read the conversation with read_conversation first: a send to a conversation not read since the last send is refused.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": "The conversation's id (dm/… or space/…) or its full name." },
          "text": { "type": "string", "description": "The message. Google Chat formatting works: *bold*, _italic_, `code`, and three backticks on the lines around a code block. To mention a member, write @ and their full name as read_conversation shows it (@Jordan Park); in a space or a group chat, @all mentions everyone there." },
          "files": { "type": "array", "items": { "type": "string" }, "description": "Files to attach: absolute paths on this computer (~ works), such as ~/Documents/report.pdf." },
          "thread": { "type": "string", "description": "Reply in a thread: the #id of its top-level message, or of any message in it, in read_conversation." },
          "quote": { "type": "string", "description": "Quote a message of this conversation in the reply: its #id in read_conversation." }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }));
  }
  tools.extend(super::chat_messages::list(allow_send));
  tools
}

/// The answer of a chat write tool while sending is off.
pub(super) const SENDING_OFF: &str =
  "Sending is turned off. The user can allow it in Working: Settings, Agents, \"Let agents send messages\".";

/// Runs a tool. `None` when there is no tool of that name.
pub(super) async fn call(
  engine: &Arc<Engine>,
  reads: &Reads,
  allow_send: bool,
  name: &str,
  arguments: Value,
) -> Option<Value> {
  let outcome = match name {
    "inbox" => inbox(engine, arguments).await,
    "recent_activity" => recent_activity(engine, arguments).await,
    "find_conversations" => find_conversations(engine, arguments),
    "read_conversation" => read_conversation(engine, reads, arguments).await,
    "search_messages" => search_messages(engine, arguments).await,
    "send_message" if allow_send => send_message(engine, reads, arguments).await,
    "send_message" => Err(SENDING_OFF.into()),
    _ => {
      return super::chat_messages::call(engine, reads, allow_send, name, arguments)
        .await
        .map(answer);
    },
  };
  Some(answer(outcome))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InboxArgs {
  #[serde(default, deserialize_with = "loose_count")]
  limit: Option<usize>,
  #[serde(default, deserialize_with = "loose_count")]
  messages_each: Option<usize>,
  #[serde(default, deserialize_with = "loose_flag")]
  include_quiet: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityArgs {
  #[serde(default, deserialize_with = "loose_count")]
  limit: Option<usize>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
  #[default]
  Any,
  Dm,
  Group,
  Space,
  App,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FindArgs {
  #[serde(default, deserialize_with = "loose_text")]
  query: Option<String>,
  #[serde(default)]
  kind: Option<Kind>,
  #[serde(default, deserialize_with = "loose_flag")]
  unread_only: bool,
  #[serde(default, deserialize_with = "loose_count")]
  limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
  conversation: String,
  #[serde(default, deserialize_with = "loose_count")]
  limit: Option<usize>,
  #[serde(default, deserialize_with = "loose_text")]
  before: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  around: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  thread: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
  query: String,
  #[serde(default, deserialize_with = "loose_text")]
  conversation: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  from: Option<String>,
  #[serde(default, deserialize_with = "loose_count")]
  limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendArgs {
  conversation: String,
  #[serde(default)]
  text: String,
  #[serde(default)]
  files: Vec<String>,
  #[serde(default, deserialize_with = "loose_text")]
  thread: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  quote: Option<String>,
}

// ---- Words for things ----

fn id_text(id: &GroupId) -> String {
  match id {
    GroupId::Dm(id) => format!("dm/{id}"),
    GroupId::Space(id) => format!("space/{id}"),
  }
}

fn parse_id(text: &str) -> Option<GroupId> {
  match text.split_once(['/', '_'])? {
    ("dm", id) => Some(GroupId::Dm(id.to_string())),
    ("space", id) => Some(GroupId::Space(id.to_string())),
    _ => None,
  }
}

const fn kind_text(kind: GroupKind) -> &'static str {
  match kind {
    GroupKind::Dm => "direct message",
    GroupKind::App => "app",
    GroupKind::GroupDm => "group chat",
    GroupKind::Space => "space",
  }
}

fn name(group: &Group) -> Cow<'_, str> {
  group.name_source.label("en").map_or(Cow::Borrowed(&group.name), Cow::Owned)
}

fn body<'a>(text: &'a str, notice: Option<&crate::model::ChatNotice>) -> Cow<'a, str> {
  notice.map_or(Cow::Borrowed(text), |notice| Cow::Owned(notice.text("en")))
}

pub(super) fn button_label(button: &crate::model::CardButton) -> &str {
  if button.label.is_empty() {
    "Open"
  } else {
    &button.label
  }
}

/// A conversation as answers name it: `Jordan Park (direct message, dm/abc)`.
pub(super) fn label(group: &Group) -> String {
  format!("{} ({}, {})", name(group), kind_text(group.kind), id_text(&group.id))
}

pub(super) fn offline(error: anyhow::Error) -> String {
  format!("Google Chat did not answer: {error:#}. Try again in a moment.")
}

/// Every conversation, most recently active first, with the text it is found by.
pub(super) fn directory(engine: &Engine) -> Vec<(Group, String)> {
  let mut all = engine.directory();
  all.sort_by_key(|(group, _)| Reverse(group.sort_time));
  all
}

/// Finds the conversation a model means by an id, a name, or part of a name. A match is taken only when it
/// stands alone (among equally good ones, a one-to-one chat with a person wins); otherwise the answer lists
/// what matched. `exact` takes ids and full names only, for anything that writes.
pub(super) fn resolve(directory: &[(Group, String)], reference: &str, exact: bool) -> Result<Group, String> {
  let reference = reference.trim();
  if reference.is_empty() {
    return Err("`conversation` is empty. Pass the name or id of a conversation.".into());
  }
  let by_id = parse_id(reference).and_then(|id| directory.iter().find(|(group, _)| group.id == id));
  if let Some((group, _)) = by_id {
    return Ok(group.clone());
  }
  let lower = reference.to_lowercase();
  let named: Vec<&Group> = directory
    .iter()
    .map(|(group, _)| group)
    .filter(|group| name(group).to_lowercase() == lower)
    .collect();
  let candidates = match named.as_slice() {
    [one] => return Ok((*one).clone()),
    [] => {
      let hits = Fuzzy::new(reference).rank(directory.iter(), |(_, text)| text.as_str());
      let best = hits.first().map(|(score, _)| *score);
      let top: Vec<&Group> = hits
        .iter()
        .take_while(|(score, _)| Some(*score) == best)
        .map(|(_, entry)| &entry.0)
        .collect();
      let people: Vec<&Group> = top.iter().copied().filter(|group| group.kind == GroupKind::Dm).collect();
      match (top.as_slice(), people.as_slice()) {
        _ if exact => {},
        ([one], _) | (_, [one]) => return Ok((*one).clone()),
        _ => {},
      }
      hits.into_iter().map(|(_, entry)| &entry.0).collect()
    },
    _ => named,
  };
  if candidates.is_empty() {
    return Err(format!(
      "No conversation matches \"{reference}\". Call find_conversations to see what exists."
    ));
  }
  let mut answer =
    format!("\"{reference}\" does not name one conversation. Call again with one of these ids as `conversation`:");
  for group in candidates.iter().take(8) {
    let _ = write!(answer, "\n- {}", label(group));
  }
  Err(answer)
}

/// One message as a line: who, what, and what hangs on it.
fn line(message: &Message, me: &str) -> String {
  let who = match () {
    () if message.system => "*",
    () if message.sender_id == me => "You",
    () if message.sender_name.is_empty() => "Someone",
    () => &message.sender_name,
  };
  let mut out = format!("[{}] {who}:", local(message.time).strftime("%H:%M"));
  if let Some(quote) = &message.quote {
    let what = match &quote.forwarded_from {
      Some(source) => format!("forwarded from {source}, "),
      None => "quoting ".into(),
    };
    let _ = write!(out, " ({what}{}: \"{}\")", quote.sender_name, clip(&quote.text, 80));
  }
  let body = body(&message.text, message.notice.as_deref());
  let text = body.trim();
  if !text.is_empty() {
    let shown: String = text.chars().take(2000).collect();
    let _ = write!(out, " {}", shown.replace('\n', "\n      "));
    if shown.len() < text.len() {
      out.push_str("… (cut)");
    }
  }
  for attachment in &message.attachments {
    let kind = match attachment.kind {
      AttachmentKind::Image => "image",
      AttachmentKind::Video => "video",
      AttachmentKind::File => "file",
      AttachmentKind::Drive => "Drive file",
      AttachmentKind::Meet => "Google Meet",
      AttachmentKind::LinkPreview => "link",
    };
    // What only opens with the session is named; what anyone signed in can open carries its link.
    match attachment.kind {
      AttachmentKind::Image | AttachmentKind::Video | AttachmentKind::File => {
        let _ = write!(out, " [{kind}: {}]", attachment.name);
      },
      _ => {
        let _ = write!(out, " [{kind}: {} {}]", attachment.name, attachment.url);
      },
    }
  }
  for card in &message.cards {
    let mut parts: Vec<String> = vec![card.title.clone(), card.subtitle.clone()];
    for section in &card.sections {
      parts.push(section.header.clone());
      parts.extend(section.lines.iter().map(|line| {
        if line.label.is_empty() {
          line.text.clone()
        } else {
          format!("{}: {}", line.label, line.text)
        }
      }));
      parts.extend(section.buttons.iter().map(|button| match &button.url {
        Some(url) => format!("{}: {url}", button_label(button)),
        None => format!("[{}]", button_label(button)),
      }));
    }
    parts.retain(|part| !part.trim().is_empty());
    let _ = write!(out, " [card: {}]", clip(&parts.join(" | "), 400));
  }
  if message.edited {
    out.push_str(" (edited)");
  }
  if message.starred {
    out.push_str(" (starred)");
  }
  if !message.reactions.is_empty() {
    let reactions: Vec<String> = message
      .reactions
      .iter()
      .map(|reaction| {
        let mine = if reaction.mine { " incl. you" } else { "" };
        format!("{}{}{mine}", reaction.emoji, reaction.count)
      })
      .collect();
    let _ = write!(out, " {{{}}}", reactions.join(", "));
  }
  // A top-level message is named by its thread, which also names the message itself to the message tools.
  if !message.pending {
    let id = if message.is_thread_reply() {
      &message.id
    } else {
      message.topic()
    };
    let _ = write!(out, " #{id}");
  }
  out
}

fn transcript<'a>(messages: impl IntoIterator<Item = &'a Arc<Message>>, me: &str) -> String {
  let mut out = String::new();
  write_transcript(&mut out, messages, me, None, None);
  out
}

/// Messages as text, oldest first, under a line for each day. `focus` gets `>>` in front. A conversation page
/// records where each message ends so it can remember only the ones that fit in the answer.
fn write_transcript<'a>(
  out: &mut String,
  messages: impl IntoIterator<Item = &'a Arc<Message>>,
  me: &str,
  focus: Option<&str>,
  mut shown: Option<&mut Vec<(usize, &'a Arc<Message>)>>,
) {
  let mut day = None;
  for message in messages {
    let date = local(message.time).date();
    if day != Some(date) {
      day = Some(date);
      let _ = writeln!(out, "-- {} --", date.strftime("%a %Y-%m-%d"));
    }
    if focus == Some(message.id.as_str()) {
      out.push_str(">> ");
    }
    if message.is_thread_reply() {
      out.push_str("    ↳ ");
    }
    out.push_str(&line(message, me));
    out.push('\n');
    if let Some(shown) = &mut shown {
      shown.push((out.len(), message));
    }
    if message.missing_replies() > 0 {
      let _ = writeln!(
        out,
        "    Thread preview: replies omitted. For the whole thread, call read_conversation with thread=\"{}\".",
        message.topic()
      );
    }
  }
}

type Topic = (Micros, Vec<Arc<Message>>);

fn held(topics: &[Topic]) -> usize {
  topics.iter().map(|(_, messages)| messages.len()).sum()
}

/// Keeps the newest topics that hold `limit` messages; a topic is never split. True when some were dropped.
fn keep_newest(topics: &mut Vec<Topic>, limit: usize) -> bool {
  let mut messages = 0;
  let mut kept = 0;
  for (_, topic) in topics.iter().rev() {
    if messages >= limit {
      break;
    }
    messages += topic.len();
    kept += 1;
  }
  let dropped = topics.len() - kept;
  topics.drain(..dropped);
  dropped > 0
}

/// The same from the other end: keeps the oldest topics that hold `limit` messages.
fn keep_oldest(topics: &mut Vec<Topic>, limit: usize) -> bool {
  let mut messages = 0;
  let mut kept = 0;
  for (_, topic) in topics.iter() {
    if messages >= limit {
      break;
    }
    messages += topic.len();
    kept += 1;
  }
  let dropped = topics.len() > kept;
  topics.truncate(kept);
  dropped
}

// ---- Tools ----

async fn inbox(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: InboxArgs = parse(arguments)?;
  let limit = args.limit.unwrap_or(10).clamp(1, 25);
  let each = args.messages_each.unwrap_or(5).clamp(1, 20);
  let me = engine.me().map_or_default(|me| me.id);

  let unread = directory(engine)
    .into_iter()
    .map(|(group, _)| group)
    .filter(|group| group.unread);
  let (mut shown, quiet): (Vec<Group>, Vec<Group>) =
    unread.partition(|group| !group.muted && matches!(group.notify, Notify::All | Notify::MainConversations));
  let mut note = String::new();
  if args.include_quiet {
    shown.extend(quiet);
    shown.sort_by_key(|group| Reverse(group.sort_time));
  } else if !quiet.is_empty() {
    note = format!(
      " {} more are muted or notify for mentions only; include_quiet=true shows them.",
      quiet.len()
    );
  }
  if shown.is_empty() {
    return Ok(format!("{} Nothing unread.{note}", now_line()));
  }
  let total = shown.len();
  shown.truncate(limit);

  let mut loads = JoinSet::new();
  for (index, group) in shown.iter().enumerate() {
    let (engine, id) = (engine.clone(), group.id.clone());
    loads.spawn(super::for_agent(async move { (index, engine.topics(&id, Page::Latest).await) }));
  }
  let mut pages = Vec::from_fn(shown.len(), |_| None);
  while let Some(loaded) = loads.join_next().await {
    if let Ok((index, page)) = loaded {
      pages[index] = Some(page);
    }
  }

  let mut out = format!("{} {total} unread conversations", now_line());
  if total > shown.len() {
    let _ = write!(out, ", the {} most recent shown", shown.len());
  }
  let _ = writeln!(out, ".{note}");
  for (group, page) in shown.iter().zip(pages) {
    let page = match page {
      Some(Ok(page)) => page,
      Some(Err(error)) => {
        let _ = writeln!(out, "\n## {}\n({})", label(group), offline(error));
        continue;
      },
      None => continue,
    };
    let messages: Vec<&Arc<Message>> = page.topics.iter().flat_map(|(_, messages)| messages).collect();
    let new: Vec<&Arc<Message>> = messages
      .iter()
      .copied()
      .filter(|message| message.time > group.last_read_time && message.sender_id != me)
      .collect();
    // Marked unread by hand: nothing is newer than what was read.
    let (pool, count) = if new.is_empty() {
      (&messages, "marked unread, latest messages".to_string())
    } else {
      let more = if (new.len() == messages.len() && !page.reached_start)
        || messages.iter().any(|message| message.missing_replies() > 0)
      {
        "+"
      } else {
        ""
      };
      (&new, format!("{}{more} unread", new.len()))
    };
    let tail = &pool[pool.len().saturating_sub(each)..];
    let cut = if tail.len() < pool.len() {
      format!(", the last {} shown", tail.len())
    } else {
      String::new()
    };
    let _ = write!(
      out,
      "\n## {} — {count}{cut}\n{}",
      label(group),
      transcript(tail.iter().copied(), &me)
    );
  }
  Ok(keep_end(out))
}

/// A conversation, or a thread of a space, that `recent_activity` shows in full.
struct Involved<'a> {
  group: &'a Group,
  /// The thread to answer in; `None` for the main conversation.
  thread: Option<String>,
  /// Someone waits on a reply from the user.
  waiting: bool,
  /// When it began waiting, or when the user last wrote or reacted.
  time: Micros,
  /// Why it is shown: `Riley Brooks wrote 4 min ago`.
  why: String,
  messages: Vec<&'a Arc<Message>>,
}

/// How long ago, the way a person says it.
fn ago(time: Micros, now: Micros) -> String {
  match (now - time) / MINUTE {
    ..1 => "just now".into(),
    minutes @ ..60 => format!("{minutes} min ago"),
    minutes @ ..1440 => format!("{} h ago", minutes / 60),
    _ => format!("on {}", stamp(time)),
  }
}

fn sender(message: &Message) -> &str {
  if message.sender_name.is_empty() {
    "Someone"
  } else {
    &message.sender_name
  }
}

fn reacted(message: &Message) -> bool {
  message.reactions.iter().any(|reaction| reaction.mine)
}

/// The first message of a thread and its latest replies, up to `SHOWN_EACH`.
fn thread_view<'a>(messages: &[&'a Arc<Message>]) -> Vec<&'a Arc<Message>> {
  match messages {
    [] => Vec::new(),
    [first, rest @ ..] => {
      let tail = &rest[rest.len().saturating_sub(SHOWN_EACH - 1)..];
      std::iter::once(*first).chain(tail.iter().copied()).collect()
    },
  }
}

/// What in one conversation involves the user since `since`. A direct message or group chat waits on them when
/// its last message is someone else's that they did not react to. A space waits on them per thread: a mention
/// of them (or of everyone) with no reply or reaction of theirs after it. The rest of a space only counts in the
/// threads they wrote or reacted in; with none, the space is only a one-line stamp.
fn involvement<'a>(group: &'a Group, topics: &'a [Topic], me: &str, since: Micros, now: Micros) -> Vec<Involved<'a>> {
  let topics: Vec<Vec<&Arc<Message>>> = topics
    .iter()
    .map(|(_, messages)| messages.iter().filter(|message| !message.system).collect::<Vec<_>>())
    .filter(|messages| !messages.is_empty())
    .collect();
  let mine = |message: &Message| message.sender_id == me;
  if group.kind != GroupKind::Space {
    let messages: Vec<&Arc<Message>> = topics.iter().flatten().copied().collect();
    let Some(last) = messages.last().filter(|last| last.time >= since) else {
      return Vec::new();
    };
    let thread = last.is_thread_reply().then(|| last.topic_id.clone());
    let shown = messages[messages.len().saturating_sub(SHOWN_EACH)..].to_vec();
    if !mine(last) && !reacted(last) {
      let why = format!("{} wrote {}, no reply from you", sender(last), ago(last.time, now));
      return vec![Involved {
        group,
        thread,
        waiting: true,
        time: last.time,
        why,
        messages: shown,
      }];
    }
    let why = if mine(last) {
      format!("you wrote {}", ago(last.time, now))
    } else {
      format!("you reacted to the last message, {}", ago(last.time, now))
    };
    return vec![Involved {
      group,
      thread,
      waiting: false,
      time: last.time,
      why,
      messages: shown,
    }];
  }
  let mut found = Vec::new();
  for messages in &topics {
    let Some(first) = messages.first() else {
      continue;
    };
    let thread = Some(if first.topic_id.is_empty() {
      first.id.clone()
    } else {
      first.topic_id.clone()
    });
    let call = messages
      .iter()
      .rposition(|message| message.time >= since && !mine(message) && message.mentions(me));
    let answered =
      call.is_some_and(|at| reacted(messages[at]) || messages[at + 1..].iter().any(|message| mine(message)));
    if let Some(at) = call.filter(|_| !answered) {
      let message = messages[at];
      let why = format!(
        "{} mentioned you {}, no reply from you",
        sender(message),
        ago(message.time, now)
      );
      found.push(Involved {
        group,
        thread,
        waiting: true,
        time: message.time,
        why,
        messages: thread_view(messages),
      });
      continue;
    }
    let last_mine = messages
      .iter()
      .rev()
      .find(|message| message.time >= since && (mine(message) || reacted(message)));
    if let Some(message) = last_mine {
      let did = if mine(message) {
        "you wrote"
      } else {
        "you reacted"
      };
      let why = format!("{did} {}", ago(message.time, now));
      found.push(Involved {
        group,
        thread,
        waiting: false,
        time: message.time,
        why,
        messages: thread_view(messages),
      });
    }
  }
  found
}

/// A space that does not involve the user, in one line: `general (space/abc) — last activity 3 min ago, 4 people talking`.
fn stamp_line(group: &Group, topics: &[Topic], me: &str, now: Micros) -> String {
  let talking: HashSet<&str> = topics
    .iter()
    .flat_map(|(_, messages)| messages)
    .filter(|message| !message.system && message.sender_id != me && message.time >= now - TALKING)
    .map(|message| message.sender_id.as_str())
    .collect();
  let mut line = format!("{} — last activity {}", label(group), ago(group.sort_time, now));
  match talking.len() {
    0 => {},
    1 => line.push_str(", 1 person talking"),
    count => {
      let _ = write!(line, ", {count} people talking");
    },
  }
  line
}

async fn recent_activity(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: ActivityArgs = parse(arguments)?;
  let limit = args.limit.unwrap_or(10).clamp(1, 25);
  let me = engine.me().map_or_default(|me| me.id);
  let now = jiff::Timestamp::now().as_microsecond();
  let since = now - RECENT;

  let groups: Vec<Group> = directory(engine)
    .into_iter()
    .map(|(group, _)| group)
    .filter(|group| group.kind != GroupKind::App && group.sort_time >= since)
    .take(SCANNED)
    .collect();
  if groups.is_empty() {
    return Ok(format!("{} Nothing happened in Google Chat in the last 24 hours.", now_line()));
  }
  let mut loads = JoinSet::new();
  for (index, group) in groups.iter().enumerate() {
    let (engine, id) = (engine.clone(), group.id.clone());
    loads.spawn(super::for_agent(async move { (index, engine.topics(&id, Page::Latest).await) }));
  }
  let mut pages: HashMap<usize, Vec<Topic>> = HashMap::new();
  let mut failed = Vec::new();
  while let Some(loaded) = loads.join_next().await {
    match loaded {
      Ok((index, Ok(page))) => {
        pages.insert(index, page.topics);
      },
      Ok((index, Err(error))) => failed.push((index, offline(error))),
      Err(_) => {},
    }
  }

  let mut involved = Vec::new();
  let mut stamps = Vec::new();
  for (index, group) in groups.iter().enumerate() {
    let Some(topics) = pages.get(&index) else {
      continue;
    };
    let found = involvement(group, topics, &me, since, now);
    if found.is_empty() {
      if group.kind == GroupKind::Space && !group.muted {
        stamps.push(stamp_line(group, topics, &me, now));
      }
    } else {
      involved.extend(found);
    }
  }
  involved.sort_by_key(|entry| (!entry.waiting, Reverse(entry.time)));
  let waiting = involved.iter().filter(|entry| entry.waiting).count();

  let mut out = format!("{}\n", now_line());
  match waiting {
    0 => out.push_str("Nothing waits on a reply from the user.\n"),
    1 => out.push_str("1 conversation waits on a reply from the user.\n"),
    count => {
      let _ = writeln!(
        out,
        "{count} conversations wait on a reply from the user. Send to the one whose question the user's request \
         answers, whatever its age. If it answers more than one, do not send: ask which one, or all of them."
      );
    },
  }
  let shown = involved.len().min(limit);
  for (index, entry) in involved.iter().take(limit).enumerate() {
    if out.len() > MAX_ANSWER {
      let _ = writeln!(
        out,
        "\n({} more left out to keep this short: pass a lower `limit`.)",
        shown - index
      );
      break;
    }
    if index == 0 && entry.waiting {
      out.push_str("\n## Waiting on you\n");
    }
    if !entry.waiting && involved.get(index.wrapping_sub(1)).is_none_or(|previous| previous.waiting) {
      out.push_str("\n## You took part\n");
    }
    let send = match &entry.thread {
      Some(thread) => format!("send with thread {thread}"),
      None => "send without thread".to_string(),
    };
    let _ = write!(
      out,
      "### {} — {} ({send})\n{}",
      label(entry.group),
      entry.why,
      transcript(entry.messages.iter().copied(), &me)
    );
  }
  if involved.len() > limit {
    let _ = writeln!(out, "\n({} more not shown: pass a higher `limit`.)", involved.len() - limit);
  }
  if !stamps.is_empty() {
    out.push_str("\n## Other activity (not involving the user)\n");
    for stamp in stamps.iter().take(STAMPS) {
      let _ = writeln!(out, "{stamp}");
    }
  }
  for (index, error) in failed {
    if let Some(group) = groups.get(index) {
      let _ = writeln!(out, "({}: {error})", label(group));
    }
  }
  Ok(out)
}

fn find_conversations(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: FindArgs = parse(arguments)?;
  let limit = args.limit.unwrap_or(15).clamp(1, 50);
  let all = directory(engine);
  let wanted = |group: &Group| {
    let kind = match args.kind.unwrap_or_default() {
      Kind::Any => true,
      Kind::Dm => group.kind == GroupKind::Dm,
      Kind::Group => group.kind == GroupKind::GroupDm,
      Kind::Space => group.kind == GroupKind::Space,
      Kind::App => group.kind == GroupKind::App,
    };
    kind && (!args.unread_only || group.unread)
  };
  let pool = all.iter().filter(|(group, _)| wanted(group));
  let (found, order): (Vec<&Group>, _) = match &args.query {
    Some(query) => {
      let hits = Fuzzy::new(query).rank(pool, |(_, text)| text.as_str());
      (hits.into_iter().map(|(_, entry)| &entry.0).collect(), "best match first")
    },
    None => (pool.map(|(group, _)| group).collect(), "most recently active first"),
  };
  if found.is_empty() {
    return Ok(format!(
      "No conversation matches. There are {} in all: try fewer letters, or leave `query` out to list the most recent.",
      all.len()
    ));
  }
  let mut out = format!("{} of {} conversations, {order}:\n", found.len().min(limit), found.len());
  for group in found.into_iter().take(limit) {
    let _ = write!(out, "- {}", label(group));
    if group.unread {
      out.push_str(", unread");
    }
    if group.muted {
      out.push_str(", muted");
    }
    if let Some(snippet) = &group.snippet {
      let sender = if snippet.sender_name.is_empty() {
        "Someone"
      } else {
        &snippet.sender_name
      };
      let text = body(&snippet.text, snippet.notice.as_deref());
      let _ = write!(out, " — last {} {sender}: {}", stamp(snippet.time), clip(&text, 80));
    }
    out.push('\n');
  }
  Ok(out)
}

async fn read_conversation(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: ReadArgs = parse(arguments)?;
  let group = resolve(&directory(engine), &args.conversation, false)?;
  let limit = args.limit.unwrap_or(30).clamp(1, 100);
  let me = engine.me().map_or_default(|me| me.id);
  let thread = args
    .thread
    .as_deref()
    .map(|thread| thread.trim_start_matches('#'))
    .filter(|thread| !thread.is_empty());
  if let Some(thread) = thread {
    if args.before.is_some() || args.around.is_some() {
      return Err("`thread` reads one whole thread: leave out `before` and `around`.".into());
    }
    let answer = read_thread(engine, reads, &group, thread, &me).await?;
    reads.mark(&group.id);
    return Ok(answer);
  }

  let mut around = None;
  let (topics, reached_start, reached_end) = match (&args.around, &args.before) {
    (Some(point), _) => {
      let time = cursor(point)?;
      around = Some(time);
      // The page comes centered on that point. Keep as much before it as after.
      let page = engine.topics(&group.id, Page::At(time)).await.map_err(offline)?;
      let mut topics = page.topics;
      let mut later = topics.split_off(topics.partition_point(|(sort_time, _)| *sort_time <= time));
      let cut_start = keep_newest(&mut topics, limit.div_ceil(2));
      let cut_end = keep_oldest(&mut later, limit / 2);
      topics.append(&mut later);
      (topics, page.reached_start && !cut_start, page.reached_end && !cut_end)
    },
    (None, before) => {
      let page = match before {
        Some(point) => Page::Before(cursor(point)?),
        None => Page::Latest,
      };
      let first = engine.topics(&group.id, page).await.map_err(offline)?;
      let mut reached_start = first.reached_start || (before.is_some() && first.topics.is_empty());
      let mut topics = first.topics;
      // A page of topics can hold fewer messages than asked for: read further back, a few times at most.
      for _ in 0..3 {
        let Some(oldest) = topics.first().map(|(time, _)| *time) else {
          break;
        };
        if reached_start || held(&topics) >= limit {
          break;
        }
        let mut older = engine.topics(&group.id, Page::Before(oldest)).await.map_err(offline)?;
        reached_start = older.reached_start || older.topics.is_empty();
        older.topics.append(&mut topics);
        topics = older.topics;
      }
      let cut = keep_newest(&mut topics, limit);
      (topics, reached_start && !cut, true)
    },
  };

  reads.mark(&group.id);
  let count = held(&topics);
  if count == 0 {
    return Ok(format!(
      "{}: no messages{}.",
      label(&group),
      if args.before.is_some() {
        " before that point"
      } else {
        ""
      }
    ));
  }
  let messages = topics.iter().flat_map(|(_, messages)| messages);
  // The message asked for is the one written at that time, or the nearest to it.
  let focus = around
    .and_then(|time| messages.clone().min_by_key(|message| (message.time - time).abs()))
    .map(|message| message.id.as_str());
  let mut out = format!("{}. {count} messages shown, oldest first. {}", label(&group), now_line());
  if focus.is_some() {
    out.push_str(" >> marks the message asked for.");
  }
  out.push('\n');
  let mut shown = Vec::with_capacity(count);
  write_transcript(&mut out, messages, &me, focus, Some(&mut shown));
  match topics.first() {
    Some((oldest, _)) if !reached_start => {
      let _ = writeln!(out, "Older messages: call read_conversation with before=\"{oldest}\".");
    },
    _ => out.push_str("This is the start of the conversation.\n"),
  }
  if let Some((newest, _)) = topics.last().filter(|_| !reached_end) {
    let _ = writeln!(
      out,
      "Newer messages: call read_conversation with around=\"{newest}\", or without `around` for the latest."
    );
  }
  Ok(finish_page(out, reads, &group.id, shown))
}

fn finish_page(out: String, reads: &Reads, group: &GroupId, shown: Vec<(usize, &Arc<Message>)>) -> String {
  let bytes = out.len();
  let answer = keep_end(out);
  // When clipped, the first line is keep_end's notice. A message's id ends its last line.
  let cut = if bytes > MAX_ANSWER {
    bytes - answer.split_once('\n').map_or(0, |(_, kept)| kept.len())
  } else {
    0
  };
  reads.saw(
    group,
    shown.into_iter().filter_map(|(end, message)| (end > cut).then_some(message)),
  );
  answer
}

/// One thread of a conversation, found among its latest pages: by its id, or the id of a message in it.
async fn read_thread(
  engine: &Arc<Engine>,
  reads: &Reads,
  group: &Group,
  thread: &str,
  me: &str,
) -> Result<String, String> {
  let known = find_message(engine, reads, &group.id, thread);
  let reference = known.as_deref().map_or(thread, Message::topic);
  let mut page = engine.topics(&group.id, Page::Latest).await.map_err(offline)?;
  // The thread is usually recent: look a few pages back at most.
  for _ in 0..4 {
    for (_, preview) in &page.topics {
      let Some(first) = preview.first() else {
        continue;
      };
      let topic = first.topic();
      if topic != reference && !preview.iter().any(|message| message.id == thread) {
        continue;
      }
      let missing = first.missing_replies();
      let full;
      let messages = if missing == 0 {
        preview
      } else {
        full = engine
          .thread_messages(&group.id, topic, preview.len() + missing)
          .await
          .map_err(offline)?;
        &full
      };
      reads.saw(&group.id, messages);
      return Ok(format!(
        "{}, thread #{topic}. {} messages, oldest first. {}\n{}",
        label(group),
        messages.len(),
        now_line(),
        transcript(messages, me)
      ));
    }
    let Some(oldest) = page.topics.first().map(|(time, _)| *time).filter(|_| !page.reached_start) else {
      break;
    };
    page = engine.topics(&group.id, Page::Before(oldest)).await.map_err(offline)?;
  }
  Err(format!(
    "No thread #{thread} among the recent messages of {}. Call read_conversation without `thread` to see the conversation.",
    label(group)
  ))
}

async fn search_messages(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: SearchArgs = parse(arguments)?;
  let query = args.query.trim();
  if query.is_empty() {
    return Err("`query` is empty. Pass the words to look for.".into());
  }
  let limit = args.limit.unwrap_or(10).clamp(1, 20);
  let all = directory(engine);
  let only = match &args.conversation {
    Some(reference) => Some(resolve(&all, reference, false)?),
    None => None,
  };
  let me = engine.me().map_or_default(|me| me.id);

  // Google Chat searches the one conversation itself; `from` filters its best matches.
  let mut hits = engine
    .search_hits(query, only.as_ref().map(|group| &group.id))
    .await
    .map_err(offline)?;
  let filtered = args.from.is_some();
  match args.from.as_deref() {
    Some(from) if ["me", "myself", "you"].contains(&from.to_lowercase().as_str()) => {
      hits.retain(|hit| hit.sender_id == me);
    },
    Some(from) => {
      let mut person = Fuzzy::new(from);
      hits.retain(|hit| person.score(&hit.sender_name).is_some());
    },
    None => {},
  }
  if hits.is_empty() {
    let narrowed = if filtered {
      " The `from` filter applies to the best matches: add words to `query` to narrow it instead."
    } else {
      ""
    };
    return Ok(format!(
      "No message matches \"{query}\". The search matches whole words: try fewer or other words.{narrowed}"
    ));
  }
  let mut out = format!("{} messages match \"{query}\":\n", hits.len().min(limit));
  for (index, hit) in hits.iter().take(limit).enumerate() {
    let id = id_text(&hit.group);
    let place = all
      .iter()
      .find(|(group, _)| group.id == hit.group)
      .map_or(id.clone(), |(group, _)| format!("{} ({id})", name(group)));
    let sender = match () {
      () if hit.sender_id == me => "You",
      () if hit.sender_name.is_empty() => "Someone",
      () => &hit.sender_name,
    };
    let _ = writeln!(
      out,
      "{}. [{}] {sender} in {place}: {}",
      index + 1,
      stamp(hit.time),
      clip(&hit.text, 300)
    );
    let _ = writeln!(
      out,
      "   around it: read_conversation conversation=\"{id}\" around=\"{}\"",
      hit.time
    );
  }
  Ok(out)
}

async fn send_message(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: SendArgs = parse(arguments)?;
  let text = args.text.trim();
  if text.is_empty() && args.files.is_empty() {
    return Err("Nothing was sent: give `text`, `files`, or both.".into());
  }
  let mut files = Vec::with_capacity(args.files.len());
  for file in &args.files {
    let path = match (file.strip_prefix("~/"), dirs::home_dir()) {
      (Some(rest), Some(home)) => home.join(rest),
      _ => PathBuf::from(file),
    };
    if !path.is_absolute() {
      return Err(format!("Nothing was sent: \"{file}\" is not an absolute path."));
    }
    if !path.is_file() {
      return Err(format!("Nothing was sent: there is no file at \"{file}\"."));
    }
    files.push(path);
  }
  let group =
    resolve(&directory(engine), &args.conversation, true).map_err(|why| format!("Nothing was sent. {why}"))?;
  if !reads.has(&group.id) {
    return Err(format!(
      "Nothing was sent. Read {} with read_conversation first, then write the message to fit it.",
      label(&group)
    ));
  }
  // A thread named by any of its messages is that message's thread.
  let thread: Option<String> = args
    .thread
    .as_deref()
    .map(|thread| thread.trim_start_matches('#'))
    .filter(|thread| !thread.is_empty())
    .map(|thread| {
      find_message(engine, reads, &group.id, thread)
        .map_or_else(|| thread.to_string(), |message| message.topic().to_string())
    });
  let carried = match args.quote.as_deref().map(|quote| quote.trim_start_matches('#')) {
    Some(quote) => {
      let Some(message) =
        find_message(engine, reads, &group.id, quote).filter(|message| !message.pending && !message.system)
      else {
        return Err(format!(
          "Nothing was sent: no message #{quote} of {} was read to quote. Pass as `quote` a #id that \
read_conversation shows for this conversation.",
          label(&group)
        ));
      };
      Some(Carried::reply(message, group.id.clone()))
    },
    None => None,
  };
  let quoting = carried.is_some();
  let attached = match files.len() {
    0 => String::new(),
    1 => " with 1 file".to_string(),
    count => format!(" with {count} files"),
  };
  // The members are asked for only when the text can hold a mention.
  let members = if text.contains('@') {
    engine
      .members(&group.id)
      .await
      .map_err(|error| format!("Nothing was sent: the members of {} did not load ({error:#}).", label(&group)))?
  } else {
    Vec::new()
  };
  let mentions = mentions(text, group.kind, &members);
  let in_thread = thread.is_some();
  engine
    .send(group.id.clone(), thread, text, &mentions, carried, files)
    .await
    .map_err(|error| format!("Nothing was sent: {error:#}."))?;
  reads.clear();
  Ok(format!(
    "Sent to {}{}{}{attached}.",
    label(&group),
    if in_thread { ", in that thread" } else { "" },
    if quoting {
      ", quoting that message"
    } else {
      ""
    }
  ))
}

/// The mentions of a message written as plain text: each `@` that starts a word and is followed by the full name
/// of a member (the longest that fits, in any case) or, in a conversation that has it (a space or a group chat), by
/// `all`. A name two members share mentions neither. Without these the message says "@all" and mentions no one.
pub(super) fn mentions(text: &str, kind: GroupKind, members: &[User]) -> Vec<Chip> {
  let everyone = matches!(kind, GroupKind::Space | GroupKind::GroupDm);
  let word = |next: char| next.is_alphanumeric() || next == '_';
  // What follows the `@` at `at` when it starts with `name` as whole words: where the name ends.
  let named = |at: usize, name: &str| {
    let end = at + 1 + name.len();
    let said = text.get(at + 1..end)?;
    let after = text.get(end..)?;
    (said.eq_ignore_ascii_case(name) && !after.starts_with(word)).then_some(end)
  };
  let mut chips: Vec<Chip> = Vec::new();
  for (at, _) in text.match_indices('@') {
    let inside = chips.last().is_some_and(|chip| at < chip.range.end);
    if inside || text.get(..at).is_some_and(|before| before.ends_with(char::is_alphanumeric)) {
      continue;
    }
    let mut people: Vec<(usize, &User)> = members
      .iter()
      .filter(|user| !user.name.is_empty())
      .filter_map(|user| Some((named(at, &user.name)?, user)))
      .collect();
    people.sort_by_key(|(end, _)| Reverse(*end));
    let chip = match people.as_slice() {
      [(end, _), (other, _), ..] if end == other => None,
      [(end, user), ..] => Some(Chip {
        range: at..*end,
        kind: ChipKind::Mention {
          user_id: user.id.clone(),
          bot: user.is_bot,
        },
      }),
      [] => named(at, "all").filter(|_| everyone).map(|end| Chip {
        range: at..end,
        kind: ChipKind::MentionAll,
      }),
    };
    chips.extend(chip);
  }
  chips
}

#[cfg(test)]
mod tests {
  use super::{
    InboxArgs, MINUTE, Reads, SendArgs, ago, finish_page, id_text, involvement, keep_newest, keep_oldest, line, list,
    mentions, parse, parse_id, transcript, write_transcript,
  };
  use crate::model::{
    ChipKind, Group, GroupId, GroupKind, Message, Micros, Notify, Placement, Reaction, Span, SpanKind, ThreadSummary,
    User,
  };
  use serde_json::json;
  use std::sync::Arc;

  fn topic(time: i64, n: usize) -> (i64, Vec<Arc<Message>>) {
    let messages = (0..n)
      .map(|i| {
        Arc::new(Message {
          id: format!("{time}-{i}"),
          topic_id: format!("{time}"),
          reply: i > 0,
          thread_summary: None,
          group: GroupId::Dm("g".into()),
          sender_id: "u".into(),
          sender_name: "U".into(),
          sender_avatar: None,
          text: String::new(),
          notice: None,
          spans: Vec::new(),
          time,
          update_time: 0,
          edited: false,
          system: false,
          reactions: Vec::new(),
          attachments: Vec::new(),
          cards: Vec::new(),
          quote: None,
          starred: false,
          pending: false,
          failed: false,
        })
      })
      .collect();
    (time, messages)
  }

  const ME: &str = "me";
  const NOW: Micros = 1_000_000 * MINUTE;
  const SINCE: Micros = NOW - 24 * 60 * MINUTE;

  fn group(kind: GroupKind) -> Group {
    Group {
      id: GroupId::Space("s".into()),
      kind,
      name: "Field team".into(),
      name_source: crate::model::GroupName::Named,
      avatar_url: None,
      emoji: None,
      member_ids: Vec::new(),
      member_avatars: Vec::new(),
      sort_time: NOW,
      last_read_time: NOW,
      unread: false,
      mentioned: false,
      unread_kinds: crate::model::UnreadKinds::default(),
      pinned: false,
      muted: false,
      notify: Notify::All,
      snippet: None,
      placement: Placement::ByKind,
      hidden: false,
      blocked: false,
      can_delete: false,
      threads: true,
    }
  }

  /// A message `minutes` before now, in thread `topic` (its own id starts the thread).
  fn said(id: &str, topic_id: &str, sender: &str, minutes: i64) -> Message {
    Message {
      id: id.into(),
      topic_id: topic_id.into(),
      reply: id != topic_id,
      sender_id: sender.into(),
      sender_name: if sender == ME {
        "Me".into()
      } else {
        "Jordan Park".into()
      },
      time: NOW - minutes * MINUTE,
      ..topic(0, 1).1[0].as_ref().clone()
    }
  }

  #[test]
  fn tools_use_english_for_generated_lines_but_not_for_the_users_words() {
    let mut chat = group(GroupKind::GroupDm);
    chat.name_source = crate::model::GroupName::SingleParticipant("João".into());
    chat.name = chat.name_source.label("pt-BR").unwrap();
    assert!(super::label(&chat).starts_with("Group: João ("));
    let mut message = said("m", "m", "u", 1);
    let deleted = crate::model::ChatNotice::Deleted { by_author: false };
    message.text = deleted.text("pt-BR");
    message.notice = Some(Arc::new(deleted));
    assert!(super::line(&message, ME).contains("Message deleted"));
    message.notice = None;
    assert!(super::line(&message, ME).contains("Mensagem excluída"));
  }

  fn mentioning(mut message: Message) -> Message {
    message.text = "@Me can you check?".into();
    message.spans = vec![Span {
      range: 0..3,
      kind: SpanKind::Mention(ME.into()),
    }];
    message
  }

  fn member(id: &str, name: &str) -> User {
    User {
      id: id.into(),
      name: name.into(),
      first_name: String::new(),
      email: String::new(),
      avatar_url: None,
      is_bot: false,
      deleted: false,
    }
  }

  #[test]
  fn at_all_is_a_mention_where_the_conversation_has_one() {
    let found = |text: &str, kind| -> Vec<usize> {
      let chips = mentions(text, kind, &[]);
      chips.iter().map(|chip| chip.range.start).collect()
    };
    assert_eq!(found("@all standup moved, sorry @all.", GroupKind::Space), [0, 26]);
    assert_eq!(found("(@all)", GroupKind::GroupDm), [1]);
    // Part of another word or of an address, it is text.
    assert_eq!(
      found("@allison, jpark@all.example.com, @all_hands", GroupKind::Space),
      [0_usize; 0]
    );
    // A conversation of two has no @all.
    assert_eq!(found("@all", GroupKind::Dm), [0_usize; 0]);
  }

  #[test]
  fn a_members_full_name_after_an_at_is_a_mention() {
    let members = [
      member("jp", "Jordan Park"),
      member("j", "Jordan"),
      member("rb1", "Riley Brooks"),
      member("rb2", "Riley Brooks"),
    ];
    let found = |text: &str| -> Vec<(String, Option<String>)> {
      mentions(text, GroupKind::Space, &members)
        .into_iter()
        .map(|chip| {
          let who = match chip.kind {
            ChipKind::Mention { user_id, .. } => Some(user_id),
            _ => None,
          };
          (text[chip.range].to_string(), who)
        })
        .collect()
    };
    let mention = |said: &str, id: &str| (said.to_string(), Some(id.to_string()));
    // The longest name that fits, in any case, up to the end of a word.
    assert_eq!(
      found("@Jordan Park, @jordan and @Jordan Parker"),
      [mention("@Jordan Park", "jp"), mention("@jordan", "j"), mention("@Jordan", "j")]
    );
    assert_eq!(
      found("thanks @Jordan Park's team, @all"),
      [mention("@Jordan Park", "jp"), ("@all".to_string(), None)]
    );
    // A name two members share, someone who is not a member, and an address mention no one.
    assert_eq!(found("@Riley Brooks @Sam Okafor jordan@Jordan"), []);
  }

  fn thread(messages: Vec<Message>) -> (Micros, Vec<Arc<Message>>) {
    (
      messages.last().map_or(0, |message| message.time),
      messages.into_iter().map(Arc::new).collect(),
    )
  }

  #[test]
  fn a_direct_message_waits_until_the_user_answers_or_reacts() {
    let dm = group(GroupKind::Dm);
    let asked = vec![thread(vec![said("a", "a", ME, 30)]), thread(vec![said("b", "b", "jp", 4)])];
    let found = involvement(&dm, &asked, ME, SINCE, NOW);
    assert!(found[0].waiting);
    assert_eq!(found[0].why, "Jordan Park wrote 4 min ago, no reply from you");
    assert_eq!(found[0].thread, None);

    let mut thumbs = said("b", "b", "jp", 4);
    thumbs.reactions = vec![Reaction {
      emoji: "👍".into(),
      count: 1,
      mine: true,
      image_url: None,
      custom_uuid: None,
      custom_token: None,
    }];
    let reacted = [thread(vec![thumbs])];
    let found = involvement(&dm, &reacted, ME, SINCE, NOW);
    assert!(!found[0].waiting);
  }

  #[test]
  fn a_space_waits_only_on_an_unanswered_mention() {
    let space = group(GroupKind::Space);
    let topics = vec![
      thread(vec![said("t1", "t1", "jp", 50), mentioning(said("r1", "t1", "jp", 6))]),
      thread(vec![
        said("t2", "t2", "jp", 40),
        mentioning(said("r2", "t2", "jp", 30)),
        said("r3", "t2", ME, 20),
      ]),
      thread(vec![said("t3", "t3", "jp", 3), said("r4", "t3", "rb", 2)]),
    ];
    let found = involvement(&space, &topics, ME, SINCE, NOW);
    assert_eq!(found.len(), 2, "the chatter in t3 is only a stamp");
    assert!(found[0].waiting);
    assert_eq!(found[0].thread.as_deref(), Some("t1"));
    assert!(!found[1].waiting, "the user answered in t2");
    assert_eq!(found[1].why, "you wrote 20 min ago");
  }

  #[test]
  fn a_space_without_the_user_is_not_involved() {
    let space = group(GroupKind::Space);
    let topics = vec![thread(vec![said("t1", "t1", "jp", 5), said("r1", "t1", "rb", 1)])];
    assert!(involvement(&space, &topics, ME, SINCE, NOW).is_empty());
    let old = vec![thread(vec![mentioning(said("t2", "t2", "jp", 25 * 60))])];
    assert!(involvement(&space, &old, ME, SINCE, NOW).is_empty(), "older than a day");
  }

  #[test]
  fn ago_reads_like_a_person() {
    assert_eq!(ago(NOW - 30_000_000, NOW), "just now");
    assert_eq!(ago(NOW - 4 * MINUTE, NOW), "4 min ago");
    assert_eq!(ago(NOW - 130 * MINUTE, NOW), "2 h ago");
  }

  #[test]
  fn parse_id_accepts_slash_and_underscore() {
    assert_eq!(parse_id("dm/abc"), Some(GroupId::Dm("abc".into())));
    assert_eq!(parse_id("space_xyz"), Some(GroupId::Space("xyz".into())));
    assert_eq!(parse_id("room/abc"), None);
    assert_eq!(id_text(&GroupId::Dm("abc".into())), "dm/abc");
  }

  #[test]
  fn keep_newest_drops_whole_topics() {
    let mut topics = vec![topic(1, 2), topic(2, 2), topic(3, 2)];
    assert!(keep_newest(&mut topics, 3));
    assert_eq!(topics.iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![2, 3]);
    assert!(!keep_newest(&mut topics, 50));
  }

  #[test]
  fn keep_oldest_drops_from_the_end() {
    let mut topics = vec![topic(1, 2), topic(2, 2), topic(3, 2)];
    assert!(keep_oldest(&mut topics, 3));
    assert_eq!(topics.iter().map(|(t, _)| *t).collect::<Vec<_>>(), vec![1, 2]);
  }

  #[test]
  fn send_tool_is_gated() {
    let names = |allow| {
      list(allow)
        .iter()
        .filter_map(|tool| tool.get("name").and_then(|name| name.as_str()).map(str::to_string))
        .collect::<Vec<_>>()
    };
    assert!(!names(false).iter().any(|name| name == "send_message"));
    assert!(names(true).iter().any(|name| name == "send_message"));
  }

  #[test]
  fn loose_args_take_strings() {
    let args: InboxArgs = parse(json!({ "limit": "3", "include_quiet": "true" })).unwrap();
    assert_eq!(args.limit, Some(3));
    assert!(args.include_quiet);
  }

  #[test]
  fn only_a_partial_thread_points_to_the_full_read_by_topic() {
    let mut first = said("m1", "m1", "jp", 10);
    first.topic_id = "topic".into();
    first.thread_summary = Some(Box::new(ThreadSummary { missing: 20, unread: 0, latest: NOW }));
    let (_, mut messages) = thread(vec![first, said("r40", "topic", ME, 0)]);
    let preview = transcript(&messages, ME);
    assert!(preview.contains(" #topic\n"));
    assert!(preview.contains("read_conversation with thread=\"topic\""));
    assert!(preview.ends_with(" #r40\n"));
    Arc::make_mut(&mut messages[0]).thread_summary.as_mut().unwrap().missing = 0;
    assert!(!transcript(&messages, ME).contains("thread=\""));
  }

  #[test]
  fn a_page_only_remembers_messages_whose_ids_fit_in_the_answer() {
    let reads = Reads::default();
    let (_, mut messages) = topic(NOW, 30);
    for message in &mut messages {
      Arc::make_mut(message).text = "a".repeat(2000);
    }
    let mut out = String::new();
    let mut shown = Vec::new();
    write_transcript(&mut out, &messages, ME, None, Some(&mut shown));
    let group = &messages[0].group;
    let answer = finish_page(out, &reads, group, shown);
    assert!(reads.seen(group, &messages[0].id).is_none());
    let last = &messages.last().unwrap().id;
    assert!(answer.ends_with(&format!(" #{last}\n")));
    assert!(reads.seen(group, last).is_some());
  }

  #[test]
  fn each_message_shows_the_id_the_message_tools_take() {
    let first = said("t1", "t1", "jp", 10);
    let mut reply = said("r1", "t1", ME, 5);
    reply.starred = true;
    reply.reactions = vec![
      Reaction {
        emoji: "👍".into(),
        count: 2,
        mine: true,
        image_url: None,
        custom_uuid: None,
        custom_token: None,
      },
      Reaction {
        emoji: "❤️".into(),
        count: 1,
        mine: false,
        image_url: None,
        custom_uuid: None,
        custom_token: None,
      },
    ];
    assert!(line(&first, ME).ends_with(" #t1"), "a top-level message is named by its thread");
    let shown = line(&reply, ME);
    assert!(shown.ends_with("(starred) {👍2 incl. you, ❤️1} #r1"), "{shown}");
    let mut sending = said("working%1", "", ME, 0);
    sending.pending = true;
    assert!(!line(&sending, ME).contains('#'), "a message being sent has no id yet");
  }

  #[test]
  fn reads_keep_the_messages_shown_until_they_change() {
    let reads = Reads::default();
    let space = GroupId::Space("s".into());
    let mut first = said("t1", "t1", "jp", 10);
    // A space moved over from the older threading names a thread apart from its first message.
    first.topic_id = "topic".into();
    let mut sending = said("working%1", "", ME, 0);
    sending.pending = true;
    let shown = [Arc::new(first), Arc::new(said("r1", "topic", ME, 5)), Arc::new(sending)];
    reads.saw(&space, &shown);
    assert_eq!(reads.seen(&space, "r1").map(|message| message.id.clone()), Some("r1".into()));
    assert_eq!(reads.seen(&space, "topic").map(|message| message.id.clone()), Some("t1".into()));
    assert!(reads.seen(&space, "working%1").is_none());
    assert!(reads.seen(&GroupId::Dm("s".into()), "r1").is_none(), "another conversation's");
    reads.forget(&space, "r1");
    assert!(reads.seen(&space, "r1").is_none());
    // Sending forgets which conversations were read, not the messages they showed.
    reads.clear();
    assert!(reads.seen(&space, "t1").is_some());
  }

  #[test]
  fn send_takes_a_quote() {
    let args: SendArgs = parse(json!({ "conversation": "dm/a", "text": "yes", "quote": "#m1" })).unwrap();
    assert_eq!(args.quote.as_deref(), Some("#m1"));
    assert!(parse::<SendArgs>(json!({ "conversation": "dm/a", "forward": "m1" })).is_err());
  }
}
