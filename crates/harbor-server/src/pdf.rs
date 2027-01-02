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
    /// Paragraphs with an empty line between. `# ` starts a heading, `- ` a list line, and two stars around words make them bold.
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
    /// The letters this font does not have.
    fn lacks(&self, text: &str) -> Vec<char> {
        let map = self.face.charmap();
        text.chars().filter(|c| map.map(*c).is_none()).collect()
    }
    fn width(&self, text: &str, size: f32) -> f32 {
        let (map, sizes) = (self.face.charmap(), self.face.glyph_metrics(Size::new(size), LocationRef::default()));
        text.chars().map(|c| map.map(c).and_then(|g| sizes.advance_width(g)).unwrap_or(size)).sum()
    }
}

/// The parts of a line, and which of them are bold: `**so**`. Stars without a partner are read as they stand.
/// The page people sign on reads a text in the same way.
pub fn parts(line: &str) -> Vec<(bool, &str)> {
    let (paired, rest) = match line.match_indices("**").last() {
        Some((at, _)) if line.matches("**").count() % 2 == 1 => line.split_at(at),
        _ => (line, ""),
    };
    paired.split("**").enumerate().map(|(n, t)| (n % 2 == 1, t)).chain([(false, rest)]).filter(|(_, t)| !t.is_empty()).collect()
}

/// A line as it is drawn: pieces that are bold or not.
type Pieces = Vec<(bool, String)>;

fn add(line: &mut Pieces, bold: bool, c: char) {
    match line.last_mut() {
        Some((b, text)) if *b == bold => text.push(c),
        _ => line.push((bold, c.into())),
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
    fn new() -> anyhow::Result<Self> {
        Ok(Self { regular: Letters::load(REGULAR)?, bold: Letters::load(BOLD)?, pages: vec![Vec::new()], y: TOP - 16.0 })
    }
    /// How many letters would be drawn as an empty box.
    fn lacking(&self, foot: &str) -> usize {
        let marks = self.pages.iter().flatten().filter_map(|m| match m {
            Mark::Text { bold, text, .. } => Some(if *bold { self.bold.lacks(text) } else { self.regular.lacks(text) }),
            _ => None,
        });
        marks.map(|l| l.len()).sum::<usize>() + self.regular.lacks(foot).len()
    }
    fn rule(&mut self) {
        self.room(30.0);
        self.y += 5.0;
        self.put(Mark::Rule { y: self.y });
        self.y += 2.0;
    }
    /// What it is at the left, and its sum at the right of the first line.
    fn sums(&mut self, all: &[Sum]) {
        for s in all {
            let size = 10.5;
            let wide = self.width(&[(s.strong, s.sum.clone())], size);
            let most = PAGE.0 - 2.0 * SIDE - wide - 24.0;
            let what = self.wrap(&[(s.strong, &s.what)], size, most).into_iter().map(|l| (l, size, false));
            let small = self.wrap(&[(false, &s.small)], 9.0, most).into_iter().filter(|l| !l.is_empty()).map(|l| (l, 9.0, true));
            let lines: Vec<(Pieces, f32, bool)> = what.chain(small).collect();
            // Two lines at least stay together, so no sum stands alone at the end of a page.
            self.room(lines.iter().take(2).map(|l| l.1 * 1.5).sum::<f32>() + 4.0);
            for (n, (line, size, quiet)) in lines.into_iter().enumerate() {
                self.room(size * 1.5);
                self.y += size * 1.5;
                let y = self.y;
                let text: String = line.into_iter().map(|p| p.1).collect();
                self.put(Mark::Text { bold: s.strong && !quiet, size, x: SIDE, y, text, quiet });
                if n == 0 {
                    self.put(Mark::Text { bold: s.strong, size, x: PAGE.0 - SIDE - wide, y, text: s.sum.clone(), quiet: false });
                }
            }
            self.y += 5.0;
        }
    }
    fn width(&self, line: &[(bool, String)], size: f32) -> f32 {
        line.iter().map(|(bold, text)| if *bold { self.bold.width(text, size) } else { self.regular.width(text, size) }).sum()
    }
    /// Lines no wider than this. A word that is too long on its own is cut.
    fn wrap(&self, text: &[(bool, &str)], size: f32, wide: f32) -> Vec<Pieces> {
        let mut words: Vec<Pieces> = vec![Pieces::new()];
        for (bold, c) in text.iter().flat_map(|(bold, t)| t.chars().map(|c| (*bold, c))) {
            if c.is_whitespace() {
                words.push(Pieces::new());
            } else if let Some(word) = words.last_mut() {
                add(word, bold, c);
            }
        }
        let mut out = vec![Pieces::new()];
        for word in words.into_iter().filter(|w| !w.is_empty()) {
            let line = out.last().cloned().unwrap_or_default();
            let mut longer = line.clone();
            if let (Some((before, _)), Some((after, _))) = (line.last(), word.first()) {
                add(&mut longer, *before && *after, ' ');
            }
            word.iter().for_each(|(bold, t)| t.chars().for_each(|c| add(&mut longer, *bold, c)));
            if self.width(&longer, size) <= wide {
                out.pop();
                out.push(longer);
                continue;
            }
            if line.is_empty() {
                out.pop();
            }
            let mut part = Pieces::new();
            for (bold, c) in word.iter().flat_map(|(bold, t)| t.chars().map(|c| (*bold, c))) {
                let before = part.clone();
                add(&mut part, bold, c);
                if self.width(&part, size) > wide {
                    out.push(before);
                    part = vec![(bold, c.into())];
                }
            }
            out.push(part);
        }
        out
    }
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
        self.pieces(&[(bold, text)], size, quiet, indent);
    }
    fn pieces(&mut self, text: &[(bool, &str)], size: f32, quiet: bool, indent: f32) {
        for line in self.wrap(text, size, PAGE.0 - 2.0 * SIDE - indent) {
            self.room(size * 1.5);
            self.y += size * 1.5;
            let mut x = SIDE + indent;
            for piece in line {
                let wide = self.width(std::slice::from_ref(&piece), size);
                self.put(Mark::Text { bold: piece.0, size, x, y: self.y, text: piece.1, quiet });
                x += wide;
            }
        }
    }
    fn body(&mut self, body: &str) {
        for part in body.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
            self.y += 7.0;
            if let Some(heading) = part.strip_prefix("# ") {
                // A heading is never the last thing on a page.
                self.room(64.0);
                self.y += 6.0;
                let heading: Vec<_> = parts(heading).into_iter().map(|(_, t)| (true, t)).collect();
                self.pieces(&heading, 12.5, false, 0.0);
                continue;
            }
            for line in part.lines() {
                match line.trim().strip_prefix("- ") {
                    Some(item) => {
                        self.room(16.0);
                        self.put(Mark::Text { bold: false, size: 10.5, x: SIDE + 4.0, y: self.y + 15.75, text: "\u{2022}".into(), quiet: false });
                        self.pieces(&parts(item), 10.5, false, 16.0);
                    }
                    None => self.pieces(&parts(line.trim()), 10.5, false, 0.0),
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
    let mut sheet = Sheet::new()?;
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
    finish(&sheet, paper.title, paper.foot, paper.made_at)
}

/// One line of a bill with its sum at the right.
pub struct Sum {
    pub what: String,
    /// What is said small below it. Empty for nothing.
    pub small: String,
    pub sum: String,
    pub strong: bool,
}

/// A bill, or what was paid on it.
pub struct BillPaper<'a> {
    pub title: &'a str,
    pub number: &'a str,
    /// The name first, then its address and numbers.
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub facts: Vec<(String, String)>,
    pub lines: Vec<Sum>,
    pub sums: Vec<Sum>,
    /// What was paid and taken off, under a heading that says which.
    pub put: (&'a str, Vec<Sum>),
    /// What stands after everything.
    pub stands: Vec<Sum>,
    pub note: &'a str,
    pub made_at: DateTime<Utc>,
    pub foot: &'a str,
}

pub fn write_bill(bill: &BillPaper) -> anyhow::Result<Vec<u8>> {
    let mut sheet = Sheet::new()?;
    sheet.text(bill.title, 19.0, true, false, 0.0);
    sheet.text(bill.number, 10.5, false, true, 0.0);
    sheet.y += 10.0;
    for (name, lines) in [("From", &bill.from), ("To", &bill.to)] {
        sheet.text(name, 9.5, false, true, 0.0);
        for (n, line) in lines.iter().flat_map(|l| l.lines()).map(str::trim).filter(|l| !l.is_empty()).enumerate() {
            sheet.text(line, 10.5, n == 0, false, 0.0);
        }
        sheet.y += 8.0;
    }
    sheet.pairs(&bill.facts);
    sheet.heading("What it is for");
    sheet.sums(&bill.lines);
    sheet.rule();
    sheet.sums(&bill.sums);
    if !bill.put.1.is_empty() {
        sheet.heading(bill.put.0);
        sheet.sums(&bill.put.1);
    }
    if !bill.stands.is_empty() {
        sheet.rule();
        sheet.sums(&bill.stands);
    }
    if !bill.note.trim().is_empty() {
        sheet.y += 14.0;
        for line in bill.note.lines() {
            sheet.text(line.trim(), 9.5, false, true, 0.0);
        }
    }
    finish(&sheet, &format!("{} {}", bill.title, bill.number), bill.foot, bill.made_at)
}

fn finish(sheet: &Sheet, title: &str, foot: &str, at: DateTime<Utc>) -> anyhow::Result<Vec<u8>> {
    let lacking = sheet.lacking(foot);
    if lacking > 0 {
        tracing::warn!(letters = lacking, "a paper has letters that its font does not have");
    }
    let mut document = Document::new();
    let time =
        PdfTime::new(at.year() as u16).month(at.month() as u8).day(at.day() as u8).hour(at.hour() as u8).minute(at.minute() as u8).second(at.second() as u8);
    document.set_metadata(Metadata::new().title(title.into()).creator("Harbor".into()).creation_date(time));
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
        say(foot, SIDE, PAGE.1 - 36.0, 7.5, false, true, false);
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
        let body = format!("# One\n\n{}\n\n- first **and bold**\n- second\n\n{}", "Swimming is done at your own risk. ".repeat(200), "x".repeat(400));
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
        assert!(["Ł", "ş", "Γ", "И"].iter().all(|c| l.face.charmap().map(c.chars().next().unwrap()).is_some()));
    }

    /// Every alphabet that is written with these letters, in both weights, and the sign of every currency.
    /// A name in any other one is drawn as boxes, so an alphabet that is added to the font goes from the second list to the first.
    #[test]
    fn the_font_has_the_letters_of_the_names_it_is_given() {
        let has = [
            "Zoë Müller-Lüdenscheidt, François Nuñez, Søren Ångström, Þóra Æsisdóttir",
            "Łukasz Żółć, Świętosława Gąsienica, Jiří Dvořák, Ľubomír Ďurica, Ágnes Hőgyész, Đorđe Šćepanović",
            "Şahin Çağrı İpek Iğdır, Ģirts Ķēniņš, Jūratė Žąsytė, Ștefan Țîrlea",
            "Nguyễn Thị Hằng, Đặng Ơn Ước",
            "Γιώργος Παπαδόπουλος, Άννα Ξένου, Ευτυχία Ϊσαάκ",
            "Иван Щёголев, Олексій Ґалаґан Їжак Єва, Љубица Њежић Ђурђевић, Ўладзімір",
            "$€£¥₹₺₽₴₩₪₫₱₦₡ zł Kč kr",
            "“quoted”, it’s 5 – 6 — 7 … 8\u{a0}000\u{202f}1 −2 № 3",
        ];
        for bytes in [REGULAR, BOLD] {
            let l = Letters::load(bytes).unwrap();
            for text in has {
                assert_eq!(l.lacks(text), Vec::<char>::new(), "{text}");
            }
            for text in ["אברהם", "محمد", "王小明", "さくら", "김민준", "สมชาย", "आरव", "Արամ", "გიორგი"] {
                assert_eq!(l.lacks(text).len(), text.chars().count(), "{text}");
            }
        }
    }

    #[test]
    fn a_bill_of_many_lines_keeps_each_sum_with_what_it_is_for() {
        let sum = |n: usize| Sum {
            what: format!("Swim lesson {n} {}", "in the large pool ".repeat(n % 9)),
            small: "For Kai".into(),
            sum: format!("${n}.00"),
            strong: false,
        };
        let mut sheet = Sheet::new().unwrap();
        sheet.sums(&(0..120).map(sum).collect::<Vec<_>>());
        assert!(sheet.pages.len() > 2);
        let marks: Vec<(usize, f32, &str)> = sheet
            .pages
            .iter()
            .enumerate()
            .flat_map(|(p, m)| m.iter().map(move |m| (p, m)))
            .filter_map(|(p, m)| match m {
                Mark::Text { y, text, .. } => Some((p, *y, text.as_str())),
                _ => None,
            })
            .collect();
        for n in 0..120 {
            let (what, sum) = (format!("Swim lesson {n} "), format!("${n}.00"));
            let at = |is: &dyn Fn(&str) -> bool| marks.iter().find(|m| is(m.2)).map(|m| (m.0, m.1)).unwrap();
            assert_eq!(at(&|t| format!("{t} ").starts_with(&what)), at(&|t| t == sum), "{n}");
        }
        assert!(marks.iter().all(|m| m.1 <= PAGE.1 - BOTTOM));
    }

    #[test]
    fn words_between_two_stars_are_bold_and_nothing_else_is_lost() {
        assert_eq!(parts("I know **the risk** of it"), [(false, "I know "), (true, "the risk"), (false, " of it")]);
        assert_eq!(parts("2 ** 3 and **so**"), [(false, "2 "), (true, " 3 and "), (false, "so"), (false, "**")]);
        assert_eq!(parts("**All of it**"), [(true, "All of it")]);
        assert_eq!(parts("5 * 3"), [(false, "5 * 3")]);

        let sheet = Sheet::new().unwrap();
        let text = "Nobody dives **at the shallow end** or runs**.** ".repeat(20);
        let lines = sheet.wrap(&parts(&text), 10.0, 200.0);
        assert!(lines.len() > 5 && lines.iter().all(|l| sheet.width(l, 10.0) <= 200.0));
        let said: Vec<String> = lines.iter().map(|l| l.iter().map(|(_, t)| t.as_str()).collect()).collect();
        assert_eq!(said.join(" "), text.replace("**", "").trim());
        assert!(lines.iter().flatten().any(|(bold, t)| *bold && t.contains("at the shallow")));
    }
}
