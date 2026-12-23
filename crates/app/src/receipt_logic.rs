//! Where read receipts and the New line land among the messages of a list, how a group of receipts is told, and how
//! many of a thread's replies are new, as plain code. No GPUI here: `message.rs` draws what this decides.

use std::collections::BTreeMap;

use gchat_core::{Micros, ThreadSummary};

/// The most avatars drawn beside one message; the people before them fold into a count.
pub const MAX_SHOWN: usize = 4;

/// The most names a tooltip lists before it counts the rest.
const MAX_NAMED: usize = 10;

/// Which message each reader's avatar sits on.
///
/// `times` are the times of the messages a reader can have read, in the order the list shows them. A reader's
/// avatar goes on the newest message sent at or before `read_times[i]`, the later one in the list when two share a
/// time, and nowhere when none was. Answers, for each message index with readers, their indices in order.
pub fn place(times: &[Micros], read_times: &[Micros]) -> BTreeMap<usize, Vec<usize>> {
  // The messages by time, so each read time finds its message by search.
  let mut by_time: Vec<usize> = (0..times.len()).collect();
  by_time.sort_by_key(|&at| (times[at], at));
  let mut placed: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
  for (reader, &read) in read_times.iter().enumerate() {
    let sent = by_time.partition_point(|&at| times[at] <= read);
    if let Some(&at) = sent.checked_sub(1).and_then(|newest| by_time.get(newest)) {
      placed.entry(at).or_default().push(reader);
    }
  }
  placed
}

/// The readers whose avatars are drawn out of `readers`, and how many fold into the count. These are the last
/// `MAX_SHOWN`: with the earliest reader first, the people who read most recently.
pub fn shown<T>(readers: &[T]) -> (&[T], usize) {
  let folded = readers.len().saturating_sub(MAX_SHOWN);
  (readers.get(folded..).unwrap_or_default(), folded)
}

/// What the tooltip over a group of avatars says: `Read by Jordan Park, Riley Brooks`. A reader without a name is
/// `Someone`, and a long list ends with how many more there are.
pub fn read_by(names: &[&str]) -> String {
  let named: Vec<&str> = names
    .iter()
    .take(MAX_NAMED)
    .map(|name| {
      if name.is_empty() {
        tr!("conversation.someone")
      } else {
        name
      }
    })
    .collect();
  match names.len().saturating_sub(MAX_NAMED) {
    0 => tr!("conversation.read_by", names = named.join(", ")),
    more => trn!("conversation.read_more", more, names = named.join(", ")),
  }
}

/// A message as the New line sees it.
pub struct Sent {
  pub time: Micros,
  /// The user sent it.
  pub own: bool,
  /// It mentions the user.
  pub mention: bool,
  /// The row of the list that stands for it: its own or, for a reply in the main list of a space, the row of the
  /// message that started its thread.
  pub row: usize,
}

/// Where the New line goes in a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewLine {
  /// The row it sits above.
  pub row: usize,
  /// A message past it mentions the user.
  pub mention: bool,
}

/// The line between what the user has read and what is new.
///
/// `read` is the conversation's read time as it was when it opened. The user's own messages move it on: writing is
/// having read, so everything up to their newest message counts as read too. The line goes above the first row, in
/// the order the list shows them, that stands for a message of someone else sent after that.
///
/// With no such message, `marked` says the conversation is unread all the same, as one marked unread by hand is: the
/// line then goes above the newest message of someone else, the one a mark is made from. Otherwise there is no line.
pub fn new_line(sent: &[Sent], read: Micros, marked: bool) -> Option<NewLine> {
  let read = sent
    .iter()
    .filter(|message| message.own)
    .map(|message| message.time)
    .fold(read, Micros::max);
  let mut new = sent.iter().filter(|message| !message.own && message.time > read);
  if let Some(row) = new.clone().map(|message| message.row).min() {
    return Some(NewLine {
      row,
      mention: new.any(|message| message.mention),
    });
  }
  let newest = sent
    .iter()
    .filter(|message| marked && !message.own)
    .max_by_key(|message| message.time)?;
  Some(NewLine { row: newest.row, mention: newest.mention })
}

/// The line of a conversation the user marked unread from the message sent at `from`: above the first row, in the
/// order the list shows them, that stands for a message sent then or later, whoever sent it, since the mark says
/// where new begins. None when no message here is that recent.
pub fn marked_line(sent: &[Sent], from: Micros) -> Option<NewLine> {
  let mut marked = sent.iter().filter(|message| message.time >= from);
  let row = marked.clone().map(|message| message.row).min()?;
  Some(NewLine {
    row,
    mention: marked.any(|message| !message.own && message.mention),
  })
}

/// A thread reply as the count of new replies sees it.
pub struct Reply {
  pub time: Micros,
  /// The user sent it.
  pub own: bool,
}

/// Opening a conversation marks it read without opening its threads. Only a local read of the thread itself
/// (or an explicit read of everything) supersedes Google's unread reply count.
#[derive(Clone, Copy)]
pub struct ThreadRead {
  pub conversation: Micros,
  pub local: Option<Micros>,
}

/// Count the snapshot once, then add replies received since it. A local read or the user's own reply cuts
/// off even snapshot replies. Without an unread count, use the conversation's read time as before.
pub fn new_replies(
  replies: impl Iterator<Item = Reply> + Clone,
  read: ThreadRead,
  summary: Option<&ThreadSummary>,
) -> usize {
  let seen = replies
    .clone()
    .filter(|reply| reply.own)
    .map(|reply| reply.time)
    .fold(read.local.unwrap_or(Micros::MIN), Micros::max);
  let Some(summary) = summary.filter(|s| s.unread > 0) else {
    let cutoff = seen.max(read.conversation);
    return replies.filter(|reply| reply.time > cutoff).count();
  };
  let latest = if summary.latest > 0 {
    summary.latest
  } else {
    replies.clone().map(|reply| reply.time).max().unwrap_or_default()
  };
  let mut snapshot = 0_usize;
  let mut incoming = 0;
  let mut missing = if seen < latest { summary.missing } else { 0 };
  for reply in replies {
    if reply.time <= seen {
      // The omitted replies precede the preview, so seeing any of it covers them all.
      missing = 0;
    } else if reply.time <= latest {
      snapshot += 1;
    } else if reply.time > read.conversation {
      incoming += 1;
    }
  }
  summary.unread.min(snapshot.saturating_add(missing)).saturating_add(incoming)
}

#[cfg(test)]
mod tests {
  use super::{
    MAX_SHOWN, NewLine, Reply, Sent, ThreadRead, ThreadSummary, marked_line, new_line, new_replies, place, read_by,
    shown,
  };

  /// The places `place` answers, as `(message, readers)` pairs.
  fn placed(times: &[i64], read_times: &[i64]) -> Vec<(usize, Vec<usize>)> {
    place(times, read_times).into_iter().collect()
  }

  /// A message of someone else, shown by `row`.
  const fn theirs(time: i64, row: usize) -> Sent {
    Sent { time, own: false, mention: false, row }
  }

  /// A message of the user, shown by `row`.
  const fn mine(time: i64, row: usize) -> Sent {
    Sent { time, own: true, mention: false, row }
  }

  #[test]
  fn the_new_line_sits_above_the_first_message_past_the_read_time() {
    let sent = [theirs(10, 0), theirs(20, 1), theirs(30, 2)];
    assert_eq!(new_line(&sent, 10, false), Some(NewLine { row: 1, mention: false }));
    // Everything is new, and nothing is.
    assert_eq!(new_line(&sent, 0, false), Some(NewLine { row: 0, mention: false }));
    assert_eq!(new_line(&sent, 30, false), None);
    assert_eq!(new_line(&[], 0, true), None);
  }

  #[test]
  fn a_mark_puts_the_line_above_the_marked_message_whoever_wrote_after_it() {
    // The user's own reply at 30 does not move a mark made at 20.
    let sent = [theirs(10, 0), theirs(20, 1), mine(30, 2), theirs(40, 3)];
    assert_eq!(marked_line(&sent, 20), Some(NewLine { row: 1, mention: false }));
    // A mark on the user's own message counts it as new too.
    assert_eq!(marked_line(&sent, 30), Some(NewLine { row: 2, mention: false }));
    assert_eq!(marked_line(&sent, 50), None);
  }

  #[test]
  fn a_marked_reply_stands_for_its_threads_row_and_only_others_mention() {
    // A reply at 40 in the thread of row 0, shown in the main list by that row.
    let mention = Sent {
      time: 40,
      own: false,
      mention: true,
      row: 0,
    };
    let own_mention = || Sent {
      time: 30,
      own: true,
      mention: true,
      row: 2,
    };
    assert_eq!(
      marked_line(&[theirs(10, 0), theirs(20, 1), own_mention(), mention], 25),
      Some(NewLine { row: 0, mention: true })
    );
    assert_eq!(
      marked_line(&[theirs(10, 0), own_mention()], 25),
      Some(NewLine { row: 2, mention: false })
    );
  }

  #[test]
  fn the_users_own_messages_are_never_new_and_what_came_before_them_is_read() {
    // Theirs at 20 is past the read time, but the user wrote after it.
    let answered = [theirs(10, 0), theirs(20, 1), mine(30, 2), theirs(40, 3)];
    assert_eq!(new_line(&answered, 10, false), Some(NewLine { row: 3, mention: false }));
    let last_word = [theirs(10, 0), theirs(20, 1), mine(30, 2)];
    assert_eq!(new_line(&last_word, 10, false), None);
  }

  #[test]
  fn a_conversation_marked_unread_has_its_line_above_the_newest_message_of_someone_else() {
    let sent = [theirs(10, 0), theirs(20, 1), mine(30, 2)];
    assert_eq!(new_line(&sent, 30, true), Some(NewLine { row: 1, mention: false }));
    // A message past the read time comes first, marked or not.
    let unanswered = [theirs(10, 0), theirs(20, 1)];
    assert_eq!(new_line(&unanswered, 10, true), new_line(&unanswered, 10, false));
    assert_eq!(new_line(&[mine(30, 0)], 30, true), None);
  }

  #[test]
  fn a_new_reply_puts_the_line_above_its_thread_wherever_the_list_shows_it() {
    // A space of threads: the reply at 50 belongs to the thread row 1 shows, whose first message is old.
    let sent = [theirs(10, 0), theirs(5, 1), theirs(50, 1), theirs(40, 2)];
    assert_eq!(new_line(&sent, 30, false), Some(NewLine { row: 1, mention: false }));
  }

  #[test]
  fn the_line_says_when_a_new_message_mentions_the_user() {
    let mention = |time, row| Sent { time, own: false, mention: true, row };
    // A mention already read does not count; one past the line does, wherever it is under it.
    assert_eq!(
      new_line(&[mention(10, 0), theirs(20, 1), theirs(30, 2)], 10, false),
      Some(NewLine { row: 1, mention: false })
    );
    assert_eq!(
      new_line(&[theirs(10, 0), theirs(20, 1), mention(30, 2)], 10, false),
      Some(NewLine { row: 1, mention: true })
    );
  }

  /// How many of `replies`, as `(time, own)`, are new past `seen`.
  fn new_of(replies: &[(i64, bool)], seen: i64) -> usize {
    let read = ThreadRead { conversation: seen, local: None };
    new_replies(replies.iter().map(|&(time, own)| Reply { time, own }), read, None)
  }

  #[test]
  fn replies_of_others_past_the_seen_time_are_new() {
    assert_eq!(new_of(&[(10, false), (20, false), (30, false)], 15), 2);
    assert_eq!(new_of(&[(10, false), (20, false)], 0), 2);
  }

  #[test]
  fn the_users_own_reply_moves_the_seen_time_on_and_is_never_new() {
    // Theirs at 20 is past the seen time, but the user replied after it.
    assert_eq!(new_of(&[(10, false), (20, false), (30, true), (40, false)], 15), 1);
    assert_eq!(new_of(&[(10, false), (20, true)], 0), 0);
  }

  #[test]
  fn nothing_past_the_seen_time_is_nothing_new() {
    assert_eq!(new_of(&[(10, false), (20, false)], 20), 0);
    assert_eq!(new_of(&[], 0), 0);
  }

  #[test]
  fn only_newer_replies_extend_the_server_count_and_local_reads_stick() {
    let summary = ThreadSummary { missing: 20, unread: 5, latest: 30 };
    let count = |local, own| {
      let read = ThreadRead { conversation: 30, local };
      let replies = (21..=32).map(|time| Reply { time, own: time == own });
      new_replies(replies, read, Some(&summary))
    };
    assert_eq!(count(None, 0), 7);
    assert_eq!(count(Some(28), 0), 4);
    assert_eq!(count(Some(30), 0), 2);
    assert_eq!(count(Some(32), 0), 0);
    assert_eq!(count(None, 29), 3);
    assert_eq!(count(None, 31), 1);
  }

  #[test]
  fn snapshot_counts_cannot_claim_later_arrivals_or_exceed_the_thread() {
    let read = ThreadRead { conversation: 28, local: None };
    let replies = (21..=32).map(|time| Reply { time, own: false });
    let mut summary = ThreadSummary { missing: 20, unread: 18, latest: 30 };
    assert_eq!(new_replies(replies.clone(), read, Some(&summary)), 20);
    summary.unread = 80;
    assert_eq!(new_replies(replies.clone(), read, Some(&summary)), 32);
    summary.unread = 0;
    assert_eq!(new_replies(replies, read, Some(&summary)), 4);
  }

  #[test]
  fn a_reader_lands_on_the_newest_message_at_or_before_their_read_time() {
    let times = [10, 20, 30];
    // On a message, between two, after the newest, and on the oldest.
    assert_eq!(placed(&times, &[20]), [(1, vec![0])]);
    assert_eq!(placed(&times, &[25]), [(1, vec![0])]);
    assert_eq!(placed(&times, &[99]), [(2, vec![0])]);
    assert_eq!(placed(&times, &[10]), [(0, vec![0])]);
    // Before the oldest, there is nothing they have read here.
    assert_eq!(placed(&times, &[9]), Vec::new());
  }

  #[test]
  fn readers_of_one_message_keep_their_order() {
    let times = [10, 20, 30];
    assert_eq!(placed(&times, &[15, 30, 12, 100]), [(0, vec![0, 2]), (2, vec![1, 3])]);
  }

  #[test]
  fn messages_listed_out_of_time_order_are_still_told_by_time() {
    // The first listed is the newest, as a conversation of threads lists a topic that has just had a reply.
    let times = [30, 10, 20];
    assert_eq!(placed(&times, &[25]), [(2, vec![0])]);
    assert_eq!(placed(&times, &[12]), [(1, vec![0])]);
    assert_eq!(placed(&times, &[30]), [(0, vec![0])]);
    assert_eq!(placed(&times, &[5]), Vec::new());
  }

  #[test]
  fn two_messages_at_one_time_take_the_later_one_in_the_list() {
    assert_eq!(placed(&[20, 20, 10], &[20]), [(1, vec![0])]);
    assert_eq!(placed(&[20, 20, 10], &[19]), [(2, vec![0])]);
  }

  #[test]
  fn nothing_to_land_on_or_nobody_to_land_places_nothing() {
    assert_eq!(placed(&[], &[5]), Vec::new());
    assert_eq!(placed(&[5], &[]), Vec::new());
  }

  #[test]
  fn at_most_four_avatars_show_and_the_earliest_readers_fold_into_the_count() {
    assert_eq!(MAX_SHOWN, 4);
    assert_eq!(shown(&[1, 2, 3]), (&[1, 2, 3][..], 0));
    assert_eq!(shown(&[1, 2, 3, 4]), (&[1, 2, 3, 4][..], 0));
    assert_eq!(shown(&[1, 2, 3, 4, 5, 6]), (&[3, 4, 5, 6][..], 2));
    assert_eq!(shown::<u8>(&[]), (&[][..], 0));
  }

  #[test]
  fn the_tooltip_names_the_readers() {
    assert_eq!(read_by(&["Jordan Park"]), "Read by Jordan Park");
    assert_eq!(read_by(&["Jordan Park", "Riley Brooks"]), "Read by Jordan Park, Riley Brooks");
    // A reader nobody has a name for.
    assert_eq!(read_by(&["Jordan Park", ""]), "Read by Jordan Park, Someone");
  }

  #[test]
  fn a_long_tooltip_counts_the_names_it_leaves_out() {
    let names: Vec<String> = (1..=12).map(|number| format!("Person {number}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_eq!(
      read_by(&names),
      "Read by Person 1, Person 2, Person 3, Person 4, Person 5, Person 6, Person 7, Person 8, Person 9, Person 10 \
       and 2 more"
    );
    assert_eq!(read_by(&names[..10]), format!("Read by {}", names[..10].join(", ")));
    assert_eq!(read_by(&names[..11]), format!("Read by {} and 1 more", names[..10].join(", ")));
  }
}
