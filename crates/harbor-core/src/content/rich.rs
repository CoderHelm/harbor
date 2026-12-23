//! Text with headings, lists and images, as a short list of blocks. HTML is only ever written
//! from blocks, with every character escaped, and never read.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// A run of letters that look the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ContentSpan)]
pub struct Span {
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// Where it leads: https, mailto, tel, or a page of the same site such as /join.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

pub type Text = Vec<Span>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schema(as = ContentBlock)]
pub enum Block {
    Text {
        text: Text,
    },
    Heading {
        text: Text,
    },
    Subheading {
        text: Text,
    },
    Quote {
        text: Text,
    },
    List {
        items: Vec<Text>,
    },
    Numbers {
        items: Vec<Text>,
    },
    Image {
        image: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caption: Option<String>,
    },
    Line,
}

const BLOCKS: usize = 400;
const LETTERS: usize = 100_000;

fn safe(link: &str) -> bool {
    let lower = link.to_ascii_lowercase();
    let plain = !link.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\');
    // A lone slash is a page here. Two would be another site.
    let own = link.starts_with('/') && !link.starts_with("//");
    plain && link.len() <= 2_000 && (own || ["https://", "http://", "mailto:", "tel:"].iter().any(|s| lower.starts_with(s) && link.len() > s.len()))
}

fn neat(text: Text) -> Result<Text, String> {
    let mut out: Text = Vec::new();
    for mut s in text {
        s.text.retain(|c| c == '\n' || !c.is_control());
        s.link = s.link.map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
        if let Some(bad) = s.link.as_deref().filter(|l| !safe(l)) {
            return Err(format!("{bad} is not a link Harbor will write. Start it with https:// or with / for a page of your own."));
        }
        if s.text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.bold == s.bold && last.italic == s.italic && last.link == s.link => last.text.push_str(&s.text),
            _ => out.push(s),
        }
    }
    Ok(out)
}

/// Joins runs that look the same, drops what is empty and refuses links that are not safe.
pub(super) fn tidy(blocks: Vec<Block>) -> Result<Vec<Block>, String> {
    if blocks.len() > BLOCKS {
        return Err(format!("This has more than {BLOCKS} paragraphs."));
    }
    let mut out = Vec::with_capacity(blocks.len());
    let mut letters = 0;
    let empty = |t: &Text| t.iter().all(|s| s.text.trim().is_empty());
    let mut count = |t: &Text| letters += t.iter().map(|s| s.text.len()).sum::<usize>();
    for b in blocks {
        let block = match b {
            Block::Text { text } => Block::Text { text: neat(text)? },
            Block::Heading { text } => Block::Heading { text: neat(text)? },
            Block::Subheading { text } => Block::Subheading { text: neat(text)? },
            Block::Quote { text } => Block::Quote { text: neat(text)? },
            Block::List { items } => Block::List { items: items.into_iter().map(neat).collect::<Result<Vec<_>, _>>()? },
            Block::Numbers { items } => Block::Numbers { items: items.into_iter().map(neat).collect::<Result<Vec<_>, _>>()? },
            Block::Image { image, caption } => Block::Image { image, caption: caption.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) },
            Block::Line => Block::Line,
        };
        let keep = match &block {
            Block::Text { text } | Block::Heading { text } | Block::Subheading { text } | Block::Quote { text } => {
                count(text);
                !empty(text)
            }
            Block::List { items } | Block::Numbers { items } => {
                items.iter().for_each(&mut count);
                items.iter().any(|i| !empty(i))
            }
            Block::Image { .. } | Block::Line => true,
        };
        if keep {
            out.push(match block {
                Block::List { items } => Block::List { items: items.into_iter().filter(|i| !empty(i)).collect() },
                Block::Numbers { items } => Block::Numbers { items: items.into_iter().filter(|i| !empty(i)).collect() },
                other => other,
            });
        }
    }
    if letters > LETTERS {
        return Err("This text is too long to keep in one record.".into());
    }
    Ok(out)
}

fn read(value: &Value) -> Vec<Block> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

/// The words alone, one paragraph to a line.
pub fn plain(value: &Value) -> String {
    let words = |t: &Text| t.iter().map(|s| s.text.as_str()).collect::<String>();
    let mut out: Vec<String> = Vec::new();
    for b in read(value) {
        match b {
            Block::Text { text } | Block::Heading { text } | Block::Subheading { text } | Block::Quote { text } => out.push(words(&text)),
            Block::List { items } | Block::Numbers { items } => out.extend(items.iter().map(words)),
            Block::Image { caption, .. } => out.push(caption.map_or("(image)".into(), |c| format!("(image) {c}"))),
            Block::Line => {}
        }
    }
    out.join("\n")
}

pub(super) fn pictures(value: &Value) -> Vec<Uuid> {
    read(value)
        .into_iter()
        .filter_map(|b| match b {
            Block::Image { image, .. } => Some(image),
            _ => None,
        })
        .collect()
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The blocks as HTML for a website. `image` gives the address and the description of an image.
pub fn html(value: &Value, image: &dyn Fn(Uuid) -> Option<(String, String)>) -> String {
    let spans = |t: &Text| {
        t.iter()
            .map(|s| {
                let mut h = escape(&s.text).replace('\n', "<br>");
                if s.italic {
                    h = format!("<em>{h}</em>");
                }
                if s.bold {
                    h = format!("<strong>{h}</strong>");
                }
                // Looked at again here, so that nothing stored in another way gets through.
                match s.link.as_deref().filter(|l| safe(l)) {
                    Some(l) => format!("<a href=\"{}\">{h}</a>", escape(l)),
                    None => h,
                }
            })
            .collect::<String>()
    };
    let rows = |items: &[Text]| items.iter().map(|i| format!("<li>{}</li>", spans(i))).collect::<String>();
    read(value)
        .iter()
        .map(|b| match b {
            Block::Text { text } => format!("<p>{}</p>", spans(text)),
            Block::Heading { text } => format!("<h2>{}</h2>", spans(text)),
            Block::Subheading { text } => format!("<h3>{}</h3>", spans(text)),
            Block::Quote { text } => format!("<blockquote><p>{}</p></blockquote>", spans(text)),
            Block::List { items } => format!("<ul>{}</ul>", rows(items)),
            Block::Numbers { items } => format!("<ol>{}</ol>", rows(items)),
            Block::Line => "<hr>".into(),
            Block::Image { image: id, caption } => match image(*id) {
                Some((src, alt)) => {
                    let caption = caption.as_deref().map(|c| format!("<figcaption>{}</figcaption>", escape(c))).unwrap_or_default();
                    format!("<figure><img src=\"{}\" alt=\"{}\">{caption}</figure>", escape(&src), escape(&alt))
                }
                None => String::new(),
            },
        })
        .collect()
}
