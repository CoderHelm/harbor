use super::Purpose::{Club, Health, Papers};
use super::{End, Held, held};

pub const HELD: &[Held] = &[
    held("documents.document", "Signed papers and letters", Papers)
        .of("person_id = ANY($1)")
        .see("signer_person_id = ANY($1)")
        .also("signed_name drawn signed_from")
        .end(End::Papers)
        .them("signed_name drawn signed_from")
        .staff("witnessed_by recorded_by")
        .secret("object_key")
        .plain("kind title body text_sha256 file_sha256 signed_as signed_through proven_by electronic signed_in")
        .file("object_key"),
    held("documents.answer", "Answers on a paper, those about health among them", Health)
        .of("document_id IN (SELECT id FROM documents.document WHERE person_id = ANY($1))")
        .end(End::Papers)
        .them("value")
        .plain("question label type"),
    held("documents.attachment", "Files staff added", Papers)
        .of("person_id = ANY($1)")
        .goes()
        .free("name removed_why")
        .staff("added_by removed_by")
        .secret("object_key")
        .plain("content_type file_sha256")
        .file("object_key"),
    held("documents.withdrawal", "Papers that no longer count, and why", Papers)
        .of("document_id IN (SELECT id FROM documents.document WHERE person_id = ANY($1))")
        .end(End::Papers)
        .free("why")
        .staff("written_by"),
    held("documents.sign_link", "Links sent to sign a paper", Papers)
        .of("signer_person_id = ANY($1) AND id NOT IN (SELECT sign_link_id FROM documents.document WHERE sign_link_id IS NOT NULL)")
        .see("signer_person_id = ANY($1)")
        .mine("signer_person_id = ANY($1)")
        .goes()
        .them("sent_to code_sent_to")
        .keeps("sent_to code_sent_to token_hash code_hash pass_hash")
        .staff("made_by")
        .secret("token_hash code_hash pass_hash")
        .plain("handed purpose electronic"),
    held("documents.link_item", "The papers behind a link", Papers)
        .of("(person_id = ANY($1) OR link_id IN (SELECT id FROM documents.sign_link WHERE signer_person_id = ANY($1))) AND link_id NOT IN (SELECT sign_link_id FROM documents.document WHERE sign_link_id IS NOT NULL)")
        .see("person_id = ANY($1) OR link_id IN (SELECT id FROM documents.sign_link WHERE signer_person_id = ANY($1))")
        .goes()
        .plain("signed_as"),
    held("documents.right_proof", "How staff know that somebody may sign for a child", Papers)
        .of("relationship_id IN (SELECT id FROM people.relationship WHERE from_person_id = ANY($1) OR to_person_id = ANY($1))")
        .goes()
        .free("how")
        .staff("noted_by"),
    held("documents.hold", "Everything kept for a claim, and why", Papers).of("person_id = ANY($1)").goes().free("why").staff("placed_by ended_by"),
    held("documents.forget_request", "Papers that are being deleted", Papers)
        .of("person_id = ANY($1)")
        .end(End::Stays("It deletes the papers that are kept longer, and goes with the last of them"))
        .free("why")
        .staff("asked_by approved_by"),
    held("documents.club_rule", "How a club has papers signed", Club).plain("electronic"),
    held("documents.keep_rule", "How long papers are kept", Club).plain("kind"),
    held("documents.letter_rule", "Which letter is filed when", Club).plain("event_type"),
    held("documents.requirement", "Who signs what", Club).plain("activity signer"),
    held("documents.template", "Texts to sign", Club).plain("name kind"),
    held("documents.template_kind", "Kinds of texts", Club).plain("code name"),
    held("documents.template_version", "Each version of a text", Club).staff("published_by writers asked").plain("title body questions"),
    held("documents.text_approval", "Texts a second person approved", Club).staff("by").plain("title body questions note"),
    held("documents.text_called_off", "Texts that were called off", Club).staff("by"),
    held("documents.text_rule", "Whether a second person approves texts", Club),
];
