//! The unsent drafts of the composers: one for each conversation's own composer and one for each thread's, by
//! conversation and topic. The store and the conversation views share one `Drafts`; the core keeps them on disk
//! (`Command::SaveDrafts`, answered once at start with `Event::Drafts`). A message being changed (edit mode) is
//! never a draft.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gchat_core::{Draft, GroupId};

/// Longest draft line a conversation row shows, in characters.
const LINE_CHARS: usize = 120;

/// The drafts the store and the conversation views share.
pub type Shared = Rc<RefCell<Drafts>>;

#[derive(Default)]
pub struct Drafts {
  /// Each conversation's drafts: its own composer's (`topic` `None`) and its threads'.
  held: HashMap<GroupId, Vec<Draft>>,
  /// Changed since the core was last sent the set.
  dirty: bool,
}

impl Drafts {
  /// The draft of a conversation's own composer (`topic` `None`) or of one of its threads.
  pub fn get(&self, group: &GroupId, topic: Option<&str>) -> Option<&Draft> {
    self.held.get(group)?.iter().find(|draft| draft.topic.as_deref() == topic)
  }

  /// Whether the conversation holds a draft, in its own composer or a thread's.
  pub fn has(&self, group: &GroupId) -> bool {
    self.held.contains_key(group)
  }

  /// Keeps `draft` in place of the one its composer had; a draft with nothing but blanks takes that one away.
  /// Answers whether the conversation went from holding a draft to none or back.
  pub fn set(&mut self, draft: Draft) -> bool {
    let had = self.has(&draft.group);
    let held = self.held.entry(draft.group.clone()).or_default();
    let at = held.iter().position(|kept| kept.topic == draft.topic);
    match (at, draft.text.trim().is_empty()) {
      (Some(at), true) => {
        held.remove(at);
        self.dirty = true;
      },
      (Some(at), false) if held[at] != draft => {
        held[at] = draft;
        self.dirty = true;
      },
      (None, false) => {
        held.push(draft);
        self.dirty = true;
      },
      _ => {},
    }
    let group = held.first().map(|draft| draft.group.clone());
    if held.is_empty() {
      self.held.retain(|_, held| !held.is_empty());
    }
    had != group.is_some()
  }

  /// The drafts kept on disk, as the core read them at start. A composer written in before they came keeps what it
  /// holds now.
  pub fn load(&mut self, drafts: Vec<Draft>) {
    for draft in drafts {
      if self.get(&draft.group, draft.topic.as_deref()).is_none() && !draft.text.trim().is_empty() {
        self.held.entry(draft.group.clone()).or_default().push(draft);
      }
    }
  }

  /// Every draft, when they changed since the last call: what `Command::SaveDrafts` sends. Ordered by conversation
  /// and topic, so the file does not change with the map's order.
  pub fn take_changed(&mut self) -> Option<Vec<Draft>> {
    if !std::mem::take(&mut self.dirty) {
      return None;
    }
    let mut all: Vec<Draft> = self.held.values().flatten().cloned().collect();
    all.sort_by(|a, b| (&a.group, &a.topic).cmp(&(&b.group, &b.topic)));
    Some(all)
  }

  /// The draft a conversation's row shows on its preview line, on one line: its own composer's, else a thread's.
  pub fn line(&self, group: &GroupId) -> Option<String> {
    let held = self.held.get(group)?;
    let draft = held.iter().find(|draft| draft.topic.is_none()).or_else(|| held.first())?;
    let line: String = draft
      .text
      .trim()
      .chars()
      .take(LINE_CHARS)
      .map(|c| if c == '\n' { ' ' } else { c })
      .collect();
    Some(line)
  }
}

#[cfg(test)]
mod tests {
  use gchat_core::{Chip, ChipKind, Draft, GroupId};

  use super::Drafts;

  fn draft(group: &GroupId, topic: Option<&str>, text: &str) -> Draft {
    Draft {
      group: group.clone(),
      topic: topic.map(str::to_string),
      text: text.into(),
      chips: Vec::new(),
    }
  }

  #[test]
  fn each_conversation_and_thread_keeps_its_own_draft() {
    let jordan = GroupId::Dm("jpark".into());
    let launch = GroupId::Space("launch".into());
    let mut drafts = Drafts::default();
    assert!(drafts.set(draft(&jordan, None, "see you at 3")));
    assert!(!drafts.set(draft(&jordan, Some("topic-1"), "on it")));
    assert!(drafts.set(draft(&launch, None, "ship it")));
    assert_eq!(drafts.get(&jordan, None).map(|d| d.text.as_str()), Some("see you at 3"));
    assert_eq!(drafts.get(&jordan, Some("topic-1")).map(|d| d.text.as_str()), Some("on it"));
    assert_eq!(drafts.get(&jordan, Some("topic-2")), None);
    assert_eq!(drafts.get(&launch, None).map(|d| d.text.as_str()), Some("ship it"));
    // A newer text replaces the composer's draft, not the other ones.
    assert!(!drafts.set(draft(&jordan, None, "see you at 4")));
    assert_eq!(drafts.get(&jordan, None).map(|d| d.text.as_str()), Some("see you at 4"));
    assert_eq!(drafts.get(&jordan, Some("topic-1")).map(|d| d.text.as_str()), Some("on it"));
  }

  #[test]
  fn sending_or_emptying_a_composer_takes_its_draft_away() {
    let jordan = GroupId::Dm("jpark".into());
    let mut drafts = Drafts::default();
    drafts.set(draft(&jordan, None, "hello"));
    drafts.set(draft(&jordan, Some("topic-1"), "reply"));
    assert!(!drafts.set(draft(&jordan, None, "")));
    assert_eq!(drafts.get(&jordan, None), None);
    assert!(drafts.has(&jordan));
    // Blanks alone are no draft.
    assert!(drafts.set(draft(&jordan, Some("topic-1"), "  \n")));
    assert!(!drafts.has(&jordan));
    assert_eq!(drafts.line(&jordan), None);
  }

  #[test]
  fn the_set_goes_to_the_core_only_after_a_change() {
    let jordan = GroupId::Dm("jpark".into());
    let launch = GroupId::Space("launch".into());
    let mut drafts = Drafts::default();
    assert_eq!(drafts.take_changed(), None);
    drafts.set(draft(&launch, None, "b"));
    drafts.set(draft(&jordan, None, "a"));
    let sent = drafts.take_changed().unwrap_or_default();
    assert_eq!(sent, [draft(&jordan, None, "a"), draft(&launch, None, "b")]);
    // The same text again changes nothing.
    drafts.set(draft(&jordan, None, "a"));
    assert_eq!(drafts.take_changed(), None);
    drafts.set(draft(&jordan, None, ""));
    drafts.set(draft(&jordan, None, ""));
    assert_eq!(drafts.take_changed(), Some(vec![draft(&launch, None, "b")]));
  }

  #[test]
  fn drafts_from_disk_fill_only_composers_not_written_in() {
    let jordan = GroupId::Dm("jpark".into());
    let launch = GroupId::Space("launch".into());
    let mut drafts = Drafts::default();
    drafts.set(draft(&jordan, None, "typed before they came"));
    drafts.take_changed();
    let mention = Draft {
      chips: vec![Chip {
        range: 4..16,
        kind: ChipKind::Mention { user_id: "7".into(), bot: false },
      }],
      ..draft(&launch, None, "ask @Jordan Park")
    };
    drafts.load(vec![draft(&jordan, None, "from disk"), mention.clone()]);
    assert_eq!(
      drafts.get(&jordan, None).map(|d| d.text.as_str()),
      Some("typed before they came")
    );
    assert_eq!(drafts.get(&launch, None), Some(&mention));
    // What came from disk is on disk already.
    assert_eq!(drafts.take_changed(), None);
  }

  #[test]
  fn a_row_shows_the_conversation_draft_on_one_line() {
    let jordan = GroupId::Dm("jpark".into());
    let mut drafts = Drafts::default();
    drafts.set(draft(&jordan, Some("topic-1"), "in the thread"));
    assert_eq!(drafts.line(&jordan).as_deref(), Some("in the thread"));
    drafts.set(draft(&jordan, None, "  first\nsecond "));
    assert_eq!(drafts.line(&jordan).as_deref(), Some("first second"));
  }
}
