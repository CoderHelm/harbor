//! What the program keeps on disk: its key, the allow list, and every entry until Harbor has it.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use harbor_core::access::{MachineEntry, Paired, SignedList};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Identity {
    pub server: String,
    #[serde(flatten)]
    pub paired: Paired,
}

/// A clean journal is written anew once this many sent lines are in it.
const LONG: usize = 2_000;

pub struct Store {
    folder: PathBuf,
    journal: File,
    /// Entries Harbor does not have yet, oldest first.
    unsent: Vec<MachineEntry>,
    last: i64,
    lines: usize,
}

/// Replaces a file whole, so a stop halfway leaves the old one.
fn replace(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let next = path.with_extension("new");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&next).with_context(|| format!("could not write {}", next.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&next, path)?;
    Ok(())
}

impl Store {
    pub fn identity(folder: &Path) -> anyhow::Result<Option<Identity>> {
        match fs::read(folder.join("machine.json")) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes).context("machine.json cannot be read")?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save_identity(folder: &Path, identity: &Identity) -> anyhow::Result<()> {
        fs::create_dir_all(folder)?;
        // Entries of another machine must never be sent as this one's.
        if let Some(had) = Self::identity(folder)?
            && had.paired.machine_id != identity.paired.machine_id
        {
            if !Self::open(folder, &had)?.unsent.is_empty() {
                bail!("This folder still holds entries of {}. Start it once with its link up, or choose another folder with --data.", had.paired.name);
            }
            for name in ["entries.ndjson", "sent", "allow-list.json"] {
                fs::remove_file(folder.join(name)).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
            }
        }
        replace(&folder.join("machine.json"), &serde_json::to_vec_pretty(identity)?)
    }

    pub fn open(folder: &Path, identity: &Identity) -> anyhow::Result<Self> {
        fs::create_dir_all(folder)?;
        let mut journal = OpenOptions::new().read(true).append(true).create(true).open(folder.join("entries.ndjson"))?;
        let mut text = Vec::new();
        journal.read_to_end(&mut text)?;
        // Power lost while a line was being written leaves half a line. Its door had not opened yet.
        let whole = text.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        if whole < text.len() {
            journal.set_len(whole as u64)?;
            journal.seek(SeekFrom::End(0))?;
        }
        let mut entries = Vec::new();
        for line in text[..whole].split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
            entries.push(serde_json::from_slice::<MachineEntry>(line).context("the list of entries is damaged")?);
        }
        let sent = match fs::read_to_string(folder.join("sent")) {
            Ok(text) => text.trim().parse().context("the file named sent is damaged")?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => identity.paired.sequence,
            Err(e) => return Err(e.into()),
        };
        let last = entries.last().map_or(sent, |e| e.sequence.max(sent));
        let lines = entries.len();
        entries.retain(|e| e.sequence > sent);
        Ok(Self { folder: folder.into(), journal, unsent: entries, last, lines })
    }

    /// Writes an entry down, safely on disk before this returns.
    pub fn write_down(&mut self, make: impl FnOnce(i64) -> MachineEntry) -> anyhow::Result<Uuid> {
        let entry = make(self.last + 1);
        let mut line = serde_json::to_vec(&entry)?;
        line.push(b'\n');
        self.journal.write_all(&line)?;
        self.journal.sync_data()?;
        self.last = entry.sequence;
        self.lines += 1;
        let id = entry.id;
        self.unsent.push(entry);
        Ok(id)
    }

    pub fn unsent(&self, most: usize) -> Vec<MachineEntry> {
        self.unsent.iter().take(most).cloned().collect()
    }

    pub fn waiting(&self) -> usize {
        self.unsent.len()
    }

    /// Harbor has everything up to here.
    pub fn taken(&mut self, sequence: i64) -> anyhow::Result<()> {
        replace(&self.folder.join("sent"), sequence.to_string().as_bytes())?;
        self.unsent.retain(|e| e.sequence > sequence);
        if self.lines > LONG && self.unsent.is_empty() {
            self.journal.set_len(0)?;
            self.journal.sync_data()?;
            self.lines = 0;
        }
        Ok(())
    }

    pub fn save_list(&self, list: &SignedList) -> anyhow::Result<()> {
        replace(&self.folder.join("allow-list.json"), &serde_json::to_vec(list)?)
    }
    pub fn list(&self) -> anyhow::Result<Option<SignedList>> {
        match fs::read(self.folder.join("allow-list.json")) {
            // A list that cannot be read is as good as none: the door sends people to the desk.
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
    pub fn forget_list(&self) -> anyhow::Result<()> {
        match fs::remove_file(self.folder.join("allow-list.json")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sequence: i64) -> MachineEntry {
        MachineEntry {
            id: Uuid::now_v7(),
            sequence,
            person_id: None,
            let_in: false,
            how: "card".into(),
            reason: "unknown".into(),
            words: "Nobody".into(),
            offline: true,
            happened_at: chrono::Utc::now(),
        }
    }
    fn identity(name: &str) -> Identity {
        let paired = Paired {
            machine_id: Uuid::now_v7(),
            name: name.into(),
            club_id: Uuid::nil(),
            club: "Tidewater".into(),
            key: Uuid::now_v7().to_string(),
            public_key: String::new(),
            sequence: 7,
        };
        Identity { server: "http://localhost".into(), paired }
    }

    #[test]
    fn entries_outlive_a_stop_and_half_a_line_is_let_go() {
        let folder = tempfile::tempdir().unwrap();
        let who = identity("Door");
        let mut store = Store::open(folder.path(), &who).unwrap();
        for _ in 0..3 {
            store.write_down(entry).unwrap();
        }
        store.taken(8).unwrap();
        drop(store);
        OpenOptions::new().append(true).open(folder.path().join("entries.ndjson")).unwrap().write_all(b"{\"id\":\"0193").unwrap();
        let mut store = Store::open(folder.path(), &who).unwrap();
        assert_eq!(store.unsent(10).iter().map(|e| e.sequence).collect::<Vec<_>>(), [9, 10]);
        store.write_down(entry).unwrap();
        drop(store);
        assert_eq!(Store::open(folder.path(), &who).unwrap().unsent(10).last().unwrap().sequence, 11);
    }

    #[test]
    fn a_folder_with_unsent_entries_is_not_given_to_another_machine() {
        let folder = tempfile::tempdir().unwrap();
        let (one, two) = (identity("One"), identity("Two"));
        Store::save_identity(folder.path(), &one).unwrap();
        let mut store = Store::open(folder.path(), &one).unwrap();
        store.write_down(entry).unwrap();
        assert!(Store::save_identity(folder.path(), &two).is_err());
        store.taken(8).unwrap();
        Store::save_identity(folder.path(), &two).unwrap();
        assert_eq!(Store::identity(folder.path()).unwrap().unwrap().paired.name, "Two");
    }
}
