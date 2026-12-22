//! Members, their families, blocks and companies.

#[rustfmt::skip]
pub const ROWS: &[super::Row] = &[
    ("person.created", "person add", "Added {person}", ""),
    ("person.updated", "person", "Changed the details of {person}", "[{*|changes}]"),
    ("person.merged", "person merge", "Made two records of {person} one", "[With a second record of {other}]"),
    ("note.added", "note person add", "Wrote a note about {person}", ""),
    ("household.started", "household add", "Started a household for {person}", "[{household}]"),
    ("household.renamed", "household", "Renamed the household of {person}", "[Was: {was.household}, now {household}]"),
    ("household.joined", "household add", "Added {with} to a household", "[{household}]"),
    ("household.left", "household take", "Took {with} out of a household", "[{household}]"),
    ("household.role_changed", "household", "Changed the place of {person} in the household", "[Now {role} in {household}]"),
    ("relationship.added", "rights household give", "Gave rights between {person} and {with}", "[{says}]"),
    ("relationship.changed", "rights household give take", "Changed the rights between {person} and {with}", "[{says}]"),
    ("relationship.ended", "rights household take end", "Ended the rights between {person} and {with}", "[{says}]"),
    ("block.added", "block", "Blocked {person}", "[{says}]"),
    ("block.lifted", "block lift", "Lifted the block of {person}", "[It was: {was.reason}]"),
    ("company.added", "company add", "Added the company {company}", ""),
    ("company.changed", "company", "Changed the company {company}", ""),
    ("company.agreed", "company add", "Wrote down an agreement with {company}", "[{agreement}]"),
    ("company.agreement_changed", "company", "Changed an agreement with {company}", "[{agreement}][, until {ends_on}]"),
    ("company.person_added", "company add", "Put {person} on the list of {company}", ""),
    ("company.list_added", "company add", "Put {count|n person} on the list of {company}", "[{already} there already]"),
    ("company.person_removed", "company take", "Took {person} off the list of {company}", ""),
    ("company.someone_removed", "company take", "Took someone off the list of {company}", ""),
    ("people.listed", "look person", "Went through the whole list of members", ""),
];
