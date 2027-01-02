//! From something that happened to the messages it sends. Looked at twice, it still sends once.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use harbor_core::zone::Zone;
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use uuid::Uuid;

use super::facts::{self, Facts, Happened, To, tame};
use super::kinds::{self, About, KINDS};
use super::setup::stopped;
use super::text::{Block, Frame, Mail, MessageText, Values, mail, put};
use super::{ClubRule, after_quiet, agreed, club_rule, coaches, reader, together};
use crate::access::Club;
use crate::auth;
use crate::error::{Error, Result};
use crate::schedule::time;

/// A kind of message as it is set up here.
#[derive(Clone)]
pub struct Live {
    pub key: String,
    pub name: String,
    pub event: String,
    pub about: About,
    pub needs: &'static [&'static str],
    pub urgent: bool,
    pub staff: bool,
    pub news: bool,
    pub on: bool,
    pub email: bool,
    pub sms: bool,
    pub any_hour: bool,
    pub ahead: Option<i32>,
    pub version: i32,
}

#[derive(FromRow)]
struct Rule {
    kind: String,
    switched_on: bool,
    email: bool,
    sms: bool,
    any_hour: bool,
    ahead: Option<i32>,
    version: i32,
}

/// Every kind that is sent, as shipped and as this club group changed it. What was written for one that nothing sends
/// yet stays where it is.
pub async fn live(db: &mut PgConnection) -> Result<Vec<Live>> {
    let rules: Vec<Rule> = sqlx::query_as("SELECT kind, switched_on, email, sms, any_hour, ahead, version FROM messages.kind_rule").fetch_all(&mut *db).await?;
    let mut rules: HashMap<String, Rule> = rules.into_iter().map(|r| (r.kind.clone(), r)).collect();
    let own: Vec<(String, String, String, bool)> =
        sqlx::query_as("SELECT kind, name, event_type, news FROM messages.own_kind WHERE ended_at IS NULL ORDER BY created_at").fetch_all(db).await?;
    let shipped = KINDS.iter().filter(|k| k.sent).map(|k| Live {
        key: k.key.into(),
        name: k.name.into(),
        event: k.event.into(),
        about: k.about,
        needs: k.needs,
        urgent: k.urgent,
        staff: k.for_staff(),
        news: k.news,
        on: k.from_start,
        email: true,
        sms: false,
        any_hour: k.urgent,
        ahead: k.ahead,
        version: 0,
    });
    let made = own.into_iter().map(|(key, name, event, news)| Live {
        about: kinds::about(&event),
        key,
        name,
        event,
        needs: &[],
        urgent: false,
        staff: false,
        news,
        on: true,
        email: true,
        sms: false,
        any_hour: false,
        ahead: None,
        version: 0,
    });
    Ok(shipped
        .chain(made)
        .map(|mut k| {
            if let Some(r) = rules.remove(&k.key) {
                (k.on, k.email, k.sms, k.any_hour, k.ahead, k.version) = (r.switched_on, r.email, r.sms, r.any_hour, r.ahead.or(k.ahead), r.version);
            }
            k
        })
        .collect())
}

pub async fn one(db: &mut PgConnection, key: &str) -> Result<Live> {
    live(db).await?.into_iter().find(|k| k.key == key).ok_or_else(|| Error::not_found("message"))
}

/// The text to use: the club's own, the one for every club, or the one Harbor ships. First in the reader's language.
pub async fn text_for(db: &mut PgConnection, key: &str, club: Option<Uuid>, languages: &[&str]) -> Result<Option<(MessageText, String)>> {
    for language in languages {
        // An empty text was published to go back to the one a step more general.
        let written: Option<(Json<MessageText>,)> = sqlx::query_as(
            "SELECT text FROM (SELECT DISTINCT ON (club_id) club_id, text FROM messages.text_version
               WHERE kind = $1 AND language = $2 AND published_at IS NOT NULL AND (club_id IS NULL OR club_id = $3) AND (starts_on IS NULL OR starts_on <= platform.today($3))
                 AND id NOT IN (SELECT version_id FROM messages.text_called_off) ORDER BY club_id, number DESC) t
             WHERE text IS NOT NULL ORDER BY club_id NULLS LAST LIMIT 1",
        )
        .bind(key)
        .bind(language)
        .bind(club)
        .fetch_optional(&mut *db)
        .await?;
        if let Some(t) = written.map(|t| t.0.0).or_else(|| kinds::shipped(key, language).cloned()) {
            return Ok(Some((t, (*language).to_string())));
        }
    }
    Ok(None)
}

#[derive(FromRow, Clone, Default)]
pub struct Setup {
    /// Harbor's own address, as members reach it.
    pub address: Option<String>,
    #[sqlx(json)]
    pub links: HashMap<String, String>,
    pub language: String,
}

pub async fn setup(db: &mut PgConnection) -> Result<Setup> {
    Ok(sqlx::query_as("SELECT address, links, language FROM messages.setup").fetch_one(db).await?)
}

/// Everything around one message: whose it is, where its buttons lead and how it ends.
pub struct Around {
    pub club: Option<Club>,
    /// Whose message it is: the club, or all clubs together by the name they share.
    pub house: String,
    pub rule: Option<ClubRule>,
    pub setup: Setup,
    pub links: HashMap<String, String>,
}

pub async fn around(db: &mut PgConnection, club: Option<Uuid>) -> Result<Around> {
    let (club, rule) = match club {
        Some(id) => (Some(Club::read(&mut *db, id).await?), Some(club_rule(&mut *db, id).await?)),
        None => (None, None),
    };
    let house = match &club {
        Some(c) => c.name.clone(),
        None => shared_name(&sqlx::query_scalar::<_, String>("SELECT name FROM platform.club ORDER BY created_at, id").fetch_all(&mut *db).await?),
    };
    let setup = setup(db).await?;
    let mut links = setup.links.clone();
    if let Some(a) = &setup.address {
        links.insert("office".into(), a.clone());
        links.insert("cover".into(), format!("{a}/my-day"));
    }
    Ok(Around { club, house, rule, setup, links })
}

/// The words the names of all clubs begin with: `Tidewater` for Tidewater North and Tidewater Foundry.
fn shared_name(clubs: &[String]) -> String {
    let Some((first, others)) = clubs.split_first() else { return "Your club".into() };
    let mut words: Vec<&str> = first.split_whitespace().collect();
    for name in others {
        let same = words.iter().zip(name.split_whitespace()).take_while(|(a, b)| **a == *b).count();
        words.truncate(same);
    }
    if words.is_empty() { "Your clubs".into() } else { words.join(" ") }
}

impl Around {
    fn languages<'a>(&'a self, reads: Option<&'a str>) -> Vec<&'a str> {
        let own = self.rule.as_ref().and_then(|r| r.language.as_deref());
        let mut out: Vec<&str> = Vec::new();
        for l in [reads, own, Some(self.setup.language.as_str()), Some("en")].into_iter().flatten() {
            if !out.contains(&l) {
                out.push(l);
            }
        }
        out
    }
    pub fn common(&self) -> Values {
        let mut v = Values::new();
        if let Some(c) = &self.club {
            v.insert("club", tame(&c.name));
            v.insert("today", crate::documents::long(c.today()));
        }
        v.insert("why_you", format!("You are getting this from {}.", tame(&self.house)));
        if let Some(p) = self.rule.as_ref().and_then(|r| r.phone.clone()) {
            v.insert("phone", p);
        }
        v
    }
    /// The finished email. Nothing comes back when it lacks something it must say.
    pub async fn mail(&self, db: &mut PgConnection, look: Look<'_>) -> Result<std::result::Result<Mail, String>> {
        let languages = [look.language, self.setup.language.as_str(), "en"];
        let footer = text_for(db, "footer", self.club.as_ref().map(|c| c.id), &languages).await?.map(|t| t.0);
        let footer = footer.unwrap_or(MessageText { subject: String::new(), preview: String::new(), blocks: vec![Block::Address], sms: String::new() });
        for need in look.needs {
            match need.strip_prefix("link:") {
                // A link that stops news is only under news.
                Some("stop") => {}
                Some(link) if !look.links.contains_key(link) => {
                    return Ok(Err(format!("Harbor does not know the address of the page for: {}.", link_name(link))));
                }
                None if look.values.get(need).is_none_or(|v| v.trim().is_empty()) => {
                    return Ok(Err(format!("Nothing is known for: {}.", word_name(look.about, need))));
                }
                _ => {}
            }
        }
        let frame = Frame {
            club: &self.house,
            postal: self.rule.as_ref().and_then(|r| r.postal.as_deref()),
            phone: self.rule.as_ref().and_then(|r| r.phone.as_deref()),
            footer: &footer,
            links: look.links,
            news: look.news,
            language: look.language,
            dark: look.dark,
        };
        Ok(mail(look.text, look.values, &frame).ok_or_else(|| "The subject has a word that nothing is known for.".into()))
    }
}

pub struct Look<'a> {
    pub text: &'a MessageText,
    pub about: About,
    pub needs: &'a [&'a str],
    pub values: &'a Values,
    pub links: &'a HashMap<String, String>,
    pub language: &'a str,
    pub news: bool,
    pub dark: Option<bool>,
}

fn link_name(link: &str) -> &str {
    super::text::LINKS.iter().find(|l| l.0 == link).map_or(link, |l| l.1)
}
fn word_name(about: About, word: &str) -> String {
    kinds::words(about).find(|w| w.name == word).map_or(word, |w| w.label).to_lowercase()
}

/// Whoever reads one message.
struct Reader {
    person: Option<Uuid>,
    staff: Option<Uuid>,
    address: Option<String>,
    first_name: Option<String>,
    language: Option<String>,
}

async fn readers(db: &mut PgConnection, facts: &Facts, channel: &str, club: Option<&Club>) -> Result<Vec<Reader>> {
    match &facts.to {
        To::Person(id) | To::Booker(id) => {
            let (person, address) = match facts.to {
                To::Booker(_) => super::booker(&mut *db, *id, channel, club).await?,
                _ => reader(&mut *db, *id, channel, club).await?,
            };
            let more: (String, Option<String>) = sqlx::query_as(
                "SELECT coalesce(p.preferred_name, p.first_name), l.language FROM people.person p LEFT JOIN messages.person_language l ON l.person_id = p.id WHERE p.id = $1",
            )
            .bind(person)
            .fetch_one(db)
            .await?;
            Ok(vec![Reader { person: Some(person), staff: None, address, first_name: Some(tame(&more.0)), language: more.1 }])
        }
        To::Address(a) => {
            let fits = if channel == "email" { a.contains('@') } else { a.chars().filter(char::is_ascii_digit).count() >= 7 && !a.contains('@') };
            Ok(if fits { vec![Reader { person: None, staff: None, address: Some(a.trim().into()), first_name: None, language: None }] } else { vec![] })
        }
        To::Staff => {
            if channel != "email" {
                return Ok(vec![]);
            }
            let all: Vec<(Uuid, String, String, Option<String>)> =
                sqlx::query_as("SELECT id, name, email, (SELECT language FROM messages.staff_language WHERE staff_id = u.id) FROM platform.staff_user u WHERE disabled_at IS NULL AND CASE WHEN $1::uuid IS NULL THEN id IN (SELECT platform.staff_who_may('desk.use', $2)) ELSE id = $1 END ORDER BY id")
                    .bind(facts.about)
                    .bind(facts.club)
                    .fetch_all(db)
                    .await?;
            let first = |n: &str| n.split_whitespace().next().map(tame);
            Ok(all
                .into_iter()
                .map(|(id, name, email, language)| Reader { person: None, staff: Some(id), address: Some(email), first_name: first(&name), language })
                .collect())
        }
    }
}

/// Prepares what an event sends. Answers how many messages it made.
pub async fn prepare(tx: &mut PgConnection, e: &Happened) -> Result<usize> {
    // Whoever did it chose to tell nobody.
    if e.data["tell"] == false {
        return Ok(0);
    }
    // One of several waits for the event that ends them.
    if together::HELD.contains(&e.kind.as_str()) && e.data["together"].is_string() {
        return Ok(0);
    }
    if e.kind == together::ENDED {
        return Box::pin(together::tell(tx, e)).await;
    }
    let mut made = 0;
    let settled = e.kind == coaches::SETTLED;
    for kind in live(tx).await?.into_iter().filter(|k| k.on && (k.event == e.kind || settled && k.about == About::Cover)) {
        if !kinds::find(&kind.key).is_none_or(|k| (k.only)(&e.data)) {
            continue;
        }
        if kind.about == About::Cover {
            made += Box::pin(coaches::tell(tx, &kind, e)).await?;
            continue;
        }
        made += Box::pin(one_event(tx, &kind, e)).await?;
    }
    Ok(made)
}

/// What one kind of message says of one event.
pub(super) async fn one_event(tx: &mut PgConnection, kind: &Live, e: &Happened) -> Result<usize> {
    let Some(facts) = facts::gather(tx, kind.about, e).await? else { return Ok(0) };
    begun(tx, kind, &facts, e).await
}

/// Nothing goes out for a club that has not begun to send, nor for what happened before it did.
pub(super) async fn begun(tx: &mut PgConnection, kind: &Live, facts: &Facts, e: &Happened) -> Result<usize> {
    let around = around(tx, facts.club).await?;
    if !kind.staff && !around.rule.as_ref().and_then(|r| r.sends_from).is_some_and(|from| from <= e.occurred_at) {
        return Ok(0);
    }
    send(tx, kind, facts, &around, Some(e)).await
}

/// The way out for a channel. A link that does something for whoever holds it goes only by one an owner approved.
pub async fn way(db: &mut PgConnection, channel: &str, has_link: bool) -> Result<Option<Uuid>> {
    let row: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT id, links_by IS NOT NULL FROM messages.adapter WHERE switched_on AND channel = $1 ORDER BY (kind = 'outbox'), ($2 AND links_by IS NULL), id LIMIT 1")
            .bind(channel)
            .bind(has_link)
            .fetch_optional(db)
            .await?;
    match row {
        Some((_, false)) if has_link => Err(Error::conflict(format!(
            "{} cannot send links to sign or pay yet. An owner can allow it under Messages, Ways to send.",
            if channel == "sms" { "Texts" } else { "Email" }
        ))),
        row => Ok(row.map(|r| r.0)),
    }
}

/// Who would get a message of this kind about a person's booking now, if it can go to anybody. What `one_message` refuses is refused here.
pub async fn heard(db: &mut PgConnection, key: &str, person: Uuid, club: Uuid) -> Result<Option<Uuid>> {
    let kind = one(db, key).await?;
    if !kind.on || !club_rule(&mut *db, club).await?.sends_from.is_some_and(|from| from <= Utc::now()) {
        return Ok(None);
    }
    let club = Club::read(&mut *db, club).await?;
    for channel in [kind.email.then_some("email"), kind.sms.then_some("sms")].into_iter().flatten() {
        let (who, address) = super::booker(&mut *db, person, channel, Some(&club)).await?;
        let Some(address) = address else { continue };
        if way(&mut *db, channel, false).await?.is_some()
            && stopped(&mut *db, channel, &address).await?.is_none()
            && agreed(&mut *db, who, channel, "service").await?
        {
            return Ok(Some(who));
        }
    }
    Ok(None)
}

/// Writes down what one kind of message says to each of its readers, by each way that is on.
pub async fn send(tx: &mut PgConnection, kind: &Live, facts: &Facts, around: &Around, e: Option<&Happened>) -> Result<usize> {
    let mut made = 0;
    for channel in [kind.email.then_some("email"), kind.sms.then_some("sms")].into_iter().flatten() {
        for r in readers(tx, facts, channel, around.club.as_ref()).await? {
            made += one_message(tx, kind, facts, around, e, channel, &r).await?;
        }
    }
    Ok(made)
}

/// The sentence under a message that says why this reader gets it. Not everybody who hears from a club is a member.
async fn why_you(db: &mut PgConnection, kind: &Live, facts: &Facts, around: &Around, r: &Reader) -> Result<String> {
    let house = tame(&around.house);
    let because = match r.person {
        _ if r.staff.is_some() => format!("you work at {house}"),
        None => match (facts.values.get("host"), kind.about) {
            (Some(host), _) => format!("{host} invited you to {house}"),
            (None, About::Guest) => format!("you are a guest at {house}"),
            _ => return Ok(format!("You are getting this from {house}.")),
        },
        Some(person) => {
            let member: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
                   WHERE mp.person_id = $1 AND (mp.ends_on IS NULL OR mp.ends_on >= platform.today(m.club_id)) AND m.state IN ('pending', 'active', 'frozen') AND ($2::uuid IS NULL OR m.club_id = $2))",
            )
            .bind(person)
            .bind(around.club.as_ref().map(|c| c.id))
            .fetch_one(&mut *db)
            .await?;
            match facts.about.filter(|about| *about != person) {
                _ if member => format!("you are a member of {house}"),
                Some(child) => {
                    let name: String =
                        sqlx::query_scalar("SELECT coalesce(preferred_name, first_name) FROM people.person WHERE id = $1").bind(child).fetch_one(db).await?;
                    format!("you are a parent or guardian of {}", tame(&name))
                }
                None => format!("you have an account at {house}"),
            }
        }
    };
    Ok(format!("You are getting this because {because}."))
}

async fn one_message(tx: &mut PgConnection, kind: &Live, facts: &Facts, around: &Around, e: Option<&Happened>, channel: &str, r: &Reader) -> Result<usize> {
    let club = around.club.as_ref().map(|c| c.id);
    let Some((text, language)) = text_for(tx, &kind.key, club, &around.languages(r.language.as_deref())).await? else { return Ok(0) };
    let mut values = around.common();
    if let Some(n) = &r.first_name {
        values.insert("first_name", n.clone());
    }
    values.extend(facts.values.iter().map(|(k, v)| (*k, v.clone())));
    values.insert("why_you", why_you(tx, kind, facts, around, r).await?);
    let mut links = around.links.clone();
    links.extend(facts.links.clone());
    let stop = if kind.news
        && let (Some(person), Some(address)) = (r.person, &around.setup.address)
    {
        let code = auth::secret();
        links.insert("stop".into(), format!("{address}/stop#{code}"));
        Some((person, code))
    } else {
        None
    };
    let sms = channel == "sms";
    let (made, short) = if sms {
        // A link stands in a text message only when it was made for this one reader.
        if let Some(l) = links.get("sign") {
            values.insert("link_sign", l.clone());
        }
        let ends = around.sms_end(tx, r.address.as_deref(), kind.news, &language).await?;
        let says = put(&text.sms, &values).filter(|t| !t.trim().is_empty()).map(|t| format!("{}{ends}", t.trim()));
        (
            says.clone()
                .map(|body| Mail { subject: text.subject.clone(), preview: String::new(), html: String::new(), text: body })
                .ok_or("This message has no text message version.".to_string()),
            says,
        )
    } else {
        let look = Look { text: &text, about: kind.about, needs: kind.needs, values: &values, links: &links, language: &language, news: kind.news, dark: None };
        (around.mail(tx, look).await?, None)
    };
    let purpose = if kind.news { "news" } else { "service" };
    let mut why = match &r.address {
        None => Some(format!("There is no {} on file.", if sms { "phone" } else { "email" })),
        Some(a) => stopped(tx, channel, a).await?,
    };
    if why.is_none()
        && let Some(person) = r.person
        && !agreed(tx, person, channel, purpose).await?
    {
        why = Some("They have not agreed to get these messages.".into());
    }
    if why.is_none() && kind.news && stop.is_none() {
        why = Some("News needs an unsubscribe link. Set Harbor's own address first.".into());
    }
    let (mail, why) = match made {
        Ok(m) => (m, why),
        Err(w) => (
            Mail {
                subject: put(&text.subject, &values).unwrap_or_else(|| kind.name.clone()),
                preview: String::new(),
                html: String::new(),
                text: String::new(),
            },
            why.or(Some(w)),
        ),
    };
    let subject = if sms { put(&text.subject, &values).unwrap_or_else(|| kind.name.clone()) } else { mail.subject };
    let now = Utc::now();
    let at = e.and_then(|e| e.data["send_at"].as_str()).and_then(|t| t.parse::<DateTime<Utc>>().ok()).unwrap_or(now).max(now);
    let mut due = at;
    let mut state = if why.is_some() { "not_sent" } else { "waiting" };
    if let (Some(club), Some(rule)) = (&around.club, &around.rule)
        && !kind.staff
    {
        if !kind.any_hour {
            due = after_quiet(rule, club, at);
        }
        if state == "waiting" && !kind.urgent && !sms && r.person.is_some() && over_the_limit(tx, r.person, club, rule, now).await? {
            state = "kept";
            due = next_morning(rule, club, now);
        }
    }
    // Links made for one reader. The others are only pages.
    let has_link = !facts.links.is_empty();
    let (way, no_way) = match way(tx, channel, has_link).await {
        Ok(Some(id)) => (Some(id), None),
        Ok(None) => (None, Some(format!("No way to send {} is switched on. Add one under Messages.", if sms { "texts" } else { "email" }))),
        Err(Error::Told(p)) => (None, Some(p.detail)),
        Err(e) => return Err(e),
    };
    let (state, why) = if way.is_none() && state != "not_sent" { ("not_sent", no_way) } else { (state, why) };
    let person_about = if kind.staff { None } else { facts.about };
    let html = (!sms && !mail.html.is_empty()).then_some(mail.html);
    let done = sqlx::query(
        "INSERT INTO messages.message (id, person_id, about_id, staff_id, club_id, kind, event_id, adapter_id, channel, address, subject, preview, body, html, news, stop_code, holds, has_link, state, why, due_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21) ON CONFLICT DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(r.person)
    .bind(person_about)
    .bind(r.staff)
    .bind(club)
    .bind(&kind.key)
    .bind(e.map(|e| e.id))
    .bind(way)
    .bind(channel)
    .bind(&r.address)
    .bind(subject)
    .bind(mail.preview)
    .bind(short.unwrap_or(mail.text))
    .bind(html.filter(|_| state != "not_sent"))
    .bind(kind.news)
    .bind(stop.as_ref().filter(|_| state != "not_sent").map(|s| &s.1))
    .bind(&facts.holds)
    .bind(has_link)
    .bind(state)
    .bind(why)
    .bind(due)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() > 0
        && state != "not_sent"
        && let Some((person, code)) = stop
    {
        sqlx::query("INSERT INTO messages.stop_link (code_hash, person_id, channel, club_id) VALUES ($1, $2, $3, $4)")
            .bind(auth::hash(&code))
            .bind(person)
            .bind(channel)
            .bind(club)
            .execute(tx)
            .await?;
    }
    Ok(done.rows_affected() as usize)
}

impl Around {
    /// How to stop belongs under news, and under the first text message in a while.
    async fn sms_end(&self, db: &mut PgConnection, address: Option<&str>, news: bool, language: &str) -> Result<String> {
        let (seen,): (bool,) =
            sqlx::query_as("SELECT EXISTS (SELECT 1 FROM messages.message WHERE channel = 'sms' AND address = $1 AND state IN ('sent', 'sending', 'waiting', 'would_send') AND created_at > now() - interval '30 days')")
                .bind(address)
                .fetch_one(&mut *db)
                .await?;
        if seen && !news {
            return Ok(String::new());
        }
        let footer = text_for(db, "footer", self.club.as_ref().map(|c| c.id), &[language, "en"]).await?;
        Ok(footer.map(|f| f.0.sms).filter(|s| !s.trim().is_empty()).map(|s| format!(" {}", s.trim())).unwrap_or_default())
    }
}

async fn one_at_a_time(db: &mut PgConnection, person: Option<Uuid>) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(crate::db::lock_key(&format!("messages {person:?}"))).execute(db).await?;
    Ok(())
}

/// Whether what can wait has reached the club's limit for this person today.
async fn over_the_limit(db: &mut PgConnection, person: Option<Uuid>, club: &Club, rule: &ClubRule, now: DateTime<Utc>) -> Result<bool> {
    let urgent: Vec<&str> = KINDS.iter().filter(|k| k.urgent).map(|k| k.key).collect();
    // Two events at once do not both take the last place.
    one_at_a_time(db, person).await?;
    let (sent,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM messages.message WHERE person_id = $1 AND channel = 'email' AND NOT test AND state IN ('waiting', 'sending', 'sent', 'unsure', 'kept', 'would_send') AND NOT kind = ANY($2)
           AND created_at >= $3",
    )
    .bind(person)
    .bind(urgent)
    .bind(crate::desk::day_start(club, club.clock(now).date()))
    .fetch_one(db)
    .await?;
    Ok(sent >= i64::from(rule.most_a_day))
}

/// When the quiet hours end tomorrow.
fn next_morning(rule: &ClubRule, club: &Club, now: DateTime<Utc>) -> DateTime<Utc> {
    let day = club.clock(now).date() + chrono::Days::new(1);
    time::moment(Zone::of_club(&club.time_zone), day.and_time(rule.quiet_until))
}

/// Puts what was kept for a person into one message, once its morning has come.
pub async fn gather_kept(tx: &mut PgConnection) -> Result<bool> {
    let first: Option<(Uuid, Option<Uuid>, String)> =
        sqlx::query_as("SELECT person_id, club_id, address FROM messages.message WHERE state = 'kept' AND due_at <= now() ORDER BY due_at, id LIMIT 1")
            .fetch_optional(&mut *tx)
            .await?;
    let Some((person, club, address)) = first else { return Ok(false) };
    // One after the other for each person. Two that each held some of the messages would wait for each other.
    one_at_a_time(tx, Some(person)).await?;
    #[derive(FromRow)]
    struct Kept {
        id: Uuid,
        subject: String,
        holds: Option<Value>,
    }
    let kept: Vec<Kept> = sqlx::query_as(
        "SELECT id, subject, holds FROM messages.message WHERE state = 'kept' AND due_at <= now() AND person_id = $1 AND club_id IS NOT DISTINCT FROM $2 AND address = $3 ORDER BY id FOR UPDATE",
    )
    .bind(person)
    .bind(club)
    .bind(&address)
    .fetch_all(&mut *tx)
    .await?;
    let (mut ids, mut lines) = (Vec::new(), Vec::new());
    for k in kept {
        if still(tx, k.holds.as_ref()).await? {
            ids.push(k.id);
            lines.push(format!("- {}", k.subject));
        } else {
            sqlx::query("UPDATE messages.message SET state = 'not_sent', why = 'It was no longer so when it was due.' WHERE id = $1")
                .bind(k.id)
                .execute(&mut *tx)
                .await?;
        }
    }
    if ids.is_empty() {
        return Ok(true);
    }
    let around = around(tx, club).await?;
    let mut kind = one(tx, "gathered").await?;
    (kind.sms, kind.urgent) = (false, true);
    let mut facts = Facts { club, to: To::Person(person), about: Some(person), values: Values::new(), links: HashMap::new(), holds: None };
    facts.values.insert("messages", lines.join("\n"));
    // The first of them stands for the event, so the same ones never go twice.
    let because =
        Happened { id: ids[0], kind: "gathered".into(), occurred_at: Utc::now(), subject_type: "person".into(), subject_id: person, data: Value::Null };
    send(tx, &kind, &facts, &around, Some(&because)).await?;
    let one: Option<(Uuid,)> =
        sqlx::query_as("SELECT id FROM messages.message WHERE event_id = $1 AND kind = 'gathered'").bind(ids[0]).fetch_optional(&mut *tx).await?;
    sqlx::query("UPDATE messages.message SET state = 'gathered', gathered_in = $2, html = NULL, stop_code = NULL WHERE id = ANY($1)")
        .bind(&ids)
        .bind(one.map(|o| o.0))
        .execute(tx)
        .await?;
    Ok(true)
}

/// Whether what a waiting message is about is still so.
pub async fn still(db: &mut PgConnection, holds: Option<&Value>) -> Result<bool> {
    let Some(h) = holds else { return Ok(true) };
    let id = |name: &str| h[name].as_str().and_then(|v| Uuid::try_parse(v).ok());
    if h["coach"].is_string() {
        return Ok(sqlx::query_scalar("SELECT messages.coach_holds($1)").bind(h).fetch_one(db).await?);
    }
    if let (Some(booking), Some(at)) = (id("booking"), h["starts_at"].as_str().and_then(|t| t.parse::<DateTime<Utc>>().ok())) {
        // Only a reminder can be overtaken: the others say what happened, and that stays true. All of them end when the class begins.
        let reminder = h["reminder"] == true;
        let (so,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.id = $1 AND $2 > now() AND (NOT $3 OR (b.state = 'booked' AND s.state = 'published' AND s.starts_at = $2)))",
        )
        .bind(booking)
        .bind(at)
        .bind(reminder)
        .fetch_one(db)
        .await?;
        return Ok(so);
    }
    if let Some(sessions) = h["classes"].as_array() {
        let ids: Vec<Uuid> = sessions.iter().filter_map(|s| s.as_str()?.parse().ok()).collect();
        return Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.session WHERE id = ANY($1) AND starts_at > now())")
            .bind(ids)
            .fetch_one(db)
            .await?);
    }
    if let Some(enrolment) = id("enrolment")
        && h["reminder"] == true
    {
        return Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.enrolment WHERE id = $1 AND state = 'enrolled')")
            .bind(enrolment)
            .fetch_one(db)
            .await?);
    }
    // The place has been taken or has gone to the next in the meantime.
    if let Some(offer) = id("offer") {
        return Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM bookings.offer WHERE id = $1 AND ended_at IS NULL)").bind(offer).fetch_one(db).await?);
    }
    // The run was dropped or has begun.
    if let Some(item) = id("run_item") {
        return Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM billing.run_item i JOIN billing.run r ON r.id = i.run_id WHERE i.id = $1 AND i.state = 'new' AND r.state = 'ready')",
        )
        .bind(item)
        .fetch_one(db)
        .await?);
    }
    // Paid in the meantime, so nobody is asked for it again.
    if let Some(payment) = id("declined") {
        return Ok(sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = $1 AND p.state = 'declined'
               AND (SELECT coalesce(sum(amount_minor), 0) FROM billing.ledger_entry WHERE account_id = p.account_id AND ledger_code = 'receivable') > 0)",
        )
        .bind(payment)
        .fetch_one(db)
        .await?);
    }
    if let Some(account) = id("owing") {
        let late: i64 = sqlx::query_scalar("SELECT billing.overdue(a.id, platform.today(a.club_id) + 1) FROM billing.account a WHERE a.id = $1")
            .bind(account)
            .fetch_one(db)
            .await?;
        return Ok(Some(late) == h["minor"].as_i64());
    }
    Ok(true)
}

/// Writes one kind to one person now, because somebody asked for it, and answers with the address it goes to. It
/// says why when it cannot be.
pub async fn write_now(tx: &mut PgConnection, key: &str, facts: &Facts) -> Result<String> {
    let around = around(tx, facts.club).await?;
    let mut kind = one(tx, key).await?;
    if !kind.on {
        return Err(Error::conflict(format!("The message \"{}\" is switched off under Messages.", kind.name)));
    }
    if !kind.staff && around.rule.as_ref().is_none_or(|r| r.sends_from.is_none()) {
        return Err(Error::conflict("This club does not send messages yet. Switch it on under Messages, Setup."));
    }
    (kind.email, kind.sms, kind.any_hour, kind.urgent) = (true, false, true, true);
    let e = Happened { id: Uuid::now_v7(), kind: key.into(), occurred_at: Utc::now(), subject_type: String::new(), subject_id: Uuid::nil(), data: Value::Null };
    send(tx, &kind, facts, &around, Some(&e)).await?;
    let made: Option<(Option<String>, String, Option<String>)> =
        sqlx::query_as("SELECT address, state, why FROM messages.message WHERE event_id = $1 LIMIT 1").bind(e.id).fetch_optional(tx).await?;
    match made {
        Some((Some(address), state, _)) if state == "waiting" => Ok(address),
        Some((_, _, why)) => Err(Error::conflict(why.unwrap_or_else(|| "It could not be written.".into()))),
        None => Err(Error::conflict("There is no one to send it to.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clubs_together_go_by_the_name_they_share() {
        let name = |clubs: &[&str]| shared_name(&clubs.iter().map(|c| (*c).to_string()).collect::<Vec<_>>());
        assert_eq!(name(&["Tidewater North"]), "Tidewater North");
        assert_eq!(name(&["Tidewater North", "Tidewater South", "Tidewater Foundry"]), "Tidewater");
        assert_eq!((name(&["Pier One", "Tidewater"]), name(&[])), ("Your clubs".into(), "Your club".into()));
    }
}
