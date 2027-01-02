//! An Excel file is read as what a person sees in it.
#![allow(clippy::unwrap_used)]

use harbor::imports::zip_up;
use harbor_core::bring::read;
use harbor_core::check::Folder;

/// The parts of an Excel file with these sheets, each given by its name and its rows. Style 1 is a date, style 2 a day with its time.
fn excel(sheets: &[(&str, &str)]) -> Vec<u8> {
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let (office, package) =
        ("http://schemas.openxmlformats.org/officeDocument/2006/relationships", "http://schemas.openxmlformats.org/package/2006/relationships");
    let kind = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let each = |of: &dyn Fn(usize, &str) -> String| sheets.iter().enumerate().map(|(n, (name, _))| of(n + 1, name)).collect::<String>();
    let types = each(&|n, _| format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="{kind}.worksheet+xml"/>"#));
    let links = each(&|n, _| format!(r#"<Relationship Id="rId{n}" Type="{office}/worksheet" Target="worksheets/sheet{n}.xml"/>"#));
    let names = each(&|n, name| format!(r#"<sheet name="{name}" sheetId="{n}" r:id="rId{n}"/>"#));
    let mut parts: Vec<(String, String)> = vec![
        (
            "[Content_Types].xml".into(),
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="{kind}.sheet.main+xml"/><Override PartName="/xl/styles.xml" ContentType="{kind}.styles+xml"/>{types}</Types>"#
            ),
        ),
        (
            "_rels/.rels".into(),
            format!(r#"<Relationships xmlns="{package}"><Relationship Id="rId1" Type="{office}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
        ),
        ("xl/workbook.xml".into(), format!(r#"<workbook xmlns="{main}" xmlns:r="{office}"><sheets>{names}</sheets></workbook>"#)),
        (
            "xl/_rels/workbook.xml.rels".into(),
            format!(r#"<Relationships xmlns="{package}">{links}<Relationship Id="rId99" Type="{office}/styles" Target="styles.xml"/></Relationships>"#),
        ),
        (
            "xl/styles.xml".into(),
            format!(r#"<styleSheet xmlns="{main}"><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="22"/></cellXfs></styleSheet>"#),
        ),
    ];
    for (n, (_, rows)) in sheets.iter().enumerate() {
        parts.push((format!("xl/worksheets/sheet{}.xml", n + 1), format!(r#"<worksheet xmlns="{main}"><sheetData>{rows}</sheetData></worksheet>"#)));
    }
    zip_up(&parts.into_iter().map(|(name, text)| (name, text.into_bytes())).collect()).unwrap()
}

fn words(row: usize, all: &[&str]) -> String {
    let cells: String = all.iter().zip('A'..).map(|(w, at)| format!(r#"<c r="{at}{row}" t="inlineStr"><is><t>{w}</t></is></c>"#)).collect();
    format!(r#"<row r="{row}">{cells}</row>"#)
}

#[test]
fn a_number_a_price_and_a_day_come_out_of_excel_as_they_were() {
    let members = [
        words(1, &["Member number", "Name", "Price", "Billed through", "Joined at"]),
        r#"<row r="2"><c r="A2"><v>1042</v></c><c r="B2" t="inlineStr"><is><t>Ada Moss</t></is></c><c r="C2"><v>89.5</v></c><c r="D2" s="1"><v>46387</v></c><c r="E2" s="2"><v>46054.5</v></c></row>"#.into(),
        // Nobody knows until when this one was billed.
        r#"<row r="3"><c r="A3"><v>1043</v></c><c r="B3" t="inlineStr"><is><t>Ben Moss</t></is></c><c r="C3"><v>120</v></c><c r="E3" s="2"><v>46054.25</v></c></row>"#.into(),
    ]
    .concat();
    let plans = [words(1, &["Plan", "Price"]), words(2, &["Solo", "89.50"])].concat();
    let file = excel(&[("Members", &members), ("Plans", &plans)]);
    let tables = read(&Folder::from([("club.xlsx".into(), file)])).unwrap();
    assert_eq!(tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["club.xlsx, Members", "club.xlsx, Plans"]);
    assert_eq!(tables[0].headings, ["Member number", "Name", "Price", "Billed through", "Joined at"]);
    let rows: Vec<Vec<&str>> = tables[0].rows.iter().map(|r| r.1.iter().map(String::as_str).collect()).collect();
    assert_eq!(rows, [["1042", "Ada Moss", "89.5", "2026-12-31", "2026-02-01T12:00:00"], ["1043", "Ben Moss", "120", "", "2026-02-01T06:00:00"]]);
    assert_eq!(tables[1].rows, [(2, vec!["Solo".to_string(), "89.50".into()])]);
}
