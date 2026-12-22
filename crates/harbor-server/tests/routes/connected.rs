use serde_json::json;

use super::Asks::May;
use super::Where::Its;
use super::{Route, none};

pub fn routes() -> Vec<Route> {
    let doors = json!({ "door_ms": 1200, "fresh_minutes": 10, "copy_hours": 48, "without_answer": "copy" });
    vec![
        ("readClubFront", May("imports.run", Its), none()),
        ("saveClubFront", May("imports.run", Its), json!({ "areas": [], "doors": doors })),
        ("listCompared", May("imports.run", Its), none()),
        ("lookAtDifference", May("imports.run", Its), json!({ "note": "x" })),
        ("listRequests", May("desk.use", Its), none()),
        ("readRequest", May("desk.use", Its), none()),
        ("toldAboutRequest", May("desk.use", Its), none()),
        ("settleRequest", May("desk.use", Its), json!({ "done": true, "note": "x" })),
    ]
}
