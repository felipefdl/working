//! Which threads of the Mail view's list are selected: one, or several picked together with Shift (a range), Cmd or
//! Ctrl (one more or one less), or Select all. The arrows move a cursor among them; a range runs from an anchor.

use std::collections::HashSet;

use crate::mail_logic::step;

/// The selection of the Mail view's list, by thread id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
  /// The thread the arrow keys are on: Enter opens it.
  cursor: Option<String>,
  /// Where a Shift range starts.
  anchor: Option<String>,
  /// Two or more threads picked together; empty while one or none is.
  many: HashSet<String>,
}

fn position(ids: &[&str], id: &str) -> Option<usize> {
  ids.iter().position(|listed| *listed == id)
}

impl Selection {
  /// The thread the arrow keys are on.
  pub fn cursor(&self) -> Option<&str> {
    self.cursor.as_deref()
  }

  /// Whether several threads are picked together.
  pub fn is_many(&self) -> bool {
    self.many.len() > 1
  }

  /// How many threads are picked together; 0 while one or none is.
  pub fn many(&self) -> usize {
    self.many.len()
  }

  /// Whether thread `id` is selected.
  pub fn contains(&self, id: &str) -> bool {
    if self.is_many() {
      self.many.contains(id)
    } else {
      self.cursor() == Some(id)
    }
  }

  /// Selects thread `id` alone, or none.
  pub fn set(&mut self, id: Option<String>) {
    self.anchor.clone_from(&id);
    self.cursor = id;
    self.many.clear();
  }

  /// Leaves the cursor's thread alone selected.
  pub fn collapse(&mut self) {
    let cursor = self.cursor.take();
    self.set(cursor);
  }

  /// Moves the cursor one thread down (`forward`) or up `ids`, selecting that one alone, or with `extend` the range
  /// from the anchor to it. Answers the cursor's new row.
  pub fn step(&mut self, ids: &[&str], forward: bool, extend: bool) -> Option<usize> {
    let current = self.cursor().and_then(|id| position(ids, id));
    let next = step(current, ids.len(), forward)?;
    let id = *ids.get(next)?;
    if extend && current.is_some() {
      self.extend(ids, id);
    } else {
      self.set(Some(id.to_string()));
    }
    Some(next)
  }

  /// Selects the range of `ids` from the anchor to thread `to`. With no anchor listed, `to` alone.
  pub fn extend(&mut self, ids: &[&str], to: &str) {
    let Some(end) = position(ids, to) else {
      return;
    };
    let start = self
      .anchor
      .as_deref()
      .and_then(|id| position(ids, id))
      .or_else(|| self.cursor().and_then(|id| position(ids, id)));
    let Some(start) = start else {
      self.set(Some(to.to_string()));
      return;
    };
    if start == end {
      self.set(Some(to.to_string()));
      return;
    }
    let (first, last) = (start.min(end), start.max(end));
    self.anchor = ids.get(start).map(|id| (*id).to_string());
    self.cursor = Some(to.to_string());
    self.many = ids
      .iter()
      .skip(first)
      .take(last - first + 1)
      .map(|id| (*id).to_string())
      .collect();
  }

  /// Adds thread `id` to the selection, or takes it out when it is in.
  pub fn toggle(&mut self, ids: &[&str], id: &str) {
    if position(ids, id).is_none() {
      return;
    }
    let mut picked: HashSet<String> = self.picked(ids).into_iter().collect();
    let removed = picked.remove(id);
    if !removed {
      picked.insert(id.to_string());
    }
    let cursor = if removed {
      self
        .cursor
        .clone()
        .filter(|cursor| picked.contains(cursor))
        .or_else(|| ids.iter().find(|listed| picked.contains(**listed)).map(|id| (*id).to_string()))
    } else {
      Some(id.to_string())
    };
    self.hold(picked, cursor);
  }

  /// Selects every thread of `ids`.
  pub fn all(&mut self, ids: &[&str]) {
    let cursor = self
      .cursor
      .clone()
      .filter(|cursor| position(ids, cursor).is_some())
      .or_else(|| ids.first().map(|id| (*id).to_string()));
    self.hold(ids.iter().map(|id| (*id).to_string()).collect(), cursor);
  }

  fn hold(&mut self, picked: HashSet<String>, cursor: Option<String>) {
    self.set(cursor);
    if picked.len() > 1 {
      self.many = picked;
    }
  }

  /// The selected threads among `ids`, in its order.
  pub fn picked(&self, ids: &[&str]) -> Vec<String> {
    ids.iter().filter(|id| self.contains(id)).map(|id| (*id).to_string()).collect()
  }

  /// Drops the threads picked together that `ids` no longer lists.
  pub fn retain(&mut self, ids: &[&str]) {
    if !self.is_many() {
      return;
    }
    let listed: HashSet<&str> = ids.iter().copied().collect();
    self.many.retain(|id| listed.contains(id.as_str()));
    let kept = |id: &Option<String>| id.as_ref().is_some_and(|id| self.many.contains(id));
    let cursor = if kept(&self.cursor) {
      self.cursor.clone()
    } else {
      ids.iter().find(|id| self.many.contains(**id)).map(|id| (*id).to_string())
    };
    if !self.is_many() {
      self.set(cursor);
      return;
    }
    if !kept(&self.anchor) {
      self.anchor.clone_from(&cursor);
    }
    self.cursor = cursor;
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const IDS: [&str; 5] = ["t1", "t2", "t3", "t4", "t5"];

  fn on(id: &str) -> Selection {
    let mut selection = Selection::default();
    selection.set(Some(id.into()));
    selection
  }

  #[test]
  fn shift_arrows_grow_and_shrink_a_range_from_its_anchor() {
    let mut selection = on("t2");
    assert_eq!(selection.step(&IDS, true, true), Some(2));
    selection.step(&IDS, true, true);
    assert_eq!(selection.picked(&IDS), ["t2", "t3", "t4"]);
    selection.step(&IDS, false, true);
    assert_eq!(selection.picked(&IDS), ["t2", "t3"]);
    selection.step(&IDS, false, true);
    assert!(!selection.is_many());
    assert_eq!(selection.picked(&IDS), ["t2"]);
    selection.step(&IDS, false, true);
    assert_eq!(selection.picked(&IDS), ["t1", "t2"]);
  }

  #[test]
  fn a_plain_arrow_leaves_one_thread_selected() {
    let mut selection = on("t1");
    selection.extend(&IDS, "t3");
    assert_eq!(selection.step(&IDS, true, false), Some(3));
    assert_eq!(selection.picked(&IDS), ["t4"]);
    selection.extend(&IDS, "t5");
    assert_eq!(selection.picked(&IDS), ["t4", "t5"]);
  }

  #[test]
  fn shift_click_selects_the_range_either_way() {
    let mut selection = on("t3");
    selection.extend(&IDS, "t5");
    assert_eq!(selection.picked(&IDS), ["t3", "t4", "t5"]);
    selection.extend(&IDS, "t1");
    assert_eq!(selection.picked(&IDS), ["t1", "t2", "t3"]);
    assert_eq!(selection.cursor(), Some("t1"));
  }

  #[test]
  fn shift_with_nothing_selected_selects_one() {
    let mut selection = Selection::default();
    selection.extend(&IDS, "t4");
    assert_eq!(selection.picked(&IDS), ["t4"]);
    let mut selection = Selection::default();
    assert_eq!(selection.step(&IDS, true, true), Some(0));
    assert_eq!(selection.picked(&IDS), ["t1"]);
    assert_eq!(selection.step(&[], true, true), None);
  }

  #[test]
  fn toggling_adds_and_removes_single_threads() {
    let mut selection = on("t1");
    selection.toggle(&IDS, "t3");
    selection.toggle(&IDS, "t5");
    assert_eq!(selection.picked(&IDS), ["t1", "t3", "t5"]);
    selection.toggle(&IDS, "t5");
    assert_eq!(selection.picked(&IDS), ["t1", "t3"]);
    assert_eq!(selection.cursor(), Some("t1"));
    selection.toggle(&IDS, "t1");
    assert!(!selection.is_many());
    assert_eq!(selection.cursor(), Some("t3"));
    selection.toggle(&IDS, "t3");
    assert_eq!(selection.cursor(), None);
  }

  #[test]
  fn select_all_and_collapse() {
    let mut selection = on("t2");
    selection.all(&IDS);
    assert_eq!(selection.many(), 5);
    assert_eq!(selection.cursor(), Some("t2"));
    selection.collapse();
    assert_eq!(selection.picked(&IDS), ["t2"]);
    selection.all(&["t9"]);
    assert_eq!(selection.cursor(), Some("t9"));
    assert!(!selection.is_many());
  }

  #[test]
  fn threads_gone_from_the_list_leave_the_selection() {
    let mut selection = on("t1");
    selection.extend(&IDS, "t3");
    selection.retain(&["t1", "t2", "t4"]);
    assert_eq!(selection.picked(&IDS), ["t1", "t2"]);
    assert_eq!(selection.cursor(), Some("t1"));
    selection.retain(&["t2", "t4"]);
    assert!(!selection.is_many());
    assert_eq!(selection.cursor(), Some("t2"));
  }
}
