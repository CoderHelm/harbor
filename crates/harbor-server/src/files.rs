//! Where files are kept: a folder on this machine, or a bucket.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};

#[derive(Clone)]
pub enum Files {
    Folder(PathBuf),
    #[cfg(feature = "aws")]
    Bucket {
        client: aws_sdk_s3::Client,
        bucket: String,
        /// Where signed papers and seals are: a bucket that lets nobody change or delete before the day it was told.
        kept: String,
    },
}

/// Where a browser sends a file.
pub enum Upload {
    /// Straight to the bucket.
    Url(String),
    /// Through this program.
    Here,
}

/// What is kept where the storage itself refuses a change.
fn is_kept(key: &str) -> bool {
    key.starts_with("documents/signed/") || key.starts_with("seals/")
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
            Files::Folder(_) => self.remove(key).await,
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, kept } => {
                let home = Self::home(bucket, kept, key);
                let all = client.list_object_versions().bucket(home).prefix(key).send().await.context("could not look up a file")?;
                let versions = all.versions().iter().filter(|v| v.key() == Some(key)).filter_map(|v| v.version_id());
                let marks = all.delete_markers().iter().filter(|v| v.key() == Some(key)).filter_map(|v| v.version_id());
                for version in versions.chain(marks) {
                    client.delete_object().bucket(home).key(key).version_id(version).send().await.context("could not remove a file")?;
                }
                Ok(())
            }
        }
    }

    fn path(folder: &Path, key: &str) -> anyhow::Result<PathBuf> {
        let key = Path::new(key);
        if !key.components().all(|c| matches!(c, Component::Normal(_))) {
            bail!("not a file key");
        }
        Ok(folder.join(key))
    }

    pub async fn put(&self, key: &str, bytes: Vec<u8>) -> anyhow::Result<()> {
        match self {
            Files::Folder(folder) => {
                let path = Self::path(folder, key)?;
                if let Some(parent) = path.parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&path, bytes).await.context("could not store a file")
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, .. } => {
                client.put_object().bucket(bucket).key(key).body(bytes.into()).send().await.context("could not store a file")?;
                Ok(())
            }
        }
    }

    /// The file, or nothing when it was never stored.
    pub async fn get(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        match self {
            Files::Folder(folder) => match tokio::fs::read(Self::path(folder, key)?).await {
                Ok(bytes) => Ok(Some(bytes)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket, kept } => match client.get_object().bucket(Self::home(bucket, kept, key)).key(key).send().await {
                Ok(object) => Ok(Some(object.body.collect().await?.to_vec())),
                Err(e) if e.as_service_error().is_some_and(|s| s.is_no_such_key()) => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
        }
    }

    pub async fn remove(&self, key: &str) -> anyhow::Result<()> {
        match self {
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

    pub async fn upload(&self, key: &str, size: i64) -> anyhow::Result<Upload> {
        match self {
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
