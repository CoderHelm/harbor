//! Reads the words of a PDF that Harbor made, so a test can compare them with what a page says.

use std::collections::BTreeMap;
use std::io::Read;

/// Each piece of text as it was drawn, one on a line. A letter that the file has no meaning for comes out as `\u{fffd}`.
pub fn text(file: &[u8]) -> String {
    let objects = objects(file);
    let after = |head: &str, word: &str| -> Option<u32> { head.split_once(word)?.1.split_whitespace().next()?.parse().ok() };
    let fonts: BTreeMap<String, BTreeMap<u16, String>> = objects
        .values()
        .filter_map(|o| o.0.split_once("/Font<<")?.1.split_once(">>"))
        .flat_map(|(list, _)| list.split('/').filter(|f| !f.is_empty()))
        .filter_map(|f| f.split_once(' '))
        .map(|(name, at)| {
            let font = &objects[&at.split_whitespace().next().unwrap().parse().unwrap()].0;
            (name.to_string(), letters(&objects[&after(font, "/ToUnicode ").unwrap()].1))
        })
        .collect();
    let pages = objects.values().filter(|o| o.0.contains("/Type/Page/"));
    pages.filter_map(|p| after(&p.0, "/Contents ")).map(|at| drawn(&objects[&at].1, &fonts)).collect()
}

/// What an object says of itself, and what it holds.
type Object = (String, Vec<u8>);

fn find(file: &[u8], what: &[u8], from: usize) -> Option<usize> {
    file[from..].windows(what.len()).position(|w| w == what).map(|n| n + from)
}

fn objects(file: &[u8]) -> BTreeMap<u32, Object> {
    let (mut out, mut at) = (BTreeMap::new(), 0);
    while let Some(start) = find(file, b" 0 obj", at) {
        let digits = file[..start].iter().rev().take_while(|b| b.is_ascii_digit()).count();
        let number = std::str::from_utf8(&file[start - digits..start]).unwrap().parse().unwrap();
        let end = find(file, b"endobj", start).unwrap();
        let stream = find(file, b"stream", start).filter(|s| *s < end);
        let head = String::from_utf8_lossy(&file[start + 6..stream.unwrap_or(end)]).into_owned();
        let mut held = Vec::new();
        at = end;
        if let Some(stream) = stream {
            let from = stream + 6 + file[stream + 6..].iter().take_while(|b| b"\r\n".contains(b)).count();
            let long: usize = head.split_once("/Length ").unwrap().1.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap();
            let raw = &file[from..from + long];
            if head.contains("/FlateDecode") {
                flate2::read::ZlibDecoder::new(raw).read_to_end(&mut held).unwrap();
            } else {
                held.extend(raw);
            }
            at = find(file, b"endobj", from + long).unwrap();
        }
        out.insert(number, (head, held));
    }
    out
}

/// What each number of a font stands for, such as `<0001> <0054>`.
fn letters(map: &[u8]) -> BTreeMap<u16, String> {
    let text = String::from_utf8_lossy(map);
    let pairs = text.split("beginbfchar").skip(1).flat_map(|part| part.split("endbfchar").next().unwrap().lines());
    pairs
        .filter_map(|line| line.trim().strip_prefix('<')?.strip_suffix('>')?.split_once("> <"))
        .map(|(number, is)| {
            let is: Vec<u16> = is.as_bytes().chunks(4).map(|h| u16::from_str_radix(std::str::from_utf8(h).unwrap(), 16).unwrap()).collect();
            (u16::from_str_radix(number, 16).unwrap(), String::from_utf16_lossy(&is))
        })
        .collect()
}

fn drawn(page: &[u8], fonts: &BTreeMap<String, BTreeMap<u16, String>>) -> String {
    let (mut out, mut font, mut n) = (String::new(), String::new(), 0);
    while n < page.len() {
        let rest = &page[n..];
        let numbers = match rest[0] {
            b'/' => {
                let name: String = rest[1..].iter().take_while(|b| b.is_ascii_alphanumeric()).map(|b| *b as char).collect();
                n += name.len() + 1;
                if fonts.contains_key(&name) {
                    font = name;
                }
                continue;
            }
            b'(' => {
                let (held, long) = typed(rest);
                n += long;
                held
            }
            b'<' if rest.get(1) != Some(&b'<') => {
                let long = rest.iter().position(|b| *b == b'>').unwrap();
                n += long + 1;
                hex::decode(&rest[1..long]).unwrap()
            }
            _ => {
                if rest.starts_with(b"ET") {
                    out.push('\n');
                }
                n += 1;
                continue;
            }
        };
        for pair in numbers.chunks(2) {
            out.push_str(fonts[&font].get(&u16::from_be_bytes([pair[0], pair[1]])).map_or("\u{fffd}", String::as_str));
        }
    }
    out
}

/// The bytes between two brackets, and how many were read.
fn typed(text: &[u8]) -> (Vec<u8>, usize) {
    let (mut out, mut deep, mut n) = (Vec::new(), 1, 1);
    loop {
        let b = text[n];
        n += 1;
        match b {
            b'\\' => {
                let digits = text[n..].iter().take(3).take_while(|d| (b'0'..b'8').contains(d)).count();
                if digits > 0 {
                    out.push(text[n..n + digits].iter().fold(0u32, |all, d| all * 8 + u32::from(d - b'0')) as u8);
                    n += digits;
                    continue;
                }
                out.push(match text[n] {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'f' => 12,
                    other => other,
                });
                n += 1;
                continue;
            }
            b'(' => deep += 1,
            b')' => deep -= 1,
            _ => {}
        }
        if deep == 0 {
            return (out, n);
        }
        out.push(b);
    }
}
