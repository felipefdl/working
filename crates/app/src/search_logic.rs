//! The top bar's chat search as plain code: when typing searches messages by itself, and the rows Home lists for it.

use std::time::Duration;

/// How long typing pauses before messages are searched.
pub const SEARCH_DELAY: Duration = Duration::from_millis(300);

/// The fewest characters that search messages without Enter.
const SHORTEST: usize = 2;

/// The conversation matches Home lists above the message hits before Show more.
pub const NAME_MATCHES: usize = 4;

/// Whether typing `query` searches messages by itself. Only where the results show: on Home, or for a search in one
/// conversation (`scoped`), which leaves it for them. Beside a conversation list, typing filters that list and Enter
/// opens the results.
pub fn searches_itself(query: &str, at_home: bool, scoped: bool) -> bool {
  (at_home || scoped) && query.trim().chars().count() >= SHORTEST
}

/// Where a message search stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hits {
  Pending,
  Found(usize),
}

/// One row of Home's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
  Conversation(usize),
  /// Shows or hides the conversation matches past `NAME_MATCHES`.
  MoreNames,
  Hit(usize),
  /// Says that messages are being searched, or that none matched, under the conversation matches.
  Status,
}

/// Home's rows: the conversations, then a message search's hits. While messages are searched, only the first
/// `NAME_MATCHES` conversations show unless `all_names`, so the hits stay in view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rows {
  names: usize,
  shown: usize,
  toggle: bool,
  hits: usize,
  status: bool,
}

impl Rows {
  pub const fn new(names: usize, hits: Option<Hits>, all_names: bool) -> Self {
    let Some(hits) = hits else {
      return Self {
        names,
        shown: names,
        toggle: false,
        hits: 0,
        status: false,
      };
    };
    // One more conversation takes the place its toggle would.
    let toggle = names > NAME_MATCHES + 1;
    let shown = if toggle && !all_names {
      NAME_MATCHES
    } else {
      names
    };
    let hits = match hits {
      Hits::Pending => 0,
      Hits::Found(count) => count,
    };
    Self {
      names,
      shown,
      toggle,
      hits,
      status: names > 0 && hits == 0,
    }
  }

  pub fn len(self) -> usize {
    self.shown + usize::from(self.toggle) + self.hits + usize::from(self.status)
  }

  /// How many conversation matches the toggle holds back.
  pub const fn held_back(self) -> usize {
    self.names.saturating_sub(NAME_MATCHES)
  }

  pub const fn row(self, ix: usize) -> Option<Row> {
    if ix < self.shown {
      return Some(Row::Conversation(ix));
    }
    let mut ix = ix - self.shown;
    if self.toggle {
      if ix == 0 {
        return Some(Row::MoreNames);
      }
      ix -= 1;
    }
    if ix < self.hits {
      Some(Row::Hit(ix))
    } else if ix == 0 && self.status {
      Some(Row::Status)
    } else {
      None
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{Hits, NAME_MATCHES, Row, Rows, searches_itself};

  fn all(rows: Rows) -> Vec<Row> {
    (0..rows.len()).map(|ix| rows.row(ix).expect("a row inside the list")).collect()
  }

  #[test]
  fn typing_searches_messages_where_the_results_show() {
    assert!(searches_itself("lunch", true, false));
    assert!(searches_itself("lunch", false, true));
    assert!(!searches_itself("lunch", false, false));
    assert!(!searches_itself(" l ", true, false));
    assert!(!searches_itself("", true, true));
  }

  #[test]
  fn without_a_message_search_every_conversation_shows() {
    let rows = Rows::new(20, None, false);
    assert_eq!(rows.len(), 20);
    assert_eq!(rows.row(19), Some(Row::Conversation(19)));
    assert_eq!(rows.row(20), None);
  }

  #[test]
  fn a_message_search_keeps_its_hits_near_the_top() {
    let rows = Rows::new(20, Some(Hits::Found(2)), false);
    let listed = all(rows);
    assert_eq!(listed.len(), NAME_MATCHES + 3);
    assert_eq!(listed[NAME_MATCHES..], [Row::MoreNames, Row::Hit(0), Row::Hit(1)]);
    assert_eq!(rows.held_back(), 20 - NAME_MATCHES);

    let opened = all(Rows::new(20, Some(Hits::Found(2)), true));
    assert_eq!(opened[20..], [Row::MoreNames, Row::Hit(0), Row::Hit(1)]);

    let few = all(Rows::new(NAME_MATCHES + 1, Some(Hits::Found(1)), false));
    assert_eq!(few.last(), Some(&Row::Hit(0)));
    assert!(!few.contains(&Row::MoreNames));
  }

  #[test]
  fn a_status_row_follows_the_conversations_while_there_are_no_hits() {
    assert_eq!(
      all(Rows::new(1, Some(Hits::Pending), false)),
      [Row::Conversation(0), Row::Status]
    );
    assert_eq!(
      all(Rows::new(1, Some(Hits::Found(0)), false)),
      [Row::Conversation(0), Row::Status]
    );
    assert_eq!(Rows::new(0, Some(Hits::Pending), false).len(), 0);
  }
}
