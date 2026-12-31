use serde_json::json;

use super::Asks::May;
use super::Where::{Every, Its};
use super::{Route, none, person};

pub fn routes() -> Vec<Route> {
    let doors = json!({ "door_ms": 1200, "fresh_minutes": 10, "copy_hours": 48, "without_answer": "desk" });
    vec![
        ("readClubFront", May("imports.run", Its), none()),
        ("saveClubFront", May("imports.run", Its), json!({ "areas": [], "doors": doors })),
        ("listClubMatches", May("imports.run", Every), none()),
        ("saveClubMatches", May("imports.run", Every), json!({ "clubs": [] })),
        ("connectClubs", person(May("imports.run", Every)), json!({ "switch_on": "2030-01-31" })),
        ("listCompared", May("imports.run", Its), none()),
        ("lookAtDifference", person(May("imports.run", Its)), json!({ "note": "x" })),
        ("listRequests", May("desk.use", Its), none()),
        ("readRequest", May("desk.use", Its), none()),
        ("toldAboutRequest", person(May("desk.use", Its)), none()),
        ("settleRequest", person(May("desk.use", Its)), json!({ "done": true, "note": "x" })),
    ]
}
