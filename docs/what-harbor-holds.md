<!-- Written from crates/harbor-server/src/privacy/held. Change that instead: a test compares the two. -->

# What Harbor holds about people

Every table, file, queue, log and copy that can say something about a person, why it is there, and what becomes of it when the person is erased. [Privacy](spec/19-privacy.md) explains the rest.

## Name and contact details

To know who a member is and to reach them.

| What | Table | When the person is erased |
| --- | --- | --- |
| Name, birth date, kind of member and home club | `people.person` | Its id stays, for the books that point at it. Everything else goes |
| What the list of members is searched by, made from the rest | `people.listed` | Deleted |
| Whose row in that list is made again when a change is saved | `people.touched` | Deleted |
| Whose row in that list could not be made and is made later | `people.list_later` | Deleted |
| Email addresses, phone numbers and postal addresses | `people.person_contact` | Deleted |
| The photo the front desk sees | `people.person_photo` | Deleted |
| Their number in another system | `people.person_external_ref` | Deleted |
| Two records of one person made one, as both were | `people.person_merge` | Deleted |

## Family and household

To know who may book, pay, sign or pick up for whom.

| What | Table | When the person is erased |
| --- | --- | --- |
| The household they lead | `people.household` | Deleted |
| Their place in a household | `people.household_member` | Deleted |
| Who may book, pay, sign or pick up for whom | `people.relationship` | Deleted |

## Notes and blocks

To look after a member and keep others safe.

| What | Table | When the person is erased |
| --- | --- | --- |
| Notes staff wrote about them | `people.person_note` | Deleted |
| A stop on entering, booking or buying, with its reason | `people.block` | Deleted |

## Memberships

To run the membership that was agreed.

| What | Table | When the person is erased |
| --- | --- | --- |
| Each membership, with its dates and state | `memberships.membership` | Stays for the books. What was written in words goes at once |
| Whom a membership covers | `memberships.membership_person` | Stays for the books. It has numbers, days and codes only |
| How a membership began | `memberships.membership_start` | Stays for the books. What was written in words goes at once. Kept until then: `life` |
| Each change to a membership, and why | `memberships.membership_change` | Stays for the books. What was written in words goes at once. Kept until then: `details` |
| Freezes, and why | `memberships.membership_freeze` | Stays for the books. What was written in words goes at once |
| The price and the reason for it | `memberships.membership_price_line` | Stays for the books. What was written in words goes at once |
| Extras on a membership | `memberships.membership_addon` | Stays for the books. It has numbers, days and codes only |
| The part a company pays | `memberships.membership_share` | Stays for the books. It has numbers, days and codes only |
| Prices that came from another system | `memberships.brought_price` | Stays for the books. What was written in words goes at once |
| Their place in a change of prices | `memberships.price_increase_item` | Stays for the books. What was written in words goes at once |

## Bills and payments

To bill, to take payments and to keep the books.

| What | Table | When the person is erased |
| --- | --- | --- |
| What they owe and pay at a club | `billing.account` | Stays for the books. What was written in words goes at once |
| Stored cards and bank accounts: a token, the last four digits and the day it ends | `billing.payment_method` | Stays for the books. What was written in words goes at once |
| What a payer agreed to when a card was stored, and from which address | `billing.agreement` | Stays for the books. What was written in words goes at once |
| A page to store a card | `billing.method_setup` | Stays for the books. What was written in words goes at once |
| A link sent to pay or to store a card | `billing.method_link` | Deleted |
| Bills and credit notes, with the name and address they were made out to | `billing.invoice` | Stays for the books. Names go when the club's years are over. Kept until then: `bill_to`, `reason` |
| The lines of bills | `billing.invoice_line` | Stays for the books. Names go when the club's years are over. Kept until then: `description`, `detail` |
| The tax on bills | `billing.invoice_tax` | Stays for the books. It has numbers, days and codes only |
| Which payment settled which bill | `billing.settlement` | Stays for the books. It has numbers, days and codes only |
| Bills paid in parts | `billing.installment_plan` | Stays for the books. It has numbers, days and codes only |
| Each part | `billing.installment` | Stays for the books. It has numbers, days and codes only |
| Payments, and what the provider answered | `billing.payment` | Stays for the books. What they do not need goes at once, names go when the club's years are over. Kept until then: `reference` |
| Payments that did not go through | `billing.payment_failure` | Stays for the books. What was written in words goes at once |
| Refunds, and why | `billing.refund` | Stays for the books. What they do not need goes at once, names go when the club's years are over |
| Payments a bank took back | `billing.dispute` | Stays for the books. What they do not need goes at once, names go when the club's years are over |
| The ledger | `billing.ledger_entry` | Stays for the books. It has numbers, days and codes only |
| What was owed when they came from another system | `billing.opening_balance` | Stays for the books. It has numbers, days and codes only |
| Bills from the system before | `billing.old_invoice` | Stays for the books. Names go when the club's years are over. Kept until then: `number`, `description` |
| Payments from the system before | `billing.old_payment` | Stays for the books. What they do not need goes at once, names go when the club's years are over |
| At which clubs such a payment could be theirs | `billing.old_payment_fits` | Stays for the books. It has numbers, days and codes only |
| What they owe at a club, kept ready for lists | `billing.owing` | Stays for the books. What was written in words goes at once |
| Since when they owe, and why, kept ready for lists | `billing.unpaid` | Deleted |
| Payments that failed and were not looked at yet | `billing.unread` | Stays for the books. It has numbers, days and codes only |
| Payments that no deposit or payout has brought yet | `billing.not_banked` | Stays for the books. It has numbers, days and codes only |
| A debt that is followed | `billing.debt_case` | Stays for the books. What was written in words goes at once |
| What was done about a debt | `billing.debt_step_done` | Stays for the books. It has numbers, days and codes only |
| Debts let go, and why | `billing.write_off` | Stays for the books. What was written in words goes at once |
| A bill shared with another payer | `billing.split` | Stays for the books. What was written in words goes at once |
| Which days were billed | `billing.billed_days` | Stays for the books. It has numbers, days and codes only |
| Corrections of bills | `billing.correction` | Stays for the books. It has numbers, days and codes only |
| What a credit is for | `billing.credit_about` | Stays for the books. It has numbers, days and codes only |
| What was paid with a gift card | `billing.gift_card_move` | Stays for the books. It has numbers, days and codes only |
| Gift cards they bought | `billing.gift_card` | Stays for the books. What was written in words goes at once |
| Their part of a billing run | `billing.run_item` | Stays for the books. What was written in words goes at once |
| A stored card looked up at its provider | `billing.proof_item` | Stays for the books. What was written in words goes at once |
| A difference accepted before a switch | `billing.switch_exception` | Deleted |
| What a payment provider was asked, and its answer | `billing.provider_ask` | Stays for the books. What was written in words goes at once |
| A payment inside a payout of the provider | `billing.payout_line` | Stays for the books. What was written in words goes at once |
| Which payment was in which deposit | `billing.deposit_payment` | Stays for the books. It has numbers, days and codes only |
| What they bought at the front desk | `desk.sale` | Stays without the person, for the numbers in reports |
| Each thing they bought | `desk.sale_line` | Stays without the person, for the numbers in reports |
| How it was paid | `desk.sale_payment` | Stays. The number of a check or a transfer belongs to the books. The sale no longer names the person |
| Things that left the shelf for them, or came back | `desk.stock_movement` | Stays without the person, for the numbers in reports |

## Visits

To let people in and to know who was in the building.

| What | Table | When the person is erased |
| --- | --- | --- |
| Each visit and each refusal at a door | `access.entry` | Stays without the person, for the numbers in reports |
| Visits that were taken back | `access.entry_undone` | Stays. It hangs on a row that no longer names the person |
| Who at the desk was helping them | `access.entry_taken` | Stays. It hangs on a row that no longer names the person |
| Cards and codes that open a door | `access.entry_credential` | Deleted |
| Guests they brought | `access.guest_pass` | Stays without the person, for the numbers in reports |
| Things they borrowed at the desk | `desk.loan` | Deleted |

## Classes and bookings

To run classes, courses and rentals.

| What | Table | When the person is erased |
| --- | --- | --- |
| Classes they booked, came to or missed | `bookings.booking` | Deleted |
| Courses they joined | `bookings.enrolment` | Deleted |
| The parts of a course | `bookings.enrolment_part` | Deleted |
| Packs of sessions | `bookings.pack` | Deleted |
| Levels they passed | `bookings.person_level` | Deleted |
| Papers a class asks for, by name | `bookings.document_on_file` | Deleted |
| Rooms and lanes they asked for | `bookings.rental_request` | Deleted |
| Teams they lead | `bookings.team` | Stays without the person, for the numbers in reports |
| Teams they play in | `bookings.team_member` | Deleted |
| Rooms and lanes held for them | `bookings.space_hold` | Stays without the person, for the numbers in reports |

## Signed papers and files

To show what was signed, also when there is a claim.

| What | Table | When the person is erased |
| --- | --- | --- |
| Signed papers and letters | `documents.document` | Stays for the years the club chose for its kind, then deleted |
| Files staff added | `documents.attachment` | Deleted |
| Papers that no longer count, and why | `documents.withdrawal` | Stays for the years the club chose for its kind, then deleted |
| Links sent to sign a paper | `documents.sign_link` | Deleted |
| The papers behind a link | `documents.link_item` | Deleted |
| Proof that a guardian may sign for a child | `documents.right_proof` | Deleted |
| Everything kept for a claim, and why | `documents.hold` | Deleted |
| Papers that are being deleted | `documents.forget_request` | Stays. It deletes the papers that are kept longer, and goes with the last of them |

## Health answers

To keep a person safe while they train.

| What | Table | When the person is erased |
| --- | --- | --- |
| Answers on a paper, those about health among them | `documents.answer` | Stays for the years the club chose for its kind, then deleted |

## Messages and consent

To write to people the way they agreed to.

| What | Table | When the person is erased |
| --- | --- | --- |
| Messages to them, with the text | `messages.message` | Deleted |
| What they agreed to and took back, and how | `messages.consent` | Deleted |
| The language they are written to in | `messages.person_language` | Deleted |
| Links to stop messages | `messages.stop_link` | Deleted |
| Addresses nothing is sent to, because they refused or do not work | `messages.address_stop` | Deleted |

## Member sign-in

To let members see and change their own things.

| What | Table | When the person is erased |
| --- | --- | --- |
| Where they are signed in | `members.session` | Deleted |
| The keys of a session | `members.token` | Deleted |
| Tries to sign in with an email address | `members.attempt` | Deleted |

## Imports and moves

To bring data over from another system and check it.

| What | Table | When the person is erased |
| --- | --- | --- |
| A change another system sent, waiting for a decision | `platform.incoming_change` | Deleted |
| Which row of another system became them | `platform.import_record` | Deleted |
| Rows of an import that were refused | `platform.import_problem` | Deleted |
| What changed in Harbor since a switch | `platform.move_change` | Deleted |
| Members compared by hand before a switch | `platform.move_look` | Deleted |
| Members who moved before the others | `platform.person_here` | Deleted |
| A membership as it was before a switch | `platform.move_membership` | Deleted |
| Days one system billed for the other | `platform.move_part` | Stays for the books. What was written in words goes at once |

## Audit log

To show who saw or changed what.

| What | Table | When the person is erased |
| --- | --- | --- |
| Who changed what, and who looked at what | `platform.audit_log` | The line stays. What it says about the person goes |

## Privacy requests

To answer requests about personal data and to show that it was done.

| What | Table | When the person is erased |
| --- | --- | --- |
| Copies of data that were asked for | `platform.export` | Deleted |
| Whose copy it was | `platform.export_person` | Deleted |
| Who was erased and when, by id | `privacy.erasure` | Stays. It shows that it was done, and holds an id and no name |
| What staff do in other systems for it | `privacy.elsewhere` | Stays. It names the other system, and until it is done how that system calls the person |
| Prints of old numbers, email addresses, phone numbers and names, to stop an import that brings a person back | `privacy.print` | Stays. Without it an old system brings the person back unseen. It goes after the time the club sets |
| Files that are being deleted | `privacy.file_to_go` | Stays. It goes with the file |
| What they asked about their data, and the answer | `privacy.request` | Stays without the person, for the numbers in reports |
| Whether their data is used, and whether they object to news | `privacy.limit_on` | Deleted |
| What they agreed to beside messages, and how | `privacy.consent` | Deleted |

## Companies

To run what a company agreed for its employees.

| What | Table | When the person is erased |
| --- | --- | --- |
| Their place on the list of a company | `people.company_employee` | Deleted |

## Files, queues, logs and copies

| What | Where | Kept | When the person is erased |
| --- | --- | --- | --- |
| Photos of members and instructors | `photos/` | Until it is replaced or taken off | Deleted |
| Files staff added | `documents/attachments/` | The years the club chose | Deleted |
| Letters that were filed | `documents/letters/` | The years the club chose | Deleted |
| Signed papers. The storage refuses to delete one before its day | `documents/signed/` | The years the club chose | Deleted on its day |
| Copies of data that were asked for | `exports/` | A day | Deleted, and with it every full export that has the person in it |
| Files of an import | `imports/` | Seven days after the import | Deleted at once when the import has ended. Named on the page when it has not |
| Deliveries of a system that is followed | `incoming/` | Until they are loaded | Not changed. Their row for the person is stopped when it is loaded |
| Members as they were before a switch, and the files of the last import when the club keeps them | `moves/` | The days the club sets after the move is closed | Their rows are taken out. The files of the last import go whole, and so do all files of a move that is closed |
| Work that waits, by ids | `jobs/` | 15 days at most | Not changed. It holds ids only |
| What happened, by ids | `events/` | For good | Not changed. It holds ids only, and the id leads to an empty record |
| Messages on their way out, with address and text | `outgoing/` | Seconds. 15 days at most | Deleted |
| Messages a Harbor on one machine keeps as files | `outbox/` | Until they are deleted | Deleted |
| What became of a message, by its id | `sent/` | Until it is read. 30 days at most | Not changed. It holds ids, and the address when an email came back |
| Codes to sign in on their way out, by email address | `mail/` | Seconds. A day at most | Goes by itself |
| Questions to a payment provider, and its answers | `payments/` | Seconds. 15 days at most | Goes by itself |
| Questions to a directory of staff, and its answers | `directory/` | Seconds. A day at most | Not about members |
| Prints of the audit log | `seals/` | 7 years | Not changed. The first print over lines that something was taken out of stays, because the prints after it are made from it. It is made of all lines of a stretch together and holds no words |
| The ids of everybody who was erased, for a database that is put back | `documents/erased/` | For good | Added to |
| Copies of a team on a hosted server | `copies/` | 30 days. The newest one until there is a newer one | Not changed. The person is erased again when a copy is put back |
| Copies of the database that AWS makes | At AWS | 35 days, and a last one when Harbor is uninstalled, until the club deletes it | Not changed. The person is erased again when a copy is put back |
| Technical logs of the functions and the front door, with network addresses | At AWS | 90 days | Go by themselves. They hold ids and no names |
| The log of the database at AWS | At AWS | 90 days | Goes by itself. A line about a refused change can hold a value |

## Staff, companies and teams

These name people who are not members. Erasing a member leaves them alone.

| What | Table | Columns with names |
| --- | --- | --- |
| A company, and whom to write to there | `people.company` | contact_name, contact_email, bill_email |
| Instructors, with what the club says about them | `bookings.instructor` | name, bio, photo_key |
| When an instructor is away, and why | `bookings.instructor_away` | reason |
| Requests for another coach to teach | `bookings.cover_request` | note |
| Who teaches a series | `bookings.pattern_staff` | reason |
| Who teaches a class | `bookings.session_staff` | reason |
| Imports, with numbers and a sample of the first rows for a week | `platform.import_batch` | sketch, preview |
| Moves from another system | `platform.move` | lead |
| Who works the desk after a switch | `platform.move_staff` | name, email |
| Staff who can sign in | `platform.staff_user` | email, name, number, invited_to, problem |
| When the emergency account was used | `platform.emergency_use` | by_name |
| How a member of staff signs in | `platform.staff_identity` | issuer, subject, email, groups |
| Where staff are signed in | `platform.staff_session` | device |
| Directories staff sign in with | `platform.sign_in_provider` | trial |
| Links for starting a team, valid for an hour | `platform.front_link` | email |
| Sign-in of a person who starts or looks for a team | `platform.front_session` | email |
| Teams of the server, and who owns each | `platform.team` | owner_email, owner_name |

Many tables also say which member of staff did something, with an id and a name.
