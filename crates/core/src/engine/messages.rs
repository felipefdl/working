//! What one message, or the read state of a conversation, can be changed by: send (with a quote in reply or a
//! forward), edit, delete, react, star, press a card button, post a meeting, and mark read or unread. Each is one
//! method that `Command` and the MCP tools both call, so the wire request, the refusals, and the change shown at once
//! are the same whoever asked. A method that shows its change before the server answers does that when it is called,
//! and returns the request as a future: the change shows in the order the commands came.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};

use super::{
  Carried, Engine, click_card_request, local_attachment, now_micros, proto_message_id, reaction_request, star_request,
};
use crate::convert;
use crate::http::request_header;
use crate::markup::{self, Parsed};
use crate::model::{
  CardAction, Chip, ChipKind, GroupId, Message, Micros, Quote, QuoteOrigin, Quoting, Reaction, toggle_reaction,
};
use crate::proto;

/// What a write answers under `WORKING_READONLY=1`.
const READ_ONLY: &str = "Working runs in read-only mode";

impl Carried {
  /// Quote in reply: `message`, of the conversation the new message goes to.
  pub(crate) const fn reply(message: Arc<Message>, group: GroupId) -> Self {
    Self { message, group, forward: false }
  }

  /// Forward: `message`, of the conversation `group`.
  pub(crate) const fn forward(message: Arc<Message>, group: GroupId) -> Self {
    Self { message, group, forward: true }
  }

  /// What `quote` carries on a new message in `destination`, whether or not `held` still finds that message.
  pub(super) fn of(
    quote: &Quoting,
    destination: &GroupId,
    held: impl FnOnce(&GroupId, &str) -> Option<Arc<Message>>,
  ) -> Self {
    let message = quote.message(destination, held);
    match quote {
      Quoting::Reply(_) => Self::reply(message, destination.clone()),
      Quoting::Forward(_) => {
        let source = message.group.clone();
        Self::forward(message, source)
      },
    }
  }
}

impl Engine {
  /// A message held in memory for a conversation: by its id, else the first message of the topic of that id.
  pub(crate) fn message(&self, group: &GroupId, reference: &str) -> Option<Arc<Message>> {
    let state = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let messages = &state.histories.get(group)?.messages;
    messages
      .iter()
      .find(|message| message.id == reference)
      .or_else(|| messages.iter().find(|message| !message.reply && message.topic() == reference))
      .cloned()
  }

  /// Sends a message, shown at once like one typed in the app; the future uploads the files and sends it. Its text is
  /// read for Google Chat's markers, `chips` are the mentions in it, and `carried` is the message it quotes in reply
  /// or forwards. A forward goes out only as a new message, never in a thread.
  pub(crate) fn send(
    self: &Arc<Self>,
    group: GroupId,
    topic_id: Option<String>,
    text: &str,
    chips: &[Chip],
    carried: Option<Carried>,
    files: Vec<PathBuf>,
  ) -> impl Future<Output = Result<()>> + Send + 'static {
    let engine = Arc::clone(self);
    let refused = if self.readonly {
      Some(READ_ONLY)
    } else if topic_id.is_some() && carried.as_ref().is_some_and(|carried| carried.forward) {
      Some(tr!("engine.forward_new"))
    } else {
      None
    };
    let typed = markup::parse(text, chips);
    let pending = refused.is_none().then(|| {
      let shown = carried.as_ref().map(|carried| Quote {
        sender_name: carried.message.sender_name.clone(),
        text: carried.message.text.clone(),
        forwarded_from: carried.forward.then(|| self.group_name(&carried.group)).flatten(),
        origin: (!carried.forward).then(|| QuoteOrigin {
          message_id: carried.message.id.clone(),
          time: Some(carried.message.time),
        }),
      });
      let attached = files.iter().map(|path| local_attachment(path)).collect();
      self.add_pending(&group, topic_id.as_deref(), super::PendingBody::Typed(&typed), shown, attached)
    });
    async move {
      if let Some(refused) = refused {
        bail!(refused);
      }
      let pending = pending.flatten().ok_or_else(|| anyhow!(tr!("engine.account_loading")))?;
      let result = async {
        let uploads = engine.upload_files(&group, files).await?;
        engine
          .send_message(&group, topic_id.as_deref(), &typed, carried.as_ref(), uploads, &pending)
          .await
      }
      .await;
      if result.is_err() {
        engine.fail_pending(&group, &pending);
      }
      result
    }
  }

  /// Replaces the text of `original`, one of the user's own messages. `text` is read for markers against the
  /// original's formatting (`markup::reparse`), `chips` are its mentions. The new text shows at once; the server's
  /// answer brings the final message, and a failure puts the old one back.
  pub(crate) fn edit(
    self: &Arc<Self>,
    group: GroupId,
    original: Arc<Message>,
    text: &str,
    mut chips: Vec<Chip>,
  ) -> impl Future<Output = Result<()>> + Send + 'static {
    let engine = Arc::clone(self);
    let typed = (!self.readonly).then(|| {
      // A composer refills the mentions of the message from its spans, which do not say who is an app.
      let users = self.users();
      for chip in &mut chips {
        if let ChipKind::Mention { user_id, bot } = &mut chip.kind {
          *bot = *bot || users.get(user_id.as_str()).is_some_and(|user| user.is_bot);
        }
      }
      let typed = markup::reparse(&original.text, &original.spans, text, &chips);
      let mut edited = (*original).clone();
      edited.text.clone_from(&typed.text);
      edited.notice = None;
      edited.spans = convert::pending_spans(&typed);
      edited.edited = true;
      self.upsert_message(Arc::new(edited), None);
      typed
    });
    async move {
      let Some(typed) = typed else { bail!(READ_ONLY) };
      let request = edit_request(&group, &original, typed);
      let result = engine.http.api::<_, proto::EditMessageResponse>("edit_message", &request).await;
      let answered = result.as_ref().ok().and_then(|response| response.message.as_ref());
      let converted = answered.and_then(|message| convert::message(message, &engine.users()));
      match converted {
        Some(message) => engine.upsert_message(Arc::new(message), None),
        None if result.is_err() => engine.upsert_message(original, None),
        None => {},
      }
      result.map(|_| ())
    }
  }

  /// Deletes `message`, one of the user's own, for everyone. It leaves the conversation once the server agrees.
  pub(crate) async fn delete(&self, group: &GroupId, message: &Message) -> Result<()> {
    if self.readonly {
      bail!(READ_ONLY);
    }
    let request = proto::DeleteMessageRequest {
      request_header: Some(request_header()),
      message_id: Some(proto_message_id(group, &message.topic_id, &message.id)),
    };
    self
      .http
      .api::<_, proto::DeleteMessageResponse>("delete_message", &request)
      .await?;
    self.remove_message(group, &message.id);
    Ok(())
  }

  /// Adds or takes back the user's `reaction`, shown at once and put back when the server refuses it. A custom emoji
  /// Google Chat could not be told of is refused before anything shows.
  pub(crate) fn react(
    self: &Arc<Self>,
    group: GroupId,
    topic_id: String,
    message_id: String,
    reaction: Reaction,
    add: bool,
  ) -> impl Future<Output = Result<()>> + Send + 'static {
    let engine = Arc::clone(self);
    let request = if self.readonly {
      Err(anyhow!(READ_ONLY))
    } else {
      reaction_request(&group, topic_id, message_id.clone(), &reaction, add)
    };
    if request.is_ok() {
      self.change_reactions(&group, &message_id, |held| toggle_reaction(held, &reaction, true, add));
    }
    async move {
      let request = request?;
      let result = engine
        .http
        .api::<_, proto::UpdateReactionResponse>("update_reaction", &request)
        .await;
      if result.is_err() {
        engine.change_reactions(&group, &message_id, |held| toggle_reaction(held, &reaction, true, !add));
      }
      result.map(|_| ())
    }
  }

  /// Stars or unstars a message, shown at once and put back when the server refuses it.
  pub(crate) fn star(
    self: &Arc<Self>,
    group: GroupId,
    topic_id: String,
    message_id: String,
    starred: bool,
  ) -> impl Future<Output = Result<()>> + Send + 'static {
    let engine = Arc::clone(self);
    let refused = self.readonly;
    if !refused {
      self.apply_star(&group, &message_id, starred);
    }
    async move {
      if refused {
        bail!(READ_ONLY);
      }
      let endpoint = if starred {
        "apply_message_label"
      } else {
        "remove_message_label"
      };
      let request = star_request(&group, &topic_id, &message_id)?;
      let result = engine.http.api_json(endpoint, &request).await.map(|_| ());
      if result.is_err() {
        engine.apply_star(&group, &message_id, !starred);
      }
      result
    }
  }

  /// Presses a card button that calls its app back with `action`. The app answers by updating the message or posting
  /// a new one.
  pub(crate) async fn click_card(
    &self,
    group: &GroupId,
    topic_id: &str,
    message_id: &str,
    card_id: &str,
    action: &CardAction,
  ) -> Result<()> {
    if self.readonly {
      bail!(READ_ONLY);
    }
    let request = click_card_request(group, topic_id, message_id, card_id, action);
    self.http.api_json("click_card", &request).await.map(|_| ())
  }

  /// Creates a Google Meet meeting and posts its link in the conversation, a status line showing at once. Answers
  /// the meeting's link when the posted message carries one.
  pub(crate) fn post_meet(
    self: &Arc<Self>,
    group: GroupId,
  ) -> impl Future<Output = Result<Option<String>>> + Send + 'static {
    let engine = Arc::clone(self);
    let pending =
      (!self.readonly).then(|| self.add_pending(&group, None, super::PendingBody::StartingMeeting, None, Vec::new()));
    async move {
      let Some(pending) = pending else {
        bail!(READ_ONLY)
      };
      let pending = pending.ok_or_else(|| anyhow!(tr!("engine.account_loading")))?;
      let result = engine.start_meet(&group, &pending).await;
      if result.is_err() {
        engine.fail_pending(&group, &pending);
      }
      result
    }
  }

  /// Marks a conversation read up to now, at once; the future clears a mark set with "Mark as unread" (it stays until
  /// cleared on its own) and sends the read state. Nothing goes out for a conversation that is not held.
  pub(crate) fn mark_read(self: &Arc<Self>, group: GroupId) -> impl Future<Output = Result<()>> + Send + 'static {
    let engine = Arc::clone(self);
    let time = now_micros();
    let changed = !self.readonly
      && self.update_group(&group, |group| {
        group.unread = false;
        group.last_read_time = time;
      });
    let marked = if changed {
      self.marked_unread(&group)
    } else {
      0
    };
    if marked > 0 {
      self.set_marked_unread(&group, 0);
    }
    let refused = self.readonly;
    async move {
      if refused {
        bail!(READ_ONLY);
      }
      if !changed {
        return Ok(());
      }
      let cleared = if marked > 0 {
        let cleared = engine.set_mark_as_unread(&group, 0).await;
        if cleared.is_err() {
          engine.set_marked_unread(&group, marked);
        }
        cleared
      } else {
        Ok(())
      };
      let request = proto::MarkGroupReadstateRequest {
        request_header: Some(request_header()),
        id: Some(convert::proto_group_id(&group)),
        last_read_time: Some(time),
      };
      let result = engine
        .http
        .api::<_, proto::MarkGroupReadstateResponse>("mark_group_readstate", &request)
        .await;
      cleared.and(result.map(|_| ()))
    }
  }

  /// Marks a conversation unread from the message sent at `from` on (`None`: the newest message), at once; a failure
  /// puts the read cursor and the mark back.
  pub(crate) fn mark_unread(
    self: &Arc<Self>,
    group: GroupId,
    from: Option<Micros>,
  ) -> impl Future<Output = Result<()>> + Send + 'static {
    let engine = Arc::clone(self);
    let refused = self.readonly;
    let before = self.group(&group).filter(|_| !refused);
    let marked = self.marked_unread(&group);
    let time = before.as_ref().map(|before| {
      let time = from.unwrap_or_else(|| before.snippet.as_ref().map_or(before.sort_time, |snippet| snippet.time));
      self.set_marked_unread(&group, time);
      self.update_group(&group, |group| {
        group.unread = true;
        group.last_read_time = convert::marked_cursor(group.last_read_time, time);
      });
      time
    });
    async move {
      if refused {
        bail!(READ_ONLY);
      }
      let (Some(before), Some(time)) = (before, time) else {
        bail!("the conversation is not loaded");
      };
      let result = engine.set_mark_as_unread(&group, time).await;
      if result.is_err() {
        engine.set_marked_unread(&group, marked);
        // The cursor goes back first, then the mark as it was, which a cursor moving on would drop.
        engine.update_group(&group, |group| group.last_read_time = before.last_read_time);
        engine.update_group(&group, |group| {
          group.unread = before.unread;
          group.mentioned = before.mentioned;
          group.unread_kinds = before.unread_kinds;
        });
      }
      result
    }
  }
}

/// The request that replaces the text of `original`, a message of `group`, with `typed`.
fn edit_request(group: &GroupId, original: &Message, typed: Parsed) -> proto::EditMessageRequest {
  let (text_body, annotations) = convert::edited_body(typed);
  proto::EditMessageRequest {
    request_header: Some(request_header()),
    id: Some(proto_message_id(group, &original.topic_id, &original.id)),
    annotations,
    text_body: Some(text_body),
    message_info: Some(proto::MessageInfo {
      accept_format_annotations: Some(true),
      ..Default::default()
    }),
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use prost::Message as _;

  use super::{Carried, edit_request, proto_message_id};
  use crate::convert::{self, Users};
  use crate::engine::wire_message_info;
  use crate::markup::{as_typed, reparse};
  use crate::model::{Chip, ChipKind, GroupId, Message, Quoting, SpanKind};
  use crate::proto;
  use crate::proto::message_info::reply_to::QuoteType;

  const MENTION: &str = "@Riley Brooks";

  fn space() -> GroupId {
    GroupId::Space("launch".into())
  }

  /// A custom emoji as Chat annotates it, at the UTF-16 offset `start`.
  fn emoji(start: i32, name: &str) -> proto::Annotation {
    proto::Annotation {
      r#type: Some(proto::AnnotationType::CustomEmoji as i32),
      start_index: Some(start),
      length: Some(1),
      unique_id: Some(format!("annotation-{name}")),
      custom_emoji_metadata: Some(proto::CustomEmojiMetadata {
        custom_emoji: Some(proto::CustomEmoji {
          uuid: Some(format!("uuid-{name}")),
          shortcode: Some(format!(":{name}:")),
          blob_id: Some(format!("blob-{name}")),
          read_token: Some(format!("token-{name}")),
          content_type: Some("image/png".into()),
          ..Default::default()
        }),
      }),
      ..Default::default()
    }
  }

  fn received(text: &str, annotations: Vec<proto::Annotation>) -> Message {
    let wire = proto::Message {
      id: Some(proto_message_id(&space(), "topic-1", "message-1")),
      text_body: Some(text.into()),
      annotations,
      ..Default::default()
    };
    convert::message(&wire, &Users::default()).expect("the message")
  }

  /// The text and annotations the server decodes after `original` is changed to `text`, any `MENTION` in it a mention.
  fn sent(original: &Message, text: &str) -> (String, Vec<proto::Annotation>) {
    let chips: Vec<Chip> = text
      .match_indices(MENTION)
      .map(|(start, name)| Chip {
        range: start..start + name.len(),
        kind: ChipKind::Mention { user_id: "riley".into(), bot: false },
      })
      .collect();
    let typed = reparse(&original.text, &original.spans, text, &chips);
    let bytes = edit_request(&space(), original, typed).encode_to_vec();
    let request = proto::EditMessageRequest::decode(bytes.as_slice()).expect("the request");
    (request.text_body.unwrap_or_default(), request.annotations)
  }

  /// The kind, start, and length of each annotation.
  fn places(annotations: &[proto::Annotation]) -> Vec<(i32, i32, i32)> {
    annotations
      .iter()
      .map(|annotation| {
        (
          annotation.r#type.unwrap_or_default(),
          annotation.start_index.unwrap_or_default(),
          annotation.length.unwrap_or_default(),
        )
      })
      .collect()
  }

  #[test]
  fn an_edit_sends_the_custom_emoji_back_as_they_came() {
    let original = received("🔥 \u{FFFD} é \u{FFFD} @Riley Brooks", vec![emoji(3, "ship"), emoji(7, "ship")]);
    assert_eq!(original.text, "🔥 :ship: é :ship: @Riley Brooks");
    let (text, annotations) = sent(&original, "😀🔥 *so* :ship: é :ship: @Riley Brooks, go");
    assert_eq!(text, "😀🔥 so \u{FFFD} é \u{FFFD} @Riley Brooks, go");
    let (mention, format) = (
      proto::AnnotationType::UserMention as i32,
      proto::AnnotationType::FormatData as i32,
    );
    assert_eq!(places(&annotations[..2]), [(mention, 14, 13), (format, 5, 2)]);
    assert_eq!(annotations[2..], [emoji(8, "ship"), emoji(12, "ship")]);
  }

  #[test]
  fn an_edit_of_an_unchanged_message_sends_the_same_body() {
    let wire = vec![emoji(0, "ship"), emoji(1, "big_ship")];
    let original = received("\u{FFFD}\u{FFFD} é", wire.clone());
    let typed = as_typed(&original.text, &original.spans).text;
    assert_eq!(typed, ":ship::big_ship: é");
    assert_eq!(sent(&original, &typed), ("\u{FFFD}\u{FFFD} é".to_string(), wire));
  }

  #[test]
  fn a_changed_or_removed_shortcode_takes_its_image_with_it() {
    let original = received("\u{FFFD} \u{FFFD} ok", vec![emoji(0, "ship"), emoji(2, "tada-cat")]);
    assert_eq!(
      sent(&original, ":shop: :tada-cat: ok"),
      (":shop: \u{FFFD} ok".to_string(), vec![emoji(7, "tada-cat")])
    );
    assert_eq!(
      sent(&original, "é :tada-cat: ok"),
      ("é \u{FFFD} ok".to_string(), vec![emoji(2, "tada-cat")])
    );
    assert_eq!(sent(&original, "ok"), ("ok".to_string(), Vec::new()));
  }

  #[test]
  fn an_emoji_without_an_image_or_a_shortcode_still_goes_back() {
    let mut bare = emoji(0, "ship");
    bare.custom_emoji_metadata = Some(proto::CustomEmojiMetadata {
      custom_emoji: Some(proto::CustomEmoji {
        uuid: Some("uuid-ship".into()),
        ..Default::default()
      }),
    });
    let original = received("\u{FFFD} go", vec![bare.clone()]);
    assert_eq!(original.text, "\u{FFFD} go");
    assert_eq!(sent(&original, "\u{FFFD} go now"), ("\u{FFFD} go now".to_string(), vec![bare]));
  }

  #[test]
  fn a_quote_or_forward_goes_out_after_its_message_left_the_history() {
    let mut old = received("Launch moves to Tuesday.", Vec::new());
    old.update_time = 1_700_000_000_000_000;
    let old = Arc::new(old);
    let elsewhere = GroupId::Dm("riley".into());
    for (quote, destination, kind) in [
      (Quoting::Reply(Arc::clone(&old)), space(), QuoteType::Reply),
      (Quoting::Forward(Arc::clone(&old)), elsewhere, QuoteType::Forward),
    ] {
      let carried = Carried::of(&quote, &destination, |source, id| {
        assert_eq!((source, id), (&space(), "message-1"));
        None
      });
      let reply_to = wire_message_info(&destination, Some(&carried)).reply_to.expect("the quote");
      assert_eq!(reply_to.id, Some(proto_message_id(&space(), "topic-1", "message-1")));
      assert_eq!(reply_to.last_update_time_micros, Some(old.update_time));
      assert_eq!(reply_to.r#type, Some(kind as i32));
    }
  }

  #[test]
  fn a_quote_names_the_held_copy_of_its_message() {
    let picked = Arc::new(received("Launch moves to Tuesday.", Vec::new()));
    let mut newer = (*picked).clone();
    newer.update_time = 1_700_000_100_000_000;
    let newer = Arc::new(newer);
    let carried = Carried::of(&Quoting::Reply(picked), &space(), |_, _| Some(Arc::clone(&newer)));
    let reply_to = wire_message_info(&space(), Some(&carried)).reply_to.expect("the quote");
    assert_eq!(reply_to.last_update_time_micros, Some(newer.update_time));
  }

  #[test]
  fn the_cache_keeps_the_emoji_and_reads_one_saved_without_it() {
    let original = received("\u{FFFD} go", vec![emoji(0, "ship")]);
    let json = serde_json::to_string(&original).expect("json");
    let cached: Message = serde_json::from_str(&json).expect("the cached message");
    assert_eq!(
      sent(&cached, "é :ship: go"),
      ("é \u{FFFD} go".to_string(), vec![emoji(2, "ship")])
    );
    let kind: SpanKind =
      serde_json::from_str(r#"{"CustomEmoji":{"url":"","shortcode":":ship:"}}"#).expect("the older span");
    assert!(matches!(kind, SpanKind::CustomEmoji { wire: None, .. }));
  }
}
