//! What a domain says about who may send mail in its name: SPF, DKIM and DMARC.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const WAIT: Duration = Duration::from_secs(4);
const TXT: u16 = 16;

/// One question to a name server, for the texts of a name.
fn question(id: u16, name: &str) -> Option<Vec<u8>> {
    let mut out = Vec::from(id.to_be_bytes());
    // One question, and please look it up for us.
    out.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 || !label.is_ascii() {
            return None;
        }
        out.push(label.len() as u8);
        out.extend(label.bytes());
    }
    out.extend([0, 0, TXT as u8, 0, 1]);
    (name.len() < 254).then_some(out)
}

/// Skips a name, which may end in a pointer to an earlier one.
fn skip(message: &[u8], mut at: usize) -> Option<usize> {
    loop {
        match *message.get(at)? {
            0 => return Some(at + 1),
            n if n >= 0xc0 => return Some(at + 2),
            n => at += 1 + usize::from(n),
        }
    }
}

enum Answered {
    Texts(Vec<String>),
    /// It did not fit. The same question over TCP gets all of it.
    Cut,
}

fn read(message: &[u8], id: u16) -> Option<Answered> {
    let two = |at: usize| Some(u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]));
    let flags = *message.get(2)?;
    if two(0)? != id || flags & 0x80 == 0 {
        return None;
    }
    if flags & 2 != 0 {
        return Some(Answered::Cut);
    }
    match message.get(3)? & 15 {
        0 => {}
        // There is no such name, so there is no text either.
        3 => return Some(Answered::Texts(vec![])),
        _ => return None,
    }
    let (questions, answers) = (two(4)?, two(6)?);
    let mut at = 12;
    for _ in 0..questions {
        at = skip(message, at)? + 4;
    }
    let mut out = Vec::new();
    for _ in 0..answers {
        at = skip(message, at)?;
        let (kind, length) = (two(at)?, usize::from(two(at + 8)?));
        let data = message.get(at + 10..at + 10 + length)?;
        at += 10 + length;
        if kind == TXT {
            // A long text comes in pieces that belong together.
            let (mut text, mut n) = (Vec::new(), 0);
            while let Some(size) = data.get(n) {
                text.extend(data.get(n + 1..n + 1 + usize::from(*size))?);
                n += 1 + usize::from(*size);
            }
            out.push(String::from_utf8_lossy(&text).into_owned());
        }
    }
    Some(Answered::Texts(out))
}

/// The texts of a name, or nothing when nobody answered.
fn texts(server: SocketAddr, name: &str) -> Option<Vec<String>> {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    let id = u16::from_be_bytes([bytes[0], bytes[1]]);
    let ask = question(id, name)?;
    let mut answer = [0u8; 1500];
    for _ in 0..2 {
        let here = if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let line = UdpSocket::bind(here).ok()?;
        line.set_read_timeout(Some(WAIT)).ok()?;
        line.connect(server).ok()?;
        line.send(&ask).ok()?;
        let Ok(n) = line.recv(&mut answer) else { continue };
        match read(&answer[..n], id) {
            Some(Answered::Texts(t)) => return Some(t),
            Some(Answered::Cut) => break,
            None => {}
        }
    }
    let mut line = TcpStream::connect_timeout(&server, WAIT).ok()?;
    line.set_read_timeout(Some(WAIT)).ok()?;
    line.write_all(&u16::try_from(ask.len()).ok()?.to_be_bytes()).ok()?;
    line.write_all(&ask).ok()?;
    let mut size = [0u8; 2];
    line.read_exact(&mut size).ok()?;
    let mut whole = vec![0u8; usize::from(u16::from_be_bytes(size))];
    line.read_exact(&mut whole).ok()?;
    match read(&whole, id)? {
        Answered::Texts(t) => Some(t),
        Answered::Cut => None,
    }
}

/// The name server this machine asks.
fn server() -> Option<SocketAddr> {
    let file = std::fs::read_to_string("/etc/resolv.conf").ok()?;
    let ip: IpAddr = file.lines().filter_map(|l| l.trim().strip_prefix("nameserver")).find_map(|a| a.trim().parse().ok())?;
    Some(SocketAddr::new(ip, 53))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SenderRecord {
    /// `SPF`, `DKIM` or `DMARC`.
    pub name: String,
    /// `good`, `weak`, `missing`, or `unknown` when it could not be read.
    pub state: String,
    pub says: String,
}

/// Looks the three of them up. It takes some seconds and talks to nobody but the name server.
pub fn look(domain: &str, selector: Option<&str>, ses: bool) -> Vec<SenderRecord> {
    let ask = |name: &str| server().and_then(|s| texts(s, name));
    let parent = domain.split_once('.').map(|d| d.1).filter(|p| p.contains('.'));
    let mut rules = ask(&format!("_dmarc.{domain}"));
    // A part of a domain without a rule of its own has the rule of the whole.
    if let (Some(found), Some(parent)) = (&rules, parent)
        && !found.iter().any(|t| is_dmarc(t))
    {
        rules = ask(&format!("_dmarc.{parent}"));
    }
    let key = selector.map(|s| ask(&format!("{s}._domainkey.{domain}")));
    judge(ask(domain).as_deref(), rules.as_deref(), key.as_ref().map(|k| k.as_deref()), ses)
}

fn is_dmarc(text: &str) -> bool {
    text.to_ascii_lowercase().starts_with("v=dmarc1")
}
/// The value of one part of a record, such as `p` in `v=DMARC1; p=reject`.
fn part(text: &str, name: &str) -> Option<String> {
    text.split(';').filter_map(|p| p.split_once('=')).find(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_ascii_lowercase())
}

fn judge(spf: Option<&[String]>, dmarc: Option<&[String]>, dkim: Option<Option<&[String]>>, ses: bool) -> Vec<SenderRecord> {
    let say = |name: &str, state: &str, says: &str| SenderRecord { name: name.into(), state: state.into(), says: says.into() };
    let unread = |name: &str| say(name, "unknown", "It could not be read just now. Check again later.");
    let spf = match spf.map(|all| all.iter().map(|t| t.to_ascii_lowercase()).filter(|t| t == "v=spf1" || t.starts_with("v=spf1 ")).collect::<Vec<_>>()) {
        None => unread("SPF"),
        Some(all) => match all.as_slice() {
            // SES sends under a name of AWS that has this record, and mailboxes look there.
            [] if ses => say("SPF", "good", "Amazon SES sends under a name of its own that has this record. Your domain needs none for it."),
            [] => say("SPF", "missing", "The domain doesn't say who can send email for it. Add a TXT record that starts with v=spf1."),
            [one] if one.split_whitespace().any(|w| w == "+all" || w == "all") => {
                say("SPF", "weak", "It lets anyone send for this domain. End it with ~all or -all.")
            }
            [_] => say("SPF", "good", "The domain names who may send for it."),
            _ => say("SPF", "weak", "There is more than one such record, so mailboxes use none. Make them one."),
        },
    };
    let dkim = match dkim {
        None => say("DKIM", "unknown", "Enter the name of the key your sender gave you, and Harbor will look for it."),
        Some(None) => unread("DKIM"),
        Some(Some(all)) => match all.iter().find_map(|t| part(t, "p")) {
            Some(key) if !key.is_empty() => say("DKIM", "good", "The key that signs your mail is there."),
            Some(_) => say("DKIM", "missing", "This key was revoked. Add the one your sender uses now."),
            None => say("DKIM", "missing", "There is no key with that name. Add the records your sender gave you."),
        },
    };
    let dmarc = match dmarc.map(|all| all.iter().find(|t| is_dmarc(t)).map(|t| part(t, "p").unwrap_or_default())) {
        None => unread("DMARC"),
        Some(None) => say("DMARC", "missing", "The domain doesn't say what to do with fake email in your name. Add a TXT record at _dmarc."),
        Some(Some(p)) if p == "reject" || p == "quarantine" => say("DMARC", "good", "Fake email in your name is stopped."),
        Some(Some(_)) => say(
            "DMARC",
            "weak",
            "It watches and stops nothing yet. Before you make it stricter, check that everything sent from this domain passes, your office email too.",
        ),
    };
    vec![spf, dkim, dmarc]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer as a name server writes it, with a pointer back to the name that was asked.
    fn answer(id: u16, name: &str, all: &[&[&str]]) -> Vec<u8> {
        let mut m = question(id, name).unwrap();
        (m[2], m[3]) = (0x81, 0x80);
        m[7] = all.len() as u8;
        for pieces in all {
            let data: Vec<u8> = pieces.iter().flat_map(|p| std::iter::once(p.len() as u8).chain(p.bytes())).collect();
            m.extend([0xc0, 12, 0, TXT as u8, 0, 1, 0, 0, 0, 60]);
            m.extend((data.len() as u16).to_be_bytes());
            m.extend(data);
        }
        m
    }

    #[test]
    fn an_answer_is_read_whole_and_a_broken_one_not_at_all() {
        let m = answer(7, "example.com", &[&["v=spf1 include:", "amazonses.com ~all"], &["other"]]);
        let Some(Answered::Texts(t)) = read(&m, 7) else { panic!("not read") };
        assert_eq!(t, ["v=spf1 include:amazonses.com ~all", "other"]);
        assert!(read(&m, 8).is_none(), "it answers another question");
        for n in 0..m.len() {
            assert!(!matches!(read(&m[..n], 7), Some(Answered::Texts(t)) if t.len() == 2), "cut at {n}");
        }
        // Whatever a byte is changed to, there is an answer or none, and never a stop.
        for n in 0..m.len() {
            for byte in 0..=u8::MAX {
                let mut bad = m.clone();
                bad[n] = byte;
                let _ = read(&bad, 7);
            }
        }
        assert!(question(1, "a..b").is_none() && question(1, &"a".repeat(64)).is_none());
    }

    #[test]
    fn each_record_is_judged() {
        let t = |s: &[&str]| s.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let states = |spf: &[&str], dmarc: &[&str], dkim: &[&str]| {
            judge(Some(&t(spf)), Some(&t(dmarc)), Some(Some(&t(dkim))), true).into_iter().map(|r| r.state).collect::<Vec<_>>()
        };
        assert_eq!(states(&["v=spf1 include:amazonses.com -all"], &["v=DMARC1; p=reject"], &["v=DKIM1; p=MIGf"]), ["good", "good", "good"]);
        assert_eq!(states(&["v=spf1 +all"], &["v=DMARC1; p=none"], &["p="]), ["weak", "missing", "weak"]);
        assert_eq!(states(&["v=spf1 a", "v=spf1 b"], &["hello"], &[]), ["weak", "missing", "missing"]);
        // With SES the record at the club's own domain says nothing about its mail, so nobody is asked to change it. One that is wrong for everybody still is.
        for spf in [&[][..], &["v=spf1 -all"], &["v=spf1 include:office.example.com ~all"]] {
            let found = judge(Some(&t(spf)), Some(&[]), None, true);
            assert_eq!(found[0].state, "good", "{spf:?}");
            assert!(!found[0].says.contains("amazonses"), "{}", found[0].says);
        }
        assert_eq!(judge(Some(&[]), Some(&[]), None, false)[0].state, "missing");
        assert!(judge(None, None, None, false).iter().all(|r| r.state == "unknown"));
    }
}
