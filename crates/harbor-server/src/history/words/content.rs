//! What a club sells and says: drafts, reviews, versions, releases and images.

#[rustfmt::skip]
pub const ROWS: &[super::Row] = &[
    ("content.started", "content plan add", "Began to write {thing}", ""),
    ("content.draft_started", "content plan", "Began a change to {thing}", ""),
    ("content.draft_changed", "content plan", "Changed the draft of {thing}", "[{changed}]"),
    ("content.draft_dropped", "content plan cancel take", "Threw away the draft of {thing}", ""),
    ("content.review_asked", "content plan", "Asked for a review of {thing}", "[{amount_minor|money}]"),
    ("content.approved", "content plan approve", "Approved {thing}", "[{amount_minor|money}]"),
    ("content.sent_back", "content plan", "Sent {thing} back to be changed", "[{amount_minor|money}]"),
    ("content.published", "content plan publish", "Published {thing}", "[From {starts_on}][, {amount_minor|money}][ | {changed}]"),
    ("content.taken_away", "content plan publish take", "Published that {thing} goes away", "[From {starts_on}]"),
    ("content.in_effect", "content plan", "Put {thing} into effect", "[At {at}][, {amount_minor|money}]"),
    ("content.in_effect:gone", "content plan take", "Took {thing} away on the day that was set", "[At {at}]"),
    ("content.called_off", "content plan cancel", "Called off version {number} of {thing} before its day", "[It was to start {starts_on}]"),
    ("content.brought_back", "content plan undo", "Brought version {number} of {thing} back as a draft", "[{amount_minor|money}]"),
    ("release.started", "content plan add", "Began the release {title}", "[Goes out {starts_on}]"),
    ("release.changed", "content plan", "Changed the release {title}", "[Goes out {starts_on}][ | Was called {was.title}][ | Was to go out {was.starts_on}][ | {added|n record} put in][ | {removed|n record} taken out]"),
    ("release.published", "content plan publish", "Published the release {title}", "{count|n record}[, from {starts_on}]"),
    ("image.added", "content image add", "Added the image {title}", ""),
    ("image.described", "content image", "Changed the words for the image {title}", "[Was: {was.alt}][ | Now: {alt}]"),
];
