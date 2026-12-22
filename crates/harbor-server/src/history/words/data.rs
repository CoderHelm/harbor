//! Files moved in and taken out, and updates.

#[rustfmt::skip]
pub const ROWS: &[super::Row] = &[
    ("import.started", "import", "Sent files to move in", "[{files|n file}]"),
    ("import.mapped", "import", "Said what the columns of the files are", ""),
    ("import.loading", "import", "Started moving the files in", "[Records changed in Harbor are replaced: {overwrite}]"),
    ("import.finished", "import", "Moved data in", "{created} new, {updated} changed, {refused} refused"),
    ("export.started", "export look", "Took a copy of everything", ""),
    ("export.downloaded", "export look", "Downloaded a copy of everything", ""),
    ("import.problems_downloaded", "import look", "Downloaded the list of refused rows", ""),
    ("payroll.downloaded", "look instructor", "Downloaded the hours for payroll", "[{from} to {to}]"),
    ("journal.downloaded", "look account", "Downloaded the journal for bookkeeping", "[{from} to {to}]"),
    ("history.downloaded", "look", "Downloaded a part of the activity list", ""),
    ("update.asked", "setting", "Asked for the update to {version}", ""),
];
