//! Members open Harbor at another address than staff. Each address has a program of its own, which knows whose it is from
//! its own setting and never from a request, and answers only what belongs there. Everything else is an address it does
//! not have.

use std::str::FromStr;

use axum::Extension;
use axum::extract::{Request, State};
use axum::http::Uri;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::app::App;
use crate::developer::{open, parts};
use crate::error::Error;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Staff,
    Members,
}

impl FromStr for Side {
    type Err = String;
    fn from_str(said: &str) -> Result<Self, String> {
        match said {
            "" | "staff" => Ok(Self::Staff),
            "members" => Ok(Self::Members),
            _ => Err(format!("the side is staff or members, and not {said:?}")),
        }
    }
}

/// What members, their websites and their apps come to.
const MEMBERS: &[&str] = &["/.well-known/oauth-authorization-server", "/elements", "/v1/me", "/v1/oauth", "/v1/pages", "/v1/public"];

/// What staff, their programs and payment providers come to.
const STAFF: &[&str] = &[
    "/v1/activities",
    "/v1/activity-groups",
    "/v1/appointments",
    "/v1/apps",
    "/v1/audit-log",
    "/v1/billing",
    "/v1/blocks",
    "/v1/booking-rules",
    "/v1/bookings",
    "/v1/clubs",
    "/v1/companies",
    "/v1/company-agreements",
    "/v1/company-people",
    "/v1/content",
    "/v1/cover",
    "/v1/email-changes",
    "/v1/emails-to-confirm",
    "/v1/endless-freezes",
    "/v1/enrolments",
    "/v1/exports",
    "/v1/feeds",
    "/v1/games",
    "/v1/health",
    "/v1/help",
    "/v1/household-people",
    "/v1/households",
    "/v1/imports",
    "/v1/instructor-away",
    "/v1/instructor-qualifications",
    "/v1/instructors",
    "/v1/invoices",
    "/v1/keys",
    "/v1/levels",
    "/v1/member-sign-in",
    "/v1/membership-changes",
    "/v1/membership-choices",
    "/v1/memberships",
    "/v1/moves",
    "/v1/my-day",
    "/v1/old-payments",
    "/v1/overview",
    "/v1/payments",
    "/v1/payroll",
    "/v1/payroll.csv",
    "/v1/people",
    "/v1/plans",
    "/v1/price-increases",
    "/v1/programs",
    "/v1/published",
    "/v1/qualifications",
    "/v1/ready",
    "/v1/relationships",
    "/v1/rentals",
    "/v1/reports",
    "/v1/roles",
    "/v1/run-by",
    "/v1/schedule",
    "/v1/seasons",
    "/v1/session",
    "/v1/sign-in",
    "/v1/spaces",
    "/v1/staff",
    "/v1/switch-exceptions",
    "/v1/team-members",
    "/v1/teams",
    "/v1/terminals",
    "/v1/updates",
];

/// A link to save a card or to pay is made for the members' address. One made before there was such an address still works
/// at the other. Pictures of what is published are on a club's website, which may point at either. Each side describes only its own routes.
const BOTH: &[&str] = &["/v1/method-links", "/v1/openapi.json", "/v1/published/images", "/v1/reference"];

impl Side {
    /// Whose this is. `None` when nobody said, and then neither side answers it.
    pub fn of(path: &str) -> Option<&'static [Side]> {
        let one = |areas: &[&str]| areas.iter().any(|area| path.strip_prefix(area).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
        if one(BOTH) {
            Some(&[Side::Staff, Side::Members])
        } else if one(MEMBERS) {
            Some(&[Side::Members])
        } else {
            one(STAFF).then_some(&[Side::Staff])
        }
    }

    /// Where this side leaves work for another function: `jobs`, `payments/asks` or `directory/requests`. Members have a
    /// place of their own in each, and whoever reads it does only what members can ask for.
    pub fn leaves_in(self, folder: &str) -> String {
        match self {
            Side::Staff => folder.into(),
            Side::Members => format!("{folder}/members"),
        }
    }

    /// Who left this file.
    pub fn left(folder: &str, key: &str) -> Side {
        let its = key.strip_prefix(folder).and_then(|k| k.strip_prefix("/members/")).is_some();
        if its { Side::Members } else { Side::Staff }
    }

    pub fn answers(self, path: &str) -> bool {
        Self::of(path).is_some_and(|sides| sides.contains(&self))
    }
}

/// What an address says that Harbor does not have.
pub(crate) fn nowhere(parts: Option<Extension<parts::Shared>>, side: Side, uri: &Uri) -> Response {
    if uri.path().starts_with("/v1/") { Error::not_found("page").into_response() } else { crate::web::page(parts, side, uri) }
}

/// Stands before everything else, so that nothing about a token, a method or another website tells that there is more.
pub async fn stand(State(app): State<App>, parts: Option<Extension<parts::Shared>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !app.side.answers(path) {
        return nowhere(parts, app.side, request.uri());
    }
    if open::is_for_members(path) {
        match open::is_on(&app).await {
            Ok(true) => {}
            Ok(false) => return nowhere(parts, app.side, request.uri()),
            Err(e) => return e.into_response(),
        }
    }
    next.run(request).await
}

/// Whether a request came through the edge of this side. Each side's edge has a key of its own.
pub fn through_the_edge(sent: Option<&[u8]>, key: &str) -> bool {
    !key.is_empty() && sent == Some(key.as_bytes())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_side_is_named_exactly_or_harbor_does_not_start() {
        assert_eq!("".parse(), Ok(Side::Staff));
        assert_eq!("staff".parse(), Ok(Side::Staff));
        assert_eq!("members".parse(), Ok(Side::Members));
        for wrong in ["Members", "both", "member", " staff", "*"] {
            assert!(wrong.parse::<Side>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_key_of_one_edge_opens_nothing_at_the_other() {
        let (staff, members) = ("key-of-staff", "key-of-members");
        assert!(through_the_edge(Some(staff.as_bytes()), staff) && through_the_edge(Some(members.as_bytes()), members));
        assert!(!through_the_edge(Some(staff.as_bytes()), members) && !through_the_edge(Some(members.as_bytes()), staff));
        assert!(!through_the_edge(None, staff));
        // A key that was never set is no key.
        assert!(!through_the_edge(Some(b""), "") && !through_the_edge(None, ""));
    }

    #[test]
    fn what_members_leave_is_told_apart() {
        for folder in ["jobs", "payments/asks", "directory/requests"] {
            for side in [Side::Staff, Side::Members] {
                assert_eq!(Side::left(folder, &format!("{}/1.json", side.leaves_in(folder))), side);
            }
            assert_eq!(Side::left(folder, &format!("{folder}/members.json")), Side::Staff);
        }
    }

    #[test]
    fn a_name_that_only_begins_the_same_is_another_address() {
        assert_eq!(Side::of("/v1/me"), Some(&[Side::Members][..]));
        assert_eq!(Side::of("/v1/me/bookings"), Some(&[Side::Members][..]));
        assert_eq!(Side::of("/v1/published"), Some(&[Side::Staff][..]));
        assert!(Side::Members.answers("/v1/published/images/1/320") && !Side::Members.answers("/v1/published/1"));
        for nobodys in ["/v1/mean", "/v1/memb", "/v1/ME", "/v1/%6de", "//v1/me", "/v1//me", "/v1", "/", "/v1/staffs", "/v1/", ""] {
            assert_eq!(Side::of(nobodys), None, "{nobodys}");
        }
    }

    #[test]
    fn every_route_is_somebodys() {
        let spec = crate::app::openapi();
        let nobodys: Vec<_> = spec.paths.paths.keys().filter(|path| Side::of(path).is_none()).collect();
        assert!(nobodys.is_empty(), "say in src/side.rs whether members or staff come to these: {nobodys:?}");
        let unused: Vec<_> = MEMBERS.iter().chain(STAFF).filter(|area| !spec.paths.paths.keys().any(|p| p.starts_with(**area))).collect();
        assert!(unused.iter().all(|area| ["/elements", "/v1/pages"].contains(area)), "nothing is at these any more: {unused:?}");
        let twice: Vec<_> = MEMBERS.iter().filter(|area| STAFF.contains(area) || BOTH.contains(area)).collect();
        assert!(twice.is_empty(), "{twice:?}");
    }
}
