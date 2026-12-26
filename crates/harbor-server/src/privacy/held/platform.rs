use super::Purpose::{Club, Log, Privacy, Staff, Teams};
use super::{End, Held, held};

pub const HELD: &[Held] = &[
    held("platform.audit_log", "Who changed what, and who looked at what", Log)
        .of("person_id = ANY($1)")
        .end(End::Log)
        .them("before after")
        .staff("actor")
        .plain("action subject_type"),
    held("platform.export", "Copies of data that were asked for", Privacy)
        .of("id IN (SELECT export_id FROM platform.export_person WHERE person_id = ANY($1))")
        .goes()
        .staff("started_by")
        .secret("object_key")
        .plain("state left_out")
        .file("object_key"),
    held("platform.export_person", "Whose copy it was", Privacy).of("person_id = ANY($1)").goes(),
    held("platform.request_key", "Answers kept for a day, so that a repeat does nothing twice", Club).secret("caller key request_hash response"),
    held("platform.outbox_event", "What happened, by ids, for a month", Club).staff("actor").plain("type subject_type data"),
    held("platform.webhook_delivery", "What connected programs were told, by ids", Club).plain("event_type body state"),
    held("platform.webhook_endpoint", "Connected programs", Club).secret("secret old_secret").plain("name url events"),
    held("platform.webhook_try", "Each try to reach one", Club).plain("problem"),
    held("platform.audit_seal", "Seals over the audit log", Club).plain("seal cut_seal"),
    held("platform.club", "The clubs", Club).plain("name time_zone state"),
    held("platform.report_day", "What a report counted for a day", Club).plain("number"),
    held("platform.report_day_split", "The classes of a day by class and hour", Club).plain("split key"),
    held("platform.report_day_changed", "Days that are counted again", Club).plain("number"),
    held("platform.zone", "The rules of the time zones", Club).plain("name release"),
    held("platform.run_by", "Which system runs what", Club).plain("area runner"),
    held("platform.staff_user", "Staff who can sign in", Staff).others("email name number invited_to problem").plain("role"),
    held("platform.emergency_use", "When the emergency account was used", Staff).others("by_name").plain("what"),
    held("platform.staff_identity", "How a member of staff signs in", Staff).others("issuer subject email groups").secret("sealed"),
    held("platform.staff_session", "Where staff are signed in", Staff).others("device").secret("token_hash"),
    held("platform.sign_in_link", "Links for staff to sign in", Staff).secret("token_hash"),
    held("platform.sign_in_attempt", "Staff on their way through a sign-in page", Staff)
        .secret("state_hash browser_hash nonce verifier")
        .plain("purpose address"),
    held("platform.sign_in_provider", "Directories staff sign in with", Club)
        .others("trial")
        .plain("kind name issuer client_id address domains groups_claim proof_claim proof_values authorize_url scopes problem"),
    held("platform.sign_in_setting", "How long staff stay signed in", Club),
    held("platform.api_key", "Keys for programs", Staff).staff("made_by").secret("key_prefix key_hash").plain("name permissions"),
    held("platform.role", "Roles", Club).plain("name about permissions offered offered_away"),
    held("platform.role_grant", "Who has which role", Staff),
    held("platform.group_rule", "Which group of a directory gets which role", Club).plain("group_value label"),
    held("platform.role_over", "Who has which role over a region", Staff),
    held("platform.group_over", "Which group of a directory gets which role over a region", Club).plain("group_value label"),
    held("platform.region", "Regions of clubs", Club).plain("name"),
    held("platform.club_region", "Which region a club is in", Club),
    held("platform.club_set", "Clubs under one name", Club).plain("name"),
    held("platform.club_in_set", "Which clubs those are", Club),
    held("platform.help_grant", "Access for the operator of the server, for a limited time", Staff).staff("made_by").plain("permissions"),
    held("platform.place", "A visitor's copy of the demo, for a day", Teams).secret("token_hash address_hash").plain("name state staff"),
    held("platform.front_link", "Links for starting a team, valid for an hour", Teams).others("email").secret("token_hash code_hash address_hash"),
    held("platform.front_session", "Sign-in of a person who starts or looks for a team", Teams).others("email").secret("token_hash"),
    held("platform.team", "Teams of the server, and who owns each", Teams)
        .others("owner_email owner_name")
        .plain("name address looks_like database state sign_in problem terms made_from ended_by"),
    held("platform.team_copy", "Copies of a team", Teams).plain("pictures"),
    held("platform.team_database", "Databases for teams", Teams).plain("name state problem"),
    held("platform.team_gone", "Teams that were deleted, by name", Teams).plain("name address looks_like ended_by"),
    held("platform.team_invite", "Who may start a team, as a print", Teams).secret("email_hash").plain("by"),
    held("platform.team_job", "Work for a team", Teams).plain("key state"),
    held("platform.team_log", "What was done with a team", Teams).plain("by did"),
    held("platform.team_person", "Which team an email address belongs to, as a print", Teams).secret("email_hash"),
    held("platform.team_restore", "Teams that were put back", Teams).plain("source by state replaced problem"),
    held("catalog.approval", "Prices and texts a second person approved", Club).staff("by").plain("body note"),
    held("catalog.called_off", "Versions that were called off", Club).staff("by"),
    held("catalog.draft", "Drafts", Club).staff("writers asked").plain("title body"),
    held("catalog.due", "Versions whose day comes", Club),
    held("catalog.image", "Pictures", Club).staff("added_by").plain("name alt state sizes"),
    held("catalog.item", "What a club sells and says", Club).plain("kind"),
    held("catalog.kind", "Kinds of content", Club).plain("code definition"),
    held("catalog.plan", "Plans", Club).plain("name description billing_cadence"),
    held("catalog.plan_count", "How many members each plan has", Club),
    held("catalog.plan_counted", "When that was counted", Club),
    held("catalog.plan_stale", "Plans whose members are counted again", Club),
    held("catalog.website_record", "Pages and news written before", Club).staff("draft versions approvals").plain("kind title"),
    held("catalog.plan_reach", "Where a plan is sold", Club),
    held("catalog.release", "What is published together", Club).staff("published_by created_by").plain("name"),
    held("catalog.version", "Every version of it", Club).staff("written_by published_by").plain("title body origin"),
    held("privacy.erasure", "Who was erased and when, by id", Privacy)
        .of("person_id = ANY($1)")
        .end(End::Stays("It shows that it was done, and holds an id and no name"))
        .free("why")
        .staff("asked_by agreed_by")
        .plain("counts"),
    held("privacy.elsewhere", "What staff do in other systems for it", Privacy)
        .of("erasure_id IN (SELECT id FROM privacy.erasure WHERE person_id = ANY($1))")
        .end(End::Stays("It names the other system, and until it is done how that system calls the person"))
        .staff("done_by")
        .plain("what note"),
    held("privacy.print", "Prints of old numbers, email addresses, phone numbers and names, to stop an import that brings a person back", Privacy)
        .of("erasure_id IN (SELECT id FROM privacy.erasure WHERE person_id = ANY($1))")
        .end(End::Stays("Without it an old system brings the person back unseen. It goes after the time the club sets"))
        .secret("print")
        .plain("kind"),
    held("privacy.file_to_go", "Files that are being deleted", Privacy)
        .of("erasure_id IN (SELECT id FROM privacy.erasure WHERE person_id = ANY($1))")
        .end(End::Stays("It goes with the file"))
        .secret("object_key"),
    held("privacy.print_key", "The key of the prints", Club).secret("secret"),
    held("privacy.held", "This list, for the database", Club).plain("table_name of_people ends sets_now sets_later file_column"),
    held("privacy.request", "What they asked about their data, and the answer", Privacy)
        .of("person_id = ANY($1)")
        .see("asked_by_id = ANY($1)")
        .end(End::Loose(&[
            ("what", "''"),
            ("asker", "NULL"),
            ("proven_how", "CASE WHEN proven_how IS NOT NULL THEN 'Erased' END"),
            ("longer_why", "CASE WHEN longer_why IS NOT NULL THEN 'Erased' END"),
            ("answer", "CASE WHEN answer IS NOT NULL THEN 'Erased' END"),
        ]))
        .them("asker what")
        .free("proven_how longer_why answer")
        .staff("made_by closed_by")
        .plain("kind came_by state"),
    held("privacy.limit_on", "Whether their data is used, and whether they object to news", Privacy)
        .of("person_id = ANY($1)")
        .goes()
        .free("why agreed_how")
        .staff("made_by ended_by")
        .plain("what goes_on"),
    held("privacy.consent", "What they agreed to beside messages, and how", Privacy).of("person_id = ANY($1)").goes().staff("actor").them("how").plain("about"),
    held("privacy.wording", "The words people agree to", Club).staff("made_by").plain("about words"),
    held("privacy.period", "How long each kind is kept", Club).staff("chosen_by").plain("kind"),
    held("privacy.sweep", "When something went because its time was up, and how much", Club).plain("kind"),
    held("privacy.breach", "Breaches, and what the club did", Privacy).staff("made_by").plain("name what effects measures risk late_why"),
    held("privacy.setting", "Who answers for the data", Club)
        .plain("controller address contact_name contact_email officer representative authority region receivers security"),
    held("privacy.notice", "The club's privacy notice", Club).staff("made_by").plain("link words"),
];
