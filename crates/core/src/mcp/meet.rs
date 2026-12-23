//! The Meet tools: what the core can do with Google Meet: make a new meeting of its own (Meet's "New meeting",
//! `Command::CreateMeeting`), and find the user's next events that have a Meet link, from the calendar.

use std::fmt::Write as _;
use std::sync::Arc;

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Value, json};

use super::shared::{answer, loose_count, no_arguments, now_line, parse, read_only, stamp, writes};
use crate::engine::Engine;
use crate::meet::live::{self, Ask, Status};
use crate::model::CalendarEvent;

/// The Meet part of the server's instructions.
pub(super) const INSTRUCTIONS: &str = "Google Meet: meet_create_meeting makes a new meeting and answers its link, to \
share with whoever should join; it is in no chat and on no calendar. meet_upcoming lists the user's next calendar \
events that have a Meet link. While the user is in a call in Working, meet_call says who is in it, who speaks, whose \
hand is up, who asks to be let in, whether Gemini takes notes, and its chat; meet_call_mute, meet_call_camera, meet_call_hand, \
and meet_call_say act in it as the user, meet_call_admit and meet_call_deny answer someone who asks to be let in, \
meet_call_notes has Gemini take notes of the meeting or stop, and meet_call_leave leaves it. Everyone in the call sees those at once: do only what the user asked for. Working joins \
a call only from its own window.";

/// Every Meet tool.
const TOOLS: [&str; 11] = [
  "meet_create_meeting",
  "meet_upcoming",
  "meet_call",
  "meet_call_mute",
  "meet_call_hand",
  "meet_call_camera",
  "meet_call_say",
  "meet_call_admit",
  "meet_call_deny",
  "meet_call_notes",
  "meet_call_leave",
];

/// The tools that change something: making a meeting, and everything done in a call. They are listed and run only
/// while agents may act in Meet.
const WRITE_TOOLS: [&str; 9] = [
  "meet_create_meeting",
  "meet_call_mute",
  "meet_call_hand",
  "meet_call_camera",
  "meet_call_say",
  "meet_call_admit",
  "meet_call_deny",
  "meet_call_notes",
  "meet_call_leave",
];

/// `call` runs a tool of this name.
pub(super) fn owns(name: &str) -> bool {
  TOOLS.contains(&name)
}

/// Days `meet_upcoming` looks ahead.
const UPCOMING_DAYS: i64 = 7;

/// Tool descriptors: the write tools only when `writable`.
pub(super) fn list(writable: bool) -> Vec<Value> {
  vec![
    json!({
      "name": "meet_create_meeting",
      "title": "New Meet meeting",
      "description": "Make a new Google Meet meeting and answer its link (https://meet.google.com/…). The meeting \
    is in no chat and on no calendar: share the link where it is needed, such as in a message to Jordan Park.",
      "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
      "annotations": writes(false, false),
    }),
    json!({
      "name": "meet_upcoming",
      "title": "Upcoming meetings",
      "description": "List the user's calendar events in the next 7 days that have a Google Meet link, soonest \
    first, each with its start time, title, and link.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "limit": { "type": "integer", "description": "Most meetings. Default 10, at most 50." }
        },
        "additionalProperties": false
      },
      "annotations": read_only(),
    }),
  ]
  .into_iter()
  .chain(call_tools())
  .chain(meeting_tools())
  .filter(|tool| writable || !tool["name"].as_str().is_some_and(|name| WRITE_TOOLS.contains(&name)))
  .collect()
}

/// The tools of the user's own side of the call they are in.
fn call_tools() -> Vec<Value> {
  vec![
    json!({
      "name": "meet_call",
      "title": "The call the user is in",
      "description": "The Google Meet call the user is in right now in Working: its code, everyone in it (who \
    speaks, whose microphone is off, whose hand is up, who shares a screen), and its chat. Says so when the user is \
    in no call.",
      "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
      "annotations": read_only(),
    }),
    json!({
      "name": "meet_call_mute",
      "title": "Mute or unmute in the call",
      "description": "Turn the user's microphone off or on in the call they are in. Everyone in the call sees it.",
      "inputSchema": {
        "type": "object",
        "properties": { "muted": { "type": "boolean", "description": "true turns the microphone off." } },
        "required": ["muted"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "meet_call_hand",
      "title": "Raise or lower the hand in the call",
      "description": "Raise or lower the user's hand in the call they are in. Everyone in the call sees it.",
      "inputSchema": {
        "type": "object",
        "properties": { "raised": { "type": "boolean", "description": "true raises the hand." } },
        "required": ["raised"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "meet_call_camera",
      "title": "Turn the camera on or off in the call",
      "description": "Turn the user's camera on or off in the call they are in. On, everyone in the call sees \
    the user: turn it on only when the user asked for it.",
      "inputSchema": {
        "type": "object",
        "properties": { "on": { "type": "boolean", "description": "true turns the camera on." } },
        "required": ["on"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "meet_call_say",
      "title": "Write in the call's chat",
      "description": "Write a message in the chat of the call the user is in, as the user. Everyone in the call \
    sees it at once: send only what the user asked for.",
      "inputSchema": {
        "type": "object",
        "properties": { "text": { "type": "string", "description": "The message." } },
        "required": ["text"],
        "additionalProperties": false
      },
      "annotations": writes(false, false),
    }),
  ]
}

/// The tools that act on the meeting of that call: its door, Gemini's notes, and leaving it.
fn meeting_tools() -> Vec<Value> {
  vec![
    json!({
      "name": "meet_call_admit",
      "title": "Let someone into the call",
      "description": "Admit someone who asks to be let into the call the user is in, by the name meet_call lists \
    them under, such as Jordan Park. They join at once: admit only who the user asked for.",
      "inputSchema": {
        "type": "object",
        "properties": { "name": { "type": "string", "description": "Who to admit, as meet_call names them." } },
        "required": ["name"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "meet_call_deny",
      "title": "Refuse someone at the call's door",
      "description": "Deny someone who asks to be let into the call the user is in, by the name meet_call lists \
    them under. They are told they were not let in.",
      "inputSchema": {
        "type": "object",
        "properties": { "name": { "type": "string", "description": "Who to deny, as meet_call names them." } },
        "required": ["name"],
        "additionalProperties": false
      },
      "annotations": writes(true, true),
    }),
    json!({
      "name": "meet_call_notes",
      "title": "Have Gemini take notes of the call",
      "description": "Have Gemini take notes of the call the user is in, or stop, as Meet's own button does: the \
    call's transcript starts and stops with the notes unless transcript is false. Everyone in the call is told, \
    and when the notes stop Gemini writes them up and sends them to the meeting's hosts. Google decides who may: \
    when it refuses, meet_call goes on saying no notes are taken.",
      "inputSchema": {
        "type": "object",
        "properties": {
          "on": { "type": "boolean", "description": "true starts the notes, false stops them." },
          "transcript": {
            "type": "boolean",
            "description": "Start or stop the call's transcript with the notes. Default true."
          }
        },
        "required": ["on"],
        "additionalProperties": false
      },
      "annotations": writes(false, true),
    }),
    json!({
      "name": "meet_call_leave",
      "title": "Leave the call",
      "description": "Leave the call the user is in and close its window. The others see the user leave.",
      "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false },
      "annotations": writes(true, true),
    }),
  ]
}

/// Runs a tool. `None` when there is no tool of that name.
pub(super) async fn call(engine: &Arc<Engine>, writable: bool, name: &str, arguments: Value) -> Option<Value> {
  if WRITE_TOOLS.contains(&name) && !writable {
    return Some(answer(Err(
      "Acting in Meet is turned off. The user can allow it in Working: Settings, Agents.".into(),
    )));
  }
  let outcome = match name {
    "meet_create_meeting" => create_meeting(engine, &arguments).await,
    "meet_upcoming" => upcoming(engine, arguments).await,
    "meet_call" => no_arguments(name, &arguments).and_then(|()| call_status()),
    "meet_call_mute" => parse::<MuteArgs>(arguments).and_then(|args| act(engine, Ask::Mute(args.muted))),
    "meet_call_hand" => parse::<HandArgs>(arguments).and_then(|args| act(engine, Ask::Hand(args.raised))),
    "meet_call_camera" => parse::<CameraArgs>(arguments).and_then(|args| act(engine, Ask::Camera(args.on))),
    "meet_call_say" => parse::<SayArgs>(arguments).and_then(|args| say(engine, &args.text)),
    "meet_call_admit" => parse::<GuestArgs>(arguments).and_then(|args| answer_guest(engine, &args.name, true)),
    "meet_call_deny" => parse::<GuestArgs>(arguments).and_then(|args| answer_guest(engine, &args.name, false)),
    "meet_call_notes" => parse::<NotesArgs>(arguments).and_then(|args| {
      act(
        engine,
        Ask::Notes {
          on: args.on,
          transcript: args.transcript.unwrap_or(true),
        },
      )
    }),
    "meet_call_leave" => no_arguments(name, &arguments).and_then(|()| act(engine, Ask::Leave)),
    _ => return None,
  };
  Some(answer(outcome))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpcomingArgs {
  #[serde(default, deserialize_with = "loose_count")]
  limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MuteArgs {
  muted: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandArgs {
  raised: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraArgs {
  on: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SayArgs {
  text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotesArgs {
  on: bool,
  transcript: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuestArgs {
  name: String,
}

const NO_CALL: &str = "The user is in no call in Working right now.";

/// The live call as lines: its people, then its chat.
fn status_lines(status: &Status) -> String {
  let mut out = format!("Call {}{}\n", status.code, if status.joined { "" } else { " (joining)" });
  for person in &status.people {
    let mut notes = Vec::new();
    if person.me {
      notes.push("the user");
    }
    notes.extend(person.marks.iter().map(|mark| mark.words()));
    let notes = if notes.is_empty() {
      String::new()
    } else {
      format!(" ({})", notes.join(", "))
    };
    let _ = writeln!(out, "- {}{notes}", person.name);
  }
  match (status.notes, status.transcript) {
    (true, true) => out.push_str("Gemini is taking notes, and the call is being transcribed.\n"),
    (true, false) => out.push_str("Gemini is taking notes.\n"),
    (false, true) => out.push_str("The call is being transcribed.\n"),
    (false, false) => {},
  }
  if !status.waiting.is_empty() {
    out.push_str("Asking to be let in:\n");
    for guest in &status.waiting {
      let _ = writeln!(out, "- {}", guest.name);
    }
  }
  if status.messages.is_empty() {
    out.push_str("Chat: no messages.\n");
  } else {
    out.push_str("Chat:\n");
    for (sender, text) in &status.messages {
      let sender = if sender.is_empty() {
        "the user"
      } else {
        sender
      };
      let _ = writeln!(out, "  {sender}: {text}");
    }
  }
  out
}

fn call_status() -> Result<String, String> {
  live::status().map(|status| status_lines(&status)).ok_or_else(|| NO_CALL.into())
}

/// Asks something of the live call, as its window's own button would.
fn act(engine: &Arc<Engine>, ask: Ask) -> Result<String, String> {
  if engine.readonly() {
    return Err("Working runs in read-only mode: nothing was changed in the call.".into());
  }
  let status = live::status().ok_or(NO_CALL)?;
  // The window's own controls come with the call: before it, only leaving is there.
  if !status.joined && ask != Ask::Leave {
    return Err("Working is still joining the call: nothing was changed in it.".into());
  }
  if ask == Ask::Camera(true) && status.no_camera {
    return Err("Camera always off is on in Working's settings: the camera stays off.".into());
  }
  let done = match &ask {
    Ask::Mute(true) => "The microphone is off.",
    Ask::Mute(false) => "The microphone is on.",
    Ask::Hand(true) => "The hand is up.",
    Ask::Hand(false) => "The hand is down.",
    Ask::Notes { on: true, .. } => "Asked Gemini to take notes: meet_call says once it does.",
    Ask::Notes { on: false, .. } => "Asked Gemini to stop taking notes.",
    Ask::Camera(true) => "The camera is turning on.",
    Ask::Camera(false) => "The camera is off.",
    Ask::Say(_) => "Sent to the call's chat.",
    Ask::Admit(_, true) => "Admitted.",
    Ask::Admit(_, false) => "Denied.",
    Ask::Leave => "Left the call.",
  };
  if live::ask(ask) {
    Ok(done.into())
  } else {
    Err(NO_CALL.into())
  }
}

/// Admits or denies whoever asks to be let in under `name`, when exactly one of the people waiting has it.
fn answer_guest(engine: &Arc<Engine>, name: &str, admit: bool) -> Result<String, String> {
  let status = live::status().ok_or(NO_CALL)?;
  let wanted = name.trim().to_lowercase();
  let named: Vec<_> = status
    .waiting
    .iter()
    .filter(|guest| guest.name.to_lowercase() == wanted)
    .collect();
  match named.as_slice() {
    [guest] => act(engine, Ask::Admit(guest.id.clone(), admit)),
    [] if status.waiting.is_empty() => Err("Nobody is asking to be let into the call.".into()),
    [] => {
      let waiting: Vec<_> = status.waiting.iter().map(|guest| guest.name.as_str()).collect();
      Err(format!(
        "Nobody called {name} is asking to be let in. Waiting: {}.",
        waiting.join(", ")
      ))
    },
    // A name alone does not say which of them: the window shows each with their picture.
    _ => Err(format!(
      "{} people called {name} are asking to be let in: the user answers them in the call's window.",
      named.len()
    )),
  }
}

fn say(engine: &Arc<Engine>, text: &str) -> Result<String, String> {
  let text = text.trim();
  if text.is_empty() {
    return Err("Invalid arguments: text is empty.".into());
  }
  act(engine, Ask::Say(text.to_string()))
}

async fn create_meeting(engine: &Arc<Engine>, arguments: &Value) -> Result<String, String> {
  no_arguments("meet_create_meeting", arguments)?;
  if engine.readonly() {
    return Err("Working runs in read-only mode: no meeting was created.".into());
  }
  let link = engine.create_meeting_link().await?;
  Ok(format!("New meeting: {link}"))
}

/// The meetings among `events`, soonest first, as lines.
fn meeting_lines(events: &[CalendarEvent], limit: usize) -> String {
  let meetings: Vec<&CalendarEvent> = events.iter().filter(|event| event.meet_url.is_some()).collect();
  if meetings.is_empty() {
    return "No meetings with a Meet link in the next 7 days.\n".into();
  }
  let mut out = String::new();
  for event in meetings.iter().take(limit) {
    let link = event.meet_url.as_deref().unwrap_or_default();
    let title = super::calendar::title_text(&event.title);
    let _ = writeln!(out, "- [{}] {title}: {link}", stamp(event.start));
  }
  if meetings.len() > limit {
    let _ = writeln!(out, "({} more: pass a larger limit.)", meetings.len() - limit);
  }
  out
}

async fn upcoming(engine: &Arc<Engine>, arguments: Value) -> Result<String, String> {
  let args: UpcomingArgs = parse(arguments)?;
  let limit = args.limit.unwrap_or(10).clamp(1, 50);
  let start = Timestamp::now().as_microsecond();
  let end = start.saturating_add(UPCOMING_DAYS * 24 * 3_600_000_000);
  let events = engine
    .calendar_events(start, end)
    .await
    .map_err(|error| format!("Google Calendar did not answer: {error:#}. Try again in a moment."))?;
  Ok(format!("{}\n{}", now_line(), meeting_lines(&events, limit)))
}

#[cfg(test)]
mod tests {
  use super::{list, meeting_lines, status_lines};
  use crate::meet::live::{Guest, Mark, Person, Status};
  use crate::model::{CalendarEvent, EventKind, Reminder, Visibility};

  fn event(title: &str, start: i64, meet: Option<&str>) -> CalendarEvent {
    CalendarEvent {
      id: title.into(),
      calendar_id: "jpark@example.com".into(),
      title: title.into(),
      start,
      end: start + 1_800_000_000,
      all_day: false,
      location: String::new(),
      description: String::new(),
      meet_url: meet.map(str::to_string),
      link: String::new(),
      color: None,
      color_id: None,
      guests: Vec::new(),
      organizer: String::new(),
      series: None,
      kind: EventKind::Event,
      busy: true,
      visibility: Visibility::Default,
      reminder: Reminder::Default,
      can_edit: true,
      can_delete: true,
      my_rsvp: None,
    }
  }

  #[test]
  fn a_call_reads_as_its_people_and_its_chat() {
    let status = Status {
      no_camera: false,
      notes: true,
      transcript: false,
      code: "abc-defg-hij".into(),
      joined: true,
      people: vec![
        Person {
          name: "Sam Lee".into(),
          me: true,
          marks: vec![Mark::Muted],
        },
        Person {
          name: "Jordan Park".into(),
          me: false,
          marks: vec![Mark::Speaking, Mark::Hand],
        },
      ],
      waiting: vec![Guest {
        id: "spaces/abcdefghijkl/devices/6".into(),
        name: "Morgan Diaz".into(),
      }],
      messages: vec![
        ("Jordan Park".into(), "ready when you are".into()),
        (String::new(), "one minute".into()),
      ],
    };
    assert_eq!(
      status_lines(&status),
      "Call abc-defg-hij\n- Sam Lee (the user, microphone off)\n- Jordan Park (speaking, hand up)\nGemini is taking notes.\nAsking to be let in:\n- Morgan \
       Diaz\nChat:\n  Jordan Park: ready when you are\n  the user: one minute\n"
    );
    assert!(status_lines(&Status::default()).ends_with("(joining)\nChat: no messages.\n"));
  }

  #[test]
  fn tools_are_the_meet_offers() {
    let names: Vec<String> = list(true)
      .iter()
      .filter_map(|tool| tool["name"].as_str().map(str::to_string))
      .collect();
    assert_eq!(names, super::TOOLS);
  }

  #[test]
  fn upcoming_shows_a_placeholder_only_for_a_missing_title() {
    let events = [
      event("", 1_794_896_400_000_000, Some("https://meet.google.com/abc-defg-hij")),
      event("Sem título", 1_794_900_000_000_000, Some("https://meet.google.com/xyz-uvwx-yz")),
    ];
    let text = meeting_lines(&events, 2);
    assert!(text.contains("] (No title): https://meet.google.com/abc-defg-hij\n"));
    assert!(text.contains("] Sem título: https://meet.google.com/xyz-uvwx-yz\n"));
  }

  #[test]
  fn upcoming_lists_only_events_with_a_link() {
    let events = [
      event(
        "Design review",
        1_794_896_400_000_000,
        Some("https://meet.google.com/abc-defg-hij"),
      ),
      event("Lunch", 1_794_900_000_000_000, None),
      event("Planning", 1_794_903_600_000_000, Some("https://meet.google.com/xyz-uvwx-yz")),
    ];
    let text = meeting_lines(&events, 1);
    assert!(text.contains("] Design review: https://meet.google.com/abc-defg-hij\n"));
    assert!(!text.contains("Lunch"));
    assert!(text.ends_with("(1 more: pass a larger limit.)\n"));
    assert_eq!(
      meeting_lines(&events[1..2], 5),
      "No meetings with a Meet link in the next 7 days.\n"
    );
  }
}
