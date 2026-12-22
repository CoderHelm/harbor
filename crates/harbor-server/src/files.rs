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
    },
}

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
            Files::Bucket { client, bucket } => {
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
            Files::Bucket { client, bucket } => match client.get_object().bucket(bucket).key(key).send().await {
                Ok(object) => Ok(Some(object.body.collect().await?.to_vec())),
                Err(e) if e.as_service_error().is_some_and(|s| s.is_no_such_key()) => Ok(None),
                Err(e) => Err(e).context("could not read a file"),
            },
        }
    }

    /// The keys in a folder.
    pub async fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        match self {
            Files::Folder(folder) => {
                let mut out = Vec::new();
                let mut entries = match tokio::fs::read_dir(Self::path(folder, prefix)?).await {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
                    other => other?,
                };
                while let Some(entry) = entries.next_entry().await? {
                    out.push(format!("{prefix}/{}", entry.file_name().to_string_lossy()));
                }
                out.sort();
                Ok(out)
            }
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket } => {
                let mut out = Vec::new();
                let mut pages = client.list_objects_v2().bucket(bucket).prefix(format!("{prefix}/")).into_paginator().send();
                while let Some(page) = pages.next().await {
                    out.extend(page.context("could not list files")?.contents().iter().filter_map(|o| o.key().map(Into::into)));
                }
                Ok(out)
            }
        }
    }

    pub async fn remove(&self, key: &str) -> anyhow::Result<()> {
        match self {
            Files::Folder(folder) => match tokio::fs::remove_file(Self::path(folder, key)?).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("could not remove a file"),
                _ => Ok(()),
            },
            #[cfg(feature = "aws")]
            Files::Bucket { client, bucket } => {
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
            Files::Bucket { client, bucket } => {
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
            Files::Bucket { client, bucket } => {
                let good_for = aws_sdk_s3::presigning::PresigningConfig::expires_in(std::time::Duration::from_secs(300))?;
                let named = format!("attachment; filename=\"{name}\"");
                let request = client.get_object().bucket(bucket).key(key).response_content_disposition(named).presigned(good_for).await?;
                Ok(Some(request.uri().to_string()))
            }
        }
    }
}
