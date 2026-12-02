//! What the title menu shows about each demo conversation (members and their roles, a space's description and
//! guidelines, history) and the writes that change it. Every command about it answers one `Event::Info` with the
//! truth after it, and a refused write sends `Event::Error` first, as the engine does.

use std::collections::HashMap;
use std::sync::Arc;

use super::Demo;
use super::data::ME;
use crate::model::{Event, GroupId, GroupInfo, GroupKind, Member, MemberRole, sort_members};

/// What `Event::Info` says about a conversation the demo no longer has.
const GONE: &str = "This conversation is no longer there.";

/// One conversation's settings beyond its `Group`.
pub struct Settings {
  /// Owners and managers of a space, by user id, the demo user included; everyone else is a member.
  roles: HashMap<String, MemberRole>,
  description: String,
  guidelines: String,
  history: Option<bool>,
}

impl Settings {
  fn new(roles: &[(&str, MemberRole)], description: &str, guidelines: &str, history: Option<bool>) -> Self {
    Self {
      roles: roles.iter().map(|(id, role)| ((*id).to_string(), *role)).collect(),
      description: description.into(),
      guidelines: guidelines.into(),
      history,
    }
  }
}

/// A new space's settings: the demo user owns it, history on.
pub(super) fn owned() -> Settings {
  Settings::new(&[(ME, MemberRole::Owner)], "", "", Some(true))
}

/// How a conversation starts: the made-up roles and details of the demo's spaces, history on in chats with people.
fn seed(id: &GroupId, kind: GroupKind) -> Settings {
  match id {
    GroupId::Space(space) if space == "demo-launch" => Settings::new(
      &[("demo-diego", MemberRole::Owner), ("demo-jordan", MemberRole::Manager)],
      "Everything for next Tuesday's launch: the plan, the docs, and the pricing page.",
      "Post each blocker in a thread of its own. Decisions go in the launch doc.",
      Some(true),
    ),
    GroupId::Space(space) if space == "demo-release" => Settings::new(
      &[("demo-sam", MemberRole::Owner), (ME, MemberRole::Manager)],
      "Release dates, branch cuts, and what ships in each version.",
      "Anything not merged by noon on cut day waits for the next release.",
      Some(true),
    ),
    GroupId::Space(space) if space == "demo-coffee" => Settings::new(
      &[(ME, MemberRole::Owner), ("demo-mei", MemberRole::Manager)],
      "Pair up for a coffee with someone new every week.",
      "",
      Some(false),
    ),
    GroupId::Space(space) if space == "demo-weekly" => Settings::new(
      &[("demo-diego", MemberRole::Owner)],
      "Notes and agenda for the weekly sync.",
      "",
      Some(true),
    ),
    GroupId::Dm(dm) if dm == "demo-priya-dm" => Settings::new(&[], "", "", Some(false)),
    _ if kind == GroupKind::App => Settings::new(&[], "", "", None),
    _ => Settings::new(&[], "", "", Some(true)),
  }
}

impl Demo {
  fn settings(&mut self, id: &GroupId, kind: GroupKind) -> &mut Settings {
    self.settings.entry(id.clone()).or_insert_with(|| seed(id, kind))
  }

  /// What the conversation is now: its members, the demo user included, and what the user may change.
  fn group_info(&mut self, id: &GroupId) -> Result<GroupInfo, String> {
    let kind = self.groups.get(id).ok_or(GONE)?.kind;
    let settings = self.settings.entry(id.clone()).or_insert_with(|| seed(id, kind));
    let role_of = |user: &str| match kind {
      GroupKind::Space => settings.roles.get(user).copied().unwrap_or(MemberRole::Member),
      _ => MemberRole::Member,
    };
    let mine = role_of(ME);
    let mut members: Vec<Member> = std::iter::once(self.me.clone())
      .chain(
        self
          .members
          .get(id)
          .into_iter()
          .flatten()
          .map(|user| self.users.get(user).cloned().unwrap_or_default()),
      )
      .map(|user| Member { role: role_of(&user.id), user })
      .collect();
    sort_members(&mut members);
    let runs = mine != MemberRole::Member;
    let (can_add, can_manage, can_edit) = match kind {
      GroupKind::Space => (true, runs, runs),
      GroupKind::GroupDm => (true, false, true),
      GroupKind::Dm | GroupKind::App => (false, false, false),
    };
    let space = kind == GroupKind::Space;
    Ok(GroupInfo {
      members,
      description: if space {
        settings.description.clone()
      } else {
        String::new()
      },
      guidelines: if space {
        settings.guidelines.clone()
      } else {
        String::new()
      },
      history: settings.history,
      can_add,
      can_manage,
      can_edit,
      can_set_history: settings.history.is_some() && (!space || runs),
    })
  }

  fn emit_info(&mut self, group: GroupId) {
    let info = self.group_info(&group).map(Arc::new);
    self.emit(Event::Info { group, info });
  }

  /// Answers `Command::LoadInfo`.
  pub(super) fn load_info(&mut self, group: GroupId) {
    self.emit_info(group);
  }

  /// Runs one write with the conversation as it was, then answers `Event::Error` when it was refused and always one
  /// `Event::Info` with the conversation as it is.
  fn write_info(
    &mut self,
    group: GroupId,
    write: impl FnOnce(&mut Self, &GroupId, GroupKind, &GroupInfo) -> Result<(), String>,
  ) {
    let result = self.group_info(&group).and_then(|before| {
      let kind = self.groups.get(&group).ok_or(GONE)?.kind;
      write(self, &group, kind, &before)
    });
    if let Err(text) = result {
      self.emit(Event::Error(text));
    }
    self.emit_info(group);
  }

  pub(super) fn add_members(&mut self, group: GroupId, user_ids: Vec<String>) {
    self.write_info(group, |demo, id, kind, before| {
      if !before.can_add {
        return Err("People can't be added to a direct message.".into());
      }
      if user_ids.is_empty() {
        return Err("Pick at least one person.".into());
      }
      let mut added: Vec<String> = user_ids
        .into_iter()
        .filter(|user| demo.users.contains_key(user) && !before.members.iter().any(|member| member.user.id == *user))
        .collect();
      added.sort();
      added.dedup();
      if added.is_empty() {
        return Err("Everyone you picked is already here.".into());
      }
      demo.members.entry(id.clone()).or_default().extend(added.iter().cloned());
      if kind == GroupKind::GroupDm {
        demo.update_group(id, |group| group.member_ids.extend(added));
      }
      Ok(())
    });
  }

  pub(super) fn remove_member(&mut self, group: GroupId, user_id: &str) {
    self.write_info(group, |demo, id, kind, before| {
      if !before.can_manage {
        return Err("Only the space's owners and managers can remove people.".into());
      }
      if user_id == ME {
        return Err("Leave the conversation to remove yourself.".into());
      }
      let target = role(before, user_id).ok_or("They are no longer in this conversation.")?;
      if target == MemberRole::Owner && role(before, ME) != Some(MemberRole::Owner) {
        return Err("Only an owner can remove an owner.".into());
      }
      if let Some(members) = demo.members.get_mut(id) {
        members.retain(|member| member != user_id);
      }
      demo.settings(id, kind).roles.remove(user_id);
      Ok(())
    });
  }

  pub(super) fn set_role(&mut self, group: GroupId, user_id: &str, new: MemberRole) {
    self.write_info(group, |demo, id, kind, before| {
      if kind != GroupKind::Space {
        return Err("Only a space has roles.".into());
      }
      if !before.can_manage {
        return Err("Only the space's owners and managers can change roles.".into());
      }
      let target = role(before, user_id).ok_or("They are no longer in this conversation.")?;
      let owners = before.members.iter().filter(|member| member.role == MemberRole::Owner).count();
      if (target == MemberRole::Owner || new == MemberRole::Owner) && role(before, ME) != Some(MemberRole::Owner) {
        return Err("Only an owner can make or remove owners.".into());
      }
      if target == MemberRole::Owner && new != MemberRole::Owner && owners == 1 {
        return Err("A space needs at least one owner.".into());
      }
      let roles = &mut demo.settings(id, kind).roles;
      if new == MemberRole::Member {
        roles.remove(user_id);
      } else {
        roles.insert(user_id.to_string(), new);
      }
      Ok(())
    });
  }

  pub(super) fn rename(&mut self, group: GroupId, name: &str) {
    self.write_info(group, |demo, id, kind, before| {
      if matches!(kind, GroupKind::Dm | GroupKind::App) {
        return Err("A direct message has no name to change.".into());
      }
      if !before.can_edit {
        return Err("Only the space's owners and managers can rename it.".into());
      }
      let name = name.trim();
      if name.is_empty() {
        return Err("Type a name.".into());
      }
      demo.update_group(id, |group| group.name = name.to_string());
      Ok(())
    });
  }

  pub(super) fn set_details(&mut self, group: GroupId, description: String, guidelines: String) {
    self.write_info(group, |demo, id, kind, before| {
      if kind != GroupKind::Space {
        return Err("Only a space has a description and guidelines.".into());
      }
      if !before.can_edit {
        return Err("Only the space's owners and managers can change its details.".into());
      }
      let settings = demo.settings(id, kind);
      settings.description = description;
      settings.guidelines = guidelines;
      Ok(())
    });
  }

  pub(super) fn set_history(&mut self, group: GroupId, on: bool) {
    self.write_info(group, |demo, id, kind, before| {
      if before.history.is_none() {
        return Err("This conversation has no history setting.".into());
      }
      if !before.can_set_history {
        return Err("Only the space's owners and managers can turn history on or off.".into());
      }
      demo.settings(id, kind).history = Some(on);
      Ok(())
    });
  }
}

/// The role of a member, `None` when they are not in the conversation.
fn role(info: &GroupInfo, user_id: &str) -> Option<MemberRole> {
  info
    .members
    .iter()
    .find(|member| member.user.id == user_id)
    .map(|member| member.role)
}
