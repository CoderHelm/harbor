use super::Purpose::{Club, Messages};
use super::{Held, PERSON, held};

pub const HELD: &[Held] = &[
    held("messages.message", "Messages to them, with the text", Messages)
        .of("person_id = ANY($1) OR about_id = ANY($1) OR id IN (SELECT m.gathered_in FROM messages.message m WHERE m.about_id = ANY($1))")
        .mine("person_id = ANY($1)")
        .also("subject preview body why")
        .goes()
        .them("address subject preview body why")
        .secret("html stop_code holds reference")
        .plain("kind channel state"),
    held("messages.consent", "What they agreed to and took back, and how", Messages).of(PERSON).goes().staff("actor").them("how").plain("channel purpose"),
    held("messages.person_language", "The language they are written to in", Messages).of(PERSON).goes().them("language"),
    held("messages.stop_link", "Links to stop messages", Messages).of(PERSON).goes().secret("code_hash").plain("channel"),
    held("messages.address_stop", "Addresses nothing is sent to, because they refused or do not work", Messages)
        .of("lower(address) IN (SELECT lower(value) FROM people.person_contact WHERE person_id = ANY($1) AND value IS NOT NULL)")
        .goes()
        .them("address said")
        .staff("lifted_by")
        .plain("channel why"),
    held("messages.reminded", "What somebody was reminded of, by its id", Club).plain("kind due"),
    held("messages.adapter", "Ways a message can leave", Club).staff("links_by").secret("settings").plain("name kind channel"),
    held("messages.club_rule", "When a club writes", Club).plain("language postal phone"),
    held("messages.kind_rule", "Which messages are on", Club).plain("kind"),
    held("messages.own_kind", "Messages the club added", Club).plain("kind name event_type"),
    held("messages.sender_check", "What the domain of a sender says", Club).plain("found"),
    held("messages.setup", "The address and links in messages", Club).plain("address links language"),
    held("messages.text_called_off", "Texts that were called off", Club).staff("by"),
    held("messages.text_version", "The texts of messages", Club).staff("published_by").plain("kind language text"),
];
