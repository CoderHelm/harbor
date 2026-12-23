//! What is held outside the tables: files, queues, logs and copies.

use super::Purpose::{self, Contact, Log, Messages, Money, Moving, Papers, Privacy, Teams};

pub struct Store {
    /// Where the files start, in the files bucket or folder. Empty for what is no file of Harbor's.
    pub place: &'static str,
    pub what: &'static str,
    pub purpose: Purpose,
    /// How long it is there when nobody is erased.
    pub kept: &'static str,
    /// What becomes of it when a person is erased.
    pub erased: &'static str,
}

const fn store(place: &'static str, what: &'static str, purpose: Purpose, kept: &'static str, erased: &'static str) -> Store {
    Store { place, what, purpose, kept, erased }
}

pub const STORES: &[Store] = &[
    store("photos/", "Photos of members and instructors", Contact, "Until it is replaced or taken off", "Deleted"),
    store("documents/attachments/", "Files staff added", Papers, "The years the club chose", "Deleted"),
    store("documents/letters/", "Letters that were filed", Papers, "The years the club chose", "Deleted"),
    store("documents/signed/", "Signed papers. The storage refuses to delete one before its day", Papers, "The years the club chose", "Deleted on its day"),
    store("exports/", "Copies of data that were asked for", Privacy, "A day", "Deleted, and with it every full export that has the person in it"),
    store(
        "imports/",
        "Files of an import",
        Moving,
        "Seven days after the import",
        "Deleted at once when the import has ended. Named on the page when it has not",
    ),
    store(
        "incoming/",
        "Deliveries of a system that is followed",
        Moving,
        "Until they are loaded",
        "Not changed. Their row for the person is stopped when it is loaded",
    ),
    store(
        "moves/",
        "Members as they were before a switch, and the files of the last import when the club keeps them",
        Moving,
        "The days the club sets after the move is closed",
        "Their rows are taken out. The files of the last import go whole, and so do all files of a move that is closed",
    ),
    store("jobs/", "Work that waits, by ids", Log, "15 days at most", "Not changed. It holds ids only"),
    store("events/", "What happened, by ids", Log, "For good", "Not changed. It holds ids only, and the id leads to an empty record"),
    store("outgoing/", "Messages on their way out, with address and text", Messages, "Seconds. 15 days at most", "Deleted"),
    store("outbox/", "Messages a Harbor on one machine keeps as files", Messages, "Until they are deleted", "Deleted"),
    store(
        "sent/",
        "What became of a message, by its id",
        Messages,
        "Until it is read. 30 days at most",
        "Not changed. It holds ids, and the address when an email came back",
    ),
    store("mail/", "Codes to sign in on their way out, by email address", Messages, "Seconds. A day at most", "Goes by itself"),
    store("payments/", "Questions to a payment provider, and its answers", Money, "Seconds. 15 days at most", "Goes by itself"),
    store("directory/", "Questions to a directory of staff, and its answers", Purpose::Staff, "Seconds. A day at most", "Not about members"),
    store(
        "seals/",
        "Prints of the audit log",
        Log,
        "7 years",
        "Not changed. The first print over lines that something was taken out of stays, because the prints after it are made from it. It is made of all lines of a stretch together and holds no words",
    ),
    store("documents/erased/", "The ids of everybody who was erased, for a database that is put back", Privacy, "For good", "Added to"),
    store(
        "copies/",
        "Copies of a team on a hosted server",
        Teams,
        "30 days. The newest one until there is a newer one",
        "Not changed. The person is erased again when a copy is put back",
    ),
    store(
        "",
        "Copies of the database that AWS makes",
        Log,
        "35 days, and a last one when Harbor is uninstalled, until the club deletes it",
        "Not changed. The person is erased again when a copy is put back",
    ),
    store("", "Technical logs of the functions and the front door, with network addresses", Log, "90 days", "Go by themselves. They hold ids and no names"),
    store("", "The log of the database at AWS", Log, "90 days", "Goes by itself. A line about a refused change can hold a value"),
];
