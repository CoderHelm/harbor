//! A message as staff write it, and what becomes of it: an email in HTML and plain text, and a text message.
//! Nobody writes HTML, every value is escaped, and a button leads only to a page Harbor knows.

use std::collections::HashMap;
use std::fmt::Write;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::kinds::{About, words};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct MessageText {
    pub subject: String,
    /// The line a mailbox shows beside the subject.
    #[serde(default)]
    pub preview: String,
    pub blocks: Vec<Block>,
    /// The same as a text message. Empty when there is none.
    #[serde(default)]
    pub sms: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schema(as = MessageBlock)]
pub enum Block {
    /// Paragraphs with an empty line between. `# ` starts a heading, `- ` a line of a list, and `**two stars**` make words bold.
    Text { text: String },
    /// `link` names a page Harbor knows, such as `pay`. Addresses are never written into a text.
    Button { text: String, link: String },
    /// Facts under each other. A row with nothing to fill in is left out.
    Details { rows: Vec<Row> },
    /// The club, where it is and its phone.
    Address,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[schema(as = MessageDetail)]
pub struct Row {
    pub label: String,
    pub value: String,
}

/// Where a button may lead, in the words staff see.
pub const LINKS: &[(&str, &str)] = &[
    ("account", "The member's account"),
    ("book", "Classes and bookings"),
    ("pay", "Paying a balance"),
    ("card", "Adding a way to pay"),
    ("website", "The club's website"),
    ("office", "Harbor, for staff"),
    ("cover", "The coach's own day in Harbor"),
    ("sign", "The papers to sign"),
    ("stop", "Unsubscribing from news"),
];

/// Something that keeps a text from being published.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[schema(as = MessageTextProblem)]
pub struct Wrong {
    /// `subject`, `preview`, `sms`, or `blocks.2` for the third block.
    pub field: String,
    pub says: String,
}
impl std::fmt::Display for Wrong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.says)
    }
}

/// The names between curly brackets, or nothing when a bracket is not closed.
fn named(text: &str) -> Option<Vec<&str>> {
    text.split("{{").skip(1).map(|p| p.split_once("}}").map(|(w, _)| w.trim())).collect()
}

impl Block {
    fn parts(&self) -> Vec<&str> {
        match self {
            Block::Text { text } | Block::Button { text, .. } => vec![text],
            Block::Details { rows } => rows.iter().flat_map(|r| [r.label.as_str(), r.value.as_str()]).collect(),
            Block::Address => vec![],
        }
    }
}

/// Everything that is wrong with a text. The kind says which words there are and which it must have.
pub fn wrongs(text: &MessageText, about: About, needs: &[&str]) -> Vec<Wrong> {
    let mut out = Vec::new();
    let mut say = |field: &str, says: String| out.push(Wrong { field: field.into(), says });
    let known: Vec<&str> = words(about).map(|w| w.name).collect();
    let mut used: Vec<String> = Vec::new();
    let mut look = |field: &str, part: &str, extra: &[&str]| -> Option<(String, String)> {
        let Some(names) = named(part) else { return Some((field.into(), "A bracket is not closed. Fields look like {{club}}.".into())) };
        used.extend(names.iter().map(|n| (*n).to_string()));
        if let Some(bad) = names.iter().find(|n| !known.contains(n) && !extra.contains(n)) {
            return Some((field.into(), format!("{{{{{bad}}}}} cannot be used in this message.")));
        }
        let low = part.to_lowercase();
        ["http://", "https://", "www."]
            .iter()
            .any(|a| low.contains(a))
            .then(|| (field.into(), "Do not write a web address. Add a button and choose what it opens.".into()))
    };
    let mut found = Vec::new();
    found.extend(look("subject", &text.subject, &[]));
    found.extend(look("preview", &text.preview, &[]));
    for (n, b) in text.blocks.iter().enumerate() {
        for part in b.parts() {
            found.extend(look(&format!("blocks.{n}"), part, &[]));
        }
    }
    let in_mail = used.clone();
    used.clear();
    let look = |part: &str| {
        named(part).map(|names| {
            let bad = names.iter().find(|n| !known.contains(n) && **n != "link_sign").map(|n| (*n).to_string());
            (names.contains(&"code"), bad)
        })
    };
    match look(&text.sms) {
        None => found.push(("sms".into(), "A bracket is not closed. Fields look like {{club}}.".into())),
        Some((_, Some(bad))) => found.push(("sms".into(), format!("{{{{{bad}}}}} cannot be used in this message."))),
        Some((false, None)) if needs.contains(&"code") && !text.sms.is_empty() => found.push(("sms".into(), "Add {{code}}. The message needs it.".into())),
        Some(_) => {}
    }
    found.into_iter().for_each(|(f, s)| say(&f, s));
    if text.subject.trim().is_empty() || text.subject.chars().count() > 200 || text.subject.contains(['\n', '\r']) {
        say("subject", "Write a subject of one line.".into());
    }
    if text.preview.chars().count() > 200 {
        say("preview", "Keep it to one line.".into());
    }
    if text.sms.chars().count() > 600 {
        say("sms", "Keep it short. Longer texts cost more.".into());
    }
    if text.blocks.is_empty() {
        say("blocks", "Write the text.".into());
    }
    for (n, b) in text.blocks.iter().enumerate() {
        let field = format!("blocks.{n}");
        match b {
            Block::Text { text } if text.trim().is_empty() => say(&field, "This text is empty. Write something or remove it.".into()),
            Block::Button { text, .. } if text.trim().is_empty() => say(&field, "Write the button text.".into()),
            Block::Button { link, .. } if !LINKS.iter().any(|l| l.0 == link) => say(&field, "Choose what the button opens.".into()),
            Block::Button { link, .. } if link == "stop" && !needs.contains(&"link:stop") => {
                say(&field, "The unsubscribe link is already at the bottom of every news message.".into())
            }
            Block::Button { link, .. } if link == "sign" && about != About::Paper => say(&field, "There is nothing to sign in this message.".into()),
            Block::Button { link, .. } if link == "cover" && about != About::Cover => say(&field, "There is no class to cover in this message.".into()),
            Block::Details { rows } if rows.is_empty() || rows.iter().any(|r| r.label.trim().is_empty() || r.value.trim().is_empty()) => {
                say(&field, "Fill in each row, or remove it.".into());
            }
            _ => {}
        }
    }
    let leads: Vec<&str> = text.blocks.iter().filter_map(|b| if let Block::Button { link, .. } = b { Some(link.as_str()) } else { None }).collect();
    for need in needs {
        match need.strip_prefix("link:") {
            Some(link) if !leads.contains(&link) => {
                let name = LINKS.iter().find(|l| l.0 == link).map_or(link, |l| l.1);
                say("blocks", format!("Add a button that opens: {name}."));
            }
            None if !in_mail.iter().any(|u| u == need) => say("blocks", format!("Add {{{{{need}}}}}. The message needs it.")),
            _ => {}
        }
    }
    out
}

/// How large a draft may be, whatever is wrong with it.
pub fn fits(text: &MessageText) -> bool {
    text.blocks.len() <= 40 && serde_json::to_string(text).is_ok_and(|t| t.len() <= 60_000)
}

pub type Values = HashMap<&'static str, String>;

/// Puts the values in. Nothing comes back when one of them is not known.
pub fn put(text: &str, values: &Values) -> Option<String> {
    let mut parts = text.split("{{");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let (word, rest) = part.split_once("}}")?;
        out.push_str(values.get(word.trim()).filter(|v| !v.trim().is_empty())?);
        out.push_str(rest);
    }
    Some(out)
}

/// What stands around every message of a club.
pub struct Frame<'a> {
    pub club: &'a str,
    pub postal: Option<&'a str>,
    pub phone: Option<&'a str>,
    pub footer: &'a MessageText,
    pub links: &'a HashMap<String, String>,
    /// News carries the link that stops it. What somebody holds does not.
    pub news: bool,
    pub language: &'a str,
    /// Shown as light or as dark, for a preview. A mailbox decides for itself.
    pub dark: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[schema(as = FinishedMail)]
pub struct Mail {
    pub subject: String,
    pub preview: String,
    pub html: String,
    pub text: String,
}

/// A line of a text once it is filled in.
enum Line {
    Heading(String),
    Item(String),
    Says(String),
}

fn paragraphs(text: &str, values: &Values) -> Vec<Vec<Line>> {
    let read = |p: &str| {
        // First the lines without a value go, so that a value of several lines counts as lines.
        let filled: Vec<String> = p.lines().filter_map(|l| put(l, values)).collect();
        filled
            .iter()
            .flat_map(|l| l.lines())
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| match (l.strip_prefix("# "), l.strip_prefix("- ")) {
                (Some(h), _) => Line::Heading(h.into()),
                (_, Some(i)) => Line::Item(i.into()),
                _ => Line::Says(l.into()),
            })
            .collect::<Vec<_>>()
    };
    text.split("\n\n").map(read).filter(|p| !p.is_empty()).collect()
}

pub fn escape(text: &str) -> String {
    text.chars().fold(String::with_capacity(text.len()), |mut out, c| {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
        out
    })
}

/// Escapes a line and makes the words between two stars bold.
fn bold(line: &str) -> String {
    let parts: Vec<&str> = line.split("**").collect();
    if parts.len() < 3 {
        return escape(line);
    }
    let last = parts.len() - 1;
    let mut out = String::new();
    for (n, part) in parts.iter().enumerate() {
        match (n % 2 == 1, n == last) {
            (true, false) => write!(out, "<strong class=\"ink\" style=\"color:#0a0a0a;font-weight:600\">{}</strong>", escape(part)).unwrap_or_default(),
            // An odd star at the end stays what it is.
            (true, true) => write!(out, "**{}", escape(part)).unwrap_or_default(),
            _ => out.push_str(&escape(part)),
        }
    }
    out
}

const FONT: &str = "Figtree,-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif";
const DARK: &str = ".page{background:#0f0f10!important}.ink{color:#fafafa!important}.text{color:#e9e9ec!important}.mute{color:#a1a1aa!important}\
.line{border-color:#2b2b2f!important}.main{background:#fff!important;color:#0a0a0a!important}.blue{background:#6ea8ff!important;color:#0a0a0a!important}.link{color:#6ea8ff!important}";

fn button(out: &mut String, text: &str, url: &str, link: &str) {
    // The button that moves money is blue. Every other one is black.
    let (class, color) = if link == "pay" { ("blue", "#0058d6") } else { ("main", "#000000") };
    let _ = write!(
        out,
        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"margin:28px 0\"><tr><td class=\"{class}\" style=\"background:{color};border-radius:24px\">\
         <a class=\"{class}\" href=\"{}\" style=\"display:inline-block;padding:13px 28px;border-radius:24px;background:{color};color:#ffffff;font:600 16px/22px {FONT};text-decoration:none\">{}</a></td></tr></table>",
        escape(url),
        escape(text)
    );
}

fn html_text(out: &mut String, text: &str, values: &Values, small: bool) {
    let (size, class, color) = if small { ("14px/20px", "mute", "#5f5f69") } else { ("16px/25px", "text", "#18181b") };
    for p in paragraphs(text, values) {
        let mut open = "";
        for line in &p {
            let (tag, start, body, style) = match line {
                Line::Heading(t) => ("", "<h2", bold(t), format!(" class=\"ink\" style=\"margin:28px 0 12px;color:#0a0a0a;font:700 24px/30px {FONT}\">")),
                Line::Item(t) => ("ul", "<li", bold(t), " style=\"margin:0 0 8px\">".to_string()),
                Line::Says(t) => ("p", "", bold(t), String::new()),
            };
            if tag != open {
                if !open.is_empty() {
                    let _ = write!(out, "</{open}>");
                }
                match tag {
                    "ul" => write!(out, "<ul class=\"{class}\" style=\"margin:0 0 16px;padding:0 0 0 22px;color:{color};font:400 {size} {FONT}\">"),
                    "p" => write!(out, "<p class=\"{class}\" style=\"margin:0 0 16px;color:{color};font:400 {size} {FONT}\">"),
                    _ => Ok(()),
                }
                .unwrap_or_default();
                open = tag;
            } else if tag == "p" {
                out.push_str("<br>");
            }
            let end = match line {
                Line::Heading(_) => "</h2>",
                Line::Item(_) => "</li>",
                Line::Says(_) => "",
            };
            let _ = write!(out, "{start}{style}{body}{end}");
        }
        if !open.is_empty() {
            let _ = write!(out, "</{open}>");
        }
    }
}

/// `card ending in 4242` stands inside a sentence. Alone in a row it starts with a capital.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// The facts that have a value.
fn rows(rows: &[Row], values: &Values) -> Vec<(String, String)> {
    let one = |r: &Row| {
        let value = put(&r.value, values)?.lines().map(|l| l.trim_start_matches("- ")).collect::<Vec<_>>().join(", ");
        Some((put(&r.label, values)?, if r.value.trim() == "{{method}}" { capital(&value) } else { value }))
    };
    rows.iter().filter_map(one).collect()
}

fn plain(text: &str, values: &Values) -> String {
    let line = |l: &Line| match l {
        Line::Item(t) => format!("- {}", t.replace("**", "")),
        Line::Heading(t) | Line::Says(t) => t.replace("**", ""),
    };
    paragraphs(text, values).iter().map(|p| p.iter().map(line).collect::<Vec<_>>().join("\n")).collect::<Vec<_>>().join("\n\n")
}

impl Frame<'_> {
    fn link(&self, name: &str) -> Option<&String> {
        self.links.get(name).filter(|_| name != "stop" || self.news)
    }

    fn html(&self, out: &mut String, blocks: &[Block], values: &Values, small: bool) {
        for b in blocks {
            match b {
                Block::Text { text } => html_text(out, text, values, small),
                Block::Button { text, link } => {
                    let (Some(words), Some(url)) = (put(text, values), self.link(link)) else { continue };
                    if small {
                        let _ = write!(
                            out,
                            "<p style=\"margin:0 0 12px;font:400 14px/20px {FONT}\"><a class=\"link\" href=\"{}\" style=\"color:#0058d6;font-weight:600\">{}</a></p>",
                            escape(url),
                            escape(&words)
                        );
                    } else {
                        button(out, &words, url, link);
                    }
                }
                Block::Details { rows: all } => {
                    let all = rows(all, values);
                    if all.is_empty() {
                        continue;
                    }
                    out.push_str("<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" class=\"line\" style=\"margin:8px 0 24px;border-top:1px solid #0a0a0a\">");
                    for (label, value) in all {
                        let _ = write!(
                            out,
                            "<tr><td class=\"mute line\" width=\"38%\" valign=\"top\" style=\"padding:12px 16px 12px 0;border-bottom:1px solid #e4e4e7;color:#5f5f69;font:400 15px/22px {FONT}\">{}</td>\
                             <td class=\"ink line\" valign=\"top\" style=\"padding:12px 0;border-bottom:1px solid #e4e4e7;color:#0a0a0a;font:600 15px/22px {FONT}\">{}</td></tr>",
                            escape(&label),
                            escape(&value)
                        );
                    }
                    out.push_str("</table>");
                }
                Block::Address => {
                    let lines: Vec<String> = [Some(self.club), self.postal, self.phone].into_iter().flatten().flat_map(str::lines).map(escape).collect();
                    let _ = write!(out, "<p class=\"mute\" style=\"margin:0 0 12px;color:#5f5f69;font:400 14px/20px {FONT}\">{}</p>", lines.join("<br>"));
                }
            }
        }
    }

    fn text(&self, blocks: &[Block], values: &Values) -> String {
        let one = |b: &Block| match b {
            Block::Text { text } => plain(text, values),
            Block::Button { text, link } => self.link(link).and_then(|url| Some(format!("{}:\n{url}", put(text, values)?))).unwrap_or_default(),
            Block::Details { rows: all } => rows(all, values).iter().map(|(l, v)| format!("{l}: {v}")).collect::<Vec<_>>().join("\n"),
            Block::Address => [Some(self.club), self.postal, self.phone].into_iter().flatten().collect::<Vec<_>>().join("\n"),
        };
        blocks.iter().map(one).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
    }
}

/// Makes the email. Nothing comes back when the subject has a word with no value.
pub fn mail(text: &MessageText, values: &Values, frame: &Frame<'_>) -> Option<Mail> {
    let line = |t: String| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let subject = line(put(&text.subject, values)?);
    let preview = put(&text.preview, values).map(line).unwrap_or_default();
    let (scheme, dark) = match frame.dark {
        None => ("light dark", format!("@media (prefers-color-scheme:dark){{{DARK}}}")),
        Some(true) => ("dark", DARK.to_string()),
        Some(false) => ("light", String::new()),
    };
    let mut out = String::with_capacity(8_000);
    let _ = write!(
        out,
        "<!DOCTYPE html><html lang=\"{}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"{scheme}\">\
         <meta name=\"supported-color-schemes\" content=\"{scheme}\"><meta name=\"format-detection\" content=\"telephone=no,date=no,address=no\"><title>{}</title><style>:root{{color-scheme:{scheme}}}{dark}</style></head>\
         <body class=\"page\" style=\"margin:0;padding:0;background:#ffffff;-webkit-text-size-adjust:100%\">",
        escape(frame.language),
        escape(&subject)
    );
    if !preview.is_empty() {
        // The spaces keep a mailbox from showing the start of the text behind the preview.
        let _ = write!(
            out,
            "<div style=\"display:none;max-height:0;overflow:hidden;mso-hide:all\">{}{}</div>",
            escape(&preview),
            "&#8199;&#65279;&#847; ".repeat(40)
        );
    }
    let _ = write!(
        out,
        "<table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"background:#171717\"><tr><td align=\"center\">\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:600px\"><tr><td style=\"padding:20px 24px;color:#ffffff;font:700 18px/24px {FONT}\">{}</td></tr></table></td></tr></table>\
         <table role=\"presentation\" class=\"page\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"background:#ffffff\"><tr><td align=\"center\">\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"max-width:600px;text-align:left\"><tr><td align=\"left\" style=\"padding:36px 24px 20px\">\
         <h1 class=\"ink\" style=\"margin:0 0 20px;color:#0a0a0a;font:700 28px/34px {FONT};letter-spacing:-0.02em\">{}</h1>",
        escape(frame.club),
        escape(&subject)
    );
    frame.html(&mut out, &text.blocks, values, false);
    out.push_str("</td></tr><tr><td align=\"left\" style=\"padding:0 24px 40px\"><div class=\"line\" style=\"border-top:1px solid #e4e4e7;padding-top:20px\">");
    frame.html(&mut out, &frame.footer.blocks, values, true);
    out.push_str("</div></td></tr></table></td></tr></table></body></html>");
    let foot = frame.text(&frame.footer.blocks, values);
    let words = frame.text(&text.blocks, values);
    // The usual sign for the end of a message, which many mailboxes fold away.
    let plain = if foot.is_empty() { words } else { format!("{words}\n\n-- \n{foot}") };
    Some(Mail { subject, preview, html: out, text: plain })
}

/// The letters one part of a text message can hold when it uses only these.
const SMALL: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞÆæßÉ !\"#¤%&'()*+,-./0123456789:;<=>?¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§¿abcdefghijklmnopqrstuvwxyzäöñüà";
const DOUBLE: &str = "^{}\\[~]|€";

/// How many parts a text message is sent and paid in.
pub fn segments(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let small = text.chars().try_fold(0, |n, c| {
        if SMALL.contains(c) {
            Some(n + 1)
        } else if DOUBLE.contains(c) {
            Some(n + 2)
        } else {
            None
        }
    });
    let (length, one, many) = match small {
        Some(n) => (n, 160, 153),
        None => (text.encode_utf16().count(), 70, 67),
    };
    if length <= one { 1 } else { length.div_ceil(many) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(blocks: Vec<Block>) -> MessageText {
        MessageText { subject: "About {{club}}".into(), preview: String::new(), blocks, sms: String::new() }
    }
    fn say(t: &str) -> Block {
        Block::Text { text: t.into() }
    }
    fn made(t: &MessageText, values: &Values, news: bool) -> Mail {
        let footer = text(vec![say("From {{club}}."), Block::Button { text: "Stop news".into(), link: "stop".into() }]);
        let links = HashMap::from([("stop".to_string(), "https://example.com/stop#x".to_string()), ("pay".into(), "https://example.com/pay?a=1&b=2".into())]);
        mail(
            t,
            values,
            &Frame { club: "Tidewater", postal: Some("1 Pier Road\nNew York"), phone: None, footer: &footer, links: &links, news, language: "en", dark: None },
        )
        .unwrap()
    }
    fn values() -> Values {
        Values::from([("club", "Tidewater".into()), ("first_name", "Ada <script>alert(1)</script> & \"Co\"".into()), ("class", " ".into())])
    }

    #[test]
    fn values_and_words_are_escaped() {
        let t = text(vec![
            say("Hello {{first_name}} <b>and</b> **you **"),
            Block::Details { rows: vec![Row { label: "<i>".into(), value: "{{first_name}}".into() }] },
        ]);
        let m = made(&t, &values(), false);
        assert!(!m.html.contains("<script") && !m.html.contains("<b>") && !m.html.contains("<i>"));
        assert!(m.html.contains("Ada &lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;Co&quot;"));
        assert!(m.text.contains("Ada <script>"), "plain text is plain");
    }

    #[test]
    fn a_line_with_nothing_to_fill_in_is_left_out() {
        let t = text(vec![say("Seen.\n\nYour class is {{class}}."), Block::Details { rows: vec![Row { label: "Class".into(), value: "{{class}}".into() }] }]);
        let m = made(&t, &values(), false);
        assert!(m.html.contains("Seen.") && !m.html.contains("Your class") && !m.html.contains(">Class<"));
        assert_eq!(m.text, "Seen.\n\n-- \nFrom Tidewater.");
        let mut t = t;
        t.subject = "{{class}}".into();
        let links = HashMap::new();
        assert_eq!(
            mail(&t, &values(), &Frame { club: "", postal: None, phone: None, footer: &t, links: &links, news: false, language: "en", dark: None }),
            None
        );
    }

    #[test]
    fn only_news_can_be_stopped_and_a_button_needs_its_page() {
        let t = text(vec![Block::Button { text: "Pay".into(), link: "pay".into() }, Block::Button { text: "Book".into(), link: "book".into() }]);
        let m = made(&t, &values(), false);
        assert!(m.html.contains("https://example.com/pay?a=1&amp;b=2") && !m.html.contains("Book") && !m.html.contains("/stop"));
        let m = made(&t, &values(), true);
        assert!(m.html.contains("/stop#x") && m.text.contains("Stop news:\nhttps://example.com/stop#x"));
    }

    #[test]
    fn what_keeps_a_text_from_being_published() {
        let wrong = |t: &MessageText, needs: &[&str]| wrongs(t, About::Booking, needs).into_iter().map(|w| w.field).collect::<Vec<_>>();
        assert_eq!(wrong(&text(vec![say("{{class}}")]), &["class"]), Vec::<String>::new());
        assert_eq!(wrong(&text(vec![say("{{shoe_size}}")]), &[]), ["blocks.0"]);
        assert_eq!(wrong(&text(vec![say("{{class")]), &[]), ["blocks.0"]);
        assert_eq!(wrong(&text(vec![say("See https://example.com")]), &[]), ["blocks.0"]);
        assert_eq!(wrong(&text(vec![Block::Button { text: "Go".into(), link: "javascript:alert(1)".into() }]), &[]), ["blocks.0"]);
        assert_eq!(wrong(&text(vec![say("Hello")]), &["class", "link:book"]), ["blocks", "blocks"]);
    }

    #[test]
    fn a_text_message_is_counted_in_parts() {
        for (text, parts) in [
            ("".to_string(), 0),
            ("a".repeat(160), 1),
            ("a".repeat(161), 2),
            ("€".repeat(80), 1),
            ("€".repeat(81), 2),
            ("ш".repeat(70), 1),
            ("ш".repeat(71), 2),
            ("a".repeat(307), 3),
        ] {
            assert_eq!(segments(&text), parts, "{} letters", text.chars().count());
        }
    }
}
