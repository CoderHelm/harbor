use super::Purpose::{Club, Moving, Staff};
use super::{ACCOUNT, End, Held, PAYS, PERSON, held};

/// The rows of another system that became them or something of theirs.
const CAME: &str = "file = 'people' AND target_id = ANY($1) OR target_id IN (
      SELECT id FROM people.person_external_ref WHERE person_id = ANY($1) UNION ALL SELECT id FROM people.person_contact WHERE person_id = ANY($1)
      UNION ALL SELECT id FROM people.household_member WHERE person_id = ANY($1) UNION ALL SELECT id FROM people.relationship WHERE from_person_id = ANY($1) OR to_person_id = ANY($1)
      UNION ALL SELECT id FROM people.person_note WHERE person_id = ANY($1) UNION ALL SELECT x.id FROM memberships.membership_person x WHERE x.person_id = ANY($1)
      UNION ALL SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = ANY($1)
      UNION ALL SELECT x.id FROM billing.payment_method x JOIN billing.account a ON a.id = x.account_id WHERE a.person_id = ANY($1)
      UNION ALL SELECT x.id FROM billing.opening_balance x JOIN billing.account a ON a.id = x.account_id WHERE a.person_id = ANY($1)
      UNION ALL SELECT x.id FROM billing.old_invoice x JOIN billing.account a ON a.id = x.account_id WHERE a.person_id = ANY($1)
      UNION ALL SELECT x.id FROM billing.old_payment x JOIN billing.account a ON a.id = x.account_id WHERE a.person_id = ANY($1))";

pub const HELD: &[Held] = &[
    held("platform.incoming_change", "A change another system sent, waiting for a decision", Moving)
        .of(PERSON)
        .goes()
        .them("source_key values")
        .staff("settled_by")
        .secret("fingerprint")
        .plain("source file"),
    held("platform.import_record", "Which row of another system became them", Moving)
        .of(CAME)
        .goes()
        .them("source source_key")
        .secret("fingerprint")
        .plain("file"),
    held("platform.import_problem", "Rows of an import that were refused", Moving)
        .of("(file, source_key) IN (SELECT r.file, r.source_key FROM platform.import_record r WHERE (r.file = 'people' AND r.target_id = ANY($1))
              OR r.target_id IN (SELECT id FROM people.person_external_ref WHERE person_id = ANY($1) UNION ALL SELECT id FROM people.person_contact WHERE person_id = ANY($1)
                UNION ALL SELECT id FROM people.relationship WHERE from_person_id = ANY($1) OR to_person_id = ANY($1)))")
        .goes()
        .them("source_key message value")
        .plain("severity file column_name their_file kind club_keys"),
    held("platform.move_change", "What changed in Harbor since a switch", Moving)
        .of(PERSON)
        .goes()
        .them("source_key before after")
        .staff("actor")
        .plain("file kind state"),
    held("platform.move_look", "Members compared by hand before a switch", Moving)
        .of(PERSON)
        .goes()
        .them("why seen")
        .free("note")
        .staff("actor")
        .plain("state"),
    held("platform.person_here", "Members who moved before the others", Moving).of(PERSON).goes().plain("why"),
    held("platform.move_membership", "A membership as it was before a switch", Moving).of(PAYS).goes().them("start changes prices brought"),
    held("platform.move_part", "Days one system billed for the other", Moving)
        .of(ACCOUNT)
        .end(End::Books(&[("lines", "'[]'"), ("because", "'Erased'"), ("waived_why", "CASE WHEN waived_why IS NULL THEN NULL ELSE 'Erased' END")], &[]))
        .them("lines")
        .free("because waived_why")
        .staff("settled_by"),
    held("platform.import_batch", "Imports, with numbers and a sample of the first rows for a week", Moving)
        .staff("started_by")
        .others("sketch preview")
        .plain("source name state counts reconcile failure recipe held_why chosen"),
    held("platform.import_file", "Files of an import, for a week", Moving).secret("object_key").plain("name"),
    held("platform.feed", "Systems that are followed", Club).plain("source chosen"),
    held("platform.move", "Moves from another system", Club).others("lead").plain("name source size state"),
    held("platform.move_ask", "What a move still asks", Club).staff("actor").plain("kind state note"),
    held("platform.move_day", "Each day after a switch", Club).staff("actor").plain("note"),
    held("platform.move_line", "The plan of a switch", Club).staff("owner done_by").plain("key title detail"),
    held("platform.move_pass", "Checks that were skipped", Club).staff("actor").plain("gate reason"),
    held("platform.move_proof", "Bills of both systems compared, by ids", Club).staff("actor").plain("file_name result causes"),
    held("platform.move_reason", "Differences that were explained", Club).staff("actor").plain("about key reason seen seen_everywhere"),
    held("platform.move_staff", "Who works the desk after a switch", Staff).others("name email").staff("trained_by"),
    held("platform.move_turn", "Each switch", Club)
        .staff("started_by confirmed_by returned_by")
        .secret("snapshot_key")
        .plain("what name state failure why_back"),
];
