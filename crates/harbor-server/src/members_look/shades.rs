//! One color of a club, made into all that members see of it. Every pair that holds words can be read, in light and in dark. There is
//! no color without a way: on each of them either white words or black ones can be read.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The color in light or in dark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MembersShade {
    /// A button, and a class that is booked. In light it is the color as the club chose it.
    #[schema(example = "#0b57a4")]
    pub button: String,
    /// The words on it: white where they can be read, and dark otherwise.
    pub on_button: String,
    /// A button under the pointer.
    pub over: String,
    /// The line around a button, which is darker where the button alone would not stand out from the page.
    pub edge: String,
    /// What can be pressed without being a button, and the chosen tab.
    pub link: String,
}

/// What Harbor made of one color. It is kept with the color, and is never worked out again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MembersShades {
    pub light: MembersShade,
    pub dark: MembersShade,
}

/// What the pages of a member are made of, in web/src/pages/member/member.css: the page, what lies on it, and what is under the pointer.
const LIGHT: [Rgb; 2] = [WHITE, Rgb([0xf3, 0xf5, 0xf6])];
const DARK: [Rgb; 3] = [Rgb([0x14, 0x11, 0x0f]), Rgb([0x1d, 0x19, 0x16]), Rgb([0x23, 0x1f, 0x1b])];
const WHITE: Rgb = Rgb([255, 255, 255]);
const BLACK: Rgb = Rgb([0, 0, 0]);
const INK: Rgb = Rgb([0x11, 0x14, 0x16]);
/// Words need this much between them and what is behind them.
const WORDS: f64 = 4.5;
/// And a button needs this much between it and the page.
const PARTS: f64 = 3.0;
/// So much darker a link may be made. Beyond it, it is another color, such as brown from yellow, and the ink of the page is better.
const AS_MUCH: f64 = 0.17;
/// A color this weak is black, gray or white. Gray words look like something that cannot be pressed, so its links are as strong as the words of the page.
const GRAY: f64 = 0.03;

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

/// Everything from one color, written as `#0b57a4`. Nothing where that is no color.
pub fn of(color: &str) -> Option<MembersShades> {
    let button = Rgb::read(&color.to_ascii_lowercase())?;
    let from = button.lch();
    let shade = |button: Rgb, edge: Rgb, link: Rgb| {
        let (words, over) = words_on(button);
        MembersShade { button: button.text(), on_button: words.text(), over: over.text(), edge: edge.text(), link: link.text() }
    };
    let edge = until(from, -0.004, |c| c.stands_out(&LIGHT)).rgb();
    let read = until(from, -0.004, |c| c.reads_on(&LIGHT));
    let gray = from.c < GRAY;
    let light = shade(button, edge, if from.l - read.l > AS_MUCH || (gray && from.l > INK.lch().l) { INK } else { read.rgb() });

    // The color of the club, and only as much lighter as it takes to see the button on a dark page.
    let bright = match button.stands_out(&DARK) {
        true => button,
        // Black made lighter is gray as well.
        false if gray => from.at(0.93, from.c).rgb(),
        false => until(from, 0.002, |c| c.stands_out(&DARK)).rgb(),
    };
    let read = until(from.at(from.l.max(if gray { 0.93 } else { 0.79 }), 0.12), 0.004, |c| c.reads_on(&DARK)).rgb();
    Some(MembersShades { light, dark: shade(bright, bright, read) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(text: &str) -> Rgb {
        Rgb::read(text).unwrap()
    }

    #[test]
    fn every_color_there_is_can_be_read_and_stays_what_it_is() {
        for (r, g, b) in (0..=255).step_by(15).flat_map(|r| (0..=255).step_by(15).flat_map(move |g| (0..=255).step_by(15).map(move |b| (r, g, b)))) {
            let color = Rgb([r, g, b]).text();
            let shades = of(&color).unwrap();
            assert_eq!(shades.light.button, color);
            for (shade, pages, name) in [(&shades.light, LIGHT.to_vec(), "light"), (&shades.dark, DARK.to_vec(), "dark")] {
                for on in [&shade.button, &shade.over] {
                    assert!(rgb(&shade.on_button).reads_on(&[rgb(on)]), "{color}: {} on {on} in {name}", shade.on_button);
                }
                assert!(rgb(&shade.link).reads_on(&pages), "{color}: the link {} in {name}", shade.link);
                assert!(rgb(&shade.edge).stands_out(&pages), "{color}: the line {} in {name}", shade.edge);
                assert_ne!(shade.button, shade.over, "{color}: nothing happens under the pointer in {name}");
            }
        }
    }

    #[test]
    fn a_bright_color_has_dark_words_and_a_dark_one_white_ones() {
        let yellow = of("#FFD100").unwrap();
        assert_ne!(yellow.light.on_button, "#ffffff");
        assert_ne!(yellow.light.edge, yellow.light.button);
        // It would be brown, so what can be pressed is in the ink of the page.
        assert_eq!((yellow.light.link.as_str(), yellow.dark.button.as_str()), ("#111416", "#ffd100"));
        for color in ["#0b57a4", "#8f1d2c", "#14532d", "#6b3fa0", "#000000"] {
            let shades = of(color).unwrap();
            assert_eq!((shades.light.edge.as_str(), shades.light.link.as_str(), shades.light.on_button.as_str()), (color, color, "#ffffff"));
            if color == "#000000" {
                assert_eq!((shades.dark.button.as_str(), shades.dark.link.as_str()), ("#e8e8e8", "#e8e8e8"));
                continue;
            }
            // Also in the dark it is the color of the club under white words, and not a pale one.
            assert_eq!(shades.dark.on_button, "#ffffff", "{color}");
            assert!(rgb(&shades.dark.button).lch().l < 0.62, "{color} turns into {}", shades.dark.button);
        }
        assert_eq!(of("#808080").unwrap().light.link, "#111416");
        for text in ["", "red", "#fff", "#gggggg", "#0b57a4;", "0b57a4"] {
            assert_eq!(of(text), None, "{text}");
        }
    }
}
