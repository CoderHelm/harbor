//! One color of a club, made into all that members see of it. Every pair that holds words can be read, in light and in dark. There is
//! no color without a way: on each of them either white words or black ones can be read.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The color in light or in dark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MembersShade {
    /// A button. In light it is the color as the club chose it.
    #[schema(example = "#0062a8")]
    pub button: String,
    /// The words on a button: white where they can be read, and dark otherwise.
    pub on_button: String,
    /// A button under the pointer.
    pub over: String,
    /// The line around a button, which is darker where the button alone would not stand out from the page.
    pub edge: String,
    /// Links, icons and the chosen tab.
    pub link: String,
    /// The field behind what is chosen.
    pub tint: String,
    /// The page with the code for the door.
    pub fill: String,
    /// The words on that page.
    pub on_fill: String,
}

/// What Harbor made of one color. It is kept with the color, and is never worked out again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MembersShades {
    pub light: MembersShade,
    pub dark: MembersShade,
    /// The dark field under white words, on pictures and where there is none.
    pub deep: String,
    /// The color is close to the red of a problem, which then always has a sign as well.
    pub like_problem: bool,
    /// The color is close to the one of what is new, open or nearly full, which then always has a sign as well.
    pub like_news: bool,
    /// The order in which a family gets its six colors. One that is close to the club's comes last.
    pub people: Vec<u8>,
}

/// What the pages of a member are made of, in web/src/pages/member/member.css.
const WHITE: Rgb = Rgb([255, 255, 255]);
const BLACK: Rgb = Rgb([0, 0, 0]);
const INK: Rgb = Rgb([0x0a, 0x1f, 0x2c]);
// The page, what lies on it, and last the field of what is open, which has buttons as well.
const LIGHT: [Rgb; 3] = [WHITE, Rgb([0xf1, 0xf5, 0xf7]), Rgb([0xff, 0xf6, 0xd9])];
const DARK: [Rgb; 4] = [Rgb([0x0b, 0x17, 0x20]), Rgb([0x14, 0x26, 0x33]), Rgb([0x13, 0x22, 0x2d]), Rgb([0x2e, 0x27, 0x10])];
const TEXT: [Rgb; 2] = [Rgb([0x4c, 0x5f, 0x69]), Rgb([0xa5, 0xba, 0xc6])];
const PROBLEM: [Rgb; 2] = [Rgb([0xb3, 0x26, 0x1e]), Rgb([0xff, 0x9c, 0x94])];
const NEWS: [Rgb; 3] = [Rgb([0xb9, 0x3c, 0x0c]), Rgb([0xff, 0xa0, 0x7a]), Rgb([0xff, 0xd2, 0x4a])];
const PEOPLE: [[Rgb; 2]; 6] = [
    [Rgb([0x00, 0x62, 0xa8]), Rgb([0x7c, 0xc4, 0xf5])],
    [Rgb([0x17, 0x73, 0x4a]), Rgb([0x7f, 0xd3, 0xa6])],
    [Rgb([0xb8, 0x40, 0x0b]), Rgb([0xff, 0xab, 0x82])],
    [Rgb([0x6b, 0x3f, 0xa0]), Rgb([0xc9, 0xa9, 0xf2])],
    [Rgb([0xa3, 0x19, 0x5b]), Rgb([0xf7, 0x9c, 0xc0])],
    [Rgb([0x6a, 0x5a, 0x00]), Rgb([0xdc, 0xc6, 0x5a])],
];
/// Words need this much between them and what is behind them.
const WORDS: f64 = 4.5;
/// And a button needs this much between it and the page.
const PARTS: f64 = 3.0;
/// So much darker a link may be made. Beyond it, it is another color, such as brown from yellow, and the ink of the page is better.
const AS_MUCH: f64 = 0.17;
/// Two colors nearer than this are taken for one another.
const CLOSE: f64 = 0.09;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rgb([u8; 3]);

/// Lightness, strength and hue, where the same step looks the same in every color.
#[derive(Debug, Clone, Copy)]
struct Lch {
    l: f64,
    c: f64,
    h: f64,
}

impl Rgb {
    fn read(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
        let part = |n: usize| u8::from_str_radix(&digits[n..n + 2], 16).ok();
        Some(Self([part(0)?, part(2)?, part(4)?]))
    }
    fn text(self) -> String {
        let [r, g, b] = self.0;
        format!("#{r:02x}{g:02x}{b:02x}")
    }
    fn linear(self) -> [f64; 3] {
        self.0.map(|v| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        })
    }
    fn bright(self) -> f64 {
        let [r, g, b] = self.linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    /// How far two colors stand apart for the eye, from 1 to 21.
    fn against(self, other: Self) -> f64 {
        let (a, b) = (self.bright(), other.bright());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    fn lab(self) -> [f64; 3] {
        let [r, g, b] = self.linear();
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_994_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        [
            0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
        ]
    }
    fn lch(self) -> Lch {
        let [l, a, b] = self.lab();
        Lch { l, c: a.hypot(b), h: b.atan2(a) }
    }
    fn near(self, other: Self) -> bool {
        let (a, b) = (self.lab(), other.lab());
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt() < CLOSE
    }
    fn reads_on(self, behind: &[Self]) -> bool {
        behind.iter().all(|b| self.against(*b) >= WORDS)
    }
    fn stands_out(self, behind: &[Self]) -> bool {
        behind.iter().all(|b| self.against(*b) >= PARTS)
    }
}

impl Lch {
    fn at(self, l: f64, most: f64) -> Self {
        Self { l: l.clamp(0.0, 1.0), c: self.c.min(most), ..self }
    }
    /// The color a screen can show. Where there is none as strong, it is a weaker one of the same hue.
    fn rgb(self) -> Rgb {
        let mut c = self.c;
        loop {
            let (a, b) = (c * self.h.cos(), c * self.h.sin());
            let l = (self.l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
            let m = (self.l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
            let s = (self.l - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
            let all = [
                4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
                -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
                -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s,
            ];
            if c <= 0.0 || all.iter().all(|v| (-0.000_5..=1.000_5).contains(v)) {
                return Rgb(all.map(|v| {
                    let v = v.clamp(0.0, 1.0);
                    let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
                    (v * 255.0).round() as u8
                }));
            }
            c = (c - 0.004).max(0.0);
        }
    }
}

/// The first of ever darker or lighter ones that does.
fn until(from: Lch, step: f64, does: impl Fn(Rgb) -> bool) -> Lch {
    let mut now = from;
    while !does(now.rgb()) && (0.0..=1.0).contains(&(now.l + step)) {
        now.l += step;
    }
    now
}

/// The words on a button, and the button under the pointer. Where neither white nor a dark shade can be read, black can.
fn words_on(button: Rgb) -> (Rgb, Rgb) {
    let from = button.lch();
    let words = if WHITE.reads_on(&[button]) {
        WHITE
    } else {
        let dark = until(from.at(0.27, 0.05), -0.004, |c| c.reads_on(&[button])).rgb();
        if dark.reads_on(&[button]) { dark } else { BLACK }
    };
    // Away from the words, so that they are only easier to read. A very dark or very light one has to come towards them.
    let over = match (words == WHITE, from.l) {
        (true, l) if l > 0.25 => from.at(l - 0.07, from.c),
        (true, l) => from.at((l + 0.12).max(0.27), from.c),
        (false, l) if l < 0.9 => from.at(l + 0.06, from.c),
        (false, l) => from.at(l - 0.06, from.c),
    };
    (words, over.rgb())
}

/// Everything from one color, written as `#0062a8`. Nothing where that is no color.
pub fn of(color: &str) -> Option<MembersShades> {
    let button = Rgb::read(&color.to_ascii_lowercase())?;
    let from = button.lch();
    let shade = |button: Rgb, edge: Rgb, link: Rgb, tint: Rgb, fill: Rgb| {
        let (words, over) = words_on(button);
        MembersShade {
            button: button.text(),
            on_button: words.text(),
            over: over.text(),
            edge: edge.text(),
            link: link.text(),
            tint: tint.text(),
            fill: fill.text(),
            on_fill: words_on(fill).0.text(),
        }
    };
    // Made dark, yellow, orange and lime turn brown or olive, which is no color of such a club. Its dark field is the ink of the page.
    let turns_brown = from.l > 0.5 && from.c > 0.05 && (35.0..138.0).contains(&from.h.to_degrees().rem_euclid(360.0));
    let deep = if turns_brown { INK } else { until(from.at(from.l.min(0.30), 0.075), -0.004, |c| c.reads_on(&[WHITE])).rgb() };

    let tint = if turns_brown { from.at(0.945, 0.09) } else { from.at(0.955, 0.035) }.rgb();
    let behind = [LIGHT[0], LIGHT[1], LIGHT[2], tint];
    let edge = until(from, -0.004, |c| c.stands_out(&behind)).rgb();
    let read = until(from, -0.004, |c| c.reads_on(&behind));
    let link = if from.l - read.l > AS_MUCH { INK } else { read.rgb() };
    let fill = if turns_brown || WHITE.reads_on(&[button]) { button } else { deep };
    let light = shade(button, edge, link, tint, fill);

    let tint = if turns_brown { INK.lch().at(0.31, 0.04) } else { from.at(0.31, 0.045) }.rgb();
    let behind = [DARK[0], DARK[1], DARK[2], DARK[3], tint];
    // The color of the club, and only as much lighter as it takes to see the button on a dark page.
    let bright = match button.stands_out(&DARK) {
        true => button,
        // Black made lighter is gray, which looks like a button nobody can press.
        false if from.c < 0.03 => from.at(0.93, from.c).rgb(),
        false => until(from, 0.002, |c| c.stands_out(&DARK)).rgb(),
    };
    let read = until(from.at(from.l.max(0.79), 0.12), 0.004, |c| c.reads_on(&behind)).rgb();
    let fill = until(from.at(from.l.min(0.39), from.c), -0.004, |c| c.reads_on(&[WHITE])).rgb();
    let dark = shade(bright, bright, read, tint, if !turns_brown && WHITE.reads_on(&[button]) { fill } else { deep });

    let all = [button, bright, link, read];
    let close = |signs: &[Rgb]| signs.iter().any(|s| all.iter().any(|c| s.near(*c)));
    let mut people: Vec<u8> = (0..6).collect();
    // The one that is close goes to the end and not away: a family of six still has six.
    people.sort_by_key(|n| close(&PEOPLE[usize::from(*n)]));
    Some(MembersShades { like_problem: close(&PROBLEM), like_news: close(&NEWS), light, dark, deep: deep.text(), people })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(text: &str) -> Rgb {
        Rgb::read(text).unwrap()
    }

    /// Everything a page puts on everything else.
    fn all_read(color: &str, s: &MembersShades) {
        let (l, d) = (&s.light, &s.dark);
        let words = |a: &str, b: Rgb, what: &str| assert!(rgb(a).against(b) >= WORDS, "{color}: {what} {a} on {} is {}", b.text(), rgb(a).against(b));
        let yellow = rgb("#ffd24a");
        for (shade, pages, name, line) in [(l, LIGHT.to_vec(), "light", INK), (d, DARK.to_vec(), "dark", DARK[0])] {
            words(&shade.on_button, rgb(&shade.button), name);
            words(&shade.on_button, rgb(&shade.over), name);
            words(&shade.on_fill, rgb(&shade.fill), name);
            words(&shade.link, rgb(&shade.tint), name);
            assert_ne!(shade.button, shade.over, "{color}: nothing happens under the pointer in {name}");
            for page in &pages {
                words(&shade.link, *page, name);
                assert!(rgb(&shade.edge).against(*page) >= PARTS, "{color}: a button on {} in {name}", page.text());
            }
            // Around it the ring of whoever uses the keys: yellow with a line beside it.
            for beside in [rgb(&shade.button), pages[0]] {
                assert!(yellow.against(beside).max(line.against(beside)) >= PARTS, "{color}: the ring beside {}", beside.text());
            }
        }
        words(&WHITE.text(), rgb(&s.deep), "white on a picture");
        for (text, tint) in TEXT.into_iter().zip([&l.tint, &d.tint]) {
            words(&text.text(), rgb(tint), "quiet words on what is chosen");
        }
        let mut people = s.people.clone();
        people.sort_unstable();
        assert_eq!(people, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn every_color_there_is_can_be_read_and_stays_what_it_is() {
        for r in (0..=255).step_by(15) {
            for g in (0..=255).step_by(15) {
                for b in (0..=255).step_by(15) {
                    let color = Rgb([r as u8, g as u8, b as u8]).text();
                    let shades = of(&color).unwrap();
                    assert_eq!(shades.light.button, color);
                    all_read(&color, &shades);
                }
            }
        }
    }

    #[test]
    fn a_bright_color_has_dark_words_and_a_dark_one_white_ones() {
        let yellow = of("#FFD100").unwrap();
        assert_ne!(yellow.light.on_button, "#ffffff");
        assert_ne!(yellow.light.edge, yellow.light.button);
        // It would be brown, so links are in the ink of the page.
        assert_eq!(yellow.light.link, "#0a1f2c");
        assert_eq!((&yellow.dark.button, yellow.like_news), (&"#ffd100".to_string(), true));
        for color in ["#0062a8", "#8f1d2c", "#14532d", "#6b3fa0", "#000000"] {
            let shades = of(color).unwrap();
            assert_eq!((shades.light.edge.as_str(), shades.light.link.as_str(), shades.light.on_button.as_str()), (color, color, "#ffffff"));
            if color == "#000000" {
                assert_eq!(shades.dark.button, "#e8e8e8");
                continue;
            }
            // Also in the dark it is the color of the club under white words, and not a pale one.
            assert_eq!(shades.dark.on_button, "#ffffff", "{color}");
            assert!(rgb(&shades.dark.button).lch().l < 0.62, "{color} turns into {}", shades.dark.button);
        }
        for text in ["", "red", "#fff", "#gggggg", "#0062a8;", "0062a8"] {
            assert_eq!(of(text), None, "{text}");
        }
    }

    #[test]
    fn no_club_gets_a_brown_field_for_its_yellow() {
        for color in ["#ffd100", "#f26a1b", "#a3e635"] {
            let s = of(color).unwrap();
            assert_eq!((s.deep.as_str(), s.dark.fill.as_str(), s.light.fill.as_str()), ("#0a1f2c", "#0a1f2c", color));
            assert_ne!(s.light.on_fill, "#ffffff", "{color}");
        }
        for color in ["#8f1d2c", "#14532d", "#6b3fa0", "#5b3a1e"] {
            let s = of(color).unwrap();
            assert_ne!(s.deep, "#0a1f2c");
            assert_eq!((s.light.fill.as_str(), s.light.on_fill.as_str()), (color, "#ffffff"));
        }
    }

    #[test]
    fn what_looks_like_a_sign_of_harbor_says_so() {
        assert!(of("#b3261e").unwrap().like_problem);
        assert!(of("#c2410c").unwrap().like_news);
        let green = of("#17734a").unwrap();
        assert!(!green.like_problem && !green.like_news);
        // The first of a family is not in the color of the club.
        assert_eq!(green.people, [0, 2, 3, 4, 5, 1]);
        assert_eq!(of("#0062a8").unwrap().people, [1, 2, 3, 4, 5, 0]);
    }
}
