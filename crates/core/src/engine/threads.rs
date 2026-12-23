//! Chat lists a starter and the *last* replies. `list_messages` by topic id starts at the other end.
//! Join at the first preview reply, leaving any edits, reactions and new replies from the stream intact.

use std::collections::HashSet;
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};

use super::{Engine, message_parent};
use crate::convert::{self, Users};
use crate::http::request_header;
use crate::model::{GroupId, Message, ThreadSummary};
use crate::proto;

/// The same preview and counts for conversation history and MCP. Chat's total includes the starter.
pub(super) fn append_topic(messages: &mut Vec<Arc<Message>>, topic: &proto::Topic, users: &Users) {
  let mut replies = topic.replies.iter().filter_map(|message| convert::message(message, users));
  let Some(mut starter) = replies.next() else {
    return;
  };
  if !starter.reply
    && let Some(state) = &topic.topic_read_state
    && let Some(total) = state.total_message_count.and_then(|count| usize::try_from(count).ok())
    && total > 1
  {
    let unread = state
      .unread_message_count
      .and_then(|count| usize::try_from(count).ok())
      .unwrap_or_default();
    starter.thread_summary = Some(Box::new(ThreadSummary {
      missing: total.saturating_sub(topic.replies.len()),
      unread: unread.min(total - 1),
      latest: topic
        .replies
        .last()
        .filter(|_| topic.replies.len() > 1)
        .and_then(|message| message.create_time)
        .unwrap_or_else(|| convert::topic_time(topic)),
    }));
  }
  messages.push(Arc::new(starter));
  messages.extend(replies.map(Arc::new));
}

/// Start and server-side message count of a thread that still needs its earlier replies.
pub(super) fn preview(messages: &[Arc<Message>], topic: &str) -> Option<(usize, usize)> {
  let start = messages
    .iter()
    .position(|message| message.topic_id == topic && message.missing_replies() > 0)?;
  let held = messages.get(start..)?;
  let count = held
    .iter()
    .take_while(|message| message.topic_id == topic)
    .filter(|message| !message.pending)
    .count();
  Some((start, held.first()?.missing_replies() + count))
}

/// Only a prefix that meets both ends of the gap belongs here. A refresh may have changed the preview in flight.
pub(super) fn fill_gap(messages: &mut Vec<Arc<Message>>, start: usize, full: &[Arc<Message>]) -> bool {
  let Some(starter) = messages.get(start) else {
    return false;
  };
  let join = starter.missing_replies() + 1;
  let tail = messages
    .get(start + 1)
    .filter(|message| message.topic_id == starter.topic_id && !message.pending);
  if join == 1
    || full
      .first()
      .is_none_or(|head| head.id != starter.id || head.missing_replies() > 0)
    || tail.is_some_and(|tail| full.get(join).is_none_or(|reply| reply.id != tail.id))
  {
    return false;
  }
  let Some(prefix) = full.get(1..join) else {
    return false;
  };
  if !prefix
    .iter()
    .all(|message| message.topic_id == starter.topic_id && !message.pending)
  {
    return false;
  }
  let Some(summary) = messages
    .get_mut(start)
    .and_then(|head| Arc::make_mut(head).thread_summary.as_mut())
  else {
    return false;
  };
  summary.missing = 0;
  // A starter-only preview had no reply timestamp until now.
  if let Some(last) = prefix.last() {
    summary.latest = summary.latest.max(last.time);
  }
  let insert = start + 1;
  messages.splice(insert..insert, prefix.iter().cloned());
  true
}

/// A new conversation page shouldn't shrink a thread the user has already opened.
pub(super) fn keep_expanded(fetched: &mut Vec<Arc<Message>>, held: &[Arc<Message>]) {
  if held.is_empty() {
    return;
  }
  for start in (0..fetched.len()).rev() {
    if let Some(starter) = fetched.get(start).filter(|message| message.missing_replies() > 0)
      && let Some(index) = held.iter().position(|message| message.id == starter.id)
      && let Some(thread) = held.get(index..)
    {
      fill_gap(fetched, start, thread);
    }
  }
}

impl Engine {
  /// A whole thread in send order. Never present a short or unrelated page as the full transcript.
  pub(crate) async fn thread_messages(
    &self,
    group: &GroupId,
    topic: &str,
    expected: usize,
  ) -> Result<Vec<Arc<Message>>> {
    let request = proto::ListMessagesRequest {
      request_header: Some(request_header()),
      parent_id: Some(message_parent(group, topic.to_owned())),
      page_size: Some(i32::try_from(expected).context(tr!("engine.thread_too_large"))?),
    };
    let response: proto::ListMessagesResponse = self.http.api("list_messages", &request).await?;
    let users = self.users();
    let messages: Vec<_> = response
      .messages
      .iter()
      .filter_map(|message| convert::message(message, &users))
      .map(Arc::new)
      .collect();
    check_thread(&messages, group, topic, expected)?;
    Ok(messages)
  }

  pub(super) async fn load_thread(&self, group: &GroupId, topic: &str) -> Result<()> {
    let expected = {
      let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
      let Some((_, count)) = state.histories.get(group).and_then(|history| preview(&history.messages, topic)) else {
        return Ok(());
      };
      count
    };
    let full = self.thread_messages(group, topic, expected).await?;
    let mut state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(history) = state.histories.get_mut(group) else {
      return Ok(());
    };
    let Some((start, _)) = preview(&history.messages, topic) else {
      return Ok(());
    };
    ensure!(fill_gap(&mut history.messages, start, &full), tr!("engine.thread_changed"));
    self.emit_history(group, history, 0);
    self.save_history(group, history);
    drop(state);
    self.settle_held_mention(group);
    Ok(())
  }
}

fn check_thread(messages: &[Arc<Message>], group: &GroupId, topic: &str, expected: usize) -> Result<()> {
  let mut ids = HashSet::with_capacity(messages.len());
  ensure!(
    messages.len() >= expected
      && messages.iter().enumerate().all(|(index, message)| {
        &message.group == group && message.topic_id == topic && message.reply == (index > 0) && ids.insert(&message.id)
      }),
    tr!("engine.incomplete_thread")
  );
  Ok(())
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use super::{append_topic, check_thread, fill_gap, keep_expanded, preview};
  use crate::convert::Users;
  use crate::engine::proto_message_id;
  use crate::model::{GroupId, Message};
  use crate::proto;

  fn group() -> GroupId {
    GroupId::Space("space".into())
  }

  fn thread(total: i32, unread: i64, omitted: i32) -> Vec<Arc<Message>> {
    let topic = proto::Topic {
      replies: (0..=total)
        .filter(|n| *n == 0 || *n > omitted)
        .map(|n| proto::Message {
          id: Some(proto_message_id(&group(), "topic", &format!("post-{n}"))),
          create_time: Some(i64::from(n) + 1),
          is_inline_reply: Some(n > 0),
          ..Default::default()
        })
        .collect(),
      topic_read_state: Some(proto::TopicReadState {
        total_message_count: Some(total + 1),
        unread_message_count: Some(unread),
        ..Default::default()
      }),
      ..Default::default()
    };
    let mut messages = Vec::new();
    append_topic(&mut messages, &topic, &Users::default());
    messages
  }

  #[test]
  fn preview_counts_and_earliest_replies_match_the_full_thread() {
    for (total, unread, missing) in [(40, 0, 20), (54, 18, 16), (19, 1, 0), (21, 21, 0), (25, 0, 5), (30, 5, 5)] {
      let mut messages = thread(total, unread, missing);
      let summary = messages.first().unwrap().thread_summary.as_ref().unwrap();
      let expected = usize::try_from(total + 1).unwrap();
      assert_eq!(summary.missing + messages.len(), expected);
      assert_eq!(summary.unread, usize::try_from(unread).unwrap());
      let full = thread(total, unread, 0);
      if missing > 0 {
        assert_eq!(preview(&messages, "topic"), Some((0, expected)));
        assert!(fill_gap(&mut messages, 0, &full));
      }
      assert_eq!(messages, full);
      assert_eq!(preview(&messages, "topic"), None);
    }
  }

  #[test]
  fn loading_earlier_replies_keeps_stream_edits_and_pending_messages() {
    let mut messages = thread(25, 0, 5);
    let mut arrived = thread(26, 1, 0);
    Arc::make_mut(messages.last_mut().unwrap()).text = "Updated".into();
    messages.push(arrived.pop().unwrap());
    let mut pending = thread(27, 0, 0).pop().unwrap();
    Arc::make_mut(&mut pending).pending = true;
    messages.push(pending);
    assert_eq!(preview(&messages, "topic"), Some((0, 27)));
    assert!(fill_gap(&mut messages, 0, &arrived));
    assert_eq!(messages.get(25).unwrap().text, "Updated");
    assert_eq!(messages.get(26).unwrap().id, "post-26");
    assert!(messages.get(27).unwrap().pending);
  }

  #[test]
  fn refresh_reuses_only_a_prefix_that_joins_the_new_preview() {
    let mut page = thread(30, 5, 5);
    keep_expanded(&mut page, &thread(25, 0, 5));
    assert_eq!(preview(&page, "topic"), Some((0, 31)));
    keep_expanded(&mut page, &thread(25, 0, 0));
    assert_eq!(page, thread(30, 5, 0));
  }

  #[test]
  fn a_starter_alone_can_expand_before_the_next_topic() {
    let mut page = thread(25, 0, 25);
    let mut next = thread(0, 0, 0).pop().unwrap();
    Arc::make_mut(&mut next).topic_id = "next".into();
    page.push(next);
    let full = thread(25, 0, 0);
    assert!(fill_gap(&mut page, 0, &full));
    assert_eq!(&page[..26], full);
    assert_eq!(page.last().unwrap().topic_id, "next");
  }

  #[test]
  fn another_thread_or_a_short_page_cannot_fill_the_gap() {
    let mut page = thread(40, 0, 20);
    let mut full = thread(40, 0, 0);
    assert!(check_thread(&full, &group(), "topic", 41).is_ok());
    assert!(check_thread(&full, &group(), "other", 41).is_err());
    assert!(check_thread(&page, &group(), "topic", 41).is_err());
    Arc::make_mut(full.get_mut(21).unwrap()).id = "post-30".into();
    assert!(check_thread(&full, &group(), "topic", 41).is_err());
    assert!(!fill_gap(&mut page, 0, &full));
    assert_eq!(preview(&page, "topic"), Some((0, 41)));
  }
}
