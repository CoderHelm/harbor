use serde_json::json;

use super::Asks::{Any, May};
use super::Where::{Every, Its};
use super::{Route, none};

/// Moving a club reaches what every club shares, so all of it takes the permission at every club.
pub fn routes() -> Vec<Route> {
    vec![
        ("listFeeds", May("imports.run", Every), none()),
        ("saveFeed", May("imports.run", Every), json!({"every_minutes": 1, "full_every_days": 1, "shrink_percent": 1, "stopped": true})),
        ("listDeliveries", May("imports.run", Every), none()),
        ("makeDeliveryKey", May("imports.run", Every), none()),
        // A key made for the source is enough as well, and only for that source.
        ("nextDelivery", May("imports.run", Every), none()),
        ("sayNobodyShares", May("imports.run", Every), json!({"name": "x"})),
        ("listMoves", May("imports.run", Every), none()),
        ("startMove", May("imports.run", Every), json!({"name": "x", "size": "x", "switch_on": "2030-01-07", "billing_day": 1})),
        ("moveExample", May("imports.run", Every), none()),
        ("readMove", May("imports.run", Every), none()),
        ("changeMove", May("imports.run", Every), json!({"name": "x", "size": "x", "switch_on": "2030-01-07", "billing_day": 1})),
        ("readAsks", May("imports.run", Every), none()),
        ("saveAsk", May("imports.run", Every), json!({"state": "x"})),
        ("settleChangeBack", May("people.write", Every), json!({"state": "x"})),
        ("listMoveClasses", May("schedule.read", Every), none()),
        ("closeMove", May("settings.manage", Every), json!({"reason": "x"})),
        ("listMoveDays", May("imports.run", Every), none()),
        ("lookAtDay", May("imports.run", Every), none()),
        ("dropMove", May("settings.manage", Every), json!({"reason": "x"})),
        ("freezeMove", May("imports.run", Every), json!({"frozen": true})),
        ("passGateOver", May("settings.manage", Every), json!({"reason": "x"})),
        ("keepGate", May("settings.manage", Every), none()),
        ("listIncomingChanges", May("people.read", Every), none()),
        ("settleIncomingChange", May("people.write", Every), none()),
        ("listOpenParts", May("billing.read", Every), none()),
        ("billOpenPart", May("billing.write", Every), json!({"not_billed_elsewhere": true})),
        ("waiveOpenPart", May("billing.write", Every), json!({"reason": "x"})),
        ("listMovePayers", May("billing.read", Every), none()),
        ("whoComesAlong", May("imports.run", Every), none()),
        ("movePlanFile", May("imports.run", Every), none()),
        ("listBillingProofs", May("billing.read", Every), none()),
        ("addBillingProof", May("billing.write", Every), json!({"month": "2030-01-07", "file_name": "x", "csv": "x"})),
        // What the reason is about decides which of the two, at every club.
        ("addMoveReason", Any(&["imports.run", "billing.write"]), json!({"about": "x", "key": "x", "reason": "x"})),
        ("listRefused", May("imports.run", Every), none()),
        ("readSample", May("people.read", Every), none()),
        ("pickSample", May("imports.run", Every), none()),
        ("markSample", May("people.write", Every), json!({"state": "x"})),
        ("readRunSheet", May("imports.run", Every), none()),
        ("addSheetLine", May("imports.run", Every), json!({"title": "x", "day": "2030-01-07", "starts_at": "x", "minutes": 1})),
        ("runSheetFile", May("imports.run", Every), none()),
        ("changeSheetLine", May("imports.run", Every), json!({"title": "x", "day": "2030-01-07", "starts_at": "x", "minutes": 1})),
        ("listDeskStaff", May("imports.run", Every), none()),
        ("saveDeskStaff", May("imports.run", Every), json!([])),
        ("switchToHarbor", May("imports.run", Every), json!({"what": "x"})),
        ("switchBack", May("imports.run", Every), json!({"reason": "x"})),
        ("listBilledByHarbor", May("billing.read", Every), none()),
        ("billedByHarborFile", May("billing.read", Every), none()),
        ("listChangesBack", May("people.read", Every), none()),
        ("changesBackList", May("people.read", Every), none()),
        ("changesBackFile", May("export.read", Every), none()),
        ("confirmOffBilling", May("billing.write", Every), json!({"payers": 1})),
        ("listPayersToTakeOff", May("billing.read", Every), none()),
        ("payersToTakeOffFile", May("billing.read", Every), none()),
        ("listSharedBills", May("billing.read", Every), none()),
        ("sharedBillsFile", May("billing.read", Every), none()),
        ("stopSwitch", May("imports.run", Every), none()),
        ("listPayersApart", May("billing.read", Every), none()),
        ("listUnbilled", May("billing.read", Every), none()),
        ("sayWhoBilled", May("billing.write", Every), json!({"memberships": [], "reason": "x"})),
        // Who runs a club is shown to whoever works there.
        ("listRunBy", May("people.read", Its), none()),
    ]
}
