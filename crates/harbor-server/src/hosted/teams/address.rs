//! The names teams can have: the part of a host name before the first dot.

use crate::error::{Error, Result};

/// Names Harbor may need itself, or that somebody could pose as Harbor with.
const KEPT: &[&str] = &[
    "about",
    "abuse",
    "account",
    "accounts",
    "admin",
    "administrator",
    "alert",
    "alerts",
    "api",
    "app",
    "apps",
    "asset",
    "assets",
    "auth",
    "autoconfig",
    "autodiscover",
    "beta",
    "billing",
    "blog",
    "bounce",
    "cdn",
    "club",
    "clubs",
    "console",
    "contact",
    "dashboard",
    "demo",
    "dev",
    "developer",
    "developers",
    "dns",
    "docs",
    "download",
    "downloads",
    "email",
    "example",
    "files",
    "ftp",
    "git",
    "harbor",
    "harborforclubs",
    "help",
    "home",
    "hooks",
    "host",
    "hosted",
    "hostmaster",
    "hosting",
    "id",
    "identity",
    "imap",
    "info",
    "install",
    "internal",
    "invoice",
    "invoices",
    "legal",
    "local",
    "localhost",
    "login",
    "logout",
    "mail",
    "media",
    "member",
    "members",
    "mfa",
    "monitor",
    "monitoring",
    "mx",
    "new",
    "news",
    "noreply",
    "official",
    "ops",
    "partner",
    "partners",
    "password",
    "pay",
    "payment",
    "payments",
    "portal",
    "postmaster",
    "pricing",
    "privacy",
    "prod",
    "production",
    "public",
    "register",
    "release",
    "reset",
    "root",
    "sales",
    "secure",
    "security",
    "server",
    "service",
    "services",
    "settings",
    "shop",
    "signin",
    "signup",
    "site",
    "smtp",
    "sso",
    "staff",
    "stage",
    "staging",
    "start",
    "static",
    "status",
    "store",
    "support",
    "sysadmin",
    "system",
    "team",
    "teams",
    "terms",
    "test",
    "testing",
    "trust",
    "update",
    "updates",
    "upload",
    "uploads",
    "verify",
    "web",
    "webhook",
    "webhooks",
    "webmaster",
    "welcome",
    "wpad",
    "www",
];

/// A name with everything that looks alike made the same, so `t1dewater` and `tide-water` are both `tidewater`.
pub fn looks_like(name: &str) -> String {
    let plain: String = name
        .chars()
        .filter(|c| *c != '-')
        .map(|c| match c {
            '0' => 'o',
            '1' | 'i' => 'l',
            '5' => 's',
            '2' => 'z',
            '8' => 'b',
            c => c,
        })
        .collect();
    plain.replace("rn", "m").replace("vv", "w").replace("cl", "d")
}

/// The name as it is kept, or why nobody can have it. Whether another team has it is asked elsewhere.
pub fn allowed(name: &str) -> Result<String> {
    let no = |why: &str| Err(Error::invalid("address", why));
    let name = name.trim().to_ascii_lowercase();
    if !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return no("Use the letters a to z, numbers and hyphens.");
    }
    if !(3..=40).contains(&name.len()) {
        return no("Use from 3 to 40 characters.");
    }
    if name.starts_with('-') || name.ends_with('-') || name.contains("--") {
        return no("Put a hyphen only between two letters or numbers.");
    }
    if !name.bytes().any(|b| b.is_ascii_lowercase()) {
        return no("Use at least one letter.");
    }
    let plain = looks_like(&name);
    let ours = looks_like("harbor");
    let kept = |word: &str| KEPT.iter().any(|k| looks_like(k) == word);
    // harbor-support, support-harbor and the like would look as if they came from Harbor.
    let posing = [plain.strip_prefix(&ours), plain.strip_suffix(&ours)].into_iter().flatten().any(kept);
    if kept(&plain) || posing {
        return no("Harbor keeps that one for itself. Choose another.");
    }
    Ok(name)
}

/// The address all teams share, such as `app.example.com`. Each team is one name below it.
#[derive(Clone, Debug)]
pub struct Base {
    host: String,
    scheme: &'static str,
}

/// Which part of a hosted Harbor a host name leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum Host<'a> {
    /// The front door, where people find their team.
    Front,
    /// Maybe a team. The main database says.
    Team(&'a str),
    Unknown,
}

impl Base {
    pub fn new(host: &str) -> anyhow::Result<Self> {
        let host = host.trim().to_ascii_lowercase();
        let name = host.split(':').next().unwrap_or_default();
        let local = name == "localhost" || name.ends_with(".localhost");
        let good = !name.is_empty() && name.split('.').all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
        anyhow::ensure!(good && (local || (name.contains('.') && !host.contains(':'))), "{host} cannot be the address of teams");
        Ok(Self { host, scheme: if local { "http" } else { "https" } })
    }

    /// The host name as a browser sent it, or as the edge wrote it down.
    pub fn read<'a>(&self, host: &'a str) -> Host<'a> {
        if host == self.host {
            return Host::Front;
        }
        match host.strip_suffix(self.host.as_str()).and_then(|h| h.strip_suffix('.')) {
            Some(name) if !name.is_empty() && !name.contains('.') => Host::Team(name),
            _ => Host::Unknown,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// Where the front door is open.
    pub fn front(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }

    /// Where a team is open.
    pub fn of(&self, address: &str) -> String {
        format!("{}://{address}.{}", self.scheme, self.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_team_can_have_an_ordinary_name_and_not_one_of_harbors() {
        for good in ["tidewater", "Tidewater-North", "abc", "club-24", " saltmarsh ", "northharbor"] {
            assert!(allowed(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "ab",
            "-abc",
            "abc-",
            "a--b",
            "xn--tidewater",
            "tide water",
            "tide.water",
            "tid\u{e9}water",
            "123",
            "tide_water",
            "www",
            "admin",
            "adm1n",
            "ad-min",
            "supp0rt",
            "harbor",
            "harb0r",
            "harbor-support",
            "support-harbor",
            "harbor-billing",
            "harborlogin",
            "a/b",
            "a%2eb",
        ] {
            assert!(allowed(bad).is_err(), "{bad}");
        }
        assert!(allowed(&"a".repeat(40)).is_ok());
        assert!(allowed(&"a".repeat(41)).is_err());
    }

    #[test]
    fn names_that_look_alike_are_one_name() {
        for other in ["t1dewater", "tide-water", "tldewater", "tidevvater"] {
            assert_eq!(looks_like(other), looks_like("tidewater"), "{other}");
        }
        assert_eq!(looks_like("rnarina"), looks_like("marina"));
        assert_ne!(looks_like("tidewater"), looks_like("saltmarsh"));
    }

    #[test]
    fn a_host_leads_to_the_front_door_one_team_or_nowhere() {
        let base = Base::new("App.Example.com").unwrap();
        assert_eq!(base.read("app.example.com"), Host::Front);
        assert_eq!(base.read("tidewater.app.example.com"), Host::Team("tidewater"));
        for nowhere in
            ["", "example.com", ".app.example.com", "a.b.app.example.com", "tidewaterapp.example.com", "app.example.com.example.org", "app.example.com:443"]
        {
            assert_eq!(base.read(nowhere), Host::Unknown, "{nowhere}");
        }
        assert_eq!(base.of("tidewater"), "https://tidewater.app.example.com");
        assert_eq!(Base::new("teams.localhost:4600").unwrap().of("a"), "http://a.teams.localhost:4600");
        for bad in ["", "app", "https://app.example.com", "app.example.com:8443", "app..com", "app.example.com/x"] {
            assert!(Base::new(bad).is_err(), "{bad}");
        }
    }
}
