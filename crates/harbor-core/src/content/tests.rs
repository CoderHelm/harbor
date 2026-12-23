use serde_json::json;

use super::*;

fn kind() -> Kind {
    serde_json::from_value(json!({
        "code": "thing", "name": "Thing", "plural": "Things", "about": "", "section": "sell", "needs_review": true, "public": true, "title_from": "name", "summary_from": [], "sold": false,
        "fields": [
            { "name": "name", "label": "Name", "type": "text", "required": true },
            { "name": "notice_days", "label": "Notice", "type": "number", "unit": "days", "min": 0, "max": 90 },
            { "name": "price", "label": "Price", "type": "money" },
            { "name": "change", "label": "Change", "type": "choice", "options": [{ "value": "percent", "label": "A percentage off" }, { "value": "set", "label": "A new price" }] },
            { "name": "percent", "label": "Percentage", "type": "percent", "required": true, "show_when": { "field": "change", "is": ["percent"] } },
            { "name": "body", "label": "Body", "type": "rich", "fill": [{ "value": "member_name", "label": "Name" }] },
            { "name": "clubs", "label": "Clubs", "type": "clubs" },
            { "name": "secret", "label": "Note", "type": "text", "private": true },
            { "name": "path", "label": "Address", "type": "slug" },
            { "name": "starts_on", "label": "From", "type": "date" },
            { "name": "ends_on", "label": "Until", "type": "date" },
            { "name": "steps", "label": "Steps", "type": "lines", "fields": [
                { "name": "after", "label": "After", "type": "number", "unit": "days", "required": true },
                { "name": "image", "label": "Image", "type": "image" }] }
        ]
    }))
    .unwrap()
}

fn values(v: Value) -> Values {
    v.as_object().unwrap().clone()
}

#[test]
fn values_are_put_in_order_and_empty_ones_left_out() {
    let v = shape(&kind(), &values(json!({ "name": "  All Clubs ", "notice_days": null, "path": "", "steps": [{ "after": 3 }, {}] }))).unwrap();
    assert_eq!(Value::Object(v), json!({ "name": "All Clubs", "steps": [{ "after": 3 }, {}] }));
}

#[test]
fn a_value_of_the_wrong_type_is_refused_where_it_is() {
    for (value, field) in [
        (json!({ "notice_days": "thirty" }), "notice_days"),
        (json!({ "notice_days": 1.5 }), "notice_days"),
        (json!({ "price": 129 }), "price"),
        (json!({ "change": "double" }), "change"),
        (json!({ "colour": "blue" }), "colour"),
        (json!({ "clubs": ["here"] }), "clubs"),
        (json!({ "starts_on": "03/04/2030" }), "starts_on"),
        (json!({ "steps": [{}, { "after": "soon" }] }), "steps.1.after"),
        (json!({ "name": "x".repeat(201) }), "name"),
        (json!({ "body": "<b>hello</b>" }), "body"),
        (json!({ "body": [{ "type": "script", "text": [] }] }), "body"),
    ] {
        assert_eq!(shape(&kind(), &values(value.clone())).unwrap_err().field, field, "{value}");
    }
}

#[test]
fn what_is_left_to_do_is_listed() {
    let found = |v: Value| problems(&kind(), &shape(&kind(), &values(v)).unwrap()).into_iter().map(|w| w.field).collect::<Vec<_>>();
    assert_eq!(found(json!({})), ["name"]);
    assert_eq!(found(json!({ "name": "A" })), [] as [&str; 0]);
    assert_eq!(found(json!({ "name": "A", "notice_days": 91, "change": "percent", "steps": [{}] })), ["notice_days", "percent", "steps.0.after"]);
    // A field that is not shown is not asked for.
    assert_eq!(found(json!({ "name": "A", "change": "set" })), [] as [&str; 0]);
    assert_eq!(found(json!({ "name": "A", "price": { "amount_minor": -1, "currency": "USD" } })), ["price"]);
    assert_eq!(found(json!({ "name": "A", "starts_on": "2030-02-01", "ends_on": "2030-01-01" })), ["ends_on"]);
    for (path, good) in [("opening-hours", true), ("clubs/harbour", true), ("Opening Hours", false), ("a--b", false), ("../x", false)] {
        assert_eq!(found(json!({ "name": "A", "path": path })).is_empty(), good, "{path}");
    }
    assert_eq!(found(json!({ "name": "A", "body": [{ "type": "text", "text": [{ "text": "Dear {member_name} of {planet}" }] }] })), ["body"]);
}

#[test]
fn only_safe_links_are_kept_and_html_is_escaped() {
    let text = |link: &str| json!({ "body": [{ "type": "text", "text": [{ "text": "here", "link": link }] }] });
    for bad in [
        "javascript:alert(1)",
        " JaVaScRiPt:alert(1)",
        "data:text/html,x",
        "//evil.example.com",
        "https://",
        "java\nscript:x",
        "/\\evil.example.com",
        "\u{1}javascript:x",
    ] {
        assert!(shape(&kind(), &values(text(bad))).is_err(), "{bad}");
    }
    for good in ["https://example.com/a?b=c", "/join", "mailto:hello@example.com", "tel:+12125550142"] {
        assert!(shape(&kind(), &values(text(good))).is_ok(), "{good}");
    }
    let id = Uuid::from_u128(7);
    let body = json!([
        { "type": "heading", "text": [{ "text": "Ada <script>" }] },
        { "type": "text", "text": [{ "text": "a & b", "bold": true, "link": "https://example.com/\"onclick=x" }] },
        { "type": "image", "image": id },
        // Never passes shape(), and is still not written if it got in some other way.
        { "type": "text", "text": [{ "text": "x", "link": "javascript:x" }] }
    ]);
    let written = html(&body, &|_| Some(("/i/7".into(), "A \"pool\"".into())));
    assert_eq!(
        written,
        "<h2>Ada &lt;script&gt;</h2><p><a href=\"https://example.com/&quot;onclick=x\"><strong>a &amp; b</strong></a></p><figure><img src=\"/i/7\" alt=\"A &quot;pool&quot;\"></figure><p>x</p>"
    );
}

#[test]
fn runs_that_look_the_same_are_joined_and_empty_paragraphs_dropped() {
    let v = shape(
        &kind(),
        &values(
            json!({ "body": [{ "type": "text", "text": [{ "text": "a" }, { "text": "b" }, { "text": "" }] }, { "type": "text", "text": [{ "text": " " }] }] }),
        ),
    )
    .unwrap();
    assert_eq!(v["body"], json!([{ "type": "text", "text": [{ "text": "ab" }] }]));
}

#[test]
fn a_change_reads_in_plain_words() {
    let club = Uuid::from_u128(1);
    let names = Names::from([(club, "Tidewater Harbour".into())]);
    let before =
        values(json!({ "name": "All Clubs", "notice_days": 30, "price": { "amount_minor": 18900, "currency": "USD" }, "change": "percent", "percent": 5 }));
    let after = values(
        json!({ "name": "All Clubs", "notice_days": 1, "price": { "amount_minor": 19900, "currency": "USD" }, "change": "set", "percent": 5, "clubs": [club], "path": "all-clubs" }),
    );
    let said: Vec<_> =
        changes(&kind(), Some(&before), &after, &names).into_iter().map(|c| (c.label, c.before.unwrap_or_default(), c.after.unwrap_or_default())).collect();
    let row = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
    assert_eq!(
        said,
        [
            row("Notice", "30 days", "1 day"),
            row("Price", "189.00 USD", "199.00 USD"),
            row("Change", "A percentage off", "A new price"),
            // Hidden now, so it no longer counts.
            row("Percentage", "5%", ""),
            row("Clubs", "Every club", "Tidewater Harbour"),
            row("Address", "", "/all-clubs"),
        ]
    );
}

#[test]
fn links_images_and_blanks_are_found_wherever_they_are() {
    let id = Uuid::from_u128(9);
    let v = values(json!({ "steps": [{ "after": 1 }, { "after": 2, "image": id }], "body": [{ "type": "image", "image": id }], "secret": "x" }));
    assert_eq!(pictures(&kind(), &v), [("body".to_string(), id), ("steps.1.image".to_string(), id)]);
    assert!(!kind().public_values(&v).contains_key("secret"));
    assert_eq!(fills("Dear {member_name}, {other} {", &|w| (w == "member_name").then(|| "Ada".into())), "Dear Ada, {other} {");
}
