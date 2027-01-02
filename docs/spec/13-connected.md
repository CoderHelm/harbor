# 13. Connected systems

A club works in Harbor from the first day, while its current system stays the system of record. Staff, members, doors, the website and the app talk to Harbor. Harbor sends each action to the current system and shows the answer. The switch at the end is a setting, and screens, codes and apps stay the same.

## Connect a system

Settings, Connections and data.

1. **Choose the system** and enter its address and key. The key is kept sealed and never shown again.
2. **Test the connection.** Harbor only reads. It shows the clubs it found, how much of each kind of data there is, and which rights the key does not have. `GET /v1/feeds/{source}/app` returns it.
3. **Match the clubs.** `GET /v1/feeds/{source}/clubs` suggests the club with the same name. For each one, staff choose the club in Harbor, a new club, or to leave it out. `PUT` saves it for all of them.
4. **Connect.** `POST /v1/feeds/{source}/connect` starts a [move](05-moving-your-data.md) for each club, with the planned day of the switch, and Harbor imports the data. A club that was in Harbor before keeps its name, time zone and settings.
5. **Turn on work in Harbor**, for each club and each kind of data. Everything is off at first. `PUT /v1/clubs/{id}/front` saves it, and refuses data for which the key does not have the rights.

Only a person who signed in within the last 10 minutes can enter a key or connect clubs, and never a key of the API.

## System of record

For each club and each kind of data, one system decides at any moment. `platform.run_by` and `platform.person_here` say which, and nothing else does.

| State | Who decides | What Harbor does with an action |
| --- | --- | --- |
| **Followed** | The current system | Refuses it and says where to do it. This is how a [move](05-moving-your-data.md) begins |
| **Connected** | The current system | Sends it through a connector, shows its answer and keeps a copy |
| **Harbor** | Harbor | Decides |

Connected is not a third side. `run_by` still says that the current system decides. `platform.connected` only says that Harbor may act there, and through what. The database refuses a direct change in both states.

Screens, routes and ids are the same in all three.

## Commands

Each action is a command: one row, saved before anything is sent.

| State | Meaning | What follows |
| --- | --- | --- |
| `held` | A switch is in progress, and the request was not sent. Never for anything about money | It is processed once, in the system that decides after the switch. After ten minutes it is refused |
| `saved` | Nothing was sent | It is sent once |
| `sent` | It left, and there is no answer yet | After its time is up it becomes `not_known` |
| `not_known` | It may or may not have been done | Harbor looks it up there. It never sends it again |
| `done` | Done there | The record is read back, so that the copy is what the other system says |
| `refused` | Certainly not done, with the reason | Nothing. Asking again is a new command |

- **An answer that got lost is not a no.** Payment providers advise the same: treat it as unknown and [find out before you repeat it](https://docs.stripe.com/error-low-level). Few systems document a way to have a repeated request recognised, so Harbor looks and never repeats.
- **"Not there" counts only later.** A request can still arrive after the one who asked gave up. Each connector says how late, and until then the command stays `not_known`. One that cannot say how late can only find that something is there. When it does not find it, a person looks.
- **What cannot be looked up is checked by staff.** It is on a list, with what to check.
- **One open command for one thing.** A second booking of the same class while the first is being checked gets the answer of the first. The database holds this.
- **For anything about money, the one thing is the payer** at that club, whatever the amount, the card, the bill or the person asking. While one of those has no confirmed result, no other is sent for that payer.
- **Nothing about money is queued.** If it cannot be sent now, it is refused on the spot, also when it gives money back, and nothing about it is carried over a switch.
- **Saved and sent are apart**, as in a [transactional outbox](https://docs.aws.amazon.com/prescriptive-guidance/latest/cloud-design-patterns/transactional-outbox.html). A queue may deliver twice, so the sender first leaves a mark that only one can leave.

`refused` is said only when it is certain: the other system said no, nothing ever left, it was turned away unread, or it can no longer arrive and is not there. Anything else is `not_known`, however long it was held before. For anything that decides what a person pays, staff check and record the result, even when Harbor finds nothing there.

| Result | What the person sees |
| --- | --- |
| Certainly not done | This was not done. Please try again |
| Not confirmed yet | We are checking whether this went through. Please do not do it again yet |

The person who asked waits up to eight seconds. After that they are told that it is being checked, and can ask for the result. The same is said when Harbor itself fails after saving the request: 503 `still_checking`. No failure says that nothing was done, because an earlier try may have been sent. When Harbor is too busy to answer, it asks to wait a moment and to see first whether it was done. `request.done` and `request.refused` are [events](04-api-and-events.md).

**The activity log names the person who asked,** a member of staff or a member, with a line for the request and one for the result: `cancel_membership.asked`, then `cancel_membership.done`, `.refused` with the words, or `.not_known`. The same goes for every action but a visit, which has the entry log.

**Needs attention** lists every request without a confirmed result, and every refusal that the person who asked has not seen yet. It stands at the top of the page, and only when something is in it. A refusal stays there until staff have informed them.

**A cancelled membership that the other system refuses** is not cancelled in Harbor either, and it stays under **Needs attention** until it has a last day there, because its charges go on. Somebody ends it in the other system. Harbor checks every day and removes the entry by itself. The entry has the days it has waited and the next charge, as far as the other system says so. When the member stays after all, a person records that. The club cannot switch before.

No system says beforehand whether Harbor's user may end memberships. The settings of the connection say that Harbor only learns it when it first tries, and after a refusal that each has to be ended there by hand.

| `type` of the refusal | Meaning |
| --- | --- |
| `no_right_there` | Harbor's user in the other system may not end memberships |
| `not_possible_there` | Harbor's user has no right for something else, or the other system cannot do it |

## Calls to the other system

On an own server Harbor calls the other system itself. On AWS the API and the worker have no way out, so they leave the request as a file under `reading/to-deliver/`. The carrier function sends it and leaves the reply. When the reply takes longer than the person waited, a job tells the worker. No function that calls out can reach Harbor's database.

| Rule | How |
| --- | --- |
| Only to the address of the connection | HTTPS with a checked certificate. The name is looked up once and only that public address is called, never a private one. A redirect is not followed |
| Only the calls the connector lists | Each is listed with its path and what it is for. A call that changes something is made only for its own kind of request |
| Nothing that takes money | Payments and sales are refused before anything is opened, whatever a connector lists |
| Sent once | The carrier writes a mark that only one can write before it sends a request. A message that a queue delivers twice finds the mark. If the carrier stops after the mark, nobody knows whether the request left, so it is looked up. Where the other system cannot be asked, staff read what to check there |
| A limit on time | 8 seconds for a call and 20 for a request with all its calls. After that nothing is sent |
| A few calls at once | 12 for each connection, and 8 of them for changes. With none free a question waits 0.3 seconds and then counts as not answered. A slow system holds up only its own clubs |
| The key | Kept sealed, and opened only where the call is made. It is taken out of every reply before anything else reads it |
| Who asks | The other system sees Harbor's key and nothing else: no token of a member and no address of a visitor |

**Last answer** on the page of the club is the time of the last reply. It stands still when the system is down.

## Coverage by area

| Area | Connected | Prepared before the switch |
| --- | --- | --- |
| Entry | Readers ask Harbor. Harbor knows its own codes, the other system's codes and the cards. A card given out or ended in Harbor is given out or ended there too | Codes of both kinds work at the readers before the switch, and for 14 days after it |
| Classes | The current system gives the place, also the last one | Bookings and the waitlist in its order are here already |
| Memberships and people | Done there by its rules and prices, then read back | Ids here never change |
| Dues | The current system bills and charges. Harbor never does | [Payer by payer](12-side-by-side.md), each proven to have stopped there |
| Payments | **Off for every real system.** Then the current system takes them. See [payments](#payments) | Harbor takes them once the last one there has ended |
| Messages | Harbor is silent about what the other system did | It starts to send with the switch |

## Classes

`POST /v1/bookings`, cancelling and marking who came are the same routes as before. While the other system decides:

| Answer | Meaning |
| --- | --- |
| The booking, as always | It is done there, and the copy is up to date |
| 409 `full` or another refusal | The other system said no, in its words |
| 202 with a request | Not confirmed yet. `GET /v1/requests/{id}` gives the result, and so does the same request with the same key |

- **Harbor's own booking rules do not count there,** so it shows none beforehand. The time when booking opens is the exception, where the club chose that.
- **The waitlist is decided there,** and shows here with the next update. "Number 2 on the waitlist" is shown only when the other system said the number, with the time it said so, and for a day. Otherwise staff and members read "On the waitlist", since Harbor may not know everybody who waits there.
- **A booking cancelled there is cancelled here.** Some systems remove it from their lists, so an update only shows that it is missing. That counts when the update has read the whole class and says so with [`all_bookings`](../import-format-v1.md), and never when an answer is missing or a row was refused. The place is free here before anybody who moved up is written.
- **A class that is not open for booking yet** is refused there as `booking_not_open`. Harbor remembers it for the class until the next full hour on the club's clock, and does not ask again before.
- **The club can type in when booking opens.** With `opens_by_rules` in the connection, the booking rule of the class says so, in days and hours before the start. Staff and members then read the day and the time, and nothing is sent before. After that the current system can still refuse.
- **An update older than a booking leaves it alone.** This goes by the time the files were taken. A system that sends old data under a new time can still undo a booking here until its next update.

### In the club's own app

| Route | While the current system decides |
| --- | --- |
| `POST /v1/me/bookings`, `DELETE /v1/me/bookings/{id}` | Done there |
| `POST /v1/me/entry-cards` | The code that system gives. When it does not answer, [Harbor's](#phone-entry-codes) |
| `POST /v1/me/memberships/{id}/changes` | A freeze or a cancellation is asked for there, as far as the plan lets a member do it. The preview says that the club may charge for it |
| `POST /v1/me/memberships`, `POST /v1/me/payment-pages` | Refused. Harbor sells nothing and collects nothing for another system |
| `GET /v1/me/balance` | `kept_elsewhere`, and no number |
| `GET /v1/me/visits` | Visits through Harbor's doors and desks. `kept_elsewhere` names each club where another system has visits that are not in the list. After the switch it has the day the list begins |

**Members** book and cancel with `POST /v1/me/bookings` and `DELETE /v1/me/bookings/{id}`, in the club's own site and app as well. The site and the app show the club and its timetable as soon as Harbor sends something to the current system, and no plan there can be joined online until the switch.

- **The app keeps its sign-in with Harbor.** When the current system does not answer, a member gets Harbor's entry code, 503 `not_reachable` or 202, never 401 or 403, so no app signs them out.
- **202 has the request with its `url`.** `GET /v1/me/requests/{id}` gives the result, and only to the member who asked. `GET /v1/me/requests` lists what is still open, so a page that is opened again shows it.
- **A member always sees what is open.** A request has the name of the class or the plan, and when the class starts. Harbor's pages show it on the first page, at the class and with the bookings. After two minutes they say to see the front desk before coming. A refusal stays in sight until the member has read it, and says whether the booking still stands.
- **Before a club connects or switches,** `GET /v1/me` has `not_yet`, and the member's pages say to keep using the app or website of today. Nothing can be pressed there that would not work.
- **A refusal is in Harbor's words.** Staff see what the current system answered.

## Memberships and people

The same routes as before again. A 202 whose request is `done` means done there, and shown here after the next update.

| Action | Connected |
| --- | --- |
| Add a person, change a name or birth date | Done there, then written here under one id |
| Preferred name, category, home club, clearing a birth date | Refused with the reason. Do it there |
| Freeze until a day, end a freeze, leave on a day | Asked for there. The last day shows here at once, a freeze after the next update |
| Sell a membership at the usual price to a person who pays it themselves | Asked for there with the price that was shown. Another price there is a refusal |
| Another price, plan, payer, club or person, add ons, a fee or terms set aside | Refused with the reason. Do it there |

- **The other system's terms count.** The preview is worked out from the copy and says so. It also refuses what could not be asked for.
- **A freeze or a cancellation can cost a fee there.** The preview says that the other system may charge, before anything is asked for. Harbor does not know the amount.
- **Harbor sends all of a change or none of it.** What the other system cannot accept is never left out without a refusal.
- **These requests are about money,** except those about a person. A payer has one at a time, none is held for a switch, and only a person can record that one was not done.
- **A request keeps the name and contacts it was asked with.**

## Entry

A person is standing at the door, so it never waits for the other system longer than the club allows, 3 seconds at first. The desk says at once that it is checking. A gate waits a second more than that for Harbor, so that it never goes by its own list while an answer is on its way. When its link is down, it notices within 1.5 seconds.

1. **An answer asked ahead.** Harbor asks when a member opens their card and before a class they booked. A fresh one, 10 minutes at first, decides, whether yes or no.
2. **Asking now**, where Harbor can call out by itself.
3. **The desk.** While the other system does not answer, nobody is let in by Harbor alone, and staff look at the person there.
4. **The copy**, only at a club that chose it: the same rules Harbor uses for itself, on the copied membership. Somebody whose membership was frozen or ended there since could then come in, so only an administrator who has just signed in can choose it, or allow older data. The desk reads each time that there was no answer and how old the data is, and the audit log has `entry.without_answer` for each such entry, also for a door that had no connection. What the copy cannot answer goes to the desk, such as a person it does not know, or a copy that is older than the club allows.

A block always counts, however old the copy is.

**Harbor also asks about the card itself,** wherever the other system knows its cards. When it says that nobody has this card, the card does not open the door, also when its holder may come in. Staff read that the card has ended there. Harbor remembers it, so that the copy does not let it in later. The next complete read takes ended cards away.

**Each door has the ID that the other system uses for it.** It is typed in once, with the connected data. Some systems say who may come in only for a door they know. There, a yes for one door opens no other, and a door without an ID stays closed unless the club has allowed it to open by the data in Harbor. A desk without an ID lets nobody in by itself. It says that it is not linked yet, and staff who may make exceptions let somebody in with a reason. So entry cannot be connected while a desk of the club has no ID there, and Harbor names each one, and each door. The page of the club and the page of the connection list each door that has no ID, also before the first scan.

**A code that nobody has can be given to somebody** only when the other system has said that it does not know the code either. Without that answer the desk is not offered it, and the API refuses it.

**The words of the other system are for staff.** A door says "Please ask at the front desk".

The visit is written there afterwards, once. If the other system would have refused it, the visit is on a list for staff.

- **After three failures in a row Harbor stops asking for 30 seconds**, so that a queue at the door does not wait for each one.
- **Some systems write a visit when they are asked.** A connector says yes, no or not known. Only after a no does Harbor write the visit itself, and only then does it ask ahead. After a yes, asking was enough.
- **Visits that Harbor could not send are counted.** That is each one where it is not known whether asking wrote it, and each one the copy let in where Harbor does not write visits. The page of the club shows how many, since when and why.
- **The other system is asked before the photo.** The desk asks for a missing photo only after a yes, and skipping it never opens past a no. Where asking writes a visit, that yes waits up to 10 minutes at the desk, so taking the photo costs no second visit.
- **If the other system names another person than Harbor's copy does,** the door stays shut and the desk decides.
- **A member of a club that Harbor runs already,** at one that is still connected: Harbor decides on that membership. A block at the club counts either way.
- **On AWS** the question goes [through a function of its own](#calls-to-the-other-system). The time a door waits is the same, with the way there and back in it.

### Phone entry codes

| Must hold | How |
| --- | --- |
| A picture sent to a friend stops working | The phone makes a new code every 15 seconds. It is good for 30 seconds and 20 more for clocks, and each code once at any door |
| A phone without network opens the door | The phone signs the time with its own key. It needs nothing from Harbor |
| Nothing about the person is in it | A random number, the time and a signature |
| A reader without network can check it | Its list, signed by Harbor, has the public half of each phone's key, and until when each phone is good |
| A stolen reader cannot make codes | It holds public keys only |

The usual answer is a [time-based code](https://www.rfc-editor.org/rfc/rfc6238) as in [rotating wallet passes](https://developers.google.com/wallet/generic/resources/rotating-barcodes). To check one, a reader has to hold the secret it is made from, and one stolen reader could then make a code for everybody. A signature has no such secret.

**The format.** `HB2`, then base32 without padding of 84 bytes: the pass (16), the time in seconds (4, big endian) and an ECDSA P-256 signature (64, r then s) over `harbor entry code 2`, the pass and the time. That is 138 capital letters and digits.

**For an app that signs nothing,** Harbor makes the code. It is `HB3`, then the same 84 bytes with an Ed25519 signature by Harbor over `harbor entry code 3`, the pass and the time. The app draws whatever text it gets, so nothing in it changes on the day of the switch.

- **It is good for 40 seconds,** and an app asks for the next one after 30. Harbor's clock makes it and checks it. A reader without network allows 20 seconds more for its own clock.
- **It opens each door once.** The member may pass the lobby and the turnstile behind it with one code. So a friend with a picture could pass another door of the same club within those 40 seconds. The desk then sees where the person has just come in.
- **It is weaker than a code from the phone.** It needs a network. Whoever has the sign-in of such an app can ask for codes on any device until it ends, and whoever has Harbor's signing key can make codes for everybody.

- **A pass only identifies a person. It never grants entry.** A reader with network asks each time. So a block counts at once, however long the phone was offline.
- **A reader without network goes by its list,** which is good for 24 hours at first. A block made while the reader is cut off is late there, and nowhere else.
- **The code of an app opens only the clubs of that app,** at a reader with network and without.
- **A pass ends** with the sign-in it belongs to, with a new phone, with the right to act for a child, on the child's 18th birthday, or after 30 days in which the phone did not reach Harbor. It can move to another phone three times a day.
- **A door without network cannot hear of a sign-out.** A person who signed out or left can still come in until its list ends. That is 24 hours, or what the club chose, up to 168. While the other system decides, it is 24 at most, since that system can stop somebody without a door hearing of it. The club's own number stays saved and counts after the switch. The page of doors shows how old each list is.
- **What stays possible:** a live video of the screen. The member's photo at the desk is the answer to that.
- **While the other system decides,** the same card shows the code it gives, for its own readers and for Harbor's. Harbor asks for it when the member opens the card and does not keep it. How long such a code lives is up to that system. If it does not answer, the card shows Harbor's code, which only Harbor's readers take.
- **Members of the club's app need not sign in again.** Their sign-in in the current system can [come over to Harbor](11-developers.md#from-the-clubs-current-system) for entry and bookings.

## Payments

The other system takes them, by its own payment call and from what the payer has on file there. One system knows the debt, so one system collects it. Harbor never does, and its page of payments shows none of them: what is owed changes with the next update.

**It is off for every real system.** Harbor says so and refuses to turn it on, until a connector has shown each of these with a test payer. The pretend system passes all of them.

| What can happen | What has to be true first |
| --- | --- |
| The other system's own run charges the same debt | Its payment call lowers what is owed at once, and refuses more than is owed |
| The answer to the call is lost | The payment can be found there by Harbor's reference. A plain yes or no is not enough |
| It is written there twice | The same search shows both |
| A bank takes a payment back | The search says whether a bank is still at it |

`POST /v1/payments` with `how: "stored"` is the same route as in a club that Harbor bills. While payments are connected, it answers 202 with the request:

- **A payer has one pending payment at a time,** whatever the amount, the card or the person asking.
- **A bank debit stays `checking` until the bank has confirmed the result.** Harbor checks again automatically. When the debit is returned, staff record the result and inform the payer.
- **A duplicate is never a yes.** It is listed under **Needs attention** with the payer's name, for staff to refund one.
- **Not found is not a no.** Only a person who signed in within the last 10 minutes can record the result of a request about money, with a note, and never a key. Harbor checks there once more before it accepts the result. While a bank has not confirmed the payment, no result can be recorded.
- **A late arrival is found.** When a payment was recorded as not done, Harbor keeps checking for 70 days. If it arrives, it is listed under **Needs attention** again, and the club cannot switch until it is resolved.
- **A payment that cannot be sent now is refused,** and never kept for later. While one is open, the club cannot switch.
- **Giving money back** is done there.

**Cash, checks and transfers are refused in Harbor for every payer that the other system bills,** also where nothing is connected. Written down only here, the other system would charge for them again. This holds at the front desk too. A deposit for such a payer stays on the list. What Harbor billed itself, such as the shop or a gift card, takes money as always.

## Rule comparison

While connected, Harbor also applies its own rules to each booking, at the same moment and on the same facts. It never acts on the result. When there is none, the booking continues without it. GitHub did the same with [reads only](https://blog.github.com/developer-skills/application-development/scientist/), for the same reason: a trial may not change anything.

It does the same with **the fees for a late cancellation and a missed class.** When the other system does not report what it charged, nothing is compared. The page then shows how often that was and how much Harbor would have charged, so that staff can check a few of them there.

`GET /v1/clubs/{id}/front/compared` says how many were compared, how many agreed, and where they did not. A difference stays open until staff record the reason, and an open one blocks the switch. It takes a person who is signed in: an API key cannot record it. Types of class that move first ask for their own differences only. A group of people that moves first asks for none, because the rules for classes stay with the club.

**Not compared:** doors, and the price of a membership. Amounts are compared by the [billing check](12-side-by-side.md) before every switch.

A rehearsal of the whole switch is refused while any data is connected, because Harbor would decide for a moment. Rehearse before connecting.

## Switch

Each club has one page and one button. **Before you can switch** lists what is open. The switch is refused while

- an action is still being checked,
- a payment, a bank debit or anything else about money has no confirmed result, there or here. The page names the payer,
- a rule difference has not been reviewed,
- Harbor cannot do that part itself, such as a waitlist whose order the other system did not say.

`GET /v1/clubs/{id}/front` lists all of it, and warns of a copy that is older than the club allows.

Pressing it first holds new actions for up to a minute, until the last answers are in. Doors go on asking who may come in, unless a question would write a visit there. Then one transaction checks everything again and changes who decides. An action is either before the switch or after it, never both: each saves who decided while the switch cannot happen.

- **People see that the request is waiting to be processed**, at the desk and in the app, and not an error. What they asked for is saved as `held`. Anything about money is refused, and they are asked to try again.
- **Held requests are processed automatically**, once, in the system that then decides.
- **If requests are still open after a minute, nothing is switched.** The page shows what was still open, and held requests are processed in the current system.

Going back is one press until Harbor has billed or taken any money. `money_since` says it. A sale at the desk and a booking fee count. After that it is the [careful handover](12-side-by-side.md).

### Final payments

A bank can take a debit back for days, so one that is still open in the other system and a bill from Harbor could both be collected. A connector that can find out fills the list automatically after the switch, and asks again every hour what is open. Where it cannot, Harbor asks, for every switch and not only a connected one:

- **`GET /v1/moves/{id}/turns/{turn}/payers` lists every payer.** `last_charge` is `not_said` for everybody who pays there automatically and not surely by card. Harbor does not know when they were charged last, so it leaves nobody out for that.
- **A person records the result,** with how they confirmed it: it has ended, or it ends on a day. `PUT .../last-charges` does it for one payer or many, and `settled` in the confirmation for everybody who is left.
- **Until then Harbor bills that payer nothing.** Other payers are not affected. After the day that was named, the next bill has what was held back.
- **Payers on hold stay listed.** The same list says who is `held` and what has fallen due for them so far, every day until the last one is settled. They are also under what needs attention, as people who are not billed yet.
- **Only a person who signed in within the last 10 minutes can record it,** never a key.
- **It can be taken back,** such as when the bank returns the debit after all.

A payer who pays by card is only listed when a person adds them.

## Risks and tests

The last column is the test that proves it.

| Risk | Protection | Test |
| --- | --- | --- |
| One bill charged twice? | While connected Harbor charges nothing. Dues move payer by payer, and neither system charges in between | `nothing_is_charged_while_a_club_changes_hands`, `a_debt_is_paid_there_once_and_its_own_run_charges_nobody_again` |
| A payer charged again while the first try is unknown? | A payer has one request about money at a time, and only a person can record that it was not done | `a_payer_has_one_request_about_money_at_a_time`, `a_payment_whose_answer_is_lost_is_found_and_never_asked_for_again`, `a_payment_that_never_arrived_waits_for_a_person` |
| Harbor itself fails after sending something? | It says that it is being checked, never that nothing was done. The same key asks again | `a_failure_of_harbor_after_sending_is_never_told_as_nothing_done`, `a_booking_or_a_cancel_that_was_sent_is_never_told_as_nothing_done`, `a_mark_in_the_roster_that_was_sent_is_never_told_as_nothing_done`, `what_was_sent_about_people_and_memberships_is_never_told_as_nothing_done`, `a_membership_whose_sale_was_sent_is_never_told_as_not_sold`, `no_failure_claims_that_nothing_was_done` |
| A Harbor that was put back to an older day, or a copy of it, asks again for what it does not know any more? | Before a payment or a new membership, the other system says which ones are there with a mark of Harbor. One that Harbor has no record of comes onto the list, and nothing is sent | `a_database_put_back_to_an_older_day_never_asks_for_a_payment_again`, `a_membership_that_only_the_other_system_knows_is_not_sold_again`, `a_payment_is_not_sent_while_nobody_can_say_what_is_there` |
| A payment of one team reaches another, on a server with many teams? | Each team has a database of its own, and every request is saved, sent and looked up from there | `a_payment_of_one_team_is_taken_only_there`, `a_payment_on_its_way_is_looked_up_ended_and_waited_for_only_by_its_team` |
| Its own run charges what was just paid? | It took the payment itself, so nothing is owed | `a_debt_is_paid_there_once_and_its_own_run_charges_nobody_again` |
| One payment there twice? | It is never a yes. Staff refund one | `a_payment_that_is_there_twice_is_on_the_list_with_the_payer` |
| A bank that returns a debit? | It is open until the bank has confirmed the result | `a_bank_debit_is_open_until_the_bank_has_said_how_it_ended`, `a_debit_the_bank_returned_is_owed_again_and_ended_by_a_person` |
| Cash taken here and charged there? | Harbor refuses it while the other system bills, also at the front desk | `the_front_desk_takes_no_cash_for_a_debt_of_the_other_system`, `money_in_the_hand_is_refused_wherever_the_other_system_bills`, `money_that_harbor_cannot_write_there_is_refused` |
| It arrives after it was recorded as not done? | Harbor keeps checking, and staff are informed | `a_payment_that_arrives_after_it_was_called_not_done_is_shown_to_a_person` |
| A payment recorded as not done too early? | Only a person can record it, never a key, and Harbor checks there first | `harbor_looks_there_before_it_believes_that_nothing_was_taken`, `a_debit_the_bank_returned_is_owed_again_and_ended_by_a_person` |
| A result recorded without the permission to ask for it? | It takes the permission for the same thing, and for money a person who signed in just now | `a_payer_has_one_request_about_money_at_a_time` |
| Two records of a person made one while something of theirs is open? | It waits until the result is confirmed | `two_records_become_one_only_when_nothing_of_theirs_is_open` |
| Money carried over a switch? | It is never held. A switch is refused at once until its result is confirmed, and the page names the payer | `nothing_about_money_waits_for_a_switch`, `a_switch_waits_for_money_and_names_the_payer`, `a_switch_is_refused_at_once_while_a_payment_is_open` |
| A debit still open there, and a bill from Harbor? | Harbor bills no payer whose last payment there is open or not confirmed | `nobody_is_billed_while_their_last_payment_there_is_open`, `the_other_system_fills_the_list_of_last_payments` |
| A payment missed? | A payer charged by neither side is listed with the days and the amount, and a payer on hold with what has fallen due | `nobody_is_billed_while_their_last_payment_there_is_open` |
| A booking doubled? | One open command for a person and a class, and one row, known by its id in both systems | `a_booking_whose_answer_is_lost_is_one_booking`, `the_other_system_gives_the_last_place` |
| A person or a membership made twice? | One request, one id in both systems. What the other system named without telling Harbor comes only with its update | `a_new_person_is_one_person_in_both_systems`, `a_new_person_whose_answer_is_lost_is_found_and_not_made_again`, `a_freeze_and_a_last_day_are_asked_for_there` |
| A price that was not shown? | The price goes along with the request, and another one there is a refusal | `a_membership_is_sold_there_at_the_price_that_was_shown` |
| Half of a change made? | It is refused as a whole, already in the preview | `what_the_other_system_cannot_be_told_is_refused_before_it_is_saved`, `a_name_is_changed_there_and_then_here` |
| A booking lost? | An older delivery from the other system never removes what was done after it was taken | `an_older_update_never_undoes_a_booking` |
| A queue delivers a request twice, or late? | One mark for each request, and nothing is sent after its time | `the_second_function_carries_a_booking_once_however_often_it_is_told`, `an_errand_that_waited_too_long_is_not_sent_and_that_is_certain` |
| The line is cut after the other system did it? | It is looked for there, and never sent again | `an_answer_lost_on_a_real_line_is_one_booking`, `no_answer_in_its_time_is_being_checked_and_found_later` |
| A request that goes somewhere else? | Only the public address of the connection, and no redirect | `only_the_public_address_of_a_name_is_called`, `a_system_that_sends_harbor_elsewhere_is_not_followed` |
| A name that leads somewhere else after the check? | The address that was checked is the one that is called, with a certificate for the name | `a_name_that_changes_after_the_check_is_called_where_it_was_checked` |
| The carrier stops halfway? | The mark is there, so nobody sends it again, and what came of it is looked up | `a_stop_between_the_mark_and_the_sending_is_looked_up`, `a_stop_between_the_sending_and_the_answer_is_looked_up` |
| A lost answer that cannot be looked up? | Staff read what to check in the other system, and record it | `staff_are_told_what_to_look_at_when_harbor_cannot_look` |
| A fee for a freeze or a cancellation there? | The desk reads that the other system may charge before anything is asked for | `what_the_other_system_cannot_be_told_is_refused_before_it_is_saved` |
| A connector that asks for more than it may? | The carrier holds every call against the list, and refuses what takes money | `a_call_that_is_not_on_the_list_or_takes_money_never_leaves` |
| The key in a log, an error or the activity? | It is taken out of every reply, and no table holds it | `the_key_of_a_connection_is_never_written_down` |
| A member's token or address sent along? | Each call is made anew, with Harbor's own key only | `a_class_is_booked_and_cancelled_over_a_real_line` |
| One slow system holds up the others? | A few places for each connection | `a_slow_system_holds_up_only_its_own_clubs`, `a_system_that_is_gone_refuses_at_once_and_its_last_answer_stands_still` |
| One team uses the connection of another? | The key is kept under the team, and the request is read from the team's own place | `an_errand_of_one_team_opens_no_key_of_another` |
| The same sent twice? | Only one sender can leave the mark, and the database refuses a second | `it_is_done_there_once_however_often_it_is_sent`, `the_database_refuses_a_second_sending` |
| An answer lost? | It is unknown until it is found, and found by looking | `a_lost_answer_is_found_and_never_sent_again`, `not_there_counts_only_when_it_can_no_longer_arrive` |
| A visit that nobody counts? | Harbor sends it, or shows that it did not | `where_asking_is_no_visit_harbor_sends_it`, `where_asking_is_a_visit_nothing_is_sent_or_missing`, `where_nobody_knows_whether_asking_is_a_visit_staff_see_how_many_may_be_missing`, `a_visit_by_the_copy_is_shown_where_harbor_must_not_send_it` |
| A card that ended there and still opens a door? | Harbor asks about the card and not only about the person | `a_card_that_ended_there_opens_nothing_though_its_holder_may_come_in`, `a_card_from_harbor_that_ended_there_opens_nothing`, `the_next_read_takes_ended_cards_away` |
| A question about the wrong door? | Each door is asked about by the ID it has there, and a yes counts for that door | `a_door_is_asked_about_by_the_id_it_has_there`, `a_yes_for_one_door_opens_no_other`, `a_door_without_an_id_is_never_opened_by_the_copy_unless_the_club_chose_it` |
| A photo that is skipped? | The other system is asked first. After its no nobody is asked for a photo, and leaving it out opens nothing | `a_photo_is_asked_for_only_after_the_yes_of_the_other_system`, `no_word_about_a_photo_opens_past_a_no_of_the_other_system`, `a_photo_costs_no_second_visit_where_asking_is_one` |
| A made-up phone code? | The name in a code proves nothing. Only the other system can check the code, and without its answer the desk decides | `a_code_of_a_phone_is_good_only_when_the_other_system_says_so` |
| A phone code in a log or on a list of cards? | It is refused as a card and saved nowhere | `a_code_of_a_phone_is_no_card_and_is_kept_nowhere` |
| A member locked out? | A timeout is never a yes or a no. The desk decides, or the copy where the club chose that | `no_answer_is_never_a_no`, `after_three_silences_nobody_waits_for_a_while`, `doors_go_on_through_a_switch` |
| A wrong person let in? | An ended card, a second use of a code and two systems that name different people never open a door | `a_wrong_person_never_comes_in`, `a_code_from_a_phone_opens_one_door_once` |
| A phone that signed out, or a child's code after a right ended? | The sign-in, the right and the age are looked at each time a code is used | `signing_out_ends_the_codes_also_at_a_door_without_its_link`, `a_right_taken_back_ends_the_code_of_that_child_and_no_other`, `a_childs_code_ends_on_the_18th_birthday_in_the_club` |
| A stop in the middle? | Everything that was `sent` when Harbor stopped becomes `not_known` and is looked up | `what_stopped_halfway_goes_on` |
| A booking in the middle of a switch? | It is made once: there before it, or in Harbor after it | `a_booking_in_the_middle_of_a_switch_is_made_once_in_harbor` |
| A payment in the middle of a switch? | It waits until the switch is written, and is never sent to the other system after it | `a_payment_pressed_in_the_middle_of_the_switch_is_never_sent_there` |
| A difference that was missed? | It is listed and blocks the switch until staff record the reason | `what_harbor_would_have_said_is_compared_and_looked_at_before_a_switch` |
| A fee that Harbor would charge and the other system does not? | It is a difference like any other | `what_a_late_cancel_costs_is_compared_with_what_harbor_would_charge` |
| An answer on its way when the button is pressed? | The switch waits for it, up to a minute | `a_switch_waits_for_the_last_answer_and_then_harbor_decides` |
| Who asked for it? | The activity log names the person who asked, and the result | `the_log_says_who_asked_and_how_it_ended` |
| A switch while something is open? | The database refuses it. A held request is processed once, in the system that then decides | `harbor_takes_over_only_when_nothing_is_on_its_way`, `what_a_switch_held_goes_on_once_in_the_system_that_decides` |
| A held request that is forgotten? | It ends as done or refused, and staff see it until the person who asked was informed | `what_was_held_ends_where_somebody_sees_it`, `what_was_held_and_sent_is_never_called_refused_while_nobody_knows` |

## Writing a connector

A connector is a Rust type that implements `harbor_core::acting::Connector`. It can live outside Harbor. It says what it can do, lists every call it makes, turns an action into calls, and reads the answers. It is never given the database, the network or the key.

`harbor_core::acting::trial` holds the tests that every connector has to pass, against its own recorded answers. They are the ones the pretend system passes: lost answers before and after the work was done, late arrivals, refusals, unexpected answers, and the same command twice.

**One that can take a payment or sell a membership also lists what is there with a mark of Harbor.** Harbor asks for that list right before each of them, and sends nothing when it cannot have it.

## Fault testing

`cargo run -p harbor-server --example old_system` starts a program beside Harbor that puts the pretend system behind a club. It needs `DATABASE_URL`, prints its address, and is in no install.

| Route | What it does |
| --- | --- |
| `POST /clubs/{id}/known` | Says that the club moves from the pretend system. The club needs a move. After it, `PUT /v1/clubs/{id}/front` of Harbor chooses which data is connected |
| `PUT /clubs/{id}/system` | What the system knows: `people`, `sessions`, `bookings`, `memberships`, `prices`, `payments`, `late_fee_minor`. All can be left out. A person has `owes_minor`, and `by_bank` when they pay by bank debit |
| `GET /clubs/{id}/system` | Everything in it now, with visits and payments. A payment has `person`, `amount_minor`, `at`, `by` (`staff`, `run` or `program`), the `note` with Harbor's reference, and `state` (`collected`, `on_its_way`, `returned`) |
| `PUT /clubs/{id}/next` | A list, one for each of the next calls: `"down"`, `"lost_on_the_way"`, `"answer_lost"`, `"twice"`, `{"late": 8}`, `{"slow": 3}`, `"nonsense"`, `"bad_gateway"`, `"bad_gateway_after"`, `"wrong_key"` |
| `POST /clubs/{id}/staff/payments/new` | Its own staff take a payment: `person`, `amount_minor`. `bookings/new` and the others work the same way |
| `POST /clubs/{id}/staff/payments/run` | Its own run charges every person who owes something |
| `POST /clubs/{id}/staff/payments/end` | The bank has confirmed the result of a debit: the payment's `id`, and `returned` when it came back |
