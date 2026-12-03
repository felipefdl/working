//! The unsent drafts of the composers, kept in `drafts.json` beside the settings so they outlive a quit. The app
//! holds them while it runs and sends the whole set (`Command::SaveDrafts`) a moment after the user stops typing;
//! the core answers the set on disk once, as it starts (`Event::Drafts`). They stay on this computer.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use crate::model::Draft;

/// Where the drafts are kept: `drafts.json` in `config_dir`, which in demo mode is under the temp dir.
pub fn path() -> PathBuf {
  crate::paths::config_dir().join("drafts.json")
}

/// The drafts at `path`: none when the file is missing or unreadable.
pub fn load(path: &Path) -> Vec<Draft> {
  let Ok(text) = std::fs::read_to_string(path) else {
    return Vec::new();
  };
  serde_json::from_str(&text).unwrap_or_else(|error| {
    tracing::warn!("drafts.json is not readable: {error}");
    Vec::new()
  })
}

/// Replaces the drafts at `path` with `drafts`, for the user alone and all at once (a temporary file renamed over
/// it). No draft left removes the file.
pub fn save(path: &Path, drafts: &[Draft]) -> io::Result<()> {
  if drafts.is_empty() {
    return match std::fs::remove_file(path) {
      Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
      _ => Ok(()),
    };
  }
  if let Some(dir) = path.parent() {
    std::fs::create_dir_all(dir)?;
  }
  let text = serde_json::to_vec(drafts).map_err(io::Error::other)?;
  let staging = path.with_extension("json.new");
  crate::paths::create_private(&staging)?.write_all(&text)?;
  std::fs::rename(&staging, path)
}

/// `Command::SaveDrafts`: writes the set, logging a failure (never its content).
pub fn store(drafts: &[Draft]) {
  if let Err(error) = save(&path(), drafts) {
    tracing::warn!("drafts were not saved: {error}");
  }
}

/// The core is stopping: the newest `SaveDrafts` still queued is written, so what the app sent as it quit stays.
pub fn drain(commands: &flume::Receiver<crate::model::Command>) {
  let last = commands
    .try_iter()
    .filter_map(|command| match command {
      crate::model::Command::SaveDrafts(drafts) => Some(drafts),
      _ => None,
    })
    .last();
  if let Some(drafts) = last {
    store(&drafts);
  }
}

#[cfg(test)]
mod tests {
  use super::{load, save};
  use crate::model::{Chip, ChipKind, Draft, GroupId};

  #[test]
  fn drafts_come_back_as_saved_and_none_removes_the_file() {
    let dir = std::env::temp_dir().join(format!("working-drafts-test-{}", std::process::id()));
    let path = dir.join("drafts.json");
    let drafts = vec![
      Draft {
        group: GroupId::Dm("jpark".into()),
        topic: None,
        text: "ask @Jordan Park about *it*".into(),
        chips: vec![Chip {
          range: 4..16,
          kind: ChipKind::Mention { user_id: "7".into(), bot: false },
        }],
      },
      Draft {
        group: GroupId::Space("launch".into()),
        topic: Some("topic-1".into()),
        text: "/help me".into(),
        chips: vec![Chip {
          range: 0..5,
          kind: ChipKind::Command {
            bot_id: "bot".into(),
            command_id: 7,
            name: "/help".into(),
          },
        }],
      },
    ];
    save(&path, &drafts).expect("save");
    assert_eq!(load(&path), drafts);
    save(&path, &[]).expect("save none");
    assert!(!path.exists());
    assert_eq!(load(&path), []);
    let _ = std::fs::remove_dir_all(&dir);
  }
}
