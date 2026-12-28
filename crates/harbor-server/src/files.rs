//! Where files are kept: a folder on this machine, or a bucket.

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

/// What is kept where the storage itself refuses a change.
fn is_kept(key: &str) -> bool {
    ["documents/signed/", "seals/", "kept/"].iter().any(|place| key.starts_with(place))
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
                let path = Self::path(folder, key)?;
                tokio::task::spawn_blocking(move || {
                    use std::io::Write;
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).context("could not store a file")?;
                    file.write_all(&bytes)?;
                    file.sync_all()?;
                    let mut may = file.metadata()?.permissions();
                    may.set_readonly(true);
                    std::fs::set_permissions(&path, may).context("could not lock a file")
                })
                .await?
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
            Files::Folder(folder) => {
                let path = Self::path(folder, key)?;
                let parent = path.parent().context("not a file key")?.to_path_buf();
                tokio::fs::create_dir_all(&parent).await?;
                if tokio::fs::metadata(&path).await.is_ok_and(|there| there.permissions().readonly()) {
                    bail!("a locked file cannot be stored again");
                }
                // It is written whole under a name of its own first. So it is there as it is meant or as it was before, also when the
                // program or the machine dies in the middle.
                let whole = parent.join(format!(".{}", uuid::Uuid::now_v7()));
                let to = whole.clone();
                let written = tokio::task::spawn_blocking(move || {
                    let mut file = std::fs::File::create_new(to)?;
                    std::io::Write::write_all(&mut file, &bytes)?;
                    file.sync_all()
                })
                .await?;
                crate::billing::stops::here().await;
                let stored = match written {
                    Ok(()) => tokio::fs::rename(&whole, &path).await,
                    Err(e) => Err(e),
                };
                if stored.is_err() {
                    tokio::fs::remove_file(&whole).await.ok();
                }
                stored.context("could not store a file")
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                client.put_object().bucket(bucket).key(key).body(bytes.into()).send().await.context("could not store a file")?;
                Ok(())
            }
        }
    }

    /// Stores a file unless there is one already, and says whether it did. Of several at once, one does.
    pub async fn put_new(&self, key: &str, bytes: Vec<u8>) -> anyhow::Result<bool> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.put_new(&Self::within(place, kinds, key)?, bytes)).await,
            Files::Folder(folder) => {
                let path = Self::path(folder, key)?;
                let parent = path.parent().context("not a file key")?.to_path_buf();
                tokio::fs::create_dir_all(&parent).await?;
                // Written whole under a name of its own first, so that nobody reads half of it.
                let whole = parent.join(format!(".{}", uuid::Uuid::now_v7()));
                tokio::fs::write(&whole, bytes).await.context("could not store a file")?;
                let linked = tokio::fs::hard_link(&whole, &path).await;
                tokio::fs::remove_file(&whole).await?;
                match linked {
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                    linked => linked.map(|()| true).context("could not store a file"),
                }
            }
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
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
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
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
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
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        entries => entries.context("could not list files")?,
                    };
                    while let Some(entry) = entries.next_entry().await? {
                        let name = entry.file_name();
                        // Not whole yet, or left there by a program that died.
                        if name.as_encoded_bytes().starts_with(b".") {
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
            Files::Bucket { client, bucket, .. } => {
                let mut pages = client.list_objects_v2().bucket(bucket).prefix(format!("{}/", prefix.trim_end_matches('/'))).into_paginator().send();
                let mut out = Vec::new();
                while let Some(page) = pages.next().await {
                    out.extend(page.context("could not list files")?.contents().iter().filter_map(|o| o.key().map(String::from)));
                }
                // Some programs make an empty file for a folder.
                out.retain(|k| !k.ends_with('/'));
                Ok(out)
            }
        }
    }

    pub async fn remove(&self, key: &str) -> anyhow::Result<()> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.remove(&Self::within(place, kinds, key)?)).await,
            Files::Folder(folder) => match tokio::fs::remove_file(Self::path(folder, key)?).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("could not remove a file"),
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
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("could not remove files"),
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
                let good_for = aws_sdk_s3::presigning::PresigningConfig::expires_in(std::time::Duration::from_secs(300))?;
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
        // What is locked stays as it is.
        files.keep("seals/1.json", b"seal".to_vec(), Utc::now()).await.unwrap();
        assert!(files.put("seals/1.json", b"other".to_vec()).await.is_err());
        assert_eq!(files.get("seals/1.json").await.unwrap().unwrap(), b"seal");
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
        for (its, whole_key) in
            [("directory/public.json", "directory/public/t.json"), ("directory/requests/1.json", "directory/requests/t/1.json"), ("events/2/1", "events/t/2/1")]
        {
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
