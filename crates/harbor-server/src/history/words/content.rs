//! What a club sells and says: drafts, reviews, versions, releases and images.

#[rustfmt::skip]
pub const ROWS: &[super::Row] = &[
    ("content.started", "content plan add", "Started {thing}", ""),
    ("content.draft_started", "content plan", "Started a change to {thing}", ""),
    ("content.draft_changed", "content plan", "Changed the draft of {thing}", ""),
    ("content.draft_dropped", "content plan cancel take", "Deleted the draft of {thing}", ""),
    ("content.review_asked", "content plan", "Asked for a review of {thing}", "[{amount_minor|money}]"),
    ("content.approved", "content plan approve", "Approved {thing}", "[{amount_minor|money}]"),
    ("content.sent_back", "content plan", "Sent {thing} back to be changed", "[{amount_minor|money}]"),
    ("content.published", "content plan publish", "Published {thing}", "[From {starts_on}][, {amount_minor|money}]"),
    ("content.taken_away", "content plan publish take", "Published the end of {thing}", "[From {starts_on}]"),
    ("content.called_off", "content plan cancel", "Cancelled version {number} of {thing} before its day", "[It was to start {starts_on}]"),
    ("content.brought_back", "content plan undo", "Brought version {number} of {thing} back as a draft", "[{amount_minor|money}]"),
    ("content.difference_seen", "content plan", "Reviewed a difference in {thing}", ""),
    ("release.started", "content plan add", "Started the release {title}", "[Goes out {starts_on}]"),
    ("release.changed", "content plan", "Changed the release {title}", "[Goes out {starts_on}][ | Was called {was.title}][ | Added {added|n record}][ | Removed {removed|n record}]"),
    ("release.published", "content plan publish", "Published the release {title}", "[{count|n record}][, from {starts_on}]"),
    ("price.taken_from_members", "content plan price", "Started a price for new members from what members pay", "[{title}]"),
    ("prices.published_together", "content plan price publish", "Published {count|n price} for new members", ""),
    ("image.added", "content image add", "Added the image {title}", ""),
    ("image.described", "content image", "Changed the description of an image", "[{was.alt}, now {alt}]"),
];
