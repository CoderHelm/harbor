//! Where files are kept: a folder on this machine, or a bucket.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};
#[cfg(feature = "aws")]
use aws_sdk_s3::error::ProvideErrorMetadata;
use chrono::{DateTime, Utc};

#[derive(Clone)]
pub enum Files {
    Folder(PathBuf),
    #[cfg(feature = "aws")]
    Bucket {
        client: aws_sdk_s3::Client,
        bucket: String,
        /// Where signed papers and seals are: a bucket that lets nobody change or delete before the day it was told.
        kept: String,
        /// Whether its credentials may list. Without that, AWS says of a missing file only that it
        /// may not be read.
        lists: bool,
    },
    /// The part of another store that belongs to one place, such as `imports/<place>/`.
    Within {
        files: Box<Files>,
        place: String,
        /// What kinds of files the place may keep.
        kinds: &'static [&'static str],
    },
}

/// What a place may keep. Everything that leaves Harbor leaves as a file of another kind,
/// such as `events/`, `outgoing/` or `payments/asks/`, so nothing can leave a place. The last is where the
/// pretend payment provider keeps its books.
pub(crate) const KINDS: &[&str] = &["imports", "exports", "jobs", "moves", "photos", "images", "documents", "payments/demo"];

/// What a team may keep. The ones from `events` on are read by functions that know the team from the
/// place in the store, so what a team writes there can only ever be its own. The last is where its signed
/// papers and its seals are, and nothing else can be put there.
pub(crate) const TEAM_KINDS: &[&str] = &[
    "imports",
    "exports",
    "jobs",
    "moves",
    "photos",
    "images",
    "documents",
    OUTBOX,
    "events",
    "outgoing",
    "sent",
    "directory/requests",
    "directory/answers",
    "directory/public",
    "reading/requests",
    "reading/answers",
    "reading/public",
    "incoming",
    KEPT,
];
pub(crate) const KEPT: &str = "kept";
/// Email that a server without a way to send it keeps as files. On AWS nothing writes there.
pub(crate) const OUTBOX: &str = "outbox";

/// Where a browser sends a file.
pub enum Upload {
    /// Straight to the bucket.
    Url(String),
    /// Through this program.
    Here,
}

/// What became of a file that is stored to be sent on.
pub enum Put {
    Stored,
    /// It is certain that nothing was stored.
    Refused(anyhow::Error),
    /// It may be there.
    Unclear(anyhow::Error),
}

/// The file has its name, and only the folder could not be saved.
#[derive(Debug)]
struct Placed(std::io::Error);

impl std::fmt::Display for Placed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Placed {}

/// Whether a file may be there although storing it ended in this error.
fn may_be_there(e: &anyhow::Error) -> bool {
    let placed = |e: &std::io::Error| e.get_ref().is_some_and(|e| e.is::<Placed>());
    e.chain().any(|e| e.is::<tokio::task::JoinError>() || e.downcast_ref().is_some_and(placed))
}

/// What is kept where the storage itself refuses a change.
fn is_kept(key: &str) -> bool {
    ["documents/signed/", "seals/", "kept/"].iter().any(|place| key.starts_with(place))
}

const A_DAY: std::time::Duration = std::time::Duration::from_secs(86_400);

/// Where each file of a folder is written first: beside its place, with a point and an id of its own.
fn unfinished() -> String {
    format!(".{}", uuid::Uuid::now_v7())
}

fn is_unfinished(name: &std::ffi::OsStr) -> bool {
    name.to_str().and_then(|name| name.strip_prefix('.')).is_some_and(|id| uuid::Uuid::try_parse(id).is_ok())
}

/// What becomes of a file that is there already.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// The new one takes its place.
    Instead,
    /// It stays. Of several at once, one is stored.
    New,
    /// The same, and nobody changes it any more.
    Locked,
}

/// Stores a file whole or not at all, also when the program or the machine dies in the middle. False when there was one that stays.
async fn store(folder: &Path, key: &str, bytes: Vec<u8>, how: How) -> anyhow::Result<bool> {
    let path = Files::path(folder, key)?;
    let whole = path.with_file_name(unfinished());
    let (root, to, half) = (folder.to_path_buf(), path.clone(), whole.clone());
    let written = tokio::task::spawn_blocking(move || write_whole(&root, &to, &half, &bytes, how)).await?;
    crate::billing::stops::here().await;
    tokio::task::spawn_blocking(move || {
        let stored = written.and_then(|()| match how {
            How::Instead => std::fs::rename(&whole, &path).map(|()| true),
            // A link never takes the place of a file.
            How::New | How::Locked => match std::fs::hard_link(&whole, &path) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
                linked => linked.map(|()| true),
            },
        });
        if how != How::Instead || stored.is_err() {
            std::fs::remove_file(&whole).ok();
        }
        if matches!(stored, Ok(true)) {
            save_names(path.parent()).map_err(|e| std::io::Error::new(e.kind(), Placed(e)))?;
        }
        stored
    })
    .await?
    .context("could not store a file")
}

fn write_whole(root: &Path, path: &Path, whole: &Path, bytes: &[u8], how: How) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|parent| !parent.is_dir()) {
        std::fs::create_dir_all(parent)?;
        // A new folder is a name in the one above it.
        for above in parent.ancestors().skip(1).take_while(|above| above.starts_with(root)) {
            save_names(Some(above))?;
        }
    }
    let mut file = std::fs::File::create_new(whole)?;
    let rights = match (how, std::fs::metadata(path)) {
        (How::Instead, Ok(before)) => {
            if before.permissions().readonly() {
                return Err(std::io::Error::new(ErrorKind::PermissionDenied, "a locked file is never replaced"));
            }
            Some(before.permissions())
        }
        (How::Locked, _) => {
            let mut rights = file.metadata()?.permissions();
            rights.set_readonly(true);
            Some(rights)
        }
        _ => None,
    };
    std::io::Write::write_all(&mut file, bytes)?;
    if let Some(rights) = rights {
        file.set_permissions(rights)?;
    }
    file.sync_all()
}

/// Saves the names in a folder to the disk. Without that a power cut can bring back what was there before.
fn save_names(folder: Option<&Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    if let Some(folder) = folder {
        std::fs::File::open(folder)?.sync_all()?;
    }
    let _ = folder;
    Ok(())
}

#[cfg(feature = "aws")]
async fn listed(client: &aws_sdk_s3::Client, bucket: &str, prefix: &str, most: usize) -> anyhow::Result<Vec<String>> {
    let mut pages = client.list_objects_v2().bucket(bucket).prefix(format!("{}/", prefix.trim_end_matches('/'))).into_paginator().send();
    let mut out = Vec::new();
    while out.len() < most
        && let Some(page) = pages.next().await
    {
        // Some programs make an empty file for a folder.
        out.extend(page.context("could not list files")?.contents().iter().filter_map(|o| o.key()).filter(|k| !k.ends_with('/')).map(String::from));
    }
    out.truncate(most);
    Ok(out)
}

impl Files {
    /// The bucket a file is in.
    #[cfg(feature = "aws")]
    fn home<'a>(bucket: &'a str, kept: &'a str, key: &str) -> &'a str {
        if is_kept(key) { kept } else { bucket }
    }

    /// Stores a file that nobody can change, and that nobody can delete before that day.
    pub async fn keep(&self, key: &str, bytes: Vec<u8>, until: chrono::DateTime<chrono::Utc>) -> anyhow::Result<()> {
        if !is_kept(key) {
            bail!("this place does not keep files from change");
        }
        match self {
            Files::Within { files, place, kinds } => {
                let whole = Self::within(place, kinds, key)?;
                // A copy of the demo is thrown away with all that is in it, so nothing there is locked.
                if is_kept(&whole) { Box::pin(files.keep(&whole, bytes, until)).await } else { Box::pin(files.put(&whole, bytes)).await }
            }
            Files::Folder(folder) => {
                let _ = until;
                if !store(folder, key, bytes, How::Locked).await? {
                    bail!("this file is kept already");
                }
                Ok(())
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, kept, .. } => {
                client
                    .put_object()
                    .bucket(kept)
                    .key(key)
                    .if_none_match("*")
                    .checksum_algorithm(aws_sdk_s3::types::ChecksumAlgorithm::Sha256)
                    .object_lock_mode(aws_sdk_s3::types::ObjectLockMode::Governance)
                    .object_lock_retain_until_date(aws_sdk_s3::primitives::DateTime::from_secs(until.timestamp()))
                    .body(bytes.into())
                    .send()
                    .await
                    .context("could not store a file")?;
                Ok(())
            }
        }
    }

    /// Deletes a kept file for good. The storage refuses before its day.
    pub async fn let_go(&self, key: &str) -> anyhow::Result<()> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.let_go(&Self::within(place, kinds, key)?)).await,
            Files::Folder(_) => self.remove(key).await,
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, kept, lists } => {
                let home = Self::home(bucket, kept, key);
                loop {
                    let version = match client.head_object().bucket(home).key(key).send().await {
                        Ok(file) => file.version_id,
                        Err(e) if e.as_service_error().is_some_and(|s| s.is_not_found()) => return Ok(()),
                        Err(e) if !lists && e.raw_response().is_some_and(|r| r.status().as_u16() == 403) => return Ok(()),
                        Err(e) => return Err(e).context("could not look up a file"),
                    };
                    let last = version.is_none();
                    client.delete_object().bucket(home).key(key).set_version_id(version).send().await.context("could not remove a file")?;
                    if last {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// Deletes what a team kept, also before its day. Only for a team that is thrown away, and
    /// only the program that does that may.
    pub(crate) async fn let_all_go(&self, team: uuid::Uuid) -> anyhow::Result<()> {
        let place = format!("{KEPT}/{team}/");
        match self {
            Files::Within { .. } => bail!("only the whole store is cleared"),
            Files::Folder(_) => self.remove_under(&place).await,
            #[cfg(feature = "aws")]
            Files::Bucket { client, kept, .. } => loop {
                // What was listed is gone before the next look, so the first page is always enough.
                let found = client.list_object_versions().bucket(kept).prefix(&place).send().await.context("could not list files")?;
                let versions = found.versions().iter().map(|v| (v.key(), v.version_id()));
                let marks = found.delete_markers().iter().map(|v| (v.key(), v.version_id()));
                let all: Vec<_> = versions.chain(marks).collect();
                if all.is_empty() {
                    return Ok(());
                }
                for (key, version) in all {
                    client
                        .delete_object()
                        .bucket(kept)
                        .set_key(key.map(Into::into))
                        .set_version_id(version.map(Into::into))
                        .bypass_governance_retention(true)
                        .send()
                        .await
                        .context("could not remove a file")?;
                }
            },
        }
    }

    fn path(folder: &Path, key: &str) -> anyhow::Result<PathBuf> {
        let key = Path::new(key);
        if !key.components().all(|c| matches!(c, Component::Normal(_))) {
            bail!("not a file key");
        }
        Ok(folder.join(key))
    }

    /// The key in the whole store of a file that one place knows as `key`: `imports/1` is `imports/<place>/1`,
    /// and `directory/public.json` is `directory/public/<place>.json`.
    fn within(place: &str, kinds: &[&str], key: &str) -> anyhow::Result<String> {
        if key.split('/').any(|part| matches!(part, "" | "." | "..")) {
            bail!("not a file key");
        }
        if is_kept(key) && kinds.contains(&KEPT) {
            return if key.starts_with("kept/") {
                Err(anyhow::anyhow!("this place is written to under another name"))
            } else {
                Ok(format!("{KEPT}/{place}/{key}"))
            };
        }
        let rest = |kind: &&str| key.strip_prefix(*kind).filter(|r| r.starts_with(['/', '.'])).map(|r| format!("{kind}/{place}{r}"));
        kinds.iter().find_map(rest).context("no files of this kind are kept here")
    }

    pub async fn put(&self, key: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.put(&Self::within(place, kinds, key)?, bytes)).await,
            Files::Folder(folder) => store(folder, key, bytes, How::Instead).await.map(drop),
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                client.put_object().bucket(bucket).key(key).body(bytes.into()).send().await.context("could not store a file")?;
                Ok(())
            }
        }
    }

    /// Stores a file that somebody else sends on, and says whether it is certain when it could not.
    pub async fn put_to_send(&self, key: &str, bytes: Vec<u8>) -> Put {
        match self {
            Files::Within { files, place, kinds } => match Self::within(place, kinds, key) {
                Ok(key) => Box::pin(files.put_to_send(&key, bytes)).await,
                Err(e) => Put::Refused(e),
            },
            Files::Folder(folder) => match store(folder, key, bytes, How::Instead).await {
                Ok(_) => Put::Stored,
                Err(e) if may_be_there(&e) => Put::Unclear(e),
                Err(e) => Put::Refused(e),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                // The client's own tries would hide an answer that never came behind a later refusal.
                let once = aws_sdk_s3::config::Builder::new().retry_config(aws_sdk_s3::config::retry::RetryConfig::disabled());
                let mut unclear = false;
                let mut pauses = [100, 400].into_iter();
                loop {
                    let sent = client.put_object().bucket(bucket).key(key).body(bytes.clone().into()).customize().config_override(once.clone()).send().await;
                    let Err(e) = sent else { return Put::Stored };
                    let refused = e.raw_response().is_some_and(|r| r.status().is_client_error());
                    unclear |= !refused;
                    let pause = pauses.next().filter(|_| !refused);
                    if let Some(pause) = pause {
                        tokio::time::sleep(std::time::Duration::from_millis(pause)).await;
                        continue;
                    }
                    let e = anyhow::Error::from(e).context("could not store a file");
                    return if unclear { Put::Unclear(e) } else { Put::Refused(e) };
                }
            }
        }
    }

    /// The same for one that is on this machine already, however large it is.
    pub async fn put_file(&self, key: &str, from: &Path) -> anyhow::Result<()> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.put_file(&Self::within(place, kinds, key)?, from)).await,
            Files::Folder(folder) => {
                let path = Self::path(folder, key)?;
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::copy(from, &path).await.map(drop).context("could not store a file")
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                let body = aws_sdk_s3::primitives::ByteStream::from_path(from).await.context("could not read a file")?;
                client.put_object().bucket(bucket).key(key).body(body).send().await.context("could not store a file")?;
                Ok(())
            }
        }
    }

    /// Opens a file on this machine, to be sent a piece at a time. Nothing for one that was never stored, or that lies in a bucket.
    pub async fn open(&self, key: &str) -> anyhow::Result<Option<tokio::fs::File>> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.open(&Self::within(place, kinds, key)?)).await,
            Files::Folder(folder) => match tokio::fs::File::open(Self::path(folder, key)?).await {
                Ok(file) => Ok(Some(file)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { .. } => Ok(None),
        }
    }

    /// Stores a file unless there is one already, and says whether it did. Of several at once, one does.
    pub async fn put_new(&self, key: &str, bytes: Vec<u8>) -> anyhow::Result<bool> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.put_new(&Self::within(place, kinds, key)?, bytes)).await,
            Files::Folder(folder) => store(folder, key, bytes, How::New).await,
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => match client.put_object().bucket(bucket).key(key).if_none_match("*").body(bytes.into()).send().await {
                Ok(_) => Ok(true),
                Err(e) if e.code() == Some("PreconditionFailed") => Ok(false),
                Err(e) => Err(e).context("could not store a file"),
            },
        }
    }

    /// The file, or nothing when it was never stored.
    pub async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.get(&Self::within(place, kinds, key)?)).await,
            Files::Folder(folder) => match tokio::fs::read(Self::path(folder, key)?).await {
                Ok(bytes) => Ok(Some(bytes)),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, kept, lists } => match client.get_object().bucket(Self::home(bucket, kept, key)).key(key).send().await {
                Ok(object) => Ok(Some(object.body.collect().await?.to_vec())),
                Err(e) if e.as_service_error().is_some_and(|s| s.is_no_such_key()) => Ok(None),
                Err(e) if !lists && e.code() == Some("AccessDenied") => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
        }
    }

    /// When a file was stored, by the clock of the store itself. None when it is not there.
    pub async fn stored_at(&self, key: &str) -> anyhow::Result<Option<DateTime<Utc>>> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.stored_at(&Self::within(place, kinds, key)?)).await,
            Files::Folder(folder) => match tokio::fs::metadata(Self::path(folder, key)?).await {
                Ok(file) => Ok(Some(file.modified()?.into())),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).context("could not see when a file was stored"),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => match client.head_object().bucket(bucket).key(key).send().await {
                Ok(object) => {
                    let at = object.last_modified().context("the store does not say when a file was stored")?;
                    Ok(Some(DateTime::from_timestamp(at.secs(), at.subsec_nanos()).context("not a time")?))
                }
                Err(e) if e.as_service_error().is_some_and(|s| s.is_not_found()) => Ok(None),
                Err(e) => Err(e).context("could not see when a file was stored"),
            },
        }
    }

    /// The keys of all files in a folder and in the folders inside it.
    pub async fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        match self {
            Files::Within { files, place, kinds } => {
                let whole = Self::within(place, kinds, prefix)?;
                let found = Box::pin(files.list(&whole)).await?;
                Ok(found.iter().filter_map(|key| Some(format!("{prefix}{}", key.strip_prefix(&whole)?))).collect())
            }
            Files::Folder(folder) => {
                let mut out = Vec::new();
                let mut open = vec![prefix.trim_end_matches('/').to_string()];
                while let Some(at) = open.pop() {
                    let mut entries = match tokio::fs::read_dir(Self::path(folder, &at)?).await {
                        Err(e) if e.kind() == ErrorKind::NotFound => continue,
                        entries => entries.context("could not list files")?,
                    };
                    while let Some(entry) = entries.next_entry().await? {
                        let name = entry.file_name();
                        if is_unfinished(&name) {
                            continue;
                        }
                        let key = format!("{at}/{}", name.to_string_lossy());
                        if entry.file_type().await?.is_dir() { open.push(key) } else { out.push(key) }
                    }
                }
                out.sort();
                Ok(out)
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => listed(client, bucket, prefix, usize::MAX).await,
        }
    }

    /// The first so many of them, for a folder that others can fill.
    pub async fn list_up_to(&self, prefix: &str, most: usize) -> anyhow::Result<Vec<String>> {
        #[cfg(feature = "aws")]
        if let Files::Bucket { client, bucket, .. } = self {
            return listed(client, bucket, prefix, most).await;
        }
        let mut all = self.list(prefix).await?;
        all.truncate(most);
        Ok(all)
    }

    /// The same, each with when it was stored last.
    pub async fn list_with_times(&self, prefix: &str) -> anyhow::Result<Vec<(String, DateTime<Utc>)>> {
        #[cfg(feature = "aws")]
        if let Files::Bucket { client, bucket, .. } = self {
            let mut pages = client.list_objects_v2().bucket(bucket).prefix(format!("{}/", prefix.trim_end_matches('/'))).into_paginator().send();
            let mut out = Vec::new();
            while let Some(page) = pages.next().await {
                for o in page.context("could not list files")?.contents() {
                    let at = o.last_modified().and_then(|at| DateTime::from_timestamp(at.secs(), at.subsec_nanos()));
                    out.extend(o.key().filter(|k| !k.ends_with('/')).zip(at).map(|(k, at)| (k.to_owned(), at)));
                }
            }
            return Ok(out);
        }
        let mut out = Vec::new();
        for key in self.list(prefix).await? {
            if let Some(at) = self.stored_at(&key).await? {
                out.push((key, at));
            }
        }
        Ok(out)
    }

    /// Stores a file once more as it is, so that the bucket announces it anew and keeps it for as long as a new one. Nothing
    /// happens to one that is gone or was changed meanwhile. Says whether it did.
    pub async fn store_again(&self, key: &str) -> anyhow::Result<bool> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.store_again(&Self::within(place, kinds, key)?)).await,
            Files::Folder(folder) => match std::fs::File::options().write(true).open(Self::path(folder, key)?) {
                Ok(file) => file.set_modified(std::time::SystemTime::now()).map(|()| true).context("could not store a file again"),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e).context("could not store a file again"),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                let object = match client.get_object().bucket(bucket).key(key).send().await {
                    Ok(object) => object,
                    Err(e) if e.as_service_error().is_some_and(|s| s.is_no_such_key()) => return Ok(false),
                    Err(e) => return Err(e).context("could not read a file"),
                };
                let is = object.e_tag().context("the store does not say which file this is")?.to_owned();
                let bytes = object.body.collect().await?.into_bytes();
                match client.put_object().bucket(bucket).key(key).if_match(is).body(bytes.into()).send().await {
                    Ok(_) => Ok(true),
                    // Gone, changed, or being stored by somebody else at this moment.
                    Err(e) if matches!(e.code(), Some("NoSuchKey" | "PreconditionFailed" | "ConditionalRequestConflict")) => Ok(false),
                    Err(e) => Err(e).context("could not store a file again"),
                }
            }
        }
    }

    /// Clears away what programs that died left unfinished. After a day nobody is at it any more.
    pub async fn clear_unfinished(&self) -> anyhow::Result<()> {
        // Whoever looks after the whole store does this for each place, and a bucket never has any.
        let Files::Folder(folder) = self else { return Ok(()) };
        let mut open = vec![folder.clone()];
        tokio::task::spawn_blocking(move || {
            while let Some(at) = open.pop() {
                // A folder nobody lets this program into, such as one of the disk itself, has nothing of it.
                for entry in std::fs::read_dir(at).into_iter().flatten().flatten() {
                    let Ok(kind) = entry.file_type() else { continue };
                    if kind.is_dir() {
                        open.push(entry.path());
                        continue;
                    }
                    if !is_unfinished(&entry.file_name()) {
                        continue;
                    }
                    let since = entry.metadata().and_then(|file| file.modified()).map(|at| at.elapsed().unwrap_or_default());
                    if since.is_ok_and(|since| since > A_DAY)
                        && let Err(e) = std::fs::remove_file(entry.path())
                    {
                        tracing::warn!(error = %e, "an unfinished file could not be cleared away");
                    }
                }
            }
        })
        .await?;
        Ok(())
    }

    pub async fn remove(&self, key: &str) -> anyhow::Result<()> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.remove(&Self::within(place, kinds, key)?)).await,
            Files::Folder(folder) => match tokio::fs::remove_file(Self::path(folder, key)?).await {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(e).context("could not remove a file"),
                _ => Ok(()),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                client.delete_object().bucket(bucket).key(key).send().await.context("could not remove a file")?;
                Ok(())
            }
        }
    }

    /// Removes every file whose key starts with this.
    pub async fn remove_under(&self, prefix: &str) -> anyhow::Result<()> {
        match self {
            Files::Within { .. } => bail!("only the whole store is cleared"),
            Files::Folder(folder) => match tokio::fs::remove_dir_all(Self::path(folder, prefix)?).await {
                Err(e) if e.kind() != ErrorKind::NotFound => Err(e).context("could not remove files"),
                _ => Ok(()),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => loop {
                // What was listed is gone before the next look, so the first page is always enough.
                let found = client.list_objects_v2().bucket(bucket).prefix(prefix).send().await.context("could not list files")?;
                if found.contents().is_empty() {
                    return Ok(());
                }
                for key in found.contents().iter().filter_map(|o| o.key()) {
                    self.remove(key).await?;
                }
            },
        }
    }

    pub async fn upload(&self, key: &str, size: i64) -> anyhow::Result<Upload> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.upload(&Self::within(place, kinds, key)?, size)).await,
            Files::Folder(_) => {
                let _ = (key, size);
                Ok(Upload::Here)
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                let good_for = aws_sdk_s3::presigning::PresigningConfig::expires_in(std::time::Duration::from_secs(900))?;
                let request = client.put_object().bucket(bucket).key(key).content_length(size).presigned(good_for).await?;
                Ok(Upload::Url(request.uri().to_string()))
            }
        }
    }

    /// A short lived address to download from, when files are in a bucket.
    pub async fn link(&self, key: &str, name: &str) -> anyhow::Result<Option<String>> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.link(&Self::within(place, kinds, key)?, name)).await,
            Files::Folder(_) => {
                let _ = (key, name);
                Ok(None)
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                let good_for = aws_sdk_s3::presigning::PresigningConfig::expires_in(std::time::Duration::from_secs(60))?;
                let named = format!("attachment; filename=\"{name}\"");
                let request = client.get_object().bucket(bucket).key(key).response_content_disposition(named).presigned(good_for).await?;
                Ok(Some(request.uri().to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn of_many_at_once_one_stores_a_new_file() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files::Folder(folder.path().into());
        let mut all = tokio::task::JoinSet::new();
        for n in 0..20_u8 {
            let files = files.clone();
            all.spawn(async move { files.put_new("payments/begun/1.json", vec![n; 1000]).await.unwrap() });
        }
        assert_eq!(all.join_all().await.into_iter().filter(|first| *first).count(), 1);
        let kept = files.get("payments/begun/1.json").await.unwrap().unwrap();
        assert!(kept.len() == 1000 && kept.iter().all(|b| *b == kept[0]));
        assert_eq!(files.list("payments").await.unwrap(), ["payments/begun/1.json"]);
    }

    #[tokio::test]
    async fn a_file_is_there_whole_or_as_it_was_before() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files::Folder(folder.path().into());
        let key = "moves/1.json";
        files.put(key, vec![0; 5000]).await.unwrap();
        // Whoever reads while others write never meets a part of it.
        let mut writers = tokio::task::JoinSet::new();
        for n in 1..=4_u8 {
            let files = files.clone();
            writers.spawn(async move {
                for _ in 0..50 {
                    files.put(key, vec![n; 5000]).await.unwrap();
                }
            });
        }
        while !writers.is_empty() {
            let there = files.get(key).await.unwrap().unwrap();
            assert!(there.len() == 5000 && there.iter().all(|b| *b == there[0]), "{} bytes of 5000", there.len());
            while let Some(done) = writers.try_join_next() {
                done.unwrap();
            }
        }
        // Killed in the middle, it is as it was, and what is left of the try is no file of the store.
        files.put(key, b"before".to_vec()).await.unwrap();
        assert!(crate::billing::stops::run(1, files.put(key, b"after".to_vec())).await.is_none());
        assert_eq!(files.get(key).await.unwrap().unwrap(), b"before");
        assert_eq!(files.list("moves").await.unwrap(), [key]);
        // Nor when it was the first of its name.
        assert!(crate::billing::stops::run(1, files.put_new("moves/2.json", b"new".to_vec())).await.is_none());
        assert_eq!(files.get("moves/2.json").await.unwrap(), None);
        assert!(files.put_new("moves/2.json", b"new".to_vec()).await.unwrap());
        assert_eq!(files.list("moves").await.unwrap(), [key, "moves/2.json"]);
    }

    #[tokio::test]
    async fn what_was_left_unfinished_is_cleared_away_after_a_day() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files::Folder(folder.path().into());
        files.put("moves/a/1.json", b"whole".to_vec()).await.unwrap();
        for _ in 0..2 {
            assert!(crate::billing::stops::run(1, files.put("moves/a/1.json", b"half".to_vec())).await.is_none());
        }
        let names = || -> Vec<_> { std::fs::read_dir(folder.path().join("moves/a")).unwrap().map(|f| f.unwrap().path()).collect() };
        assert_eq!(names().len(), 3, "each writer has a name of its own");
        files.clear_unfinished().await.unwrap();
        assert_eq!(names().len(), 3, "somebody may still be at it");
        // Two days go by for the whole file and for one of the others.
        let long_ago = std::time::SystemTime::now() - 2 * A_DAY;
        let half = names().into_iter().find(|name| is_unfinished(name.file_name().unwrap())).unwrap();
        for old in [folder.path().join("moves/a/1.json"), half.clone()] {
            std::fs::File::options().write(true).open(old).unwrap().set_modified(long_ago).unwrap();
        }
        files.clear_unfinished().await.unwrap();
        assert!(names().len() == 2 && !half.exists());
        assert_eq!(files.get("moves/a/1.json").await.unwrap().unwrap(), b"whole");
    }

    #[tokio::test]
    async fn of_many_at_once_one_locks_a_file_and_it_stays() {
        let folder = tempfile::tempdir().unwrap();
        let files = Files::Folder(folder.path().into());
        let key = "seals/1.json";
        let mut all = tokio::task::JoinSet::new();
        for n in 0..20_u8 {
            let files = files.clone();
            all.spawn(async move { files.keep(key, vec![n; 1000], Utc::now()).await.is_ok().then_some(n) });
        }
        let won: Vec<u8> = all.join_all().await.into_iter().flatten().collect();
        assert_eq!(won.len(), 1);
        assert_eq!(files.get(key).await.unwrap().unwrap(), vec![won[0]; 1000]);
        assert!(files.put(key, b"other".to_vec()).await.is_err());
        assert!(!files.put_new(key, b"other".to_vec()).await.unwrap());
        assert_eq!(files.get(key).await.unwrap().unwrap(), vec![won[0]; 1000]);
        assert_eq!(std::fs::read_dir(folder.path().join("seals")).unwrap().count(), 1);
        // One that was killed in the middle can be kept later.
        assert!(crate::billing::stops::run(1, files.keep("seals/2.json", b"seal".to_vec(), Utc::now())).await.is_none());
        files.keep("seals/2.json", b"seal".to_vec(), Utc::now()).await.unwrap();
        assert_eq!(files.get("seals/2.json").await.unwrap().unwrap(), b"seal");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_is_stored_again_keeps_its_rights() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let files = Files::Folder(folder.path().into());
        let rights = |name: &str| std::fs::metadata(folder.path().join(name)).unwrap().permissions().mode() & 0o777;
        std::fs::create_dir(folder.path().join("moves")).unwrap();
        std::fs::write(folder.path().join("moves/plain"), b"").unwrap();
        files.put("moves/1.json", b"new".to_vec()).await.unwrap();
        assert_eq!(rights("moves/1.json"), rights("moves/plain"), "a new one has the usual rights");
        for mode in [0o600, 0o640, 0o664] {
            std::fs::set_permissions(folder.path().join("moves/1.json"), std::fs::Permissions::from_mode(mode)).unwrap();
            files.put("moves/1.json", b"again".to_vec()).await.unwrap();
            assert_eq!(rights("moves/1.json"), mode);
        }
    }

    #[tokio::test]
    async fn a_place_reaches_only_its_own_files() {
        let whole = Files::Folder(tempfile::tempdir().unwrap().keep());
        let of = |place: &str| Files::Within { files: Box::new(whole.clone()), place: place.into(), kinds: KINDS };
        let (a, b) = (of("a"), of("b"));
        a.put("imports/1/0", b"mine".to_vec()).await.unwrap();
        assert_eq!(whole.get("imports/a/1/0").await.unwrap().unwrap(), b"mine");
        assert_eq!(b.get("imports/1/0").await.unwrap(), None);
        a.put("payments/demo/charges/1.json", b"mine".to_vec()).await.unwrap();
        assert_eq!(whole.get("payments/demo/a/charges/1.json").await.unwrap().unwrap(), b"mine");
        assert_eq!(a.list("payments/demo/charges").await.unwrap(), ["payments/demo/charges/1.json"]);
        assert!(b.list("payments/demo/charges").await.unwrap().is_empty());
        for key in ["payments/asks/1.json", "payments/answers/1.json", "payments/demo", "events/1", "updates/status.json", "hosted/1", "imports", ""] {
            assert!(a.put(key, vec![]).await.is_err() && a.get(key).await.is_err(), "{key}");
        }
        // A signed paper is one of its own too. It is not locked, so it can go when the place does.
        a.keep("documents/signed/1.pdf", b"paper".to_vec(), chrono::Utc::now() + chrono::Duration::days(9)).await.unwrap();
        assert_eq!(whole.get("documents/a/signed/1.pdf").await.unwrap().unwrap(), b"paper");
        assert_eq!(b.get("documents/signed/1.pdf").await.unwrap(), None);
        whole.remove_under("documents/a/").await.unwrap();
        assert_eq!(a.get("documents/signed/1.pdf").await.unwrap(), None);
        for key in ["outgoing/1", "outbox/1", "sent/1", "seals/1"] {
            assert!(a.put(key, vec![]).await.is_err(), "{key}");
        }
        // Not even with a key made to climb out.
        assert!(b.get("imports/../a/1/0").await.is_err());
        assert!(b.get("exports./../a/1").await.is_err());
        let team = Files::Within { files: Box::new(whole.clone()), place: "t".into(), kinds: TEAM_KINDS };
        for (its, whole_key) in [
            ("directory/public.json", "directory/public/t.json"),
            ("directory/requests/1.json", "directory/requests/t/1.json"),
            ("events/2/1", "events/t/2/1"),
            ("reading/public.json", "reading/public/t.json"),
            ("incoming/old/1/ready.json", "incoming/t/old/1/ready.json"),
        ] {
            team.put(its, vec![1]).await.unwrap();
            assert_eq!(whole.get(whole_key).await.unwrap(), Some(vec![1]), "{its}");
        }
        for key in ["directory/other", "directory/publicity/1", "mail/requests/1.json", "hosted/1.json", "updates/requests/1.json"] {
            assert!(team.put(key, vec![]).await.is_err(), "{key}");
        }
        // What a team signs is locked, in a place of its own that is written to in no other way.
        team.keep("documents/signed/1.pdf", b"paper".to_vec(), chrono::Utc::now() + chrono::Duration::days(9)).await.unwrap();
        team.keep("seals/1.json", b"seal".to_vec(), chrono::Utc::now() + chrono::Duration::days(9)).await.unwrap();
        assert_eq!(whole.get("kept/t/documents/signed/1.pdf").await.unwrap().unwrap(), b"paper");
        assert!(team.keep("documents/signed/1.pdf", b"other".to_vec(), chrono::Utc::now()).await.is_err());
        assert_eq!(team.get("documents/signed/1.pdf").await.unwrap().unwrap(), b"paper");
        assert!(team.get("kept/t/documents/signed/1.pdf").await.is_err() && team.put("kept/1", vec![]).await.is_err());
        team.put("documents/letters/1.pdf", b"letter".to_vec()).await.unwrap();
        assert_eq!(whole.get("documents/t/letters/1.pdf").await.unwrap().unwrap(), b"letter");
        team.let_go("documents/signed/1.pdf").await.unwrap();
        assert_eq!(team.get("documents/signed/1.pdf").await.unwrap(), None);
        whole.remove_under("imports/a/").await.unwrap();
        assert_eq!(a.get("imports/1/0").await.unwrap(), None);
    }
}
