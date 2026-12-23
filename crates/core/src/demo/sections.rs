//! The demo's sidebar sections and new spaces. Each section write answers one `Event::Sections` with the sidebar as
//! it is after it, and a refused one sends `Event::Error` first.

use std::sync::Arc;

use super::{Demo, data, now_micros};
use crate::model::{Event, Group, GroupId, GroupKind, Notify, Placement, SectionId, SidebarSection};

/// The sidebar as the demo starts: the built-in sections, then its one custom section.
pub fn seed() -> Vec<SidebarSection> {
  let builtin =
    [SectionId::Dms, SectionId::Spaces, SectionId::Apps].map(|id| SidebarSection { id, name: String::new() });
  builtin
    .into_iter()
    .chain(data::SECTIONS.iter().map(|(id, name)| SidebarSection {
      id: SectionId::Custom((*id).to_string()),
      name: (*name).to_string(),
    }))
    .collect()
}

impl Demo {
  pub(super) fn emit_sections(&self) {
    self.emit(Event::Sections(Arc::new(self.sections.clone())));
  }

  fn section_written(&self, result: Result<(), &str>) {
    if let Err(text) = result {
      self.emit(Event::Error(text.to_string()));
    }
    self.emit_sections();
  }

  pub(super) fn create_section(&mut self, name: &str) {
    let name = name.trim();
    if name.is_empty() {
      return self.section_written(Err(tr!("engine.name_required")));
    }
    let id = format!("demo-section-{}", self.next_serial());
    self.sections.push(SidebarSection {
      id: SectionId::Custom(id),
      name: name.to_string(),
    });
    self.section_written(Ok(()));
  }

  pub(super) fn rename_section(&mut self, id: &str, name: &str) {
    let name = name.trim();
    let result = match self
      .sections
      .iter_mut()
      .find(|section| section.id == SectionId::Custom(id.to_string()))
    {
      _ if name.is_empty() => Err(tr!("engine.name_required")),
      None => Err(tr!("engine.missing_section")),
      Some(section) => {
        section.name = name.to_string();
        Ok(())
      },
    };
    if result.is_ok() {
      let placed: Vec<GroupId> = self.placed_in(id);
      for group in placed {
        self.update_group(&group, |group| {
          group.placement = Placement::Custom {
            id: id.to_string(),
            name: name.to_string(),
          };
        });
      }
    }
    self.section_written(result);
  }

  fn placed_in(&self, id: &str) -> Vec<GroupId> {
    self
      .groups
      .values()
      .filter(|group| matches!(&group.placement, Placement::Custom { id: held, .. } if held == id))
      .map(|group| group.id.clone())
      .collect()
  }

  pub(super) fn delete_section(&mut self, id: &str) {
    let before = self.sections.len();
    self.sections.retain(|section| section.id != SectionId::Custom(id.to_string()));
    if self.sections.len() == before {
      return self.section_written(Err(tr!("engine.missing_section")));
    }
    for group in self.placed_in(id) {
      self.update_group(&group, |group| group.placement = Placement::ByKind);
    }
    self.section_written(Ok(()));
  }

  pub(super) fn move_section(&mut self, id: &SectionId, up: bool) {
    let result = match self.sections.iter().position(|section| section.id == *id) {
      None => Err(tr!("engine.missing_section")),
      Some(0) if up => Err(tr!("engine.section_first")),
      Some(index) if !up && index + 1 == self.sections.len() => Err(tr!("engine.section_last")),
      Some(index) => {
        let other = if up { index - 1 } else { index + 1 };
        self.sections.swap(index, other);
        Ok(())
      },
    };
    self.section_written(result);
  }

  /// A new space the demo user owns, opened at once, as `create_chat` opens a chat.
  pub(super) fn create_space(&mut self, name: &str, emoji: Option<String>, user_ids: Vec<String>) {
    let name = name.trim();
    if name.is_empty() {
      return self.emit(Event::ChatFailed(tr!("engine.space_name_required").into()));
    }
    let mut ids: Vec<String> = user_ids
      .into_iter()
      .filter(|id| id != data::ME && self.users.contains_key(id))
      .collect();
    ids.sort();
    ids.dedup();
    let id = GroupId::Space(format!("demo-space-{}", self.next_serial()));
    let group = Group {
      id: id.clone(),
      kind: GroupKind::Space,
      name: name.to_string(),
      name_source: crate::model::GroupName::Named,
      avatar_url: None,
      emoji,
      member_ids: Vec::new(),
      member_avatars: Vec::new(),
      sort_time: now_micros(),
      last_read_time: now_micros(),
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
      can_delete: true,
      threads: true,
    };
    self.emit(Event::ChatStarting(Group { id: GroupId::starting(), ..group.clone() }));
    self.groups.insert(id.clone(), group.clone());
    self.members.insert(id.clone(), ids);
    self.histories.insert(id.clone(), Vec::new());
    self.settings.insert(id.clone(), super::info::owned());
    self.emit(Event::GroupUpsert(group));
    self.emit(Event::OpenChat(id));
  }
}
