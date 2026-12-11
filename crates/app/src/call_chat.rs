//! The chat of a Meet call, kept up from the messages the call tells of.

use std::ops::Range;

use gpui_kit::SharedString;

/// One message of the call's chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
  /// Meet's name for the message, which tells a message that arrives twice.
  name: String,
  /// Empty for the user's own messages.
  pub sender: SharedString,
  /// The time it was written, as the app writes times.
  pub time: SharedString,
  pub text: SharedString,
  /// The links in `text`: where each one is, in bytes, and the address it opens.
  pub links: Vec<(Range<usize>, SharedString)>,
}

/// The web addresses in `text`: each from its `http://` or `https://` to the next space, without the punctuation
/// a sentence puts after it.
fn links(text: &str) -> Vec<(Range<usize>, SharedString)> {
  let mut links = Vec::new();
  let mut from = 0;
  while let Some(found) = ["https://", "http://"]
    .iter()
    .filter_map(|scheme| text.get(from..)?.find(scheme).map(|at| (from + at, scheme.len())))
    .min()
  {
    let (start, scheme) = found;
    let rest = text.get(start..).unwrap_or_default();
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let address = rest
      .get(..end)
      .unwrap_or_default()
      .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '"', '\'']);
    // A scheme with nothing after it is not an address.
    if address.len() > scheme {
      links.push((start..start + address.len(), address.to_string().into()));
    }
    from = start + end.max(scheme);
  }
  links
}

/// The call's chat, oldest message first.
#[derive(Default)]
pub struct Chat {
  pub messages: Vec<ChatMessage>,
}

impl Chat {
  /// Adds a message, unless it is there already: Meet can tell of one twice. `sender` is empty for the user's
  /// own. Says whether it was new.
  pub fn push(&mut self, name: &str, sender: &str, time: String, text: &str) -> bool {
    if self.messages.iter().any(|message| message.name == name) {
      return false;
    }
    let text = text.trim_end();
    self.messages.push(ChatMessage {
      name: name.into(),
      sender: sender.to_string().into(),
      time: time.into(),
      text: text.to_string().into(),
      links: links(text),
    });
    true
  }

  /// How many messages from other people came after the first `seen` ones.
  pub fn unread(&self, seen: usize) -> usize {
    self
      .messages
      .iter()
      .skip(seen)
      .filter(|message| !message.sender.is_empty())
      .count()
  }
}

#[cfg(test)]
mod tests {
  use super::{Chat, links};

  fn chat() -> Chat {
    let mut chat = Chat::default();
    assert!(chat.push("messages/1", "Riley Brooks", "6:12 PM".into(), "hello"));
    assert!(chat.push("messages/2", "", "6:12 PM".into(), "hi\nthere \n"));
    assert!(chat.push("messages/3", "Riley Brooks", "6:13 PM".into(), "notes: https://example.com/é."));
    chat
  }

  #[test]
  fn a_message_told_twice_is_there_once() {
    let mut chat = chat();
    assert!(!chat.push("messages/2", "", "6:12 PM".into(), "hi\nthere"));
    assert_eq!(chat.messages.len(), 3);
    assert_eq!(chat.messages[1].text, "hi\nthere");
  }

  #[test]
  fn links_are_found_by_their_bytes() {
    let chat = chat();
    let message = &chat.messages[2];
    assert_eq!(message.links.len(), 1);
    let (range, address) = &message.links[0];
    assert_eq!(&message.text[range.clone()], "https://example.com/é");
    assert_eq!(address, "https://example.com/é");
    let found = links("see http://a.example/x, then (https://b.example) and https:// alone");
    let addresses: Vec<_> = found.iter().map(|(_, address)| address.as_ref()).collect();
    assert_eq!(addresses, ["http://a.example/x", "https://b.example"]);
    assert_eq!(links("javascript:alert(1) ftp://x"), []);
  }

  #[test]
  fn unread_counts_only_the_others() {
    let chat = chat();
    assert_eq!(chat.unread(0), 2);
    assert_eq!(chat.unread(1), 1);
    assert_eq!(chat.unread(3), 0);
    assert_eq!(Chat::default().unread(0), 0);
  }
}
