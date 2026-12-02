//! The people of a Meet call, as `call.js` reports them from the tiles Meet draws.

use gpui_kit::SharedString;
use serde::Deserialize;

/// One person in the call.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Person {
  /// Meet's id for the device they joined from: someone who joined twice is there twice.
  pub id: SharedString,
  pub name: SharedString,
  /// The address of their picture; empty when Meet shows none.
  pub avatar: SharedString,
  pub speaking: bool,
  /// The user themselves.
  pub me: bool,
}

/// Parses the page's `people|` report, a JSON array, into the people in the order the bar shows them: the user
/// first, then the others as Meet lays their tiles out.
pub fn parse(report: &str) -> Option<Vec<Person>> {
  let mut people: Vec<Person> = serde_json::from_str(report).ok()?;
  people.sort_by_key(|person| !person.me);
  Some(people)
}

/// How many of `count` pictures a row with room for `slots` shows, and how many the "+N" after them stands for.
/// The count takes a slot of its own, so it never stands for one person alone.
pub const fn shown(count: usize, slots: usize) -> (usize, usize) {
  if count <= slots {
    (count, 0)
  } else {
    let shown = slots.saturating_sub(1);
    (shown, count - shown)
  }
}

#[cfg(test)]
mod tests {
  use super::{parse, shown};

  #[test]
  fn the_user_comes_first() {
    let report = r#"[
      {"id":"devices/2","name":"Jordan Park","avatar":"https://example.com/a","speaking":true,"me":false},
      {"id":"devices/3","name":"Riley Brooks","avatar":"","speaking":false,"me":false},
      {"id":"devices/1","name":"Sam Lee","avatar":"","speaking":false,"me":true}
    ]"#;
    let people = parse(report).expect("shape");
    let names: Vec<_> = people.iter().map(|person| person.name.as_ref()).collect();
    assert_eq!(names, ["Sam Lee", "Jordan Park", "Riley Brooks"]);
    assert!(people[1].speaking);
    assert!(parse(r#"[{"id":"devices/1"}]"#).is_none());
  }

  #[test]
  fn the_count_takes_a_slot() {
    assert_eq!(shown(3, 5), (3, 0));
    assert_eq!(shown(5, 5), (5, 0));
    assert_eq!(shown(6, 5), (4, 2));
    assert_eq!(shown(4, 1), (0, 4));
    assert_eq!(shown(4, 0), (0, 4));
  }
}
