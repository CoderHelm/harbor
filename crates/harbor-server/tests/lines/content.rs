use chrono::{Days, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use super::common::Browser;
use super::{Walk, id};

pub async fn walk(w: &mut Walk) {
    let text = |words: &str| json!([{ "type": "text", "text": [{ "text": words }] }]);
    let page = |title: &str, path: &str| json!({ "kind": "page", "values": { "title": title, "path": path, "body": text("Six to ten.") } });
    let hours = id(&w.does("addContent", &[], page("Hours", "hours")).await);
    w.does("askContentReview", &[&hours], json!({ "note": "New for the summer" })).await;
    let second = Browser::staff(&w.app, "second@example.com", &[("Administrator", None)]).await;
    w.does_as(&second, "answerContentReview", &[&hours], json!({ "approved": false, "note": "Say which door" })).await;
    w.does_as(&second, "answerContentReview", &[&hours], json!({ "approved": true })).await;
    w.does("publishContent", &[&hours], json!({})).await;
    let first = w.sql(&format!("SELECT id::text FROM catalog.version WHERE item_id = '{hours}'")).await;

    // A change for a later day, called off once and then let through.
    let later = Utc::now().date_naive() + Days::new(20);
    w.does("beginContentDraft", &[&hours], Value::Null).await;
    rest(w, &hours).await;
    w.does("changeContentDraft", &[&hours], json!({ "values": { "title": "Opening hours", "body": text("Six to eleven.") } })).await;
    w.does("publishContent", &[&hours], json!({ "starts_on": later })).await;
    let newest = format!("SELECT id::text FROM catalog.version WHERE item_id = '{hours}' ORDER BY number DESC LIMIT 1");
    let planned = w.sql(&newest).await;
    w.does("callOffContent", &[&hours], json!({ "version_id": planned })).await;
    w.does("restoreContent", &[&hours], json!({ "version_id": first })).await;
    w.does("publishContent", &[&hours], json!({ "starts_on": later })).await;
    w.sql("UPDATE catalog.due SET starts_on = '2020-01-01' RETURNING version_id::text").await;
    let last = w.last().await;
    harbor::content::arrive(&w.app).await.unwrap();
    w.look("the day of a page", last).await;
    w.does("beginContentDraft", &[&hours], Value::Null).await;
    w.does("dropContentDraft", &[&hours], Value::Null).await;

    let (pool, court) = (id(&w.does("addContent", &[], page("Pool", "pool")).await), id(&w.does("addContent", &[], page("Court", "court")).await));
    let release = id(&w.does("addRelease", &[], json!({ "name": "Spring", "add": [pool] })).await);
    w.does("changeRelease", &[&release], json!({ "name": "Summer", "starts_on": later, "add": [court] })).await;
    w.does("publishRelease", &[&release], Value::Null).await;
    image(w).await;
}

/// Lets the sitting of whoever wrote last be over. Within one, the first line stands for what follows.
async fn rest(w: &Walk, item: &str) {
    w.sql(&format!("UPDATE catalog.draft SET updated_at = now() - interval '1 hour' WHERE item_id = '{item}' RETURNING title")).await;
}

async fn image(w: &mut Walk) {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(400, 200, image::Rgb([12, 90, 90])).write_to(&mut out, image::ImageFormat::Png).unwrap();
    let bytes = out.into_inner();
    let sent = w.admin.post("/v1/content/images", json!({ "name": "pool.png", "size": bytes.len(), "alt": "The pool" })).await;
    let image: Uuid = id(&sent.body).parse().unwrap();
    w.app.files.put(&format!("images/incoming/{image}"), bytes).await.unwrap();
    w.does("finishImage", &[&image.to_string()], Value::Null).await;
    w.does("changeImage", &[&image.to_string()], json!({ "alt": "The pool in the morning" })).await;
}
