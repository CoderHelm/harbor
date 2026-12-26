//! The one message member sign-in sends. Sending email is not part of Harbor yet, so on a
//! developer's machine it is a file and on AWS it is refused.

use serde::Serialize;
use uuid::Uuid;

use crate::app::App;
use crate::error::Result;
use crate::files::Files;

/// Holds a working code, so whoever sends it must not keep the text or write it to a log.
#[derive(Serialize)]
pub struct Code {
    pub attempt: Uuid,
    pub email: String,
    /// None for somebody new.
    pub person: Option<Uuid>,
    pub app: String,
    pub code: String,
}

impl Code {
    pub fn subject(&self) -> String {
        format!("{} {} is your sign-in code", &self.code[..4], &self.code[4..])
    }
    pub fn text(&self) -> String {
        format!(
            "Your code for {} is {} {}.\n\nIt works for 10 minutes. Nobody from the club will ever ask you for it.\nIf you did not ask for it, you do not need to do anything.\n",
            self.app,
            &self.code[..4],
            &self.code[4..]
        )
    }
}

/// On a developer's machine the message is a file. Anywhere else there is no way out yet, and
/// saying so in the log is better than a code left in a bucket.
pub async fn send_code(app: &App, code: &Code) -> Result<()> {
    if !matches!(app.files, Files::Folder(_)) {
        return Err(anyhow::anyhow!("no way to send messages is set up, so members cannot sign in yet").into());
    }
    let text = format!("To: {}\nSubject: {}\n\n{}", code.email, code.subject(), code.text());
    app.files.put(&format!("mail/{}.txt", code.attempt), text.into_bytes()).await?;
    tracing::info!("a sign-in code was written to mail/{}.txt in the folder of files", code.attempt);
    Ok(())
}
