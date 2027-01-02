//! The fonts of Chinese, Japanese and Korean. They are too large to be a part of the program, so they stand in files
//! beside it. One is read when a paper first needs it, and is kept from then on.

use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::Context;
use skrifa::FontRef;
use sqlx::PgConnection;
use uuid::Uuid;

/// The same sign is written in another way in each of these, so a name is drawn the way its reader writes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Large {
    #[default]
    Simplified,
    Traditional,
    Japanese,
    Korean,
}

pub(super) const ALL: [Large; 4] = [Large::Simplified, Large::Traditional, Large::Japanese, Large::Korean];

impl Large {
    /// The language somebody chose says it, and without one the country of the club.
    pub fn of(language: Option<&str>, country: Option<&str>) -> Self {
        let by_country = match country {
            Some("TW" | "HK" | "MO") => Large::Traditional,
            Some("JP") => Large::Japanese,
            Some("KR") => Large::Korean,
            _ => Large::Simplified,
        };
        match language.map(|l| l.split_once('-').unwrap_or((l, ""))) {
            Some(("ja", _)) => Large::Japanese,
            Some(("ko", _)) => Large::Korean,
            Some(("zh", "TW" | "HK" | "MO")) => Large::Traditional,
            Some(("zh", "")) if by_country == Large::Traditional => Large::Traditional,
            Some(("zh", _)) => Large::Simplified,
            _ => by_country,
        }
    }
    /// The same for a person and a club by their ids.
    pub async fn read_by(db: &mut PgConnection, person: Option<Uuid>, club: Option<Uuid>) -> sqlx::Result<Self> {
        let (language, country): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT (SELECT language FROM messages.person_language WHERE person_id = $1), (SELECT country::text FROM platform.club WHERE id = $2)",
        )
        .bind(person)
        .bind(club)
        .fetch_one(db)
        .await?;
        Ok(Self::of(language.as_deref(), country.as_deref()))
    }
    fn file(self) -> &'static str {
        match self {
            Large::Simplified => "NotoSansSC-Regular.otf",
            Large::Traditional => "NotoSansTC-Regular.otf",
            Large::Japanese => "NotoSansJP-Regular.otf",
            Large::Korean => "NotoSansKR-Regular.otf",
        }
    }
    /// The only place where such a font is read. One that could not be read is not kept, and the next paper tries again.
    pub(super) fn read(self) -> anyhow::Result<&'static [u8]> {
        static KEPT: [OnceLock<Vec<u8>>; 4] = [const { OnceLock::new() }; 4];
        let kept = &KEPT[self as usize];
        if let Some(bytes) = kept.get() {
            return Ok(bytes);
        }
        let file = folder().join(self.file());
        let bytes = std::fs::read(&file).with_context(|| format!("{} cannot be read", file.display()))?;
        FontRef::new(&bytes).map_err(|e| anyhow::anyhow!("{} is no font: {e}", file.display()))?;
        Ok(kept.get_or_init(|| bytes))
    }
}

/// The folder `fonts` beside the program, as a release has it, and the one of the source where nothing was packed.
fn folder() -> PathBuf {
    let beside = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.join("fonts")));
    beside.filter(|p| p.is_dir()).unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/fonts/large").into())
}

/// Whether a letter is one that only the large fonts have.
pub(super) fn is_large(c: char) -> bool {
    hangul(c) || matches!(c, '\u{2e80}'..='\u{2fff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}') || kana(c)
}

pub(super) fn hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}')
}

/// Kana, and the signs that stand between the letters of these languages.
fn kana(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{312f}' | '\u{3190}'..='\u{33ff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}')
}

/// Whether a line may end between two letters that stand together. Chinese and Japanese have no space between words.
pub(super) fn may_part(before: char, after: char) -> bool {
    let apart = |c: char| is_large(c) && !hangul(c);
    (apart(before) || apart(after)) && !opens(before) && !follows(after)
}

/// What never stands at the end of a line.
fn opens(c: char) -> bool {
    "([{$€£¥₩+-“‘「『（［｛【《〈〔￥＄￡".contains(c)
}

/// What never stands at the start of a line.
fn follows(c: char) -> bool {
    ",.!?:;)]}%-”’…·、。，．！？：；）］｝」』】》〉〕％・ー々ゝゞヽヾぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ".contains(c)
        || matches!(c, '\u{300}'..='\u{36f}' | '\u{3099}'..='\u{309c}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}
