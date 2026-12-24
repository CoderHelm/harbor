use serde_json::json;

use super::Asks::{Any, May};
use super::Where::{Every, Its, Named};
use super::{NOBODY, Route, none, person};

pub fn routes() -> Vec<Route> {
    let sell = || json!({ "plan_id": NOBODY, "club_id": NOBODY, "holder_id": NOBODY, "payer_id": NOBODY, "reason": "x" });
    let company = || json!({ "name": "x" });
    let rise = json!({ "plan_id": NOBODY, "club_id": NOBODY, "effective_on": "2030-01-07", "how": "to", "amount": 100, "reason": "x" });
    let other = "0190a000-0000-7000-8000-000000000001";
    vec![
        ("previewMembership", May("memberships.sell", Named), sell()),
        ("joinMembership", May("memberships.sell", Named), sell()),
        ("readMembership", May("memberships.read", Its), none()),
        ("listFreezeWays", May("memberships.read", Its), none()),
        ("previewMembershipChange", May("memberships.write", Its), json!({ "kind": "cancel" })),
        ("changeMembership", May("memberships.write", Its), json!({ "kind": "cancel", "reason": "x" })),
        ("listMembershipExceptions", May("memberships.read", Its), none()),
        ("answerMembershipException", person(May("memberships.except", Its)), json!({ "approved": true })),
        ("undoMembershipChange", Any(&["memberships.sell", "memberships.write"]), none()),
        ("listUpcomingChanges", May("memberships.read", Its), none()),
        ("listEndlessFreezes", May("memberships.read", Its), none()),
        ("readMembershipChoices", May("memberships.read", Its), none()),
        ("readPersonMemberships", May("memberships.read", Its), none()),
        // It needs people.read as well, which everyone in the test holds.
        ("readTimeline", May("memberships.read", Its), none()),
        ("draftPriceIncrease", May("memberships.write", Named), rise),
        ("listPriceIncreases", May("memberships.read", Its), none()),
        ("readPriceIncrease", May("memberships.read", Its), none()),
        ("listPriceIncreaseMembers", May("memberships.read", Its), none()),
        ("leaveOutOfPriceIncrease", May("memberships.write", Its), json!({ "membership_id": NOBODY, "left_out": true })),
        ("commitPriceIncrease", May("memberships.write", Its), none()),
        ("dropPriceIncrease", May("memberships.write", Its), none()),
        ("readFamily", May("people.read", Its), none()),
        ("startHousehold", May("people.write", Its), json!({ "name": "x", "person_id": NOBODY })),
        ("renameHousehold", May("people.write", Its), json!({ "name": "x" })),
        ("addToHousehold", May("people.write", Its), json!({ "person_id": NOBODY, "role": "child" })),
        ("changeHouseholdRole", May("people.write", Its), json!({ "role": "child" })),
        ("leaveHousehold", May("people.write", Its), none()),
        ("addRelationship", May("people.write", Its), json!({ "from_person_id": NOBODY, "to_person_id": other, "kind": "x" })),
        ("changeRelationship", May("people.write", Its), json!({ "rights": ["book_for"] })),
        ("endRelationship", May("people.write", Its), none()),
        ("blockPerson", May("people.write", Named), json!({ "scope": ["enter"], "reason": "x", "club_id": NOBODY })),
        ("liftBlock", May("people.write", Its), none()),
        // A merge moves what someone has at every club.
        ("comparePeople", May("people.write", Every), none()),
        ("mergePeople", May("people.write", Every), json!({ "other_id": other, "other_version": 1, "reason": "x" })),
        // A company belongs to every club. Someone at one club reads it with their own people on its list.
        ("listCompanies", May("people.read", Its), none()),
        ("readCompany", May("people.read", Its), none()),
        ("addCompany", May("people.write", Every), company()),
        ("changeCompany", May("people.write", Every), company()),
        ("addAgreement", person(May("people.write", Every)), json!({ "name": "x", "who_qualifies": "x", "basis_points": 5000, "starts_on": "2030-01-07" })),
        ("changeAgreement", May("people.write", Every), json!({ "who_qualifies": "x", "family_allowed": 0 })),
        ("addEmployees", May("people.write", Every), json!({ "people": [{ "name": "x" }] })),
        ("removeEmployee", May("people.write", Every), none()),
    ]
}
