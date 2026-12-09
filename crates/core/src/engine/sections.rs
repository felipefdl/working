//! The sidebar's sections (`Event::Sections`) and the four writes that change them, and new spaces
//! (`Command::CreateSpace`). Each section write is followed by exactly one `Event::Sections` with the sidebar as the
//! server has it after the write; a refused or failed write sends `Event::Error` first.
//!
//! The wire, from the web client's own code (its roster section requests) and checked live on sections made for it:
//! - The sidebar is `paginated_world` with a section request that sets `fetch_roster_sections` (field 13): the first
//!   world section response lists every roster section at field 9 (`convert::sidebar`), the built-in ones included,
//!   each with its sort order, which counts from 0 down the sidebar.
//! - A section's id is `[type, <label>, "<key>"]` (`convert::Roster::wire_id`): type 1 direct messages, 2 spaces,
//!   3 a custom section, 4 apps, 5 the pinned conversations; a custom section's label is its `GroupLabelId`
//!   `[4, "<key>"]`, the key its conversations' labels carry.
//! - Creating is `create_roster_section` `[<section>]`, the section `[<id>, "<sort order>", "<name>", …, [1]]` with
//!   a placeholder key (the web client's counter, "1"): the server answers the section with the key it made.
//! - Renaming and moving are `update_roster_section` `[<section>, null, <mask>]`, the mask `[null, [<field>]]`: 3 the
//!   name, 2 the sort order. A section given a sort order goes to that place and the ones between move one place
//!   toward where it was, the built-in ones too.
//! - Deleting is `delete_roster_section` `[null, <id>]`.
//! - The stream says a section changed with `ROSTER_SECTION_CREATED`, `_DELETED`, and `_UPDATED`.
//!
//! A new space is `create_group` as the web client's Create a space sends it: a named `SpaceCreationInfo` of type
//! `FLAT_ROOM`, without `has_server_generated_name` or `should_find_existing_space`.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};

use super::{Engine, Refused, WEB_REQUEST_HEADER, created_group, refuse};
use crate::convert::{self, ROSTER_CUSTOM, Roster};
use crate::http::request_header;
use crate::model::{Event, GroupId, GroupKind, SectionId, SidebarSection};
use crate::proto;

/// The fields of a roster section an update names in its mask.
const SORT_ORDER: u32 = 2;
const NAME: u32 = 3;

/// One of the writes `Event::Sections` follows.
pub(crate) enum SectionWrite {
  Create(String),
  Rename { id: String, name: String },
  Delete(String),
  Move { id: SectionId, up: bool },
}

impl SectionWrite {
  /// The short text a failure shows.
  const fn failure(&self) -> &'static str {
    match self {
      Self::Create(_) => "The section was not created.",
      Self::Rename { .. } => "The section was not renamed.",
      Self::Delete(_) => "The section was not deleted.",
      Self::Move { .. } => "The section was not moved.",
    }
  }
}

impl Engine {
  /// The sidebar's sections as held, in the user's order, as `Event::Sections` lists them.
  pub(crate) fn sections(&self) -> Vec<SidebarSection> {
    let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    convert::listed_sections(&state.sidebar)
  }

  /// Publishes the sidebar as held.
  fn emit_sections(&self) {
    let sections = {
      let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
      convert::listed_sections(&state.sidebar)
    };
    self.emit(Event::Sections(Arc::new(sections)));
  }

  /// Reads the sidebar, keeps it, and publishes it, with the conversation list renamed to match.
  pub(super) async fn refresh_sidebar(self: &Arc<Self>) -> Result<()> {
    self.read_sidebar().await?;
    self.emit_sections();
    Ok(())
  }

  /// Reads the sidebar and keeps it. True when it changed.
  async fn read_sidebar(self: &Arc<Self>) -> Result<bool> {
    let mut section = vec![serde_json::Value::Null; 13];
    section[0] = 1.into();
    section[12] = true.into();
    let header: serde_json::Value = serde_json::from_str(WEB_REQUEST_HEADER)?;
    let request = serde_json::json!([header, [section], null, [4, 2, 5, 6, 7, 3, 8], true, null, true]);
    let answer = self.http.api_json("paginated_world", &request).await?;
    let sidebar = convert::sidebar(&answer).ok_or_else(|| anyhow!("paginated_world answered no sidebar sections"))?;
    let me_id = {
      let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
      if state.sidebar == sidebar {
        return Ok(false);
      }
      state.sidebar = sidebar;
      state.me_id()
    };
    // Section names and placements come from the sidebar.
    if !me_id.is_empty() {
      self.rebuild_groups(&me_id);
    }
    self.save_world();
    Ok(true)
  }

  /// Reads the sidebar again after the stream said a section changed, publishing it only when it did change: a
  /// change this engine made was already told after its write. Bursts make one read.
  pub(super) fn queue_sidebar_refresh(self: &Arc<Self>) {
    {
      let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
      if state.sidebar_refresh_queued {
        return;
      }
      state.sidebar_refresh_queued = true;
    }
    let engine = self.clone();
    tokio::spawn(async move {
      tokio::time::sleep(Duration::from_millis(800)).await;
      // After a write in progress, which tells its own result.
      let _turn = engine.section_writes.lock().await;
      engine
        .state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .sidebar_refresh_queued = false;
      match engine.read_sidebar().await {
        Ok(true) => engine.emit_sections(),
        Ok(false) => {},
        Err(error) => engine.report(Err(error)),
      }
    });
  }

  /// `Command`'s section writes: one after the ones before it, then the sidebar as the server has it, after
  /// `Event::Error` when the write was refused or failed.
  pub(super) fn write_section(self: &Arc<Self>, write: SectionWrite) {
    let engine = self.clone();
    tokio::spawn(async move {
      // The error went out as an event already.
      let _ = engine.change_sections(&write, true).await;
    });
  }

  /// Runs one section write after the ones before it, then publishes the sidebar (`Event::Sections`) as the server
  /// has it after the write, or as held when the write was refused before anything went out. With `report`, a
  /// refusal or failure also goes out as `Event::Error`, before the `Event::Sections`.
  pub(crate) async fn change_sections(self: &Arc<Self>, write: &SectionWrite, report: bool) -> Result<()> {
    let _turn = self.section_writes.lock().await;
    let mut result = if self.readonly {
      Err(refuse("Read-only mode: the sidebar was not changed."))
    } else {
      self.section_request(write).await
    };
    let refused = result.as_ref().is_err_and(anyhow::Error::is::<Refused>);
    if report && let Err(error) = result {
      self.report_change(Err(error), write.failure());
      result = Err(anyhow!(write.failure()));
    }
    // What the server has after the write, or what is held when it cannot be read.
    if !refused && let Err(error) = self.read_sidebar().await {
      tracing::warn!("sidebar read after a section write: {error:#}");
    }
    self.emit_sections();
    result
  }

  async fn section_request(&self, write: &SectionWrite) -> Result<()> {
    let sidebar = self
      .state
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .sidebar
      .clone();
    match write {
      SectionWrite::Create(name) => {
        let name = named(name)?;
        let placeholder = Roster {
          kind: ROSTER_CUSTOM,
          key: "1".into(),
          name: String::new(),
          order: 0,
        };
        let mut section = vec![serde_json::Value::Null; 10];
        section[0] = placeholder.wire_id();
        section[1] = sidebar.len().to_string().into();
        section[2] = name.into();
        section[9] = serde_json::json!([1]);
        self
          .http
          .api_json("create_roster_section", &with_header(vec![section.into()])?)
          .await?;
      },
      SectionWrite::Rename { id, name } => {
        let name = named(name)?;
        let section = custom(&sidebar, id)?;
        self.update(section, NAME, name.into()).await?;
      },
      SectionWrite::Delete(id) => {
        let section = custom(&sidebar, id)?;
        let request = with_header(vec![serde_json::Value::Null, section.wire_id()])?;
        self.http.api_json("delete_roster_section", &request).await?;
      },
      SectionWrite::Move { id, up } => {
        let section = sidebar
          .iter()
          .position(|section| section.section_id().as_ref() == Some(id))
          .ok_or_else(|| refuse("That section is no longer there."))?;
        // The listed section it changes places with; the ones the app does not list stay where they are among them.
        let neighbour = if *up {
          sidebar[..section].iter().rev().find(|other| other.section_id().is_some())
        } else {
          sidebar[section + 1..].iter().find(|other| other.section_id().is_some())
        };
        let neighbour = neighbour.ok_or_else(|| {
          refuse(if *up {
            "That section is already first."
          } else {
            "That section is already last."
          })
        })?;
        self
          .update(&sidebar[section], SORT_ORDER, neighbour.order.to_string().into())
          .await?;
      },
    }
    Ok(())
  }

  /// `update_roster_section` of one field.
  async fn update(&self, section: &Roster, field: u32, value: serde_json::Value) -> Result<()> {
    let mut wire = vec![serde_json::Value::Null; 3];
    wire[0] = section.wire_id();
    wire[field as usize - 1] = value;
    let request = with_header(vec![wire.into(), serde_json::Value::Null, serde_json::json!([null, [field]])])?;
    self.http.api_json("update_roster_section", &request).await?;
    Ok(())
  }

  /// `Command::CreateSpace`: a named space with the people in `user_ids` invited, answered as `Command::CreateChat`
  /// is: `ChatStarting`, then `GroupUpsert` and `OpenChat` with the new space, whose id it answers.
  pub(crate) async fn create_space(
    self: &Arc<Self>,
    name: &str,
    emoji: Option<String>,
    user_ids: Vec<String>,
  ) -> Result<GroupId> {
    if self.readonly {
      return Err(refuse("Read-only mode: the space was not created."));
    }
    let name = name.trim();
    if name.is_empty() {
      return Err(refuse("Type a name for the space."));
    }
    let emoji = emoji.filter(|emoji| !emoji.is_empty());
    let me = self.me_id();
    let mut ids: Vec<String> = user_ids.into_iter().filter(|id| id != &me).collect();
    ids.sort();
    ids.dedup();
    let space = |id| {
      let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
      let mut group = created_group(id, ids.clone(), &me, &state.users);
      group.kind = GroupKind::Space;
      group.name = name.to_string();
      group.avatar_url = None;
      group.member_avatars = Vec::new();
      group.emoji.clone_from(&emoji);
      group.can_delete = true;
      group
    };
    self.emit(Event::ChatStarting(space(GroupId::starting())));
    let request = proto::CreateGroupRequest {
      request_header: Some(request_header()),
      space: Some(proto::SpaceCreationInfo {
        name: Some(name.to_string()),
        avatar_info: Some(proto::AvatarInfo {
          emoji: emoji.clone().map(|unicode| proto::Emoji {
            unicode: Some(unicode),
            ..Default::default()
          }),
        }),
        attribute_checker_group_type: Some(proto::SharedAttributeCheckerGroupType::FlatRoom as i32),
        invitee_member_infos: ids
          .iter()
          .map(|id| proto::InviteeMemberInfo {
            invitee_info: Some(proto::InviteeInfo {
              user_id: Some(proto::UserId {
                id: Some(id.clone()),
                ..Default::default()
              }),
              ..Default::default()
            }),
          })
          .collect(),
        ..Default::default()
      }),
      local_id: Some(format!("working%{}", rand::random::<u64>())),
      should_find_existing_space: Some(false),
    };
    let answer: proto::CreateGroupResponse = self.http.api("create_group", &request).await?;
    let id = answer
      .group
      .as_ref()
      .and_then(|group| group.group_id.as_ref())
      .and_then(convert::group_id)
      .ok_or_else(|| anyhow!("Google Chat did not return the new space"))?;
    let group = space(id.clone());
    self
      .state
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .groups
      .insert(id.clone(), group.clone());
    self.emit(Event::GroupUpsert(group));
    self.emit(Event::OpenChat(id.clone()));
    self.queue_world_refresh();
    Ok(id)
  }
}

/// A section name as typed, trimmed; an empty one is refused.
fn named(name: &str) -> Result<&str> {
  match name.trim() {
    "" => Err(refuse("Type a name.")),
    name => Ok(name),
  }
}

/// The user's own section `id`, as the sidebar holds it.
fn custom<'a>(sidebar: &'a [Roster], id: &str) -> Result<&'a Roster> {
  sidebar
    .iter()
    .find(|section| section.section_id() == Some(SectionId::Custom(id.to_string())))
    .ok_or_else(|| refuse("That section is no longer there."))
}

/// A positional-JSON request with the web client's header at field 100.
fn with_header(mut fields: Vec<serde_json::Value>) -> Result<serde_json::Value> {
  fields.resize(100, serde_json::Value::Null);
  fields[99] = serde_json::from_str(WEB_REQUEST_HEADER)?;
  Ok(serde_json::Value::Array(fields))
}
