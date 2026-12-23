//! Disk cache in [`crate::cache_dir`]: what makes a cold start and a first click paint without the network.
#![allow(
  clippy::unused_self,
  reason = "read/write stay methods so call sites stay on Cache"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::model::{ChatNotice, Group, GroupId, GroupName, MailThread, Message, Micros, SearchHit, Shortcut, User};

/// Bytes of images and downloads kept; the ones used longest ago go first.
const IMAGE_BUDGET: u64 = 512 * 1024 * 1024;

/// Older caches mixed generated English with user data. Never guess which strings were labels.
#[derive(Serialize, Deserialize)]
enum Record<T> {
  V2(T),
}

#[derive(Default, Serialize, Deserialize)]
pub struct WorldCache {
  pub me: Option<User>,
  pub users: Vec<User>,
  pub groups: Vec<Group>,
  /// XSRF token with the Unix second it was read, to skip the bootstrap request on the next start.
  pub xsrf: Option<(String, u64)>,
  /// The sidebar's sections in the user's order, as last read.
  #[serde(default)]
  pub sidebar: Vec<crate::convert::Roster>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct HistoryCache {
  pub messages: Vec<Arc<Message>>,
  pub reached_start: bool,
  /// Sort time of the oldest topic held: where the next older page starts.
  #[serde(default)]
  pub anchor: Micros,
}

/// The inbox's newest threads as last loaded, shown at once while Gmail answers.
#[derive(Default, Serialize, Deserialize)]
pub struct MailCache {
  pub threads: Vec<MailThread>,
  /// Gmail has older threads than these.
  pub more: bool,
}

#[derive(Clone)]
pub struct Cache {
  dir: PathBuf,
  /// SHA-1 of the conversation list last written, without the token's read time. Held while `world.json` is
  /// written, so two writes never overlap.
  world_written: Arc<Mutex<Option<[u8; 20]>>>,
}

impl Cache {
  pub fn open() -> Self {
    let dir = crate::cache_dir();
    let _ = std::fs::create_dir_all(dir.join("history"));
    let _ = std::fs::create_dir_all(dir.join("img"));
    Self {
      dir,
      world_written: Arc::new(Mutex::new(None)),
    }
  }

  fn read<T: for<'de> Deserialize<'de>>(&self, path: PathBuf) -> Option<T> {
    let Record::V2(value) = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(value)
  }

  /// Writes through a temporary file so a crash never leaves a half-written cache. True when the file is in place.
  fn write<T: Serialize>(&self, path: &Path, value: &T) -> bool {
    serde_json::to_vec(&Record::V2(value)).is_ok_and(|bytes| self.write_bytes(path, &bytes))
  }

  /// Writes through a temporary file of its own, so writers of the same file never share one and a reader sees the
  /// old file or the new one, never part of one.
  fn write_bytes(&self, path: &Path, bytes: &[u8]) -> bool {
    let temporary = path.with_extension(format!("{:016x}.tmp", rand::random::<u64>()));
    if std::fs::write(&temporary, bytes).is_err() {
      let _ = std::fs::remove_file(&temporary);
      return false;
    }
    if std::fs::rename(&temporary, path).is_err() {
      let _ = std::fs::remove_file(&temporary);
      return false;
    }
    true
  }

  pub fn world(&self) -> WorldCache {
    self.world_for(crate::language::tag())
  }

  fn world_for(&self, locale: &str) -> WorldCache {
    let mut world: WorldCache = self.read(self.dir.join("world.json")).unwrap_or_default();
    for group in &mut world.groups {
      if let Some(name) = group.name_source.label(locale) {
        group.name = name;
      }
      if let Some(snippet) = &mut group.snippet
        && let Some(notice) = &snippet.notice
      {
        snippet.text = notice.text(locale);
      }
    }
    world
  }

  /// Saves the conversation list unless it is what was saved last. People and conversations go in id order, and the
  /// token's read time is left out of the comparison, so an unchanged list is never written again.
  pub fn save_world(&self, mut world: WorldCache) {
    world.users.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    world.groups.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    for group in &mut world.groups {
      if matches!(group.name_source, GroupName::SingleParticipant(_) | GroupName::Unknown) {
        group.name.clear();
      }
      if let Some(snippet) = &mut group.snippet
        && let Some(notice) = &snippet.notice
      {
        if matches!(**notice, ChatNotice::StartingMeeting) {
          group.snippet = None;
        } else {
          snippet.text.clear();
        }
      }
    }
    let mut written = self.world_written.lock().unwrap_or_else(PoisonError::into_inner);
    let read_at = world.xsrf.as_mut().map(|(_, read_at)| std::mem::take(read_at));
    let Ok(unstamped) = serde_json::to_vec(&world) else {
      return;
    };
    let fingerprint = sha1_smol::Sha1::from(&unstamped).digest().bytes();
    if *written == Some(fingerprint) {
      return;
    }
    if let (Some((_, slot)), Some(read_at)) = (world.xsrf.as_mut(), read_at) {
      *slot = read_at;
    }
    if self.write(&self.dir.join("world.json"), &world) {
      *written = Some(fingerprint);
    }
  }

  pub fn history(&self, group: &GroupId) -> Option<HistoryCache> {
    self.history_for(group, crate::language::tag())
  }

  fn history_for(&self, group: &GroupId, locale: &str) -> Option<HistoryCache> {
    let mut history: HistoryCache = self.read(self.dir.join("history").join(format!("{}.json", group.key())))?;
    for message in &mut history.messages {
      if let Some(notice) = &message.notice {
        let text = notice.text(locale);
        Arc::make_mut(message).text = text;
      }
    }
    Some(history)
  }

  pub fn save_history(&self, group: &GroupId, mut history: HistoryCache) {
    // The snapshot shares ordinary messages with the live history. Only generated lines need a private copy.
    for message in &mut history.messages {
      if message.notice.is_some() {
        Arc::make_mut(message).text.clear();
      }
    }
    let _ = self.write(&self.dir.join("history").join(format!("{}.json", group.key())), &history);
  }

  fn shortcut_path(&self, shortcut: Shortcut) -> PathBuf {
    self.dir.join(match shortcut {
      Shortcut::Mentions => "mentions.json",
      Shortcut::Starred => "starred.json",
    })
  }

  /// The newest page of a shortcut's messages, as last loaded.
  pub fn shortcut(&self, shortcut: Shortcut) -> Option<Vec<SearchHit>> {
    self.read(self.shortcut_path(shortcut))
  }

  pub fn save_shortcut(&self, shortcut: Shortcut, hits: &[SearchHit]) {
    let _ = self.write(&self.shortcut_path(shortcut), &hits);
  }

  /// The inbox as last loaded.
  pub fn mail(&self) -> Option<MailCache> {
    self.read(self.dir.join("mail.json"))
  }

  pub fn save_mail(&self, mail: &MailCache) {
    let _ = self.write(&self.dir.join("mail.json"), mail);
  }

  /// Where a URL's bytes are kept: named by the SHA-1 of the URL, the same on every build.
  fn image_path(&self, url: &str) -> PathBuf {
    self.dir.join("img").join(sha1_smol::Sha1::from(url).digest().to_string())
  }

  pub fn image(&self, url: &str) -> Option<Vec<u8>> {
    let path = self.image_path(url);
    let bytes = std::fs::read(&path).ok()?;
    // A read counts as a use: `trim_images` goes by modification time.
    if let Ok(file) = std::fs::File::options().append(true).open(&path) {
      let _ = file.set_modified(SystemTime::now());
    }
    Some(bytes)
  }

  pub fn save_image(&self, url: &str, bytes: &[u8]) {
    let _ = self.write_bytes(&self.image_path(url), bytes);
  }

  /// Removes the images used longest ago until the rest fit in `IMAGE_BUDGET`. A 16-digit name is not a key this
  /// cache makes, so no read finds that file: it goes too.
  pub fn trim_images(&self) {
    let Ok(entries) = std::fs::read_dir(self.dir.join("img")) else {
      return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
      let Ok(metadata) = entry.metadata() else {
        continue;
      };
      if !metadata.is_file() {
        continue;
      }
      if entry.file_name().len() == 16 {
        let _ = std::fs::remove_file(entry.path());
        continue;
      }
      files.push((metadata.modified().unwrap_or(UNIX_EPOCH), metadata.len(), entry.path()));
    }
    files.sort_unstable_by_key(|file| std::cmp::Reverse(file.0));
    let mut kept: u64 = 0;
    for (_, size, path) in files {
      kept = kept.saturating_add(size);
      if kept > IMAGE_BUDGET {
        let _ = std::fs::remove_file(path);
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{Cache, HistoryCache, WorldCache};
  use crate::convert::{self, Users};
  use crate::model::{Group, GroupId, Snippet, User};
  use crate::proto;
  use std::sync::{Arc, Mutex};

  fn cache(case: &str) -> Cache {
    let dir = std::env::temp_dir().join(format!("working-cache-{case}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("history")).unwrap();
    Cache {
      dir,
      world_written: Arc::new(Mutex::new(None)),
    }
  }

  fn conversation() -> Group {
    let user = User {
      id: "u".into(),
      name: "João".into(),
      ..User::default()
    };
    let item = proto::WorldItemLite {
      group_id: Some(convert::proto_group_id(&GroupId::Space("room".into()))),
      name_users: Some(proto::NameUsers {
        name_user_ids: vec![proto::UserId {
          id: Some(user.id.clone()),
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    };
    let users = Users::from([(user.id.clone(), user)]);
    convert::group(&item, "me", &users, &[]).unwrap()
  }

  fn wire(group: &GroupId, id: &str) -> proto::Message {
    proto::Message {
      id: Some(proto::MessageId {
        parent_id: Some(proto::MessageParentId {
          topic_id: Some(proto::TopicId {
            group_id: Some(convert::proto_group_id(group)),
            topic_id: Some(id.into()),
          }),
        }),
        message_id: Some(id.into()),
      }),
      ..Default::default()
    }
  }

  #[test]
  fn a_restart_localizes_generated_lines_but_not_server_or_user_text() {
    let cache = cache("locale");
    let mut group = conversation();
    let id = group.id.clone();
    let mut joined = wire(&id, "joined");
    joined.annotations = vec![proto::Annotation {
      membership_changed: Some(proto::MembershipChangedMetadata {
        r#type: Some(proto::membership_changed_metadata::Type::Joined.into()),
        affected_member_profiles: vec![proto::Member {
          roster: Some(proto::Roster {
            name: Some("Criação".into()),
            ..Default::default()
          }),
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    }];
    let mut deleted = wire(&id, "deleted");
    deleted.tombstone_metadata = Some(proto::message::TombstoneMetadata::default());
    let mut typed = wire(&id, "typed");
    typed.text_body = Some("Message deleted".into());
    let mut server = wire(&id, "server");
    server.message_type = Some(proto::message::MessageType::SystemMessage.into());
    server.text_body = Some("Alteração na equipe".into());
    let messages: Vec<_> = [joined, deleted, typed, server]
      .iter()
      .map(|wire| Arc::new(convert::message(wire, &Users::default()).unwrap()))
      .collect();
    let live = messages[0].clone();
    group.snippet = Some(Snippet::from_message(&live));
    assert_eq!(group.name, "Group: João");
    cache.save_world(WorldCache {
      groups: vec![group],
      ..WorldCache::default()
    });
    cache.save_history(&id, HistoryCache { messages, ..HistoryCache::default() });
    assert_eq!(live.text, "Criação joined");
    let world = std::fs::read_to_string(cache.dir.join("world.json")).unwrap();
    assert!(!world.contains("Group: João") && !world.contains("Criação joined"));
    let history = std::fs::read_to_string(cache.dir.join("history/space_room.json")).unwrap();
    assert!(!history.contains("Criação joined"));
    assert_eq!(history.matches("Message deleted").count(), 1, "only the literal message");

    let mut restored = cache.world_for("pt-BR").groups.pop().unwrap();
    assert_eq!(restored.name, "Grupo: João");
    assert_eq!(restored.sort_name(), "João");
    assert_eq!(restored.editable_name(), "");
    assert_eq!(restored.snippet.as_ref().unwrap().text, "Criação entrou");
    let history = cache.history_for(&id, "pt-BR").unwrap();
    assert_eq!(
      history.messages.iter().map(|message| message.text.as_str()).collect::<Vec<_>>(),
      ["Criação entrou", "Mensagem excluída", "Message deleted", "Alteração na equipe"]
    );
    restored.rename("Group: João");
    cache.save_world(WorldCache {
      groups: vec![restored],
      ..WorldCache::default()
    });
    let named = cache.world_for("pt-BR").groups.pop().unwrap();
    assert_eq!(named.editable_name(), "Group: João");
    assert_eq!(named.sort_name(), "Group: João");
    assert_eq!(named.name, "Group: João");
    assert_eq!(cache.world_for("en").groups[0].snippet.as_ref().unwrap().text, "Criação joined");
    std::fs::remove_dir_all(cache.dir).unwrap();
  }

  #[test]
  fn a_pending_meeting_is_not_restored_as_the_last_message() {
    let cache = cache("pending");
    let mut group = conversation();
    let mut message = convert::message(&wire(&group.id, "local"), &Users::default()).unwrap();
    let notice = crate::model::ChatNotice::StartingMeeting;
    message.text = notice.text("en");
    message.notice = Some(Arc::new(notice));
    message.pending = true;
    group.snippet = Some(Snippet::from_message(&message));
    cache.save_world(WorldCache {
      groups: vec![group],
      ..WorldCache::default()
    });
    assert!(cache.world_for("pt-BR").groups[0].snippet.is_none());
    std::fs::remove_dir_all(cache.dir).unwrap();
  }

  #[test]
  fn legacy_cache_text_is_never_reinterpreted_as_user_data() {
    let cache = cache("legacy");
    let group = conversation();
    let id = group.id.clone();
    let old = WorldCache {
      groups: vec![group],
      ..WorldCache::default()
    };
    std::fs::write(cache.dir.join("world.json"), serde_json::to_vec(&old).unwrap()).unwrap();
    std::fs::write(
      cache.dir.join("history/space_room.json"),
      r#"{"messages":[],"reached_start":true}"#,
    )
    .unwrap();
    std::fs::write(cache.dir.join("mail.json"), r#"{"threads":[],"more":true}"#).unwrap();
    assert_eq!(cache.world_for("pt-BR").groups.len(), 0);
    assert!(cache.history(&id).is_none());
    assert!(cache.mail().is_none());
    std::fs::remove_dir_all(cache.dir).unwrap();
  }
}
