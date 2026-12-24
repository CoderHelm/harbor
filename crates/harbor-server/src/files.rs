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
        client: Clients,
        bucket: String,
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

/// The beginning of the key of everything that is asked of a payment provider.
#[cfg(feature = "aws")]
pub(crate) const PAYMENTS: &str = "payments/";

/// What is about payments is reached with credentials of its own, and those reach nothing else.
#[cfg(feature = "aws")]
#[derive(Clone)]
pub struct Clients {
    pub payments: aws_sdk_s3::Client,
    pub rest: aws_sdk_s3::Client,
}

#[cfg(feature = "aws")]
impl Clients {
    fn of(&self, key: &str) -> &aws_sdk_s3::Client {
        if key.starts_with(PAYMENTS) { &self.payments } else { &self.rest }
    }
}

#[cfg(feature = "aws")]
impl From<aws_sdk_s3::Client> for Clients {
    fn from(one: aws_sdk_s3::Client) -> Self {
        Clients { payments: one.clone(), rest: one }
    }
}

/// What a place may keep. Everything that leaves Harbor leaves as a file of another kind,
/// such as `events/` or `payments/asks/`, so nothing can leave a place. The last is where the
/// pretend payment provider keeps its books.
pub(crate) const KINDS: &[&str] = &["imports", "exports", "jobs", "moves", "photos", "images", "payments/demo"];

/// What a team may keep. The last ones are read by functions that know the team from the
/// place in the store, so what a team writes there can only ever be its own.
pub(crate) const TEAM_KINDS: &[&str] = &[
    "imports",
    "exports",
    "jobs",
    "moves",
    "photos",
    "images",
    "events",
    "directory/requests",
    "directory/answers",
    "directory/public",
    "payments/asks",
    "payments/answers",
    "payments/begun",
    "payments/asking",
    "payments/stopped",
    "asked",
];

/// Where a browser sends a file.
pub enum Upload {
    /// Straight to the bucket.
    Url(String),
    /// Through this program.
    Here,
}

impl Files {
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
        let rest = |kind: &&str| key.strip_prefix(*kind).filter(|r| r.starts_with(['/', '.'])).map(|r| format!("{kind}/{place}{r}"));
        kinds.iter().find_map(rest).context("no files of this kind are kept here")
    }

    pub async fn put(&self, key: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.put(&Self::within(place, kinds, key)?, bytes)).await,
            Files::Folder(folder) => {
                let path = Self::path(folder, key)?;
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, bytes).await.context("could not store a file")
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                client.of(key).put_object().bucket(bucket).key(key).body(bytes.into()).send().await.context("could not store a file")?;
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
            Files::Bucket { client, bucket, .. } => {
                match client.of(key).put_object().bucket(bucket).key(key).if_none_match("*").body(bytes.into()).send().await {
                    Ok(_) => Ok(true),
                    Err(e) if e.code() == Some("PreconditionFailed") => Ok(false),
                    Err(e) => Err(e).context("could not store a file"),
                }
            }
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
            Files::Bucket { client, bucket, lists } => match client.of(key).get_object().bucket(bucket).key(key).send().await {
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
            // Whoever may not list everything is told "not allowed" about a file that is not there, but may list its own.
            Files::Bucket { client, bucket, lists: false } => {
                let found = client.of(key).list_objects_v2().bucket(bucket).prefix(key).send().await.context("could not see when a file was stored")?;
                let Some(at) = found.contents().iter().find(|o| o.key() == Some(key)).and_then(|o| o.last_modified()) else { return Ok(None) };
                Ok(Some(DateTime::from_timestamp(at.secs(), at.subsec_nanos()).context("not a time")?))
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => match client.of(key).head_object().bucket(bucket).key(key).send().await {
                Ok(object) => {
                    let at = object.last_modified().context("the store does not say when a file was stored")?;
                    Ok(Some(DateTime::from_timestamp(at.secs(), at.subsec_nanos()).context("not a time")?))
                }
                Err(e) if e.as_service_error().is_some_and(|s| s.is_not_found()) => Ok(None),
                Err(e) => Err(e).context("could not see when a file was stored"),
            },
        }
    }

    /// The file with its tag, which is another one after every change.
    pub async fn tagged(&self, key: &str) -> anyhow::Result<Option<(Vec<u8>, String)>> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.tagged(&Self::within(place, kinds, key)?)).await,
            Files::Folder(_) => Ok(self.get(key).await?.map(|bytes| {
                let tag = tag(&bytes);
                (bytes, tag)
            })),
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, lists } => match client.of(key).get_object().bucket(bucket).key(key).send().await {
                Ok(object) => {
                    let tag = object.e_tag().context("a file has no tag")?.to_string();
                    Ok(Some((object.body.collect().await?.to_vec(), tag)))
                }
                Err(e) if e.as_service_error().is_some_and(|s| s.is_no_such_key()) => Ok(None),
                Err(e) if !lists && e.code() == Some("AccessDenied") => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
        }
    }

    /// Stores a file only when it is still the one with this tag, or still missing without one. False when it is not.
    pub async fn swap(&self, key: &str, bytes: Vec<u8>, was: Option<&str>) -> anyhow::Result<bool> {
        match self {
            Files::Within { files, place, kinds } => Box::pin(files.swap(&Self::within(place, kinds, key)?, bytes, was)).await,
            Files::Folder(folder) => {
                let (path, was) = (Self::path(folder, key)?, was.map(String::from));
                tokio::task::spawn_blocking(move || swap_here(&path, &bytes, was.as_deref())).await?
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                let put = client.of(key).put_object().bucket(bucket).key(key).body(bytes.into());
                let put = match was {
                    Some(tag) => put.if_match(tag),
                    None => put.if_none_match("*"),
                };
                match put.send().await {
                    Ok(_) => Ok(true),
                    Err(e) if matches!(e.code(), Some("PreconditionFailed" | "ConditionalRequestConflict" | "NoSuchKey")) => Ok(false),
                    Err(e) => Err(e).context("could not store a file"),
                }
            }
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
                        let key = format!("{at}/{}", entry.file_name().to_string_lossy());
                        if entry.file_type().await?.is_dir() { open.push(key) } else { out.push(key) }
                    }
                }
                out.sort();
                Ok(out)
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                let mut pages = client.of(prefix).list_objects_v2().bucket(bucket).prefix(format!("{}/", prefix.trim_end_matches('/'))).into_paginator().send();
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
                client.of(key).delete_object().bucket(bucket).key(key).send().await.context("could not remove a file")?;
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
                let found = client.of(prefix).list_objects_v2().bucket(bucket).prefix(prefix).send().await.context("could not list files")?;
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
                let request = client.of(key).put_object().bucket(bucket).key(key).content_length(size).presigned(good_for).await?;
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
                let request = client.of(key).get_object().bucket(bucket).key(key).response_content_disposition(named).presigned(good_for).await?;
                Ok(Some(request.uri().to_string()))
            }
        }
    }
}

fn tag(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// The lock is a file of its own, so that two programs on one machine take turns.
fn swap_here(path: &Path, bytes: &[u8], was: Option<&str>) -> anyhow::Result<bool> {
    std::fs::create_dir_all(path.parent().context("not a file key")?)?;
    let lock = std::fs::File::create(path.with_extension("lock"))?;
    lock.lock()?;
    let there = match std::fs::read(path) {
        Ok(bytes) => Some(tag(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("could not read a file"),
    };
    if there.as_deref() != was {
        return Ok(false);
    }
    let new = path.with_extension("new");
    std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, path)).context("could not store a file")?;
    Ok(true)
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
    async fn of_two_who_change_the_same_file_one_is_told_no() {
        let files = Files::Folder(tempfile::tempdir().unwrap().keep());
        assert!(files.swap("asked/now.json", b"1".to_vec(), None).await.unwrap());
        assert!(!files.swap("asked/now.json", b"2".to_vec(), None).await.unwrap());
        let (_, tag) = files.tagged("asked/now.json").await.unwrap().unwrap();
        let both = futures_util::future::join_all((2..10).map(|n| files.swap("asked/now.json", vec![n], Some(&tag)))).await;
        assert_eq!(both.into_iter().filter(|b| *b.as_ref().unwrap()).count(), 1);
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
        // Not even with a key made to climb out. A slash or a dot that is written another way is only a part of a name.
        for key in ["payments/demo/../b/1", "payments/demo//b/1", "payments/demo/./1", "payments/../payments/demo/b/1", "/payments/demo/1", "payments/demo/"] {
            assert!(a.put(key, vec![]).await.is_err() && a.get(key).await.is_err() && a.list(key).await.is_err() && a.remove(key).await.is_err(), "{key}");
        }
        for odd in ["payments/demo/..%2fb%2f1", "payments/demo/%2e%2e%2fb%2f1", "payments/demo/..\\b\\1", "payments/demo/b"] {
            a.put(odd, b"mine".to_vec()).await.unwrap();
            assert!(whole.get(&odd.replace("payments/demo/", "payments/demo/a/")).await.unwrap().is_some(), "{odd}");
        }
        assert!(b.list("payments/demo").await.unwrap().is_empty());
        assert!(b.get("imports/../a/1/0").await.is_err());
        assert!(b.get("exports./../a/1").await.is_err());
        let team = Files::Within { files: Box::new(whole.clone()), place: "t".into(), kinds: TEAM_KINDS };
        for (its, whole_key) in
            [("directory/public.json", "directory/public/t.json"), ("directory/requests/1.json", "directory/requests/t/1.json"), ("events/2/1", "events/t/2/1")]
        {
            team.put(its, vec![1]).await.unwrap();
            assert_eq!(whole.get(whole_key).await.unwrap(), Some(vec![1]), "{its}");
        }
        for key in
            ["directory/other", "directory/publicity/1", "payments/demo/1", "payments/1", "mail/requests/1.json", "hosted/1.json", "updates/requests/1.json"]
        {
            assert!(team.put(key, vec![]).await.is_err(), "{key}");
        }
        whole.remove_under("imports/a/").await.unwrap();
        assert_eq!(a.get("imports/1/0").await.unwrap(), None);
    }
}
