//! The one message member sign-in sends. On this machine it is a file in the folder of files. Where there is no such
//! folder nothing can be sent, and no page offers a code.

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

pub fn can_send(app: &App) -> bool {
    matches!(app.files, Files::Folder(_))
}

/// Tells a member that a way to sign in was added or taken away. The change stands even when this fails.
pub async fn tell_way(app: &App, to: &str, what: &str) {
    let text = format!(
        "To: {to}\nSubject: {what}\n\n{what}\n\nIf it was you, you do not need to do anything. If not, sign in with a code by email, take it away again and sign out everywhere. Or tell the club.\n"
    );
    let sent = if can_send(app) {
        app.files.put(&format!("mail/{}.txt", Uuid::now_v7()), text.into_bytes()).await
    } else {
        Err(anyhow::anyhow!("no way to send messages is set up"))
    };
    if let Err(e) = sent {
        tracing::error!(error = %format!("{e:#}"), "a member could not be told that a way to sign in changed");
    }
}

/// Tells the emails that were on record that there is a new one. The new one is not written out, since
/// whoever reads the old one may not be the member any more.
pub async fn send_change(app: &App, change: Uuid, to: &[String], name: &str, link: Option<&str>) -> Result<()> {
    let object = link.map_or_else(|| "tell the club at once.".to_string(), |l| format!("open this link and the club stops it:\n{l}"));
    let mut all = Ok(());
    for (n, to) in to.iter().enumerate() {
        let text = format!(
            "To: {to}\nSubject: Your email at the club was changed\n\nHello {name},\n\nThe club has another email for you now, and whoever reads it can sign in as you.\n\nIf you asked for this, you do not need to do anything. If you did not, {object}\n"
        );
        // One that cannot be reached keeps nobody else from being told.
        if let Err(e) = app.files.put(&format!("mail/{change}-{n}.txt"), text.into_bytes()).await {
            all = Err(e.into());
        }
    }
    all
}

/// On a developer's machine the message is a file. Anywhere else there is no way out, and
/// saying so in the log is better than a code left in a bucket.
pub async fn send_code(app: &App, code: &Code) -> Result<()> {
    if !can_send(app) {
        return Err(anyhow::anyhow!("no way to send messages is set up, so members cannot sign in yet").into());
    }
    let text = format!("To: {}\nSubject: {}\n\n{}", code.email, code.subject(), code.text());
    app.files.put(&format!("mail/{}.txt", code.attempt), text.into_bytes()).await?;
    tracing::info!("a sign-in code was written to mail/{}.txt in the folder of files", code.attempt);
    Ok(())
}
