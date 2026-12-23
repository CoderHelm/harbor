//! Files in Harbor's own format that lie beside an export, for what no column can be matched to.

use crate::check::Folder;
use crate::format::{self, File};

const BESIDE: &[&str] = &["class_types", "rooms", "coaches", "class_series", "class_sessions", "class_bookings"];

/// Takes the class files out of a folder. They go along as they are, and only the rest is matched.
pub fn own(folder: &mut Folder) -> Folder {
    let fits = |name: &str, bytes: &[u8]| {
        let file = name.strip_suffix(".csv").filter(|n| BESIDE.contains(n)).and_then(format::file);
        file.is_some_and(|f| has_headings(f, bytes))
    };
    let names: Vec<String> = folder.iter().filter(|(n, b)| fits(n, b)).map(|(n, _)| n.clone()).collect();
    names.into_iter().filter_map(|n| folder.remove_entry(&n)).collect()
}

/// A file that only shares its name with one of Harbor's is somebody's export like any other.
fn has_headings(file: &File, bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut reader = csv::ReaderBuilder::new().from_reader(bytes);
    reader.headers().is_ok_and(|h| file.columns.iter().filter(|c| c.required).all(|c| h.iter().any(|x| x.trim() == c.name)))
}
