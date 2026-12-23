use super::Purpose::{Classes, Club, Staff};
use super::{End, Held, PERSON, held};

pub const HELD: &[Held] = &[
    held("bookings.booking", "Classes they booked, came to or missed", Classes)
        .of(PERSON)
        .see("booked_by_id = ANY($1)")
        .goes()
        .free("reason")
        .plain("state covered_by penalty"),
    held("bookings.enrolment", "Courses they joined", Classes).of(PERSON).goes().free("reason").plain("state"),
    held("bookings.enrolment_part", "The parts of a course", Classes)
        .of("enrolment_id IN (SELECT id FROM bookings.enrolment WHERE person_id = ANY($1))")
        .goes(),
    held("bookings.pack", "Packs of sessions", Classes).of(PERSON).goes().plain("entitlement name"),
    held("bookings.person_level", "Levels they passed", Classes).of(PERSON).goes().free("note").staff("recorded_by"),
    held("bookings.document_on_file", "Papers a class asks for, by name", Classes).of(PERSON).goes().them("name"),
    held("bookings.rental_request", "Rooms and lanes they asked for", Classes).of(PERSON).goes().them("purpose").free("answer").plain("state"),
    held("bookings.team", "Teams they lead", Classes).of("captain_id = ANY($1)").end(End::Loose(&[("captain_id", "NULL")])).plain("name"),
    held("bookings.team_member", "Teams they play in", Classes).of(PERSON).goes().plain("state"),
    held("bookings.instructor", "Instructors, with what the club says about them", Staff).others("name bio photo_key").plain("state"),
    held("bookings.instructor_away", "When an instructor is away, and why", Staff).others("reason"),
    held("bookings.instructor_club", "Where an instructor works", Staff),
    held("bookings.instructor_hours", "When an instructor works", Staff),
    held("bookings.instructor_qualification", "What an instructor may teach", Staff),
    held("bookings.instructor_use", "When an instructor is busy", Staff),
    held("bookings.pay_rate", "What an instructor is paid", Staff).plain("basis"),
    held("bookings.cover_request", "Requests for another coach to teach", Staff).others("note").plain("state"),
    held("bookings.pattern_staff", "Who teaches a series", Staff).others("reason").plain("role"),
    held("bookings.session_staff", "Who teaches a class", Staff).others("reason").plain("role pay_basis"),
    held("bookings.activity", "What can be booked", Club).plain("kind name description entitlement document_needed state"),
    held("bookings.activity_club", "Where it can be booked", Club),
    held("bookings.activity_group", "Groups of activities", Club).plain("name"),
    held("bookings.activity_kind", "Kinds of activities", Club).plain("code name books"),
    held("bookings.booking_rule", "Rules for booking", Club).plain("name who late_cancel no_show"),
    held("bookings.entitlement", "What a plan opens", Club).plain("code name"),
    held("bookings.external_ref", "Numbers of classes in another system", Club).plain("kind system value"),
    held("bookings.hold_kind", "Kinds of holds on a room", Club).plain("code name"),
    held("bookings.level", "Levels", Club).plain("name"),
    held("bookings.offering", "Courses", Club).plain("name description timing state"),
    held("bookings.offering_part", "Parts of courses", Club).plain("name choice"),
    held("bookings.pattern", "Series of classes", Club),
    held("bookings.pattern_gap", "Days without a class", Club).plain("why"),
    held("bookings.plan_entitlement", "What each plan opens", Club).plain("entitlement"),
    held("bookings.qualification_kind", "Kinds of qualifications", Club).plain("name"),
    held("bookings.season", "Seasons", Club).plain("kind name state"),
    held("bookings.season_kind", "Kinds of seasons", Club).plain("code name"),
    held("bookings.session", "Each class, and how many came", Club).plain("title state cancel_reason note"),
    held("bookings.space", "Rooms and lanes", Club).plain("kind name state"),
    held("bookings.space_hold", "Rooms and lanes held for them", Classes)
        .of("id IN (SELECT hold_id FROM bookings.rental_request WHERE person_id = ANY($1))")
        .end(End::Loose(&[("title", "'Rental'"), ("removed_at", "CASE WHEN starts_at > now() THEN coalesce(removed_at, now()) ELSE removed_at END")]))
        .them("title")
        .plain("kind"),
    held("bookings.space_kind", "Kinds of rooms", Club).plain("code name"),
    held("bookings.space_use", "When a room is used", Club),
    held("bookings.spot", "Spots in a room", Club).plain("label"),
];
