//! Somebody who signs in, as a browser does it. The rest of the stories come in with a key, and a
//! key is never asked to prove who holds it.

use anyhow::{Context, Result, anyhow, ensure};
use chrono::TimeDelta;
use serde_json::{Value, json};

use crate::world::{FINANCE, Kept, Reply, World, list, number, string};

pub(crate) const AT_THE_DESK: [(&str, &str); 2] = [("Finance", "finance@example.com"), ("Manager", "manager@example.com")];

pub struct Person {
    cookie: String,
}

const COLLEAGUE: (&str, &str) = ("Evening desk", "desk@example.com");

/// Something serious that somebody does, with the key of their one press of the button.
pub struct Press {
    method: &'static str,
    path: String,
    body: Value,
    version: Option<i64>,
    key: String,
}

impl Press {
    pub fn new(path: String, body: Value) -> Self {
        Self { method: "POST", path, body, version: None, key: uuid::Uuid::new_v4().to_string() }
    }

    pub fn changes(path: String, version: i64, body: Value) -> Self {
        Self { method: "PATCH", version: Some(version), ..Self::new(path, body) }
    }

    /// For what has to be as they last saw it.
    pub fn as_seen(path: String, version: i64, body: Value) -> Self {
        Self { version: Some(version), ..Self::new(path, body) }
    }

    /// Pressed once more, with a yes to what was asked. One without a request has it in its address.
    pub fn with_yes(&self, field: &str) -> Self {
        let mut again = Self::new(self.path.clone(), self.body.clone());
        match again.body.as_object_mut() {
            Some(body) => drop(body.insert(field.into(), true.into())),
            None => again.path += &format!("?{field}=true"),
        }
        again
    }

    pub fn refund(payment: &str) -> Self {
        Self::new(format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Asked at the desk", "owes_less": false }))
    }

    pub fn part_of_a_refund(payment: &str, amount: i64) -> Self {
        Self::new(format!("/v1/payments/{payment}/refunds"), json!({ "reason": "Asked at the desk", "owes_less": false, "amount_minor": amount }))
    }

    /// They looked in the provider's own records, and say that it is not there.
    pub fn let_go(payment: &str) -> Self {
        Self::new(format!("/v1/payments/{payment}/let-go"), json!({ "looked_there": true, "reason": "It is not in the provider's records" }))
    }

    pub fn cash(account: &str, amount: i64) -> Self {
        Self::new("/v1/payments".into(), json!({ "account_id": account, "amount_minor": amount, "how": "cash" }))
    }
}

impl World {
    /// Lets the second one at the desk in, with the same role as the first. A Harbor that knows no
    /// roles lets everybody do everything.
    pub(crate) async fn invite(&self) -> Result<()> {
        let roles = self.send(FINANCE, "GET", "/v1/roles", &[], None).await?;
        if !roles.body["roles"].is_array() {
            return Ok(());
        }
        let all = list(&roles.body["roles"]).iter().find(|r| r["everything"] == true).context("no role may do everything")?;
        let (name, email) = AT_THE_DESK[1];
        let who = json!({ "name": name, "email": email, "way": "link", "roles": [{ "role_id": all["id"], "clubs": null }] });
        self.post_as(FINANCE, "/v1/staff", who).await?.done().map(drop)
    }

    /// The session of one of the two at the desk. They sign in again well before it is too old.
    pub(crate) async fn signed_in(&self, n: usize) -> Result<String> {
        let mut sessions = self.sessions.lock().await;
        let now = self.clock.now()?;
        if let Some((cookie, _)) = sessions[n].as_ref().filter(|(_, at)| now - *at < TimeDelta::minutes(5)) {
            return Ok(cookie.clone());
        }
        let cookie = self.sign_in_as(n).await?.cookie;
        sessions[n] = Some((cookie.clone(), now));
        Ok(cookie)
    }

    /// The first of the two at the desk signs in, in a session of its own.
    pub async fn sign_in(&self) -> Result<Person> {
        self.sign_in_as(0).await
    }

    /// With a link that works once. The first one ever becomes an administrator.
    async fn sign_in_as(&self, n: usize) -> Result<Person> {
        let (name, email) = AT_THE_DESK[n];
        self.comes_in_with_a_link(name, email).await
    }

    /// Somebody whose role lets them do only this, who has just signed in.
    pub async fn a_colleague_who_may(&self, may: &[&str]) -> Result<Person> {
        let (name, email) = COLLEAGUE;
        let role = self.at_the_desk("/v1/roles", json!({ "name": name, "about": "", "permissions": may })).await?.done()?;
        let who = json!({ "name": name, "email": email, "way": "link", "roles": [{ "role_id": role["id"], "clubs": null }] });
        self.at_the_desk("/v1/staff", who).await?.done()?;
        self.comes_in_with_a_link(name, email).await
    }

    /// Harbor locks itself when nobody uses it for a while. The colleague shows that it is them and goes on.
    pub async fn the_colleague_is_back(&self) -> Result<Person> {
        let (name, email) = COLLEAGUE;
        self.comes_in_with_a_link(name, email).await
    }

    /// The front desk's own button: what a member owes on the screen, from the card on file that was named to them.
    pub async fn press_at_the_front_desk(&self, n: usize, owed: i64) -> Result<Press> {
        let account = self.get(&format!("/v1/billing/accounts/{}", self.account(n))).await?;
        let card = list(&account["methods"]).iter().find(|m| m["is_default"] == true).context("they have no card on file")?;
        let body = json!({ "club_id": self.club, "person_id": self.told[n].person, "method_id": card["id"], "amount_minor": owed, "owed_minor": owed });
        Ok(Press::new("/v1/desk/charges".into(), body))
    }

    async fn comes_in_with_a_link(&self, name: &str, email: &str) -> Result<Person> {
        let said = self.command(&["sign-in-link", email, "--name", name]).await?;
        let token = said.lines().find_map(|l| l.split_once("/sign-in#")).context("there was no link")?.1.trim().to_string();
        let at = self.ask(0, "POST", "/v1/session")?.header("x-harbor-request", "1").json(&json!({ "token": token }));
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
        let mut r = self.ask(0, press.method, &press.path)?;
        r = r.header("cookie", &who.cookie).header("idempotency-key", &press.key).json(&press.body);
        if own_page {
            r = r.header("x-harbor-request", "1");
        }
        if let Some(version) = press.version {
            r = r.header("if-match", format!("\"{version}\""));
        }
        let said = r.send().await?;
        let status = said.status().as_u16();
        let body = serde_json::from_slice(&said.bytes().await?).unwrap_or(Value::Null);
        self.quiet().await?;
        Ok(Reply { to: format!("{} {}", press.method, press.path), status, body })
    }

    pub async fn press(&self, who: &Person, press: &Press) -> Result<Reply> {
        let Some(payment) = press.path.strip_suffix("/keep-credit") else { return self.send_press(who, press, true).await };
        let pressed = self.clock.now()?;
        let before = self.get(payment).await?;
        let said = self.send_press(who, press, true).await?;
        if said.status < 300 {
            // Where Harbor does not say how much it was, all of it counts as kept, and nothing is excused any more.
            let amount = before["twice_minor"].as_i64().unwrap_or(i64::MAX);
            let kept = Kept { at: pressed, account: string(&before, "/account_id"), amount };
            self.kept.lock().map_err(|_| anyhow!("nobody knows what was kept"))?.push(kept);
        }
        Ok(said)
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

    /// A new key that may do only this.
    pub async fn key(&self, may: &[&str]) -> Result<String> {
        let said = self.command(&[&["api-key", "Another program"][..], may].concat()).await?;
        Ok(said.lines().last().context("no key was made")?.trim().to_string())
    }

    /// The same press by a program with a key.
    pub async fn press_with_key(&self, key: &str, press: &Press) -> Result<Reply> {
        let mut r = self.ask(0, press.method, &press.path)?;
        r = r.header("x-api-key", key).header("idempotency-key", &press.key).json(&press.body);
        if let Some(version) = press.version {
            r = r.header("if-match", format!("\"{version}\""));
        }
        let said = r.send().await?;
        let status = said.status().as_u16();
        let body = serde_json::from_slice(&said.bytes().await?).unwrap_or(Value::Null);
        self.quiet().await?;
        Ok(Reply { to: format!("{} {}", press.method, press.path), status, body })
    }

    /// Another program writes down the cash that a member handed over.
    pub async fn takes_cash_with(&mut self, key: &str, n: usize, amount: i64) -> Result<()> {
        self.press_with_key(key, &Press::cash(self.account(n), amount)).await?.done()?;
        self.told[n].hand_in += amount;
        Ok(())
    }

    pub async fn refused_to_a_key(&self, key: &str, press: &Press) -> Result<()> {
        let said = self.press_with_key(key, press).await?;
        ensure!(said.status == 403, "a key was not refused: {} was answered {}: {}", said.to, said.status, said.body);
        Ok(())
    }

    /// How much one may give back of a payment without the permission for more.
    pub async fn limit_refunds(&self, version: i64, most: i64) -> Result<()> {
        let path = format!("/v1/clubs/{}/billing", self.club);
        self.post_version(FINANCE, "PATCH", &path, version, json!({ "refund_limit_minor": most })).await?.done().map(drop)
    }
}
