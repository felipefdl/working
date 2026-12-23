//! The chat tools that change how conversations are kept and how the user shows, as the app's conversation menus,
//! info panel, sidebar, new-chat and new-space dialogs, and status button do: settings, blocking, leaving, deleting,
//! sidebar sections, members and roles, space details, presence, custom status, and Do Not Disturb. Each write runs the
//! engine method the matching `Command` runs, so the app shows the change at once.
#![allow(
  clippy::too_many_lines,
  clippy::needless_pass_by_value,
  reason = "tool schemas are verbose JSON, and tools take their arguments by value as `parse` gives them"
)]

use std::cmp::Reverse;
use std::fmt::Write as _;
use std::sync::Arc;

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::chat::{SENDING_OFF, label, offline, resolve};
use super::shared::{
  MAX_ANSWER, answer, cursor, keep_start, loose_count, loose_flag, loose_switch, loose_text, no_arguments, parse,
  read_only, stamp, writes,
};
use crate::engine::{Engine, Gone, InfoWrite, Refused, SectionWrite};
use crate::fuzzy::Fuzzy;
use crate::model::{
  DndFor, DndSchedule, DndSchedules, Group, GroupKind, MemberRole, Micros, Notify, Placement, Presence, SectionId,
  SidebarSection, User, conversation_link,
};

/// This part of the server's instructions, after the chat part.
pub(super) const INSTRUCTIONS: &str = "conversation_details shows a conversation's members with their roles and \
its settings. Hidden and blocked conversations are left out of the other tools; hidden_conversations lists them. \
sidebar_sections lists the sidebar's sections, and my_status how the user shows (presence, status, Do Not Disturb).";

/// The tools that only read, always listed.
const READS: [&str; 4] = ["conversation_details", "hidden_conversations", "sidebar_sections", "my_status"];

/// The tools that write, listed only while sending is allowed.
const WRITES: [&str; 14] = [
  "conversation_settings",
  "block_conversation",
  "leave_conversation",
  "delete_space",
  "edit_section",
  "delete_section",
  "start_chat",
  "create_space",
  "add_members",
  "remove_member",
  "set_member_role",
  "edit_space",
  "set_my_status",
  "set_dnd_schedules",
];

/// `call` runs a tool of this name.
pub(super) fn owns(name: &str) -> bool {
  READS.contains(&name) || WRITES.contains(&name)
}

/// Tool descriptors. The writes are included only when `allow_send` is true.
pub(super) fn list(allow_send: bool) -> Vec<Value> {
  let read_only = read_only();
  let conversation = json!({ "type": "string", "description": "The conversation's id (dm/… or space/…) or name. Part of a name works when it points at one conversation." });
  let exact = json!({ "type": "string", "description": "The conversation's id (dm/… or space/…) or its full name." });
  let people = json!({ "type": "array", "items": { "type": "string" }, "description": "People by email or full name, as Google Chat knows them, such as jpark@example.com or Jordan Park." });
  let mut tools = vec![
    json!({
      "name": "conversation_details",
      "title": "Conversation details",
      "description": "Who is in a conversation and how it is set up: its members with their roles (owner, manager, \
    member), the space's description and guidelines, whether history is on, whether it is pinned, muted, hidden or \
    blocked, how it notifies, its sidebar section, its link, and what the user may change there. Hidden and blocked \
    conversations work too. Call it before changing members or roles, to get each person's exact name.",
      "inputSchema": {
        "type": "object",
        "properties": { "conversation": conversation },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": read_only,
    }),
    json!({
      "name": "hidden_conversations",
      "title": "Hidden and blocked chats",
      "description": "The conversations the user hid or blocked, which every other read leaves out, with the id \
    each one is named by. Use it to unhide one (conversation_settings with hidden false) or unblock one \
    (block_conversation with blocked false).",
      "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
      "annotations": read_only,
    }),
    json!({
      "name": "sidebar_sections",
      "title": "Sidebar sections",
      "description": "The sections of the user's Google Chat sidebar, top to bottom: the built-in Direct messages, \
    Spaces, and Apps, and the user's own, each with its id and how many conversations it holds.",
      "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
      "annotations": read_only,
    }),
    json!({
      "name": "my_status",
      "title": "The user's status",
      "description": "How the user shows in Google Chat: presence (active, idle, away), the custom status and when \
    it clears, whether Do Not Disturb is on and until when, and the Do Not Disturb schedules.",
      "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
      "annotations": read_only,
    }),
  ];
  if !allow_send {
    return tools;
  }
  tools.extend([
    json!({
      "name": "conversation_settings",
      "title": "Change a chat's settings",
      "description": "Change how the user keeps one conversation: pin or unpin it, mute or unmute it, set what it \
notifies about, hide it or bring it back, or move it to a sidebar section. Pass only what changes. Hidden and \
blocked conversations can be named too (hidden_conversations lists them).",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": exact,
          "pinned": { "type": "boolean", "description": "true pins it at the top of the sidebar, false unpins it." },
          "muted": { "type": "boolean", "description": "true mutes it, false unmutes it." },
          "notify": { "type": "string", "enum": ["all", "main", "mentions", "off"], "description": "What it notifies about: all: every message. main: new threads and mentions (spaces). mentions: mentions only. off: nothing." },
          "hidden": { "type": "boolean", "description": "true hides it from the lists until a new message comes, false brings it back." },
          "section": { "type": "string", "description": "Move it to this sidebar section: its name or id from sidebar_sections, or \"default\" for the section of its kind." }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "block_conversation",
      "title": "Block or unblock",
      "description": "Block the other person of a direct message, or a space (which also leaves it), or unblock a \
person. The other side is not told. Only a direct message with a person or a space can be blocked, and a space \
cannot be unblocked here. Needs the exact id or full name.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": exact,
          "blocked": { "type": "boolean", "description": "true blocks (default), false unblocks." }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "leave_conversation",
      "title": "Leave a chat",
      "description": "Leave a space or a group chat as the user. The members see that the user left, and the user \
needs an invitation to come back. Needs the exact id or full name.",
      "inputSchema": {
        "type": "object",
        "properties": { "conversation": exact },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "delete_space",
      "title": "Delete a space",
      "description": "Delete a space for every member, with all its messages and files. It cannot be undone, and \
only a space's owner can do it. Do it only when the user asked for exactly this. Needs the exact id or full name.",
      "inputSchema": {
        "type": "object",
        "properties": { "conversation": exact },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "edit_section",
      "title": "Change sidebar sections",
      "description": "Create a sidebar section of the user's own (at the bottom), rename one, or move a section one \
place up or down. Built-in sections can be moved but not renamed. To put a conversation in a section, use \
conversation_settings.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "action": { "type": "string", "enum": ["create", "rename", "move"] },
          "section": { "type": "string", "description": "rename and move: the section's name or id from sidebar_sections." },
          "name": { "type": "string", "description": "create and rename: the section's new name." },
          "direction": { "type": "string", "enum": ["up", "down"], "description": "move: one place up or down." }
        },
        "required": ["action"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }),
    json!({
      "name": "delete_section",
      "title": "Delete a sidebar section",
      "description": "Delete one of the user's own sidebar sections. Its conversations go back to the sections of \
their kind; nothing else is deleted. Needs the section's exact name or id.",
      "inputSchema": {
        "type": "object",
        "properties": { "section": { "type": "string", "description": "The section's name or id from sidebar_sections." } },
        "required": ["section"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "start_chat",
      "title": "Start a chat",
      "description": "Open the chat with one or more people: a direct message with one, a group chat with several. \
An existing chat with exactly those people is opened instead of a new one. Answers its id, for send_message. \
Working opens it on screen.",
      "inputSchema": {
        "type": "object",
        "properties": { "people": people },
        "required": ["people"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "create_space",
      "title": "Create a space",
      "description": "Create a named space with the user as its owner, inviting these people. Answers its id. \
Working opens it on screen.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "name": { "type": "string", "description": "The space's name." },
          "emoji": { "type": "string", "description": "One emoji as its picture." },
          "people": people
        },
        "required": ["name"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }),
    json!({
      "name": "add_members",
      "title": "Add people",
      "description": "Add people to a space or a group chat. They are told and see its history when it is on.",
      "inputSchema": {
        "type": "object",
        "properties": { "conversation": exact, "people": people },
        "required": ["conversation", "people"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "remove_member",
      "title": "Remove a member",
      "description": "Remove someone from a space. Needs the conversation's exact id or full name, and the \
person's email or full name as conversation_details lists them. To take the user out, use leave_conversation.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": exact,
          "person": { "type": "string", "description": "The member's email or full name." }
        },
        "required": ["conversation", "person"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "set_member_role",
      "title": "Change a role",
      "description": "Make a member of a space its owner, a manager, or a plain member.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": exact,
          "person": { "type": "string", "description": "The member's email or full name, as conversation_details lists them." },
          "role": { "type": "string", "enum": ["owner", "manager", "member"] }
        },
        "required": ["conversation", "person", "role"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "edit_space",
      "title": "Edit a space",
      "description": "Rename a space or a group chat, set a space's description and guidelines, or turn a \
conversation's history on or off. Pass only what changes; an empty description or guidelines clears it.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": exact,
          "name": { "type": "string", "description": "The new name." },
          "description": { "type": "string", "description": "The space's new description." },
          "guidelines": { "type": "string", "description": "The space's new guidelines." },
          "history": { "type": "boolean", "description": "true keeps messages, false lets them go after a day." }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "set_my_status",
      "title": "Set the user's status",
      "description": "Change how the user shows in Google Chat: presence, the custom status, or Do Not Disturb. \
Pass only what changes. Working sets presence by itself as the user goes idle or comes back, so a presence \
set here lasts until then.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "presence": { "type": "string", "enum": ["active", "idle", "away"], "description": "away shows the user away whatever they do." },
          "status_text": { "type": "string", "description": "The custom status text, such as \"In a workshop\"." },
          "status_emoji": { "type": "string", "description": "One emoji beside the status." },
          "status_until": { "type": "string", "description": "When the status clears: a local date or time such as 2026-11-01T17:00. Default a week." },
          "clear_status": { "type": "boolean", "description": "true clears the custom status." },
          "dnd_minutes": { "type": "integer", "description": "Turn Do Not Disturb on for this many minutes." },
          "dnd_until": { "type": "string", "description": "Turn Do Not Disturb on until this local date or time." },
          "dnd_off": { "type": "boolean", "description": "true turns Do Not Disturb off." }
        },
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "set_dnd_schedules",
      "title": "Set Do Not Disturb schedules",
      "description": "Replace every Do Not Disturb schedule of the user: notifications are muted from `start` to \
`end` on the days given (an `end` at or before `start` runs into the next day). Read them with my_status first and \
pass the whole list, changed; an empty list removes them all.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "schedules": {
            "type": "array",
            "items": {
              "type": "object",
              "properties": {
                "days": { "type": "array", "items": { "type": "string" }, "description": "Days it starts on: mon, tue, wed, thu, fri, sat, sun." },
                "start": { "type": "string", "description": "Start time, 24-hour HH:MM." },
                "end": { "type": "string", "description": "End time, 24-hour HH:MM." },
                "enabled": { "type": "boolean", "description": "Default true." }
              },
              "required": ["days", "start", "end"],
              "additionalProperties": false
            }
          },
          "time_zone": { "type": "string", "description": "\"device\" to follow this computer's time zone, or an IANA zone such as America/New_York. Default: as it is now." }
        },
        "required": ["schedules"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
  ]);
  tools
}

/// The answer of a write tool while sending is off; `None` for a tool that may run.
fn refusal(name: &str, allow_send: bool) -> Option<Value> {
  (WRITES.contains(&name) && !allow_send).then(|| answer(Err(SENDING_OFF.into())))
}

/// Runs a tool. `None` when there is no tool of that name.
pub(super) async fn call(engine: &Arc<Engine>, allow_send: bool, name: &str, arguments: Value) -> Option<Value> {
  if let Some(refused) = refusal(name, allow_send) {
    return Some(refused);
  }
  let outcome = match name {
    "conversation_details" => conversation_details(engine, arguments).await,
    "hidden_conversations" => hidden_conversations(engine, &arguments),
    "sidebar_sections" => sidebar_sections(engine, &arguments),
    "my_status" => my_status(engine, &arguments).await,
    "conversation_settings" => conversation_settings(engine, arguments).await,
    "block_conversation" => block_conversation(engine, arguments).await,
    "leave_conversation" => leave_conversation(engine, arguments).await,
    "delete_space" => delete_space(engine, arguments).await,
    "edit_section" => edit_section(engine, arguments).await,
    "delete_section" => delete_section(engine, arguments).await,
    "start_chat" => start_chat(engine, arguments).await,
    "create_space" => create_space(engine, arguments).await,
    "add_members" => add_members(engine, arguments).await,
    "remove_member" => remove_member(engine, arguments).await,
    "set_member_role" => set_member_role(engine, arguments).await,
    "edit_space" => edit_space(engine, arguments).await,
    "set_my_status" => set_my_status(engine, arguments).await,
    "set_dnd_schedules" => set_dnd_schedules(engine, arguments).await,
    _ => return None,
  };
  Some(answer(outcome))
}

// ---- Arguments ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConversationArgs {
  conversation: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Level {
  All,
  Main,
  Mentions,
  Off,
}

impl Level {
  const fn notify(self) -> Notify {
    match self {
      Self::All => Notify::All,
      Self::Main => Notify::MainConversations,
      Self::Mentions => Notify::Mentions,
      Self::Off => Notify::Off,
    }
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsArgs {
  conversation: String,
  #[serde(default, deserialize_with = "loose_switch")]
  pinned: Option<bool>,
  #[serde(default, deserialize_with = "loose_switch")]
  muted: Option<bool>,
  #[serde(default)]
  notify: Option<Level>,
  #[serde(default, deserialize_with = "loose_switch")]
  hidden: Option<bool>,
  #[serde(default, deserialize_with = "loose_text")]
  section: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlockArgs {
  conversation: String,
  #[serde(default, deserialize_with = "loose_switch")]
  blocked: Option<bool>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
  Create,
  Rename,
  Move,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
  Up,
  Down,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SectionArgs {
  action: Action,
  #[serde(default, deserialize_with = "loose_text")]
  section: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  name: Option<String>,
  #[serde(default)]
  direction: Option<Direction>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteSectionArgs {
  section: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartArgs {
  #[serde(deserialize_with = "names")]
  people: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpaceArgs {
  name: String,
  #[serde(default, deserialize_with = "loose_text")]
  emoji: Option<String>,
  #[serde(default, deserialize_with = "names")]
  people: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddArgs {
  conversation: String,
  #[serde(deserialize_with = "names")]
  people: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemberArgs {
  conversation: String,
  person: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
  Owner,
  Manager,
  Member,
}

impl Role {
  const fn role(self) -> MemberRole {
    match self {
      Self::Owner => MemberRole::Owner,
      Self::Manager => MemberRole::Manager,
      Self::Member => MemberRole::Member,
    }
  }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleArgs {
  conversation: String,
  person: String,
  role: Role,
}

/// `description` and `guidelines` keep an empty text, which clears them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditSpaceArgs {
  conversation: String,
  #[serde(default, deserialize_with = "loose_text")]
  name: Option<String>,
  #[serde(default)]
  description: Option<String>,
  #[serde(default)]
  guidelines: Option<String>,
  #[serde(default, deserialize_with = "loose_switch")]
  history: Option<bool>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PresenceArg {
  Active,
  Idle,
  Away,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusArgs {
  #[serde(default)]
  presence: Option<PresenceArg>,
  #[serde(default, deserialize_with = "loose_text")]
  status_text: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  status_emoji: Option<String>,
  #[serde(default, deserialize_with = "loose_text")]
  status_until: Option<String>,
  #[serde(default, deserialize_with = "loose_flag")]
  clear_status: bool,
  #[serde(default, deserialize_with = "loose_count")]
  dnd_minutes: Option<usize>,
  #[serde(default, deserialize_with = "loose_text")]
  dnd_until: Option<String>,
  #[serde(default, deserialize_with = "loose_flag")]
  dnd_off: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum DayArg {
  Number(u8),
  Name(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScheduleArg {
  days: Vec<DayArg>,
  start: String,
  end: String,
  #[serde(default, deserialize_with = "loose_switch")]
  enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SchedulesArgs {
  schedules: Vec<ScheduleArg>,
  #[serde(default, deserialize_with = "loose_text")]
  time_zone: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
  One(String),
  Many(Vec<String>),
}

/// People as a list, or as one text with commas or semicolons between them.
fn names<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
  let texts = match OneOrMany::deserialize(deserializer)? {
    OneOrMany::One(one) => vec![one],
    OneOrMany::Many(many) => many,
  };
  Ok(
    texts
      .iter()
      .flat_map(|text| text.split([',', ';', '\n']))
      .map(str::trim)
      .filter(|name| !name.is_empty())
      .map(str::to_string)
      .collect(),
  )
}

// ---- Words for things ----

/// Every conversation, the hidden and blocked ones included, most recently active first.
fn everything(engine: &Engine) -> Vec<(Group, String)> {
  let mut all = engine.directory();
  all.extend(engine.set_aside());
  all.sort_by_key(|(group, _)| Reverse(group.sort_time));
  all
}

/// Why a write did not happen: a refusal in its own words, anything else as Google Chat's failure.
fn cause(error: &anyhow::Error) -> String {
  if error.is::<Refused>() || error.is::<Gone>() {
    error.to_string()
  } else {
    format!("Google Chat did not take it ({error:#}). Try again in a moment.")
  }
}

fn unchanged(error: &anyhow::Error) -> String {
  format!("Nothing was changed. {}", cause(error))
}

/// Why a read did not answer.
fn unread(error: anyhow::Error) -> String {
  if error.is::<Refused>() || error.is::<Gone>() {
    error.to_string()
  } else {
    offline(error)
  }
}

/// A conversation for a write: its exact id or full name, hidden and blocked ones included.
fn exactly(engine: &Engine, reference: &str) -> Result<Group, String> {
  resolve(&everything(engine), reference, true).map_err(|why| format!("Nothing was changed. {why}"))
}

/// One step of a write of several. On a failure, the answer says what was done before it and what was not.
fn step(done: &mut Vec<String>, result: anyhow::Result<()>, what: String) -> Result<(), String> {
  match result {
    Ok(()) => {
      done.push(what);
      Ok(())
    },
    Err(error) if done.is_empty() => Err(unchanged(&error)),
    Err(error) => Err(format!(
      "Only this was changed: {}. The rest was not: {}",
      done.join(", "),
      cause(&error)
    )),
  }
}

fn person_text(user: &User) -> String {
  if user.email.is_empty() {
    user.name.clone()
  } else {
    format!("{} <{}>", user.name, user.email)
  }
}

/// The one person `reference` names among `people`: their id, email, or full name, in any case. Nothing less is
/// taken; otherwise the answer lists the closest people.
fn person<'a>(people: &'a [User], reference: &str) -> Result<&'a User, String> {
  let reference = reference.trim();
  if reference.is_empty() {
    return Err("A person is empty. Pass a full name or an email.".into());
  }
  let lower = reference.to_lowercase();
  let by_id = people
    .iter()
    .find(|user| user.id == reference || (!user.email.is_empty() && user.email.to_lowercase() == lower));
  if let Some(user) = by_id {
    return Ok(user);
  }
  let named: Vec<&User> = people.iter().filter(|user| user.name.to_lowercase() == lower).collect();
  if let [one] = named.as_slice() {
    return Ok(one);
  }
  let candidates = if named.is_empty() {
    let mut fuzzy = Fuzzy::new(reference);
    let mut hits: Vec<(u32, &User)> = people
      .iter()
      .filter_map(|user| {
        let score = fuzzy.score(&user.name).into_iter().chain(fuzzy.score(&user.email)).max();
        score.map(|score| (score, user))
      })
      .collect();
    hits.sort_by_key(|(score, _)| Reverse(*score));
    hits.into_iter().map(|(_, user)| user).collect()
  } else {
    named
  };
  if candidates.is_empty() {
    return Err(format!("No one matches \"{reference}\". Pass the person's full name or email."));
  }
  let mut text = format!("\"{reference}\" does not name one person. Pass one of these emails or full names:");
  for user in candidates.iter().take(8) {
    let _ = write!(text, "\n- {}", person_text(user));
  }
  Err(text)
}

/// Each of `references` among the people the user can start a chat with.
fn chosen(engine: &Engine, references: &[String]) -> Result<Vec<User>, String> {
  let people = engine.people();
  let mut picked: Vec<User> = Vec::with_capacity(references.len());
  for reference in references {
    let user = person(&people, reference)?;
    if !picked.iter().any(|held| held.id == user.id) {
      picked.push(user.clone());
    }
  }
  Ok(picked)
}

fn names_text(people: &[User]) -> String {
  people.iter().map(|user| user.name.as_str()).collect::<Vec<_>>().join(", ")
}

fn section_id_text(id: &SectionId) -> String {
  match id {
    SectionId::Dms => "dms".into(),
    SectionId::Spaces => "spaces".into(),
    SectionId::Apps => "apps".into(),
    SectionId::Custom(key) => format!("section/{key}"),
  }
}

fn section_name(section: &SidebarSection) -> &str {
  match section.id {
    SectionId::Dms => "Direct messages",
    SectionId::Spaces => "Spaces",
    SectionId::Apps => "Apps",
    SectionId::Custom(_) => &section.name,
  }
}

/// The built-in section a conversation of this kind sits in when it is in none of the user's own.
const fn kind_section(kind: GroupKind) -> (SectionId, &'static str) {
  match kind {
    GroupKind::Dm | GroupKind::GroupDm => (SectionId::Dms, "Direct messages"),
    GroupKind::Space => (SectionId::Spaces, "Spaces"),
    GroupKind::App => (SectionId::Apps, "Apps"),
  }
}

/// The section `reference` names: its id or its name, in any case.
fn find_section<'a>(sections: &'a [SidebarSection], reference: &str) -> Result<&'a SidebarSection, String> {
  let reference = reference.trim();
  let lower = reference.to_lowercase();
  let found: Vec<&SidebarSection> = sections
    .iter()
    .filter(|section| section_id_text(&section.id) == reference || section_name(section).to_lowercase() == lower)
    .collect();
  let listing = |mut text: String, shown: &mut dyn Iterator<Item = &SidebarSection>| {
    for section in shown {
      let _ = write!(text, "\n- {} ({})", section_name(section), section_id_text(&section.id));
    }
    text
  };
  match found.as_slice() {
    [one] => Ok(one),
    [] if sections.is_empty() => Err("The sidebar's sections are not loaded yet. Try again in a moment.".into()),
    [] => Err(listing(
      format!("No sidebar section is named \"{reference}\". The sections are:"),
      &mut sections.iter(),
    )),
    found => Err(listing(
      format!("\"{reference}\" names more than one section. Pass one of these ids:"),
      &mut found.iter().copied(),
    )),
  }
}

/// Where `conversation_settings` moves a conversation: one of the user's sections, or back to the section of its
/// kind (`None`), with the section's name.
fn section_target(
  sections: &[SidebarSection],
  group: &Group,
  reference: &str,
) -> Result<(Option<String>, String), String> {
  let (home, home_name) = kind_section(group.kind);
  if reference.trim().eq_ignore_ascii_case("default") {
    return Ok((None, home_name.to_string()));
  }
  let section = find_section(sections, reference)?;
  match &section.id {
    SectionId::Custom(key) => Ok((Some(key.clone()), section.name.clone())),
    id if *id == home => Ok((None, home_name.to_string())),
    _ => Err(format!(
      "{} can only go to the user's own sections or back to {home_name}, not to {}.",
      label(group),
      section_name(section)
    )),
  }
}

fn placement_text(group: &Group) -> String {
  match &group.placement {
    Placement::ByKind => kind_section(group.kind).1.to_string(),
    Placement::Meeting => "Meetings".into(),
    Placement::Custom { name, .. } if name.is_empty() => "Section".into(),
    Placement::Custom { name, .. } => name.clone(),
  }
}

const fn notify_text(notify: Notify) -> &'static str {
  match notify {
    Notify::All => "every message",
    Notify::MainConversations => "new threads and mentions",
    Notify::Mentions => "mentions only",
    Notify::Off => "off",
  }
}

const fn role_text(role: MemberRole) -> &'static str {
  match role {
    MemberRole::Owner => "owner",
    MemberRole::Manager => "manager",
    MemberRole::Member => "member",
  }
}

const fn yes(flag: bool) -> &'static str {
  if flag { "yes" } else { "no" }
}

const DAYS: [&str; 7] = ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"];

/// A day as Google Chat numbers it, 1 Monday to 7 Sunday: the number, or a name or its first three letters or more.
fn day_number(day: &DayArg) -> Result<u8, String> {
  match day {
    DayArg::Number(number @ 1..=7) => Ok(*number),
    DayArg::Number(number) => Err(format!("{number} is not a day: 1 is Monday, 7 is Sunday.")),
    DayArg::Name(name) => {
      let lower = name.trim().to_lowercase();
      DAYS
        .iter()
        .position(|day| lower.len() >= 3 && day.starts_with(&lower))
        .and_then(|index| u8::try_from(index + 1).ok())
        .ok_or_else(|| format!("\"{name}\" is not a day. Pass mon, tue, wed, thu, fri, sat, or sun."))
    },
  }
}

const fn day_text(day: u8) -> &'static str {
  match day {
    1 => "Mon",
    2 => "Tue",
    3 => "Wed",
    4 => "Thu",
    5 => "Fri",
    6 => "Sat",
    7 => "Sun",
    _ => "?",
  }
}

/// A 24-hour `HH:MM` as minutes of the day.
fn minute_of(text: &str) -> Result<u16, String> {
  let wrong = || format!("\"{text}\" is not a time. Pass 24-hour HH:MM, such as 18:30.");
  let (hours, minutes) = text.trim().split_once(':').ok_or_else(wrong)?;
  let hours: u16 = hours.parse().map_err(|_| wrong())?;
  let minutes: u16 = minutes.parse().map_err(|_| wrong())?;
  if hours > 23 || minutes > 59 {
    return Err(wrong());
  }
  Ok(hours * 60 + minutes)
}

fn minute_text(minute: u16) -> String {
  format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn schedule_line(schedule: &DndSchedule) -> String {
  let days: Vec<&str> = schedule.days.iter().map(|day| day_text(*day)).collect();
  format!(
    "{} {}–{}, {}",
    days.join(" "),
    minute_text(schedule.start),
    minute_text(schedule.end),
    if schedule.enabled { "on" } else { "off" }
  )
}

fn now() -> Micros {
  jiff::Timestamp::now().as_microsecond()
}

// ---- Reads ----

async fn conversation_details(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: ConversationArgs = parse(arguments)?;
  let group = resolve(&everything(engine), &args.conversation, false)?;
  let info = engine.group_info(&group.id).await.map_err(unread)?;
  let me = engine.me().map_or_default(|me| me.id);
  let mut out = label(&group);
  out.push('\n');
  let _ = write!(
    out,
    "Pinned: {}. Muted: {}. Notifications: {}. Section: {}.",
    yes(group.pinned),
    yes(group.muted),
    notify_text(group.notify),
    placement_text(&group)
  );
  if group.hidden {
    out.push_str(" Hidden.");
  }
  if group.blocked {
    out.push_str(" Blocked.");
  }
  out.push('\n');
  if let Some(link) = conversation_link(&group.id) {
    let _ = writeln!(out, "Link: {link}");
  }
  if !info.description.is_empty() {
    let _ = writeln!(out, "Description: {}", info.description);
  }
  if !info.guidelines.is_empty() {
    let _ = writeln!(out, "Guidelines: {}", info.guidelines);
  }
  if let Some(history) = info.history {
    let _ = writeln!(out, "History: {}", if history { "on" } else { "off" });
  }
  let mut rights = Vec::new();
  if info.can_add {
    rights.push("add people");
  }
  if info.can_manage {
    rights.push("remove members and change roles");
  }
  if info.can_edit {
    rights.push("edit the name, description, and guidelines");
  }
  if info.can_set_history {
    rights.push("turn history on or off");
  }
  if group.can_delete {
    rights.push("delete the space");
  }
  if rights.is_empty() {
    out.push_str("The user can change none of its members or details.\n");
  } else {
    let _ = writeln!(out, "The user can: {}.", rights.join(", "));
  }
  let space = group.kind == GroupKind::Space;
  let _ = writeln!(
    out,
    "Members ({}){}:",
    info.members.len(),
    if space { ", owners first" } else { "" }
  );
  for member in &info.members {
    let _ = write!(out, "- {}", person_text(&member.user));
    if space {
      let _ = write!(out, " — {}", role_text(member.role));
    }
    if member.user.is_bot {
      out.push_str(" (app)");
    }
    if member.user.id == me {
      out.push_str(" (the user)");
    }
    out.push('\n');
  }
  Ok(keep_start(out, MAX_ANSWER))
}

fn hidden_conversations(engine: &Arc<Engine>, arguments: &Value) -> Result<String, String> {
  no_arguments("hidden_conversations", arguments)?;
  let mut aside = engine.set_aside();
  if aside.is_empty() {
    return Ok("No conversation is hidden or blocked.".into());
  }
  aside.sort_by_key(|(group, _)| Reverse(group.sort_time));
  let mut out = format!("{} hidden or blocked, most recently active first:\n", aside.len());
  for (group, _) in &aside {
    let _ = write!(out, "- {}", label(group));
    if group.hidden {
      out.push_str(", hidden");
    }
    if group.blocked {
      out.push_str(", blocked");
    }
    out.push('\n');
  }
  Ok(keep_start(out, MAX_ANSWER))
}

fn sidebar_sections(engine: &Arc<Engine>, arguments: &Value) -> Result<String, String> {
  no_arguments("sidebar_sections", arguments)?;
  let sections = engine.sections();
  if sections.is_empty() {
    return Ok("The sidebar's sections are not loaded yet. Try again in a moment.".into());
  }
  let listed = engine.directory();
  let held = |section: &SidebarSection| {
    listed
      .iter()
      .filter(|(group, _)| match (&group.placement, &section.id) {
        (Placement::Custom { id, .. }, SectionId::Custom(key)) => id == key,
        (Placement::ByKind, built_in) => kind_section(group.kind).0 == *built_in,
        _ => false,
      })
      .count()
  };
  let mut out = String::from("Sidebar sections, top to bottom:\n");
  for section in &sections {
    let count = held(section);
    let _ = write!(
      out,
      "- {} ({}) — {count} conversation{}",
      section_name(section),
      section_id_text(&section.id),
      if count == 1 { "" } else { "s" }
    );
    if matches!(section.id, SectionId::Custom(_)) {
      out.push_str(", the user's own");
    }
    out.push('\n');
  }
  Ok(out)
}

async fn my_status(engine: &Arc<Engine>, arguments: &Value) -> Result<String, String> {
  no_arguments("my_status", arguments)?;
  let (mine, schedules) = tokio::join!(engine.read_mine(), engine.dnd_schedules());
  let mine = mine.map_err(unread)?.unwrap_or_default();
  let now = now();
  let mut out = match engine.presence() {
    Some(Presence::Active) => "Presence: active.\n".to_string(),
    Some(Presence::Idle) => "Presence: idle (signed in, not at the computer).\n".to_string(),
    Some(Presence::Away) => "Presence: away.\n".to_string(),
    None => "Presence: not set yet.\n".to_string(),
  };
  match (mine.dnd_on(now), mine.dnd_until) {
    (false, _) => out.push_str("Do Not Disturb: off.\n"),
    (true, Some(until)) => {
      let _ = writeln!(out, "Do Not Disturb: on until {}.", stamp(until));
    },
    (true, None) => out.push_str("Do Not Disturb: on until turned off.\n"),
  }
  match mine.custom(now) {
    None => out.push_str("Status: none.\n"),
    Some((emoji, text)) => {
      let shown = format!("{emoji} {text}");
      let shown = shown.trim();
      let _ = write!(out, "Status: {shown}");
      if let Some(until) = mine.status_until {
        let _ = write!(out, ", until {}", stamp(until));
      }
      out.push_str(".\n");
    },
  }
  match schedules {
    Ok(schedules) => {
      let zone = if schedules.match_time_zone {
        "this computer's time zone".to_string()
      } else {
        schedules.time_zone.clone()
      };
      if schedules.schedules.is_empty() {
        let _ = writeln!(out, "Do Not Disturb schedules: none (time zone: {zone}).");
      } else {
        let _ = writeln!(out, "Do Not Disturb schedules (time zone: {zone}):");
        for schedule in &schedules.schedules {
          let _ = writeln!(out, "- {}", schedule_line(schedule));
        }
      }
    },
    Err(error) => {
      let _ = writeln!(out, "Do Not Disturb schedules: not read ({error:#}).");
    },
  }
  Ok(out)
}

// ---- Writes ----

async fn conversation_settings(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: SettingsArgs = parse(arguments)?;
  if args.pinned.is_none()
    && args.muted.is_none()
    && args.notify.is_none()
    && args.hidden.is_none()
    && args.section.is_none()
  {
    return Err("Nothing was changed: pass at least one of pinned, muted, notify, hidden, and section.".into());
  }
  let group = exactly(engine, &args.conversation)?;
  // The section is checked before anything changes.
  let section = match &args.section {
    Some(reference) => {
      Some(section_target(&engine.sections(), &group, reference).map_err(|why| format!("Nothing was changed. {why}"))?)
    },
    None => None,
  };
  let id = &group.id;
  let mut done = Vec::new();
  if let Some(hidden) = args.hidden {
    let what = if hidden { "hidden" } else { "shown again" };
    step(&mut done, engine.set_hidden(id, hidden).await, what.into())?;
  }
  if let Some(pinned) = args.pinned {
    let what = if pinned { "pinned" } else { "unpinned" };
    step(&mut done, engine.set_pinned(id, pinned).await, what.into())?;
  }
  if let Some(muted) = args.muted {
    let what = if muted { "muted" } else { "unmuted" };
    step(&mut done, engine.set_muted(id, muted).await, what.into())?;
  }
  if let Some(level) = args.notify {
    let notify = level.notify();
    let what = format!("notifications: {}", notify_text(notify));
    step(&mut done, engine.set_notify(id, notify).await, what)?;
  }
  if let Some((target, name)) = section {
    step(
      &mut done,
      engine.move_to_section(id, target).await,
      format!("in section {name}"),
    )?;
  }
  Ok(format!("{}: {}.", label(&group), done.join(", ")))
}

async fn block_conversation(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: BlockArgs = parse(arguments)?;
  let blocked = args.blocked.unwrap_or(true);
  let group = exactly(engine, &args.conversation)?;
  engine
    .set_blocked(&group.id, blocked)
    .await
    .map_err(|error| unchanged(&error))?;
  Ok(match (blocked, group.kind) {
    (true, GroupKind::Space) => format!("Blocked {} and left it.", label(&group)),
    (true, _) => format!("Blocked {}.", label(&group)),
    (false, _) => format!("Unblocked {}.", label(&group)),
  })
}

async fn leave_conversation(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: ConversationArgs = parse(arguments)?;
  let group = exactly(engine, &args.conversation)?;
  engine.leave(&group.id).await.map_err(|error| unchanged(&error))?;
  Ok(format!("Left {}.", label(&group)))
}

async fn delete_space(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: ConversationArgs = parse(arguments)?;
  let group = exactly(engine, &args.conversation)?;
  engine.delete_conversation(&group.id).await.map_err(|error| unchanged(&error))?;
  Ok(format!("Deleted {} for every member.", label(&group)))
}

async fn edit_section(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: SectionArgs = parse(arguments)?;
  let sections = engine.sections();
  let section = || {
    let reference = args.section.as_deref().ok_or("Nothing was changed: pass `section`.")?;
    find_section(&sections, reference).map_err(|why| format!("Nothing was changed. {why}"))
  };
  let (write, done) = match args.action {
    Action::Create => {
      let name = args.name.clone().ok_or("Nothing was changed: `create` needs `name`.")?;
      let done = format!("Created the section \"{name}\" at the bottom of the sidebar.");
      (SectionWrite::Create(name), done)
    },
    Action::Rename => {
      let name = args.name.clone().ok_or("Nothing was changed: `rename` needs `name`.")?;
      let section = section()?;
      let SectionId::Custom(key) = &section.id else {
        return Err(format!(
          "Nothing was changed. {} is built in and keeps its name.",
          section_name(section)
        ));
      };
      let done = format!("Renamed the section {} to \"{name}\".", section_name(section));
      (SectionWrite::Rename { id: key.clone(), name }, done)
    },
    Action::Move => {
      let direction = args
        .direction
        .ok_or("Nothing was changed: `move` needs `direction`, up or down.")?;
      let section = section()?;
      let up = matches!(direction, Direction::Up);
      let done = format!(
        "Moved the section {} one place {}.",
        section_name(section),
        if up { "up" } else { "down" }
      );
      (SectionWrite::Move { id: section.id.clone(), up }, done)
    },
  };
  engine.change_sections(&write, false).await.map_err(|error| unchanged(&error))?;
  Ok(done)
}

async fn delete_section(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: DeleteSectionArgs = parse(arguments)?;
  let sections = engine.sections();
  let section = find_section(&sections, &args.section).map_err(|why| format!("Nothing was changed. {why}"))?;
  let SectionId::Custom(key) = &section.id else {
    return Err(format!(
      "Nothing was changed. {} is built in and cannot be deleted.",
      section_name(section)
    ));
  };
  engine
    .change_sections(&SectionWrite::Delete(key.clone()), false)
    .await
    .map_err(|error| unchanged(&error))?;
  Ok(format!(
    "Deleted the section {}; its conversations went back to the sections of their kind.",
    section_name(section)
  ))
}

/// The answer naming a conversation `start_chat` or `create_space` opened.
fn opened(engine: &Engine, id: &crate::model::GroupId, fallback: &str) -> String {
  everything(engine)
    .into_iter()
    .find(|(group, _)| group.id == *id)
    .map_or_else(|| fallback.to_string(), |(group, _)| label(&group))
}

async fn start_chat(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: StartArgs = parse(arguments)?;
  if args.people.is_empty() {
    return Err("Nothing was started: pass at least one person in `people`.".into());
  }
  let people = chosen(engine, &args.people).map_err(|why| format!("Nothing was started. {why}"))?;
  let ids = people.iter().map(|user| user.id.clone()).collect();
  let id = engine
    .create_chat(ids)
    .await
    .map_err(|error| format!("Nothing was started. {}", cause(&error)))?;
  Ok(format!(
    "Opened the chat {}. send_message writes to it.",
    opened(engine, &id, &names_text(&people))
  ))
}

async fn create_space(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: SpaceArgs = parse(arguments)?;
  let name = args.name.trim();
  if name.is_empty() {
    return Err("Nothing was created: `name` is empty.".into());
  }
  let people = chosen(engine, &args.people).map_err(|why| format!("Nothing was created. {why}"))?;
  let ids = people.iter().map(|user| user.id.clone()).collect();
  let id = engine
    .create_space(name, args.emoji, ids)
    .await
    .map_err(|error| format!("Nothing was created. {}", cause(&error)))?;
  let invited = if people.is_empty() {
    String::new()
  } else {
    format!(", inviting {}", names_text(&people))
  };
  Ok(format!("Created the space {}{invited}.", opened(engine, &id, name)))
}

async fn add_members(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: AddArgs = parse(arguments)?;
  if args.people.is_empty() {
    return Err("Nothing was changed: pass at least one person in `people`.".into());
  }
  let group = exactly(engine, &args.conversation)?;
  let people = chosen(engine, &args.people).map_err(|why| format!("Nothing was changed. {why}"))?;
  let ids = people.iter().map(|user| user.id.clone()).collect();
  engine
    .change_info(&group.id, &InfoWrite::Add(ids), false)
    .await
    .map_err(|error| unchanged(&error))?;
  Ok(format!("Added {} to {}.", names_text(&people), label(&group)))
}

/// The conversation and the member a member write names.
async fn member_of(engine: &Arc<Engine>, conversation: &str, reference: &str) -> Result<(Group, User), String> {
  let group = exactly(engine, conversation)?;
  let info = engine
    .group_info(&group.id)
    .await
    .map_err(|error| format!("Nothing was changed: the members did not load. {}", unread(error)))?;
  let members: Vec<User> = info.members.iter().map(|member| member.user.clone()).collect();
  let user = person(&members, reference)
    .map_err(|why| format!("Nothing was changed. {why}"))?
    .clone();
  Ok((group, user))
}

async fn remove_member(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: MemberArgs = parse(arguments)?;
  let (group, user) = member_of(engine, &args.conversation, &args.person).await?;
  engine
    .change_info(&group.id, &InfoWrite::Remove(user.id.clone()), false)
    .await
    .map_err(|error| unchanged(&error))?;
  Ok(format!("Removed {} from {}.", user.name, label(&group)))
}

async fn set_member_role(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: RoleArgs = parse(arguments)?;
  let (group, user) = member_of(engine, &args.conversation, &args.person).await?;
  let role = args.role.role();
  engine
    .change_info(&group.id, &InfoWrite::Role(user.id.clone(), role), false)
    .await
    .map_err(|error| unchanged(&error))?;
  Ok(format!("{} is now {} of {}.", user.name, role_text(role), label(&group)))
}

async fn edit_space(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: EditSpaceArgs = parse(arguments)?;
  if args.name.is_none() && args.description.is_none() && args.guidelines.is_none() && args.history.is_none() {
    return Err("Nothing was changed: pass at least one of name, description, guidelines, and history.".into());
  }
  let group = exactly(engine, &args.conversation)?;
  // Description and guidelines are saved together: the one not given stays as it is.
  let details = if args.description.is_some() || args.guidelines.is_some() {
    let held = if args.description.is_none() || args.guidelines.is_none() {
      Some(
        engine
          .group_info(&group.id)
          .await
          .map_err(|error| format!("Nothing was changed: the space's details did not load. {}", unread(error)))?,
      )
    } else {
      None
    };
    let kept = |given: Option<String>, held: Option<&String>| given.or_else(|| held.cloned()).unwrap_or_default();
    Some(InfoWrite::Details {
      description: kept(args.description, held.as_ref().map(|info| &info.description)),
      guidelines: kept(args.guidelines, held.as_ref().map(|info| &info.guidelines)),
    })
  } else {
    None
  };
  let id = &group.id;
  let mut done = Vec::new();
  if let Some(name) = args.name {
    let what = format!("renamed to \"{name}\"");
    step(&mut done, engine.change_info(id, &InfoWrite::Rename(name), false).await, what)?;
  }
  if let Some(details) = details {
    let what = "description and guidelines saved".to_string();
    step(&mut done, engine.change_info(id, &details, false).await, what)?;
  }
  if let Some(on) = args.history {
    let what = format!("history turned {}", if on { "on" } else { "off" });
    step(&mut done, engine.change_info(id, &InfoWrite::History(on), false).await, what)?;
  }
  Ok(format!("{}: {}.", label(&group), done.join(", ")))
}

/// What `set_my_status` does to Do Not Disturb, checked before anything changes.
fn dnd_choice(minutes: Option<usize>, until: Option<&str>, off: bool, now: Micros) -> Result<Option<DndFor>, String> {
  match (minutes, until, off) {
    (None, None, false) => Ok(None),
    (Some(0), None, false) => Err("Nothing was changed: `dnd_minutes` has to be 1 or more.".into()),
    (Some(minutes), None, false) => {
      let minutes = i64::try_from(minutes).map_err(|_| "Nothing was changed: `dnd_minutes` is too large.")?;
      Ok(Some(DndFor::For(minutes.saturating_mul(60_000_000))))
    },
    (None, Some(until), false) => {
      let at = cursor(until).map_err(|why| format!("Nothing was changed. {why}"))?;
      if at <= now {
        return Err(format!("Nothing was changed: {until} has already passed."));
      }
      Ok(Some(DndFor::For(at - now)))
    },
    (None, None, true) => Ok(Some(DndFor::Off)),
    _ => Err("Nothing was changed: pass only one of dnd_minutes, dnd_until, and dnd_off.".into()),
  }
}

async fn set_my_status(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: StatusArgs = parse(arguments)?;
  let now = now();
  let dnd = dnd_choice(args.dnd_minutes, args.dnd_until.as_deref(), args.dnd_off, now)?;
  let writes_status = args.status_text.is_some() || args.status_emoji.is_some();
  if args.clear_status && (writes_status || args.status_until.is_some()) {
    return Err("Nothing was changed: clear_status takes no status_text, status_emoji, or status_until.".into());
  }
  if args.status_until.is_some() && !writes_status {
    return Err("Nothing was changed: status_until needs status_text or status_emoji.".into());
  }
  let until = match args.status_until.as_deref() {
    Some(text) => {
      let at = cursor(text).map_err(|why| format!("Nothing was changed. {why}"))?;
      if at <= now {
        return Err(format!("Nothing was changed: {text} has already passed."));
      }
      Some(at)
    },
    None => None,
  };
  if args.presence.is_none() && !writes_status && !args.clear_status && dnd.is_none() {
    return Err("Nothing was changed: pass presence, a status, clear_status, or a Do Not Disturb change.".into());
  }
  let mut done = Vec::new();
  if let Some(presence) = args.presence {
    let (presence, what) = match presence {
      PresenceArg::Active => (Presence::Active, "shown as active"),
      PresenceArg::Idle => (Presence::Idle, "shown as idle"),
      PresenceArg::Away => (Presence::Away, "shown as away"),
    };
    step(&mut done, engine.set_presence(presence).await, what.into())?;
  }
  if args.clear_status {
    let result = engine.set_status(String::new(), String::new(), None).await;
    step(&mut done, result, "status cleared".into())?;
  } else if writes_status {
    let text = args.status_text.unwrap_or_default();
    let emoji = args.status_emoji.unwrap_or_default();
    let what = until.map_or_else(
      || "status set for a week".to_string(),
      |at| format!("status set until {}", stamp(at)),
    );
    step(&mut done, engine.set_status(emoji, text, until).await, what)?;
  }
  if let Some(choice) = dnd {
    let what = match choice {
      DndFor::Off => "Do Not Disturb off".to_string(),
      DndFor::For(span) => format!("Do Not Disturb on until {}", stamp(now + span)),
    };
    step(&mut done, engine.set_dnd(choice).await, what)?;
  }
  let mut text = done.join(", ");
  if let Some(first) = text.get(..1) {
    text.replace_range(..1, &first.to_uppercase());
  }
  Ok(format!("{text}."))
}

/// The schedules `set_dnd_schedules` saves, checked before anything changes.
fn schedules_of(rows: &[ScheduleArg]) -> Result<Vec<DndSchedule>, String> {
  rows
    .iter()
    .map(|row| {
      if row.days.is_empty() {
        return Err("Nothing was changed: a schedule has no days.".to_string());
      }
      let mut days = row
        .days
        .iter()
        .map(day_number)
        .collect::<Result<Vec<u8>, String>>()
        .map_err(|why| format!("Nothing was changed. {why}"))?;
      days.sort_unstable();
      days.dedup();
      Ok(DndSchedule {
        days,
        start: minute_of(&row.start).map_err(|why| format!("Nothing was changed. {why}"))?,
        end: minute_of(&row.end).map_err(|why| format!("Nothing was changed. {why}"))?,
        enabled: row.enabled.unwrap_or(true),
      })
    })
    .collect()
}

async fn set_dnd_schedules(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: SchedulesArgs = parse(arguments)?;
  let schedules = schedules_of(&args.schedules)?;
  let (match_time_zone, time_zone) = match args.time_zone.as_deref() {
    Some(zone) if zone.eq_ignore_ascii_case("device") => (true, String::new()),
    Some(zone) => {
      if jiff::tz::TimeZone::get(zone).is_err() {
        return Err(format!(
          "Nothing was changed: \"{zone}\" is not a time zone. Pass \"device\" or an IANA zone such as America/New_York."
        ));
      }
      (false, zone.to_string())
    },
    None => {
      let held = engine
        .dnd_schedules()
        .await
        .map_err(|error| format!("Nothing was changed: the schedules' time zone did not load. {}", unread(error)))?;
      (held.match_time_zone, held.time_zone)
    },
  };
  let count = schedules.len();
  engine
    .save_dnd(DndSchedules { match_time_zone, time_zone, schedules })
    .await
    .map_err(|error| unchanged(&error))?;
  Ok(match count {
    0 => "Removed every Do Not Disturb schedule.".to_string(),
    1 => "Saved 1 Do Not Disturb schedule.".to_string(),
    count => format!("Saved {count} Do Not Disturb schedules."),
  })
}

#[cfg(test)]
mod tests {
  use super::{
    AddArgs, BlockArgs, DayArg, EditSpaceArgs, READS, SettingsArgs, StatusArgs, WRITES, day_number, dnd_choice,
    find_section, list, minute_of, minute_text, owns, parse, person, schedules_of, section_target,
  };
  use crate::model::{DndFor, Group, GroupId, GroupKind, Notify, Placement, SectionId, SidebarSection, User};
  use serde_json::json;

  #[tokio::test]
  async fn agent_refusals_stay_english_alongside_a_localized_ui() {
    let refused = || anyhow::Error::new(super::Refused(crate::tr!("engine.remove_self").into()));
    let session = crate::model::SignOutReason::Service("Google Chat");
    let account_language = crate::language::tag();
    crate::language::display_in("pt-BR", async {
      let agent = crate::mcp::for_agent(async {
        tokio::task::yield_now().await;
        assert_eq!(crate::language::tag(), account_language);
        assert_eq!(
          super::unchanged(&refused()),
          "Nothing was changed. Leave the conversation to remove yourself."
        );
        assert_eq!(super::unread(refused()), "Leave the conversation to remove yourself.");
        let wrapped = anyhow::Error::new(session.clone()).context("get_group");
        assert!(super::cause(&wrapped).contains("get_group: Google Chat asks you to sign in again."));
      });
      let ui = async {
        assert_eq!(refused().to_string(), "Para deixar de ser membro, saia da conversa.");
        tokio::task::yield_now().await;
        assert_eq!(session.to_string(), "O Google Chat pede que você faça login novamente.");
      };
      tokio::join!(agent, ui);
      assert_eq!(refused().to_string(), "Para deixar de ser membro, saia da conversa.");
    })
    .await;
  }

  fn user(id: &str, name: &str, email: &str) -> User {
    User {
      id: id.into(),
      name: name.into(),
      email: email.into(),
      ..User::default()
    }
  }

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
      sort_time: 0,
      last_read_time: 0,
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

  fn sections() -> Vec<SidebarSection> {
    vec![
      SidebarSection { id: SectionId::Dms, name: String::new() },
      SidebarSection {
        id: SectionId::Custom("k1".into()),
        name: "Launch".into(),
      },
      SidebarSection {
        id: SectionId::Spaces,
        name: String::new(),
      },
    ]
  }

  fn names(tools: &[serde_json::Value]) -> Vec<&str> {
    tools.iter().filter_map(|tool| tool["name"].as_str()).collect()
  }

  #[test]
  fn writes_are_listed_only_while_sending_is_allowed() {
    assert_eq!(names(&list(false)), READS);
    let all = list(true);
    assert_eq!(names(&all), READS.iter().chain(WRITES.iter()).copied().collect::<Vec<_>>());
    for tool in &all {
      let name = tool["name"].as_str().unwrap();
      assert!(owns(name), "{name}");
      let read = tool["annotations"]["readOnlyHint"].as_bool().unwrap();
      assert_eq!(read, READS.contains(&name), "{name}");
    }
    for destructive in [
      "block_conversation",
      "leave_conversation",
      "delete_space",
      "delete_section",
      "remove_member",
    ] {
      let tool = all.iter().find(|tool| tool["name"] == destructive).unwrap();
      assert_eq!(tool["annotations"]["destructiveHint"], true, "{destructive}");
    }
    assert!(!owns("send_message"));
  }

  #[test]
  fn a_write_is_refused_while_sending_is_off() {
    for name in WRITES {
      let refused = super::refusal(name, false).expect("refused");
      assert_eq!(refused["isError"], true, "{name}");
      assert!(super::refusal(name, true).is_none(), "{name}");
    }
    for name in READS {
      assert!(super::refusal(name, false).is_none(), "{name} reads while sending is off");
    }
  }

  #[test]
  fn arguments_parse_loosely_and_refuse_unknown_fields() {
    let args: SettingsArgs =
      parse(json!({ "conversation": "Field team", "pinned": "true", "notify": "mentions" })).unwrap();
    assert_eq!(args.pinned, Some(true));
    assert!(matches!(args.notify.map(super::Level::notify), Some(Notify::Mentions)));
    assert!(args.muted.is_none() && args.section.is_none());
    assert!(parse::<SettingsArgs>(json!({ "conversation": "x", "pin": true })).is_err());
    assert!(parse::<SettingsArgs>(json!({ "conversation": "x", "notify": "loud" })).is_err());
    let block: BlockArgs = parse(json!({ "conversation": "x" })).unwrap();
    assert_eq!(block.blocked, None);
    let add: AddArgs = parse(json!({ "conversation": "x", "people": "jpark@example.com, Riley Brooks" })).unwrap();
    assert_eq!(add.people, ["jpark@example.com", "Riley Brooks"]);
    let add: AddArgs = parse(json!({ "conversation": "x", "people": ["Jordan Park", " "] })).unwrap();
    assert_eq!(add.people, ["Jordan Park"]);
    let edit: EditSpaceArgs = parse(json!({ "conversation": "x", "description": "" })).unwrap();
    assert_eq!(edit.description.as_deref(), Some(""), "an empty description clears it");
    let status: StatusArgs = parse(json!({ "dnd_minutes": "30" })).unwrap();
    assert_eq!(status.dnd_minutes, Some(30));
  }

  #[test]
  fn a_person_is_named_exactly_or_listed() {
    let people = [
      user("1", "Jordan Park", "jpark@example.com"),
      user("2", "Riley Brooks", "riley@example.com"),
      user("3", "Riley Brooks", "rbrooks@example.com"),
    ];
    assert_eq!(person(&people, "JPARK@example.com").unwrap().id, "1");
    assert_eq!(person(&people, "jordan park").unwrap().id, "1");
    assert_eq!(person(&people, "3").unwrap().id, "3");
    let fuzzy = person(&people, "jor").unwrap_err();
    assert!(fuzzy.contains("Jordan Park <jpark@example.com>"), "{fuzzy}");
    let shared = person(&people, "Riley Brooks").unwrap_err();
    assert!(
      shared.contains("riley@example.com") && shared.contains("rbrooks@example.com"),
      "{shared}"
    );
    assert!(person(&people, "Casey").unwrap_err().starts_with("No one matches"));
    assert!(person(&people, " ").is_err());
  }

  #[test]
  fn sections_are_named_by_id_or_name() {
    let sections = sections();
    assert_eq!(find_section(&sections, "launch").unwrap().id, SectionId::Custom("k1".into()));
    assert_eq!(
      find_section(&sections, "section/k1").unwrap().id,
      SectionId::Custom("k1".into())
    );
    assert_eq!(find_section(&sections, "Direct messages").unwrap().id, SectionId::Dms);
    let missing = find_section(&sections, "Later").unwrap_err();
    assert!(missing.contains("Launch (section/k1)"), "{missing}");
    assert!(find_section(&[], "Launch").unwrap_err().contains("not loaded"));
  }

  #[test]
  fn a_conversation_goes_to_its_own_sections_or_home() {
    let sections = sections();
    let space = group(GroupKind::Space);
    assert_eq!(section_target(&sections, &space, "Launch").unwrap().0.as_deref(), Some("k1"));
    assert_eq!(
      section_target(&sections, &space, "default").unwrap(),
      (None, "Spaces".to_string())
    );
    assert_eq!(section_target(&sections, &space, "spaces").unwrap().0, None);
    assert!(
      section_target(&sections, &space, "dms").is_err(),
      "a space is never in Direct messages"
    );
    assert_eq!(section_target(&sections, &group(GroupKind::GroupDm), "dms").unwrap().0, None);
  }

  #[test]
  fn do_not_disturb_takes_one_choice() {
    let now = 1_000_000_000;
    assert_eq!(dnd_choice(None, None, false, now), Ok(None));
    assert_eq!(dnd_choice(Some(30), None, false, now), Ok(Some(DndFor::For(30 * 60_000_000))));
    assert_eq!(dnd_choice(None, None, true, now), Ok(Some(DndFor::Off)));
    assert!(dnd_choice(Some(0), None, false, now).is_err());
    assert!(dnd_choice(Some(5), None, true, now).is_err());
    assert!(
      dnd_choice(None, Some("1970-01-01"), false, i64::MAX).is_err(),
      "a time already passed"
    );
  }

  #[test]
  fn schedules_read_days_and_times() {
    assert_eq!(day_number(&DayArg::Name("Mon".into())), Ok(1));
    assert_eq!(day_number(&DayArg::Name("sunday".into())), Ok(7));
    assert_eq!(day_number(&DayArg::Number(3)), Ok(3));
    assert!(day_number(&DayArg::Name("s".into())).is_err());
    assert!(day_number(&DayArg::Number(8)).is_err());
    assert_eq!(minute_of("18:30"), Ok(1110));
    assert_eq!(minute_of("0:05"), Ok(5));
    assert!(minute_of("24:00").is_err());
    assert!(minute_of("6pm").is_err());
    assert_eq!(minute_text(1110), "18:30");
    let rows = parse::<super::SchedulesArgs>(json!({
      "schedules": [{ "days": ["fri", "mon", "mon"], "start": "18:00", "end": "09:00" }]
    }))
    .unwrap();
    let schedules = schedules_of(&rows.schedules).unwrap();
    assert_eq!(schedules[0].days, [1, 5]);
    assert_eq!((schedules[0].start, schedules[0].end, schedules[0].enabled), (1080, 540, true));
    let empty =
      parse::<super::SchedulesArgs>(json!({ "schedules": [{ "days": [], "start": "1:00", "end": "2:00" }] })).unwrap();
    assert!(schedules_of(&empty.schedules).is_err());
  }
}
