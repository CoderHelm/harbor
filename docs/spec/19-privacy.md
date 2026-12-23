# 19. Privacy

> What the data protection law of the European Union and of the United Kingdom asks of a club, what Harbor does for it, and what the club does itself. This page is no legal advice.

Harbor helps a club to answer requests, to delete what it no longer needs and to show what it holds. **The club is responsible for the data of its members.** It decides why it holds something, on which ground and for how long. No program can take that over.

## Who is who

| | Harbor in the club's own AWS account | Harbor on a hosted server |
| --- | --- | --- |
| The controller, who decides | The club | The club |
| A processor, who works for it | AWS, the payment provider, whoever sends its messages | The operator of the server, and through it AWS and whoever sends messages |
| The people who write Harbor | Hold no data and see none | Hold none, unless they run the server |

## Each duty

**Built** is in Harbor. **Being built** has its number in the list further down. Articles are those of [Regulation 2016/679](https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng).

| Duty | What Harbor does | What the club does | Open |
| --- | --- | --- | --- |
| **5** Only what is needed, correct, no longer than needed, and able to show it | One list of all that is held (1). Times for each kind, chosen by the club (6). An audit log that cannot be changed | Decides what to ask for and how long to keep it | Harbor cannot tell whether a note is needed |
| **6** A legal ground for each use | Proposes a ground for each purpose, in the record of processing (9) | Decides on the ground and writes down why. Weighs its interests where it relies on them | |
| **7** Consent that can be shown and taken back | Keeps the exact words, their version, when, how and by whom. Taking back is one press, like giving (7) | Writes the words. Does not make a membership depend on a consent it does not need | |
| **8** Children online | Asks for a guardian under an age the club sets, and keeps who agreed (7) | Sets the age of its country. The Regulation says 16, a country may go down to 13, and the [United Kingdom](https://www.legislation.gov.uk/eur/2016/679/article/8) has 13 | |
| **9** Health | Health answers have a permission of their own and a consent of their own (7) | Asks only what keeps a person safe | A note can hold a word about health. Harbor does not read notes |
| **12** One month, free, in plain words | A list of requests with the day each came in and the day it is due. Two months longer with a reason that is told to the person (2) | Answers. Checks who is asking. Says no with a reason, and names the authority | Holidays: Harbor shows the earlier day |
| **13, 14** Tell people what is held and why | Keeps the club's notice with its versions, links it from Harbor's pages, and lists what belongs in it (9) | Writes the notice, and tells people whose data came from another system or from a member of their family | The text itself |
| **15** A copy | One file with everything on the list, a summary to read, the purposes, the times, who received it and where it came from (3) | Reads the notes before the file is given out, as they can name others | Copies of the database are named and not searched |
| **16** Correct what is wrong | Staff change it, and the audit log has both. Connected programs hear of it by an event | Decides what is right | Signed papers and bills stay as they were. A correction is a new one |
| **17** Erase | A preview, a second person who agrees, and then everything but what must stay (4) | Says what the law of its country wants kept. Erases in its other systems, from a list Harbor makes | What a connected program does with the event |
| **18** Keep and not use | A restricted person gets no messages, is in no list for marketing and goes to no other program. What has to go on is named (5) | Decides, and tells the person before it ends | |
| **19** Tell those who received it | Events for connected programs, and a list for staff of what they do by hand (4, 5) | Works through the list | |
| **20** Take data along | The same copy, in files a program can read (3) | Gives it out | Sending it straight to another club is not built. The Regulation asks for it where it is feasible |
| **21** Object | An objection to marketing works at once and always. Any other is a request a person decides (5) | Weighs its grounds against those of the person | |
| **22** No decision by a machine alone | Nothing in Harbor scores a person. Two things happen without a person: a door that stays shut for a debt or a missing paper, and the steps of a debt. Each names its reason, and staff can overrule it | Decides whether to use them. Hears whoever objects | |
| **25** Privacy by default | Nothing is ticked beforehand. News is off until somebody agrees. Notes and health have rights of their own | Gives each role only what it needs | |
| **28** Processors | A page that names where data is, and a list of who receives it (9, 11) | Has a contract with each of them | On a hosted server the operator needs one with each team. A lawyer writes it |
| **30** A record of processing | Made from the list and the club's settings, to download (9) | Adds what it does outside Harbor | |
| **32** Security | [Security](07-security.md) | Its own computers, mailboxes and people | |
| **33, 34** A breach | A page that answers whose data an account or a key saw or changed in a stretch of time, with a file to write to them, and a record with 72 hours counted from when the club knew (8) | Decides whether it is a risk, tells the authority and the people | Harbor does not find a breach. A list that was only looked at leaves no line for each person in it |
| **44 to 49** Data that leaves the European Union | Shows the region the data is in (9). In the club's own account nothing leaves it by itself | Chooses the region. Has a ground for each program it connects that is elsewhere | |
| **Cookies**, Article 5(3) of [Directive 2002/58](https://eur-lex.europa.eu/eli/dir/2002/58/oj/eng) | Pages Harbor serves store only what a visitor asked for, and load nothing from elsewhere. A test holds the exact list (10) | Asks for consent for whatever else its own website loads | |
| **Marketing by email and text**, Article 13 of the same directive | Only to those who agreed. Every one has a way to stop it (5) | Knows the rules of its country | |
| **A complaint to the club**, in the United Kingdom [since 19 June 2026](https://www.legislation.gov.uk/ukpga/2025/18/section/103) | A kind of request of its own, to be confirmed within 30 days (2) | Looks into it and answers | |

## What the list decides

`crates/harbor-server/src/privacy/held` names every table, column, file, queue, log and copy that can hold something about a person. The copy, erasing, the record of processing and [the page that lists all of it](../what-harbor-holds.md) are made from it. A test fails when a table points at a person and is not in the list, or when a column with text was never looked at.

## Copies of the database

AWS keeps what the database was at every second of the last 35 days. A person cannot be taken out of such a copy. The supervisory authorities [say of this](https://www.edpb.europa.eu/system/files/2026-02/edpb_cef-report_2025_right-to-erasure_en.pdf) that a club keeps track of what was erased and does it again on whatever is put back. So:

- The ids of everybody who was erased lie in the files, outside the database. No names.
- A database that was put back is compared with them before it answers anybody, and whoever is missing is erased again.
- The preview says how long copies are kept.

## An import that brings somebody back

An old system may still have the person, and its next delivery would bring them back. For that Harbor keeps a print of their old numbers, email addresses, phone numbers, and of name and birth date together. It is made with a key only this Harbor has. A row that fits is stopped and shown to a person.

**A print is still personal data**: whoever has the key and a name can ask whether that person was erased. It is kept because without it an erased person would come back unseen, it is used for nothing else, and the club sets how long it is kept. After that an old system can bring the person back, and nobody is asked.

## Sources

- [Regulation (EU) 2016/679](https://eur-lex.europa.eu/eli/reg/2016/679/oj/eng) and [Directive 2002/58/EC](https://eur-lex.europa.eu/eli/dir/2002/58/oj/eng)
- European Data Protection Board: [right of access](https://www.edpb.europa.eu/system/files/documents/2023-04/edpb_guidelines_202201_data_subject_rights_access_v2_en.pdf), [consent](https://www.edpb.europa.eu/system/files/documents/files/file1/edpb_guidelines_202005_consent_en.pdf), [breaches](https://www.edpb.europa.eu/system/files/documents/2023-04/edpb_guidelines_202209_personal_data_breach_notification_v2.0_en.pdf), [what counts as storing something on a device](https://www.edpb.europa.eu/system/files/documents/2024-10/edpb_guidelines_202302_technical_scope_art_53_eprivacydirective_v2_en_0.pdf), [controllers and processors](https://www.edpb.europa.eu/system/files/documents/2023-10/EDPB_guidelines_202007_controllerprocessor_final_en.pdf), and the [report on erasing](https://www.edpb.europa.eu/system/files/2026-02/edpb_cef-report_2025_right-to-erasure_en.pdf) of 2026
- United Kingdom: [the Regulation as it applies there](https://www.legislation.gov.uk/eur/2016/679/contents) and [section 103 of the Data (Use and Access) Act 2025](https://www.legislation.gov.uk/ukpga/2025/18/section/103). The [guides of its authority](https://ico.org.uk/for-organisations/uk-gdpr-guidance-and-resources/) are worth reading beside this page
