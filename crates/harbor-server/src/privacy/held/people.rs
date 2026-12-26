use super::Purpose::{Club, Company, Contact, Family, Notes};
use super::{End, Held, PERSON, held};

pub const HELD: &[Held] = &[
    held("people.person", "Name, birth date, kind of member and home club", Contact)
        .of("id = ANY($1)")
        .end(End::Shell)
        .them("first_name last_name preferred_name category")
        .plain("status"),
    held("people.listed", "What the list of members is searched by, made from the rest", Contact)
        .of("id = ANY($1)")
        .goes()
        .them("last_name first_name words number")
        .plain("state way_to_pay"),
    held("people.touched", "Whose row in that list is made again when a change is saved", Contact).of(PERSON).goes(),
    held("people.list_later", "Whose row in that list could not be made and is made later", Contact).of(PERSON).goes(),
    held("people.touching", "Changes that make rows in that list again", Club),
    held("people.person_contact", "Email addresses, phone numbers and postal addresses", Contact)
        .of(PERSON)
        .goes()
        .them("value label line1 line2 city region postal_code")
        .plain("kind"),
    held("people.person_photo", "The photo the front desk sees", Contact).of(PERSON).goes().secret("object_key").plain("content_type").file("object_key"),
    held("people.person_external_ref", "Their number in another system", Contact).of(PERSON).goes().them("system value"),
    held("people.person_merge", "Two records of one person made one, as both were", Contact)
        .of("kept_id = ANY($1) OR gone_id = ANY($1)")
        .goes()
        .them("before choices moved")
        .free("reason")
        .staff("made_by"),
    held("people.household", "The household they lead", Family)
        .of("primary_person_id = ANY($1)")
        .see("id IN (SELECT household_id FROM people.household_member WHERE person_id = ANY($1))")
        .also("name")
        .goes()
        .them("name"),
    held("people.household_member", "Their place in a household", Family).of(PERSON).goes().plain("role"),
    held("people.relationship", "Who may book, pay, sign or pick up for whom", Family)
        .of("from_person_id = ANY($1) OR to_person_id = ANY($1)")
        .goes()
        .plain("kind rights"),
    held("people.person_note", "Notes staff wrote about them", Notes).of(PERSON).goes().free("body").staff("author").plain("visible_to"),
    held("people.block", "A stop on entering, booking or buying, with its reason", Notes)
        .of(PERSON)
        .goes()
        .free("reason")
        .staff("made_by lifted_by")
        .plain("scope"),
    held("people.company_employee", "Their place on the list of a company", Company).of(PERSON).goes().them("name email number"),
    held("people.company", "A company, and whom to write to there", Company).others("contact_name contact_email bill_email").plain("name address tax_number"),
    held("people.company_agreement", "What a company agreed to pay", Company).plain("name who_qualifies"),
    held("people.relationship_kind", "The kinds of ties", Club).plain("code name inverse_name default_rights"),
];
