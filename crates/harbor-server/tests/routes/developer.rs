use serde_json::json;

use super::Asks::{ItsOwnKey, May, Nothing};
use super::Where::{Every, Its};
use super::{Route, none, person};

pub fn routes() -> Vec<Route> {
    vec![
        ("listApps", May("settings.manage", Every), none()),
        ("addApp", person(May("settings.manage", Every)), json!({ "name": "X" })),
        ("changeApp", person(May("settings.manage", Every)), json!({ "name": "X" })),
        ("endApp", person(May("settings.manage", Every)), none()),
        ("listMemberSignIns", May("people.read", Its), none()),
        ("endMemberSignIns", May("people.write", Its), none()),
        ("sayAdult", person(May("people.write", Its)), json!({ "adult": true, "how": "x" })),
        ("authorizeMember", Nothing, none()),
        ("makeMemberTokens", Nothing, none()),
        ("signMemberOut", Nothing, none()),
        ("listPublicClubs", ItsOwnKey, none()),
        ("listPublicPlans", ItsOwnKey, none()),
        ("readPublicSchedule", ItsOwnKey, none()),
        ("readMe", ItsOwnKey, none()),
        ("changeMe", ItsOwnKey, none()),
        ("readMyHousehold", ItsOwnKey, none()),
        ("listMySessions", ItsOwnKey, none()),
        ("endMySession", ItsOwnKey, none()),
        ("listMyBookings", ItsOwnKey, none()),
        ("bookClass", ItsOwnKey, none()),
        ("cancelMyBooking", ItsOwnKey, none()),
        ("listMyDocuments", ItsOwnKey, none()),
        ("makeMySignLink", ItsOwnKey, none()),
        ("readMyBalance", ItsOwnKey, none()),
        ("listMyReceipts", ItsOwnKey, none()),
        ("makeMyPaymentPage", ItsOwnKey, none()),
        ("listMyMemberships", ItsOwnKey, none()),
        ("quoteMembership", ItsOwnKey, none()),
        ("joinPlan", ItsOwnKey, none()),
        ("readMembershipOptions", ItsOwnKey, none()),
        ("previewMyChange", ItsOwnKey, none()),
        ("changeMyMembership", ItsOwnKey, none()),
        ("downloadMyDocument", ItsOwnKey, none()),
        ("listMyClasses", ItsOwnKey, none()),
        ("listMyClubs", ItsOwnKey, none()),
        ("listMyMessages", ItsOwnKey, none()),
        ("listMySignedDocuments", ItsOwnKey, none()),
        ("listMyUsualClasses", ItsOwnKey, none()),
        ("readMyClassCover", ItsOwnKey, none()),
        ("readMyClubToday", ItsOwnKey, none()),
        ("readMyEntryCode", ItsOwnKey, none()),
        ("readMyReceipt", ItsOwnKey, none()),
    ]
}
