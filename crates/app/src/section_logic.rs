//! The Google Chat sidebar's sections as plain code: their order from `Event::Sections`, what a section's menu offers,
//! and where a section can move.

use std::collections::HashSet;

use gchat_core::{SectionId, SidebarSection};

use crate::store::Section;

/// The section `listed` names, as the sidebar keys it.
pub fn section(listed: &SidebarSection) -> Section {
  match &listed.id {
    SectionId::Dms => Section::Dms,
    SectionId::Spaces => Section::Spaces,
    SectionId::Apps => Section::Apps,
    SectionId::Custom(id) => Section::Custom {
      id: id.clone(),
      name: listed.name.clone(),
    },
  }
}

/// The id the core moves a section by. Shortcuts and Meetings are the app's own and have none.
pub fn section_id(section: &Section) -> Option<SectionId> {
  match section {
    Section::Dms => Some(SectionId::Dms),
    Section::Spaces => Some(SectionId::Spaces),
    Section::Apps => Some(SectionId::Apps),
    Section::Custom { id, .. } => Some(SectionId::Custom(id.clone())),
    Section::Shortcuts | Section::Meetings => None,
  }
}

/// The sidebar's sections under Shortcuts, in order: those `listed` (the user's order, as `Event::Sections` gives it),
/// each custom one whether or not it holds a conversation and a built-in one only when it does (`present`); then any
/// section `present` that `listed` does not name yet, the custom ones A to Z before Direct messages, Apps, and Spaces;
/// then Meetings when present.
pub fn sidebar_order(listed: &[SidebarSection], present: &HashSet<Section>) -> Vec<Section> {
  let mut order: Vec<Section> = listed
    .iter()
    .map(section)
    .filter(|section| matches!(section, Section::Custom { .. }) || present.contains(section))
    .collect();
  let mut unlisted: Vec<_> = present
    .iter()
    .filter_map(|section| match section {
      Section::Custom { name, .. } if !order.contains(section) => Some((name, section)),
      _ => None,
    })
    .collect();
  unlisted.sort_by_cached_key(|(name, _)| name.to_lowercase());
  order.extend(unlisted.into_iter().map(|(_, section)| section.clone()));
  let fixed = [Section::Dms, Section::Apps, Section::Spaces, Section::Meetings];
  for section in fixed {
    if present.contains(&section) && !order.contains(&section) {
      order.push(section);
    }
  }
  order
}

/// Whether `section` can move up and down among the sections `listed`: not past either end, and not at all when it is
/// not listed.
pub fn moves(listed: &[SidebarSection], section: &Section) -> (bool, bool) {
  let Some(id) = section_id(section) else {
    return (false, false);
  };
  match listed.iter().position(|listed| listed.id == id) {
    Some(ix) => (ix > 0, ix + 1 < listed.len()),
    None => (false, false),
  }
}

/// An entry of a section header's menu, besides the sort orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
  CreateSpace,
  CreateSection,
  Rename,
  Delete,
  MoveUp,
  MoveDown,
}

impl Entry {
  pub fn label(self) -> &'static str {
    match self {
      Self::CreateSpace => tr!("details.create_space"),
      Self::CreateSection => tr!("details.create_section"),
      Self::Rename => tr!("details.rename_section"),
      Self::Delete => tr!("details.delete_section"),
      Self::MoveUp => tr!("details.move_up"),
      Self::MoveDown => tr!("details.move_down"),
    }
  }
}

/// What a section's menu offers before the sort orders (`creating`) and after them (`moving`), in Google Chat's order.
/// Shortcuts and Meetings offer nothing.
pub fn entries(listed: &[SidebarSection], section: &Section) -> (Vec<Entry>, Vec<Entry>) {
  if section_id(section).is_none() {
    return (Vec::new(), Vec::new());
  }
  let mut creating = Vec::new();
  if *section == Section::Spaces {
    creating.push(Entry::CreateSpace);
  }
  creating.push(Entry::CreateSection);
  if matches!(section, Section::Custom { .. }) {
    creating.extend([Entry::Rename, Entry::Delete]);
  }
  let (up, down) = moves(listed, section);
  let moving = [(up, Entry::MoveUp), (down, Entry::MoveDown)]
    .into_iter()
    .filter_map(|(can, entry)| can.then_some(entry))
    .collect();
  (creating, moving)
}

#[cfg(test)]
mod tests {
  use std::collections::HashSet;

  use gchat_core::{SectionId, SidebarSection};

  use super::{Entry, entries, moves, sidebar_order};
  use crate::store::Section;

  fn listed(id: SectionId, name: &str) -> SidebarSection {
    SidebarSection { id, name: name.into() }
  }

  fn custom(id: &str, name: &str) -> Section {
    Section::Custom { id: id.into(), name: name.into() }
  }

  fn listing() -> Vec<SidebarSection> {
    vec![
      listed(SectionId::Custom("launch".into()), "Launch"),
      listed(SectionId::Dms, ""),
      listed(SectionId::Spaces, ""),
      listed(SectionId::Custom("design".into()), "Design"),
      listed(SectionId::Apps, ""),
    ]
  }

  #[test]
  fn follows_the_users_order_keeping_empty_custom_sections() {
    let present = HashSet::from([Section::Dms, Section::Spaces, Section::Meetings, custom("launch", "Launch")]);
    assert_eq!(
      sidebar_order(&listing(), &present),
      [
        custom("launch", "Launch"),
        Section::Dms,
        Section::Spaces,
        custom("design", "Design"),
        Section::Meetings
      ]
    );
  }

  #[test]
  fn sections_not_listed_yet_come_after_the_listed_ones() {
    let present = HashSet::from([
      Section::Apps,
      Section::Dms,
      custom("zeta", "Zeta"),
      custom("alpha", "alpha"),
      custom("missing", ""),
    ]);
    assert_eq!(
      sidebar_order(&[], &present),
      [
        custom("missing", ""),
        custom("alpha", "alpha"),
        custom("zeta", "Zeta"),
        Section::Dms,
        Section::Apps
      ]
    );
  }

  #[test]
  fn a_renamed_section_is_still_the_same_section() {
    // A conversation still carries the old name until its own update comes.
    let present = HashSet::from([custom("launch", "Old name")]);
    let order = sidebar_order(&listing()[..1], &present);
    assert_eq!(order.len(), 1);
    assert_eq!(order[0].title(), "Launch");
  }

  #[test]
  fn moves_only_inside_the_listed_sections() {
    let listing = listing();
    assert_eq!(moves(&listing, &custom("launch", "Launch")), (false, true));
    assert_eq!(moves(&listing, &Section::Spaces), (true, true));
    assert_eq!(moves(&listing, &Section::Apps), (true, false));
    assert_eq!(moves(&listing, &Section::Meetings), (false, false));
    assert_eq!(moves(&listing, &custom("gone", "Gone")), (false, false));
  }

  #[test]
  fn each_section_offers_its_own_entries() {
    let listing = listing();
    assert_eq!(
      entries(&listing, &Section::Spaces),
      (
        vec![Entry::CreateSpace, Entry::CreateSection],
        vec![Entry::MoveUp, Entry::MoveDown]
      )
    );
    assert_eq!(
      entries(&listing, &custom("launch", "Launch")),
      (vec![Entry::CreateSection, Entry::Rename, Entry::Delete], vec![Entry::MoveDown])
    );
    assert_eq!(
      entries(&listing, &Section::Apps),
      (vec![Entry::CreateSection], vec![Entry::MoveUp])
    );
    assert_eq!(entries(&listing, &Section::Shortcuts), (Vec::new(), Vec::new()));
    assert_eq!(entries(&listing, &Section::Meetings), (Vec::new(), Vec::new()));
  }
}
