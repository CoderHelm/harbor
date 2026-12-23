# The walls between teams

A server with `Hosting` set to `many` holds many teams. This page is for whoever checks that one team can never reach another. It lists every door, what holds it shut, and the test that tries it.

> **Not reviewed yet.** Nobody from outside has checked this, and it has not run in an AWS account. No real team should be let in before both are done.

## What is a team's own

| | On AWS | On a person's own machine |
| --- | --- | --- |
| Tables | A database for each team | The same |
| Way into them | A database user that can enter only that database, with a pass from AWS for that user | The same user, with a password worked out from a secret of the server |
| Files | A role taken on for that team, whose session reaches only that team's folders | One folder. The program alone keeps teams apart in it |
| Secrets | Sealed with the team's id, and refused with any other | Kept in a folder for each team |
| Passwords | A Cognito user pool for each team | None. Sign in is by link |

## Where it is decided

- `Teams::at` finds the team by the host name. CloudFront writes that name itself and drops one a visitor sends.
- `Teams::of_job` finds the team of a job by the name of its file, which only the program writes.
- `Teams::app` opens that team, and is the only thing that does. It asks each connection which database it is in before it is used, every time, and drops one that is in another.
- A handler gets that one team. The database with the list of teams never leaves `crates/harbor-server/src/hosted/teams`.

## The doors

Tests are in `crates/harbor-server/tests/teams.rs` unless another file is named.

| Door | What holds it | Tried by |
| --- | --- | --- |
| Session cookie | Sessions are in the team's own database, and the cookie is for one host name | `no_route_opens_for_the_login_or_the_key_of_another_team`, over every route of the API |
| API key | Keys are in the team's own database | The same test |
| Id in a path or a body | The record is not in this database | `links_files_jobs_events_and_exports_stay_in_their_team` |
| Search and lists | The same | The same test |
| Sign in link | Links are in the team's own database | The same test |
| Token of a directory or of Cognito | Accepted only for the pool or the directory set up in this team, and back at the address where it began | `links_files_jobs_events_and_exports_stay_in_their_team` for links. `one_person_in_two_teams_has_nothing_of_one_at_the_other` for a directory that two teams share |
| File, up and down | Every name has the team's id in it, put there by the file client, and a file client is made for one team | `links_files_jobs_events_and_exports_stay_in_their_team`, and in `infra/test/template.test.mjs` "on a server with many teams a function reaches a team's files only by becoming that team" |
| Plans, prices, pages and images | The records are in the team's own database, and the files under its own name. What anybody may read is given out only at the address of the team that published it | `what_a_team_publishes_is_shown_only_at_its_own_address` |
| Job | The team is in the name of its file | `links_files_jobs_events_and_exports_stay_in_their_team`, `a_team_has_so_many_jobs_at_once_and_the_others_wait` |
| Work of the clock | One job for each open team. What a team publishes for a later day begins in its own database | `what_a_team_publishes_is_shown_only_at_its_own_address` |
| Regular work that fails | What goes wrong with one part, or at one team, is written down, and the rest goes on | `what_goes_wrong_at_one_team_holds_up_nothing_else` |
| Regular work on payments | Part of that one job for each team, in its own database: pages payers have open, card readers, and cards that are looked up before a switch | `the_regular_work_on_payments_is_done_for_each_team` |
| Old payments, exceptions of a switch and card readers | The records are in the team's own database, and the clubs they belong to as well | `old_payments_exceptions_and_card_readers_stay_in_their_team` |
| Link to pay or to add a card | Its secret is in the team's own database, and it leads to that team's own address, whoever asks for it | `a_link_leads_to_the_address_of_its_own_team`, and `old_payments_exceptions_and_card_readers_stay_in_their_team` for the secret |
| Link to sign | The same. A code that is asked for with it is in the same database | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Link that stops news | Its code is on a message in the team's own database | `no_route_opens_for_the_login_or_the_key_of_another_team` |
| Machine at a door | Its key is known only in the database of its own team, and so is the code it is paired with | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Entry code on a phone | Signed with a key of the team, so a machine of another team does not know it | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Signed paper, and the seals of who did what | In the bucket that nobody can change, under the team's own name. A name that already says where it is kept is refused | `papers_messages_doors_and_webhooks_stay_in_their_team`, and in `infra/test/template.test.mjs` "on a server with many teams a function reaches a team's files only by becoming that team" |
| Message that goes out | Handed over in the team's own files and sent under its name. All teams share one address to send from, and a reply goes to the club. What a mail server says about it goes back to the team it was sent for | `papers_messages_doors_and_webhooks_stay_in_their_team`, and in `crates/harbor-server/src/aws.rs` the tests of the courier |
| Word from a program that sends for a club | Signed with the secret of that one way to send, in the team's own database | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Webhook to another program | Read from the events of the team alone, and signed with a secret of its own | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Event | Written to the team's own table, and says the team when it leaves | `links_files_jobs_events_and_exports_stay_in_their_team` |
| Moving a club here | The move, the files it brings and the picture of the club from before the switch are in that team's database and files. Deliveries come through the API of the team. The folder `incoming` that an install for one organization has is not looked at | `links_files_jobs_events_and_exports_stay_in_their_team` |
| Privacy requests, consent, breaches and erasing | In the team's own database. The ids of who was erased are in its own files, and are looked at when the team is opened | `no_route_opens_for_the_login_or_the_key_of_another_team` |
| Export and copy | Made from one database, into that team's files | The same test |
| Direct way into the database | `CONNECT` on a team's database is for its own user only | `the_database_user_of_a_team_can_enter_no_other_database` |
| A connection used again | Asked which database it is in at every checkout | `a_connection_to_another_database_is_never_handed_out`, in `hosted/teams/mod.rs` |
| Sealed secret | The team is part of what it is sealed with | `a_sealed_secret_opens_only_for_its_own_team` |
| Answer to a slow question | Kept under the team that asked | `a_question_is_answered_where_it_was_asked` |
| Kept answers of CloudFront | The host name is in the key. Only the program's own files are kept, and no answer of the API | In `infra/test/template.test.mjs`, "what CloudFront keeps is kept for each address apart" |
| The front door | Shows the teams of a proven email, and says the same whether or not an email is known | `the_front_door_does_not_say_who_has_an_account`, `somebody_in_two_teams_goes_from_one_to_the_other` |
| Sign up | An email is proven by a code before anything is made. The code works only with the half that the page was given, once, for 20 minutes, and not after five wrong ones. One that was not sent can never be right | `somebody_signs_up_alone_with_a_code`, `while_sign_up_is_closed_only_who_is_invited_makes_a_team` |
| What a team does about itself, `/v1/team` | It is about the team of the host name, and names no other. Changes are for an administrator with a session, never for a key, and closing needs a fresh sign in | `a_team_closes_itself_and_is_gone_after_a_month` |
| Invented people | Made in a new database, for a team with nothing of its own, and never put over a club, a person, or a plan, page or image. Nothing is sent to them | `invented_people_come_and_go_and_leave_nothing` |
| Deleting | Everything named by the team's id or its databases, and nothing else. Its files with its own rights. Signed papers, also before their day, by the one program that looks after teams. The address is not given out again | `a_team_closes_itself_and_is_gone_after_a_month`, `a_team_that_cannot_be_made_leaves_nothing_and_can_be_tried_again`, `a_team_nobody_uses_is_told_and_then_closed` |
| Address that looks like another | Reserved and lookalike names are refused | In `hosted/teams/address.rs`, `names_that_look_alike_are_one_name` |
| Update | A team is changed whole or not at all, and one that fails stops the release | `an_update_that_breaks_leaves_every_team_whole`, `an_updated_team_has_the_database_of_a_new_one` |
| Copy and restore | A copy is found only under the team it was made of, only one program reaches copies, and a restore opens the databases of that team alone. Staff, roles and keys stay as they are now, and so do machines that were switched off and people who asked for no more messages. Nothing that waited to be sent then is sent now | `one_team_is_put_back_and_the_others_are_not_touched`, `a_team_that_is_put_back_sends_nothing_twice_and_opens_no_door_again`, `a_copy_that_is_not_whole_changes_nothing`, and in `infra/test/template.test.mjs` "only the program that looks after teams reaches the copies of them" |
| Support | Only while an administrator lets it in, to read, and every visit is in the team's activity | `support_comes_in_only_when_let_in_and_can_change_nothing` |
| Whoever runs the server | A command that shows names, versions, sizes and last use | `a_closed_team_is_closed_and_can_be_opened_again` |
| Payment providers | None can be switched on, a team's files have no place for a question to one, and the function that calls them is not made on such a server. A notice from one is refused before anything is looked up, in the same words for every account | `no_payment_provider_can_be_switched_on_for_a_team`, and in `infra/test/template.test.mjs` "a demo has nothing that could reach a payment provider" for the condition both share |
| An install for one organization | Has none of these routes | `an_install_for_one_team_has_none_of_it` |

## One person in two teams

Somebody works at two teams, with the same email at both, and signs in at the first. Nothing of that is of use at the address of the second. The two are strangers to each other, whatever the email says.

| Taken from the first | What the second answers |
| --- | --- |
| The session cookie. A browser never sends it, since it is for one host name. Somebody can copy it by hand | `401`, `signed_out` |
| The same cookie, to open a locked session again | `401` |
| A sign in that was begun at the first: its cookie, its state and its code | `401`, `trip_over`. The code is not sent on, so it still works where it began |
| The same, when both teams use the same directory and the same program in it | The same |
| A pass of the directory, which Harbor keeps to ask about somebody again | It is sealed for the first, never leaves the server, and does not open for the second |

Signing in at the second gives a session of its own beside the first. Signing out, being switched off or losing a role in one changes nothing in the other. `one_person_in_two_teams_has_nothing_of_one_at_the_other` tries this.

There is no key bound to a device yet. A session only notes which browser it is, to show it in the list of sessions, and that note opens nothing. When such a key comes, it has to be bound to one host name, and this test has to try it.

## Doors that are not here yet

Each needs a line above, and a test that crosses over, before it is switched on for many teams.

| Door | What it has to hold |
| --- | --- |
| Publishable key | Known only in the team that made it, and only at its own host name |
| Webhook from a payment provider | Comes in at the team's host name, and is checked with that team's own secret |
| Key bound to a device | Made for one session, at one host name |
| Member sign in | Its own cookie and its own accounts, for one team |
| A team's own host name | Belongs to one team at a time, and stops being served first when a team leaves |

Payments and member sign in stay switched off on such a server until each has had its own review.

## What is known to be open

- **Names of databases.** A team's database user can enter the empty databases that every PostgreSQL server has, `postgres` and `template1`, and read the names of the others there. A name is a random id and says nothing about a team. It cannot read a table of another team.
- **One program serves all.** The same process works for one team after another. It holds connections for several at once, so the check at every checkout matters.
- **Whoever administers the AWS account** can reach the server and everything on it. The promise that nobody looks in is about the commands Harbor gives, and AWS's own log is where to check the rest.
- **On a person's own machine** the walls for files are only in the program. `serve --teams` is for trying it out.
- **The address check** on the sign up page tells anybody whether a team has an address. Going to that address says the same.
- **Any function that may ask the directory function a question** can ask it to throw a team's accounts away. It is the same right that lets a team sign in, and the program asks only for a team that is being deleted.
- **One address for the email of all teams.** Somebody can call a club whatever they like, so a message can carry a name that is not theirs. It always comes from the address of this server, and a team sends at most 5,000 in a day.
- **One line for what is sent.** Messages and webhooks of all teams go out through the same program, 20 at once. A team with many of them can make another one's wait.
- **Password accounts** of teams are not removed yet when the whole stack is deleted.

## Trying to break it

```sh
harbor serve --teams teams.localhost:4627 --listen 127.0.0.1:4627
```

It needs a database user that may make databases and users. Emails are left as files under `mail/requests`, in the folder of `--files`. Make two teams, and use what one gives you at the address of the other. [SECURITY.md](../SECURITY.md) says how to tell us what you find.
