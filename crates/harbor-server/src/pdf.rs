//! A document as a PDF, made here in Rust. The words are the ones that were signed, in a font
//! that travels with the program, so a name in any of these alphabets is always readable: Latin, Greek, Cyrillic, Hebrew,
//! Arabic, Armenian, Georgian, Thai and Devanagari. Hebrew and Arabic are read from the right, and an amount or a phone
//! number between them from the left. Chinese, Japanese and Korean have their fonts in files beside the program.

use std::cell::OnceCell;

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
use unicode_bidi::{BidiClass, BidiInfo, Level, bidi_class};

use crate::error::{Error, Result};

mod large;
pub use large::Large;

const REGULAR: &[u8] = include_bytes!("../fonts/NotoSans-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../fonts/NotoSans-Bold.ttf");
/// The fonts of the other alphabets, each in both weights. They are only read for a paper that needs one.
const OTHERS: [[&[u8]; 2]; 6] = [
    [include_bytes!("../fonts/NotoSansHebrew-Regular.ttf"), include_bytes!("../fonts/NotoSansHebrew-Bold.ttf")],
    [include_bytes!("../fonts/NotoSansArabic-Regular.ttf"), include_bytes!("../fonts/NotoSansArabic-Bold.ttf")],
    [include_bytes!("../fonts/NotoSansArmenian-Regular.ttf"), include_bytes!("../fonts/NotoSansArmenian-Bold.ttf")],
    [include_bytes!("../fonts/NotoSansGeorgian-Regular.ttf"), include_bytes!("../fonts/NotoSansGeorgian-Bold.ttf")],
    [include_bytes!("../fonts/NotoSansThai-Regular.ttf"), include_bytes!("../fonts/NotoSansThai-Bold.ttf")],
    [include_bytes!("../fonts/NotoSansDevanagari-Regular.ttf"), include_bytes!("../fonts/NotoSansDevanagari-Bold.ttf")],
];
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
    /// Which large font comes first, for a paper that has Chinese, Japanese or Korean letters.
    pub large: Large,
}

struct Letters {
    font: Font,
    face: FontRef<'static>,
    /// What joins and stacks the letters of a font that needs it.
    joins: Option<rustybuzz::Face<'static>>,
}

impl Letters {
    fn load(bytes: &'static [u8], joined: bool) -> anyhow::Result<Self> {
        let joins = if joined { Some(rustybuzz::Face::from_slice(bytes, 0).context("a font cannot be read")?) } else { None };
        let face = FontRef::new(bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Self { font: Font::new(bytes.into(), 0).context("a font cannot be read")?, face, joins })
    }
    fn has(&self, c: char) -> bool {
        self.face.charmap().map(c).is_some()
    }
    fn width(&self, text: &str, size: f32, from_right: bool) -> f32 {
        if let Some(face) = &self.joins {
            let units: i32 = shaped(face, text, from_right).glyph_positions().iter().map(|p| p.x_advance).sum();
            return units as f32 / face.units_per_em() as f32 * size;
        }
        let (map, sizes) = (self.face.charmap(), self.face.glyph_metrics(Size::new(size), LocationRef::default()));
        text.chars().map(|c| map.map(c).and_then(|g| sizes.advance_width(g)).unwrap_or(size)).sum()
    }
    /// The smallest parts of a text that may stand on two lines. A letter keeps its marks and what it is joined with.
    fn smallest<'t>(&self, text: &'t str) -> Vec<&'t str> {
        let mut starts: Vec<usize> = match &self.joins {
            Some(face) => shaped(face, text, false).glyph_infos().iter().map(|g| g.cluster as usize).collect(),
            None => text.char_indices().filter(|(_, c)| !('\u{300}'..='\u{36f}').contains(c)).map(|(at, _)| at).collect(),
        };
        // A vowel that Thai writes before its consonant is not left behind at the end of a line.
        starts.retain(|at| !text[..*at].ends_with(|c| ('\u{e40}'..='\u{e44}').contains(&c)));
        starts.extend([0, text.len()]);
        starts.sort_unstable();
        starts.dedup();
        starts.windows(2).map(|w| &text[w[0]..w[1]]).collect()
    }
}

fn shaped(face: &rustybuzz::Face, text: &str, from_right: bool) -> rustybuzz::GlyphBuffer {
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    buffer.set_direction(if from_right { rustybuzz::Direction::RightToLeft } else { rustybuzz::Direction::LeftToRight });
    rustybuzz::shape(face, &[], buffer)
}

/// Signs that only say in which direction to read. Nothing is drawn for them.
fn only_turns(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{61c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Letters that are drawn in one go: one font, one weight and one direction.
#[derive(Debug, PartialEq)]
struct Run {
    /// None for the usual font, or which one of `OTHERS` and after them of the large ones.
    font: Option<usize>,
    bold: bool,
    from_right: bool,
    text: String,
}

/// Where a phone number, a date or an amount with its currency stands. The general rules turn the groups of one around when
/// they follow Hebrew or Arabic letters, and then it is another number.
fn numbers(text: &str) -> Vec<std::ops::Range<usize>> {
    let digit = |c: char| matches!(c, '0'..='9' | '\u{660}'..='\u{669}' | '\u{6f0}'..='\u{6f9}');
    let sign = |c: char| matches!(c, '+' | '-' | '\u{2212}' | '$' | '€' | '£' | '₪');
    let code = |t: &str| t.len() == 3 && t.bytes().all(|b| b.is_ascii_uppercase());
    let (mut out, mut from): (Vec<std::ops::Range<usize>>, usize) = (Vec::new(), 0);
    while let Some(first) = text[from..].find(digit).map(|at| at + from) {
        let mut start = first;
        while let Some(c) = text[from..start].chars().next_back().filter(|c| sign(*c)) {
            start -= c.len_utf8();
        }
        // The area code of a phone number stands in brackets. Other brackets belong to the words.
        let area = text[first..].trim_start_matches(digit).starts_with(')') && text[..start].ends_with('(');
        start -= usize::from(area);
        // Two numbers with only a space between them may be two things, unless the first says that a phone number starts.
        let phone = area || text[start..first].contains('+');
        let (mut end, mut groups, mut digits) = (first, 1, 0);
        for (at, c) in text[first..].char_indices() {
            if digit(c) {
                if at + first > end {
                    groups += 1;
                }
                digits += 1;
                end = first + at + c.len_utf8();
            } else if !(matches!(c, '-' | '.' | ',' | '/' | ':') || (phone && matches!(c, ' ' | '\u{a0}' | '(' | ')'))) {
                break;
            }
        }
        from = end;
        // A range such as 6-9 is read like the words around it.
        let mut whole = start < first || groups > 2 || digits > 6;
        if let Some(after) = text[end..].strip_prefix([' ', '\u{a0}']) {
            let word = after.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            if code(word) {
                (end, whole) = (text.len() - after.len() + word.len(), true);
            }
        }
        if let Some(before) = text[..start].strip_suffix([' ', '\u{a0}']) {
            let word = before.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
            if code(word) {
                (start, whole) = (before.len() - word.len(), true);
            }
        }
        from = from.max(end);
        if whole && out.last().is_none_or(|l| l.end <= start) {
            out.push(start..end);
        }
    }
    out
}

/// Where words that are read from the right stand between others. What follows such a name in a line, a comma or a number of
/// days, belongs to the line and not to the name.
fn names(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut open = false;
    for (at, c) in text.char_indices() {
        let range = at..at + c.len_utf8();
        match bidi_class(c) {
            BidiClass::R | BidiClass::AL => match out.last_mut().filter(|_| open) {
                Some(l) => l.end = range.end,
                None => {
                    out.push(range);
                    open = true;
                }
            },
            // A mark above or below the letter before.
            BidiClass::NSM => {
                if let Some(l) = out.last_mut().filter(|l| l.end == at) {
                    l.end = range.end;
                }
            }
            BidiClass::L => open = false,
            _ => {}
        }
    }
    out
}

/// Whether a text is read from the right, which its first letter says.
fn from_right(text: &str) -> bool {
    text.chars().any(|c| c >= '\u{590}') && BidiInfo::new(text, None).paragraphs.first().is_some_and(|p| p.level.is_rtl())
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
    Text { run: Run, size: f32, x: f32, y: f32, quiet: bool },
    Rule { y: f32 },
    Drawing { y: f32, lines: Vec<Line> },
}

/// Lays everything out first, so that each page can say how many there are.
struct Sheet {
    regular: Letters,
    bold: Letters,
    others: OnceCell<Vec<[Letters; 2]>>,
    /// The large fonts that were needed. None for one that could not be read, and then there is no paper.
    large: [OnceCell<Option<Letters>>; 4],
    first: Large,
    pages: Vec<Vec<Mark>>,
    y: f32,
    /// Whether a text that is read from the right starts at the right edge.
    turns: bool,
}

impl Sheet {
    fn new(first: Large) -> anyhow::Result<Self> {
        let (regular, bold) = (Letters::load(REGULAR, false)?, Letters::load(BOLD, false)?);
        Ok(Self { regular, bold, others: OnceCell::new(), large: [const { OnceCell::new() }; 4], first, pages: vec![Vec::new()], y: TOP - 16.0, turns: false })
    }
    fn others(&self) -> &[[Letters; 2]] {
        self.others.get_or_init(|| {
            let all: anyhow::Result<Vec<_>> = OTHERS.iter().map(|[r, b]| Ok([Letters::load(r, true)?, Letters::load(b, true)?])).collect();
            all.unwrap_or_else(|e| {
                tracing::error!("the fonts of a paper: {e:#}");
                Vec::new()
            })
        })
    }
    fn large(&self, n: usize) -> Option<&Letters> {
        let one = self.large[n].get_or_init(|| {
            let font = large::ALL[n].read().and_then(|bytes| Letters::load(bytes, true));
            font.inspect_err(|e| tracing::error!("a large font of a paper: {e:#}")).ok()
        });
        one.as_ref()
    }
    /// The large font for a letter: the first one that has it, beginning with the one that the reader writes.
    fn large_for(&self, c: char) -> Option<usize> {
        let first = if large::hangul(c) { Large::Korean } else { self.first };
        let order = std::iter::once(first).chain(large::ALL.into_iter().filter(|l| *l != first));
        order.map(|l| l as usize).find(|n| self.large(*n).is_some_and(|f| f.has(c))).map(|n| OTHERS.len() + n)
    }
    /// The large fonts have one weight, which also stands where the words around it are bold.
    fn letters(&self, font: Option<usize>, bold: bool) -> &Letters {
        match font {
            Some(n) if n >= OTHERS.len() => self.large(n - OTHERS.len()).unwrap_or(&self.regular),
            Some(n) => &self.others()[n][usize::from(bold)],
            None if bold => &self.bold,
            None => &self.regular,
        }
    }
    /// The font for a letter. The one before is kept for a space and for the signs that join letters.
    fn font_for(&self, c: char, before: Option<usize>) -> Option<usize> {
        let stays = c.is_whitespace() || matches!(c, '\u{200c}' | '\u{200d}' | '\u{25cc}');
        if let Some(n) = before.filter(|n| stays && self.letters(Some(*n), false).has(c)) {
            return Some(n);
        }
        if c < '\u{530}' || self.regular.has(c) {
            return None;
        }
        if large::is_large(c) { self.large_for(c) } else { self.others().iter().position(|f| f[0].has(c)) }
    }
    /// A line in the order in which it is drawn, from the left to the right.
    fn runs(&self, line: &[(bool, String)], right: bool) -> Vec<Run> {
        let text: String = line.iter().map(|p| p.1.as_str()).collect();
        // Most papers have none of this.
        if !right && text.chars().all(|c| c < '\u{530}') {
            return line.iter().map(|(bold, text)| Run { font: None, bold: *bold, from_right: false, text: text.clone() }).collect();
        }
        // The large fonts have one weight, so words in them have no number that is bolder than the rest.
        let weight = |bold: bool, t: &str| bold && !t.chars().any(large::is_large);
        let mut weights: Vec<bool> = line.iter().flat_map(|(bold, t)| std::iter::repeat_n(weight(*bold, t), t.len())).collect();
        let mut text = text;
        // Signs that are not drawn keep each number in one piece that is read from the left, and each name in one that is not.
        let (apart, before, after) = if right { (numbers(&text), "\u{2066}\u{202d}", "\u{202c}\u{2069}") } else { (names(&text), "\u{2067}", "\u{2069}") };
        for part in apart.into_iter().rev() {
            for (at, signs) in [(part.end, after), (part.start, before)] {
                text.insert_str(at, signs);
                weights.splice(at..at, std::iter::repeat_n(false, signs.len()));
            }
        }
        let info = BidiInfo::new(&text, Some(if right { Level::rtl() } else { Level::ltr() }));
        let mut out = Vec::new();
        for paragraph in &info.paragraphs {
            let (levels, order) = info.visual_runs(paragraph, paragraph.range.clone());
            for range in order {
                let from_right = levels[range.start].is_rtl();
                let mut parts: Vec<Run> = Vec::new();
                for (at, c) in text[range.clone()].char_indices().filter(|(_, c)| !only_turns(*c)) {
                    let (bold, before) = (weights[range.start + at], parts.last_mut());
                    let font = self.font_for(c, before.as_ref().and_then(|r| r.font));
                    match before {
                        Some(run) if run.font == font && run.bold == bold => run.text.push(c),
                        _ => parts.push(Run { font, bold, from_right, text: c.into() }),
                    }
                }
                if from_right {
                    parts.reverse();
                }
                out.append(&mut parts);
            }
        }
        out
    }
    /// The letters that none of the fonts has.
    fn lacks(&self, text: &str) -> Vec<char> {
        text.chars().filter(|c| !only_turns(*c) && self.font_for(*c, None).is_none() && !self.regular.has(*c)).collect()
    }
    /// How many letters would be drawn as an empty box.
    fn lacking(&self, foot: &str) -> usize {
        let marks = self.pages.iter().flatten().filter_map(|m| match m {
            Mark::Text { run, .. } => Some(self.lacks(&run.text)),
            _ => None,
        });
        marks.map(|l| l.len()).sum::<usize>() + self.lacks(foot).len()
    }
    /// Draws a line from here on.
    fn line(&mut self, line: &[(bool, String)], right: bool, size: f32, mut x: f32, y: f32, quiet: bool) {
        for run in self.runs(line, right) {
            let wide = self.run_width(&run, size);
            self.put(Mark::Text { run, size, x, y, quiet });
            x += wide;
        }
    }
    fn run_width(&self, run: &Run, size: f32) -> f32 {
        self.letters(run.font, run.bold).width(&run.text, size, run.from_right)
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
            let rights = [from_right(&s.what), from_right(&s.small)];
            let what = self.wrap(&[(s.strong, &s.what)], size, most).into_iter().map(|l| (l, size, false));
            let small = self.wrap(&[(false, &s.small)], 9.0, most).into_iter().filter(|l| !l.is_empty()).map(|l| (l, 9.0, true));
            let lines: Vec<(Pieces, f32, bool)> = what.chain(small).collect();
            // Two lines at least stay together, so no sum stands alone at the end of a page.
            self.room(lines.iter().take(2).map(|l| l.1 * 1.5).sum::<f32>() + 4.0);
            for (n, (line, size, quiet)) in lines.into_iter().enumerate() {
                self.room(size * 1.5);
                self.y += size * 1.5;
                let y = self.y;
                self.line(&line, rights[usize::from(quiet)], size, SIDE, y, quiet);
                if n == 0 {
                    self.line(&[(s.strong, s.sum.clone())], false, size, PAGE.0 - SIDE - wide, y, false);
                }
            }
            self.y += 5.0;
        }
    }
    fn width(&self, line: &[(bool, String)], size: f32) -> f32 {
        if line.iter().all(|(_, text)| text.chars().all(|c| c < '\u{530}')) {
            return line.iter().map(|(bold, text)| self.letters(None, *bold).width(text, size, false)).sum();
        }
        let right = line.iter().any(|(_, text)| from_right(text));
        self.runs(line, right).iter().map(|run| self.run_width(run, size)).sum()
    }
    /// Lines no wider than this. A word that is too long on its own is cut.
    fn wrap(&self, text: &[(bool, &str)], size: f32, wide: f32) -> Vec<Pieces> {
        // Each with whether a space stands before it.
        let mut words: Vec<(bool, Pieces)> = vec![(false, Pieces::new())];
        let mut before = None;
        for (bold, c) in text.iter().flat_map(|(bold, t)| t.chars().map(|c| (*bold, c))) {
            if c.is_whitespace() {
                words.push((true, Pieces::new()));
            } else {
                if before.is_some_and(|b: char| !b.is_whitespace() && large::may_part(b, c)) {
                    words.push((false, Pieces::new()));
                }
                if let Some(word) = words.last_mut() {
                    add(&mut word.1, bold, c);
                }
            }
            before = Some(c);
        }
        let mut out = vec![Pieces::new()];
        for (space, word) in words.into_iter().filter(|w| !w.1.is_empty()) {
            let line = out.last().cloned().unwrap_or_default();
            let mut longer = line.clone();
            if let (true, Some((before, _)), Some((after, _))) = (space, line.last(), word.first()) {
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
            for (bold, few) in word.iter().flat_map(|(bold, t)| self.smallest(t).into_iter().map(|few| (*bold, few))) {
                let before = part.clone();
                few.chars().for_each(|c| add(&mut part, bold, c));
                if self.width(&part, size) > wide && !before.is_empty() {
                    out.push(before);
                    part = vec![(bold, few.into())];
                }
            }
            out.push(part);
        }
        out
    }
    /// The smallest parts of a word that may stand on two lines.
    fn smallest<'t>(&self, word: &'t str) -> Vec<&'t str> {
        let (mut out, mut start, mut font) = (Vec::new(), 0, None);
        for (at, c) in word.char_indices() {
            let its = self.font_for(c, font);
            if its != font {
                out.append(&mut self.letters(font, false).smallest(&word[start..at]));
                (start, font) = (at, its);
            }
        }
        out.append(&mut self.letters(font, false).smallest(&word[start..]));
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
        let right = from_right(&text.iter().map(|p| p.1).collect::<String>());
        for line in self.wrap(text, size, PAGE.0 - 2.0 * SIDE - indent) {
            self.room(size * 1.5);
            self.y += size * 1.5;
            let x = if right && self.turns { PAGE.0 - SIDE - indent - self.width(&line, size) } else { SIDE + indent };
            self.line(&line, right, size, x, self.y, quiet);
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
                        let x = if self.turns && from_right(item) { PAGE.0 - SIDE - 8.0 } else { SIDE + 4.0 };
                        self.line(&[(false, "\u{2022}".into())], false, 10.5, x, self.y + 15.75, false);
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
            let mut x = SIDE;
            for run in self.runs(&[(false, name.clone())], from_right(name)) {
                let wide = self.run_width(&run, 9.5);
                self.pages[page].push(Mark::Text { run, size: 9.5, x, y, quiet: true });
                x += wide;
            }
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

pub fn write(paper: &Paper) -> Result<Vec<u8>> {
    let mut sheet = Sheet::new(paper.large)?;
    sheet.turns = true;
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
    // What stands beside a drawing or a name in English keeps its side.
    sheet.turns = false;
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
    pub large: Large,
}

pub fn write_bill(bill: &BillPaper) -> Result<Vec<u8>> {
    let mut sheet = Sheet::new(bill.large)?;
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

fn finish(sheet: &Sheet, title: &str, foot: &str, at: DateTime<Utc>) -> Result<Vec<u8>> {
    let lacking = sheet.lacking(foot);
    // Boxes in the place of a name would stand on the paper for good.
    if sheet.large.iter().any(|f| matches!(f.get(), Some(None))) {
        return Err(Error::because(503, "no_font", "Harbor could not write this paper right now. Nothing was changed. Try again in a minute."));
    }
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
        let mut say = |run: &Run, x: f32, y: f32, size: f32, quiet: bool| {
            let turn = if run.from_right { TextDirection::RightToLeft } else { TextDirection::LeftToRight };
            on.set_stroke(None);
            on.set_fill(Some(ink(quiet)));
            on.draw_text(Point::from_xy(x, y), sheet.letters(run.font, run.bold).font.clone(), size, &run.text, false, turn);
        };
        for mark in marks {
            if let Mark::Text { run, size, x, y, quiet } = mark {
                say(run, *x, *y, *size, *quiet);
            }
        }
        let page_of = format!("Page {} of {count}", n + 1);
        let at_right = PAGE.0 - SIDE - sheet.regular.width(&page_of, 7.5, false);
        for (text, mut x) in [(foot, SIDE), (&page_of, at_right)] {
            for run in sheet.runs(&[(false, text.into())], from_right(text)) {
                say(&run, x, PAGE.1 - 36.0, 7.5, true);
                x += sheet.run_width(&run, 7.5);
            }
        }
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
    Ok(document.finish().map_err(|e| anyhow::anyhow!("a PDF could not be written: {e:?}"))?)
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
            large: Large::default(),
        };
        let bytes = write(&paper).unwrap();
        assert!(bytes.starts_with(b"%PDF") && bytes.len() < 200_000, "{}", bytes.len());
        if let Ok(path) = std::env::var("HARBOR_SHOW_PDF") {
            std::fs::write(path, bytes).unwrap();
        }
    }

    /// Every alphabet that the fonts have the letters of, in both weights, and the sign of every currency.
    /// A name in any other one is drawn as boxes, so an alphabet that is added to the fonts goes from the second list to the first.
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
            "אברהם לוי, שָׁלוֹם, ג׳ורג׳",
            "محمد الأحمد، فاطمة پروین، علی گل ٣٤",
            "Արամ Խաչատրյան, և",
            "გიორგი ბერიძე",
            "สมชาย ใจดี, น้ำ",
            "आरव शर्मा, क्षत्रिय, श्री, १२",
            "“quoted”, it’s 5 – 6 — 7 … 8\u{a0}000\u{202f}1 −2 № 3",
        ];
        let sheet = Sheet::new(Large::default()).unwrap();
        for text in has {
            assert_eq!(sheet.lacks(text), Vec::<char>::new(), "{text}");
            for run in [false, true].iter().flat_map(|bold| sheet.runs(&[(*bold, text.into())], from_right(text))) {
                let letters = sheet.letters(run.font, run.bold);
                assert!(run.text.chars().all(|c| letters.has(c)), "{run:?}");
            }
        }
        assert!(sheet.large.iter().all(|f| f.get().is_none()));
        for first in large::ALL {
            let sheet = Sheet::new(first).unwrap();
            for text in ["王小明", "陳大文", "佐々木 さくら", "ﾊﾅｺ", "김민준", "（株）５％"] {
                assert_eq!(sheet.lacks(text), Vec::<char>::new(), "{first:?} {text}");
            }
            // A sign that all four have is drawn the way the reader writes it, and a Korean name in the Korean font.
            assert_eq!(sheet.font_for('海', None), Some(OTHERS.len() + first as usize));
            assert_eq!(sheet.font_for('김', None), Some(OTHERS.len() + Large::Korean as usize));
        }
        assert_eq!(sheet.lacks("😀").len(), 1);
    }

    /// An amount, a phone number and a name in Latin letters are read from the left wherever they stand.
    #[test]
    fn a_line_in_two_directions_is_drawn_in_the_right_order() {
        let sheet = Sheet::new(Large::default()).unwrap();
        // From the left to the right as it is seen. What is read from the right stands between two stars.
        let drawn = |text: &str| {
            let mut out: Vec<(bool, String)> = Vec::new();
            for run in sheet.runs(&[(false, text.into())], from_right(text)) {
                match out.last_mut().filter(|l| l.0 == run.from_right) {
                    Some(l) if l.0 => l.1.insert_str(0, &run.text),
                    Some(l) => l.1 += &run.text,
                    None => out.push((run.from_right, run.text)),
                }
            }
            out.iter().map(|(right, text)| if *right { format!("*{text}*") } else { text.clone() }).collect::<String>()
        };
        for (text, want) in [
            ("For דנה, age 7", "For *דנה*, age 7"),
            ("Mastercard (דנה) 4444", "Mastercard (*דנה*) 4444"),
            ("For דנה לוי, 31 days", "For *דנה לוי*, 31 days"),
            ("For فاطمة, $43.00, not Kai", "For *فاطمة*, $43.00, not Kai"),
            ("מחנה (5 ימים), דנה", "* ימים), דנה*5*מחנה (*"),
            ("معسكر $43.00", "$43.00*معسكر *"),
            ("מחנה 12 ימים", "* ימים*12*מחנה *"),
            ("גילאי 6-9", "6-9*גילאי *"),
            ("מחנה שחייה $43.00", "$43.00*מחנה שחייה *"),
            ("מחנה 43.00 USD כולל", "* כולל*43.00 USD*מחנה *"),
            ("טלפון: +1 212-555-0100", "+1 212-555-0100*טלפון: *"),
            ("טלפון (03) 555-0100, דנה", "*, דנה*(03) 555-0100*טלפון *"),
            ("معسكر السباحة 43.00 USD", "43.00 USD*معسكر السباحة *"),
            ("هاتف 212-555-0100 مساء", "* مساء*212-555-0100*هاتف *"),
            ("هاتف +971 4-555-0100", "+971 4-555-0100*هاتف *"),
            ("هاتف ٠٥٠-٥٥٥-٠١٠٠", "٠٥٠-٥٥٥-٠١٠٠*هاتف *"),
            ("يوم 01/02/2027", "01/02/2027*يوم *"),
            ("पानी का खेल 43.00 USD, +91 22-5550-0100", "पानी का खेल 43.00 USD, +91 22-5550-0100"),
        ] {
            assert_eq!(drawn(text), want, "{text}");
        }
        // A bracket is turned around with its words, and a sign that only turns is not drawn.
        assert_eq!(drawn("\u{200f}דנה\u{200e}"), "*דנה*");
    }

    /// Whatever somebody writes, nothing is lost and nothing stops.
    #[test]
    fn no_text_stops_a_paper() {
        let sheet = Sheet::new(Large::default()).unwrap();
        let signs: Vec<char> = "דa م1 (+-)٣.,/:$USD ก้े्\u{200f}\u{202e}\u{2067}\u{2069}\u{200d}\u{301}\u{a0}😀王".chars().collect();
        let mut seed = 7usize;
        for _ in 0..400 {
            let text: String = (0..24)
                .map(|_| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    signs[(seed >> 33) % signs.len()]
                })
                .collect();
            let sorted = |t: String| {
                let mut all: Vec<char> = t.chars().filter(|c| !only_turns(*c)).collect();
                all.sort_unstable();
                all
            };
            for right in [false, true] {
                let drawn: String = sheet.runs(&[(false, text[..].into()), (true, text[..].into())], right).into_iter().map(|r| r.text).collect();
                assert_eq!(sorted(drawn), sorted(text.repeat(2)), "{text:?}");
            }
            let lines: String = sheet.wrap(&[(false, &text)], 10.0, 30.0).into_iter().flatten().map(|p| p.1).collect();
            assert_eq!(lines.split_whitespace().collect::<String>(), text.split_whitespace().collect::<String>());
        }
    }

    /// Joined letters are narrower than the same ones apart, and no line is wider than its place.
    #[test]
    fn letters_that_are_joined_are_measured_and_cut_as_they_are_drawn() {
        let sheet = Sheet::new(Large::default()).unwrap();
        let wide = |t: &str| sheet.width(&[(false, t.into())], 10.0);
        let apart = |t: &str| t.chars().map(|c| wide(&c.to_string())).sum::<f32>();
        assert!(wide("محمد") != apart("محمد") && wide("क्षत्रिय") < apart("क्षत्रिय") * 0.6);
        for text in ["สมาชิกที่เข้าสระว่ายน้ำต้องอาบน้ำก่อนทุกครั้ง".repeat(8), "क्षत्रिय".repeat(40), "محمد".repeat(60), "दो शब्द ".repeat(60)]
        {
            let lines = sheet.wrap(&[(false, &text)], 10.0, 200.0);
            assert!(lines.len() > 3);
            for (n, line) in lines.iter().enumerate() {
                let said: String = line.iter().map(|p| p.1.as_str()).collect();
                assert!(sheet.width(line, 10.0) <= 200.0, "{said}");
                // No line starts with a mark that belongs to the letter before, and none ends with a vowel of the next one.
                let first = said.chars().next().unwrap();
                assert!(
                    !matches!(first, '\u{e31}' | '\u{e33}'..='\u{e3a}' | '\u{e47}'..='\u{e4e}' | '\u{93a}'..='\u{93c}' | '\u{93e}'..='\u{94d}'),
                    "{n}: {said}"
                );
                assert!(!said.ends_with(['เ', 'แ', 'โ', 'ใ', 'ไ', '\u{94d}']), "{n}: {said}");
            }
            let all: String = lines.iter().flatten().map(|p| p.1.as_str()).collect();
            assert_eq!(all.replace(' ', ""), text.replace(' ', ""));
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
        let mut sheet = Sheet::new(Large::default()).unwrap();
        sheet.sums(&(0..120).map(sum).collect::<Vec<_>>());
        assert!(sheet.pages.len() > 2);
        let marks: Vec<(usize, f32, &str)> = sheet
            .pages
            .iter()
            .enumerate()
            .flat_map(|(p, m)| m.iter().map(move |m| (p, m)))
            .filter_map(|(p, m)| match m {
                Mark::Text { y, run, .. } => Some((p, *y, run.text.as_str())),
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

        let sheet = Sheet::new(Large::default()).unwrap();
        let text = "Nobody dives **at the shallow end** or runs**.** ".repeat(20);
        let lines = sheet.wrap(&parts(&text), 10.0, 200.0);
        assert!(lines.len() > 5 && lines.iter().all(|l| sheet.width(l, 10.0) <= 200.0));
        let said: Vec<String> = lines.iter().map(|l| l.iter().map(|(_, t)| t.as_str()).collect()).collect();
        assert_eq!(said.join(" "), text.replace("**", "").trim());
        assert!(lines.iter().flatten().any(|(bold, t)| *bold && t.contains("at the shallow")));
    }

    #[test]
    fn the_language_says_which_large_font_comes_first_and_then_the_country() {
        for (language, country, want) in [
            (Some("ja"), Some("TW"), Large::Japanese),
            (Some("ko"), Some("US"), Large::Korean),
            (Some("zh-HK"), Some("US"), Large::Traditional),
            (Some("zh-CN"), Some("TW"), Large::Simplified),
            (Some("zh"), Some("TW"), Large::Traditional),
            (Some("zh"), Some("JP"), Large::Simplified),
            (Some("en"), Some("JP"), Large::Japanese),
            (None, Some("KR"), Large::Korean),
            (None, Some("HK"), Large::Traditional),
            (None, None, Large::Simplified),
        ] {
            assert_eq!(Large::of(language, country), want, "{language:?} {country:?}");
        }
    }

    /// Chinese and Japanese have no spaces, and their signs stay with the word before or after them.
    #[test]
    fn a_line_ends_between_two_signs_where_it_may() {
        let sheet = Sheet::new(Large::Japanese).unwrap();
        let text = "Hello 水泳教室「はじめて」は、毎週月曜日です。（６才から）".repeat(4);
        for wide in [60.0, 97.0, 131.0, 200.0] {
            let lines: Vec<String> = sheet.wrap(&[(false, &text)], 10.5, wide).iter().map(|l| l.iter().map(|p| p.1.as_str()).collect()).collect();
            let bare = |t: &str| t.replace(' ', "");
            assert_eq!(bare(&lines.concat()), bare(&text));
            for line in &lines {
                assert!(sheet.width(&[(false, line.clone())], 10.5) <= wide, "{line}");
                assert!(!line.starts_with(['、', '。', '」', '）', 'ー', 'っ']) && !line.ends_with(['「', '（']), "{line}");
            }
            // No line is left half empty.
            assert!(lines.len() as f32 <= (sheet.width(&[(false, text.clone())], 10.5) / (wide - 35.0)).ceil(), "{wide} {}", lines.len());
        }
        assert!(sheet.runs(&[(true, "2027年".into())], false).iter().all(|r| !r.bold));
        // Korean has spaces, and its words stay whole.
        assert_eq!(sheet.wrap(&[(false, "수영 교실 안내")], 10.5, 24.0).len(), 3);
    }

    /// Without its font there is no paper, rather than one with boxes.
    #[test]
    fn a_paper_without_its_large_font_is_refused() {
        let mut sheet = Sheet::new(Large::Korean).unwrap();
        sheet.large = [const { OnceCell::new() }; 4];
        let _ = sheet.large[Large::Korean as usize].set(None);
        sheet.text("김민준", 10.5, false, false, 0.0);
        assert!(finish(&sheet, "Receipt", "", Utc::now()).is_err());
        let mut plain = Sheet::new(Large::Korean).unwrap();
        plain.text("Kai Tanaka", 10.5, false, false, 0.0);
        assert!(finish(&plain, "Receipt", "", Utc::now()).is_ok() && plain.large.iter().all(|f| f.get().is_none()));
    }
}
