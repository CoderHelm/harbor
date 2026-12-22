//! Somebody who signs in, as a browser does it. The rest of the stories come in with a key, and a
//! key is never asked to prove who holds it.

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};

use crate::world::{Reply, World, number, string};

pub struct Person {
    cookie: String,
}

/// Something serious that somebody does, with the key of their one press of the button.
pub struct Press {
    method: &'static str,
    path: String,
    body: Value,
    version: Option<i64>,
    key: String,
}

impl Press {
    fn new(path: String, body: Value) -> Self {
        Self { method: "POST", path, body, version: None, key: uuid::Uuid::new_v4().to_string() }
    }

    pub fn refund(payment: &str) -> Self {
        Self::new(format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Asked at the desk", "owes_less": false }))
    }
}

impl World {
    /// Signs somebody in with a link that works once. The first one becomes an administrator.
    pub async fn sign_in(&self) -> Result<Person> {
        let said = self.command(&["sign-in-link", "finance@example.com", "--name", "Finance"]).await?;
        let token = said.lines().find_map(|l| l.split_once("/sign-in#")).context("there was no link")?.1.trim().to_string();
        let at = self.http.post(format!("{}/v1/session", self.doors[0])).header("x-harbor-request", "1").json(&json!({ "token": token }));
        let said = at.send().await?;
        ensure!(said.status().is_success(), "signing in was answered {}", said.status());
        let cookie = said.headers().get("set-cookie").context("there was no session")?.to_str()?;
        Ok(Person { cookie: cookie.split(';').next().unwrap_or_default().to_string() })
    }

    pub async fn press_on_run(&self, run: &str, action: &str) -> Result<Press> {
        let path = format!("/v1/billing/runs/{run}");
        let version = number(&self.get(&path).await?, "/version");
        Ok(Press { version: Some(version), ..Press::new(path, json!({ "action": action })) })
    }

    /// Gives the club's provider account another name, which is a change like any other to it.
    pub fn press_to_rename_provider(&self, name: &str) -> Press {
        let mut part = self.provider_part();
        part["provider"]["id"] = self.provider_account.clone().into();
        part["provider"]["name"] = name.into();
        Press::new(format!("/v1/clubs/{}/billing", self.club), part)
    }

    pub async fn provider_name(&self) -> Result<String> {
        let (name,): (Option<String>,) =
            sqlx::query_as("SELECT name FROM billing.provider_account WHERE id = $1::uuid").bind(&self.provider_account).fetch_one(&self.pool).await?;
        Ok(name.unwrap_or_default())
    }

    /// Sends it from Harbor's own page, or as another site would make a browser send it.
    async fn send_press(&self, who: &Person, press: &Press, own_page: bool) -> Result<Reply> {
        let mut r = self.http.request(press.method.parse()?, format!("{}{}", self.doors[0], press.path));
        r = r.header("cookie", &who.cookie).header("idempotency-key", &press.key).json(&press.body);
        if own_page {
            r = r.header("x-harbor-request", "1");
        }
        if let Some(version) = press.version {
            r = r.header("if-match", format!("\"{version}\""));
        }
        let said = r.send().await?;
        let status = said.status().as_u16();
        Ok(Reply { to: format!("{} {}", press.method, press.path), status, body: serde_json::from_slice(&said.bytes().await?).unwrap_or(Value::Null) })
    }

    pub async fn press(&self, who: &Person, press: &Press) -> Result<Reply> {
        self.send_press(who, press, true).await
    }

    pub async fn press_from_another_site(&self, who: &Person, press: &Press) -> Result<Reply> {
        self.send_press(who, press, false).await
    }

    /// Too long after signing in, this has to be refused with the reason that makes a page ask again.
    pub async fn has_to_prove_again(&self, who: &Person, press: &Press) -> Result<()> {
        let said = self.press(who, press).await?;
        ensure!(said.status == 403 && string(&said.body, "/type") == "prove_again", "{} was answered {}: {}", said.to, said.status, said.body);
        Ok(())
    }

    /// Does it, and once more with the same key. Both answers have to be about the same thing.
    pub async fn press_twice(&self, who: &Person, press: &Press) -> Result<Value> {
        let first = self.press(who, press).await?.done()?;
        let again = self.press(who, press).await?.done()?;
        ensure!(first["id"] == again["id"], "the same press did two things: {first} and {again}");
        Ok(first)
    }
}
