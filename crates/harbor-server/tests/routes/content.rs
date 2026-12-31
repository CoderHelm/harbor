use serde_json::json;

use super::Asks::{Any, May, Nothing};
use super::Where::{Every, Its, Named};
use super::{NOBODY, Route, none};

pub fn routes() -> Vec<Route> {
    let read = "content.read";
    let write = "content.write";
    let publish = "content.publish";
    vec![
        ("listContentKinds", Any(&["content.read", "content.write"]), none()),
        ("listContent", May(read, Its), none()),
        ("pageContent", May(read, Its), none()),
        ("markContent", May(read, Its), none()),
        ("pagePrices", May(read, Its), none()),
        ("markPrices", May(read, Its), none()),
        ("pageRules", May(read, Its), none()),
        ("markRules", May(read, Its), none()),
        ("listProductPrices", May(read, Its), none()),
        ("pageClubHours", May(read, Its), none()),
        ("markClubHours", May(read, Its), none()),
        ("readContent", May(read, Its), none()),
        ("readContentHistory", May(read, Its), none()),
        ("listContentReviews", May(read, Its), none()),
        ("listContentDifferences", May(publish, Every), none()),
        ("seeContentDifference", May(publish, Every), none()),
        ("readContentCalendar", May(read, Its), json!("from=2030-01-01&to=2030-01-31")),
        ("checkContent", May(read, Its), none()),
        ("previewContent", May(read, Named), json!({ "club_id": NOBODY })),
        ("addContent", May(write, Its), json!({ "kind": "x" })),
        ("beginContentDraft", May(write, Its), none()),
        ("changeContentDraft", May(write, Its), none()),
        ("dropContentDraft", May(write, Its), none()),
        ("askContentReview", May(write, Its), none()),
        ("restoreContent", May(write, Its), json!({ "version_id": NOBODY })),
        ("answerContentReview", May(publish, Its), json!({ "approved": true })),
        ("publishContent", May(publish, Its), none()),
        ("callOffContent", May(publish, Its), json!({ "version_id": NOBODY })),
        ("listReleases", May(read, Its), none()),
        ("readRelease", May(read, Its), none()),
        ("addRelease", May(write, Its), json!({ "name": "Spring" })),
        ("changeRelease", May(write, Its), none()),
        ("publishRelease", May(publish, Its), none()),
        ("listPricesForNewMembers", May(read, Its), none()),
        ("readPricesForNewMembersStep", May(read, Its), none()),
        ("publishPricesForNewMembers", May(publish, Its), json!({ "prices": [] })),
        ("listImages", May(read, Its), none()),
        ("readImage", May(read, Its), none()),
        ("addImage", May(write, Its), json!({ "name": "pool.jpg", "size": 1, "alt": "A pool" })),
        ("finishImage", May(write, Its), none()),
        ("changeImage", May(write, Every), json!({ "alt": "A pool" })),
        ("listPublished", May(read, Its), none()),
        ("readPublished", May(read, Its), none()),
        ("readPublishedImage", Nothing, none()),
    ]
}
