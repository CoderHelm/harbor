//! A document as a PDF, made here in Rust. The words are the ones that were signed, in a font
//! that travels with the program, so a name in Latin, Greek or Cyrillic letters is always readable.

use anyhow::Context;
use chrono::{DateTime, Datelike, Timelike, Utc};
use krilla::Document;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point};
use krilla::metadata::{DateTime as PdfTime, Metadata};
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, LineCap, Stroke};
use krilla::text::{Font, TextDirection};
use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, MetadataProvider};

const REGULAR: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../fonts/NotoSans-Bold.ttf");
/// A4 is 595 by 842 and US Letter 612 by 792. This fits on both.
const PAGE: (f32, f32) = (595.0, 792.0);
const SIDE: f32 = 64.0;
const TOP: f32 = 64.0;
const BOTTOM: f32 = 72.0;

/// One stroke of a drawn signature: points from 0 to 1 across and down.
pub type Line = Vec<(f32, f32)>;

pub struct Paper<'a> {
    pub title: &'a str,
    pub club: &'a str,
    /// Paragraphs with an empty line between. `# ` starts a heading and `- ` a list line.
    pub body: &'a str,
    pub answers: Vec<(String, String)>,
    /// Facts about the signing, or none for a letter.
    pub signing: Vec<(String, String)>,
    pub signature: Option<(&'a str, Option<&'a [Line]>)>,
    pub made_at: DateTime<Utc>,
    pub foot: &'a str,
}

struct Letters<'a> {
    font: Font,
    face: FontRef<'a>,
}

impl Letters<'_> {
    fn load(bytes: &'static [u8]) -> anyhow::Result<Self> {
        Ok(Self { font: Font::new(bytes.into(), 0).context("a font cannot be read")?, face: FontRef::new(bytes).map_err(|e| anyhow::anyhow!("{e}"))? })
    }
    fn width(&self, text: &str, size: f32) -> f32 {
        let (map, sizes) = (self.face.charmap(), self.face.glyph_metrics(Size::new(size), LocationRef::default()));
        text.chars().map(|c| map.map(c).and_then(|g| sizes.advance_width(g)).unwrap_or(size)).sum()
    }
    /// Lines no wider than this. A word that is too long on its own is cut.
    fn wrap(&self, text: &str, size: f32, wide: f32) -> Vec<String> {
        let mut out = vec![String::new()];
        for word in text.split_whitespace() {
            let line = out.last().cloned().unwrap_or_default();
            let longer = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if self.width(&longer, size) <= wide {
                out.pop();
                out.push(longer);
                continue;
            }
            if line.is_empty() {
                out.pop();
            }
            let mut part = String::new();
            for c in word.chars() {
                part.push(c);
                if self.width(&part, size) > wide {
                    part.pop();
                    out.push(std::mem::replace(&mut part, c.to_string()));
                }
            }
            out.push(part);
        }
        out
    }
}

enum Mark {
    Text { bold: bool, size: f32, x: f32, y: f32, text: String, quiet: bool },
    Rule { y: f32 },
    Drawing { y: f32, lines: Vec<Line> },
}

/// Lays everything out first, so that each page can say how many there are.
struct Sheet<'a> {
    regular: Letters<'a>,
    bold: Letters<'a>,
    pages: Vec<Vec<Mark>>,
    y: f32,
}

impl Sheet<'_> {
    /// Makes sure this much fits, or turns the page.
    fn room(&mut self, high: f32) {
        if self.y + high > PAGE.1 - BOTTOM {
            self.pages.push(Vec::new());
            self.y = TOP;
        }
    }
    fn put(&mut self, mark: Mark) {
        if let Some(page) = self.pages.last_mut() {
            page.push(mark);
        }
    }
    fn text(&mut self, text: &str, size: f32, bold: bool, quiet: bool, indent: f32) {
        let letters = if bold { &self.bold } else { &self.regular };
        for line in letters.wrap(text, size, PAGE.0 - 2.0 * SIDE - indent) {
            self.room(size * 1.5);
            self.y += size * 1.5;
            self.put(Mark::Text { bold, size, x: SIDE + indent, y: self.y, text: line, quiet });
        }
    }
    fn body(&mut self, body: &str) {
        for part in body.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
            self.y += 7.0;
            if let Some(heading) = part.strip_prefix("# ") {
                // A heading is never the last thing on a page.
                self.room(64.0);
                self.y += 6.0;
                self.text(heading, 12.5, true, false, 0.0);
                continue;
            }
            for line in part.lines() {
                match line.trim().strip_prefix("- ") {
                    Some(item) => {
                        self.room(16.0);
                        self.put(Mark::Text { bold: false, size: 10.5, x: SIDE + 4.0, y: self.y + 15.75, text: "\u{2022}".into(), quiet: false });
                        self.text(item, 10.5, false, false, 16.0);
                    }
                    None => self.text(line, 10.5, false, false, 0.0),
                }
            }
        }
    }
    fn pairs(&mut self, pairs: &[(String, String)]) {
        for (name, value) in pairs {
            self.room(17.0);
            let start = self.y;
            let page = self.pages.len();
            self.text(value, 9.5, false, false, 150.0);
            let (page, y) = if self.pages.len() == page { (page - 1, start + 14.25) } else { (self.pages.len() - 1, TOP + 14.25) };
            self.pages[page].push(Mark::Text { bold: false, size: 9.5, x: SIDE, y, text: name.clone(), quiet: true });
            self.y += 3.0;
        }
    }
    fn heading(&mut self, text: &str) {
        self.room(90.0);
        self.y += 22.0;
        self.put(Mark::Rule { y: self.y });
        self.y += 4.0;
        self.text(text, 12.5, true, false, 0.0);
        self.y += 6.0;
    }
}

fn ink(quiet: bool) -> Fill {
    let color = if quiet { rgb::Color::new(71, 91, 95) } else { rgb::Color::new(18, 38, 42) };
    Fill { paint: color.into(), opacity: NormalizedF32::ONE, rule: Default::default() }
}

pub fn write(paper: &Paper) -> anyhow::Result<Vec<u8>> {
    let mut sheet = Sheet { regular: Letters::load(REGULAR)?, bold: Letters::load(BOLD)?, pages: vec![Vec::new()], y: TOP - 16.0 };
    sheet.text(paper.club, 9.5, false, true, 0.0);
    sheet.y += 4.0;
    sheet.text(paper.title, 19.0, true, false, 0.0);
    sheet.y += 6.0;
    sheet.body(paper.body);
    if !paper.answers.is_empty() {
        sheet.heading("Answers");
        for (question, answer) in &paper.answers {
            sheet.room(34.0);
            sheet.text(question, 9.5, false, true, 0.0);
            sheet.text(answer, 10.5, false, false, 0.0);
            sheet.y += 5.0;
        }
    }
    if let Some((name, drawn)) = paper.signature {
        sheet.heading("Signature");
        if let Some(lines) = drawn {
            sheet.room(86.0);
            sheet.put(Mark::Drawing { y: sheet.y, lines: lines.to_vec() });
            sheet.y += 80.0;
        }
        sheet.text(name, 15.0, true, false, 0.0);
        sheet.y += 6.0;
    }
    sheet.pairs(&paper.signing);

    let mut document = Document::new();
    let at = paper.made_at;
    let time =
        PdfTime::new(at.year() as u16).month(at.month() as u8).day(at.day() as u8).hour(at.hour() as u8).minute(at.minute() as u8).second(at.second() as u8);
    document.set_metadata(Metadata::new().title(paper.title.into()).creator("Harbor".into()).creation_date(time));
    let count = sheet.pages.len();
    for (n, marks) in sheet.pages.iter().enumerate() {
        let mut page = document.start_page_with(PageSettings::from_wh(PAGE.0, PAGE.1).context("a page size")?);
        let mut on = page.surface();
        let mut say = |text: &str, x: f32, y: f32, size: f32, bold: bool, quiet: bool, right: bool| {
            let letters = if bold { &sheet.bold } else { &sheet.regular };
            let x = if right { x - letters.width(text, size) } else { x };
            on.set_stroke(None);
            on.set_fill(Some(ink(quiet)));
            on.draw_text(Point::from_xy(x, y), letters.font.clone(), size, text, false, TextDirection::Auto);
        };
        for mark in marks {
            if let Mark::Text { bold, size, x, y, text, quiet } = mark {
                say(text, *x, *y, *size, *bold, *quiet, false);
            }
        }
        say(paper.foot, SIDE, PAGE.1 - 36.0, 7.5, false, true, false);
        say(&format!("Page {} of {count}", n + 1), PAGE.0 - SIDE, PAGE.1 - 36.0, 7.5, false, true, true);
        for mark in marks {
            let (y, lines, thick) = match mark {
                Mark::Rule { y } => (*y, vec![vec![(0.0, 0.0), (1.0, 0.0)]], 0.6),
                Mark::Drawing { y, lines } => (*y, lines.clone(), 1.6),
                Mark::Text { .. } => continue,
            };
            let (wide, high) = if thick < 1.0 { (PAGE.0 - 2.0 * SIDE, 0.0) } else { (220.0, 74.0) };
            for line in &lines {
                let mut path = PathBuilder::new();
                for (k, (px, py)) in line.iter().enumerate() {
                    let (x, y) = (SIDE + px.clamp(0.0, 1.0) * wide, y + py.clamp(0.0, 1.0) * high);
                    if k == 0 { path.move_to(x, y) } else { path.line_to(x, y) }
                }
                if let Some(path) = path.finish() {
                    on.set_fill(None);
                    on.set_stroke(Some(Stroke { paint: rgb::Color::new(18, 38, 42).into(), width: thick, line_cap: LineCap::Round, ..Default::default() }));
                    on.draw_path(&path);
                }
            }
        }
        on.finish();
        page.finish();
    }
    document.finish().map_err(|e| anyhow::anyhow!("a PDF could not be written: {e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_paper_takes_the_pages_it_needs() {
        let body = format!("# One\n\n{}\n\n- first\n- second\n\n{}", "Swimming is done at your own risk. ".repeat(200), "x".repeat(400));
        let line = vec![(0.0, 0.5), (0.5, 0.1), (1.0, 0.9)];
        let paper = Paper {
            title: "Waiver",
            club: "Tidewater Harbour",
            body: &body,
            answers: vec![("Can they swim?".into(), "Yes".into())],
            signing: vec![("Signed for".into(), "Łukasz Şahin Γιώργος Иван".into())],
            signature: Some(("Zoë Şahin", Some(&[line]))),
            made_at: Utc::now(),
            foot: "Fingerprint",
        };
        let bytes = write(&paper).unwrap();
        assert!(bytes.starts_with(b"%PDF") && bytes.len() < 200_000, "{}", bytes.len());
        if let Ok(path) = std::env::var("HARBOR_SHOW_PDF") {
            std::fs::write(path, bytes).unwrap();
        }
        let l = Letters::load(REGULAR).unwrap();
        let lines = l.wrap(&"word ".repeat(100), 10.0, 200.0);
        assert!(lines.len() > 5 && lines.iter().all(|t| l.width(t, 10.0) <= 200.0));
        assert!(["Ł", "ş", "Γ", "И"].iter().all(|c| l.face.charmap().map(c.chars().next().unwrap()).is_some()));
    }
}
