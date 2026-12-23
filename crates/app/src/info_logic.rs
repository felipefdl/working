//! What a conversation's title menu offers and what its info panel sends, as plain code: the members a filter keeps,
//! the people entries of the menu for a kind of conversation and what `GroupInfo` allows, and the commands a Save
//! sends.

use gchat_core::{Command, GroupId, GroupInfo, GroupKind, Member, MemberRole};

/// An entry of the title menu that opens the info panel or the New chat picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
  ViewMembers,
  ManageMembers,
  AddPeople,
  SpaceDetails,
  NameChat,
  StartChat,
}

impl Entry {
  pub fn label(self) -> &'static str {
    match self {
      Self::ViewMembers => tr!("details.view_members"),
      Self::ManageMembers => tr!("details.manage_members"),
      Self::AddPeople => tr!("details.add_people"),
      Self::SpaceDetails => tr!("details.space_details"),
      Self::NameChat => tr!("details.name_chat"),
      Self::StartChat => tr!("details.new_chat"),
    }
  }
}

/// The people entries of the title menu, in Google Chat's order. Those that depend on what the user may do are absent
/// while `info` is not known: a space's members entry (View or Manage), Add people, and Name this chat.
pub fn people_entries(kind: GroupKind, info: Option<&GroupInfo>) -> Vec<Entry> {
  let mut entries = Vec::new();
  match kind {
    GroupKind::Dm => entries.extend([Entry::ViewMembers, Entry::StartChat]),
    GroupKind::GroupDm => {
      entries.push(Entry::ViewMembers);
      if info.is_some_and(|info| info.can_add) {
        entries.push(Entry::AddPeople);
      }
      if info.is_some_and(|info| info.can_edit) {
        entries.push(Entry::NameChat);
      }
    },
    GroupKind::Space => {
      if let Some(info) = info {
        entries.push(if info.can_manage {
          Entry::ManageMembers
        } else {
          Entry::ViewMembers
        });
        if info.can_add {
          entries.push(Entry::AddPeople);
        }
      }
      entries.push(Entry::SpaceDetails);
    },
    GroupKind::App => {},
  }
  entries
}

/// Whether the history entry shows and what it does: `Some(true)` turns history on, `Some(false)` off. Absent unless
/// the user may change it and whether it is on is known.
pub fn history_switch(info: Option<&GroupInfo>) -> Option<bool> {
  let info = info.filter(|info| info.can_set_history)?;
  info.history.map(|on| !on)
}

/// The members whose name or email holds `query`, whatever the case, in the order given. All of them for an empty
/// query.
pub fn filter_members<'a>(members: &'a [Member], query: &str) -> Vec<&'a Member> {
  let query = query.trim().to_lowercase();
  members
    .iter()
    .filter(|member| {
      query.is_empty()
        || member.user.name.to_lowercase().contains(&query)
        || member.user.email.to_lowercase().contains(&query)
    })
    .collect()
}

/// The line over the members: `1 member`, `14 members`.
pub fn member_count(count: usize) -> String {
  trn!("details.member_count", count)
}

pub fn role_label(role: MemberRole) -> &'static str {
  match role {
    MemberRole::Owner => tr!("details.owner"),
    MemberRole::Manager => tr!("details.manager"),
    MemberRole::Member => tr!("details.member"),
  }
}

/// The name a Save gives: the typed one, trimmed, when it is not empty and not the name the conversation has.
pub fn new_name(current: &str, typed: &str) -> Option<String> {
  let name = typed.trim();
  (!name.is_empty() && name != current.trim()).then(|| name.to_string())
}

/// What the Details tab's Save changes: the name (`Command::Rename`) and the description and guidelines
/// (`Command::SetDetails`), each only when it differs from what the conversation has.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DetailsSave {
  pub name: Option<String>,
  /// The description and the guidelines, trimmed.
  pub details: Option<(String, String)>,
}

impl DetailsSave {
  pub const fn is_empty(&self) -> bool {
    self.name.is_none() && self.details.is_none()
  }

  /// The commands for `group`: the rename first, then the details.
  pub fn commands(self, group: &GroupId) -> Vec<Command> {
    let rename = self.name.map(|name| Command::Rename { group: group.clone(), name });
    let details = self.details.map(|(description, guidelines)| Command::SetDetails {
      group: group.clone(),
      description,
      guidelines,
    });
    rename.into_iter().chain(details).collect()
  }
}

/// What the Details tab's Save sends for what was typed, against the conversation's `name` and `info`.
pub fn details_save(
  (name, info): (&str, &GroupInfo),
  (typed_name, description, guidelines): (&str, &str, &str),
) -> DetailsSave {
  let (description, guidelines) = (description.trim(), guidelines.trim());
  let changed = description != info.description.trim() || guidelines != info.guidelines.trim();
  DetailsSave {
    name: new_name(name, typed_name),
    details: changed.then(|| (description.to_string(), guidelines.to_string())),
  }
}

#[cfg(test)]
mod tests {
  use gchat_core::{GroupInfo, GroupKind, Member, MemberRole, User};

  use super::{
    DetailsSave, Entry, details_save, filter_members, history_switch, member_count, new_name, people_entries,
  };

  fn info() -> GroupInfo {
    GroupInfo {
      members: Vec::new(),
      description: "Launch planning".into(),
      guidelines: String::new(),
      history: Some(true),
      can_add: false,
      can_manage: false,
      can_edit: false,
      can_set_history: false,
    }
  }

  fn member(name: &str, email: &str) -> Member {
    Member {
      user: User {
        id: email.into(),
        name: name.into(),
        email: email.into(),
        ..User::default()
      },
      role: MemberRole::Member,
    }
  }

  #[test]
  fn a_space_offers_manage_only_to_who_may_manage() {
    assert_eq!(people_entries(GroupKind::Space, None), [Entry::SpaceDetails]);
    assert_eq!(
      people_entries(GroupKind::Space, Some(&info())),
      [Entry::ViewMembers, Entry::SpaceDetails]
    );
    let managing = GroupInfo {
      can_manage: true,
      can_add: true,
      ..info()
    };
    assert_eq!(
      people_entries(GroupKind::Space, Some(&managing)),
      [Entry::ManageMembers, Entry::AddPeople, Entry::SpaceDetails]
    );
  }

  #[test]
  fn chats_offer_their_own_entries() {
    assert_eq!(people_entries(GroupKind::Dm, None), [Entry::ViewMembers, Entry::StartChat]);
    assert_eq!(people_entries(GroupKind::GroupDm, None), [Entry::ViewMembers]);
    let editing = GroupInfo { can_add: true, can_edit: true, ..info() };
    assert_eq!(
      people_entries(GroupKind::GroupDm, Some(&editing)),
      [Entry::ViewMembers, Entry::AddPeople, Entry::NameChat]
    );
    assert_eq!(people_entries(GroupKind::App, Some(&editing)), []);
  }

  #[test]
  fn history_shows_only_when_it_can_change_and_is_known() {
    assert_eq!(history_switch(None), None);
    assert_eq!(history_switch(Some(&info())), None);
    let settable = GroupInfo { can_set_history: true, ..info() };
    assert_eq!(history_switch(Some(&settable)), Some(false));
    let off = GroupInfo { history: Some(false), ..settable.clone() };
    assert_eq!(history_switch(Some(&off)), Some(true));
    let unknown = GroupInfo { history: None, ..settable };
    assert_eq!(history_switch(Some(&unknown)), None);
  }

  #[test]
  fn filters_by_name_or_email_keeping_the_order() {
    let members = [
      member("Jordan Park", "jpark@example.com"),
      member("Riley Brooks", "rbrooks@example.com"),
    ];
    let names = |query| {
      filter_members(&members, query)
        .iter()
        .map(|member| member.user.name.as_str())
        .collect::<Vec<_>>()
    };
    assert_eq!(names(""), ["Jordan Park", "Riley Brooks"]);
    assert_eq!(names(" park "), ["Jordan Park"]);
    assert_eq!(names("RBROOKS@"), ["Riley Brooks"]);
    assert_eq!(names("example"), ["Jordan Park", "Riley Brooks"]);
    assert_eq!(names("taylor"), Vec::<&str>::new());
  }

  #[test]
  fn counts_members() {
    assert_eq!(member_count(1), "1 member");
    assert_eq!(member_count(14), "14 members");
  }

  #[test]
  fn renames_only_to_a_new_name() {
    assert_eq!(new_name("Launch", "  "), None);
    assert_eq!(new_name("Launch", " Launch "), None);
    assert_eq!(new_name("Launch", " Launch team "), Some("Launch team".into()));
  }

  #[test]
  fn details_save_sends_what_changed() {
    let held = info();
    assert!(details_save(("Launch", &held), ("Launch", "Launch planning ", "")).is_empty());
    assert_eq!(
      details_save(("Launch", &held), ("Launch", "Launch planning", " Be kind ")),
      DetailsSave {
        name: None,
        details: Some(("Launch planning".into(), "Be kind".into())),
      }
    );
    assert_eq!(
      details_save(("Launch", &held), ("Launch team", "Launch planning", "")),
      DetailsSave {
        name: Some("Launch team".into()),
        details: None,
      }
    );
  }
}
