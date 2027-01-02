# The walls between teams

A server with `Hosting` set to `many` holds many teams. This page is for whoever checks that one team can never reach another. It lists every door, what holds it shut, and the test that tries it.

## What belongs to a team

| | On AWS | On a person's own machine |
| --- | --- | --- |
| Tables | A database for each team | The same |
| Way into them | A database user that can enter only that database, with a pass from AWS for that user | The same user, with a password worked out from a secret of the server |
| Files | A role taken on for that team, whose session reaches only that team's folders | One folder. The program alone keeps teams apart in it |
| Secrets | Sealed with the team's id, and refused with any other | Kept in a folder for each team |
| Passwords | A Cognito user pool for each team | None. Sign in is by link |

## How a request finds its team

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
| Passkeys of staff, and the list of those that wait | The records are in the team's own database, and a passkey is made for one address | `no_route_opens_for_the_login_or_the_key_of_another_team` |
| Token of a directory or of Cognito | Accepted only for the pool or the directory set up in this team, and back at the address where it began | `links_files_jobs_events_and_exports_stay_in_their_team` for links. `one_person_in_two_teams_has_nothing_of_one_at_the_other` for a directory that two teams share |
| File, up and down | Every name has the team's id in it, put there by the file client, and a file client is made for one team | `links_files_jobs_events_and_exports_stay_in_their_team`, and in `infra/test/template.test.mjs` "on a server with many teams a function reaches a team's files only by becoming that team" |
| Plans, prices, club hours and images | The records are in the team's own database, and the files under its own name. What anybody may read is given out only at the address of the team that published it | `what_a_team_publishes_is_shown_only_at_its_own_address`, and `sales_and_prices_stay_in_their_team_also_when_the_ids_are_the_same` for prices, plans for sale and what was sold |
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
| Domain to send email from, `/v1/sending-domains` | A team reads that there is none to set up, and setting one up is refused. Nothing is asked of AWS | `no_route_opens_for_the_login_or_the_key_of_another_team`, and `a_team_sets_up_what_is_its_own_and_nothing_of_the_server` |
| Word from a program that sends for a club | Signed with the secret of that one way to send, in the team's own database | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Webhook to another program | Read from the events of the team alone, and signed with a secret of its own | `papers_messages_doors_and_webhooks_stay_in_their_team` |
| Event | Written to the team's own table, and says the team when it leaves | `links_files_jobs_events_and_exports_stay_in_their_team` |
| Moving a club here | The move, the files it brings and the picture of the club from before the switch are in that team's database and files. Deliveries come through the API of the team, or from the reader. The folder `incoming` that an install for one organization has is not looked through: the reader says which files it left. A check or load that was lost is begun again in the regular work of that team alone | `links_files_jobs_events_and_exports_stay_in_their_team`, `a_lost_import_is_taken_up_in_its_own_team` |
| Password for the database of another system | Sealed with the team in it, kept with the team's own secrets, and only the reader can open it. The reader knows the team from the place of the question. The password goes when the team goes | `a_password_for_another_system_opens_only_for_its_own_team` |
| Key of an app that a team connected, `/v1/connected-apps` | Which app it is stands in the team's own database. `/v1/connectors` lists what Harbor can read, the same for everybody. The key is kept by the reader under the team, sealed with a key of that team and with its id, and read only for a question under that team's name | `the_app_a_team_connects_is_read_for_that_team_alone` |
| What the reader answers and brings | Put under the name of the team that asked. A team can read it and take it away, and cannot write there. Its public key stands there too, so no team can seal for anybody else | The same test. In `aws.rs` `the_credentials_of_a_team_name_only_its_own_files`, and in `infra/test/template.test.mjs` "a team can never write what the directory or the reader answers" |
| Request to a connected system | Left as a file under the name of the team, and carried with the key of that team. The reply is put under the same name, where a team can read it and not write it | `an_errand_of_one_team_opens_no_key_of_another`, `the_credentials_of_a_team_name_only_its_own_files` |
| Address the reader calls from | One for the whole server. No team can turn it on or off | `the_app_a_team_connects_is_read_for_that_team_alone` |
| Export and copy | Made from one database, into that team's files | `links_files_jobs_events_and_exports_stay_in_their_team` |
| Direct way into the database | `CONNECT` on a team's database is for its own user only | `the_database_user_of_a_team_can_enter_no_other_database` |
| A connection used again | Asked which database it is in at every checkout | `a_connection_to_another_database_is_never_handed_out`, in `hosted/teams/mod.rs` |
| Sealed secret | The team is part of what it is sealed with | `a_sealed_secret_opens_only_for_its_own_team` |
| Answer to a slow question | Kept under the team that asked | `a_question_is_answered_where_it_was_asked` |
| Kept answers of CloudFront | The host name is in the key. Only the program's own files are kept, and no answer of the API | In `infra/test/template.test.mjs`, "what CloudFront keeps is kept for each address apart" |
| The front door | Shows the teams of a proven email, and says the same whether or not an email is known | `the_front_door_does_not_say_who_has_an_account`, `somebody_in_two_teams_goes_from_one_to_the_other` |
| Addresses for members and for other websites | None is open, at a team, in a copy of the demo or in an install. `developer/open.rs` stands before every server and answers that there is no such page | `no_route_opens_for_the_login_or_the_key_of_another_team`, `no_website_and_no_member_comes_into_a_copy` in `hosted.rs`, and `members_and_websites_have_no_address_in_an_install` in `developers.rs` |
| How a club looks to its members, `/v1/members` | Closed at a team, like the pages it is for | `no_route_opens_for_the_login_or_the_key_of_another_team` |
| Sign up | An email is proven by a code before anything is made. The code works only with the half that the page was given, once, for 20 minutes, and not after five wrong ones. One that was not sent can never be right | `somebody_signs_up_alone_with_a_code`, `while_sign_up_is_closed_only_who_is_invited_makes_a_team` |
| What a team does about itself, `/v1/team` | It is about the team of the host name, and names no other. Changes are for an administrator with a session, never for a key, and closing needs a fresh sign in | `a_team_closes_itself_and_is_gone_after_a_month` |
| Invented people | Made in a new database, for a team with nothing of its own, and never put over a club, a person, or a plan, page or image. Nothing is sent to them | `invented_people_come_and_go_and_leave_nothing` |
| Deleting | Everything named by the team's id or its databases, and nothing else. Its files with its own rights. Signed papers, also before their day, by the one program that looks after teams. The address is not given out again | `a_team_closes_itself_and_is_gone_after_a_month`, `a_team_that_cannot_be_made_leaves_nothing_and_can_be_tried_again`, `a_team_nobody_uses_is_told_and_then_closed` |
| Address that looks like another | Reserved and lookalike names are refused | In `hosted/teams/address.rs`, `names_that_look_alike_are_one_name` |
| Update | A team is changed whole or not at all, and one that fails stops the release | `an_update_that_breaks_leaves_every_team_whole`, `an_updated_team_has_the_database_of_a_new_one` |
| Copy and restore | A copy is found only under the team it was made of, only one program reaches copies, and a restore opens the databases of that team alone. Staff, roles and keys stay as they are now, and so do machines that were switched off and people who asked for no more messages. Nothing that waited to be sent then is sent now | `one_team_is_put_back_and_the_others_are_not_touched`, `a_team_that_is_put_back_sends_nothing_twice_and_opens_no_door_again`, `a_copy_that_is_not_whole_changes_nothing`, and in `infra/test/template.test.mjs` "only the program that looks after teams reaches the copies of them" |
| Support | Only while an administrator lets it in, to read, and every visit is in the team's activity | `support_comes_in_only_when_let_in_and_can_change_nothing` |
| Whoever runs the server | A command that shows names, versions, sizes and last use | `a_closed_team_is_closed_and_can_be_opened_again` |
| Payment providers | None can be switched on, a team's files have no place for a question to one, and the function that calls them is not made on such a server. A notice from one is refused before anything is looked up, in the same words for every account. The database of each team refuses a real provider by itself as well, and one that comes back with a copy is switched off | `no_payment_provider_can_be_switched_on_for_a_team`, `a_team_asks_no_payment_provider_for_anything`, `the_database_of_a_team_takes_no_real_payment_provider`, and in `infra/test/template.test.mjs` "a demo has nothing that could reach a payment provider" for the condition both share |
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

A session notes which browser it is, to show it in the list of sessions. That note opens nothing.

Payments and member sign in are switched off on a server with many teams.

## What the walls do not cover

- **Names of databases.** A team's database user can enter the empty databases that every PostgreSQL server has, `postgres` and `template1`, and read the names of the others there. A name is a random id and says nothing about a team. It cannot read a table of another team.
- **One program serves all.** The same process works for one team after another. It holds connections for several at once, so the check at every checkout matters.
- **Whoever administers the AWS account** can reach the server and everything on it. The promise that nobody looks in is about the commands Harbor gives, and AWS's own log is where to check the rest.
- **On a person's own machine** the walls for files are only in the program. `serve --teams` is for trying it out.
- **The address check** on the sign up page tells anybody whether a team has an address. Going to that address says the same.
- **Any function that may ask the directory function a question** can ask it to throw a team's accounts away. It is the same right that lets a team sign in, and the program asks only for a team that is being deleted.
- **One reader for all.** Every team's database is read by the same function, from the same address. A firewall that lets that address in lets in Harbor, and the password says for which team.
- **One address for the email of all teams.** Somebody can call a club whatever they like, so a message can carry a name that is not theirs. It always comes from the address of this server, and a team sends at most 5,000 in a day.
- **One line for what is sent.** Messages and webhooks of all teams go out through the same program, 20 at once. A team with many of them can make another one's wait.
- **Password accounts** of teams stay when the whole stack is deleted. Delete the user pools in Cognito.

## Test the walls yourself

```sh
harbor serve --teams teams.localhost:4627 --listen 127.0.0.1:4627
```

It needs a database user that may make databases and users. Emails are left as files under `mail/requests`, in the folder of `--files`. Make two teams, and use what one gives you at the address of the other. [SECURITY.md](../SECURITY.md) says how to tell us what you find.
