//! Wire messages to the UI model: names resolved, UTF-16 offsets turned into byte ranges, URLs made absolute.
#![allow(
  clippy::as_conversions,
  clippy::cast_sign_loss,
  clippy::cast_possible_truncation,
  clippy::string_slice,
  clippy::too_many_lines,
  clippy::expect_used,
  clippy::indexing_slicing,
  clippy::option_if_let_else,
  clippy::unnecessary_wraps,
  reason = "protobuf i32 enums and UTF-16 offsets"
)]

use std::collections::HashMap;
use std::ops::Range;

use prost::Message as _;

use crate::markup::Parsed;
use crate::model::{
  Attachment, AttachmentKind, Card, CardAction, CardButton, CardLine, CardSection, ChatNotice, Chip, ChipKind,
  EmojiWire, Group, GroupId, GroupKind, GroupName, MembershipChange, Message, Notify, Placement, Quote, Reaction,
  ReadReceipt, SectionId, SidebarSection, SlashCommand, Snippet, Span, SpanKind, UnreadKinds, User,
};
use crate::proto;

pub type Users = HashMap<String, User>;

pub fn group_id(id: &proto::GroupId) -> Option<GroupId> {
  if let Some(dm) = id.dm_id.as_ref().and_then(|dm| dm.dm_id.clone()) {
    return Some(GroupId::Dm(dm));
  }
  id.space_id
    .as_ref()
    .and_then(|space| space.space_id.clone())
    .map(GroupId::Space)
}

pub fn proto_group_id(id: &GroupId) -> proto::GroupId {
  match id {
    GroupId::Dm(dm) => proto::GroupId {
      dm_id: Some(proto::DmId { dm_id: Some(dm.clone()) }),
      ..Default::default()
    },
    GroupId::Space(space) => proto::GroupId {
      space_id: Some(proto::SpaceId { space_id: Some(space.clone()) }),
      ..Default::default()
    },
  }
}

fn absolute(url: &str) -> Option<String> {
  match url {
    "" => None,
    url if url.starts_with("//") => Some(format!("https:{url}")),
    url => Some(url.to_string()),
  }
}

/// The name a profile shows: its own, else its bot's.
fn profile_name(user: &proto::User) -> Option<&str> {
  user
    .name
    .as_deref()
    .filter(|name| !name.is_empty())
    .or_else(|| user.bot_info.as_ref()?.bot_name.as_deref())
}

/// The picture a profile shows: its own, else its bot's.
fn profile_avatar(user: &proto::User) -> Option<String> {
  user
    .avatar_url
    .as_deref()
    .and_then(absolute)
    .or_else(|| user.bot_info.as_ref()?.bot_avatar_url.as_deref().and_then(absolute))
}

pub fn user(user: &proto::User) -> Option<User> {
  let id = user.user_id.as_ref()?.id.clone()?;
  Some(User {
    id,
    name: profile_name(user).map_or_default(str::to_string),
    first_name: user.first_name.clone().unwrap_or_default(),
    email: user.email.clone().unwrap_or_default(),
    avatar_url: profile_avatar(user),
    is_bot: user.bot_info.is_some()
      || user.user_id.as_ref().and_then(|id| id.r#type) == Some(proto::UserType::Bot as i32),
    deleted: user.deleted.unwrap_or(false),
  })
}

/// User ids a conversation needs resolved to show its name and avatar.
pub fn member_ids(item: &proto::WorldItemLite) -> Vec<String> {
  let dm = item.dm_members.iter().flat_map(|members| &members.members);
  let named = item.name_users.iter().flat_map(|users| &users.name_user_ids);
  dm.chain(named).filter_map(|id| id.id.clone()).collect()
}

/// Whether the signed-in user is still in the conversation. Hidden and blocked ones are; a space left, deleted, or
/// blocked (which leaves it) is not.
pub fn is_member(item: &proto::WorldItemLite) -> bool {
  item
    .read_state
    .as_ref()
    .and_then(|state| state.membership_state)
    .is_none_or(|value| value == proto::MembershipState::MemberJoined as i32)
}

/// The custom section label key of the Meetings section.
pub const MEETING_SECTION: &str = "predefined_meeting_chat";

/// The id of the user's section a conversation is in: the key of its first `CUSTOM_SECTION` label.
pub fn section_key(item: &proto::WorldItemLite) -> Option<&str> {
  item
    .read_state
    .iter()
    .flat_map(|state| &state.group_label_id)
    .filter(|label| label.group_label_type == Some(proto::group_label_id::GroupLabelType::CustomSection as i32))
    .find_map(|label| label.label_secondary_key.as_deref())
}

/// The read cursor of a conversation read up to `read` and marked unread at `mark` (0 for no mark): just before the
/// marked message when that is earlier.
pub fn marked_cursor(read: crate::model::Micros, mark: crate::model::Micros) -> crate::model::Micros {
  if mark > 0 { read.min(mark - 1) } else { read }
}

pub fn group(item: &proto::WorldItemLite, me: &str, users: &Users, sidebar: &[Roster]) -> Option<Group> {
  use proto::SharedAttributeCheckerGroupType as Type;
  let id = group_id(item.group_id.as_ref()?)?;
  let room_name = item.room_name.clone().unwrap_or_default();
  let kind = match item.attribute_checker_group_type.and_then(|value| Type::try_from(value).ok()) {
    Some(Type::OneToOneHumanDm | Type::ImmutableMembershipHumanDm) => GroupKind::Dm,
    Some(Type::OneToOneBotDm) => GroupKind::App,
    Some(Type::ImmutableMembershipGroupDm) => GroupKind::GroupDm,
    _ if matches!(id, GroupId::Dm(_)) => GroupKind::Dm,
    _ if room_name.is_empty() => GroupKind::GroupDm,
    _ => GroupKind::Space,
  };
  let member_ids: Vec<String> = member_ids(item).into_iter().filter(|id| id != me).collect();
  let members: Vec<&User> = member_ids.iter().filter_map(|id| users.get(id)).collect();
  // The web app does not list a one-to-one chat whose other account was deleted.
  if kind == GroupKind::Dm && members.first().is_some_and(|user| user.deleted) {
    return None;
  }
  let given_name = item
    .name_users
    .as_ref()
    .and_then(|users| users.group_name.clone())
    .unwrap_or_default();
  let (name, name_source) = if !room_name.trim().is_empty() {
    (room_name, GroupName::Named)
  } else if !given_name.trim().is_empty() {
    (given_name, GroupName::Named)
  } else {
    participant_name(kind, &members)
  };
  let avatar_url = match kind {
    GroupKind::Dm | GroupKind::App => members.first().and_then(|user| user.avatar_url.clone()),
    // Unset avatars arrive as a generic colored tile; the UI draws something better.
    _ => item
      .avatar_url
      .as_deref()
      .and_then(absolute)
      .filter(|url| !url.contains("/dynamite/images/room_avatars/")),
  };
  let member_avatars = match kind {
    GroupKind::GroupDm => members.iter().filter_map(|user| user.avatar_url.clone()).take(2).collect(),
    _ => Vec::new(),
  };
  let emoji = item
    .avatar_info
    .as_ref()
    .and_then(|info| info.emoji.as_ref())
    .and_then(|emoji| emoji.unicode.clone());
  let state = item.read_state.as_ref();
  // A "Mark as unread" mark makes everything sent at or after its time new again.
  let mark = state.and_then(|state| state.mark_as_unread_timestamp_usec).unwrap_or(0);
  let last_read_time = marked_cursor(state.and_then(|state| state.last_read_time).unwrap_or(0), mark);
  let sort_time = item.sort_timestamp.unwrap_or(0);
  let snippet = item.message.as_ref().and_then(|message| snippet(message, users));
  let hidden = state.and_then(|state| state.hide_timestamp).unwrap_or(0) != 0;
  let blocked = state.and_then(|state| state.blocked).unwrap_or(false);
  let marked_unread = mark > 0;
  let counted_unread = state.and_then(|state| state.unread_message_count).unwrap_or(0) > 0;
  let newer = match &snippet {
    Some(snippet) => snippet.time > last_read_time && snippet.sender_id != me,
    None => sort_time > last_read_time,
  };
  let settings = state.and_then(|state| state.notification_settings.as_ref());
  let muted = settings.is_some_and(|settings| {
    settings.state == Some(proto::group_notification_settings::GroupNotificationState::Muted as i32)
      || settings.mute.as_ref().and_then(|mute| mute.state) == Some(proto::group_mute_setting::MuteState::Muted as i32)
  });
  let placement = match section_key(item) {
    None => Placement::ByKind,
    Some(MEETING_SECTION) => Placement::Meeting,
    Some(id) => match section_name(sidebar, id) {
      Some(name) => Placement::Custom {
        id: id.to_string(),
        name: name.to_string(),
      },
      // The section has no name until the sidebar arrives. If the sidebar omits it, it is gone.
      None if sidebar.is_empty() => Placement::Custom { id: id.to_string(), name: String::new() },
      None => Placement::ByKind,
    },
  };
  // A hidden or blocked conversation never counts as unread.
  let unread = !hidden && !blocked && (marked_unread || counted_unread || newer);
  let followed = state.and_then(|state| state.unread_subscribed_topic_count).unwrap_or(0) > 0;
  let mut group = Group {
    id,
    kind,
    name,
    name_source,
    avatar_url,
    emoji: emoji.filter(|emoji| !emoji.is_empty()),
    member_ids,
    member_avatars,
    sort_time,
    last_read_time,
    unread,
    mentioned: false,
    unread_kinds: UnreadKinds {
      followed: unread && followed,
      ..Default::default()
    },
    pinned: state.and_then(|state| state.starred).unwrap_or(false),
    muted,
    notify: notify(muted, settings.and_then(|settings| settings.room_state)),
    snippet,
    placement,
    hidden,
    blocked,
    can_delete: kind == GroupKind::Space
      && state.and_then(|state| state.membership_role) == Some(proto::MembershipRole::RoleOwner as i32),
    // A threaded (legacy) space has nothing but threads; a flat conversation has them while in-line threading is on.
    threads: item.threaded_group.is_some() || item.inline_threading_enabled == Some(true),
  };
  // The list tells of its last message alone; the engine adds the others it has seen.
  if unread
    && let Some(last) = item.message.as_ref().and_then(|last| message(last, users))
    && last.time > last_read_time
    && last.sender_id != me
  {
    group.note_unread(&last, me);
  }
  Some(group)
}

/// What Google Chat notifies about in a conversation, from its mute state and its raw room notification state:
/// 0 or 4 every message, 1 or 5 main conversations, 2 mentions, 3 nothing. The web client writes 4 and 5 now, which
/// the proto enum does not name.
pub const fn notify(muted: bool, room_state: Option<i32>) -> Notify {
  if muted {
    return Notify::Off;
  }
  match room_state {
    Some(1 | 5) => Notify::MainConversations,
    Some(2) => Notify::Mentions,
    Some(3) => Notify::Off,
    _ => Notify::All,
  }
}

/// The raw room notification state the web client writes for a level (see `notify`).
pub const fn room_state(notify: Notify) -> i32 {
  match notify {
    Notify::All => 4,
    Notify::MainConversations => 5,
    Notify::Mentions => 2,
    Notify::Off => 3,
  }
}

/// One section of the Google Chat sidebar, a roster section on the wire. The server keeps every section here, in
/// the user's order, including the ones the app does not list (the pinned conversations, Meetings), since a move
/// counts positions among all of them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Roster {
  /// The roster section type: `ROSTER_DMS`, `ROSTER_SPACES`, `ROSTER_CUSTOM`, `ROSTER_APPS`, or 5, the pinned
  /// conversations.
  pub kind: i64,
  /// A custom section's id, the key its conversations' `CUSTOM_SECTION` labels carry; empty for a built-in one.
  pub key: String,
  /// The user's name for a custom section; empty for a built-in one.
  pub name: String,
  /// Its place in the sidebar, from 0 at the top.
  pub order: i64,
}

/// Roster section types, as the web client's code numbers them.
pub const ROSTER_DMS: i64 = 1;
pub const ROSTER_SPACES: i64 = 2;
pub const ROSTER_CUSTOM: i64 = 3;
pub const ROSTER_APPS: i64 = 4;

impl Roster {
  /// The section as the app knows it; `None` for the ones it does not list: the pinned conversations, and the
  /// predefined custom sections (Meetings, whose conversations carry `Placement::Meeting`, and its like).
  pub fn section_id(&self) -> Option<SectionId> {
    match self.kind {
      ROSTER_DMS => Some(SectionId::Dms),
      ROSTER_SPACES => Some(SectionId::Spaces),
      ROSTER_APPS => Some(SectionId::Apps),
      ROSTER_CUSTOM if !self.key.is_empty() && !self.key.starts_with("predefined_") => {
        Some(SectionId::Custom(self.key.clone()))
      },
      _ => None,
    }
  }

  /// The section's id in positional JSON: `[type, <label>, "<key>"]`, the label a custom section's
  /// `GroupLabelId` (`[4, "<key>"]`).
  pub fn wire_id(&self) -> serde_json::Value {
    let label = if self.kind == ROSTER_CUSTOM {
      serde_json::json!([proto::group_label_id::GroupLabelType::CustomSection as i32, self.key])
    } else {
      serde_json::Value::Null
    };
    serde_json::json!([self.kind, label, self.key])
  }
}

/// The name of the user's own section `id`, as the sidebar last read names it.
pub fn section_name<'a>(sidebar: &'a [Roster], id: &str) -> Option<&'a str> {
  sidebar
    .iter()
    .find(|section| section.kind == ROSTER_CUSTOM && section.key == id)
    .map(|section| section.name.as_str())
}

/// The sections the app lists, in the user's order.
pub fn listed_sections(sidebar: &[Roster]) -> Vec<SidebarSection> {
  sidebar
    .iter()
    .filter_map(|section| {
      let id = section.section_id()?;
      let name = if matches!(id, SectionId::Custom(_)) {
        section.name.clone()
      } else {
        String::new()
      };
      Some(SidebarSection { id, name })
    })
    .collect()
}

/// The sidebar in the user's order, from a positional-JSON `paginated_world` answer to a section request with
/// `fetch_roster_sections`: the first world section response (`[0][1][0]`) lists every roster section at `[9]`, each
/// entry `[…, <section>, …]` with the section `[<id>, "<sort order>", "<name>", …]`. `None` when the answer has no
/// such list.
pub fn sidebar(answer: &serde_json::Value) -> Option<Vec<Roster>> {
  let mut sections: Vec<Roster> = answer
    .get(0)?
    .get(1)?
    .as_array()?
    .iter()
    .find_map(|response| response.get(9)?.as_array())?
    .iter()
    .map(|entry| {
      let section = entry.get(1)?;
      let id = section.get(0)?;
      let kind = id.get(0)?.as_i64()?;
      let key = id.get(2).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
      let order = section.get(1)?.as_str()?.parse().ok()?;
      let name = section
        .get(2)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
      Some(Roster { kind, key, name, order })
    })
    .collect::<Option<_>>()?;
  sections.sort_by_key(|section| section.order);
  Some(sections)
}

/// A person's id, name, and avatar: the profile the wire carries, else the one `users` already knows.
fn person(profile: Option<&proto::User>, users: &Users) -> (String, String, Option<String>) {
  let id = profile
    .and_then(|profile| profile.user_id.as_ref())
    .and_then(|id| id.id.as_ref());
  // A profile without an id is no one's: only `users` can name it.
  let profile = profile.filter(|_| id.is_some());
  let id = id.cloned().unwrap_or_default();
  let known = users.get(&id);
  let name = profile
    .and_then(profile_name)
    .filter(|name| !name.is_empty())
    .map(str::to_string)
    .or_else(|| known.map(|user| user.name.clone()))
    .unwrap_or_default();
  let avatar = profile
    .and_then(profile_avatar)
    .or_else(|| known.and_then(|user| user.avatar_url.clone()));
  (id, name, avatar)
}

fn sender(message: &proto::Message, users: &Users) -> (String, String, Option<String>) {
  let (id, name, avatar) = person(message.creator.as_ref(), users);
  named_app(message.app_profile.as_ref(), id, name, avatar)
}

/// A webhook (or another app that names the post) shows `app_profile`, not the generic bot on `creator`.
fn named_app(
  profile: Option<&proto::AppProfile>,
  id: String,
  name: String,
  avatar: Option<String>,
) -> (String, String, Option<String>) {
  let Some(profile) = profile else {
    return (id, name, avatar);
  };
  let name = profile
    .displayname
    .as_deref()
    .filter(|name| !name.is_empty())
    .map_or(name, str::to_string);
  let avatar = profile.avatar_url.as_deref().and_then(absolute).or(avatar);
  (id, name, avatar)
}

fn shown_name(profile: Option<&proto::User>, users: &Users) -> Option<String> {
  let (_, name, _) = person(profile, users);
  (!name.is_empty()).then_some(name)
}

/// A conversation without a title, named for the people left in it.
pub(crate) fn participant_name(kind: GroupKind, members: &[&User]) -> (String, GroupName) {
  let mut name = match members {
    [one] => one.name.clone(),
    many => many
      .iter()
      .map(|user| {
        if user.first_name.is_empty() {
          &user.name
        } else {
          &user.first_name
        }
      })
      .map(String::as_str)
      .filter(|name| !name.trim().is_empty())
      .collect::<Vec<_>>()
      .join(", "),
  };
  let source = if name.trim().is_empty() {
    GroupName::Unknown
  } else if members.len() == 1 && kind == GroupKind::GroupDm {
    GroupName::SingleParticipant(std::mem::take(&mut name))
  } else {
    GroupName::Participants
  };
  (source.label(crate::language::tag()).unwrap_or(name), source)
}

/// The name of a member a change affects: a person's, else the group's.
fn member_name(member: &proto::Member, users: &Users) -> Option<String> {
  shown_name(member.user.as_ref(), users)
    .or_else(|| member.roster.as_ref()?.name.clone().filter(|name| !name.is_empty()))
}

/// A tombstone or membership event. When the annotation cannot name everyone, keep Google's own text.
fn notice(message: &proto::Message, users: &Users) -> Option<ChatNotice> {
  use proto::membership_changed_metadata::Type;
  if let Some(tombstone) = &message.tombstone_metadata {
    use proto::message::tombstone_metadata::TombstoneType;
    return Some(ChatNotice::Deleted {
      by_author: tombstone.tombstone_type == Some(TombstoneType::Creator as i32),
    });
  }
  let meta = message
    .annotations
    .iter()
    .find_map(|annotation| annotation.membership_changed.as_ref())?;
  if meta.affected_member_profiles.is_empty()
    || meta.affected_member_profiles.len() < meta.affected_members.len().max(meta.affected_memberships.len())
  {
    return None;
  }
  let change = match Type::try_from(meta.r#type?).ok()? {
    Type::Invited => MembershipChange::Invited,
    Type::Added | Type::BotAdded => MembershipChange::Added,
    Type::Joined => MembershipChange::Joined,
    Type::Left => MembershipChange::Left,
    Type::Removed | Type::BotRemoved | Type::KickedDueToOtrConflict => MembershipChange::Removed,
    _ => return None,
  };
  let people = meta
    .affected_member_profiles
    .iter()
    .map(|member| member_name(member, users))
    .collect::<Option<_>>()?;
  Some(ChatNotice::Membership {
    change,
    actor: shown_name(meta.initiator_profile.as_ref(), users),
    people,
  })
}

pub fn snippet(message: &proto::Message, users: &Users) -> Option<Snippet> {
  let (sender_id, sender_name, _) = sender(message, users);
  let notice = notice(message, users).or_else(|| {
    if message.text_body.as_deref().is_some_and(|text| !text.trim().is_empty()) {
      return None;
    }
    let meet = message
      .annotations
      .iter()
      .any(|annotation| annotation.r#type == Some(proto::AnnotationType::VideoCall as i32));
    Some(if meet {
      ChatNotice::Meeting
    } else {
      ChatNotice::Attachment
    })
  });
  let text = if let Some(notice) = &notice {
    notice.text(crate::language::tag())
  } else {
    let raw = message.text_body.as_deref().unwrap_or_default();
    let expanded;
    let text = if message.annotations.iter().any(|a| a.custom_emoji_metadata.is_some()) {
      let (spans, _) = annotations(raw, &message.annotations);
      expanded = show_custom_emoji(raw.to_string(), spans).0;
      expanded.as_str()
    } else {
      raw
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
  };
  Some(Snippet {
    sender_id,
    sender_name,
    text,
    notice: notice.map(Into::into),
    time: message.create_time.unwrap_or(0),
  })
}

/// Earliest reader first; people who read at the same time by id.
pub fn sort_receipts(receipts: &mut [ReadReceipt]) {
  receipts.sort_by(|a, b| a.read_time.cmp(&b.read_time).then_with(|| a.user_id.cmp(&b.user_id)));
}

/// `incoming` applied to the receipts `held`: each person keeps the later of the two read times and the name and
/// avatar the newest answer has (an event may carry only an id), and anyone not held yet is added. Earliest reader
/// first.
pub fn merge_receipts(mut held: Vec<ReadReceipt>, incoming: Vec<ReadReceipt>) -> Vec<ReadReceipt> {
  for receipt in incoming {
    let Some(slot) = held.iter_mut().find(|slot| slot.user_id == receipt.user_id) else {
      held.push(receipt);
      continue;
    };
    slot.read_time = slot.read_time.max(receipt.read_time);
    if !receipt.name.is_empty() {
      slot.name = receipt.name;
    }
    if receipt.avatar_url.is_some() {
      slot.avatar_url = receipt.avatar_url;
    }
  }
  sort_receipts(&mut held);
  held
}

/// Who has read a conversation, from the answer to loading its messages or from an event of the stream: everyone but
/// `me`, each resolved like the sender of a message, earliest reader first. `None` when read receipts are off. A set
/// that lists readers is on even when it leaves the flag out; people without a read time are left out.
pub fn read_receipts(set: &proto::ReadReceiptSet, me: &str, users: &Users) -> Option<Vec<ReadReceipt>> {
  if !set.enabled.unwrap_or(!set.read_receipts.is_empty()) {
    return None;
  }
  let readers = set.read_receipts.iter().filter_map(|receipt| {
    let (user_id, name, avatar_url) = person(receipt.user.as_ref(), users);
    let read_time = receipt.read_time_micros.filter(|time| *time > 0)?;
    (!user_id.is_empty() && user_id != me).then_some(ReadReceipt { user_id, name, avatar_url, read_time })
  });
  Some(merge_receipts(Vec::new(), readers.collect()))
}

/// Byte offset of each UTF-16 code unit boundary in `text`.
struct Utf16Index<'a> {
  text: &'a str,
  /// In ASCII text a unit is a byte.
  ascii: bool,
  /// Otherwise, the byte offset of each UTF-16 unit, and of the end; a unit inside a surrogate pair maps to the
  /// next character. Built on first use.
  offsets: std::cell::OnceCell<Vec<usize>>,
}

impl<'a> Utf16Index<'a> {
  const fn new(text: &'a str) -> Self {
    Self {
      text,
      ascii: text.is_ascii(),
      offsets: std::cell::OnceCell::new(),
    }
  }

  fn byte(&self, units: usize) -> usize {
    if self.ascii {
      return units.min(self.text.len());
    }
    let offsets = self.offsets.get_or_init(|| {
      let mut offsets = Vec::with_capacity(self.text.len() + 1);
      for (index, character) in self.text.char_indices() {
        offsets.push(index);
        if character.len_utf16() == 2 {
          offsets.push(index + character.len_utf8());
        }
      }
      offsets.push(self.text.len());
      offsets
    });
    offsets.get(units).copied().unwrap_or(self.text.len())
  }

  fn range(&self, start: i32, length: i32) -> std::ops::Range<usize> {
    let start = start.max(0) as usize;
    self.byte(start)..self.byte(start + length.max(0) as usize)
  }
}

/// UTF-16 code units in `text`: what an annotation's offsets count.
fn utf16_units(text: &str) -> i32 {
  i32::try_from(text.encode_utf16().count()).unwrap_or(i32::MAX)
}

/// The annotations that mark `chips` in an outgoing message: mentions and the slash command, at UTF-16 offsets.
pub fn chip_annotations(text: &str, chips: &[Chip]) -> Vec<proto::Annotation> {
  chips
    .iter()
    .filter_map(|chip| {
      let covered = text.get(chip.range.clone()).filter(|covered| !covered.is_empty())?;
      let start = utf16_units(text.get(..chip.range.start)?);
      let user_id = |id: &str, bot: bool| proto::UserId {
        id: Some(id.to_string()),
        r#type: Some(if bot {
          proto::UserType::Bot
        } else {
          proto::UserType::Human
        } as i32),
        ..Default::default()
      };
      let mut annotation = proto::Annotation {
        start_index: Some(start),
        length: Some(utf16_units(covered)),
        ..Default::default()
      };
      match &chip.kind {
        ChipKind::Mention { user_id: id, bot } => {
          annotation.r#type = Some(proto::AnnotationType::UserMention as i32);
          annotation.user_mention_metadata = Some(proto::UserMentionMetadata {
            id: Some(user_id(id, *bot)),
            r#type: Some(proto::user_mention_metadata::Type::Mention as i32),
            ..Default::default()
          });
        },
        ChipKind::MentionAll => {
          annotation.r#type = Some(proto::AnnotationType::UserMention as i32);
          annotation.user_mention_metadata = Some(proto::UserMentionMetadata {
            r#type: Some(proto::user_mention_metadata::Type::MentionAll as i32),
            ..Default::default()
          });
        },
        ChipKind::Command { bot_id, command_id, name } => {
          annotation.r#type = Some(proto::AnnotationType::SlashCommand as i32);
          annotation.slash_command_metadata = Some(proto::SlashCommandMetadata {
            id: Some(user_id(bot_id, true)),
            r#type: Some(proto::slash_command_metadata::Type::Invoke as i32),
            command_name: Some(name.clone()),
            command_id: Some(*command_id),
            triggers_dialog: Some(false),
            ..Default::default()
          });
        },
      }
      Some(annotation)
    })
    .collect()
}

/// The annotations that carry the formatting and the links of an outgoing message, at UTF-16 offsets: the mirror of
/// `annotations`, which reads them. A link (a `[label](url)` the person typed) goes as a `Url` annotation over its
/// label; an address typed as it is has no span and goes as plain text. Custom emoji are left out: only an edit has
/// them, and `edited_body` marks them. Mentions are left out: `chip_annotations`
/// marks them. Items on neighboring lines also get the list that wraps them, as on a message that was received. A
/// code block goes with the line break that ends it when text follows, as Google Chat's own clients send it.
pub fn format_annotations(text: &str, spans: &[Span]) -> Vec<proto::Annotation> {
  use proto::format_metadata::FormatType as Format;
  let format = |format: Format| proto::Annotation {
    r#type: Some(proto::AnnotationType::FormatData as i32),
    format_metadata: Some(proto::FormatMetadata {
      format_type: Some(format as i32),
      ..Default::default()
    }),
    ..Default::default()
  };
  let lists = list_ranges(text, spans)
    .into_iter()
    .map(|range| (range, format(Format::BulletedList)));
  let formats = spans.iter().filter_map(|span| {
    let annotation = match &span.kind {
      SpanKind::Bold => format(Format::Bold),
      SpanKind::Italic => format(Format::Italic),
      SpanKind::Strike => format(Format::Strike),
      SpanKind::Underline => format(Format::Underline),
      SpanKind::Code => format(Format::Monospace),
      SpanKind::CodeBlock => format(Format::MonospaceBlock),
      SpanKind::ListItem => format(Format::BulletedListItem),
      SpanKind::Link(url) => proto::Annotation {
        r#type: Some(proto::AnnotationType::Url as i32),
        url_metadata: Some(proto::UrlMetadata {
          url: Some(proto::Url { url: Some(url.clone()) }),
          url_source: Some(proto::url_metadata::UrlSource::RichText as i32),
          ..Default::default()
        }),
        ..Default::default()
      },
      SpanKind::Mention(_) | SpanKind::MentionAll | SpanKind::CustomEmoji { .. } => return None,
    };
    let range = match span.kind {
      SpanKind::CodeBlock if text.get(span.range.end..).is_some_and(|rest| rest.starts_with('\n')) => {
        span.range.start..span.range.end + 1
      },
      _ => span.range.clone(),
    };
    Some((range, annotation))
  });
  lists
    .chain(formats)
    .filter_map(|(range, annotation)| {
      let covered = text.get(range.clone()).filter(|covered| !covered.is_empty())?;
      Some(proto::Annotation {
        start_index: Some(utf16_units(text.get(..range.start)?)),
        length: Some(utf16_units(covered)),
        ..annotation
      })
    })
    .collect()
}

/// The ranges of the lists that the list items in `spans` make: items on neighboring lines are one list.
fn list_ranges(text: &str, spans: &[Span]) -> Vec<Range<usize>> {
  let mut items: Vec<&Range<usize>> = spans
    .iter()
    .filter(|span| span.kind == SpanKind::ListItem)
    .map(|span| &span.range)
    .collect();
  items.sort_by_key(|item| item.start);
  let mut lists: Vec<Range<usize>> = Vec::new();
  for item in items {
    match lists.last_mut() {
      Some(list) if text.get(list.end..item.start) == Some("\n") => list.end = item.end,
      _ => lists.push(item.clone()),
    }
  }
  lists
}

/// How a typed message shows while it is pending: its mentions, formatting, and typed links, and a link over each
/// address no typed link covers.
pub fn pending_spans(typed: &Parsed) -> Vec<Span> {
  let mentions = typed.chips.iter().filter_map(|chip| {
    let kind = match &chip.kind {
      ChipKind::Mention { user_id, .. } => SpanKind::Mention(user_id.clone()),
      ChipKind::MentionAll => SpanKind::MentionAll,
      ChipKind::Command { .. } => return None,
    };
    Some(Span { range: chip.range.clone(), kind })
  });
  with_links(&typed.text, mentions.chain(typed.spans.iter().cloned()).collect())
}

/// The commands of the apps in the conversation, by name, without the ones that open a dialog.
pub fn slash_commands(response: &proto::AutocompleteSlashCommandsResponse) -> Vec<SlashCommand> {
  let mut commands: Vec<SlashCommand> = response
    .bots_in_group
    .iter()
    .filter_map(|bot| {
      let app = bot.bot.as_ref().and_then(user)?;
      Some(bot.slash_commands.iter().filter_map(move |command| {
        let name = command.name.clone().filter(|name| !name.is_empty())?;
        if command.triggers_dialog.unwrap_or(false) {
          return None;
        }
        Some(SlashCommand {
          bot_id: app.id.clone(),
          bot_name: app.name.clone(),
          bot_avatar: app.avatar_url.clone(),
          id: command.command_id?,
          name: if name.starts_with('/') {
            name
          } else {
            format!("/{name}")
          },
          description: command.description.clone().unwrap_or_default(),
        })
      }))
    })
    .flatten()
    .collect();
  commands.sort_by_cached_key(|command| command.name.to_lowercase());
  commands
}

fn attachment_url(url_type: &str, upload: &proto::UploadMetadata, size: &str) -> String {
  format!(
    "https://chat.google.com/api/get_attachment_url?url_type={url_type}&content_type={}&attachment_token={}{size}",
    urlencoding::encode(upload.content_type.as_deref().unwrap_or_default()),
    urlencoding::encode(upload.attachment_token.as_deref().unwrap_or_default()),
  )
}

fn positive(value: Option<i32>) -> Option<u32> {
  value.filter(|value| *value > 0).map(|value| value as u32)
}

fn annotations(text: &str, annotations: &[proto::Annotation]) -> (Vec<Span>, Vec<Attachment>) {
  use proto::AnnotationType as Type;
  use proto::format_metadata::FormatType as Format;
  let index = Utf16Index::new(text);
  let mut spans = Vec::new();
  let mut attachments = Vec::new();
  for annotation in annotations {
    let mut range = index.range(annotation.start_index.unwrap_or(0), annotation.length.unwrap_or(0));
    // A code block comes with the line break that ends it, which is not code.
    let block =
      annotation.format_metadata.as_ref().and_then(|format| format.format_type) == Some(Format::MonospaceBlock as i32);
    if block && text.get(range.clone()).is_some_and(|covered| covered.ends_with('\n')) {
      range.end -= 1;
    }
    let mut span = |kind: SpanKind| {
      if !range.is_empty() {
        spans.push(Span { range: range.clone(), kind });
      }
    };
    match annotation.r#type.and_then(|value| Type::try_from(value).ok()) {
      Some(Type::FormatData) => {
        let format = annotation.format_metadata.as_ref().and_then(|format| format.format_type);
        match format.and_then(|value| Format::try_from(value).ok()) {
          Some(Format::Bold) => span(SpanKind::Bold),
          Some(Format::Italic) => span(SpanKind::Italic),
          Some(Format::Strike) => span(SpanKind::Strike),
          Some(Format::Underline) => span(SpanKind::Underline),
          Some(Format::Monospace | Format::SourceCode) => span(SpanKind::Code),
          Some(Format::MonospaceBlock) => span(SpanKind::CodeBlock),
          // The list itself (BULLETED_LIST) only wraps its items.
          Some(Format::BulletedListItem) => span(SpanKind::ListItem),
          _ => {},
        }
      },
      Some(Type::UserMention) => {
        let Some(mention) = &annotation.user_mention_metadata else {
          continue;
        };
        if mention.r#type == Some(proto::user_mention_metadata::Type::MentionAll as i32) {
          span(SpanKind::MentionAll);
        } else if let Some(id) = mention.id.as_ref().and_then(|id| id.id.clone()) {
          span(SpanKind::Mention(id));
        }
      },
      Some(Type::Url) => {
        let Some(meta) = &annotation.url_metadata else {
          continue;
        };
        let Some(url) = meta.url.as_ref().and_then(|url| url.url.clone()) else {
          continue;
        };
        span(SpanKind::Link(url.clone()));
        let title = meta.title.clone().unwrap_or_default();
        let image = meta.image_url.as_deref().and_then(absolute);
        if !meta.should_not_render.unwrap_or(false) && (!title.is_empty() || image.is_some()) {
          attachments.push(Attachment {
            kind: AttachmentKind::LinkPreview,
            name: if title.is_empty() {
              meta.domain.clone().unwrap_or_default()
            } else {
              title
            },
            mime: meta.mime_type.clone().unwrap_or_default(),
            url,
            thumb_url: image,
            width: positive(meta.int_image_width),
            height: positive(meta.int_image_height),
          });
        }
      },
      Some(Type::UploadMetadata) => {
        let Some(upload) = &annotation.upload_metadata else {
          continue;
        };
        let mime = upload.content_type.clone().unwrap_or_default();
        let kind = match mime.split('/').next() {
          Some("image") => AttachmentKind::Image,
          Some("video") => AttachmentKind::Video,
          _ => AttachmentKind::File,
        };
        let dimension = upload.original_dimension.as_ref();
        attachments.push(Attachment {
          kind,
          name: upload.content_name.clone().unwrap_or_default(),
          url: attachment_url("DOWNLOAD_URL", upload, ""),
          thumb_url: (kind == AttachmentKind::Image).then(|| attachment_url("FIFE_URL", upload, "&sz=w1024")),
          width: positive(dimension.and_then(|dimension| dimension.width)),
          height: positive(dimension.and_then(|dimension| dimension.height)),
          mime,
        });
      },
      Some(Type::DriveFile | Type::DriveDoc | Type::DriveSheet | Type::DriveSlide | Type::DriveForm) => {
        let Some(drive) = &annotation.drive_metadata else {
          continue;
        };
        let Some(id) = &drive.id else { continue };
        attachments.push(Attachment {
          kind: AttachmentKind::Drive,
          name: drive.title.clone().unwrap_or_default(),
          mime: drive.mimetype.clone().unwrap_or_default(),
          url: crate::http::drive_open_url(id),
          thumb_url: drive.thumbnail_url.as_deref().and_then(absolute),
          width: positive(drive.thumbnail_width),
          height: positive(drive.thumbnail_height),
        });
      },
      Some(Type::CustomEmoji) => {
        let Some(emoji) = annotation
          .custom_emoji_metadata
          .as_ref()
          .and_then(|meta| meta.custom_emoji.as_ref())
        else {
          continue;
        };
        // The offsets have to be exact: one that is clamped into the text would put the emoji over other text.
        let placeholder = &text[range.clone()];
        if annotation.start_index.is_some_and(|start| start < 0) || annotation.length != Some(utf16_units(placeholder))
        {
          continue;
        }
        let kept = proto::Annotation {
          start_index: None,
          length: None,
          ..annotation.clone()
        };
        let wire = EmojiWire {
          placeholder: placeholder.to_string(),
          annotation: kept.encode_to_vec(),
        };
        span(SpanKind::CustomEmoji {
          url: custom_emoji_url(emoji).unwrap_or_default(),
          shortcode: emoji.shortcode.clone().unwrap_or_default(),
          wire: Some(wire),
        });
      },
      Some(Type::VideoCall) => {
        let space = annotation
          .video_call_metadata
          .as_ref()
          .and_then(|call| call.meeting_space.as_ref());
        let Some(url) = space.and_then(|space| space.meeting_url.clone()) else {
          continue;
        };
        attachments.push(Attachment {
          kind: AttachmentKind::Meet,
          name: "Google Meet".into(),
          mime: String::new(),
          url,
          thumb_url: None,
          width: None,
          height: None,
        });
      },
      _ => {},
    }
  }
  (with_links(text, spans), attachments)
}

/// `spans` in text order, with a link over each web address in `text` that has none. Google Chat marks a link only
/// when the sender's client did, and an address typed here as it is goes out as plain text (a `[label](url)` typed
/// here already has its span). Addresses inside code stay text.
pub fn with_links(text: &str, mut spans: Vec<Span>) -> Vec<Span> {
  let mut finder = linkify::LinkFinder::new();
  finder.kinds(&[linkify::LinkKind::Url]);
  let found: Vec<Span> = finder
    .links(text)
    .map(|link| link.start()..link.end())
    .filter(|range| {
      !spans.iter().any(|span| {
        matches!(span.kind, SpanKind::Link(_) | SpanKind::Code | SpanKind::CodeBlock)
          && span.range.start < range.end
          && range.start < span.range.end
      })
    })
    .map(|range| Span {
      kind: SpanKind::Link(text[range.clone()].to_string()),
      range,
    })
    .collect();
  spans.extend(found);
  spans.sort_by_key(|span| (span.range.start, span.range.end));
  spans
}

/// The text of the HTML subset cards use (`<b>`, `<a href>`, `<br>`, `<font>`), and the byte ranges `<b>` makes bold.
fn strip_tags(html: &str) -> (String, Vec<Range<usize>>) {
  let decode = |chunk: &str| {
    chunk
      .replace("&amp;", "&")
      .replace("&lt;", "<")
      .replace("&gt;", ">")
      .replace("&quot;", "\"")
      .replace("&#39;", "'")
      .replace("&nbsp;", " ")
  };
  let mut text = String::with_capacity(html.len());
  let mut bold = Vec::new();
  let mut bold_from = None;
  let mut rest = html;
  while let Some(open) = rest.find('<') {
    text.push_str(&decode(&rest[..open]));
    let Some(close) = rest[open..].find('>') else {
      rest = &rest[open..];
      break;
    };
    let tag = rest[open + 1..open + close].trim().to_ascii_lowercase();
    match tag.as_str() {
      "b" | "strong" => {
        if bold_from.is_none() {
          bold_from = Some(text.len());
        }
      },
      "/b" | "/strong" => {
        if let Some(from) = bold_from.take() {
          bold.push(from..text.len());
        }
      },
      tag if tag.starts_with("br") => text.push('\n'),
      _ => {},
    }
    rest = &rest[open + close + 1..];
  }
  text.push_str(&decode(rest));
  if let Some(from) = bold_from {
    bold.push(from..text.len());
  }
  (text, bold)
}

/// A card text without the space around it, and the byte ranges of its bold parts.
fn rich(text: Option<&proto::JAddOnsFormattedText>) -> (String, Vec<Range<usize>>) {
  use proto::j_add_ons_formatted_text::formatted_text_element::styled_text::{FontWeight, Style};
  let Some(text) = text else {
    return (String::new(), Vec::new());
  };
  let (mut out, mut bold) = if text.formatted_text_elements.is_empty() {
    strip_tags(text.original_text.as_deref().unwrap_or_default())
  } else {
    (String::new(), Vec::new())
  };
  for element in &text.formatted_text_elements {
    if let Some(styled) = &element.styled_text {
      if styled.styles.contains(&(Style::Br as i32)) {
        out.push('\n');
      }
      let from = out.len();
      out.push_str(styled.text.as_deref().unwrap_or_default());
      if styled.styles.contains(&(Style::BoldDeprecated as i32)) || styled.font_weight == Some(FontWeight::Bold as i32)
      {
        bold.push(from..out.len());
      }
    }
    if let Some(link) = &element.hyperlink {
      out.push_str(link.text.as_deref().or(link.link.as_deref()).unwrap_or_default());
    }
  }
  let start = out.len() - out.trim_start().len();
  let trimmed = out.trim();
  let end = start + trimmed.len();
  let bold = bold
    .into_iter()
    .map(|range| range.start.clamp(start, end) - start..range.end.clamp(start, end) - start)
    .filter(|range| !range.is_empty())
    .collect();
  (trimmed.to_string(), bold)
}

fn formatted(text: Option<&proto::JAddOnsFormattedText>) -> String {
  rich(text).0
}

fn click_url(click: Option<&proto::JAddOnsOnClick>) -> Option<String> {
  let click = click?;
  click
    .open_link
    .as_ref()
    .and_then(|open| open.url.clone())
    .or_else(|| click.link.clone())
    .filter(|url| !url.is_empty())
}

/// A button's form action, kept whole so the click sends back what the card carried.
fn card_action(action: &proto::JAddOnsFormAction) -> Option<CardAction> {
  let method = action.action_method_name.clone().filter(|method| !method.is_empty())?;
  Some(CardAction {
    method,
    parameters: action
      .parameters
      .iter()
      .map(|parameter| {
        (
          parameter.key.clone().unwrap_or_default(),
          parameter.value.clone().unwrap_or_default(),
        )
      })
      .collect(),
    load_indicator: action.load_indicator.unwrap_or(0),
    persist_values: action.persist_values.unwrap_or(false),
    interaction: action.interaction.unwrap_or(0),
    all_widgets_are_required: action.all_widgets_are_required.unwrap_or(false),
  })
}

fn card(item: &proto::JAddOnsCardItem, id: &str) -> Card {
  let mut card = Card { id: id.to_string(), ..Card::default() };
  if let Some(header) = &item.header {
    card.title = formatted(header.title.as_ref());
    card.subtitle = formatted(header.subtitle.as_ref());
    card.image = header.image_url.as_deref().and_then(absolute);
  }
  for section in &item.sections {
    let mut out = CardSection {
      header: formatted(section.header.as_ref()),
      ..CardSection::default()
    };
    let mut line = |label: String, (text, bold): (String, Vec<Range<usize>>)| {
      if !label.is_empty() || !text.is_empty() {
        out.lines.push(CardLine { label, text, bold });
      }
    };
    let mut buttons = Vec::new();
    for widget in &section.widgets {
      if let Some(paragraph) = &widget.text_paragraph {
        line(String::new(), rich(paragraph.text.as_ref()));
      }
      if let Some(pair) = &widget.text_key_value {
        line(formatted(pair.key.as_ref()), rich(pair.text.as_ref()));
      }
      if let Some(pair) = &widget.image_key_value {
        line(String::new(), rich(pair.text.as_ref()));
      }
      if let Some(pair) = &widget.key_value {
        let (content, bold) = rich(pair.content.as_ref());
        line(formatted(pair.top_label.as_ref()), (content.clone(), bold));
        line(String::new(), rich(pair.bottom_label.as_ref()));
        if let Some(url) = click_url(pair.on_click.as_ref()) {
          buttons.push(CardButton {
            label: content,
            url: Some(url),
            action: None,
          });
        }
      }
      for button in &widget.buttons {
        let Some(button) = &button.text_button else {
          continue;
        };
        let label = formatted(button.text.as_ref());
        if label.is_empty() || button.disabled.unwrap_or(false) {
          continue;
        }
        let url = click_url(button.on_click.as_deref());
        let action = if url.is_none() {
          button
            .on_click
            .as_ref()
            .and_then(|click| click.action.as_ref())
            .and_then(card_action)
        } else {
          None
        };
        buttons.push(CardButton { label, url, action });
      }
    }
    out.buttons = buttons;
    if !out.header.is_empty() || !out.lines.is_empty() || !out.buttons.is_empty() {
      card.sections.push(out);
    }
  }
  card
}

/// Where a topic sorts among its conversation's. The topic of a deleted message has a sort time of zero, so it
/// sorts by when it was created, which is where Google Chat shows its tombstone.
pub fn topic_time(topic: &proto::Topic) -> crate::model::Micros {
  let created = || topic.replies.first().and_then(|message| message.create_time);
  let positive = |time: &crate::model::Micros| *time > 0;
  topic
    .sort_time
    .filter(positive)
    .or_else(|| topic.create_time_usec.filter(positive))
    .or_else(created)
    .unwrap_or(0)
}

pub fn message(message: &proto::Message, users: &Users) -> Option<Message> {
  let id = message.id.as_ref()?;
  let topic = id.parent_id.as_ref()?.topic_id.as_ref()?;
  let group = group_id(topic.group_id.as_ref()?)?;
  let (sender_id, sender_name, sender_avatar) = sender(message, users);
  let notice = notice(message, users);
  let (text, spans, attachments) = if let Some(notice) = &notice {
    // Wire offsets refer to Google's original text, not to the localized sentence.
    (notice.text(crate::language::tag()), Vec::new(), Vec::new())
  } else {
    let text = message.text_body.clone().unwrap_or_default();
    let (spans, attachments) = annotations(&text, &message.annotations);
    let (text, spans) = show_custom_emoji(text, spans);
    (text, spans, attachments)
  };
  let reactions = message.reactions.iter().filter_map(reaction_from).collect();
  let cards: Vec<Card> = message
    .attachments
    .iter()
    .filter_map(|attachment| {
      let item = attachment.card_add_on_data.as_ref()?;
      Some(card(item, attachment.attachment_id.as_deref().unwrap_or_default()))
    })
    .filter(|card| !card.is_empty())
    .collect();
  let forward = |quoted: &proto::QuotedMessageMetadata| {
    quoted.quote_type == Some(proto::message_info::reply_to::QuoteType::Forward as i32)
  };
  let quote = message.quoted_message_metadata.as_ref().map(|quoted| Quote {
    sender_name: quoted
      .app_profile
      .as_ref()
      .and_then(|profile| profile.displayname.clone())
      .filter(|name| !name.is_empty())
      .or_else(|| quoted.creator_profile.as_ref().and_then(|profile| profile.name.clone()))
      .or_else(|| {
        let id = quoted.creator_id.as_ref()?.id.as_ref()?;
        users.get(id).map(|user| user.name.clone())
      })
      .unwrap_or_default(),
    text: {
      let raw = quoted.text_body.clone().unwrap_or_default();
      if quoted.annotations.iter().any(|a| a.custom_emoji_metadata.is_some()) {
        let (spans, _) = annotations(&raw, &quoted.annotations);
        show_custom_emoji(raw, spans).0
      } else {
        raw
      }
    },
    // A forward (quote type 2) names the conversation it comes from, the same one too.
    forwarded_from: forward(quoted).then(|| {
      quoted
        .forwarded_from
        .as_ref()
        .and_then(|source| source.name.clone())
        .unwrap_or_default()
    }),
    origin: if forward(quoted) {
      None
    } else {
      quoted
        .message_id
        .as_ref()
        .and_then(|id| id.message_id.clone())
        .map(|message_id| crate::model::QuoteOrigin {
          message_id,
          time: quoted.create_time_micros,
        })
    },
  });
  Some(Message {
    id: id.message_id.clone()?,
    topic_id: topic.topic_id.clone().unwrap_or_default(),
    reply: message.is_inline_reply == Some(true),
    thread_summary: None,
    group,
    sender_id,
    sender_name,
    sender_avatar,
    text,
    system: notice.is_some() || message.message_type == Some(proto::message::MessageType::SystemMessage as i32),
    notice: notice.map(Into::into),
    spans,
    time: message.create_time.unwrap_or(0),
    update_time: message.last_update_time.unwrap_or(0),
    edited: message.last_edit_time.unwrap_or(0) > 0,
    reactions,
    attachments,
    cards,
    quote,
    starred: message
      .message_labels
      .iter()
      .any(|label| label.label_type == Some(STARRED_LABEL)),
    pending: false,
    failed: false,
  })
}

/// `MessageLabel::label_type` of the user's star.
pub const STARRED_LABEL: i32 = 1;

pub fn emoji_text(emoji: &proto::Emoji) -> Option<String> {
  if let Some(unicode) = emoji.unicode.clone().filter(|unicode| !unicode.is_empty()) {
    return Some(unicode);
  }
  let custom = emoji.custom_emoji.as_ref()?;
  custom.shortcode.clone().filter(|code| !code.is_empty())
}

/// The emoji of a reaction, with what the wire says of a custom one: nobody is counted on it yet.
pub fn reaction_emoji(emoji: &proto::Emoji) -> Option<Reaction> {
  let custom = emoji.custom_emoji.as_ref();
  Some(Reaction {
    image_url: custom.and_then(custom_emoji_url),
    custom_uuid: custom.and_then(|custom| custom.uuid.clone()).filter(|uuid| !uuid.is_empty()),
    custom_token: custom
      .and_then(|custom| custom.read_token.clone())
      .filter(|token| !token.is_empty()),
    ..Reaction::named(&emoji_text(emoji)?)
  })
}

fn reaction_from(reaction: &proto::Reaction) -> Option<Reaction> {
  Some(Reaction {
    count: reaction.count.unwrap_or(0).max(0) as u32,
    mine: reaction.current_user_participated.unwrap_or(false),
    ..reaction_emoji(reaction.emoji.as_ref()?)?
  })
}

/// Image URL of a custom emoji: its short-lived URL when the wire has one, else the Chat image endpoint the web
/// client builds from `read_token` (`/api/get_custom_emoji_image?custom_emoji_read_token=`).
pub fn custom_emoji_url(emoji: &proto::CustomEmoji) -> Option<String> {
  if let Some(url) = emoji.ephemeral_url.as_deref().and_then(absolute) {
    return Some(url);
  }
  let token = emoji.read_token.as_deref().filter(|token| !token.is_empty())?;
  Some(format!(
    "https://chat.google.com/api/get_custom_emoji_image?custom_emoji_read_token={}&sz=s64",
    urlencoding::encode(token)
  ))
}

/// A text with some ranges of it written another way, and where that moves the rest.
struct Swaps<'a> {
  from: &'a str,
  /// The new text, up to the last range replaced.
  to: String,
  /// Each range replaced, in text order: where it was, and where what took its place is.
  done: Vec<(Range<usize>, Range<usize>)>,
}

impl<'a> Swaps<'a> {
  const fn new(from: &'a str) -> Self {
    Self {
      from,
      to: String::new(),
      done: Vec::new(),
    }
  }

  /// Where the last range replaced ends.
  fn end(&self) -> usize {
    self.done.last().map_or(0, |(was, _)| was.end)
  }

  /// Writes `text` in place of `range` and answers its place in the new text. A range that is empty, not one of the
  /// text, or starts before the end of one replaced already is left as it is.
  fn put(&mut self, range: Range<usize>, text: &str) -> Option<Range<usize>> {
    self.from.get(range.clone()).filter(|covered| !covered.is_empty())?;
    self.to.push_str(self.from.get(self.end()..range.start)?);
    let start = self.to.len();
    self.to.push_str(text);
    let is = start..self.to.len();
    self.done.push((range, is.clone()));
    Some(is)
  }

  /// `range` on the new text. An edge inside a range that was replaced moves out to its edge.
  fn moved(&self, range: &Range<usize>) -> Range<usize> {
    let place = |at: usize, end: bool| {
      let before = self
        .done
        .partition_point(|(was, _)| was.start < at || (!end && was.start == at));
      match before.checked_sub(1).and_then(|last| self.done.get(last)) {
        None => at,
        Some((was, is)) if at >= was.end => at - was.end + is.end,
        Some((_, is)) if end => is.end,
        Some((_, is)) => is.start,
      }
    };
    place(range.start, false)..place(range.end, true)
  }

  fn finish(mut self) -> String {
    self.to.push_str(&self.from[self.end()..]);
    self.to
  }
}

/// Puts each custom emoji's shortcode in place of the placeholder the wire leaves in `text`, and moves the other
/// spans onto the new text. An emoji that overlaps one before it is left out.
fn show_custom_emoji(text: String, spans: Vec<Span>) -> (String, Vec<Span>) {
  if !spans.iter().any(|span| matches!(span.kind, SpanKind::CustomEmoji { .. })) {
    return (text, spans);
  }
  let (mut emoji, mut spans): (Vec<Span>, Vec<Span>) = spans
    .into_iter()
    .partition(|span| matches!(span.kind, SpanKind::CustomEmoji { .. }));
  emoji.sort_by_key(|span| span.range.start);
  let mut swaps = Swaps::new(&text);
  let mut placed = Vec::with_capacity(emoji.len());
  for mut span in emoji {
    let SpanKind::CustomEmoji { shortcode, .. } = &mut span.kind else {
      continue;
    };
    if shortcode.is_empty() {
      shortcode.push_str(&text[span.range.clone()]);
    }
    if let Some(range) = swaps.put(span.range, shortcode) {
      placed.push(Span { range, kind: span.kind });
    }
  }
  for span in &mut spans {
    span.range = swaps.moved(&span.range);
  }
  spans.extend(placed);
  spans.sort_by_key(|span| (span.range.start, span.range.end));
  (swaps.finish(), spans)
}

/// The text and annotations a changed message goes out with: `chip_annotations`, `format_annotations`, and its custom
/// emoji as Chat sent them, each over its placeholder again. An emoji Chat never sent (`wire`) is only its shortcode.
pub fn edited_body(typed: Parsed) -> (String, Vec<proto::Annotation>) {
  let Parsed { text, mut chips, mut spans } = typed;
  let mut swaps = Swaps::new(&text);
  let mut emoji = Vec::new();
  for span in &spans {
    let SpanKind::CustomEmoji { wire: Some(wire), .. } = &span.kind else {
      continue;
    };
    let Ok(annotation) = proto::Annotation::decode(wire.annotation.as_slice()) else {
      continue;
    };
    if let Some(range) = swaps.put(span.range.clone(), &wire.placeholder) {
      emoji.push((range, annotation));
    }
  }
  let body = if emoji.is_empty() {
    text
  } else {
    for chip in &mut chips {
      chip.range = swaps.moved(&chip.range);
    }
    for span in &mut spans {
      span.range = swaps.moved(&span.range);
    }
    swaps.finish()
  };
  let mut annotations = chip_annotations(&body, &chips);
  annotations.extend(format_annotations(&body, &spans));
  annotations.extend(emoji.into_iter().map(|(range, annotation)| proto::Annotation {
    start_index: Some(utf16_units(&body[..range.start])),
    length: Some(utf16_units(&body[range])),
    ..annotation
  }));
  (body, annotations)
}

#[cfg(test)]
mod tests {

  use std::ops::Range;

  use super::{
    Users, Utf16Index, absolute, annotations, emoji_text, format_annotations, group, group_id, is_member,
    listed_sections, merge_receipts, message, notify, pending_spans, proto_group_id, read_receipts, room_state,
    sidebar, strip_tags, user, with_links,
  };
  use crate::markup::parse;
  use crate::model::{
    Chip, ChipKind, GroupId, Message, Notify, ReadReceipt, SectionId, Span, SpanKind, UnreadKinds, User,
  };
  use crate::proto;

  /// A `paginated_world` answer with `fetch_roster_sections`, as the server sends it: entries out of order, the
  /// pinned conversations (5) and Meetings among them.
  fn roster_answer() -> serde_json::Value {
    serde_json::json!([[
      "dfe.w.pwr",
      [[
        "dfe.w.wsr",
        null,
        null,
        "1",
        [],
        true,
        "token",
        null,
        null,
        [
          [
            null,
            [[2, [0, ""], ""], "4", "", false, false, 23, null, null, null, [1], 0],
            null,
            false
          ],
          [
            null,
            [[5, [0, ""], ""], "0", "", false, false, 0, null, null, null, null, 0],
            null,
            false
          ],
          [
            "token",
            [
              [3, [4, "-17"], "-17"],
              "1",
              "Clients",
              false,
              false,
              15,
              null,
              null,
              null,
              [1],
              15
            ],
            [],
            true
          ],
          [
            null,
            [[1, [0, ""], ""], "2", "", false, false, 15, null, null, null, [1], 15],
            null,
            false
          ],
          [
            null,
            [[4, [0, ""], ""], "3", "", false, false, 0, null, null, null, [1], 0],
            null,
            false
          ],
          [
            "token",
            [[3, [4, "predefined_meeting_chat"], "predefined_meeting_chat"], "5", "Meetings"],
            [],
            true
          ]
        ]
      ]]
    ]])
  }

  #[test]
  fn the_sidebar_lists_its_sections_in_order_without_pins_or_meetings() {
    let held = sidebar(&roster_answer()).expect("a sidebar");
    assert_eq!(held.iter().map(|section| section.order).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
    let listed = listed_sections(&held);
    assert_eq!(
      listed
        .iter()
        .map(|section| (&section.id, section.name.as_str()))
        .collect::<Vec<_>>(),
      [
        (&SectionId::Custom("-17".into()), "Clients"),
        (&SectionId::Dms, ""),
        (&SectionId::Apps, ""),
        (&SectionId::Spaces, ""),
      ]
    );
    assert_eq!(held[1].wire_id(), serde_json::json!([3, [4, "-17"], "-17"]));
    assert_eq!(held[2].wire_id(), serde_json::json!([1, null, ""]));
  }

  #[test]
  fn an_answer_without_sections_is_no_sidebar() {
    assert!(sidebar(&serde_json::json!([["dfe.w.pwr", [["dfe.w.wsr", null, null, "1"]]]])).is_none());
  }

  #[test]
  fn utf16_offsets_map_to_character_boundaries() {
    // Each unit maps to the first character boundary at or after it.
    let walk = |text: &str, units: usize| {
      let mut seen = 0;
      for (index, character) in text.char_indices() {
        if seen >= units {
          return index;
        }
        seen += character.len_utf16();
      }
      text.len()
    };
    for text in ["", "Jordan Park", "Riley Brooks: café ünïcödé", "hi 😀 there 👋🏽!", "😀"] {
      let index = Utf16Index::new(text);
      for units in 0..text.encode_utf16().count() + 3 {
        assert_eq!(index.byte(units), walk(text, units), "{text:?} at {units}");
      }
    }
    let index = Utf16Index::new("a😀b");
    assert_eq!(index.range(1, 2), 1..5);
    assert_eq!(index.byte(2), 5);
    assert_eq!(index.range(3, 1), 5..6);
  }

  #[test]
  fn notify_reads_the_levels_the_web_client_writes() {
    assert_eq!(notify(false, Some(4)), Notify::All);
    assert_eq!(notify(false, Some(5)), Notify::MainConversations);
    assert_eq!(notify(false, Some(0)), Notify::All);
    assert_eq!(notify(false, Some(1)), Notify::MainConversations);
    assert_eq!(notify(false, Some(2)), Notify::Mentions);
    assert_eq!(notify(false, Some(3)), Notify::Off);
    assert_eq!(notify(false, None), Notify::All);
    assert_eq!(notify(true, Some(4)), Notify::Off);
    for level in [Notify::All, Notify::MainConversations, Notify::Mentions, Notify::Off] {
      assert_eq!(notify(false, Some(room_state(level))), level);
    }
  }

  fn space_item(state: proto::GroupReadState) -> proto::WorldItemLite {
    proto::WorldItemLite {
      group_id: Some(proto_group_id(&GroupId::Space("AAAA1".into()))),
      room_name: Some("Design reviews".into()),
      read_state: Some(state),
      ..Default::default()
    }
  }

  #[test]
  fn hidden_and_blocked_conversations_stay_but_never_count_as_unread() {
    let users = Users::default();
    let hidden = space_item(proto::GroupReadState {
      hide_timestamp: Some(10),
      unread_message_count: Some(3),
      ..Default::default()
    });
    let shown = group(&hidden, "me", &users, &[]).expect("listed");
    assert!(is_member(&hidden));
    assert!(shown.hidden && !shown.blocked && !shown.unread);

    let blocked = space_item(proto::GroupReadState {
      blocked: Some(true),
      unread_message_count: Some(3),
      ..Default::default()
    });
    let shown = group(&blocked, "me", &users, &[]).expect("listed");
    assert!(shown.blocked && !shown.hidden && !shown.unread);

    let left = space_item(proto::GroupReadState {
      membership_state: Some(proto::MembershipState::MemberNotAMember as i32),
      ..Default::default()
    });
    assert!(!is_member(&left));
  }

  #[test]
  fn only_the_owner_of_a_space_can_delete_it() {
    let users = Users::default();
    let role = |role: proto::MembershipRole| {
      let item = space_item(proto::GroupReadState {
        membership_role: Some(role as i32),
        ..Default::default()
      });
      group(&item, "me", &users, &[]).expect("listed").can_delete
    };
    assert!(role(proto::MembershipRole::RoleOwner));
    assert!(!role(proto::MembershipRole::RoleMember));
  }

  #[test]
  fn the_list_tells_what_its_last_message_and_followed_count_are() {
    let users = Users::default();
    let last = |sender: &str, reply: bool, all: bool| proto::Message {
      id: Some(proto::MessageId {
        parent_id: Some(proto::MessageParentId {
          topic_id: Some(proto::TopicId {
            group_id: Some(proto_group_id(&GroupId::Space("AAAA1".into()))),
            topic_id: Some("topic-1".into()),
          }),
        }),
        message_id: Some("message-1".into()),
      }),
      creator: Some(proto::User {
        user_id: Some(proto::UserId {
          id: Some(sender.into()),
          ..Default::default()
        }),
        ..Default::default()
      }),
      create_time: Some(600),
      text_body: Some("@all standup moved".into()),
      annotations: all
        .then(|| proto::Annotation {
          r#type: Some(proto::AnnotationType::UserMention as i32),
          start_index: Some(0),
          length: Some(4),
          user_mention_metadata: Some(proto::UserMentionMetadata {
            r#type: Some(proto::user_mention_metadata::Type::MentionAll as i32),
            ..Default::default()
          }),
          ..Default::default()
        })
        .into_iter()
        .collect(),
      is_inline_reply: Some(reply),
      ..Default::default()
    };
    let told = |message: proto::Message, read: i64, followed: i64| {
      let mut item = space_item(proto::GroupReadState {
        last_read_time: Some(read),
        unread_subscribed_topic_count: Some(followed),
        ..Default::default()
      });
      item.message = Some(message);
      let shown = group(&item, "me", &users, &[]).expect("listed");
      (shown.unread, shown.mentioned, shown.unread_kinds)
    };
    let main = UnreadKinds { main: true, ..Default::default() };
    let followed = UnreadKinds { followed: true, ..Default::default() };
    let none = UnreadKinds::default();
    assert_eq!(told(last("jpark", false, true), 500, 0), (true, true, main), "@all");
    assert_eq!(told(last("jpark", false, false), 500, 0), (true, false, main), "a post");
    assert_eq!(told(last("jpark", true, false), 500, 0), (true, false, none), "a reply");
    assert_eq!(told(last("jpark", true, false), 500, 1), (true, false, followed));
    assert_eq!(told(last("jpark", true, true), 600, 1), (false, false, none), "all read");
    assert_eq!(told(last("me", false, true), 500, 0), (false, false, none), "the user's own");
  }

  #[test]
  fn a_mark_as_unread_moves_the_read_cursor_before_the_marked_message() {
    let users = Users::default();
    let cursor = |mark: i64| {
      let item = space_item(proto::GroupReadState {
        last_read_time: Some(500),
        mark_as_unread_timestamp_usec: Some(mark),
        ..Default::default()
      });
      let shown = group(&item, "me", &users, &[]).expect("listed");
      (shown.last_read_time, shown.unread)
    };
    assert_eq!(cursor(300), (299, true), "marked from an earlier message");
    assert_eq!(cursor(900), (500, true), "a mark past the cursor leaves it");
    assert_eq!(cursor(0), (500, false), "no mark");
  }

  #[test]
  fn threads_follow_the_in_line_threading_flag_whatever_the_kind() {
    let users = Users::default();
    let threads = |item: proto::WorldItemLite| group(&item, "me", &users, &[]).expect("listed").threads;
    let mut space = space_item(proto::GroupReadState::default());
    assert!(!threads(space.clone()), "a flat space without in-line threading");
    space.inline_threading_enabled = Some(true);
    assert!(threads(space.clone()));
    space.inline_threading_enabled = None;
    space.threaded_group = Some(proto::world_item_lite::ThreadedGroup {});
    assert!(threads(space));
    let dm = proto::WorldItemLite {
      group_id: Some(proto_group_id(&GroupId::Dm("dm-1".into()))),
      inline_threading_enabled: Some(true),
      ..Default::default()
    };
    assert!(threads(dm));
  }

  #[test]
  fn group_id_round_trips() {
    let dm = GroupId::Dm("abc".into());
    let space = GroupId::Space("xyz".into());
    assert_eq!(group_id(&proto_group_id(&dm)), Some(dm));
    assert_eq!(group_id(&proto_group_id(&space)), Some(space));
    assert_eq!(group_id(&proto::GroupId::default()), None);
  }

  #[test]
  fn absolute_urls() {
    assert_eq!(absolute(""), None);
    assert_eq!(
      absolute("//lh3.googleusercontent.com/a"),
      Some("https://lh3.googleusercontent.com/a".into())
    );
    assert_eq!(absolute("https://chat.google.com/x"), Some("https://chat.google.com/x".into()));
  }

  #[test]
  fn user_from_wire() {
    let parsed = user(&proto::User {
      user_id: Some(proto::UserId {
        id: Some("u1".into()),
        ..Default::default()
      }),
      name: Some("Ada".into()),
      first_name: Some("Ada".into()),
      email: Some("ada@x".into()),
      avatar_url: Some("//lh3.googleusercontent.com/a".into()),
      ..Default::default()
    })
    .expect("id is set");
    assert_eq!(parsed.id, "u1");
    assert_eq!(parsed.name, "Ada");
    assert_eq!(parsed.avatar_url.as_deref(), Some("https://lh3.googleusercontent.com/a"));
    assert!(!parsed.is_bot);
    assert_eq!(user(&proto::User::default()), None);
  }

  #[test]
  fn bot_name_and_flag() {
    let parsed = user(&proto::User {
      user_id: Some(proto::UserId {
        id: Some("bot".into()),
        r#type: Some(proto::UserType::Bot as i32),
        ..Default::default()
      }),
      bot_info: Some(proto::BotInfo {
        bot_name: Some("Helper".into()),
        ..Default::default()
      }),
      ..Default::default()
    })
    .expect("id is set");
    assert!(parsed.is_bot);
    assert_eq!(parsed.name, "Helper");
  }

  fn wire_receipt(id: &str, name: Option<&str>, avatar: Option<&str>, read_time: Option<i64>) -> proto::ReadReceipt {
    proto::ReadReceipt {
      read_time_micros: read_time,
      user: Some(proto::User {
        user_id: Some(proto::UserId {
          id: Some(id.into()),
          ..Default::default()
        }),
        name: name.map(Into::into),
        avatar_url: avatar.map(Into::into),
        ..Default::default()
      }),
    }
  }

  fn reader(id: &str, read_time: i64) -> ReadReceipt {
    ReadReceipt {
      user_id: id.into(),
      name: String::new(),
      avatar_url: None,
      read_time,
    }
  }

  #[test]
  fn the_wire_says_which_messages_of_a_topic_are_replies() {
    // A space moved over from the older threading: the message that started a topic has an id of its own.
    let wire = |id: &str, inline_reply: Option<bool>| proto::Message {
      id: Some(proto::MessageId {
        parent_id: Some(proto::MessageParentId {
          topic_id: Some(proto::TopicId {
            group_id: Some(proto_group_id(&GroupId::Space("s".into()))),
            topic_id: Some("topic-1".into()),
          }),
        }),
        message_id: Some(id.into()),
      }),
      is_inline_reply: inline_reply,
      ..Default::default()
    };
    let users = Users::default();
    let starter = message(&wire("message-1", None), &users).expect("the starter");
    let reply = message(&wire("message-2", Some(true)), &users).expect("the reply");
    assert!(!starter.is_thread_reply());
    assert!(reply.is_thread_reply());
    assert_eq!((starter.id.as_str(), starter.topic()), ("message-1", "topic-1"));
    assert_eq!((reply.id.as_str(), reply.topic()), ("message-2", "topic-1"));
  }

  fn wire_message() -> proto::Message {
    proto::Message {
      id: Some(proto::MessageId {
        parent_id: Some(proto::MessageParentId {
          topic_id: Some(proto::TopicId {
            group_id: Some(proto_group_id(&GroupId::Space("s".into()))),
            topic_id: Some("topic-1".into()),
          }),
        }),
        message_id: Some("message-1".into()),
      }),
      message_type: Some(proto::message::MessageType::SystemMessage as i32),
      ..Default::default()
    }
  }

  fn named_user(id: &str, name: &str) -> proto::User {
    proto::User {
      user_id: Some(proto::UserId {
        id: Some(id.into()),
        ..Default::default()
      }),
      name: Some(name.into()),
      ..Default::default()
    }
  }

  #[test]
  fn a_membership_change_names_who_was_added() {
    let mut wire = wire_message();
    wire.text_body = Some("Updated room membership.".into());
    wire.annotations = vec![proto::Annotation {
      r#type: Some(proto::AnnotationType::MembershipChanged as i32),
      membership_changed: Some(proto::MembershipChangedMetadata {
        r#type: Some(proto::membership_changed_metadata::Type::Added as i32),
        initiator_profile: Some(named_user("u1", "Jordan Park")),
        affected_member_profiles: vec![proto::Member {
          user: Some(named_user("u2", "Riley Brooks")),
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    }];
    let shown = message(&wire, &Users::default()).expect("the line");
    assert!(shown.system);
    assert_eq!(shown.text, "Jordan Park added Riley Brooks");

    // The server can name one member but list two IDs. Do not suggest that only one was added.
    let meta = wire.annotations[0].membership_changed.as_mut().expect("membership change");
    meta.affected_members = vec![proto::MemberId::default(); 2];
    assert_eq!(
      message(&wire, &Users::default()).expect("the line").text,
      "Updated room membership."
    );
    assert_eq!(
      super::snippet(&wire, &Users::default()).expect("snippet").text,
      "Updated room membership."
    );
  }

  #[test]
  fn a_membership_change_names_who_was_removed() {
    let mut wire = wire_message();
    wire.text_body = Some("Updated room membership.".into());
    wire.annotations = vec![proto::Annotation {
      r#type: Some(proto::AnnotationType::MembershipChanged as i32),
      membership_changed: Some(proto::MembershipChangedMetadata {
        r#type: Some(proto::membership_changed_metadata::Type::Removed as i32),
        initiator_profile: Some(named_user("u1", "Jordan Park")),
        affected_member_profiles: vec![
          proto::Member {
            user: Some(named_user("u2", "Riley Brooks")),
            ..Default::default()
          },
          proto::Member {
            user: Some(named_user("u3", "Sam Okafor")),
            ..Default::default()
          },
        ],
        ..Default::default()
      }),
      ..Default::default()
    }];
    let shown = message(&wire, &Users::default()).expect("the line");
    assert_eq!(shown.text, "Jordan Park removed Riley Brooks and Sam Okafor");
    assert_eq!(
      shown.notice.as_ref().expect("named removal").text("pt-BR"),
      "Jordan Park removeu Riley Brooks e Sam Okafor"
    );
  }

  /// What a notice shows for `Jordan Park` adding `members`.
  fn added_notice(members: Vec<proto::Member>, users: &Users) -> String {
    let mut wire = wire_message();
    wire.text_body = Some("Updated room membership.".into());
    wire.annotations = vec![proto::Annotation {
      r#type: Some(proto::AnnotationType::MembershipChanged as i32),
      membership_changed: Some(proto::MembershipChangedMetadata {
        r#type: Some(proto::membership_changed_metadata::Type::Added as i32),
        initiator_profile: Some(named_user("u1", "Jordan Park")),
        affected_member_profiles: members,
        ..Default::default()
      }),
      ..Default::default()
    }];
    message(&wire, users).expect("the line").text
  }

  #[test]
  fn a_notice_without_an_actor_agrees_with_the_people_named() {
    let mut wire = wire_message();
    let mut members = Vec::new();
    for (id, name, expected) in [
      ("one", "João", "João recebeu um convite"),
      ("two", "Lívia", "João e Lívia receberam um convite"),
      ("three", "José", "João, Lívia e José receberam um convite"),
    ] {
      members.push(person_member(id, name));
      wire.annotations = vec![proto::Annotation {
        membership_changed: Some(proto::MembershipChangedMetadata {
          r#type: Some(proto::membership_changed_metadata::Type::Invited as i32),
          affected_member_profiles: members.clone(),
          ..Default::default()
        }),
        ..Default::default()
      }];
      let snippet = super::snippet(&wire, &Users::default()).expect("invitation");
      assert_eq!(snippet.notice.unwrap().text("pt-BR"), expected);
    }
  }

  #[test]
  fn preview_labels_come_from_the_attachment_not_the_literal_text() {
    let users = Users::default();
    let mut wire = wire_message();
    wire.message_type = Some(proto::message::MessageType::UserMessage as i32);
    let attachment = super::snippet(&wire, &users).unwrap();
    assert_eq!(attachment.notice.unwrap().text("pt-BR"), "Enviou um anexo");
    wire.annotations = vec![proto::Annotation {
      r#type: Some(proto::AnnotationType::VideoCall as i32),
      video_call_metadata: Some(proto::VideoCallMetadata {
        meeting_space: Some(proto::MeetingSpace {
          meeting_url: Some("https://meet.google.com/abc-defg-hij".into()),
          ..Default::default()
        }),
        ..Default::default()
      }),
      ..Default::default()
    }];
    let meet = super::snippet(&wire, &users).unwrap();
    let posted = message(&wire, &users).unwrap();
    assert_eq!(crate::model::Snippet::from_message(&posted), meet);
    assert_eq!(posted.preview(), "Shared a Meet link");
    assert_eq!(meet.notice.unwrap().text("pt-BR"), "Compartilhou um link do Meet");
    wire.text_body = Some("Shared a Meet link".into());
    let literal = super::snippet(&wire, &users).unwrap();
    assert_eq!(literal.text, "Shared a Meet link");
    assert!(literal.notice.is_none());
  }

  fn person_member(id: &str, name: &str) -> proto::Member {
    proto::Member {
      user: Some(named_user(id, name)),
      ..Default::default()
    }
  }

  fn group_member(name: Option<&str>) -> proto::Member {
    proto::Member {
      roster: Some(proto::Roster {
        name: name.map(str::to_string),
        ..Default::default()
      }),
      ..Default::default()
    }
  }

  #[test]
  fn a_membership_change_names_groups_and_people() {
    let users = Users::default();
    let group = || group_member(Some("Design team"));
    assert_eq!(added_notice(vec![group()], &users), "Jordan Park added Design team");
    assert_eq!(
      added_notice(vec![person_member("u2", "Riley Brooks"), group()], &users),
      "Jordan Park added Riley Brooks and Design team"
    );
  }

  #[test]
  fn a_membership_change_that_cannot_name_everyone_keeps_the_server_text() {
    let generic = "Updated room membership.";
    let riley = || person_member("u2", "Riley Brooks");
    let mut users = Users::default();
    for unnamed in [
      person_member("u3", ""),
      group_member(None),
      group_member(Some("")),
      proto::Member::default(),
    ] {
      assert_eq!(added_notice(vec![riley(), unnamed.clone()], &users), generic);
      assert_eq!(added_notice(vec![unnamed], &users), generic);
    }
    // Someone the app already knows needs no name on the wire.
    let sam = user(&named_user("u3", "Sam Okafor")).expect("a user");
    users.insert(sam.id.clone(), sam);
    assert_eq!(
      added_notice(vec![riley(), person_member("u3", "")], &users),
      "Jordan Park added Riley Brooks and Sam Okafor"
    );
  }

  #[test]
  fn a_webhook_message_uses_the_assigned_name() {
    let mut wire = wire_message();
    wire.message_type = Some(proto::message::MessageType::UserMessage as i32);
    wire.creator = Some(named_user("bot", "Webhook Bot"));
    wire.text_body = Some("Build 1842 is green.".into());
    wire.app_profile = Some(proto::AppProfile {
      displayname: Some("Launch alerts".into()),
      avatar_url: Some("https://example.com/alerts.png".into()),
    });
    let shown = message(&wire, &Users::default()).expect("the message");
    // The account behind it stays the bot, which is what opening the sender acts on.
    assert_eq!(shown.sender_id, "bot");
    assert_eq!(shown.sender_name, "Launch alerts");
    assert_eq!(shown.sender_avatar.as_deref(), Some("https://example.com/alerts.png"));
  }

  #[test]
  fn a_deleted_message_is_a_line_of_the_conversation() {
    use proto::message::TombstoneMetadata;
    use proto::message::tombstone_metadata::TombstoneType;
    let wire = |tombstone_type: Option<TombstoneType>| proto::Message {
      id: Some(proto::MessageId {
        parent_id: Some(proto::MessageParentId {
          topic_id: Some(proto::TopicId {
            group_id: Some(proto_group_id(&GroupId::Space("s".into()))),
            topic_id: Some("topic-1".into()),
          }),
        }),
        message_id: Some("message-1".into()),
      }),
      message_type: Some(proto::message::MessageType::UserMessage as i32),
      tombstone_metadata: Some(TombstoneMetadata {
        tombstone_type: tombstone_type.map(|kind| kind as i32),
      }),
      ..Default::default()
    };
    let users = Users::default();
    let by_author = message(&wire(Some(TombstoneType::Creator)), &users).expect("the tombstone");
    assert!(by_author.system);
    assert_eq!(by_author.text, "Message deleted by its author");
    assert_eq!(by_author.notice.as_ref().unwrap().text("pt-BR"), "Mensagem excluída pelo autor");
    assert_eq!(
      super::snippet(&wire(Some(TombstoneType::Creator)), &users).unwrap(),
      crate::model::Snippet::from_message(&by_author)
    );
    assert_eq!(message(&wire(None), &users).expect("the tombstone").text, "Message deleted");
  }

  #[test]
  fn the_topic_of_a_deleted_message_sorts_by_when_it_was_created() {
    let topic = |sort_time, create_time_usec| proto::Topic {
      sort_time,
      create_time_usec,
      ..Default::default()
    };
    assert_eq!(super::topic_time(&topic(Some(30), Some(20))), 30);
    assert_eq!(super::topic_time(&topic(Some(0), Some(20))), 20);
    assert_eq!(super::topic_time(&topic(None, None)), 0);
  }

  #[test]
  fn a_quote_of_type_forward_names_the_conversation_it_comes_from() {
    use proto::message_info::reply_to::QuoteType;
    let id = |group: &GroupId, message: &str| proto::MessageId {
      parent_id: Some(proto::MessageParentId {
        topic_id: Some(proto::TopicId {
          group_id: Some(proto_group_id(group)),
          topic_id: Some(message.into()),
        }),
      }),
      message_id: Some(message.into()),
    };
    let here = GroupId::Space("AAAAlaunch1".into());
    // As the server answers a forward within one space: quote type 2 and the source conversation in field 17.
    let quoting = |kind: QuoteType, source: Option<&str>| proto::Message {
      id: Some(id(&here, "msgForward1")),
      quoted_message_metadata: Some(proto::QuotedMessageMetadata {
        message_id: Some(id(&here, "msgQuoted01")),
        text_body: Some("Launch moves to Tuesday.".into()),
        create_time_micros: Some(1_700_000_000_000_000),
        quote_type: Some(kind as i32),
        forwarded_from: source.map(|name| proto::quoted_message_metadata::ForwardedFrom {
          group_id: Some(proto_group_id(&here)),
          name: Some(name.into()),
        }),
        ..Default::default()
      }),
      ..Default::default()
    };
    let users = Users::default();
    let forwarded_from = |wire: &proto::Message| message(wire, &users)?.quote?.forwarded_from;
    assert_eq!(
      forwarded_from(&quoting(QuoteType::Forward, Some("Product launch"))).as_deref(),
      Some("Product launch")
    );
    assert_eq!(forwarded_from(&quoting(QuoteType::Reply, None)), None);
    // Only a quote in reply names a message of this conversation to go to.
    let origin = |wire: &proto::Message| message(wire, &users)?.quote?.origin;
    assert_eq!(origin(&quoting(QuoteType::Forward, Some("Product launch"))), None);
    assert_eq!(
      origin(&quoting(QuoteType::Reply, None)),
      Some(crate::model::QuoteOrigin {
        message_id: "msgQuoted01".into(),
        time: Some(1_700_000_000_000_000),
      })
    );
  }

  #[test]
  fn read_receipts_skip_the_signed_in_user_and_resolve_people_like_a_sender() {
    let mut users = Users::new();
    users.insert(
      "riley".into(),
      User {
        id: "riley".into(),
        name: "Riley Brooks".into(),
        avatar_url: Some("https://lh3.googleusercontent.com/riley".into()),
        ..User::default()
      },
    );
    let set = proto::ReadReceiptSet {
      enabled: Some(true),
      read_receipts: vec![
        // The profile on the wire, with a protocol-relative avatar.
        wire_receipt(
          "jordan",
          Some("Jordan Park"),
          Some("//lh3.googleusercontent.com/jordan"),
          Some(300),
        ),
        // The signed-in user.
        wire_receipt("me", Some("Avery Morgan"), None, Some(500)),
        // Only an id: the users already known answer for it.
        wire_receipt("riley", None, None, Some(200)),
        // Nobody knows this one, but where they have read up to still counts.
        wire_receipt("sam", None, None, Some(100)),
        // Never read anything, and no one at all: nothing to place.
        wire_receipt("noah", Some("Noah Fischer"), None, None),
        proto::ReadReceipt { read_time_micros: Some(50), user: None },
      ],
    };
    let people = read_receipts(&set, "me", &users).expect("receipts are on");
    let shown: Vec<(&str, &str, Option<&str>, i64)> = people
      .iter()
      .map(|person| {
        (
          person.user_id.as_str(),
          person.name.as_str(),
          person.avatar_url.as_deref(),
          person.read_time,
        )
      })
      .collect();
    assert_eq!(
      shown,
      [
        ("sam", "", None, 100),
        ("riley", "Riley Brooks", Some("https://lh3.googleusercontent.com/riley"), 200),
        ("jordan", "Jordan Park", Some("https://lh3.googleusercontent.com/jordan"), 300),
      ]
    );
  }

  #[test]
  fn a_set_with_receipts_off_has_none_and_one_that_lists_readers_is_on() {
    let jordan = || vec![wire_receipt("jordan", Some("Jordan Park"), None, Some(10))];
    let set = |enabled, read_receipts| proto::ReadReceiptSet { enabled, read_receipts };
    let people = |set: &proto::ReadReceiptSet| read_receipts(set, "me", &Users::new());
    assert_eq!(people(&set(Some(false), jordan())), None);
    assert_eq!(people(&set(Some(true), Vec::new())), Some(Vec::new()));
    assert_eq!(people(&set(None, Vec::new())), None);
    assert_eq!(people(&set(None, jordan())).as_ref().map(Vec::len), Some(1));
  }

  #[test]
  fn merging_receipts_moves_people_on_but_never_back() {
    let held = vec![reader("jordan", 100), reader("riley", 200)];
    let merged = merge_receipts(held, vec![reader("jordan", 300), reader("riley", 150), reader("sam", 250)]);
    let order: Vec<(&str, i64)> = merged
      .iter()
      .map(|person| (person.user_id.as_str(), person.read_time))
      .collect();
    assert_eq!(order, [("riley", 200), ("sam", 250), ("jordan", 300)]);
    // A person named twice in one answer counts once, at the later time.
    let twice = merge_receipts(
      Vec::new(),
      vec![reader("jordan", 10), reader("jordan", 30), reader("jordan", 20)],
    );
    assert_eq!(twice, [reader("jordan", 30)]);
    // An event may carry only an id: what is known of the person stays, and a name that comes later is kept.
    let named = ReadReceipt {
      name: "Jordan Park".into(),
      avatar_url: Some("https://lh3.googleusercontent.com/jordan".into()),
      ..reader("jordan", 100)
    };
    let bare = merge_receipts(vec![named.clone()], vec![reader("jordan", 200)]);
    assert_eq!(bare, [ReadReceipt { read_time: 200, ..named.clone() }]);
    let late_name = merge_receipts(vec![reader("jordan", 300)], vec![named.clone()]);
    assert_eq!(late_name, [ReadReceipt { read_time: 300, ..named }]);
  }

  #[test]
  fn strip_tags_keeps_text_and_breaks() {
    assert_eq!(strip_tags("a<br>b &amp; c"), ("a\nb & c".to_string(), vec![]));
    assert_eq!(
      strip_tags("<b>4f2a9c1</b> by <b>&lt;jpark&gt;</b>"),
      ("4f2a9c1 by <jpark>".to_string(), vec![0..7, 11..18])
    );
  }

  #[test]
  fn utf16_bold_span_lands_on_char_boundaries() {
    let (spans, _) = annotations(
      "café",
      &[proto::Annotation {
        r#type: Some(proto::AnnotationType::FormatData as i32),
        start_index: Some(0),
        length: Some(4),
        format_metadata: Some(proto::FormatMetadata {
          format_type: Some(proto::format_metadata::FormatType::Bold as i32),
          ..Default::default()
        }),
        ..Default::default()
      }],
    );
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].kind, SpanKind::Bold);
    assert_eq!(&"café"[spans[0].range.clone()], "café");
  }

  #[test]
  fn bulleted_list_items_become_list_spans() {
    use proto::format_metadata::FormatType as Format;
    let format = |format_type: proto::format_metadata::FormatType, start: i32, length: i32| proto::Annotation {
      r#type: Some(proto::AnnotationType::FormatData as i32),
      start_index: Some(start),
      length: Some(length),
      format_metadata: Some(proto::FormatMetadata {
        format_type: Some(format_type as i32),
        ..Default::default()
      }),
      ..Default::default()
    };
    let text = "New\none\ntwo";
    let (spans, _) = annotations(
      text,
      &[
        format(Format::BulletedList, 4, 7),
        format(Format::BulletedListItem, 4, 3),
        format(Format::BulletedListItem, 8, 3),
      ],
    );
    let items: Vec<&str> = spans
      .iter()
      .filter(|span| span.kind == SpanKind::ListItem)
      .map(|span| &text[span.range.clone()])
      .collect();
    assert_eq!(items, ["one", "two"]);
    assert_eq!(spans.len(), 2);
  }

  #[test]
  fn emoji_prefers_unicode_then_shortcode() {
    assert_eq!(
      emoji_text(&proto::Emoji {
        unicode: Some("🔥".into()),
        ..Default::default()
      })
      .as_deref(),
      Some("🔥")
    );
    assert_eq!(
      emoji_text(&proto::Emoji {
        custom_emoji: Some(proto::CustomEmoji {
          shortcode: Some(":ship:".into()),
          ..Default::default()
        }),
        ..Default::default()
      })
      .as_deref(),
      Some(":ship:")
    );
    assert_eq!(emoji_text(&proto::Emoji::default()), None);
  }

  /// The place, image, and shortcode of each custom emoji of a message.
  fn custom_emoji(shown: &Message) -> Vec<(Range<usize>, &str, &str)> {
    shown
      .spans
      .iter()
      .filter_map(|span| match &span.kind {
        SpanKind::CustomEmoji { url, shortcode, .. } => Some((span.range.clone(), url.as_str(), shortcode.as_str())),
        _ => None,
      })
      .collect()
  }

  #[test]
  fn a_custom_emoji_shows_its_shortcode_and_image() {
    let mut wire = wire_message();
    wire.text_body = Some("\u{FFFD} ship it".into());
    wire.annotations = vec![proto::Annotation {
      r#type: Some(proto::AnnotationType::CustomEmoji as i32),
      start_index: Some(0),
      length: Some(1),
      custom_emoji_metadata: Some(proto::CustomEmojiMetadata {
        custom_emoji: Some(proto::CustomEmoji {
          uuid: Some("emoji-1".into()),
          shortcode: Some(":launch-party:".into()),
          read_token: Some("token-1".into()),
          ..Default::default()
        }),
      }),
      ..Default::default()
    }];
    wire.reactions = vec![proto::Reaction {
      emoji: Some(proto::Emoji {
        custom_emoji: Some(proto::CustomEmoji {
          uuid: Some("emoji-1".into()),
          shortcode: Some(":launch-party:".into()),
          read_token: Some("token-1".into()),
          ..Default::default()
        }),
        ..Default::default()
      }),
      count: Some(2),
      current_user_participated: Some(true),
      ..Default::default()
    }];
    let shown = message(&wire, &Users::default()).expect("the message");
    assert_eq!(shown.text, ":launch-party: ship it");
    assert_eq!(
      custom_emoji(&shown),
      [(
        0..":launch-party:".len(),
        "https://chat.google.com/api/get_custom_emoji_image?custom_emoji_read_token=token-1&sz=s64",
        ":launch-party:"
      )]
    );
    assert!(!format!("{:?}", shown.spans[0].kind).contains("annotation"));
    assert_eq!(shown.reactions[0].emoji, ":launch-party:");
    assert_eq!(
      shown.reactions[0].image_url.as_deref(),
      Some("https://chat.google.com/api/get_custom_emoji_image?custom_emoji_read_token=token-1&sz=s64")
    );
    assert_eq!(shown.reactions[0].custom_uuid.as_deref(), Some("emoji-1"));
  }

  #[test]
  fn a_custom_emoji_without_an_image_still_shows_its_shortcode() {
    let mut wire = wire_message();
    wire.text_body = Some("\u{FFFD} ship it".into());
    wire.annotations = vec![proto::Annotation {
      r#type: Some(proto::AnnotationType::CustomEmoji as i32),
      start_index: Some(0),
      length: Some(1),
      custom_emoji_metadata: Some(proto::CustomEmojiMetadata {
        custom_emoji: Some(proto::CustomEmoji {
          shortcode: Some(":launch-party:".into()),
          ..Default::default()
        }),
      }),
      ..Default::default()
    }];
    let shown = message(&wire, &Users::default()).expect("the message");
    assert_eq!(shown.text, ":launch-party: ship it");
    assert_eq!(custom_emoji(&shown), [(0..":launch-party:".len(), "", ":launch-party:")]);
  }

  #[test]
  fn a_span_after_a_custom_emoji_keeps_its_place() {
    let mut wire = wire_message();
    wire.text_body = Some("\u{FFFD}go".into());
    wire.annotations = vec![
      proto::Annotation {
        r#type: Some(proto::AnnotationType::CustomEmoji as i32),
        start_index: Some(0),
        length: Some(1),
        custom_emoji_metadata: Some(proto::CustomEmojiMetadata {
          custom_emoji: Some(proto::CustomEmoji {
            shortcode: Some(":launch-party:".into()),
            read_token: Some("token-1".into()),
            ..Default::default()
          }),
        }),
        ..Default::default()
      },
      proto::Annotation {
        r#type: Some(proto::AnnotationType::FormatData as i32),
        start_index: Some(1),
        length: Some(2),
        format_metadata: Some(proto::FormatMetadata {
          format_type: Some(proto::format_metadata::FormatType::Bold as i32),
          ..Default::default()
        }),
        ..Default::default()
      },
    ];
    let shown = message(&wire, &Users::default()).expect("the message");
    assert_eq!(shown.text, ":launch-party:go");
    assert_eq!(
      shown
        .spans
        .iter()
        .find(|span| span.kind == SpanKind::Bold)
        .map(|span| span.range.clone()),
      Some(":launch-party:".len()..shown.text.len())
    );
  }

  #[test]
  fn a_custom_emoji_over_another_or_past_the_text_is_left_out() {
    let emoji = |start: i32, length: i32| proto::Annotation {
      r#type: Some(proto::AnnotationType::CustomEmoji as i32),
      start_index: Some(start),
      length: Some(length),
      custom_emoji_metadata: Some(proto::CustomEmojiMetadata {
        custom_emoji: Some(proto::CustomEmoji {
          shortcode: Some(":ship:".into()),
          ..Default::default()
        }),
      }),
      ..Default::default()
    };
    let bold = proto::Annotation {
      r#type: Some(proto::AnnotationType::FormatData as i32),
      start_index: Some(4),
      length: Some(2),
      format_metadata: Some(proto::FormatMetadata {
        format_type: Some(proto::format_metadata::FormatType::Bold as i32),
        ..Default::default()
      }),
      ..Default::default()
    };
    let mut wire = wire_message();
    wire.text_body = Some("\u{FFFD}é\u{FFFD} go".into());
    wire.annotations = vec![
      bold,
      emoji(2, 1),
      emoji(0, 1),
      emoji(0, 1),
      emoji(0, 2),
      emoji(5, 9),
      emoji(9, 1),
      emoji(-1, 1),
    ];
    let shown = message(&wire, &Users::default()).expect("the message");
    assert_eq!(shown.text, ":ship:é:ship: go");
    assert_eq!(custom_emoji(&shown), [(0..6, "", ":ship:"), (8..14, "", ":ship:")]);
    let last = shown.spans.last().expect("the bold");
    assert_eq!((last.range.clone(), &last.kind), (15..17, &SpanKind::Bold));
  }

  #[test]
  fn a_bare_address_becomes_a_link_unless_marked_or_in_code() {
    let text = "see https://example.com/a, `https://example.org` and https://example.net.";
    let code = text.find('`').expect("code");
    let marked = text.find("https://example.net").expect("marked");
    let held = vec![
      Span {
        range: code..code + 21,
        kind: SpanKind::Code,
      },
      Span {
        range: marked..marked + 19,
        kind: SpanKind::Link("https://example.net/".into()),
      },
    ];
    let links: Vec<(&str, String)> = with_links(text, held)
      .into_iter()
      .filter_map(|span| match span.kind {
        SpanKind::Link(url) => Some((&text[span.range], url)),
        _ => None,
      })
      .collect();
    assert_eq!(
      links,
      [
        ("https://example.com/a", "https://example.com/a".to_string()),
        ("https://example.net", "https://example.net/".to_string()),
      ]
    );
  }

  /// What a format annotation says: its format type, then its UTF-16 start and length.
  fn shape(annotation: &proto::Annotation) -> (i32, i32, i32) {
    assert_eq!(annotation.r#type, Some(proto::AnnotationType::FormatData as i32));
    let format = annotation.format_metadata.as_ref().and_then(|format| format.format_type);
    (
      format.unwrap_or_default(),
      annotation.start_index.unwrap_or(-1),
      annotation.length.unwrap_or(-1),
    )
  }

  #[test]
  fn typed_formatting_reads_back_as_it_was_sent() {
    let typed = parse("*bold* _it_ ~gone~ `code` café 😀 *x*\n- one\n- two\n```\nblock\n```", &[]);
    assert_eq!(typed.spans.len(), 8);
    let wire = format_annotations(&typed.text, &typed.spans);
    let (read, attachments) = annotations(&typed.text, &wire);
    assert_eq!(read, typed.spans);
    assert_eq!(attachments, Vec::new());
  }

  #[test]
  fn format_annotations_count_in_utf16_units() {
    use proto::format_metadata::FormatType as Format;
    // The emoji is four bytes and two UTF-16 units.
    let wire = format_annotations("😀 hi", &[Span { range: 5..7, kind: SpanKind::Bold }]);
    assert_eq!(wire.iter().map(shape).collect::<Vec<_>>(), [(Format::Bold as i32, 3, 2)]);
  }

  #[test]
  fn a_link_goes_out_as_a_url_annotation_over_its_label() {
    let text = "😀 é read the docs";
    let start = text.find("the docs").expect("label");
    let link = Span {
      range: start..text.len(),
      kind: SpanKind::Link("https://example.com/docs".into()),
    };
    let wire = format_annotations(text, std::slice::from_ref(&link));
    let [annotation] = wire.as_slice() else {
      panic!("one annotation: {wire:?}");
    };
    assert_eq!(annotation.r#type, Some(proto::AnnotationType::Url as i32));
    // The emoji is two UTF-16 units: "😀 é read " is 10.
    assert_eq!((annotation.start_index, annotation.length), (Some(10), Some(8)));
    let meta = annotation.url_metadata.as_ref().expect("url metadata");
    assert_eq!(meta.url_source, Some(proto::url_metadata::UrlSource::RichText as i32));
    let (spans, attachments) = annotations(text, &wire);
    assert_eq!(spans, [link]);
    assert_eq!(attachments, []);
  }

  #[test]
  fn each_kind_of_formatting_has_its_format_and_the_rest_has_none() {
    use proto::format_metadata::FormatType as Format;
    let text = "abc";
    let sent = |kind: SpanKind| format_annotations(text, &[Span { range: 0..3, kind }]);
    for (kind, format) in [
      (SpanKind::Bold, Format::Bold),
      (SpanKind::Italic, Format::Italic),
      (SpanKind::Strike, Format::Strike),
      (SpanKind::Underline, Format::Underline),
      (SpanKind::Code, Format::Monospace),
      (SpanKind::CodeBlock, Format::MonospaceBlock),
    ] {
      assert_eq!(
        sent(kind.clone()).iter().map(shape).collect::<Vec<_>>(),
        [(format as i32, 0, 3)],
        "{kind:?}"
      );
    }
    for kind in [SpanKind::Mention("riley".into()), SpanKind::MentionAll] {
      assert_eq!(sent(kind), Vec::new());
    }
    let empty = Span { range: 1..1, kind: SpanKind::Bold };
    let outside = Span { range: 2..9, kind: SpanKind::Bold };
    assert_eq!(format_annotations(text, &[empty, outside]), Vec::new());
  }

  #[test]
  fn items_on_neighboring_lines_share_a_list() {
    use proto::format_metadata::FormatType as Format;
    let item = |range| Span { range, kind: SpanKind::ListItem };
    let wire = format_annotations("a\nb\n\nc", &[item(0..1), item(2..3), item(5..6)]);
    let (list, line) = (Format::BulletedList as i32, Format::BulletedListItem as i32);
    assert_eq!(
      wire.iter().map(shape).collect::<Vec<_>>(),
      [(list, 0, 3), (list, 5, 1), (line, 0, 1), (line, 2, 1), (line, 5, 1)]
    );
  }

  #[test]
  fn a_code_block_goes_with_the_line_break_that_ends_it() {
    use proto::format_metadata::FormatType as Format;
    let block = |range| Span { range, kind: SpanKind::CodeBlock };
    let sent = |text: &str, span: Span| {
      let wire = format_annotations(text, std::slice::from_ref(&span));
      // Read back, the block is the code again.
      assert_eq!(annotations(text, &wire).0, [span]);
      wire.iter().map(shape).collect::<Vec<_>>()
    };
    let format = Format::MonospaceBlock as i32;
    assert_eq!(sent("see\nlet a = 1;\nafter", block(4..14)), [(format, 4, 11)]);
    assert_eq!(sent("see\nlet a = 1;", block(4..14)), [(format, 4, 10)]);
    assert_eq!(sent("a x b", block(2..3)), [(format, 2, 1)]);
  }

  #[test]
  fn a_pending_message_shows_mentions_formatting_and_links() {
    let text = "*hi* @Riley Brooks, see https://example.com/a";
    let start = text.find('@').expect("mention");
    let mention = Chip {
      range: start..start + 13,
      kind: ChipKind::Mention { user_id: "riley".into(), bot: false },
    };
    let typed = parse(text, &[mention]);
    let shown: Vec<(&str, SpanKind)> = pending_spans(&typed)
      .into_iter()
      .map(|span| (&typed.text[span.range], span.kind))
      .collect();
    assert_eq!(
      shown,
      [
        ("hi", SpanKind::Bold),
        ("@Riley Brooks", SpanKind::Mention("riley".into())),
        ("https://example.com/a", SpanKind::Link("https://example.com/a".into())),
      ]
    );
    let command = Chip {
      range: 0..7,
      kind: ChipKind::Command {
        bot_id: "build-bot".into(),
        command_id: 2,
        name: "/deploy".into(),
      },
    };
    let typed = parse("/deploy *now*", &[command]);
    let kinds: Vec<SpanKind> = pending_spans(&typed).into_iter().map(|span| span.kind).collect();
    assert_eq!(kinds, [SpanKind::Bold]);
  }
}
