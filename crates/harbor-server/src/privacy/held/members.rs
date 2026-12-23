use super::Purpose::{Club, SignIn};
use super::{Held, PERSON, held};

pub const HELD: &[Held] = &[
    held("members.session", "Where they are signed in", SignIn)
        .of(PERSON)
        .goes()
        .them("email device")
        .secret("code_hash redirect challenge")
        .plain("scopes ended_why"),
    held("members.token", "The keys of a session", SignIn)
        .of("session_id IN (SELECT id FROM members.session WHERE person_id = ANY($1))")
        .goes()
        .secret("hash")
        .plain("kind"),
    held("members.attempt", "Tries to sign in with an email address", SignIn)
        .of("lower(email) IN (SELECT lower(value) FROM people.person_contact WHERE person_id = ANY($1) AND kind = 'email')")
        .goes()
        .them("email")
        .secret("redirect state challenge browser_hash code_hash")
        .plain("scopes"),
    held("members.rate", "How often an address or a network asked in the last hours, as a print", Club).secret("bucket"),
    held("members.app", "Websites and apps members sign in to", Club).staff("made_by").plain("name key origins redirects scopes"),
];
