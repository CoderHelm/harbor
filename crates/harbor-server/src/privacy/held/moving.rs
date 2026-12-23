use super::Purpose::{Club, Moving, Staff};
use super::{ACCOUNT, End, Held, PAYS, PERSON, held};

pub const HELD: &[Held] = &[
    held("platform.incoming_change", "A change another system sent, waiting for a decision", Moving)
        .of(PERSON)
        .goes()
        .them("source_key values")
        .staff("settled_by")
        .secret("fingerprint")
        .plain("source file"),
    held("platform.import_record", "Which row of another system became them", Moving)
        .of("file = 'people' AND target_id = ANY($1)")
        .goes()
        .them("source source_key")
        .secret("fingerprint")
        .plain("file"),
    held("platform.import_problem", "Rows of an import that were refused", Moving)
        .of("file = 'people' AND source_key IN (SELECT source_key FROM platform.import_record WHERE file = 'people' AND target_id = ANY($1))")
        .goes()
        .them("source_key message")
        .plain("severity file column_name their_file"),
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
        .end(End::Books(&[("lines", "'[]'"), ("waived_why", "CASE WHEN waived_why IS NULL THEN NULL ELSE 'Erased' END")], &[]))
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
    held("platform.move_reason", "Differences that were explained", Club).staff("actor").plain("about key reason"),
    held("platform.move_staff", "Who works the desk after a switch", Staff).others("name email").staff("trained_by"),
    held("platform.move_turn", "Each switch", Club)
        .staff("started_by confirmed_by returned_by")
        .secret("snapshot_key")
        .plain("what name state failure why_back"),
];
