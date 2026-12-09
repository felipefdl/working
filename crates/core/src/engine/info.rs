//! A conversation's members, details, and history (`Command::LoadInfo`), and the six writes that change them. Each
//! write is followed by exactly one `Event::Info` with the conversation as the server has it after the write; a
//! refused or failed write sends `Event::Error` first.
//!
//! The wire, from the web client's own code:
//! - Members and their roles are `list_members` (`Membership::membership_role`), the details, history, and space
//!   permissions `get_group` (`Group::space_details`, `retention_settings`, `space_permissions`, and
//!   `GetGroupResponse::group_scoped_capabilities`, field 2 of which the web client reads as
//!   `canUpdateRoomMembershipRoles`).
//! - Adding is `create_membership`, removing `remove_memberships` (as `Command::Leave`), renaming and the details
//!   `update_group` with the `NAME` or `SPACE_DETAILS` mask.
//! - A role is `update_membership_role` in positional JSON, as the web client sends it: `[[[null, <role>, ["<user
//!   id>"], [["<space id>"]]]]]` and the request header as field 100, the role as `MembershipRole` numbers (3 member,
//!   4 owner, 6 manager).
//! - History is `update_group_retention_settings` in positional JSON: `[<group id>, [<state>], <client id>]`, the
//!   state `RetentionState` (1 on, 2 off) and the id the one the web client gives the system message it posts about
//!   the change.

use std::sync::Arc;

use anyhow::{Result, anyhow};

use super::{Engine, Refused, WEB_REQUEST_HEADER, client_id, refuse};
use crate::convert;
use crate::http::{SignedOut, request_header};
use crate::model::{Event, GroupId, GroupInfo, GroupKind, Member, MemberRole, User, sort_members};
use crate::proto;

/// One of the writes `Event::Info` follows.
pub(crate) enum InfoWrite {
  Add(Vec<String>),
  Remove(String),
  Role(String, MemberRole),
  Rename(String),
  Details { description: String, guidelines: String },
  History(bool),
}

impl InfoWrite {
  /// What `Event::Error` says when the server did not take it.
  const fn failure(&self) -> &'static str {
    match self {
      Self::Add(_) => "The people were not added.",
      Self::Remove(_) => "The member was not removed.",
      Self::Role(..) => "The role was not changed.",
      Self::Rename(_) => "The conversation was not renamed.",
      Self::Details { .. } => "The space details were not saved.",
      Self::History(_) => "History was not changed.",
    }
  }
}

impl Engine {
  /// `Command::LoadInfo`: one `Event::Info`. A read, allowed under `WORKING_READONLY=1`.
  pub(super) fn load_info(self: &Arc<Self>, group: GroupId) {
    let engine = self.clone();
    tokio::spawn(async move { engine.emit_info(group).await });
  }

  /// `Command`'s writes: runs one, then answers the conversation as it is now, after `Event::Error` when it was
  /// refused or failed.
  pub(super) fn write_info(self: &Arc<Self>, group: GroupId, write: InfoWrite) {
    let engine = self.clone();
    tokio::spawn(async move {
      // The error went out as an event already.
      let _ = engine.change_info(&group, &write, true).await;
    });
  }

  /// Runs one write, then reads the conversation again and publishes it (`Event::Info`), so the app shows the truth
  /// after it. With `report`, a refusal or failure also goes out as `Event::Error`, before the `Event::Info`.
  pub(crate) async fn change_info(self: &Arc<Self>, group: &GroupId, write: &InfoWrite, report: bool) -> Result<()> {
    let mut result = if self.readonly {
      Err(refuse("Read-only mode: the conversation was not changed."))
    } else {
      self.apply(group, write).await
    };
    if report && let Err(error) = result {
      self.report_change(Err(error), write.failure());
      result = Err(anyhow!(write.failure()));
    }
    self.emit_info(group.clone()).await;
    result
  }

  async fn emit_info(self: &Arc<Self>, group: GroupId) {
    let info = match self.group_info(&group).await {
      Ok(info) => Ok(Arc::new(info)),
      Err(error) => {
        if let Some(signed_out) = error.downcast_ref::<SignedOut>() {
          self.emit(Event::SignedOut(signed_out.0.clone()));
        }
        tracing::warn!("Conversation details were not read: {error:#}");
        Err(error.downcast_ref::<Refused>().map_or_else(
          || "The conversation's details could not be read.".to_string(),
          |refused| refused.0.clone(),
        ))
      },
    };
    self.emit(Event::Info { group, info });
  }

  /// The members, details, and rights of a conversation, read from the server.
  pub(crate) async fn group_info(self: &Arc<Self>, group: &GroupId) -> Result<GroupInfo> {
    use proto::get_group_request::FetchOptions;
    let kind = self
      .group(group)
      .ok_or_else(|| refuse("This conversation is no longer there."))?
      .kind;
    // The options the web client asks with; the rights (field 12) come with them.
    let request = proto::GetGroupRequest {
      request_header: Some(request_header()),
      group_id: Some(convert::proto_group_id(group)),
      fetch_options: [
        FetchOptions::Members,
        FetchOptions::Invitees,
        FetchOptions::IncludeSnippet,
        FetchOptions::IncludeDynamicGroupName,
        FetchOptions::IncludeAccountUserCapabilities,
      ]
      .map(|option| option as i32)
      .to_vec(),
      ..Default::default()
    };
    let (joined, answer) = tokio::join!(
      self.joined(group),
      self.http.api::<_, proto::GetGroupResponse>("get_group", &request)
    );
    let me = self.me().unwrap_or_else(|| User { id: self.me_id(), ..User::default() });
    Ok(info_from(kind, matches!(group, GroupId::Space(_)), &me, joined?, &answer?))
  }

  async fn apply(self: &Arc<Self>, group: &GroupId, write: &InfoWrite) -> Result<()> {
    let held = self
      .group(group)
      .ok_or_else(|| refuse("This conversation is no longer there."))?;
    let space_id = match group {
      GroupId::Space(id) => Some(id.clone()),
      GroupId::Dm(_) => None,
    };
    match write {
      InfoWrite::Add(user_ids) => {
        if !matches!(held.kind, GroupKind::Space | GroupKind::GroupDm) || space_id.is_none() {
          return Err(refuse("People can't be added to this conversation."));
        }
        let me = self.me_id();
        let member_ids: Vec<proto::MemberId> =
          user_ids.iter().filter(|id| **id != me).map(|id| member_id(id)).collect();
        if member_ids.is_empty() {
          return Err(refuse("Pick at least one person."));
        }
        let request = proto::CreateMembershipRequest {
          request_header: Some(request_header()),
          member_ids,
          group_id: Some(convert::proto_group_id(group)),
          ..Default::default()
        };
        self
          .http
          .api::<_, proto::CreateMembershipResponse>("create_membership", &request)
          .await?;
      },
      InfoWrite::Remove(user_id) => {
        if held.kind != GroupKind::Space {
          return Err(refuse("Only a space's members can be removed."));
        }
        if *user_id == self.me_id() {
          return Err(refuse("Leave the conversation to remove yourself."));
        }
        let request = proto::RemoveMembershipsRequest {
          request_header: Some(request_header()),
          member_ids: vec![member_id(user_id)],
          group_id: Some(convert::proto_group_id(group)),
          membership_state: None,
        };
        self
          .http
          .api::<_, proto::RemoveMembershipsResponse>("remove_memberships", &request)
          .await?;
      },
      InfoWrite::Role(user_id, role) => {
        let GroupId::Space(space) = group else {
          return Err(refuse("Only a space has roles."));
        };
        if held.kind != GroupKind::Space {
          return Err(refuse("Only a space has roles."));
        }
        let request = role_request(space, user_id, *role)?;
        self.http.api_json("update_membership_role", &request).await?;
      },
      InfoWrite::Rename(name) => {
        let name = name.trim();
        let Some(space_id) = space_id.filter(|_| matches!(held.kind, GroupKind::Space | GroupKind::GroupDm)) else {
          return Err(refuse("This conversation has no name to change."));
        };
        if name.is_empty() {
          return Err(refuse("Type a name."));
        }
        self
          .update_space(space_id, proto::update_group_request::UpdateMask::Name, |request| {
            request.name = Some(name.to_string());
          })
          .await?;
        self.update_group(group, |group| group.name = name.to_string());
      },
      InfoWrite::Details { description, guidelines } => {
        let Some(space_id) = space_id.filter(|_| held.kind == GroupKind::Space) else {
          return Err(refuse("Only a space has a description and guidelines."));
        };
        self
          .update_space(space_id, proto::update_group_request::UpdateMask::SpaceDetails, |request| {
            request.space_details = Some(proto::SpaceDetails {
              description: Some(description.clone()),
              guidelines: Some(guidelines.clone()),
            });
          })
          .await?;
      },
      InfoWrite::History(on) => {
        if held.kind == GroupKind::App {
          return Err(refuse("This conversation has no history setting."));
        }
        let request = history_request(group, *on, &client_id())?;
        self.http.api_json("update_group_retention_settings", &request).await?;
      },
    }
    Ok(())
  }

  async fn update_space(
    &self,
    space_id: String,
    mask: proto::update_group_request::UpdateMask,
    fill: impl FnOnce(&mut proto::UpdateGroupRequest),
  ) -> Result<()> {
    let mut request = proto::UpdateGroupRequest {
      request_header: Some(request_header()),
      space_id: Some(proto::SpaceId { space_id: Some(space_id) }),
      update_masks: vec![mask as i32],
      ..Default::default()
    };
    fill(&mut request);
    self.http.api::<_, proto::UpdateGroupResponse>("update_group", &request).await?;
    Ok(())
  }
}

fn member_id(user_id: &str) -> proto::MemberId {
  proto::MemberId {
    user_id: Some(proto::UserId {
      id: Some(user_id.to_string()),
      ..Default::default()
    }),
    ..Default::default()
  }
}

/// `update_membership_role` in the web app's JSON: one change of one person's role in a space, and the request header
/// as field 100.
fn role_request(space: &str, user_id: &str, role: MemberRole) -> Result<serde_json::Value> {
  let role = match role {
    MemberRole::Owner => proto::MembershipRole::RoleOwner,
    MemberRole::Manager => proto::MembershipRole::RoleManager,
    MemberRole::Member => proto::MembershipRole::RoleMember,
  } as i32;
  let mut request = vec![serde_json::Value::Null; 100];
  request[0] = serde_json::json!([[null, role, [user_id], [[space]]]]);
  request[99] = serde_json::from_str(WEB_REQUEST_HEADER)?;
  Ok(serde_json::Value::Array(request))
}

/// `update_group_retention_settings` in the web app's JSON: the conversation, its new state, the client id, and the
/// request header as field 100.
fn history_request(group: &GroupId, on: bool, id: &str) -> Result<serde_json::Value> {
  use proto::retention_settings::RetentionState;
  let group = match group {
    GroupId::Space(id) => serde_json::json!([[id]]),
    GroupId::Dm(id) => serde_json::json!([null, null, [id]]),
  };
  let state = if on {
    RetentionState::Permanent
  } else {
    RetentionState::EphemeralOneDay
  } as i32;
  let mut request = vec![serde_json::Value::Null; 100];
  request[0] = group;
  request[1] = serde_json::json!([state]);
  request[2] = serde_json::json!(id);
  request[99] = serde_json::from_str(WEB_REQUEST_HEADER)?;
  Ok(serde_json::Value::Array(request))
}

/// What `list_members` and `get_group` say about a conversation, as `GroupInfo`. `space_id` is false for a
/// conversation with a DM id (a direct message, or an older group chat), which `update_group` cannot address.
fn info_from(
  kind: GroupKind,
  space_id: bool,
  me: &User,
  joined: Vec<(User, i32)>,
  answer: &proto::GetGroupResponse,
) -> GroupInfo {
  let role = |raw: i32| match (kind, proto::MembershipRole::try_from(raw)) {
    (GroupKind::Space, Ok(proto::MembershipRole::RoleOwner)) => MemberRole::Owner,
    (GroupKind::Space, Ok(proto::MembershipRole::RoleManager)) => MemberRole::Manager,
    _ => MemberRole::Member,
  };
  let mut members: Vec<Member> = joined.into_iter().map(|(user, raw)| Member { role: role(raw), user }).collect();
  if !me.id.is_empty() && !members.iter().any(|member| member.user.id == me.id) {
    members.push(Member {
      user: me.clone(),
      role: MemberRole::Member,
    });
  }
  sort_members(&mut members);
  let mine = members
    .iter()
    .find(|member| member.user.id == me.id)
    .map_or(MemberRole::Member, |member| member.role);
  let group = answer.group.as_ref();
  let history = group
    .and_then(|group| group.retention_settings.as_ref())
    .and_then(|settings| settings.state)
    .and_then(|state| match proto::retention_settings::RetentionState::try_from(state) {
      Ok(proto::retention_settings::RetentionState::Permanent) => Some(true),
      Ok(proto::retention_settings::RetentionState::EphemeralOneDay) => Some(false),
      _ => None,
    })
    .filter(|_| kind != GroupKind::App);
  let details = group.and_then(|group| group.space_details.as_ref());
  let runs = mine != MemberRole::Member;
  // A space's permission setting for one action; a space without the setting leaves it to every member.
  let allowed = |action: proto::SpacePermissionType| {
    let setting = group
      .and_then(|group| group.space_permissions.as_ref())
      .into_iter()
      .flat_map(|permissions| &permissions.space_permission)
      .find(|permission| permission.space_permission_type == Some(action as i32))
      .and_then(|permission| permission.role_permission.as_ref());
    if runs {
      setting.and_then(|setting| setting.owners_allowed).unwrap_or(true)
    } else {
      setting.and_then(|setting| setting.members_allowed).unwrap_or(true)
    }
  };
  let can_update_roles = answer
    .group_scoped_capabilities
    .as_ref()
    .and_then(|capabilities| capabilities.can_update_room_membership_roles);
  let (can_add, can_manage, can_edit, can_set_history) = match kind {
    GroupKind::Space => (
      allowed(proto::SpacePermissionType::ManageMembers),
      can_update_roles.unwrap_or(runs),
      allowed(proto::SpacePermissionType::EditSpaceProfile),
      history.is_some() && allowed(proto::SpacePermissionType::ToggleHistory),
    ),
    GroupKind::GroupDm => (space_id, false, space_id, history.is_some()),
    GroupKind::Dm => (false, false, false, history.is_some()),
    GroupKind::App => (false, false, false, false),
  };
  let space = kind == GroupKind::Space;
  let text = |value: Option<&String>| {
    if space {
      value.cloned().unwrap_or_default()
    } else {
      String::new()
    }
  };
  GroupInfo {
    members,
    description: text(details.and_then(|details| details.description.as_ref())),
    guidelines: text(details.and_then(|details| details.guidelines.as_ref())),
    history,
    can_add,
    can_manage,
    can_edit,
    can_set_history,
  }
}

#[cfg(test)]
mod tests {
  use super::{history_request, info_from, role_request};
  use crate::model::{GroupId, GroupKind, MemberRole, User};
  use crate::proto;

  fn person(id: &str, name: &str) -> User {
    User {
      id: id.into(),
      name: name.into(),
      ..User::default()
    }
  }

  fn answer(history: i32, permissions: Vec<proto::SpacePermission>) -> proto::GetGroupResponse {
    proto::GetGroupResponse {
      group: Some(proto::Group {
        retention_settings: Some(proto::RetentionSettings {
          state: Some(history),
          expiry_timestamp: None,
        }),
        space_details: Some(proto::SpaceDetails {
          description: Some("Launch plans.".into()),
          guidelines: Some("Be kind.".into()),
        }),
        space_permissions: Some(proto::SpacePermissions { space_permission: permissions }),
        ..Default::default()
      }),
      ..Default::default()
    }
  }

  #[test]
  fn members_come_owners_then_managers_then_members_with_the_user_included() {
    let me = person("me", "Avery Morgan");
    let joined = vec![
      (person("r", "Riley Brooks"), proto::MembershipRole::RoleMember as i32),
      (person("j", "Jordan Park"), proto::MembershipRole::RoleManager as i32),
      (person("s", "Sam Okafor"), proto::MembershipRole::RoleOwner as i32),
      (person("a", "alex Kim"), proto::MembershipRole::RoleMember as i32),
    ];
    let info = info_from(GroupKind::Space, true, &me, joined, &answer(1, Vec::new()));
    let order: Vec<(&str, MemberRole)> = info
      .members
      .iter()
      .map(|member| (member.user.name.as_str(), member.role))
      .collect();
    assert_eq!(
      order,
      [
        ("Sam Okafor", MemberRole::Owner),
        ("Jordan Park", MemberRole::Manager),
        ("alex Kim", MemberRole::Member),
        ("Avery Morgan", MemberRole::Member),
        ("Riley Brooks", MemberRole::Member),
      ]
    );
    assert_eq!(info.history, Some(true));
    assert_eq!(info.description, "Launch plans.");
    assert!(info.can_add && !info.can_manage && info.can_edit);
  }

  #[test]
  fn a_space_permission_for_managers_only_keeps_members_out() {
    let managers_only = |action: proto::SpacePermissionType| proto::SpacePermission {
      space_permission_type: Some(action as i32),
      role_permission: Some(proto::RolePermission {
        owners_allowed: Some(true),
        members_allowed: Some(false),
        invitees_allowed: None,
      }),
    };
    let permissions = vec![
      managers_only(proto::SpacePermissionType::ToggleHistory),
      managers_only(proto::SpacePermissionType::EditSpaceProfile),
    ];
    let me = person("me", "Avery Morgan");
    let member = info_from(
      GroupKind::Space,
      true,
      &me,
      vec![(me.clone(), proto::MembershipRole::RoleMember as i32)],
      &answer(2, permissions.clone()),
    );
    assert_eq!(member.history, Some(false));
    assert!(!member.can_set_history && !member.can_edit && member.can_add);
    let manager = info_from(
      GroupKind::Space,
      true,
      &me,
      vec![(me.clone(), proto::MembershipRole::RoleManager as i32)],
      &answer(2, permissions),
    );
    assert!(manager.can_set_history && manager.can_edit && manager.can_manage);
  }

  #[test]
  fn outside_spaces_nobody_has_a_role_and_a_dm_has_no_details() {
    let me = person("me", "Avery Morgan");
    let joined = vec![(person("j", "Jordan Park"), proto::MembershipRole::RoleOwner as i32)];
    let info = info_from(GroupKind::Dm, false, &me, joined, &answer(1, Vec::new()));
    assert!(info.members.iter().all(|member| member.role == MemberRole::Member));
    assert_eq!(info.members.len(), 2);
    assert_eq!(info.description, "");
    assert!(!info.can_add && !info.can_edit && info.can_set_history);
  }

  #[test]
  fn role_and_history_requests_match_the_web_client() {
    let role = role_request("AAAA1", "42", MemberRole::Manager).expect("the header parses");
    assert_eq!(role[0], serde_json::json!([[null, 6, ["42"], [["AAAA1"]]]]));
    assert!(role[99].is_array());
    let history = history_request(&GroupId::Dm("DM1".into()), false, "c1").expect("the header parses");
    assert_eq!(history[0], serde_json::json!([null, null, ["DM1"]]));
    assert_eq!(history[1], serde_json::json!([2]));
    assert_eq!(history[2], serde_json::json!("c1"));
    assert!(history[99].is_array());
  }
}
