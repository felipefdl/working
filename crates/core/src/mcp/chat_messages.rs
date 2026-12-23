//! The chat tools that act on one message or on a conversation's read state, as the app's message toolbar and menu
//! and its call button do: edit, delete, react, who reacted, star, forward, press a card button, mark read or
//! unread, and start a meeting. A message is named by the #id `read_conversation` shows at its end; one the engine
//! does not hold and no read showed is refused with what to call first. Everything but `who_reacted` writes to the
//! account, is listed only while sending is allowed, and acts only on a conversation named by its id or full name.
#![allow(
  clippy::too_many_lines,
  clippy::needless_pass_by_value,
  clippy::option_if_let_else,
  reason = "tool schemas are verbose JSON, tools take their arguments by value, and answers read better as a match"
)]

use std::fmt::Write as _;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use super::chat::{Reads, SENDING_OFF, button_label, directory, find_message, label, mentions, offline, resolve};
use super::shared::{loose_flag, loose_switch, loose_text, parse, read_only, writes};
use crate::engine::{Carried, Engine};
use crate::model::{CardAction, Group, Message, Reaction, User, is_unicode_emoji};

/// The tools that only read: always listed.
const READS: [&str; 1] = ["who_reacted"];
/// The tools that write: listed and run only while sending is allowed.
const WRITES: [&str; 9] = [
  "edit_message",
  "delete_message",
  "react_to_message",
  "star_message",
  "forward_message",
  "click_card_button",
  "mark_read",
  "mark_unread",
  "start_meet",
];

/// Most emoji `who_reacted` reads when it is not given one.
const EMOJI_READ: usize = 10;

/// `call` runs a tool of this name.
pub(super) fn owns(name: &str) -> bool {
  READS.contains(&name) || WRITES.contains(&name)
}

const CONVERSATION: &str = "The conversation's id (dm/… or space/…) or its full name.";
const MESSAGE: &str =
  "The message: the #id read_conversation shows at its end (a reply's own #id inside a thread too).";

/// Tool descriptors: the reads always, the writes only when `allow_send` is true.
pub(super) fn list(allow_send: bool) -> Vec<Value> {
  let mut tools = vec![json!({
    "name": "who_reacted",
    "title": "Who reacted",
    "description": "List the people who reacted to a message, per emoji. read_conversation shows the reactions on a \
  message as {👍2 ❤️1}; this names who gave them. Read the conversation with read_conversation first.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "conversation": { "type": "string", "description": "The conversation's id (dm/… or space/…) or name." },
        "message": { "type": "string", "description": MESSAGE },
        "emoji": { "type": "string", "description": "Only this emoji, such as 👍, or a custom emoji's shortcode as read_conversation shows it, such as :launch-party:. Leave out for every emoji on the message." }
      },
      "required": ["conversation", "message"],
      "additionalProperties": false
    },
    "annotations": read_only(),
  })];
  if !allow_send {
    return tools;
  }
  tools.extend([
    json!({
      "name": "edit_message",
      "title": "Edit a message",
      "description": "Replace the text of a message the user sent. Everyone in the conversation sees the new text, \
marked edited. Only the user's own messages that have text can be edited. Read the conversation with \
read_conversation first and write the whole new text, not only the change.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION },
          "message": { "type": "string", "description": MESSAGE },
          "text": { "type": "string", "description": "The whole new text. Google Chat formatting works: *bold*, _italic_, `code`, and three backticks on the lines around a code block. To mention a member, write @ and their full name (@Jordan Park); in a space or a group chat, @all mentions everyone there. A custom emoji already in the message stays when its shortcode, such as :launch-party:, stays in the text exactly as read_conversation shows it." }
        },
        "required": ["conversation", "message", "text"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "delete_message",
      "title": "Delete a message",
      "description": "Delete a message the user sent, for everyone in the conversation. It cannot be undone: \
delete only what the user asked to delete. Only the user's own messages can be deleted.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION },
          "message": { "type": "string", "description": MESSAGE }
        },
        "required": ["conversation", "message"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "react_to_message",
      "title": "React to a message",
      "description": "Add an emoji reaction to a message as the user, or take one of the user's back with remove. \
Everyone in the conversation sees it.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION },
          "message": { "type": "string", "description": MESSAGE },
          "emoji": { "type": "string", "description": "The emoji itself, such as 👍, ❤️ or 😂, not its name. A custom emoji is its shortcode, such as :launch-party:; Working sends only one read_conversation shows on this message." },
          "remove": { "type": "boolean", "description": "Take the user's reaction back instead. Default false." }
        },
        "required": ["conversation", "message", "emoji"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "star_message",
      "title": "Star a message",
      "description": "Star a message, which lists it under Starred in Working, or unstar it with starred false. \
Only the user sees stars.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION },
          "message": { "type": "string", "description": MESSAGE },
          "starred": { "type": "boolean", "description": "False to unstar. Default true." }
        },
        "required": ["conversation", "message"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "forward_message",
      "title": "Forward a message",
      "description": "Forward a message to another conversation (or the same one) as the user, as a new message \
that carries it, with optional text of the user's own above it. The people there see it at once: forward only what \
the user asked for. Read the conversation the message is in with read_conversation first. To quote a message in a \
reply in its own conversation, call send_message with `quote` instead.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "from": { "type": "string", "description": "The conversation the message is in: its id or name." },
          "message": { "type": "string", "description": MESSAGE },
          "to": { "type": "string", "description": "Where it goes: the conversation's id (dm/… or space/…) or its full name." },
          "text": { "type": "string", "description": "Text to send with it, written as for send_message. Leave out to forward the message alone." }
        },
        "required": ["from", "message", "to"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }),
    json!({
      "name": "click_card_button",
      "title": "Press a card button",
      "description": "Press a button on an app's card, as the user. read_conversation shows a card as [card: …], its \
buttons that call the app back as [Label], and those that only open a link as Label: link. The app answers by \
changing that message or posting a new one: read the conversation again to see it.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION },
          "message": { "type": "string", "description": MESSAGE },
          "button": { "type": "string", "description": "The button's label, as read_conversation shows it in brackets." }
        },
        "required": ["conversation", "message", "button"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }),
    json!({
      "name": "mark_read",
      "title": "Mark a chat read",
      "description": "Mark a conversation read up to now, as opening it in Working does. Reading it with the other \
tools leaves it unread; this is the way to change that. Where read receipts are on, the others see it was read.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "mark_unread",
      "title": "Mark a chat unread",
      "description": "Mark a conversation unread, as \"Mark as unread\" does: from its newest message, or with `from` \
from that message on, so it and everything after it count as new.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION },
          "from": { "type": "string", "description": "The first message to count as new: its #id. Leave out for the newest message." }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "start_meet",
      "title": "Start a meeting in a chat",
      "description": "Start a Google Meet video meeting in a conversation and post its link there, as the call button \
of a chat does. The people there see the meeting at once; the user is not joined to it. For a meeting link in no \
conversation, call meet_create_meeting.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "conversation": { "type": "string", "description": CONVERSATION }
        },
        "required": ["conversation"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }),
  ]);
  tools
}

/// Runs a tool. `None` when there is no tool of that name.
pub(super) async fn call(
  engine: &Arc<Engine>,
  reads: &Reads,
  allow_send: bool,
  name: &str,
  arguments: Value,
) -> Option<Result<String, String>> {
  if WRITES.contains(&name) && !allow_send {
    return Some(Err(SENDING_OFF.into()));
  }
  Some(match name {
    "who_reacted" => who_reacted(engine, reads, arguments).await,
    "edit_message" => edit_message(engine, reads, arguments).await,
    "delete_message" => delete_message(engine, reads, arguments).await,
    "react_to_message" => react_to_message(engine, reads, arguments).await,
    "star_message" => star_message(engine, reads, arguments).await,
    "forward_message" => forward_message(engine, reads, arguments).await,
    "click_card_button" => click_card_button(engine, reads, arguments).await,
    "mark_read" => mark_read(engine, arguments).await,
    "mark_unread" => mark_unread(engine, reads, arguments).await,
    "start_meet" => start_meet(engine, arguments).await,
    _ => return None,
  })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageArgs {
  conversation: String,
  message: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WhoArgs {
  conversation: String,
  message: String,
  #[serde(default, deserialize_with = "loose_text")]
  emoji: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditArgs {
  conversation: String,
  message: String,
  text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReactArgs {
  conversation: String,
  message: String,
  emoji: String,
  #[serde(default, deserialize_with = "loose_flag")]
  remove: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StarArgs {
  conversation: String,
  message: String,
  #[serde(default, deserialize_with = "loose_switch")]
  starred: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForwardArgs {
  from: String,
  message: String,
  to: String,
  #[serde(default)]
  text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CardArgs {
  conversation: String,
  message: String,
  button: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConversationArgs {
  conversation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnreadArgs {
  conversation: String,
  #[serde(default, deserialize_with = "loose_text")]
  from: Option<String>,
}

// ---- Finding what a tool acts on ----

fn unchanged(why: String) -> String {
  format!("Nothing was changed. {why}")
}

/// A message reference as a model writes it: `#abc`, `abc`, with spaces around.
fn reference(text: &str) -> &str {
  text.trim().trim_start_matches('#').trim()
}

/// The message of `group` that `text` names, as the engine holds it or a read showed it. Refuses one being sent and a
/// notice of Google Chat, which nothing can be done to.
fn message_in(engine: &Engine, reads: &Reads, group: &Group, text: &str) -> Result<Arc<Message>, String> {
  usable(group, text, |id| find_message(engine, reads, &group.id, id))
}

/// The message `text` names, found with `find`, when something can be done to it.
fn usable(group: &Group, text: &str, find: impl FnOnce(&str) -> Option<Arc<Message>>) -> Result<Arc<Message>, String> {
  let id = reference(text);
  if id.is_empty() {
    return Err("`message` is empty. Pass the #id read_conversation shows at the end of the message.".into());
  }
  let Some(message) = find(id) else {
    return Err(format!(
      "No message #{id} of {} was read. Call read_conversation on that conversation, then pass the #id it shows at \
the end of the message.",
      label(group)
    ));
  };
  if message.pending {
    return Err(format!("#{id} is still being sent. Try again in a moment."));
  }
  if message.system {
    return Err(format!(
      "#{id} is a notice of Google Chat, not a message: nothing can be done to it."
    ));
  }
  Ok(message)
}

/// The conversation, by id or full name, and its message a write acts on; a refusal says nothing was changed.
fn target(engine: &Engine, reads: &Reads, conversation: &str, message: &str) -> Result<(Group, Arc<Message>), String> {
  let group = resolve(&directory(engine), conversation, true).map_err(unchanged)?;
  let message = message_in(engine, reads, &group, message).map_err(unchanged)?;
  Ok((group, message))
}

/// The signed-in user's id; empty before the account loads.
fn me(engine: &Engine) -> String {
  engine.me().map_or_default(|me| me.id)
}

/// Refuses a message the user did not write: only their own can be edited or deleted, as in the app.
fn own(message: &Message, me: &str, what: &str) -> Result<(), String> {
  if !me.is_empty() && message.sender_id == me {
    return Ok(());
  }
  let who = if message.sender_name.is_empty() {
    "someone else"
  } else {
    &message.sender_name
  };
  Err(format!(
    "Nothing was changed: #{} was written by {who}, and only the user's own messages can be {what}.",
    message.id
  ))
}

/// The emoji itself, not its name: `👍`, never `thumbsup` or `:+1:`.
fn emoji_of(text: &str) -> Result<&str, String> {
  let emoji = text.trim();
  if custom_shortcode(emoji) || is_unicode_emoji(emoji) {
    return Ok(emoji);
  }
  Err(format!(
    "Nothing was changed: \"{text}\" is not an emoji. Pass the emoji itself, such as 👍 or ❤️, not its name. A custom emoji is its shortcode, such as :launch-party:."
  ))
}

/// A custom emoji's shortcode, as Chat writes it: `:launch-party:`.
fn custom_shortcode(emoji: &str) -> bool {
  let Some(inner) = emoji.strip_prefix(':').and_then(|rest| rest.strip_suffix(':')) else {
    return false;
  };
  !inner.is_empty()
    && inner.chars().any(|c| c.is_ascii_alphabetic())
    && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The mentions of `text` in `group`; the members are asked for only when the text can hold one.
async fn mentions_in(engine: &Arc<Engine>, group: &Group, text: &str) -> Result<Vec<crate::model::Chip>, String> {
  if !text.contains('@') {
    return Ok(Vec::new());
  }
  let members = engine
    .members(&group.id)
    .await
    .map_err(|error| format!("the members of {} did not load ({error:#})", label(group)))?;
  Ok(mentions(text, group.kind, &members))
}

/// The button of a card on `message` labelled `button`, with its card's id and its action. Refuses a link, a button
/// that does nothing, and a label that names none or several.
fn card_button<'a>(message: &'a Message, button: &str) -> Result<(&'a str, &'a CardAction), String> {
  let wanted = button.trim().trim_start_matches('[').trim_end_matches(']').trim();
  if message.cards.is_empty() {
    return Err(format!("Nothing was changed: #{} has no card.", message.id));
  }
  let buttons: Vec<(&str, &crate::model::CardButton)> = message
    .cards
    .iter()
    .flat_map(|card| {
      card
        .sections
        .iter()
        .flat_map(|section| &section.buttons)
        .map(|button| (card.id.as_str(), button))
    })
    .collect();
  let named: Vec<_> = buttons
    .iter()
    .filter(|(_, button)| button_label(button).trim().eq_ignore_ascii_case(wanted))
    .collect();
  match named.as_slice() {
    [(card, button)] => match (&button.action, &button.url) {
      (Some(action), _) => Ok((card, action)),
      (None, Some(url)) => Err(format!(
        "Nothing was changed: \"{}\" only opens a link, {url}. Open it in a browser instead.",
        button_label(button)
      )),
      (None, None) => Err(format!(
        "Nothing was changed: \"{}\" does nothing when pressed.",
        button_label(button)
      )),
    },
    [] => {
      let pressable: Vec<String> = buttons
        .iter()
        .filter(|(_, button)| button.action.is_some())
        .map(|(_, button)| format!("[{}]", button_label(button)))
        .collect();
      let offer = if pressable.is_empty() {
        "Its card has no button that calls the app back.".to_string()
      } else {
        format!("Its buttons: {}.", pressable.join(" "))
      };
      Err(format!(
        "Nothing was changed: #{} has no button \"{wanted}\". {offer}",
        message.id
      ))
    },
    _ => Err(format!(
      "Nothing was changed: #{} has more than one button \"{wanted}\", and which one is meant is not clear.",
      message.id
    )),
  }
}

// ---- Tools ----

/// `reaction` with what Google Chat knows it by: as it is, else, for a custom emoji the engine's copy of the message
/// has only the shortcode of, as `seen`, the copy a read showed, has it. `None` when neither says which emoji it is.
fn known(reaction: Reaction, seen: Option<&Message>) -> Option<Reaction> {
  if reaction.is_known() {
    return Some(reaction);
  }
  let mut same = seen?
    .reactions
    .iter()
    .filter(|shown| shown.is_known() && shown.same_emoji(&reaction));
  let found = same.next()?;
  // Two custom emoji can share a shortcode: which one is meant is then not known either.
  same.next().is_none().then(|| found.clone())
}

/// Why an emoji `known` does not find is not sent.
fn unknown_emoji(emoji: &str, message: &Message) -> String {
  format!(
    "Working cannot tell which emoji {emoji} is on #{}. Call read_conversation again, then pass the emoji itself, \
such as 👍, or a custom emoji's shortcode it shows on the message.",
    message.id
  )
}

/// The emoji `who_reacted` asks about, each as it is written and as Google Chat knows it: `emoji`, else the first of
/// those on the message.
fn to_ask(message: &Message, seen: Option<&Message>, emoji: Option<&str>) -> Vec<(String, Option<Reaction>)> {
  let mut asked: Vec<Reaction> = message
    .reactions
    .iter()
    .filter(|reaction| emoji.is_none_or(|emoji| reaction.emoji == emoji))
    .take(EMOJI_READ)
    .cloned()
    .collect();
  if let Some(emoji) = emoji
    && asked.is_empty()
  {
    asked.push(Reaction::named(emoji));
  }
  asked
    .into_iter()
    .map(|reaction| (reaction.emoji.clone(), known(reaction, seen)))
    .collect()
}

/// The reaction `react_to_message` adds or takes back; `None` when the user already gave it.
fn to_change(message: &Message, seen: Option<&Message>, emoji: &str, remove: bool) -> Result<Option<Reaction>, String> {
  let mut same = message.reactions.iter().filter(|reaction| reaction.emoji == emoji);
  let existing = same.next();
  if same.next().is_some() {
    return Err(format!(
      "Nothing was changed: more than one reaction on #{} uses {emoji}.",
      message.id
    ));
  }
  let reaction = match (remove, existing) {
    (false, Some(held)) if held.mine => return Ok(None),
    (true, Some(held)) if held.mine => held.clone(),
    (true, _) => {
      return Err(format!("Nothing was changed: you have not reacted {emoji} to #{}.", message.id));
    },
    (false, held) => held.cloned().unwrap_or_else(|| Reaction::named(emoji)),
  };
  known(reaction, seen)
    .map(Some)
    .ok_or_else(|| unchanged(unknown_emoji(emoji, message)))
}

async fn who_reacted(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: WhoArgs = parse(arguments)?;
  let group = resolve(&directory(engine), &args.conversation, false)?;
  let message = message_in(engine, reads, &group, &args.message)?;
  let seen = reads.seen(&group.id, &message.id);
  let asked = to_ask(&message, seen.as_deref(), args.emoji.as_deref());
  if asked.is_empty() {
    return Ok(format!("No one reacted to #{} in {}.", message.id, label(&group)));
  }
  let me = me(engine);
  let name = |user: &User| {
    if user.id == me {
      "You".to_string()
    } else {
      user.name.clone()
    }
  };
  let mut out = format!("Reactions to #{} in {}:", message.id, label(&group));
  for (emoji, reaction) in &asked {
    let Some(reaction) = reaction else {
      let _ = write!(out, "\n{emoji}: not read. {}", unknown_emoji(emoji, &message));
      continue;
    };
    let people = engine
      .reactors(&group.id, &message.topic_id, &message.id, reaction)
      .await
      .map_err(offline)?;
    if people.is_empty() {
      let _ = write!(out, "\n{emoji}: no one");
    } else {
      let names: Vec<String> = people.iter().map(name).collect();
      let _ = write!(out, "\n{emoji} {}: {}", people.len(), names.join(", "));
    }
  }
  Ok(out)
}

async fn edit_message(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: EditArgs = parse(arguments)?;
  let text = args.text.trim();
  if text.is_empty() {
    return Err("Nothing was changed: `text` is empty. To remove the message, call delete_message.".into());
  }
  let (group, message) = target(engine, reads, &args.conversation, &args.message)?;
  own(&message, &me(engine), "edited")?;
  if message.text.trim().is_empty() {
    return Err(format!(
      "Nothing was changed: #{} has no text to edit, only files or a card. Send a new message instead.",
      message.id
    ));
  }
  let chips = mentions_in(engine, &group, text)
    .await
    .map_err(|why| format!("Nothing was changed: {why}."))?;
  engine
    .edit(group.id.clone(), Arc::clone(&message), text, chips)
    .await
    .map_err(|error| format!("Nothing was changed: {error:#}."))?;
  reads.forget(&group.id, &message.id);
  Ok(format!("Edited your message #{} in {}.", message.id, label(&group)))
}

async fn delete_message(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: MessageArgs = parse(arguments)?;
  let (group, message) = target(engine, reads, &args.conversation, &args.message)?;
  own(&message, &me(engine), "deleted")?;
  engine
    .delete(&group.id, &message)
    .await
    .map_err(|error| format!("Nothing was deleted: {error:#}."))?;
  reads.forget(&group.id, &message.id);
  Ok(format!(
    "Deleted your message #{} from {} for everyone.",
    message.id,
    label(&group)
  ))
}

async fn react_to_message(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: ReactArgs = parse(arguments)?;
  let emoji = emoji_of(&args.emoji)?;
  let (group, message) = target(engine, reads, &args.conversation, &args.message)?;
  let seen = reads.seen(&group.id, &message.id);
  let Some(reaction) = to_change(&message, seen.as_deref(), emoji, args.remove)? else {
    return Ok(format!("You already reacted {emoji} to #{}; nothing was changed.", message.id));
  };
  let add = !args.remove;
  engine
    .react(group.id.clone(), message.topic_id.clone(), message.id.clone(), reaction, add)
    .await
    .map_err(|error| format!("Nothing was changed: {error:#}."))?;
  reads.forget(&group.id, &message.id);
  Ok(if add {
    format!("Reacted {emoji} to #{} in {}.", message.id, label(&group))
  } else {
    format!("Took back your {emoji} on #{} in {}.", message.id, label(&group))
  })
}

async fn star_message(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: StarArgs = parse(arguments)?;
  let starred = args.starred.unwrap_or(true);
  let (group, message) = target(engine, reads, &args.conversation, &args.message)?;
  let word = if starred { "starred" } else { "unstarred" };
  if message.starred == starred {
    return Ok(format!("#{} is already {word}; nothing was changed.", message.id));
  }
  engine
    .star(group.id.clone(), message.topic_id.clone(), message.id.clone(), starred)
    .await
    .map_err(|error| format!("Nothing was changed: {error:#}."))?;
  reads.forget(&group.id, &message.id);
  Ok(format!("#{} in {} is {word}.", message.id, label(&group)))
}

async fn forward_message(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: ForwardArgs = parse(arguments)?;
  let all = directory(engine);
  let from = resolve(&all, &args.from, false).map_err(|why| format!("Nothing was sent. {why}"))?;
  let message = message_in(engine, reads, &from, &args.message).map_err(|why| format!("Nothing was sent. {why}"))?;
  let to = resolve(&all, &args.to, true).map_err(|why| format!("Nothing was sent. {why}"))?;
  let text = args.text.trim();
  let chips = mentions_in(engine, &to, text)
    .await
    .map_err(|why| format!("Nothing was sent: {why}."))?;
  let carried = Carried::forward(Arc::clone(&message), from.id.clone());
  engine
    .send(to.id.clone(), None, text, &chips, Some(carried), Vec::new())
    .await
    .map_err(|error| format!("Nothing was sent: {error:#}."))?;
  reads.clear();
  Ok(format!("Forwarded #{} from {} to {}.", message.id, label(&from), label(&to)))
}

async fn click_card_button(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: CardArgs = parse(arguments)?;
  let (group, message) = target(engine, reads, &args.conversation, &args.message)?;
  let (card, action) = card_button(&message, &args.button)?;
  engine
    .click_card(&group.id, &message.topic_id, &message.id, card, action)
    .await
    .map_err(|error| format!("The button was not pressed: {error:#}."))?;
  Ok(format!(
    "Pressed \"{}\" on #{} in {}. The app answers by changing that message or posting a new one: read the \
conversation again to see it.",
    reference(&args.button).trim_start_matches('[').trim_end_matches(']'),
    message.id,
    label(&group)
  ))
}

async fn mark_read(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: ConversationArgs = parse(arguments)?;
  let group = resolve(&directory(engine), &args.conversation, true).map_err(unchanged)?;
  engine
    .mark_read(group.id.clone())
    .await
    .map_err(|error| format!("Nothing was changed: {error:#}."))?;
  Ok(format!("Marked {} read.", label(&group)))
}

async fn mark_unread(engine: &Arc<Engine>, reads: &Reads, arguments: Value) -> Result<String, String> {
  let args: UnreadArgs = parse(arguments)?;
  let group = resolve(&directory(engine), &args.conversation, true).map_err(unchanged)?;
  let from = match &args.from {
    Some(from) => Some(message_in(engine, reads, &group, from).map_err(unchanged)?),
    None => None,
  };
  engine
    .mark_unread(group.id.clone(), from.as_ref().map(|message| message.time))
    .await
    .map_err(|error| format!("Nothing was changed: {error:#}."))?;
  Ok(match from {
    Some(message) => format!("Marked {} unread from #{} on.", label(&group), message.id),
    None => format!("Marked {} unread.", label(&group)),
  })
}

async fn start_meet(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: ConversationArgs = parse(arguments)?;
  let group =
    resolve(&directory(engine), &args.conversation, true).map_err(|why| format!("No meeting was started. {why}"))?;
  let link = engine
    .post_meet(group.id.clone())
    .await
    .map_err(|error| format!("No meeting was started: {error:#}."))?;
  Ok(match link {
    Some(link) => format!("Started a Google Meet in {} and posted its link there: {link}", label(&group)),
    None => format!("Started a Google Meet in {} and posted it there.", label(&group)),
  })
}

#[cfg(test)]
mod tests {
  use super::{
    CardArgs, EditArgs, ReactArgs, StarArgs, WhoArgs, card_button, emoji_of, list, own, reference, to_ask, to_change,
    usable,
  };
  use crate::engine::{reaction_request, reactors_request};
  use crate::mcp::chat::resolve;
  use crate::mcp::shared::parse;
  use crate::model::{
    Card, CardAction, CardButton, CardSection, Group, GroupId, GroupKind, Message, Notify, Placement, Reaction,
  };
  use crate::proto;
  use serde_json::json;
  use std::sync::Arc;

  fn group(name: &str, id: &str) -> Group {
    Group {
      id: GroupId::Space(id.into()),
      kind: GroupKind::Space,
      name: name.into(),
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

  fn message(id: &str, sender: &str) -> Message {
    Message {
      id: id.into(),
      topic_id: id.into(),
      reply: false,
      thread_summary: None,
      group: GroupId::Space("s".into()),
      sender_id: sender.into(),
      sender_name: "Jordan Park".into(),
      sender_avatar: None,
      text: "Ship it?".into(),
      notice: None,
      spans: Vec::new(),
      time: 1,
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
    }
  }

  fn names(allow: bool) -> Vec<String> {
    list(allow)
      .iter()
      .filter_map(|tool| tool["name"].as_str().map(str::to_string))
      .collect()
  }

  #[test]
  fn writes_are_listed_only_while_sending_is_allowed() {
    assert_eq!(names(false), ["who_reacted"]);
    let all = names(true);
    for write in super::WRITES {
      assert!(all.iter().any(|name| name == write), "{write}");
      assert!(super::owns(write));
    }
    assert!(super::owns("who_reacted"));
    assert!(!super::owns("send_message"));
  }

  #[test]
  fn arguments_are_loose_and_closed() {
    let react: ReactArgs =
      parse(json!({ "conversation": "dm/a", "message": "#m1", "emoji": "👍", "remove": "true" })).unwrap();
    assert!(react.remove);
    let star: StarArgs = parse(json!({ "conversation": "dm/a", "message": "m1" })).unwrap();
    assert_eq!(star.starred, None);
    let star: StarArgs = parse(json!({ "conversation": "dm/a", "message": "m1", "starred": "false" })).unwrap();
    assert_eq!(star.starred, Some(false));
    let who: WhoArgs = parse(json!({ "conversation": "dm/a", "message": "m1", "emoji": " " })).unwrap();
    assert_eq!(who.emoji, None, "a blank emoji means every emoji");
    // A misnamed argument is refused rather than ignored.
    assert!(parse::<EditArgs>(json!({ "conversation": "dm/a", "message": "m1", "body": "hi" })).is_err());
    assert!(parse::<CardArgs>(json!({ "conversation": "dm/a", "message": "m1" })).is_err());
    assert_eq!(reference(" #m1 "), "m1");
  }

  #[test]
  fn an_emoji_is_the_character_not_its_name() {
    assert_eq!(emoji_of(" 👍 "), Ok("👍"));
    assert_eq!(emoji_of("❤️"), Ok("❤️"));
    assert_eq!(emoji_of(" :launch-party: "), Ok(":launch-party:"));
    for name in ["thumbsup", ":+1:", "", "👍 ❤️", ":"] {
      assert!(emoji_of(name).is_err(), "{name}");
    }
  }

  /// A message with the custom reaction `:launch-party:` of two people.
  fn cheered(uuid: Option<&str>, token: Option<&str>, mine: bool) -> Message {
    let mut cheered = message("m", "jp");
    cheered.reactions = vec![Reaction {
      count: 2,
      mine,
      custom_uuid: uuid.map(Into::into),
      custom_token: token.map(Into::into),
      ..Reaction::named(":launch-party:")
    }];
    cheered
  }

  /// What Google Chat is told of an emoji: its Unicode characters, and a custom one's uuid, shortcode, and token.
  fn told(emoji: Option<&proto::Emoji>) -> (Option<&str>, Option<[&str; 3]>) {
    let emoji = emoji.unwrap();
    let custom = emoji.custom_emoji.as_ref().map(|custom| {
      [&custom.uuid, &custom.shortcode, &custom.read_token].map(|field| field.as_deref().unwrap_or_default())
    });
    (emoji.unicode.as_deref(), custom)
  }

  const PARTY: (Option<&str>, Option<[&str; 3]>) = (None, Some(["e1", ":launch-party:", "t1"]));

  #[test]
  fn a_custom_reaction_only_a_read_showed_goes_out_as_itself() {
    // No history is loaded: the message is the read's copy.
    let read = cheered(Some("e1"), Some("t1"), false);
    let reaction = to_change(&read, Some(&read), ":launch-party:", false).unwrap().unwrap();
    let request = reaction_request(&read.group, "t".into(), "m".into(), &reaction, true).unwrap();
    assert_eq!(told(request.emoji.as_ref()), PARTY);
    for emoji in [None, Some(":launch-party:")] {
      let asked = to_ask(&read, Some(&read), emoji);
      let [(_, Some(reaction))] = asked.as_slice() else {
        panic!("one emoji to ask about: {asked:?}");
      };
      let request = reactors_request(&read.group, "t".into(), "m".into(), reaction).unwrap();
      assert_eq!(told(request.emoji.as_ref()), PARTY);
    }
  }

  #[test]
  fn a_read_completes_a_custom_reaction_the_engine_holds_in_part() {
    let read = cheered(Some("e1"), Some("t1"), true);
    for held in [cheered(None, None, true), cheered(Some("e1"), None, true)] {
      let reaction = to_change(&held, Some(&read), ":launch-party:", true).unwrap().unwrap();
      let request = reaction_request(&held.group, "t".into(), "m".into(), &reaction, false).unwrap();
      assert_eq!(told(request.emoji.as_ref()), PARTY);
      assert!(to_ask(&held, Some(&read), None)[0].1.is_some());
    }
    // Another custom emoji of the same shortcode is not the one held.
    let other = cheered(Some("e2"), Some("t2"), true);
    assert!(to_change(&cheered(Some("e1"), None, true), Some(&other), ":launch-party:", true).is_err());
  }

  #[test]
  fn a_custom_reaction_nothing_identifies_is_refused() {
    let bare = message("m", "jp");
    let partial = cheered(Some("e1"), None, false);
    for (held, seen) in [
      (&bare, None),
      (&bare, Some(&bare)),
      (&partial, None),
      (&partial, Some(&partial)),
    ] {
      let refused = to_change(held, seen, ":launch-party:", false).unwrap_err();
      assert!(refused.starts_with("Nothing was changed"), "{refused}");
      assert_eq!(
        to_ask(held, seen, Some(":launch-party:")),
        [(":launch-party:".to_string(), None)]
      );
    }
    // The other emoji of the message are still read.
    let mut mixed = partial;
    mixed.reactions.push(Reaction { count: 1, ..Reaction::named("👍") });
    let asked = to_ask(&mixed, None, None);
    assert_eq!(
      asked.iter().map(|(_, known)| known.is_some()).collect::<Vec<_>>(),
      [false, true]
    );
  }

  #[test]
  fn a_shared_shortcode_cannot_pick_a_reaction_to_change() {
    let mut both = cheered(Some("e1"), Some("t1"), false);
    both.reactions.extend(cheered(Some("e2"), Some("t2"), true).reactions);
    for remove in [true, false] {
      let error = to_change(&both, None, ":launch-party:", remove).unwrap_err();
      assert!(error.contains("more than one reaction"), "{error}");
    }
  }

  #[test]
  fn a_unicode_reaction_needs_nothing_from_the_message() {
    let bare = message("m", "jp");
    let thumbs = to_change(&bare, None, "👍", false).unwrap().unwrap();
    let request = reaction_request(&bare.group, "t".into(), "m".into(), &thumbs, true).unwrap();
    assert_eq!(told(request.emoji.as_ref()), (Some("👍"), None));
    assert_eq!(to_ask(&bare, None, Some("👍")), [("👍".to_string(), Some(thumbs.clone()))]);
    assert_eq!(to_ask(&bare, None, None), []);
    assert!(
      to_change(&bare, None, "👍", true).is_err(),
      "nothing of the user's to take back"
    );
    let mut given = bare;
    given.reactions = vec![Reaction { count: 1, mine: true, ..thumbs }];
    assert_eq!(to_change(&given, None, "👍", false), Ok(None), "given already");
  }

  #[test]
  fn a_message_must_have_been_read_and_be_a_real_one() {
    let space = group("Field team", "s");
    let unknown = usable(&space, "#nope", |_| None).unwrap_err();
    assert!(unknown.contains("read_conversation"), "{unknown}");
    assert!(usable(&space, " # ", |_| Some(Arc::new(message("m", "me")))).is_err());
    let mut sending = message("m", "me");
    sending.pending = true;
    assert!(usable(&space, "m", |_| Some(Arc::new(sending.clone()))).is_err());
    let mut notice = message("m", "me");
    notice.system = true;
    assert!(usable(&space, "m", |_| Some(Arc::new(notice.clone()))).is_err());
    let found = usable(&space, "#m", |id| (id == "m").then(|| Arc::new(message("m", "me")))).unwrap();
    assert_eq!(found.id, "m");
  }

  #[test]
  fn only_the_users_own_messages_are_edited_or_deleted() {
    assert!(own(&message("m", "me"), "me", "deleted").is_ok());
    let theirs = own(&message("m", "jp"), "me", "deleted").unwrap_err();
    assert!(
      theirs.starts_with("Nothing was changed") && theirs.contains("Jordan Park"),
      "{theirs}"
    );
    // Before the account loads, no message is the user's.
    assert!(own(&message("m", ""), "", "edited").is_err());
  }

  #[test]
  fn a_write_needs_a_full_name_or_id() {
    let directory = vec![(group("Field team", "s1"), "Field team".to_string())];
    assert!(resolve(&directory, "field", false).is_ok());
    assert!(resolve(&directory, "field", true).is_err());
    assert!(resolve(&directory, "Field Team", true).is_ok());
    assert!(resolve(&directory, "space/s1", true).is_ok());
  }

  #[test]
  fn a_card_button_is_found_by_its_label() {
    let action = CardAction {
      method: "approve".into(),
      ..CardAction::default()
    };
    let mut posted = message("m", "bot");
    assert!(card_button(&posted, "Approve").unwrap_err().contains("no card"));
    posted.cards = vec![Card {
      id: "c1".into(),
      sections: vec![CardSection {
        buttons: vec![
          CardButton {
            label: "Approve".into(),
            url: None,
            action: Some(action.clone()),
          },
          CardButton {
            label: "Details".into(),
            url: Some("https://app.example/d".into()),
            action: None,
          },
        ],
        ..CardSection::default()
      }],
      ..Card::default()
    }];
    assert_eq!(card_button(&posted, "[approve]"), Ok(("c1", &action)));
    assert!(card_button(&posted, "Details").unwrap_err().contains("https://app.example/d"));
    let missing = card_button(&posted, "Reject").unwrap_err();
    assert!(missing.contains("[Approve]") && !missing.contains("[Details]"), "{missing}");
  }
}
