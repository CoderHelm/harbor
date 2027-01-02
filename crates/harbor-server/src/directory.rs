//! Speaks to the directories staff sign in with: Microsoft, Okta, Google, any other OpenID
//! Connect provider, and the password accounts of the install itself.
//!
//! On AWS this runs in a function of its own, outside the database's network. The API leaves a
//! question as a file, and the answer comes back as one. Secrets are read and written here
//! only, and what the API sends or keeps of them is sealed so that nothing else can open it.

use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use chrono::{DateTime, Utc};
use jsonwebtoken::jwk::JwkSet;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use reqwest::Url;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::files::{Files, TEAM_KINDS};
use crate::sealed::{self, Key};
use crate::signin::PasswordPage;

/// The password accounts of the install. Any other way to sign in is the id of a provider.
pub const PASSWORD: &str = "password";
/// Where the key that seals things for this function is published.
const PUBLIC_KEY: &str = "directory/public.json";
/// The name a team's password accounts are kept under.
pub(crate) const OWN: &str = "accounts";
const MOST_BYTES: usize = 1_000_000;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum Question {
    /// Make the sealing key if there is none.
    Ready,
    /// Look a provider up, and keep its secret when one is sent.
    Check { provider: Uuid, kind: String, issuer: String, client_id: String, secret: Option<String> },
    /// Turn the code from a sign-in page into who signed in.
    Exchange { way: String, code: String, verifier: String, back_to: String, nonce: String, groups_claim: Option<String> },
    /// Does the directory still know this person?
    Still { way: String, sealed: String, groups_claim: Option<String> },
    /// Does this provider answer at all?
    Reach { way: String },
    /// Throw a provider's secret away.
    Forget { provider: Uuid },
    /// Change a password account.
    Account {
        act: Act,
        username: String,
        name: String,
        /// How a first invitation goes out, where the club has a verified domain. Without it AWS sends its own email.
        #[serde(default)]
        letter: Option<Letter>,
    },
    /// Make the password accounts of a team, which are its own. Asked again, it finds what it made.
    Open { origin: String, name: String },
    /// Throw away the password accounts of a team and every secret it has.
    Close,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Letter {
    /// The sender, such as "Tidewater <hello@example.com>".
    pub from: String,
    /// Where Harbor is opened.
    pub address: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Invite,
    /// A new first password in a new email, also where the first email never went out.
    InviteAgain,
    Off,
    On,
    /// Forget the authenticator app, so that the next sign in sets up a new one.
    NewSecondStep,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Answer {
    pub trouble: Option<Trouble>,
    pub who: Option<Who>,
    /// What to send with the next `Still`. Only this module can open it.
    pub sealed: Option<String>,
    /// The provider's sign-in page.
    pub authorize_url: Option<String>,
    /// What to ask it for, out of what it says it offers.
    pub scopes: Option<String>,
    /// The sign-in page of the password accounts that were made.
    pub page: Option<PasswordPage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trouble {
    pub kind: TroubleKind,
    /// For staff to read. Holds no secret and nothing about a person.
    pub text: String,
    /// When another try can help, where that is known.
    #[serde(default)]
    pub after: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TroubleKind {
    /// The directory says this person may not come in any more.
    Gone,
    /// This sign in is not good. Another may be.
    Refused,
    /// How it is set up is wrong, and an administrator has to act.
    Setup,
    /// No answer, or one that makes no sense. Trying again may help.
    Unreachable,
}

/// Who the directory says signed in.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Who {
    pub issuer: String,
    pub subject: String,
    pub email: String,
    pub email_verified: bool,
    pub name: String,
    pub groups: Vec<String>,
    pub amr: Vec<String>,
    pub acr: String,
    /// When they last typed a password or used a key, in seconds. Not every provider says.
    pub auth_time: Option<i64>,
    /// Google's word for the company an account belongs to.
    pub hosted_domain: Option<String>,
}

pub(crate) fn trouble(kind: TroubleKind, text: impl Into<String>) -> Trouble {
    Trouble { kind, text: text.into(), after: None }
}
pub(crate) type Told<T> = Result<T, Trouble>;

impl From<anyhow::Error> for Trouble {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!(error = %format!("{e:#}"), "the directory could not do its part");
        trouble(TroubleKind::Unreachable, "Something went wrong while asking the directory. Try again.")
    }
}

/// A provider as it was when it was checked. A secret is only ever sent to the addresses kept
/// beside it, so a changed question cannot send it somewhere else.
#[derive(Clone, Serialize, Deserialize)]
pub struct Kept {
    pub kind: String,
    pub issuer: String,
    pub client_id: String,
    pub authorize_url: String,
    pub token_url: String,
    pub keys_url: String,
    #[serde(default)]
    pub person_url: Option<String>,
    /// Whether the secret goes in the form and not in a header.
    #[serde(default)]
    pub in_form: bool,
    #[serde(default)]
    pub secret: Option<String>,
}

/// Where secrets are kept.
#[derive(Clone)]
pub enum Keep {
    /// Files only this account can read. For a copy on a person's own machine.
    Folder(PathBuf),
    /// Encrypted parameters of the install.
    #[cfg(feature = "aws")]
    Parameters { client: aws_sdk_ssm::Client, prefix: String },
}

impl Keep {
    /// The part that belongs to one team.
    pub(crate) fn within(&self, team: Uuid) -> Self {
        match self {
            Keep::Folder(folder) => Keep::Folder(folder.join("teams").join(team.to_string())),
            #[cfg(feature = "aws")]
            Keep::Parameters { client, prefix } => Keep::Parameters { client: client.clone(), prefix: format!("{prefix}/teams/{team}") },
        }
    }

    pub(crate) async fn get(&self, name: &str) -> anyhow::Result<Option<String>> {
        match self {
            Keep::Folder(folder) => match tokio::fs::read_to_string(folder.join(name)).await {
                Ok(text) => Ok(Some(text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e).context("a kept secret could not be read"),
            },
            #[cfg(feature = "aws")]
            Keep::Parameters { client, prefix } => match client.get_parameter().name(format!("{prefix}/{name}")).with_decryption(true).send().await {
                Ok(found) => Ok(found.parameter.and_then(|p| p.value)),
                Err(e) if e.as_service_error().is_some_and(|s| s.is_parameter_not_found()) => Ok(None),
                Err(e) => Err(e).context("a kept secret could not be read"),
            },
        }
    }

    /// Without `over`, a value already there stays, and that is an error.
    pub(crate) async fn put(&self, name: &str, value: &str, over: bool) -> anyhow::Result<()> {
        match self {
            Keep::Folder(folder) => {
                use tokio::io::AsyncWriteExt;
                tokio::fs::create_dir_all(folder).await?;
                let mut how = tokio::fs::OpenOptions::new();
                how.write(true).truncate(true);
                if over {
                    how.create(true)
                } else {
                    how.create_new(true)
                };
                #[cfg(unix)]
                how.mode(0o600);
                let mut file = how.open(folder.join(name)).await.context("a secret could not be kept")?;
                file.write_all(value.as_bytes()).await?;
                file.flush().await.context("a secret could not be kept")
            }
            #[cfg(feature = "aws")]
            Keep::Parameters { client, prefix } => {
                let kind = aws_sdk_ssm::types::ParameterType::SecureString;
                let put = client.put_parameter().name(format!("{prefix}/{name}")).value(value).r#type(kind).overwrite(over);
                put.send().await.map_err(|e| {
                    anyhow::anyhow!("a secret could not be kept: {}", e.as_service_error().map_or("no answer", |s| s.meta().code().unwrap_or("refused")))
                })?;
                Ok(())
            }
        }
    }

    /// Throws away everything in this part.
    pub(crate) async fn clear(&self) -> anyhow::Result<()> {
        match self {
            Keep::Folder(folder) => match tokio::fs::remove_dir_all(folder).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("secrets could not be thrown away"),
                _ => Ok(()),
            },
            #[cfg(feature = "aws")]
            Keep::Parameters { client, prefix } => {
                let mut pages = client.get_parameters_by_path().path(prefix).recursive(true).into_paginator().send();
                let mut names = Vec::new();
                while let Some(page) = pages.next().await {
                    names.extend(page.context("secrets could not be listed")?.parameters().iter().filter_map(|p| p.name().map(String::from)));
                }
                for name in names {
                    client.delete_parameter().name(name).send().await.context("a secret could not be thrown away")?;
                }
                Ok(())
            }
        }
    }

    pub(crate) async fn remove(&self, name: &str) -> anyhow::Result<()> {
        match self {
            Keep::Folder(folder) => match tokio::fs::remove_file(folder.join(name)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("a secret could not be thrown away"),
                _ => Ok(()),
            },
            #[cfg(feature = "aws")]
            Keep::Parameters { client, prefix } => match client.delete_parameter().name(format!("{prefix}/{name}")).send().await {
                Err(e) if !e.as_service_error().is_some_and(|s| s.is_parameter_not_found()) => Err(e).context("a secret could not be thrown away"),
                _ => Ok(()),
            },
        }
    }

    /// The key that seals things for whoever holds these secrets. Made when there is none.
    pub(crate) async fn key(&self) -> anyhow::Result<Key> {
        let text = match self.get("key").await? {
            Some(text) => text,
            None => {
                let made = Key::new()?.text()?;
                // Two at once make one key: the second finds the first one's.
                if self.put("key", &made, false).await.is_err() { self.get("key").await?.context("the sealing key could not be kept")? } else { made }
            }
        };
        Key::from_text(&text)
    }
}

/// The password accounts, where there are any.
#[derive(Clone)]
pub enum Accounts {
    None,
    #[cfg(feature = "aws")]
    Cognito {
        client: aws_sdk_cognitoidentityprovider::Client,
        pool: String,
        /// Sends the first invitations of a club that has a verified domain.
        mail: Option<aws_sdk_sesv2::Client>,
    },
    /// Each team has a pool of its own, made when the team is.
    #[cfg(feature = "aws")]
    Each(Arc<crate::hosted::teams::pools::Pools>),
}

/// The password accounts of one team as they are kept beside its secrets.
#[derive(Clone, Serialize, Deserialize)]
pub struct Own {
    pub pool: String,
    pub kept: Kept,
    pub page: PasswordPage,
}

pub struct Directory {
    keep: Keep,
    accounts: Accounts,
    /// How to reach the sign-in page of the password accounts.
    password: Option<Kept>,
    http: reqwest::Client,
    /// The team everything here is for, on a server that holds many. Its key, its secrets and
    /// its accounts are its own, and what is sealed names it.
    team: Option<Uuid>,
    /// Lets a provider run on this machine, to develop and test against.
    local: bool,
}

/// Refuses to look up names that lead into a private network.
pub(crate) struct PublicOnly;
impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| public(a.ip())).collect();
            if found.is_empty() {
                return Err("no public address".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

pub(crate) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            let shared = a == 100 && (64..128).contains(&b);
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast()
                || a == 0
                || shared
                || (a, b, c) == (192, 0, 0)
                || a == 198 && (18..20).contains(&b)
                || a >= 240)
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => public(IpAddr::V4(v4)),
            // Only the part of the address space that is handed out to the public, without 2002::/16 and 2001::/23: an address
            // there can carry an IPv4 address inside.
            None => {
                let [a, b, ..] = v6.segments();
                a & 0xe000 == 0x2000 && a != 0x2002 && !(a == 0x2001 && b < 0x200)
            }
        },
    }
}

impl Directory {
    pub fn new(keep: Keep, accounts: Accounts, password: Option<Kept>, local: bool) -> anyhow::Result<Self> {
        let mut http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            // A provider that sends us elsewhere is not the one that was checked.
            .redirect(reqwest::redirect::Policy::none())
            // A provider closes a connection that was quiet for a while. A code sent over it at that moment is lost, and is not sent again.
            .pool_max_idle_per_host(0)
            .user_agent("harbor");
        if !local {
            http = http.https_only(true).dns_resolver(Arc::new(PublicOnly));
        }
        Ok(Self { keep, accounts, password, http: http.build()?, team: None, local })
    }

    /// The same for one team, which reaches nothing of another.
    pub fn of_team(&self, team: Uuid) -> Self {
        Self { keep: self.keep.within(team), accounts: self.accounts.clone(), password: None, http: self.http.clone(), team: Some(team), local: self.local }
    }

    async fn own(&self) -> anyhow::Result<Option<Own>> {
        if self.team.is_none() {
            return Ok(None);
        }
        Ok(self.keep.get(OWN).await?.map(|t| serde_json::from_str(&t)).transpose()?)
    }

    /// Answers a question. What went wrong is part of the answer.
    pub async fn answer(&self, files: &Files, question: Question) -> Answer {
        match self.ask(files, question).await {
            Ok(answer) => answer,
            Err(t) => Answer { trouble: Some(t), ..Answer::default() },
        }
    }

    async fn ask(&self, files: &Files, question: Question) -> Told<Answer> {
        let mut answer = Answer::default();
        match question {
            Question::Ready => self.ready(files).await?,
            Question::Check { provider, kind, issuer, client_id, secret } => {
                let (url, scopes) = self.check(provider, kind, issuer, client_id, secret).await?;
                (answer.authorize_url, answer.scopes) = (Some(url), Some(scopes));
            }
            Question::Exchange { way, code, verifier, back_to, nonce, groups_claim } => {
                let kept = self.kept(&way).await?;
                let form = [("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", &back_to), ("code_verifier", &verifier)];
                let tokens = self.tokens(&kept, &form, TroubleKind::Refused).await?;
                let id_token = tokens
                    .id_token
                    .ok_or_else(|| trouble(TroubleKind::Setup, "The provider did not say who signed in. Allow the openid scope for Harbor there."))?;
                let claims = self.claims(&kept, &id_token, Some(&nonce)).await?;
                let who = self.who(&kept, claims, tokens.access_token.as_deref(), groups_claim.as_deref()).await?;
                if let Some(refresh) = tokens.refresh_token {
                    answer.sealed = Some(self.seal_pass(&way, &who.subject, refresh).await?);
                }
                answer.who = Some(who);
            }
            Question::Still { way, sealed, groups_claim } => {
                let pass: Pass = serde_json::from_slice(&self.open(&pass_of(self.team, &way), &sealed).await?).map_err(anyhow::Error::from)?;
                let kept = self.kept(&way).await?;
                let tokens = self.tokens(&kept, &[("grant_type", "refresh_token"), ("refresh_token", &pass.refresh)], TroubleKind::Gone).await?;
                if let Some(id_token) = tokens.id_token {
                    let claims = self.claims(&kept, &id_token, None).await?;
                    let who = self.who(&kept, claims, tokens.access_token.as_deref(), groups_claim.as_deref()).await?;
                    if who.subject != pass.subject {
                        return Err(trouble(TroubleKind::Gone, "The directory answered about someone else."));
                    }
                    answer.who = Some(who);
                }
                if let Some(refresh) = tokens.refresh_token {
                    answer.sealed = Some(self.seal_pass(&way, &pass.subject, refresh).await?);
                }
            }
            Question::Reach { way } => self.reach(&way).await?,
            Question::Forget { provider } => self.keep.remove(&provider.to_string()).await?,
            Question::Account { act, username, name, letter } => self.account(act, &username, &name, letter.as_ref()).await?,
            Question::Open { origin, name } => {
                self.ready(files).await?;
                answer.page = self.open_accounts(&origin, &name).await?;
            }
            Question::Close => {
                let Some(team) = self.team else { return Err(trouble(TroubleKind::Setup, "Only a team can be thrown away.")) };
                #[cfg(feature = "aws")]
                if let Accounts::Each(pools) = &self.accounts {
                    pools.close(&self.keep, team).await?;
                }
                tracing::info!(%team, "the accounts and secrets of a team are thrown away");
                self.keep.clear().await?;
            }
        }
        Ok(answer)
    }

    // ------------------------------------------------------------- the sealing key

    async fn ready(&self, files: &Files) -> anyhow::Result<()> {
        let public = self.keep.key().await?.public()?;
        files.put(PUBLIC_KEY, serde_json::to_vec(&public)?).await
    }

    async fn open(&self, what: &str, sealed: &str) -> Told<Vec<u8>> {
        // Sealed for an install that is gone, such as one this was restored from.
        self.keep.key().await?.open(what, sealed).ok_or_else(|| trouble(TroubleKind::Refused, "Sign in again. This was sealed by another install."))
    }

    async fn seal_pass(&self, way: &str, subject: &str, refresh: String) -> anyhow::Result<String> {
        let pass = Pass { subject: subject.into(), refresh };
        sealed::seal(&self.keep.key().await?.public()?, &pass_of(self.team, way), &serde_json::to_vec(&pass)?)
    }

    // --------------------------------------------------------------- the provider

    fn address(&self, url: &str, what: &str) -> Told<Url> {
        let bad = |why: &str| trouble(TroubleKind::Setup, format!("{what} {why}"));
        let url = Url::parse(url).map_err(|_| bad("is not a web address."))?;
        let loopback = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        if self.local && loopback && url.scheme() == "http" {
            return Ok(url);
        }
        if url.scheme() != "https" {
            return Err(bad("has to start with https://."));
        }
        if !matches!(url.host(), Some(url::Host::Domain(name)) if name.contains('.'))
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(bad("has to be a plain public address, such as https://login.example.com."));
        }
        Ok(url)
    }

    async fn read(&self, request: reqwest::RequestBuilder) -> Told<(u16, Value)> {
        let silent = || trouble(TroubleKind::Unreachable, "The provider did not answer. Try again in a minute.");
        let mut reply = request.send().await.map_err(|e| {
            // The address is left out: a token endpoint may carry something in it.
            tracing::warn!(error = %e.without_url(), "a provider did not answer");
            silent()
        })?;
        let mut body = Vec::new();
        while let Some(part) = reply.chunk().await.map_err(|_| silent())? {
            body.extend_from_slice(&part);
            if body.len() > MOST_BYTES {
                return Err(silent());
            }
        }
        Ok((reply.status().as_u16(), serde_json::from_slice(&body).unwrap_or(Value::Null)))
    }

    async fn check(&self, provider: Uuid, kind: String, issuer: String, client_id: String, secret: Option<String>) -> Told<(String, String)> {
        let base = self.address(&issuer, "The issuer")?;
        let url = format!("{}/.well-known/openid-configuration", base.as_str().trim_end_matches('/'));
        let (status, found) = self.read(self.http.get(url)).await?;
        let text = |name: &str| found[name].as_str().map(String::from);
        let Some(says) = text("issuer").filter(|_| status == 200) else {
            return Err(trouble(TroubleKind::Setup, "There is no sign-in provider at that issuer. Check it for typing mistakes."));
        };
        if says != issuer {
            return Err(trouble(
                TroubleKind::Setup,
                format!("That provider calls itself {}. Use exactly that as the issuer.", says.chars().take(200).collect::<String>()),
            ));
        }
        let (Some(authorize_url), Some(token_url), Some(keys_url)) = (text("authorization_endpoint"), text("token_endpoint"), text("jwks_uri")) else {
            return Err(trouble(TroubleKind::Setup, "That provider does not say where people sign in, so Harbor cannot use it."));
        };
        for url in [&authorize_url, &token_url, &keys_url] {
            self.address(url, "An address the provider gave")?;
        }
        let person_url = text("userinfo_endpoint").filter(|u| self.address(u, "").is_ok());
        let ways = found["token_endpoint_auth_methods_supported"].as_array();
        let in_form = ways.is_some_and(|w| w.iter().any(|m| m == "client_secret_post") && !w.iter().any(|m| m == "client_secret_basic"));

        // Asking for something a provider does not offer makes some of them refuse the whole sign in.
        let offered = list(found.get("scopes_supported"));
        let wanted = ["profile", "email", "groups", "offline_access"].into_iter().filter(|w| offered.iter().any(|o| o == w));
        let scopes = if offered.is_empty() { "openid profile email".into() } else { ["openid"].into_iter().chain(wanted).collect::<Vec<_>>().join(" ") };

        let name = provider.to_string();
        let secret = match secret {
            Some(sealed) => String::from_utf8(self.open(&secret_of(self.team, provider), &sealed).await?).map_err(anyhow::Error::from)?,
            // The kept secret stays only with the provider it was made for.
            None => match self.keep.get(&name).await?.map(|k| serde_json::from_str::<Kept>(&k)).transpose().map_err(anyhow::Error::from)? {
                Some(Kept { secret: Some(secret), issuer: before, .. }) if before == issuer => secret,
                _ => return Err(trouble(TroubleKind::Setup, "The client secret is missing. Paste it again.")),
            },
        };
        let kept = Kept { kind, issuer, client_id, authorize_url: authorize_url.clone(), token_url, keys_url, person_url, in_form, secret: Some(secret) };
        self.keep.put(&name, &serde_json::to_string(&kept).map_err(anyhow::Error::from)?, true).await?;
        Ok((authorize_url, scopes))
    }

    /// Its keys have to be there, and its sign-in page has to say something, whatever that is.
    async fn reach(&self, way: &str) -> Told<()> {
        let silent = || trouble(TroubleKind::Unreachable, "The provider did not answer.");
        let kept = self.kept(way).await?;
        let (status, keys) = self.read(self.http.get(self.address(&kept.keys_url, "The provider's address")?)).await?;
        if status != 200 || !keys["keys"].is_array() {
            return Err(silent());
        }
        let page = self.http.get(self.address(&kept.authorize_url, "The provider's address")?).send().await.map_err(|_| silent())?;
        if page.status().is_server_error() { Err(silent()) } else { Ok(()) }
    }

    async fn kept(&self, way: &str) -> Told<Kept> {
        let missing = || trouble(TroubleKind::Setup, "This way to sign in is not set up. An administrator can paste its secret again.");
        if way == PASSWORD {
            return match &self.password {
                Some(kept) => Ok(kept.clone()),
                None => self.own().await?.map(|own| own.kept).ok_or_else(missing),
            };
        }
        // Only an id may name what is kept.
        let id: Uuid = way.parse().map_err(|_| missing())?;
        let text = self.keep.get(&id.to_string()).await?.ok_or_else(missing)?;
        Ok(serde_json::from_str(&text).map_err(anyhow::Error::from)?)
    }

    /// `denied` is what it means when the provider turns the code or the pass down.
    async fn tokens(&self, kept: &Kept, form: &[(&str, &str)], denied: TroubleKind) -> Told<Tokens> {
        let mut form: Vec<(&str, &str)> = form.to_vec();
        let mut request = self.http.post(self.address(&kept.token_url, "The provider's address")?);
        match &kept.secret {
            Some(secret) if !kept.in_form => {
                // RFC 6749 2.3.1: both are form encoded before they go in the header.
                let coded = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
                request = request.basic_auth(coded(&kept.client_id), Some(coded(secret)));
            }
            Some(secret) => form.extend([("client_id", kept.client_id.as_str()), ("client_secret", secret.as_str())]),
            None => form.push(("client_id", &kept.client_id)),
        }
        let (status, body) = self.read(request.form(&form)).await?;
        if status == 200 {
            return serde_json::from_value(body).map_err(|_| trouble(TroubleKind::Unreachable, "The provider's answer could not be read."));
        }
        let error = body["error"].as_str().unwrap_or("none");
        // Microsoft's numbers say much more than the word does, and hold nothing private.
        let number = body["error_description"].as_str().and_then(|d| d.split(':').next()).filter(|n| n.starts_with("AADSTS") && n.len() < 20);
        let code: String = [Some(error), number]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || "_, ".contains(*c))
            .take(80)
            .collect();
        Err(match error {
            "invalid_grant" if denied == TroubleKind::Gone => trouble(denied, format!("The directory no longer lets this person in ({code}).")),
            "invalid_grant" => trouble(denied, format!("That sign in was already used or took too long. Start again ({code}).")),
            "invalid_client" | "unauthorized_client" => trouble(
                TroubleKind::Setup,
                format!("The provider does not accept Harbor's client ID and secret ({code}). An administrator can paste a new secret."),
            ),
            _ if status >= 500 || status == 429 => trouble(TroubleKind::Unreachable, "The provider is having trouble. Try again in a minute."),
            _ => trouble(TroubleKind::Setup, format!("The provider refused ({code}). Compare its settings with the ones Harbor shows.")),
        })
    }

    /// What a signed token says, once everything about it has been checked.
    async fn claims(&self, kept: &Kept, token: &str, nonce: Option<&str>) -> Told<Map<String, Value>> {
        let bad = |why: &str| {
            tracing::warn!(why, "a provider's token was refused");
            trouble(TroubleKind::Refused, "What the provider sent could not be trusted, so nobody was signed in. Start again.")
        };
        let header = jsonwebtoken::decode_header(token).map_err(|_| bad("not a token"))?;
        use Algorithm::*;
        // Never one that is signed with a shared secret.
        if ![RS256, RS384, RS512, PS256, PS384, PS512, ES256, ES384].contains(&header.alg) {
            return Err(bad("signed in a way that is not allowed"));
        }
        let (status, keys) = self.read(self.http.get(self.address(&kept.keys_url, "The provider's address")?)).await?;
        let keys = keys["keys"]
            .as_array()
            .filter(|_| status == 200)
            .ok_or_else(|| trouble(TroubleKind::Unreachable, "The provider's signing keys could not be read. Try again in a minute."))?;
        // One key of a kind this program does not know must not hide the others.
        let known = JwkSet { keys: keys.iter().filter_map(|k| serde_json::from_value(k.clone()).ok()).collect() };
        let key = match &header.kid {
            Some(kid) => known.find(kid),
            None if known.keys.len() == 1 => known.keys.first(),
            None => None,
        };
        let key = DecodingKey::from_jwk(key.ok_or_else(|| bad("signed with an unknown key"))?).map_err(|_| bad("signed with a key that cannot be used"))?;
        let mut rules = Validation::new(header.alg);
        rules.set_audience(&[&kept.client_id]);
        rules.set_issuer(&[&kept.issuer]);
        rules.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        rules.validate_nbf = true;
        let claims = jsonwebtoken::decode::<Map<String, Value>>(token, &key, &rules).map_err(|e| bad(&e.to_string()))?.claims;
        let many = claims.get("aud").and_then(Value::as_array).is_some_and(|a| a.len() > 1);
        match claims.get("azp").and_then(Value::as_str) {
            Some(azp) if azp != kept.client_id => return Err(bad("made for another program")),
            None if many => return Err(bad("made for several programs")),
            _ => {}
        }
        if nonce.is_some_and(|n| claims.get("nonce").and_then(Value::as_str) != Some(n)) {
            return Err(bad("not the answer to this sign in"));
        }
        Ok(claims)
    }

    async fn who(&self, kept: &Kept, mut claims: Map<String, Value>, access: Option<&str>, groups_claim: Option<&str>) -> Told<Who> {
        let subject = text(&claims, "sub");
        // Some providers send the least they can in the token and the rest when asked.
        let short = !claims.contains_key("email") || groups_claim.is_some_and(|g| !claims.contains_key(g));
        if let (true, Some(url), Some(access)) = (short, &kept.person_url, access)
            && let Ok((200, Value::Object(more))) = self.read(self.http.get(url).bearer_auth(access)).await
            && text(&more, "sub") == subject
        {
            for (name, value) in more {
                // What was signed always wins.
                claims.entry(name).or_insert(value);
            }
        }
        // Microsoft sends a pointer in place of the groups of someone who is in very many.
        if groups_claim.is_some_and(|g| claims.get("_claim_names").is_some_and(|n| n.get(g).is_some())) {
            return Err(trouble(
                TroubleKind::Setup,
                "This person is in too many groups for the provider to send. Set it to send only the groups assigned to Harbor.",
            ));
        }
        let microsoft = kept.kind == "microsoft";
        // Microsoft makes a new `sub` for every app. Its `oid` stays with the person.
        let subject = if microsoft { text(&claims, "oid") } else { subject };
        if subject.is_empty() {
            return Err(trouble(TroubleKind::Setup, "The provider did not send an id for this person. Allow the profile scope for Harbor there."));
        }
        // Microsoft does not say whether an email is verified. It can say whether its domain is.
        let verified = claims.get(if microsoft { "xms_edov" } else { "email_verified" }).is_some_and(yes);
        Ok(Who {
            issuer: kept.issuer.clone(),
            subject,
            email: text(&claims, "email").trim().to_lowercase(),
            email_verified: verified,
            name: text(&claims, "name").trim().chars().take(200).collect(),
            groups: groups_claim.map(|g| list(claims.get(g))).unwrap_or_default(),
            amr: list(claims.get("amr")),
            acr: text(&claims, "acr"),
            auth_time: claims.get("auth_time").and_then(|t| t.as_i64().or_else(|| t.as_str()?.parse().ok())),
            hosted_domain: claims.get("hd").and_then(Value::as_str).map(str::to_lowercase),
        })
    }

    async fn open_accounts(&self, origin: &str, name: &str) -> Told<Option<PasswordPage>> {
        let Some(team) = self.team else { return Err(trouble(TroubleKind::Setup, "Only a team has accounts of its own.")) };
        match &self.accounts {
            #[cfg(feature = "aws")]
            Accounts::Each(pools) => Ok(Some(pools.open(&self.keep, team, origin, name).await?.page)),
            _ => {
                let _ = (team, origin, name);
                Ok(None)
            }
        }
    }

    async fn account(&self, act: Act, username: &str, name: &str, letter: Option<&Letter>) -> Told<()> {
        #[cfg(feature = "aws")]
        let accounts = match &self.accounts {
            Accounts::Each(pools) => {
                let own = self.own().await?.ok_or_else(|| trouble(TroubleKind::Setup, "The password accounts of this team are not made yet."))?;
                Accounts::Cognito { client: pools.client.clone(), pool: own.pool, mail: None }
            }
            other => other.clone(),
        };
        #[cfg(not(feature = "aws"))]
        let accounts = self.accounts.clone();
        match &accounts {
            #[cfg(feature = "aws")]
            Accounts::Each(_) => Err(trouble(TroubleKind::Setup, "The password accounts of this team are not made yet.")),
            Accounts::None => {
                let _ = (act, username, name, letter);
                Err(trouble(TroubleKind::Setup, "This copy of Harbor has no password accounts. Make a sign-in link for them instead."))
            }
            #[cfg(feature = "aws")]
            Accounts::Cognito { client, pool, mail } => {
                use aws_sdk_cognitoidentityprovider::error::ProvideErrorMetadata;
                use aws_sdk_cognitoidentityprovider::types::SoftwareTokenMfaSettingsType;
                let code = |e: &dyn ProvideErrorMetadata| e.code().unwrap_or("NoAnswer").to_string();
                let done = match act {
                    Act::Invite | Act::InviteAgain => {
                        let letter = mail.as_ref().zip(letter).filter(|_| act == Act::Invite);
                        return invite(client, pool, username, name, act == Act::InviteAgain, letter).await;
                    }
                    Act::Off => match client.admin_disable_user().user_pool_id(pool).username(username).send().await {
                        Ok(_) => client.admin_user_global_sign_out().user_pool_id(pool).username(username).send().await.map(|_| ()).map_err(|e| code(&e)),
                        Err(e) => Err(code(&e)),
                    },
                    Act::On => client.admin_enable_user().user_pool_id(pool).username(username).send().await.map(|_| ()).map_err(|e| code(&e)),
                    Act::NewSecondStep => {
                        let off = SoftwareTokenMfaSettingsType::builder().enabled(false).preferred_mfa(false).build();
                        client
                            .admin_set_user_mfa_preference()
                            .user_pool_id(pool)
                            .username(username)
                            .software_token_mfa_settings(off)
                            .send()
                            .await
                            .map(|_| ())
                            .map_err(|e| code(&e))
                    }
                };
                match done {
                    Ok(()) => Ok(()),
                    // An account that never was.
                    Err(code) if act == Act::Off && code == "UserNotFoundException" => Ok(()),
                    Err(code) => Err(trouble(TroubleKind::Setup, format!("AWS did not change the password account ({code}). Try again."))),
                }
            }
        }
    }
}

/// What somebody reads when an invitation may have gone out and may not.
pub(crate) const UNSURE: &str = "We could not tell whether the invitation was sent. Ask them to look for it, or send it again.";

/// Makes the password account and has the first password sent, or a new one. Each email is asked for once: a second
/// try after an answer that was lost would send a second email.
#[cfg(feature = "aws")]
async fn invite(
    client: &aws_sdk_cognitoidentityprovider::Client,
    pool: &str,
    username: &str,
    name: &str,
    again: bool,
    letter: Option<(&aws_sdk_sesv2::Client, &Letter)>,
) -> Told<()> {
    use aws_sdk_cognitoidentityprovider::config::{Config, retry::RetryConfig};
    use aws_sdk_cognitoidentityprovider::error::ProvideErrorMetadata;
    use aws_sdk_cognitoidentityprovider::types::{AttributeType, DeliveryMediumType, MessageActionType};
    let ask = || client.admin_create_user().user_pool_id(pool).username(username).desired_delivery_mediums(DeliveryMediumType::Email);
    let once = || Config::builder().retry_config(RetryConfig::disabled());
    if again {
        match ask().message_action(MessageActionType::Resend).customize().config_override(once()).send().await {
            Ok(_) => return Ok(()),
            // The first email stopped the account from being made as well.
            Err(e) if e.code() == Some("UserNotFoundException") => {}
            Err(e) => return Err(not_invited(e.code(), again)),
        }
    }
    let field = |n: &str, v: &str| AttributeType::builder().name(n).value(v).build().map_err(|e| Trouble::from(anyhow::Error::from(e)));
    let ask = ask().user_attributes(field("email", username)?).user_attributes(field("email_verified", "true")?).user_attributes(field("name", name)?);
    if let Some((mail, letter)) = letter {
        // It is made here, goes into the account and into the email, and is kept nowhere.
        let first = first_password();
        let made = ask.message_action(MessageActionType::Suppress).temporary_password(&first).customize().config_override(once()).send().await;
        match made {
            Ok(_) => {}
            // No email leaves with this question, so it is certain that none did.
            Err(e) if e.code().is_none_or(|c| c == "InternalErrorException") => {
                return Err(trouble(TroubleKind::Unreachable, "The invitation was not sent, because AWS did not answer. Send it again."));
            }
            Err(e) => return Err(not_invited(e.code(), again)),
        }
        return match write_to(mail, letter, username, &first).await {
            Mailed::Sent => Ok(()),
            Mailed::Unsure => Err(trouble(TroubleKind::Unreachable, UNSURE)),
            // SES turned it down, so nobody has this password. AWS makes another one and sends it from its own address.
            Mailed::Refused => {
                let resend = client.admin_create_user().user_pool_id(pool).username(username).desired_delivery_mediums(DeliveryMediumType::Email);
                resend
                    .message_action(MessageActionType::Resend)
                    .customize()
                    .config_override(once())
                    .send()
                    .await
                    .map(|_| ())
                    .map_err(|e| not_invited(e.code(), true))
            }
        };
    }
    ask.customize().config_override(once()).send().await.map(|_| ()).map_err(|e| not_invited(e.code(), again))
}

/// AWS counts the emails of an account from 09:00 UTC on.
#[cfg(feature = "aws")]
fn counted_again(now: DateTime<Utc>) -> DateTime<Utc> {
    let hour = now.date_naive().and_time(chrono::NaiveTime::MIN).and_utc() + chrono::TimeDelta::hours(9);
    if hour > now { hour } else { hour + chrono::TimeDelta::days(1) }
}

#[cfg(feature = "aws")]
enum Mailed {
    Sent,
    Refused,
    Unsure,
}

/// Sends the first password once. What SES says is never written down with it.
#[cfg(feature = "aws")]
async fn write_to(mail: &aws_sdk_sesv2::Client, letter: &Letter, to: &str, first: &str) -> Mailed {
    use aws_sdk_sesv2::config::{Config, retry::RetryConfig};
    use aws_sdk_sesv2::error::ProvideErrorMetadata;
    use aws_sdk_sesv2::types::{Body, Content, Destination, EmailContent, Message};
    let address = &letter.address;
    let text = format!(
        "Harbor is ready at {address}\n\nSign in as {to} with this first password: {first}\n\nIt works for seven days. You then choose your own password and set up an authenticator app.\n"
    );
    let content = |t: &str| Content::builder().data(t).charset("UTF-8").build();
    let (Ok(subject), Ok(text)) = (content("Your Harbor sign in"), content(&text)) else { return Mailed::Refused };
    let message = Message::builder().subject(subject).body(Body::builder().text(text).build()).build();
    let ask = mail.send_email().from_email_address(crate::aws::sender(&letter.from, None)).destination(Destination::builder().to_addresses(to).build());
    let once = Config::builder().retry_config(RetryConfig::disabled());
    match ask.content(EmailContent::builder().simple(message).build()).customize().config_override(once).send().await {
        Ok(_) => Mailed::Sent,
        Err(e) => {
            let status = e.raw_response().map(|r| r.status().as_u16());
            tracing::warn!(code = e.code().unwrap_or("NoAnswer"), status, "Amazon SES did not say that an invitation was sent");
            match status {
                Some(400..=499) => Mailed::Refused,
                _ if matches!(e, aws_sdk_sesv2::error::SdkError::ConstructionFailure(_)) => Mailed::Refused,
                _ => Mailed::Unsure,
            }
        }
    }
}

/// 20 letters and digits nobody mixes up, and one sign of each kind for a pool that asks for them.
#[cfg(feature = "aws")]
fn first_password() -> String {
    const FROM: &[u8] = b"abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let letters: String = (0..20).map(|_| FROM[rand::random_range(0..FROM.len())] as char).collect();
    format!("{letters}-hB7")
}

/// Why no invitation went out, or that nobody can tell.
#[cfg(feature = "aws")]
fn not_invited(code: Option<&str>, again: bool) -> Trouble {
    tracing::warn!(code = code.unwrap_or("NoAnswer"), again, "AWS did not say that an invitation was sent");
    let text = match code {
        None | Some("InternalErrorException") => return trouble(TroubleKind::Unreachable, UNSURE),
        // AWS counts for the whole account, and begins again at this hour.
        Some("LimitExceededException") => {
            let full = "The invitation was not sent. Amazon Cognito sends at most 50 emails a day for an AWS account, and today's are used up.";
            return Trouble { after: Some(counted_again(Utc::now())), ..trouble(TroubleKind::Setup, full) };
        }
        Some("UsernameExistsException") => {
            "They already have a password account, so no new invitation was sent. Send it again if they cannot find the first one."
        }
        Some("UnsupportedUserStateException") => {
            "They have already chosen a password, so no invitation was sent. Ask them to sign in with it, or to choose the link for a forgotten password there."
        }
        Some("CodeDeliveryFailureException") => "AWS could not deliver the invitation. Check the email address, and send it again.",
        Some("TooManyRequestsException") => "The invitation was not sent, because AWS is busy. Send it again in a minute.",
        Some(code) => return trouble(TroubleKind::Setup, format!("AWS did not send the invitation ({code}). Send it again.")),
    };
    trouble(TroubleKind::Setup, text)
}

#[derive(Serialize, Deserialize)]
struct Pass {
    subject: String,
    refresh: String,
}

#[derive(Deserialize)]
struct Tokens {
    id_token: Option<String>,
    access_token: Option<String>,
    refresh_token: Option<String>,
}

fn text(claims: &Map<String, Value>, name: &str) -> String {
    claims.get(name).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn yes(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() == Some(1),
        Value::String(s) => s == "true" || s == "1",
        _ => false,
    }
}

fn list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(all)) => all.iter().filter_map(Value::as_str).map(String::from).collect(),
        Some(Value::String(one)) if !one.is_empty() => vec![one.clone()],
        _ => Vec::new(),
    }
}

/// What is sealed, and whose it is. One can never be opened as the other.
fn secret_of(team: Option<Uuid>, provider: Uuid) -> String {
    whose(team, &format!("provider/{provider}/client_secret"))
}
fn pass_of(team: Option<Uuid>, way: &str) -> String {
    whose(team, &format!("way/{way}/pass"))
}
/// A value copied from one team's database to another's names the wrong team, and does not open there.
pub(crate) fn whose(team: Option<Uuid>, what: &str) -> String {
    team.map_or_else(|| what.into(), |t| format!("team/{t}/{what}"))
}

fn request(id: Uuid) -> String {
    format!("directory/requests/{id}.json")
}
fn reply(id: Uuid) -> String {
    format!("directory/answers/{id}.json")
}

/// Leaves a question for the directory function.
pub async fn send(files: &Files, id: Uuid, question: &Question) -> anyhow::Result<()> {
    files.put(&request(id), serde_json::to_vec(question)?).await
}

/// The answer to a question, or nothing while there is none.
pub async fn answer_to(files: &Files, id: Uuid) -> anyhow::Result<Option<Answer>> {
    Ok(files.get(&reply(id)).await?.map(|a| serde_json::from_slice(&a)).transpose()?)
}

pub async fn forget_answer(files: &Files, id: Uuid) -> anyhow::Result<()> {
    files.remove(&reply(id)).await
}

impl Directory {
    pub async fn act(&self, files: &Files, id: Uuid, question: Question) -> anyhow::Result<()> {
        let answer = self.answer(files, question).await;
        files.put(&reply(id), serde_json::to_vec(&answer)?).await
    }

    /// Does what a question file asks. Queues may deliver a notice twice. On a server with many
    /// teams the file is `directory/requests/<team>/<id>.json`, and only the team itself can write there.
    pub async fn act_on_file(&self, files: &Files, key: &str) -> anyhow::Result<()> {
        if let Some((team, name)) = key.strip_prefix("directory/requests/").and_then(|k| k.split_once('/')) {
            let team: Uuid = team.parse()?;
            let its = Files::Within { files: Box::new(files.clone()), place: team.to_string(), kinds: TEAM_KINDS };
            return Box::pin(self.of_team(team).act_on_file(&its, &format!("directory/requests/{name}"))).await;
        }
        let id: Uuid = key.strip_prefix("directory/requests/").and_then(|k| k.strip_suffix(".json")).context("not a question")?.parse()?;
        let Some(file) = files.get(key).await? else { return Ok(()) };
        let question = serde_json::from_slice(&file)?;
        // Codes and passes work once. Trying one again would look like theft to the provider,
        // so these are given up when cut off, and the person simply asks again.
        // An invitation that was cut off may have gone out, and nobody gets a second one that nobody asked for.
        let once = matches!(question, Question::Exchange { .. } | Question::Still { .. } | Question::Account { act: Act::Invite | Act::InviteAgain, .. });
        if once {
            files.remove(key).await?;
        }
        self.act(files, id, question).await?;
        if !once {
            files.remove(key).await?;
        }
        Ok(())
    }
}

/// Seals the client secret of a provider for the directory function. Nothing else can open it, this program included.
/// None when the install has not made its key yet.
pub async fn seal(files: &Files, team: Option<Uuid>, provider: Uuid, secret: &str) -> anyhow::Result<Option<String>> {
    let Some(key) = files.get(PUBLIC_KEY).await? else { return Ok(None) };
    sealed::seal(&serde_json::from_slice::<String>(&key)?, &secret_of(team, provider), secret.as_bytes()).map(Some)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A provider that gives one answer on each connection, and closes it when something more comes. Also gives back what it was sent.
    pub(crate) async fn answers_once(answer: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let all = sent.clone();
        tokio::spawn(async move {
            loop {
                let (mut line, _) = listener.accept().await.unwrap();
                let all = all.clone();
                tokio::spawn(async move {
                    let Some(first) = request(&mut line).await else { return };
                    all.lock().unwrap().push(first);
                    let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}", answer.len());
                    line.write_all(reply.as_bytes()).await.unwrap();
                    if let Some(second) = request(&mut line).await {
                        all.lock().unwrap().push(second);
                    }
                });
            }
        });
        (address, sent)
    }

    /// A whole request with its body.
    async fn request(line: &mut tokio::net::TcpStream) -> Option<String> {
        let (mut bytes, mut part) = (Vec::new(), [0; 4096]);
        loop {
            let n = line.read(&mut part).await.ok().filter(|n| *n > 0)?;
            bytes.extend_from_slice(&part[..n]);
            let text = String::from_utf8_lossy(&bytes);
            let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
            let length = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ")?.parse().ok()).unwrap_or(0);
            if body.len() >= length {
                return Some(text.into_owned());
            }
        }
    }

    #[tokio::test]
    async fn a_code_arrives_when_the_provider_closes_the_connection_from_before() {
        let it = Directory::new(Keep::Folder("x".into()), Accounts::None, None, true).unwrap();
        let (address, sent) = answers_once("{}").await;
        it.read(it.http.get(&address)).await.unwrap_or_else(|t| panic!("{}", t.text));
        // Long enough for the connection to be kept, if it is.
        tokio::time::sleep(Duration::from_millis(50)).await;
        it.read(it.http.post(&address).form(&[("code", "1")])).await.unwrap_or_else(|t| panic!("{}", t.text));
        assert_eq!(sent.lock().unwrap().iter().filter(|r| r.ends_with("code=1")).count(), 1);
    }

    /// The password accounts of AWS, which answer what they are told to and keep what they were asked.
    #[cfg(feature = "aws")]
    async fn accounts(answers: &[(u16, &str)]) -> (Directory, Files, Arc<std::sync::Mutex<Vec<Value>>>) {
        use axum::{Router, body::Bytes, http::StatusCode, response::IntoResponse};
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let left = Arc::new(std::sync::Mutex::new(answers.iter().map(|(s, c)| (*s, c.to_string())).rev().collect::<Vec<_>>()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let here = format!("http://{}", listener.local_addr().unwrap());
        let config = aws_sdk_cognitoidentityprovider::Config::builder()
            .behavior_version(aws_sdk_cognitoidentityprovider::config::BehaviorVersion::latest())
            .region(aws_sdk_cognitoidentityprovider::config::Region::new("us-east-1"))
            .endpoint_url(&here)
            .allow_no_auth()
            .build();
        let heard = asked.clone();
        let app = Router::new().fallback(move |body: Bytes| {
            heard.lock().unwrap().push(serde_json::from_slice::<Value>(&body).unwrap());
            let (status, code) = left.lock().unwrap().pop().unwrap_or((200, String::new()));
            let body = match (status, code.as_str()) {
                (200, _) => "{}".to_string(),
                // Something between here and AWS that knows nothing of its errors.
                (_, "") => String::new(),
                _ => format!("{{\"__type\":\"{code}\",\"message\":\"x\"}}"),
            };
            async move { (StatusCode::from_u16(status).unwrap(), [("content-type", "application/x-amz-json-1.1")], body).into_response() }
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        let dir = tempfile::tempdir().unwrap().keep();
        let ses = aws_sdk_sesv2::Config::builder()
            .behavior_version(aws_sdk_sesv2::config::BehaviorVersion::latest())
            .region(aws_sdk_sesv2::config::Region::new("us-east-1"))
            .endpoint_url(&here)
            .allow_no_auth()
            .build();
        let mail = Some(aws_sdk_sesv2::Client::from_conf(ses));
        let accounts = Accounts::Cognito { client: aws_sdk_cognitoidentityprovider::Client::from_conf(config), pool: "pool".into(), mail };
        (Directory::new(Keep::Folder(dir.join("secrets")), accounts, None, true).unwrap(), Files::Folder(dir), asked)
    }

    /// Asks for an invitation as the queue does, a second time too. Gives what somebody reads, and the kind of each email asked for.
    #[cfg(feature = "aws")]
    async fn invites(act: Act, answers: &[(u16, &str)]) -> (String, Vec<String>) {
        let (directory, files, asked) = accounts(answers).await;
        let id = Uuid::now_v7();
        send(&files, id, &Question::Account { act, username: "iris@tidewater.example.com".into(), name: "Iris Vale".into(), letter: None }).await.unwrap();
        for _ in 0..2 {
            directory.act_on_file(&files, &super::request(id)).await.unwrap();
        }
        let says = answer_to(&files, id).await.unwrap().unwrap().trouble.map(|t| t.text).unwrap_or_default();
        let kinds = asked.lock().unwrap().iter().map(|a| a["MessageAction"].as_str().unwrap_or("first").to_string()).collect();
        (says, kinds)
    }

    #[cfg(feature = "aws")]
    #[tokio::test]
    async fn an_invitation_counts_as_sent_only_when_aws_sent_it() {
        assert_eq!(invites(Act::Invite, &[]).await, (String::new(), vec!["first".into()]));
        let (says, asked) = invites(Act::Invite, &[(400, "UsernameExistsException")]).await;
        assert!(says.contains("no new invitation was sent"), "{says}");
        assert_eq!(asked, ["first"]);
        let (says, _) = invites(Act::Invite, &[(400, "LimitExceededException")]).await;
        assert!(says.ends_with("50 emails a day for an AWS account, and today's are used up."), "{says}");
    }

    /// The page says the time in the words of whoever reads it, so the answer carries the moment.
    #[cfg(feature = "aws")]
    #[test]
    fn after_the_limit_of_the_day_it_says_when_aws_counts_again() {
        let at = |t: &str| t.parse::<DateTime<Utc>>().unwrap();
        for (now, again) in [
            ("2030-01-31T08:59:59Z", "2030-01-31T09:00:00Z"),
            ("2030-01-31T09:00:00Z", "2030-02-01T09:00:00Z"),
            ("2030-01-31T23:00:00Z", "2030-02-01T09:00:00Z"),
        ] {
            assert_eq!(counted_again(at(now)), at(again), "{now}");
        }
        assert!(not_invited(Some("LimitExceededException"), true).after.is_some_and(|t| t > Utc::now()));
        assert!(not_invited(Some("TooManyRequestsException"), true).after.is_none());
    }

    #[cfg(feature = "aws")]
    #[tokio::test]
    async fn an_answer_that_is_lost_sends_no_second_invitation() {
        for act in [Act::Invite, Act::InviteAgain] {
            for lost in [(500, "InternalErrorException"), (500, ""), (503, "")] {
                let (says, asked) = invites(act, &[lost]).await;
                assert_eq!((says.as_str(), asked.len()), (UNSURE, 1), "{lost:?}");
            }
        }
    }

    #[cfg(feature = "aws")]
    #[tokio::test]
    async fn an_invitation_is_sent_again() {
        assert_eq!(invites(Act::InviteAgain, &[]).await, (String::new(), vec!["RESEND".into()]));
        // The daily limit stopped the first one, and the account with it.
        assert_eq!(invites(Act::InviteAgain, &[(400, "UserNotFoundException")]).await, (String::new(), vec!["RESEND".into(), "first".into()]));
        for (code, part) in [
            ("LimitExceededException", "used up"),
            ("UnsupportedUserStateException", "already chosen a password"),
            ("CodeDeliveryFailureException", "Check the email address"),
            ("TooManyRequestsException", "was not sent"),
            ("InvalidParameterException", "InvalidParameterException"),
        ] {
            let (says, asked) = invites(Act::InviteAgain, &[(400, code)]).await;
            assert!(says.contains(part), "{code}: {says}");
            assert_eq!(asked.len(), 1);
        }
    }

    #[cfg(feature = "aws")]
    #[tokio::test]
    async fn no_password_is_in_a_question_or_an_answer() {
        let (directory, files, asked) = accounts(&[]).await;
        let id = Uuid::now_v7();
        directory
            .act(&files, id, Question::Account { act: Act::Invite, username: "iris@tidewater.example.com".into(), name: "Iris Vale".into(), letter: None })
            .await
            .unwrap();
        // AWS makes the first password itself and is told none.
        assert!(asked.lock().unwrap()[0].get("TemporaryPassword").is_none());
        let kept = files.get(&reply(id)).await.unwrap().unwrap();
        assert!(!String::from_utf8_lossy(&kept).contains("iris"));
    }

    /// Invites with the domain of the club. Gives what somebody reads, what was asked of AWS, and all that was kept in files.
    #[cfg(feature = "aws")]
    async fn writes(act: Act, answers: &[(u16, &str)]) -> (String, Vec<Value>, String) {
        let (directory, files, asked) = accounts(answers).await;
        let id = Uuid::now_v7();
        let letter = Some(Letter { from: "Tidewater <hello@tidewater.example.com>".into(), address: "https://harbor.tidewater.example.com".into() });
        send(&files, id, &Question::Account { act, username: "iris@tidewater.example.com".into(), name: "Iris Vale".into(), letter }).await.unwrap();
        let mut kept = String::from_utf8(files.get(&super::request(id)).await.unwrap().unwrap()).unwrap();
        for _ in 0..2 {
            directory.act_on_file(&files, &super::request(id)).await.unwrap();
        }
        let answer = files.get(&reply(id)).await.unwrap().unwrap();
        kept.push_str(&String::from_utf8(answer.clone()).unwrap());
        let says = serde_json::from_slice::<Answer>(&answer).unwrap().trouble.map(|t| t.text).unwrap_or_default();
        let asked = asked.lock().unwrap().clone();
        (says, asked, kept)
    }

    #[cfg(feature = "aws")]
    #[tokio::test]
    async fn the_first_password_goes_out_from_the_clubs_domain_and_is_kept_nowhere() {
        let logs = Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        struct Into(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Into {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let to = logs.clone();
        let log = tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).with_writer(move || Into(to.clone())).finish();
        let _on = tracing::subscriber::set_default(log);
        let mut before = String::new();
        // It went out, SES turned it down, and its answer was lost.
        for answers in [&[][..], &[(200, ""), (400, "MessageRejected")], &[(200, ""), (500, "")]] {
            let (_, asked, kept) = writes(Act::Invite, answers).await;
            let first = asked[0]["TemporaryPassword"].as_str().unwrap().to_string();
            assert_eq!(asked[0]["MessageAction"], "SUPPRESS");
            assert!(first.len() > 20 && first != before, "another one each time");
            let sent = &asked[1];
            assert!(sent["Content"]["Simple"]["Body"]["Text"]["Data"].as_str().unwrap().contains(&first));
            assert!(sent["FromEmailAddress"].as_str().unwrap().contains("hello@tidewater.example.com"));
            assert!(!kept.contains(&first), "it is in a file");
            assert!(!String::from_utf8_lossy(&logs.lock().unwrap()).contains(&first), "it is in the log");
            before = first;
        }
        assert!(String::from_utf8_lossy(&logs.lock().unwrap()).contains("Amazon SES did not say"), "the log was looked at");
    }

    #[cfg(feature = "aws")]
    #[tokio::test]
    async fn a_lost_answer_of_ses_sends_no_second_invitation() {
        let kinds = |asked: &[Value]| asked.iter().map(|a| a["MessageAction"].as_str().unwrap_or("mail").to_string()).collect::<Vec<_>>();
        let (says, asked, _) = writes(Act::Invite, &[]).await;
        assert_eq!((says.as_str(), kinds(&asked)), ("", vec!["SUPPRESS".into(), "mail".into()]));
        for lost in [(500, ""), (503, "ServiceUnavailable")] {
            let (says, asked, _) = writes(Act::Invite, &[(200, ""), lost]).await;
            assert_eq!((says.as_str(), kinds(&asked)), (UNSURE, vec!["SUPPRESS".into(), "mail".into()]));
        }
        // Turned down for certain, so AWS sends another password from its own address.
        let (says, asked, _) = writes(Act::Invite, &[(200, ""), (400, "MessageRejected")]).await;
        assert_eq!((says.as_str(), kinds(&asked)), ("", vec!["SUPPRESS".into(), "mail".into(), "RESEND".into()]));
        // Without an account there is no email.
        let (says, asked, _) = writes(Act::Invite, &[(500, "InternalErrorException")]).await;
        assert!(says.contains("was not sent") && asked.len() == 1, "{says}");
        let (says, asked, _) = writes(Act::Invite, &[(400, "UsernameExistsException")]).await;
        assert!(says.contains("already have a password account") && asked.len() == 1, "{says}");
        // Send again always goes through AWS, which makes a new password.
        let (says, asked, _) = writes(Act::InviteAgain, &[]).await;
        assert_eq!((says.as_str(), kinds(&asked)), ("", vec!["RESEND".into()]));
    }

    #[test]
    fn a_range_that_leads_inside_is_refused_from_its_first_to_its_last_address() {
        for (first, last, before, after) in [
            ("192.0.0.0", "192.0.0.255", "191.255.255.255", "192.0.1.0"),
            ("198.18.0.0", "198.19.255.255", "198.17.255.255", "198.20.0.0"),
            ("2001::", "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff", "2000:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "2001:200::"),
        ] {
            for ip in [first, last] {
                assert!(!public(ip.parse().unwrap()), "{ip}");
            }
            for ip in [before, after] {
                assert!(public(ip.parse().unwrap()), "{ip}");
            }
        }
        // The same behind an IPv6 address, and an IPv4 address inside one.
        for ip in ["::ffff:192.0.0.170", "::ffff:198.18.0.1", "2001:0:a00:1::1"] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn a_provider_may_not_lead_into_a_private_network() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "192.168.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::a00:1",
            "::10.0.0.1",
            "::ffff:0:10.0.0.1",
            "2002:a00:1::1",
            "2001:0:a00:1::1",
            "fd00:ec2::254",
            "::",
            "ff02::1",
            "192.0.0.170",
            "198.18.0.1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700::1111"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
        let it = Directory::new(Keep::Folder("x".into()), Accounts::None, None, false).unwrap();
        for bad in [
            "http://login.example.com",
            "https://127.0.0.1",
            "https://localhost",
            "https://[::1]",
            "https://a.example.com:8443",
            "https://u:p@a.example.com",
            "file:///etc/passwd",
            "login",
        ] {
            assert!(it.address(bad, "It").is_err(), "{bad}");
        }
        assert!(it.address("https://login.example.com/tenant/v2.0", "It").is_ok());
    }
}
