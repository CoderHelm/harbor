use serde_json::json;

use super::Asks::{Any, Both, May};
use super::Where::{Every, Its, Named};
use super::{NOBODY, Route, none, person};

pub fn routes() -> Vec<Route> {
    let sell = || json!({ "plan_id": NOBODY, "club_id": NOBODY, "holder_id": NOBODY, "payer_id": NOBODY, "reason": "x" });
    let company = || json!({ "name": "x" });
    let rise = json!({ "plan_id": NOBODY, "club_id": NOBODY, "effective_on": "2030-01-07", "how": "to", "amount": 100, "reason": "x" });
    let other = "0190a000-0000-7000-8000-000000000001";
    let money = &["memberships.write", "billing.read"];
    vec![
        ("previewMembership", May("memberships.read", Named), sell()),
        ("listPlansForSale", Any(&["memberships.read", "memberships.sell", "memberships.write"]), json!(format!("club_id={NOBODY}"))),
        ("joinMembership", person(May("memberships.sell", Named)), sell()),
        ("readMembership", May("memberships.read", Its), none()),
        ("listFreezeWays", May("memberships.read", Its), none()),
        ("previewMembershipChange", May("memberships.read", Its), json!({ "kind": "cancel" })),
        ("changeMembership", person(May("memberships.write", Its)), json!({ "kind": "cancel", "reason": "x" })),
        ("undoMembershipChange", person(Any(&["memberships.sell", "memberships.write"])), none()),
        ("previewUndo", May("memberships.read", Its), none()),
        // This needs memberships.read as well, which everyone in the test holds.
        ("listMembershipExceptions", Any(&["memberships.write", "memberships.except", "billing.read"]), none()),
        ("answerMembershipException", person(May("memberships.except", Its)), json!({ "approved": true })),
        ("listEndlessFreezes", May("memberships.read", Its), none()),
        ("readMembershipChoices", May("memberships.read", Its), none()),
        ("readPersonMemberships", May("memberships.read", Its), none()),
        // It needs people.read as well, which everyone in the test holds.
        ("readTimeline", May("memberships.read", Its), none()),
        ("draftPriceIncrease", person(May("memberships.write", Named)), rise),
        // These need memberships.read as well, which everyone in the test holds.
        ("listPriceIncreases", Any(money), none()),
        ("pagePriceIncreases", Any(money), none()),
        ("markPriceIncreases", Any(money), none()),
        ("listUpcomingChanges", Any(money), none()),
        ("pageUpcomingChanges", Any(money), none()),
        ("markUpcomingChanges", Any(money), none()),
        ("readPriceIncrease", Any(money), none()),
        ("listPriceIncreaseMembers", Any(money), none()),
        ("leaveOutOfPriceIncrease", person(May("memberships.write", Its)), json!({ "membership_id": NOBODY, "left_out": true })),
        ("commitPriceIncrease", person(May("memberships.write", Its)), none()),
        ("dropPriceIncrease", person(May("memberships.write", Its)), none()),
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
        ("mergePeople", person(May("people.write", Every)), json!({ "other_id": other, "other_version": 1, "reason": "x" })),
        // A company belongs to every club. Someone at one club reads it with their own people on its list.
        ("listCompanyAgreements", May("people.read", Its), none()),
        ("listCompanies", Any(money), none()),
        ("pageCompanies", Any(money), none()),
        ("markCompanies", Any(money), none()),
        ("findCompany", Any(money), none()),
        ("readCompany", Any(money), none()),
        ("addCompany", person(Both("people.write", "memberships.write")), company()),
        ("changeCompany", person(Both("people.write", "memberships.write")), company()),
        ("listCompanyContacts", Any(money), none()),
        ("addCompanyContact", person(Both("people.write", "memberships.write")), json!({ "person_id": NOBODY, "roles": ["books"] })),
        ("changeCompanyContact", person(Both("people.write", "memberships.write")), json!({ "roles": ["books"] })),
        ("endCompanyContact", person(Both("people.write", "memberships.write")), none()),
        (
            "addAgreement",
            person(Both("people.write", "memberships.write")),
            json!({ "name": "x", "who_qualifies": "x", "basis_points": 5000, "starts_on": "2030-01-07" }),
        ),
        ("changeAgreement", person(Both("people.write", "memberships.write")), json!({ "who_qualifies": "x", "family_allowed": 0 })),
        ("addEmployees", person(Both("people.write", "memberships.write")), json!({ "people": [{ "name": "x" }] })),
        ("removeEmployee", person(Both("people.write", "memberships.write")), none()),
    ]
}
