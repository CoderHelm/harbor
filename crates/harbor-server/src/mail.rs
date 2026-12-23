//! Emails Harbor writes itself. Each is left as a file, and a function outside the network
//! sends it. On a person's own machine it stays a file.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::files::Files;

const ASKED: &str = "mail/requests";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mail {
    pub to: String,
    pub subject: String,
    pub text: String,
}

/// Leaves an email to be sent. Nothing in it may break out of its line in the head of the email.
pub async fn send(files: &Files, mail: &Mail) -> anyhow::Result<()> {
    crate::change::something_left();
    anyhow::ensure!(!mail.to.chars().chain(mail.subject.chars()).any(char::is_control), "an email needs a plain address and subject");
    files.put(&format!("{ASKED}/{}.json", Uuid::now_v7()), serde_json::to_vec(mail)?).await.context("an email could not be handed on")
}

/// Whether this can be an email address. That it is somebody's is only proven by using it.
pub fn good_address(email: &str) -> bool {
    email.len() < 255
        && !email.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, ',' | ';' | '<' | '>' | '"'))
        && email.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.') && !d.contains('@') && !d.starts_with('.') && !d.ends_with('.'))
}
