use serde_json::json;

use super::common::club::{ADA, BEN, CAM, DOT, NORTH, day};
use super::{Walk, id};

pub async fn walk(w: &mut Walk) {
    let wren = w.does("addPerson", &[], json!({ "first_name": "Wren", "last_name": "Holt", "email": "wren@example.com", "home_club_id": NORTH })).await;
    let wren = id(&wren);
    w.does("changePerson", &[&wren], json!({ "last_name": "Holt Reed", "birth_date": "1990-02-03" })).await;
    w.does("addNote", &[&wren], json!({ "body": "Prefers a call to an email." })).await;
    let block = w.does("blockPerson", &[&wren], json!({ "scope": ["book"], "reason": "Left the pool gate open" })).await;
    w.does("liftBlock", &[&id(&block)], json!({})).await;

    let home = w.does("startHousehold", &[], json!({ "name": "Moss family", "person_id": ADA })).await;
    let home = id(&home);
    w.does("renameHousehold", &[&home], json!({ "name": "Moss" })).await;
    w.does("addToHousehold", &[&home], json!({ "person_id": BEN, "role": "partner" })).await;
    let ben = w.sql(&format!("SELECT id::text FROM people.household_member WHERE person_id = '{BEN}'")).await;
    w.does("changeHouseholdRole", &[&ben], json!({ "role": "other" })).await;
    w.does("leaveHousehold", &[&ben], json!({})).await;

    let kind = w.admin.get(&format!("/v1/people/{ADA}/family")).await.body["kinds"][0]["code"].clone();
    let tie = w.does("addRelationship", &[], json!({ "from_person_id": ADA, "to_person_id": DOT, "kind": kind, "rights": ["view"] })).await;
    w.does("changeRelationship", &[&id(&tie)], json!({ "rights": ["view", "sign_for"] })).await;
    w.does("endRelationship", &[&id(&tie)], json!({})).await;

    let company = w.does("addCompany", &[], json!({ "name": "Gull Boatyard" })).await;
    let company = id(&company);
    w.does("changeCompany", &[&company], json!({ "name": "Gull Boatyard and Sons" })).await;
    w.does("changeCompanyBilling", &[&company], json!({ "bill_email": "bills@example.com" })).await;
    let deal = json!({ "name": "Staff offer", "who_qualifies": "Everyone", "basis_points": 5000, "family_allowed": 1, "starts_on": day(-5) });
    w.does("addAgreement", &[&company], deal).await;
    let deal = w.sql("SELECT id::text FROM people.company_agreement").await;
    w.does("changeAgreement", &[&deal], json!({ "who_qualifies": "Payroll", "family_allowed": 1 })).await;
    w.does(
        "addEmployees",
        &[&company],
        json!({ "people": [{ "person_id": ADA }, { "person_id": CAM }, { "name": "Someone New", "email": "new@example.com" }] }),
    )
    .await;
    let there = w.sql(&format!("SELECT id::text FROM people.company_employee WHERE person_id = '{CAM}'")).await;
    w.does("removeEmployee", &[&there], json!({})).await;

    let twice = w.does("addPerson", &[], json!({ "first_name": "Wren", "last_name": "Holt" })).await;
    w.does("mergePeople", &[&wren], json!({ "other_id": id(&twice), "other_version": 1, "reason": "Signed up twice" })).await;
}
