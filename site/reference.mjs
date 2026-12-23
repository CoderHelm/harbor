/**
 * The order and the titles of the API reference: parts, then resources, then routes.
 * Everything else about a route comes from web/openapi.json. `npm test` fails while a route is missing here, or is here and gone there.
 *
 * A route is [operationId, title, sentence]. The title is a verb and what it is done to. Without a sentence of its own a
 * route has the summary its code gives it. `object` is the shape that says what a resource is.
 */
export const REFERENCE = [
  { name: "Members and families", resources: [
    { slug: "people", name: "People", object: "Person", about: "Everyone a club knows: members, their family, and people who only pay for others.", routes: [
      ["findPeople", "List people", "Lists people by name, or finds them by name, email, phone or card number."],
      ["readPerson", "Get a person", "Returns one person with their contacts, household, memberships, accounts and notes."],
      ["addPerson", "Create a person", "Creates a person without a membership."],
      ["changePerson", "Update a person", "Changes the fields you send and leaves the others as they are."],
      ["readFamily", "Get a person's family", "Returns a person's households, relationships, blocks and companies."],
      ["readTimeline", "Get a person's timeline", "Returns what was done to a person's memberships, household and record, and what is planned."],
      ["addNote", "Add a note", "Writes a note on a person's record."],
      ["comparePeople", "Compare two people", "Returns two records side by side, to look at before they are merged."],
      ["mergePeople", "Merge two people", "Moves everything from the other record to this one. The other id goes on working."],
    ] },
    { slug: "households", name: "Households", object: "Home", about: "People who live together or are looked after together.", routes: [
      ["startHousehold", "Create a household", "Creates a household."],
      ["renameHousehold", "Rename a household", "Changes the name of a household."],
      ["addToHousehold", "Add a person to a household", "Adds a person to a household, or moves them into it from another."],
      ["changeHouseholdRole", "Change a person's household role", "Changes the role of a person in a household. A new main contact replaces the one before."],
      ["leaveHousehold", "Remove a person from a household", "Takes a person out of a household. Their memberships, relationships and rights stay as they are."],
    ] },
    { slug: "relationships", name: "Relationships", object: "TieMade", about: "What one person may do for another, such as a parent for a child.", routes: [
      ["addRelationship", "Create a relationship", "Gives one person rights for another."],
      ["changeRelationship", "Update a relationship", "Changes what one person may do for another, or until when."],
      ["endRelationship", "End a relationship", "Ends a relationship. Its rights stop at once."],
    ] },
    { slug: "blocks", name: "Blocks", object: "Block", about: "What a person is not allowed to do, at one club or at all of them.", routes: [
      ["blockPerson", "Block a person", "Stops a person from entering, booking, buying or signing in."],
      ["liftBlock", "Remove a block", "Ends a block at once."],
    ] },
  ] },
  { name: "Plans and memberships", resources: [
    { slug: "plans", name: "Plans", object: "Plan", about: "What a club sells, with its prices.", routes: [
      ["listPlans", "List plans", "Lists every plan with its prices at each club."],
    ] },
    { slug: "memberships", name: "Memberships", object: "HeldMembership", about: "A plan that one person holds and one person pays for, who can be the same.", routes: [
      ["readPersonMemberships", "List a person's memberships", "Lists every membership of a person, with what is planned for each."],
      ["readMembership", "Get a membership", "Returns one membership."],
      ["previewMembership", "Preview a new membership", "Returns what a membership would cost and cover. Nothing is saved."],
      ["joinMembership", "Create a membership", "Sells a membership. A key can name another payer only when that person already pays for a membership of the holder."],
      ["readMembershipChoices", "List membership choices", "Lists what there is to choose from when a membership is sold or changed."],
      ["listEndlessFreezes", "List freezes without an end", "Lists memberships whose freeze has no last day. The plan is not paid until the freeze is ended."],
    ] },
    { slug: "membership-changes", name: "Membership changes", object: "Made", about: "Freezing, ending and changing a membership, now or from a later day.", routes: [
      ["listUpcomingChanges", "List planned changes", "Lists every planned change, soonest first."],
      ["previewMembershipChange", "Preview a change", "Returns exactly what a change would do. Nothing is saved."],
      ["changeMembership", "Change a membership", "Makes a change or schedules it. Send the version its preview gave. Only a person can change who pays."],
      ["undoMembershipChange", "Undo a change", "Undoes a change that has not taken effect yet, or one made today. Send the version of the membership. Only a person can change who pays."],
    ] },
    { slug: "price-increases", name: "Price increases", object: "Increase", about: "A new price for everyone on a plan, drafted first and then scheduled.", routes: [
      ["listPriceIncreases", "List price increases", "Lists the price increases there are."],
      ["readPriceIncrease", "Get a price increase", "Returns one price increase with its totals."],
      ["draftPriceIncrease", "Draft a price increase", "Counts and prices the change for everyone on a plan. Nothing changes until it is scheduled."],
      ["listPriceIncreaseMembers", "List the members in a price increase", "Lists the members a price increase is for."],
      ["leaveOutOfPriceIncrease", "Leave a member out of a price increase", "Leaves one member out of a drafted increase, or puts them back."],
      ["commitPriceIncrease", "Schedule a price increase", "Schedules a drafted increase for everyone in it."],
      ["dropPriceIncrease", "Delete a drafted price increase", "Drops a drafted increase. Nothing changes for anyone."],
    ] },
    { slug: "companies", name: "Companies", object: "Company", about: "Employers that pay a part of a membership for their people.", routes: [
      ["listCompanies", "List companies", "Lists companies, or finds them by name."],
      ["readCompany", "Get a company", "Returns one company with its agreements and its people."],
      ["addCompany", "Create a company", "Creates a company."],
      ["changeCompany", "Update a company", "Changes the name of a company or its contact."],
      ["addAgreement", "Create an agreement", "Records what a company agreed to pay, and for whom. Takes a person who has just signed in."],
      ["changeAgreement", "Update an agreement"],
      ["addEmployees", "Add people to a company", "Puts people on a company's list. An email that Harbor knows is matched to its record."],
      ["removeEmployee", "Remove a person from a company"],
      ["changeCompanyBilling", "Update a company's billing", "Changes what a company's bills say and where they are sent. Send the version of the company."],
    ] },
  ] },
  { name: "Classes and rooms", resources: [
    { slug: "schedule", name: "Schedule", object: "Timetable", about: "The timetable of a club, and the lists it is built from.", routes: [
      ["readSchedule", "Get the schedule", "Returns a club's timetable for up to 45 days."],
      ["readScheduleSetup", "Get the schedule setup", "Returns the activities, spaces, rules and every list the schedule chooses from."],
      ["publishSchedule", "Publish the schedule", "Publishes planned classes. With `dry_run` it only returns which they are. Classes that another system still runs are never among them."],
    ] },
    { slug: "sessions", name: "Classes", object: "ClassSession", about: "One class on its day. The API calls it a session.", routes: [
      ["readScheduledSession", "Get a class", "Returns a class with its roster and waitlist."],
      ["addSession", "Create a class", "Adds a class to the schedule."],
      ["changeSession", "Update a class", "Changes a class. Everyone booked is told when the time, room or instructor changes."],
      ["cancelSession", "Cancel a class", "Cancels a class. It needs a reason."],
      ["markAttendance", "Record attendance", "Checks people in, or marks them as absent."],
    ] },
    { slug: "patterns", name: "Weekly patterns", object: "Pattern", about: "A class that repeats every week, and makes the classes on each day.", routes: [
      ["listPatterns", "List patterns", "Lists the weekly patterns of a club that are still running."],
      ["addPattern", "Create a pattern", "Creates a weekly pattern and its first classes. With `dry_run` nothing is saved."],
      ["changePattern", "Update a pattern", "Changes a pattern and the classes it made from a day on. Everyone booked is told. Nothing changes if any class cannot move."],
      ["endPattern", "End a pattern", "Ends a pattern. Its classes after the last day are cancelled."],
    ] },
    { slug: "activities", name: "Activities", object: "Activity", about: "What is taught, and how each club does it.", routes: [
      ["addActivity", "Create an activity", "Creates an activity for every club or for one."],
      ["changeActivity", "Update an activity", "Changes an activity. Classes already on the schedule keep what they were made with."],
      ["setActivityClub", "Set what differs at one club", "Sets what one club does differently. Leave a value out where it is the same."],
      ["addActivityGroup", "Create an activity group", "Creates a group of activities."],
      ["changeActivityGroup", "Update an activity group", "Changes a group of activities."],
    ] },
    { slug: "spaces", name: "Spaces", object: "Space", about: "Rooms, courts, rinks and pools, and the times they are kept free.", routes: [
      ["addSpace", "Create a space", "Creates a room, a court, a rink or a pool."],
      ["changeSpace", "Update a space", "Changes a space."],
      ["addHold", "Reserve a space", "Keeps a space for upkeep, a rental or your own use."],
      ["removeHold", "Release a space", "Frees a space that was reserved."],
    ] },
    { slug: "rentals", name: "Rentals", object: "Rental", about: "Requests to rent a space, and the answers to them.", routes: [
      ["listRentals", "List rentals", "Lists requests to rent a space. The ones waiting for an answer come first."],
      ["askRental", "Request a rental", "Asks to rent a space. Nothing is reserved until it is approved."],
      ["answerRental", "Answer a rental request", "Approves a request, which reserves the space, or declines it with a reason."],
    ] },
    { slug: "booking-rules", name: "Booking rules", object: "Rule", about: "The rules that bookings of an activity follow.", routes: [
      ["addBookingRule", "Create a booking rule", "Creates a booking rule."],
      ["changeBookingRule", "Update a booking rule", "Changes a booking rule, for every booking from now on."],
    ] },
  ] },
  { name: "Bookings and appointments", resources: [
    { slug: "bookings", name: "Bookings", object: "Place", about: "A place in a class, or on its waitlist.", routes: [
      ["listPersonBookings", "List a person's bookings", "Lists what a person has booked, and what they came to."],
      ["checkBooking", "Check whether a person can book", "Returns what stands in the way of a booking, if anything."],
      ["addBooking", "Create a booking", "Books a place in a class for a person."],
      ["chooseSpot", "Change the spot", "Moves a person to another seat, bike or mat."],
      ["promoteBooking", "Move a person off the waitlist", "Gives a waiting person a place when there is one. For staff, also after the waitlist has closed."],
      ["cancelBooking", "Cancel a booking", "Cancels a booking, or leaves the waitlist. Cancelling late costs what the booking rule says, unless staff waive it."],
      ["billBookingFee", "Bill a booking fee", "Bills a fee that Harbor does not bill by itself, because another system charged the payer then or does now. It is billed once."],
      ["waiveBookingFee", "Waive a booking fee", "Waives the fee for a late cancel or a no show. A fee that is on a bill is taken off with a credit note, which needs `billing.write`."],
    ] },
    { slug: "appointments", name: "Appointments", object: "Opening", about: "Time with an instructor.", routes: [
      ["listOpenings", "List open times", "Lists when an appointment can be booked: in the instructor's bookable hours, while they are free and qualified. At most 14 days."],
      ["bookAppointment", "Book an appointment", "Books an instructor's time."],
    ] },
  ] },
  { name: "Coaching", resources: [
    { slug: "instructors", name: "Instructors", object: "Instructor", about: "Who teaches, when they work and what they are paid.", routes: [
      ["listInstructors", "List instructors", "Lists everyone who teaches."],
      ["readInstructor", "Get an instructor", "Returns an instructor's profile, pay and next classes."],
      ["addInstructor", "Create an instructor", "Creates an instructor."],
      ["changeInstructor", "Update an instructor", "Changes an instructor's profile."],
      ["readMyDay", "Get an instructor's day", "Returns what an instructor does on one day."],
      ["readInstructorPhoto", "Get an instructor's photo", "Returns the photo itself."],
      ["setInstructorPhoto", "Set an instructor's photo", "Sets the photo: a JPEG, PNG or WebP of at most one megabyte."],
      ["setInstructorHours", "Set bookable hours", "Sets the hours in which an instructor's time can be booked. They replace the hours there were."],
      ["addInstructorAway", "Add time away", "Marks an instructor as away. Classes they teach then must be given to another instructor first."],
      ["endInstructorAway", "Remove time away", "Takes back a time away."],
      ["addPayRate", "Set a pay rate", "Sets what an instructor is paid from a day on. Classes not taught yet take it over. Taught ones keep the rate they had."],
    ] },
    { slug: "qualifications", name: "Qualifications", object: "Qualification", about: "What instructors must hold to teach, and what they hold.", routes: [
      ["listInstructorExceptions", "List missing qualifications", "Lists everyone who teaches without a current qualification from today on, with the reason given."],
      ["addQualificationKind", "Create a qualification", "Creates a qualification that instructors can hold."],
      ["addInstructorQualification", "Add a qualification to an instructor", "Records a qualification an instructor holds. A newer one of the same kind replaces the old one."],
      ["endInstructorQualification", "Remove a qualification from an instructor", "Takes a qualification away from an instructor."],
    ] },
    { slug: "cover", name: "Cover", object: "Cover", about: "Finding another instructor for a class.", routes: [
      ["listCover", "List cover requests", "Lists open requests by date, then what was settled in the last two weeks."],
      ["askCover", "Request cover", "Asks for another instructor to take a class."],
      ["takeCover", "Accept a cover request", "Takes a class over. The first to accept has it."],
      ["withdrawCover", "Withdraw a cover request", "Withdraws a request when cover is no longer needed."],
    ] },
    { slug: "payroll", name: "Payroll", object: "Taught", about: "Classes taught, with their hours and pay.", routes: [
      ["readPayroll", "Get payroll", "Lists the classes taught in a period with their hours and pay."],
      ["readPayrollFile", "Download payroll as CSV", "Returns the same as a file, one line for each class taught."],
    ] },
  ] },
  { name: "Seasons and leagues", resources: [
    { slug: "seasons", name: "Seasons", object: "Season", about: "A span of weeks in which lessons, camps and leagues run.", routes: [
      ["listSeasons", "List seasons", "Lists a club's seasons with the programs in them, newest first."],
      ["addSeason", "Create a season", "Creates a season. Seasons may overlap."],
      ["changeSeason", "Update a season", "Changes a season or publishes it."],
      ["rollSeason", "Copy a season forward", "Copies a season with its programs, parts, patterns and single classes. All of it is planned and none of it is public."],
    ] },
    { slug: "programs", name: "Programs", object: "Offering", about: "Lessons, camps and leagues that people enroll in as a whole.", routes: [
      ["readProgram", "Get a program", "Returns a program with its roster, waitlist, classes, teams and games."],
      ["addProgram", "Create a program", "Adds a program to a season."],
      ["changeProgram", "Update a program", "Changes, publishes or cancels a program. Cancelling also cancels its classes and enrollments."],
      ["addProgramPart", "Add a part to a program", "Adds a part, such as a camp week, or an alternative to choose from."],
      ["addLevel", "Create a level", "Adds a level to its group, above the ones it has."],
    ] },
    { slug: "enrollments", name: "Enrollments", object: "Enrolment", about: "A person's place in a program.", routes: [
      ["enroll", "Enroll a person", "Enrolls a person in a program, with a place in every one of its classes."],
      ["passLevel", "Record a passed level", "Records that a person passed a level."],
      ["cancelEnrollment", "Cancel an enrollment", "Ends an enrollment, or leaves the waitlist. The places in classes still to come go to the next person waiting."],
    ] },
    { slug: "teams", name: "Teams and games", object: "Team", about: "The teams of a league, their players and their games.", routes: [
      ["addTeam", "Create a team", "Creates a team. Its captain plays in it."],
      ["inviteToTeam", "Invite a person to a team"],
      ["answerTeamInvite", "Answer a team invitation", "Accepts or declines an invitation, or leaves a team."],
      ["addGame", "Create a game", "Puts a game on the schedule. Both teams are booked into it."],
      ["setScore", "Record a score", "Records how a game ended."],
    ] },
  ] },
  { name: "Billing", resources: [
    { slug: "accounts", name: "Accounts", object: "BillingAccount", about: "Who pays at a club: a balance, ways to pay, and a history.", routes: [
      ["findAccounts", "List accounts", "Lists the accounts of a person or a company, one for each club."],
      ["readAccount", "Get an account", "Returns one account with its balance, ways to pay and history."],
      ["openAccount", "Create an account", "Opens an account for a person who has not paid at this club before. Returns the account there is, if there is one."],
      ["changeAccount", "Update an account", "Changes how an account is collected."],
      ["giveCredit", "Add credit", "Gives an account credit. It pays what is owed first, and then the next bills."],
      ["sayWhatCreditWasFor", "Explain a credit"],
      ["listAgreements", "List payment agreements", "Returns what a payer agreed to, newest first, and the words for a new agreement."],
      ["listPayingCompanies", "List company accounts", "Lists companies with what they pay for and what they owe."],
    ] },
    { slug: "invoices", name: "Invoices", object: "Invoice", about: "What was billed, and the credit notes that take it back.", routes: [
      ["findInvoices", "List invoices", "Lists invoices and credit notes, newest first."],
      ["readInvoice", "Get an invoice", "Returns one invoice or credit note, with every line and everything put against it."],
      ["createInvoice", "Create an invoice", "Bills an account for something that is not a membership."],
      ["creditInvoice", "Credit an invoice", "Takes an amount off an invoice with a credit note. What was already paid for it becomes account credit."],
      ["payInInstallments", "Split an invoice into installments", "Lets what is left on an invoice be paid in parts. Each part is charged on its day."],
    ] },
    { slug: "shared-bills", name: "Shared bills", object: "MembershipShares", about: "Several people who each pay a part of one membership.", routes: [
      ["readShares", "Get the shares of a membership", "Returns everyone who pays for a membership, what each pays on the next bills, and who changed it."],
      ["previewSplit", "Preview a shared bill", "Returns what a new part, a change or an end would do to the next bills. Nothing is saved."],
      ["splitBill", "Share a bill", "Lets another person pay a part of a membership. Its own payer pays what is left. Only a person can do this."],
      ["changeSplit", "Update a shared bill", "Changes what a person pays, from a day on that is not billed yet. The days before keep what they had. Only a person can do this."],
      ["endSplit", "End a shared bill", "Ends a shared bill. From the next bill after that day its own payer pays all of it. Only a person can do this."],
    ] },
    { slug: "billing-runs", name: "Billing runs", object: "BillingRun", about: "The monthly run that bills every membership of a club.", routes: [
      ["listBillingRuns", "List billing runs", "Lists billing runs, newest first."],
      ["readBillingRun", "Get a billing run", "Returns one run, with its totals and what they are made of."],
      ["previewBillingRun", "Preview a billing run", "Works out a month without billing anyone. A preview that was not started is replaced by the new one."],
      ["changeBillingRun", "Start or stop a billing run", "Approves, starts, pauses, resumes or drops a run. It needs the version you read, so that no run is started unseen."],
      ["listBillingRunItems", "List the payers in a run", "Lists the payers in a run."],
      ["checkBillingRun", "Check a billing run", "Checks a run against every membership of the month: each was billed, had a reason not to be, or is listed."],
      ["listComparisons", "List comparisons", "Lists the comparisons made with a run, newest first."],
      ["compareBillingRun", "Compare a run with a file", "Compares a run with the file of another system."],
    ] },
    { slug: "billing", name: "Billing settings", object: "BillingSettings", about: "What a club decided about its billing, and how it stands today.", routes: [
      ["readBilling", "Get the billing overview", "Returns a club's billing at a glance."],
      ["readBillingSettings", "Get billing settings", "Returns everything a club decided about its billing."],
      ["changeBillingSettings", "Update billing settings", "Changes a club's billing settings."],
      ["setBillingPart", "Set one part of the settings", "Adds or replaces one part of a club's billing settings. Only a person can change the payment provider."],
      ["testProviderAccount", "Test a provider account", "Tries the keys of a provider account with a call that charges nothing."],
      ["readProviderTest", "Get a provider test", "Returns what came of trying the keys of a provider account."],
    ] },
  ] },
  { name: "Payments and debts", resources: [
    { slug: "payments", name: "Payments", object: "Payment", about: "Money that came in, and what was given back.", routes: [
      ["findPayments", "List payments", "Lists payments, newest first."],
      ["readPayment", "Get a payment", "Returns one payment, with what it paid for and what was refunded."],
      ["takePayment", "Create a payment", "Takes a payment. A payment method on file is charged, and the answer says how that went. On a hosted install the answer can take a few seconds: read the payment again while it is `sent`."],
      ["refundPayment", "Refund a payment", "Refunds a payment or a part of it, the way it was paid."],
      ["askAboutPayment", "Refresh a payment", "Asks the provider again what became of a payment and its refunds."],
      ["cancelPayment", "Cancel a payment", "Asks the provider to stop a payment that has no answer yet. The provider says later whether that worked."],
      ["foundPaymentAtProvider", "Record a payment found at the provider", "Records the number under which a payment without an answer stands at the provider. Harbor goes on waiting for the provider's own notice and charges nothing else meanwhile. Without a number, takes that back."],
      ["letGoOfPayment", "Stop waiting for a payment", "Ends the wait for a payment, after a person has looked in the provider's own records. How long to wait first depends on how it was paid: `409` until then. Nothing is charged from the payer automatically until someone allows it."],
      ["pretendToPay", "Finish a payment in the demo", "Finishes the page of the demo provider. It sends the same signed notice a real provider would."],
      ["makePayLink", "Create a payment link", "Creates a link with which a payer pays what is due. It replaces the link made before, and works for 30 days."],
      ["markPaymentLookedAt", "Mark a payment as reviewed", "Clears the mark on a payment that a person has looked at."],
    ] },
    { slug: "failed-payments", name: "Failed payments", object: "Failure", about: "Payments that did not work or came back, and what a person decides about them.", routes: [
      ["listPaymentFailures", "List failed payments", "Lists the latest 500 payments that did not work or came back, and what follows from each, the soonest deadline first."],
      ["decideOnFailure", "Decide about a failed payment", "Records what a person decided about a failed payment. `allow` lets Harbor charge the payer automatically again."],
      ["listUnplacedNotices", "List unmatched provider notices", "Lists the latest 500 notices from a provider that fit no payment and no payer."],
      ["listReturnRates", "List bank debit return rates", "Lists how often bank debits came back, for each club that takes them."],
    ] },
    { slug: "card-readers", name: "Card readers", object: "Terminal", about: "The readers at a club's desk that members hold a card to.", routes: [
      ["listTerminals", "List card readers", "Lists the card readers of a club."],
      ["addTerminal", "Create a card reader", "Adds a card reader to a club."],
      ["payAtTerminal", "Take a payment at a card reader", "Takes a payment at a card reader. The answer comes once the member has held the card to it, or a little later."],
      ["removeTerminal", "Remove a card reader", "Takes a card reader out of use."],
    ] },
    { slug: "payment-methods", name: "Payment methods", object: "StoreSetup", about: "Storing a card or a bank account at the club's payment provider.", routes: [
      ["storePaymentMethod", "Start storing a payment method", "Asks the club's provider for a page where a card or bank account can be stored."],
      ["readSetup", "Get the state of a setup", "Returns how far storing a payment method is."],
      ["changePaymentMethod", "Update or remove a payment method", "Makes a payment method the usual one, or removes it. After removing the usual one, `way_to_pay` says whether another is chosen."],
      ["pretendToStore", "Finish a setup in the demo", "Finishes the page of the demo provider. It sends the same signed notice a real provider would."],
    ] },
    { slug: "gift-cards", name: "Gift cards", object: "GiftCard", about: "Cards with an amount on them that pay for things at a club.", routes: [
      ["sellGiftCard", "Create a gift card", "Sells or gives a gift card. Its code is shown once."],
      ["useGiftCard", "Pay with a gift card", "Pays with a gift card."],
    ] },
    { slug: "debts", name: "Debts", object: "DebtNow", about: "What is due and not paid, and the steps taken to collect it.", routes: [
      ["findDebts", "List debts", "Lists every account that owes something that is due."],
      ["chargeDebt", "Charge a debt", "Charges what is due now to the usual payment method."],
      ["promiseToPay", "Record a promise to pay", "Records that the payer promised to pay. No step is taken until that day has passed."],
      ["askToWriteOff", "Request a write off", "Asks to give up on a debt. Another person has to approve it."],
      ["decideWriteOff", "Answer a write off request", "Approves or refuses a write off that another person asked for. Only a person can do this."],
    ] },
  ] },
  { name: "Finance", resources: [
    { slug: "payouts", name: "Payouts and deposits", object: "Matching", about: "What reached the bank, matched with the payments it is made of.", routes: [
      ["readMatching", "Get what is not matched", "Returns payouts, deposits and whatever does not match."],
      ["readPayout", "Get a payout", "Returns every line of a payout."],
      ["settlePayoutLine", "Settle a payout line", "Settles a line of a payout that does not match, by saying what it was."],
      ["recordDeposit", "Create a deposit", "Records money that reached the bank by hand, and the payments it is made of."],
      ["matchDeposit", "Match a deposit", "Says whose money a waiting deposit was. It pays what they owe."],
    ] },
    { slug: "ledger", name: "Ledger", object: "JournalRow", about: "The books: what was posted, by account and day.", routes: [
      ["readJournal", "Get the journal", "Returns what was posted, by account and day."],
      ["downloadJournal", "Download the journal as CSV", "Returns the same as a file for an accounting system."],
      ["readLedger", "List ledger lines", "Lists the lines behind any total."],
    ] },
  ] },
  { name: "Clubs and activity", resources: [
    { slug: "clubs", name: "Clubs", object: "Club", about: "The clubs of an install.", routes: [
      ["listClubs", "List clubs", "Lists the clubs."],
      ["addClub", "Create a club", "Creates a club. The first one is how a new Harbor begins when nothing is brought from another system."],
      ["readOverview", "Get today's overview", "Returns how the clubs stand today."],
    ] },
    { slug: "activity-log", name: "Activity log", object: "AuditPage", about: "Who did what, and when.", routes: [
      ["readAuditLog", "List activity", "Lists who did what, newest first. Without `audit.read` it answers only about one person or one thing you may see, and leaves out health, documents and access."],
      ["askAuditLog", "Ask about activity", "Answers a question about who did something, asked the way you would ask a person."],
      ["listAuditFilters", "List activity filters", "Lists what activity can be filtered by: what was done, who did it, and the club."],
      ["downloadAuditLog", "Download activity as CSV", "Returns the same lines as a spreadsheet, up to 100,000 of them."],
      ["listAuditGaps", "List changes without a line", "Lists changes of the last 30 days that Harbor did not write down. The list is empty when all is well."],
    ] },
  ] },
  { name: "Content", resources: [
    { slug: "content", name: "Content", object: "Content", about: "Records with drafts and versions, for what members see.", routes: [
      ["listContent", "List content", "Lists records by name."],
      ["readContent", "Get a record", "Returns one record: its draft, what members see now, what comes later, and what refers to it."],
      ["listContentKinds", "List the kinds of record", "Lists every kind of record with its fields. Forms are made from this."],
      ["addContent", "Create a record", "Starts a new record. Nothing is published."],
      ["beginContentDraft", "Start a draft"],
      ["changeContentDraft", "Update a draft"],
      ["dropContentDraft", "Delete a draft", "Deletes a draft. What is published stays as it is."],
      ["checkContent", "Check a draft", "Returns what publishing this draft would run into. Nothing changes."],
      ["previewContent", "Preview a draft"],
      ["publishContent", "Publish a draft"],
      ["callOffContent", "Cancel a planned version", "Cancels a published version before its day. What is in effect stays."],
      ["readContentHistory", "List the versions of a record", "Lists every version of a record, newest first, each with what differs from the one before."],
      ["restoreContent", "Restore a version", "Brings an earlier version back as a new draft. Nothing is published by this."],
      ["readContentCalendar", "Get the content calendar", "Returns what changes for members between two days."],
    ] },
    { slug: "content-reviews", name: "Content reviews", object: "ContentWaiting", about: "A second person who looks at a draft before it is published.", routes: [
      ["listContentReviews", "List drafts to review", "Lists drafts that wait for a second person, the longest wait first."],
      ["askContentReview", "Request a review", "Asks a second person to look at a draft."],
      ["answerContentReview", "Answer a review"],
    ] },
    { slug: "images", name: "Images", object: "ContentImageRow", about: "The image library that records choose from.", routes: [
      ["listImages", "List images", "Lists the image library, newest first."],
      ["addImage", "Create an image", "Announces an image. Send the file with `PUT` to the address in the answer, then finish it."],
      ["finishImage", "Finish an image", "Reads the file that was sent and makes its web sizes. Doing it twice changes nothing."],
      ["changeImage", "Update an image", "Changes the words that say what an image shows, wherever it is used."],
      ["readImage", "Get an image file", "Returns the image at least this many pixels wide, or at its widest."],
    ] },
    { slug: "releases", name: "Releases", object: "ContentRelease", about: "Drafts that are published together.", routes: [
      ["listReleases", "List releases", "Lists releases that are being put together, then the ones that were published."],
      ["readRelease", "Get a release", "Returns one release, with what is in it and what is left to do."],
      ["addRelease", "Create a release", "Creates a release."],
      ["changeRelease", "Update a release", "Changes a release that has not been published."],
      ["publishRelease", "Publish a release", "Publishes everything in a release, all of it or nothing."],
    ] },
    { slug: "published", name: "Published content", object: "Published", about: "What is in effect today, for a website or an app to show.", routes: [
      ["listPublished", "List published records", "Lists published records in effect today. Send `If-None-Match` to get an answer only when something changed."],
      ["readPublished", "Get a published record", "Returns one published record in effect today."],
      ["readPublishedImage", "Get a published image", "Returns an image that a published record shows. It is open to anyone, so a website can point at it."],
    ] },
  ] },
  { name: "Migration", resources: [
    { slug: "imports", name: "Imports", object: "Import", about: "Files from another system: sent, matched, checked and loaded.", routes: [
      ["listImports", "List imports", "Lists the latest imports."],
      ["readImport", "Get an import", "Returns one import."],
      ["importTemplate", "Download empty files", "Returns empty files to fill in, as a zip."],
      ["newImport", "Create an import", "Starts an import. The answer says where to send each file."],
      ["readMapping", "Get the mapping", "Returns what the files hold and what Harbor takes each column to be."],
      ["tryMapping", "Try a mapping", "Tries a mapping without saving it. Shows people as they will be in Harbor."],
      ["saveMapping", "Save the mapping", "Saves what the files are and checks every row. Read the import again until it is `ready`."],
      ["mappingFile", "Download the mapping", "Returns the mapping as a file. Kept beside the next export, it lets a move run by itself."],
      ["checkImport", "Check an import", "Checks the files that were sent and writes no data. Read the import again until it is `ready`."],
      ["loadImport", "Load an import", "Loads what was checked. Read the import again until it is `done`."],
      ["importProblems", "List import problems", "Lists what was refused or is worth knowing, 100 at a time."],
      ["importProblemsFile", "Download import problems as CSV", "Returns the same list as a spreadsheet file."],
    ] },
    { slug: "exports", name: "Exports", object: "Export", about: "A copy of everything Harbor holds, as plain files.", routes: [
      ["startExport", "Create an export", "Writes everything out as a zip in the import format."],
      ["readExport", "Get an export", "Returns one export."],
      ["downloadExport", "Download an export", "Returns the zip itself."],
    ] },
    { slug: "feeds", name: "Feeds", object: "Feed", about: "Another system that Harbor follows while both run.", routes: [
      ["listFeeds", "List feeds", "Lists the systems Harbor follows, how old their data is, and what waits."],
      ["saveFeed", "Create or update a feed", "Follows a system, or changes how. Send `If-Match` once the feed exists."],
      ["listDeliveries", "List deliveries", "Lists the deliveries of a source, newest first, with what each changed."],
      ["listRunBy", "List which system runs what", "Lists who runs each kind of data at each club that is moving or has moved. A club that is not listed was always run by Harbor."],
    ] },
    { slug: "moves", name: "Moves", object: "Move", about: "One club's move from its current system to Harbor.", routes: [
      ["listMoves", "List moves", "Lists every club's move and where it stands. Clubs move on their own dates."],
      ["readMove", "Get a move", "Returns one move."],
      ["startMove", "Create a move", "Starts a club's move."],
      ["changeMove", "Update a move", "Changes the dates or who leads. Lines of the run sheet move with the day of the switch."],
      ["freezeMove", "Freeze a move", "Stops the regular imports from changing this club, so that only its last import can, or lets them again."],
      ["passGateOver", "Skip a gate", "Lets a club switch although this gate is not passed."],
      ["keepGate", "Restore a gate", "Asks for a skipped gate again."],
      ["addMoveReason", "Add a reason", "Records why something may stay as it is. It counts from then on, with your name under it."],
      ["closeMove", "Close a move", "Closes a move once everything after the switch is done. With something left it needs a reason, and it cannot be undone."],
      ["dropMove", "Cancel a move", "Gives up a move that has not switched. What was loaded stays as it is, and the current system goes on running the club."],
      ["movePlanFile", "Download the plan as CSV", "Returns the plan of a move as a spreadsheet: every step with its dates, who does it and what proves it."],
      ["moveExample", "Download example files", "Returns invented exports of an old system, dated today, to try a whole move with."],
    ] },
    { slug: "move-checks", name: "Move checks", object: "SampleMember", about: "What is compared before a club switches.", routes: [
      ["readAsks", "Get what to request", "Returns what to request from the current provider, what came, and a letter that asks for the rest."],
      ["saveAsk", "Update a request", "Saves where one of the things to request stands."],
      ["listRefused", "List refused rows", "Lists what was refused in the last complete import, grouped by reason."],
      ["readSample", "Get the sample", "Returns the members that staff compare by eye, with what Harbor holds on each."],
      ["pickSample", "Choose the sample"],
      ["markSample", "Mark a member of the sample", "Records whether a member is the same here as in the current system."],
      ["listBillingProofs", "List billing comparisons", "Lists the months compared so far, newest first, with what is behind the differences."],
      ["addBillingProof", "Compare a billed month", "Compares a month the current system billed with what Harbor works out. No one is billed."],
      ["listMovePayers", "List payers", "Lists every active payer of the club, and whether Harbor can charge them after the switch."],
      ["listMoveClasses", "List who runs each class", "Lists who runs each type of class, and what comes along when Harbor takes it over."],
      ["whoComesAlong", "Check who moves together", "Returns who comes along when these people move, and why. Nothing changes."],
    ] },
    { slug: "run-sheet", name: "Run sheet", object: "SheetLine", about: "The day of the switch and the days after it, line by line.", routes: [
      ["readRunSheet", "Get the run sheet", "Returns every line of the run sheet."],
      ["addSheetLine", "Add a line", "Adds a line of your own."],
      ["changeSheetLine", "Update a line", "Gives a line its owner and time, or ticks it."],
      ["runSheetFile", "Download the run sheet as CSV", "Returns the run sheet as a spreadsheet, to print."],
      ["listDeskStaff", "List desk staff", "Lists who works the desk on the first day, whether they are trained, and whether they have signed in."],
      ["saveDeskStaff", "Set desk staff", "Sets who works the desk on the first day. Whoever is not in the list is taken off it."],
      ["listMoveDays", "List the days since the switch", "Lists the days since the switch, for the daily check."],
      ["lookAtDay", "Mark a day as checked", "Records that you looked at a day."],
    ] },
    { slug: "switches", name: "Switches", object: "Turn", about: "The switch to Harbor, and the way back.", routes: [
      ["switchToHarbor", "Switch to Harbor", "Switches a club, or rehearses it. Read the move again until this is `switched`."],
      ["stopSwitch", "Stop a switch", "Stops a switch that has not happened yet. Nothing has changed then."],
      ["confirmOffBilling", "Confirm that billing has stopped", "Confirms that the previous system no longer bills any of these payers. Only then may Harbor charge them."],
      ["switchBack", "Switch back", "Gives the club back to the current system. Harbor stops changing it at once, and lists all that changed since the switch."],
      ["listPayersToTakeOff", "List payers to stop billing", "Lists everyone the previous system must stop billing."],
      ["payersToTakeOffFile", "Download payers to stop billing as CSV", "Returns the same list as a spreadsheet, for whoever does it there."],
      ["listUnbilled", "List bills not made", "Lists bills that fell due around the switch and that neither system is known to have made."],
      ["sayWhoBilled", "Record who billed", "Records who billed days that have fallen due. What the previous system billed, Harbor never bills again."],
      ["listOpenParts", "List open parts of bills", "Lists parts of bills that the previous system left out. Each stays open until it is billed or waived."],
      ["billOpenPart", "Bill an open part", "Bills a part that the previous system left out. It is billed once."],
      ["waiveOpenPart", "Waive an open part", "Waives a part that was not billed. Your name and the reason stay with it."],
      ["listIncomingChanges", "List incoming changes", "Lists changes that came from the previous system for what Harbor runs. They were not applied."],
      ["settleIncomingChange", "Settle an incoming change", "Records that you read a change and did in Harbor what was needed."],
      ["listChangesBack", "List changes since the switch", "Lists what changed in Harbor between the switch and going back."],
      ["changesBackList", "Download the changes as CSV", "Returns one line for each changed value, to type into the current system by hand."],
      ["changesBackFile", "Download the changed rows", "Returns the changed rows in the import format, for a system that can load it."],
      ["settleChangeBack", "Settle a change", "Settles a change after going back. Harbor marks it as entered by itself once an export from the current system has it."],
      ["listBilledByHarbor", "List what Harbor billed", "Lists days Harbor billed, which the other system must not bill again after going back."],
      ["billedByHarborFile", "Download what Harbor billed as CSV", "Returns the same as a spreadsheet, for whoever bills there."],
      ["listSharedBills", "List shared bills", "Lists bills that several people pay together, which the current system has to know before the club goes back to it."],
      ["sharedBillsFile", "Download shared bills as CSV", "Returns the same as a spreadsheet, for whoever types them in there."],
    ] },
    { slug: "moving-payments", name: "Moving payments", object: "PaymentsReady", about: "Whether Harbor can take over a club's payments, and what each membership will be paid with.", routes: [
      ["readPaymentsReady", "Get payment readiness", "Returns whether Harbor can take over a club's payments, and what stands in the way."],
      ["listOpenPayments", "List payment blockers", "Lists everything that stands in the way of taking over payments, by person."],
      ["listPaysWith", "List payment methods by membership", "Lists what each membership is paid with, and which rule decided it."],
      ["compareLastRun", "Compare the last billing run", "Compares what Harbor would charge with the last run of the previous system."],
      ["listSwitchExceptions", "List accepted exceptions", "Lists what someone accepted by name before the switch."],
      ["acceptSwitchExceptions", "Accept exceptions", "Accepts listed people by name, so that they no longer stop the switch. Needs `billing.refund`."],
      ["withdrawSwitchException", "Withdraw an exception", "Takes an exception back, so that it stops the switch again."],
      ["listUnseenCharges", "List clubs with unseen charges", "Lists clubs that moved although Harbor may not see whom the previous system charges, until that is settled."],
      ["settleUnseenCharges", "Settle unseen charges", "Records that the previous system charges no one at a club any more, so that no one has to compare. Needs `billing.refund`."],
      ["listNobodyCharges", "List clubs no one charges", "Lists clubs with memberships that no system charges, as far as Harbor knows."],
      ["listPaidThere", "List payers charged elsewhere", "Lists the latest 500 payers whom the previous system charged although Harbor charges them now."],
    ] },
    { slug: "moving-cards", name: "Moving cards", object: "Proving", about: "Stored cards and bank accounts that come along, by a file between providers or by a link to the payer.", routes: [
      ["downloadCardsToMove", "Download the cards to move as CSV", "Returns the payers of a club with the reference each will have at the new provider, for whoever sends the cards."],
      ["readStoredFile", "Import a provider's card file", "Reads the file a provider gave back after moving cards, or a report of its stored cards, and matches it to the payers."],
      ["readProving", "Get the state of a card check", "Returns how far checking a club's stored cards and bank accounts is, and what came of it."],
      ["changeProving", "Check stored cards", "Looks up every stored card and bank account of a club at its provider. Nothing is charged."],
      ["fixStoredMethods", "Correct stored references", "Takes the provider's own reference in place of a number that belonged only to the previous system."],
      ["listProvedMethods", "List checked cards", "Lists the stored cards and bank accounts of a club, with what the provider said of each."],
      ["downloadProvedMethods", "Download checked cards as CSV", "Returns the same list as a spreadsheet, to work through in the previous system or at the provider."],
      ["listMethodLinks", "List card links", "Lists who has a link to store a card or bank account, and who has used it."],
      ["makeMethodLinks", "Create card links", "Creates a link for each payer to store a card or bank account. It replaces the links made for them before, and works for 30 days."],
      ["readMethodLink", "Get a card link", "Returns what a link is for. Whoever has the link needs no sign in."],
      ["openMethodLink", "Open a card link", "Returns the provider's page for a link. Asking twice gives the same page while it is fresh."],
      ["backFromMethodLink", "Return from a card link", "Records that the payer is back from the provider's page. Harbor asks the provider what came of it."],
    ] },
    { slug: "previous-payments", name: "Previous payments", object: "OldPayments", about: "What the previous system billed and took, kept to look at and to refund.", routes: [
      ["listOldPayments", "List previous payments", "Lists the payments the previous system took at a club, newest first. They are only shown."],
      ["listOldInvoices", "List previous invoices", "Lists the bills the previous system made for one payer, newest first."],
      ["takeOnOldPayment", "Prepare a previous payment for refund", "Gets a payment of the previous system ready to be refunded through Harbor. Refused while that system still charges, because it has to know of the refund."],
      ["sayWhatOldPaymentWasFor", "Record what a previous payment was for", "Records what a payment was for that the previous system took beside Harbor. Days that Harbor has billed already are refused: one of the two has to be given back."],
    ] },
  ] },
  { name: "Administration", resources: [
    { slug: "staff", name: "Staff", object: "StaffMember", about: "Who can sign in, and what they may do.", routes: [
      ["listStaff", "List staff", "Lists everyone who can sign in, or could."],
      ["inviteStaff", "Invite a staff member", "Invites a person to sign in."],
      ["changeStaff", "Update a staff member", "Changes the roles of a staff member, or takes their access away."],
      ["resetSecondStep", "Reset the second step", "For a person who lost their phone: the next sign in with their password sets up a new second step."],
      ["endStaffSessions", "Sign a staff member out", "Signs a staff member out everywhere."],
    ] },
    { slug: "roles", name: "Roles", object: "Role", about: "Named lists of permissions.", routes: [
      ["listRoles", "List roles", "Lists the roles."],
      ["addRole", "Create a role", "Creates a role."],
      ["changeRole", "Update a role", "Changes a role. It holds for everyone who has it from their next request on."],
      ["removeRole", "Delete a role", "Deletes a role that is not in use."],
    ] },
    { slug: "api-keys", name: "API keys", object: "ApiKey", about: "What other programs sign in with.", routes: [
      ["listKeys", "List API keys", "Lists the keys."],
      ["makeKey", "Create an API key", "Creates a key. It is in this answer and nowhere else."],
      ["revokeKey", "Revoke an API key", "Stops a key from working, at once and for good."],
    ] },
    { slug: "sign-in", name: "Sign-in", object: "Provider", about: "The company directories staff sign in with, and the rules of signing in.", routes: [
      ["listProviders", "List sign-in providers", "Lists the company directories that are set up."],
      ["addProvider", "Create a sign-in provider", "Sets a provider up. It is checked at once, and not shown to anyone else yet."],
      ["changeProvider", "Update a sign-in provider", "Changes how a provider is set up. What decides who gets in has to be tried again before it is on."],
      ["switchProviderOn", "Turn a provider on"],
      ["switchProviderOff", "Turn a provider off"],
      ["removeProvider", "Delete a sign-in provider", "Deletes a provider and its secret."],
      ["addGroupRule", "Give a directory group a role", "Gives everyone in a directory group a role."],
      ["removeGroupRule", "Remove a group's role"],
      ["readSignInSettings", "Get sign-in settings", "Returns the rules of signing in."],
      ["saveSignInSettings", "Update sign-in settings", "Changes the rules of signing in."],
    ] },
    { slug: "session", name: "Session", object: "Session", about: "The session of a person in a browser. A program uses a key instead.", routes: [
      ["readSession", "Get the session", "Returns who is signed in, and what they may do."],
      ["readProfile", "Get your account", "Returns your own account: what you may do, how you sign in, and where you are signed in."],
      ["signInOptions", "List ways to sign in", "Lists the ways to sign in."],
      ["beginSignIn", "Start a sign in", "Sends a person to a sign-in page. The browser is remembered, and only it can come back."],
      ["finishSignIn", "Finish a sign in", "Comes back from a sign-in page."],
      ["signInWithLink", "Sign in with a link", "Signs in with a link that works once."],
      ["lockSession", "Lock the session", "Locks this screen. Opening it again takes a new sign in."],
      ["endSession", "End another session", "Signs you out on another device."],
      ["signOut", "Sign out", "Ends the session of this browser."],
    ] },
    { slug: "install", name: "Health and updates", object: "Updates", about: "Whether an install answers, which version it runs, and support access.", routes: [
      ["health", "Check health", "Returns whether Harbor and its database answer."],
      ["readUpdates", "Get updates", "Returns where the install stands with updates."],
      ["startUpdate", "Start an update"],
      ["readHelp", "Get support access", "Returns whether support is let in."],
      ["allowHelp", "Allow support access", "Lets support in for some hours. It can read and change nothing."],
      ["endHelp", "End support access", "Stops support access. Whoever is in is out at once."],
    ] },
  ] },
];

/** Addresses the reference had before, and the resource that stands there now. A link to a route on one of them leads to the page of that route. */
export const BEFORE = { coaches: "instructors", books: "ledger", "moving-data": "imports", administration: "staff" };

/**
 * What a field means wherever the code does not explain it. The code comes first: write a comment there, and the line here is not used.
 * Only what is true of every field of that name belongs here. An empty text says that the name is enough. `node lib/api.mjs` lists the fields that nobody explains.
 */
export const FIELDS = {
  id: "The id of this record.", version: "Goes up with every change. Send it in `If-Match` to change the record.", created_at: "When it was made.",
  person_id: "The person. `GET /v1/people` finds them.", club_id: "The club. `GET /v1/clubs` lists them.", account_id: "The account that pays.",
  membership_id: "The membership.", plan_id: "The plan. `GET /v1/plans` lists them.", company_id: "The company. `GET /v1/companies` lists them.", activity_id: "The activity. `GET /v1/schedule/setup` lists them.",
  space_id: "The room, court or pool. `GET /v1/schedule/setup` lists them.", instructor_id: "The instructor. `GET /v1/instructors` lists them.", session_id: "The class on its day. `GET /v1/schedule` lists them.",
  offering_id: "The program.", booking_id: "The booking.", invoice_id: "The invoice.", payment_id: "The payment.", payer_id: "The person who pays.", holder_id: "The person who holds the membership.", role_id: "The role. `GET /v1/roles` lists them.", qualification_id: "The qualification.", home_club_id: "The club they belong to.", season_id: "The season.", pattern_id: "The weekly pattern that made it.", team_id: "The team.",
  currency: "Three letters, such as `USD`.", amount_minor: "The amount in the smallest unit of the currency, such as cents.", total_minor: "The total in the smallest unit of the currency, such as cents.", tax_minor: "The tax in the smallest unit of the currency.", net_minor: "The amount without tax, in the smallest unit of the currency.", fee_minor: "The fee in the smallest unit of the currency.", price_minor: "The price in the smallest unit of the currency.",
  starts_on: "The first day.", ends_on: "The last day.", starts_local: "Date and time as the clock at the club shows it.", starts_at: "When it starts.", expires_on: "The day it runs out.", expires_at: "When it runs out.", issued_on: "The day it was issued.", due_on: "The day it is due.", received_on: "The day it was received.", effective_on: "The day it takes effect.", joined_on: "The day they joined.", period_start: "The first day of the period.", period_end: "The last day of the period.", published_at: "When it was published.",
  first_name: "", last_name: "", name: "", line1: "", line2: "", city: "", postal_code: "", preferred_name: "The name they like to be called by.", birth_date: "", email: "Email address.", phone: "Phone number.", contact_email: "Email address.", contact_name: "", time_zone: "A name from the time zone database, such as `America/New_York`.", country: "Two letters, such as `US`.",
  minutes: "How long it takes, in minutes.", capacity: "How many places there are.", waitlist_size: "How many can wait for a place.", min_age: "The youngest age allowed.", max_age: "The oldest age allowed.", turnover_minutes: "Minutes kept free afterwards.", taken: "How many places are taken.",
  file_name: "", next: "Send this back as `after` for the next page. `null` on the last one.", approved_by: "Who approved it.", started_by: "Who started it.", rights: "What the person may do.", permissions: "What it allows. [All permissions](/docs/api/authentication/#permissions)", home_club: "The name of the club they belong to.", notice_days: "Days of notice before it ends.",
};

/** The same for what stands in an address or a header. */
export const PLACES = {
  "path.id": "The id of the {thing}.", "path.turn": "The id of the switch.", "path.change": "The id of the change.", "path.gate": "The key of the gate, from the move.", "path.part": "The id of the part.", "path.kind": "The key of what is requested.", "path.day": "The day, such as `2030-01-15`.", "path.person": "The id of the person.", "path.line": "The id of the line.", "path.other": "The id of the other person.", "path.rule": "The id of the group's rule.", "path.source": "The name of the source.", "path.width": "The width you need, in pixels.",
  "query.club_id": "Only this club. `GET /v1/clubs` lists them.", "query.limit": "How many to return at a time.", "query.after": "The `next` of the page before.", "query.offset": "How many to skip.", "query.from": "The first day.", "query.to": "The last day.", "query.until": "The last day.", "query.search": "Words to look for.", "query.person_id": "Only this person.", "query.company_id": "Only this company.", "query.account_id": "Only this account.",
  "header.If-Match": "The `version` you read, in double quotes. If the record has changed since, the response is `412`. See [Repeating a request safely](/docs/api/repeating-a-request/#avoid-overwriting-changes).",
};

/** What the payer reads, as harbor-core/src/paying/agree.rs has it. */
const CARD_WORDS = { version: "2026-12-22", text: "I authorize Tidewater Harbour to store the card I enter on the next page and to charge it for what I owe Tidewater Harbour: my membership and what I add to it, on the day each payment is due, for the amount on the bill I get. This authorization stays in force until I end it by telling Tidewater Harbour in writing or in person. Payments that were due before that day are still owed." };
const BANK_WORDS = { version: "2026-12-22", text: "I authorize Tidewater Harbour to debit the bank account I enter on the next page for what I owe Tidewater Harbour: my membership and what I add to it, on the day each payment is due, for the amount on the bill I get. If a debit comes back because there was not enough money, Tidewater Harbour may send it again up to two times. Tidewater Harbour may also credit the account to correct a mistake. This authorization stays in force until I end it by telling Tidewater Harbour in writing or in person, at least three business days before the next debit. The account is mine, or I may sign for it." };

/**
 * Invented values for the examples that are not recorded, by the name of the field, or of its shape and the field.
 * The same club, people and amounts everywhere: Tidewater, June Harrow and 129.00 dollars.
 */
export const SAMPLES = {
  // People
  first_name: "June", last_name: "Harrow", preferred_name: "June", email: "june.harrow@example.com", "NewStaff.email": "lena.marsh@tidewater.example.com", "OwnWay.email": "lena.marsh@tidewater.example.com", "StaffWay.email": "lena.marsh@tidewater.example.com", phone: "+12125550134", birth_date: "1991-04-12",
  person: "June Harrow", payer: "June Harrow", member: "June Harrow", instructor: "Rafael Moss",
  by: "Lena Marsh", approved_by: "Lena Marsh", started_by: "Lena Marsh", lead: "Lena Marsh", owner: "Lena Marsh",
  "PayerReady.name": "June Harrow", "SampleMember.name": "June Harrow", "Player.name": "June Harrow", "Coming.name": "June Harrow", "OffPayer.name": "June Harrow", "PaidFor.name": "June Harrow",
  ".name": "Lena Marsh", "InstructorForm.name": "Rafael Moss", "DeskStaff.name": "Lena Marsh", "DeskStaffChoice.name": "Lena Marsh", "NewStaff.name": "Lena Marsh", "StaffProfile.name": "Lena Marsh", "Turn.name": "Tidewater Harbour",
  "Side.live_memberships": 1, "Side.memberships": 2, "Side.notes": 2, "Side.old_ids": 1, "Side.ties": 2, "Merge.other_version": 3, "Side.version": 3, rights: "book_for",
  "MergeStop.text": "One Family membership covers both records. Take one of them off it first.", settles: "Both are in Junior Sailing. It becomes one enrollment.", doubts: "The birth dates differ.",
  reason: "Moving away", why: "Moving away", note: "Called on Monday",

  // Clubs, classes and rooms
  club: "Tidewater Harbour", home_club: "Tidewater Harbour", clubs: "Tidewater Harbour", company: "Saltmarsh Boats", currency: "USD", country: "US", time_zone: "America/New_York",
  "NewClub.name": "Tidewater Harbour", "MoveChoice.name": "Tidewater Harbour", "Move.name": "Tidewater Harbour",
  activity: "Mat Pilates", space: "Studio 1", "ActivityForm.name": "Mat Pilates", "ActivityForm.kind": "class", "GroupForm.name": "Pilates", "SpaceForm.name": "Studio 1", "SpaceForm.kind": "studio", "BookingFee.what": "Mat Pilates",
  "SpotPlace.label": "A1", col_no: 1, row_no: 1, weekday: 1, "Hours.from": "09:00", "Hours.to": "17:00", minutes: 45, capacity: 12, turnover_minutes: 15, waitlist_size: 5, planned_sessions: 8,
  "SeasonForm.name": "Winter 2030", "SeasonForm.kind": "term", "RollSeason.name": "Spring 2030", "OfferingForm.name": "Junior Sailing", "PartForm.name": "Tuesday group", programs: "Junior Sailing", "RuleForm.name": "Standard classes",
  "LevelForm.name": "Level 2", "QualificationForm.name": "Pilates instructor", qualification_level: 2, "NewTeam.name": "Harbour Gulls", "Team.name": "Harbour Gulls",
  "Team.played": 6, "Team.won": 4, "Team.drawn": 1, "Team.lost": 1, "Team.points": 13, "Team.scored": 17, "Team.conceded": 9, home: 3, away: 1, win_points: 3, draw_points: 1,
  "ClassKind.name": "Weekly classes", "ClassKind.series": 42, "ClassKind.incoming": 3, "ClassKind.without_coach": 2, "ClassKind.without_room": 1, "ClassPart.part": "Coach", "ClassPart.before": "Lena Marsh", "ClassPart.after": "Rafael Moss",

  // Plans, bills and payments: amounts are in cents
  plan: "One Club", plans: "One Club", cadence: "monthly", amount_minor: 12900, total_minor: 12900, price_minor: 12900, net_minor: 12900, tax_minor: 0, fee_minor: 1500,
  balance_minor: 12900, debit_minor: 12900, whole_minor: 12900, "SharedBill.amount_minor": 6450, here_minor: 12900, there_minor: 11900, "Sums.here_minor": 4216400, "Sums.there_minor": 4214400, "Sums.same": 183, "Cause.here_minor": 25800, "Cause.there_minor": 23800, "Compared.here_minor": 4216400, "Compared.there_minor": 4215400, "Compared.same": 182,
  ledger_code: "income", default_ledger_code: "income", fee_ledger_code: "other_income", "LedgerAccount.code": "income", "LedgerAccount.name": "Membership income", "JournalRow.code": "receivable", "JournalRow.name": "Owed by members",
  tax_category: "sales", default_tax: "sales", "TaxCategory.code": "sales", "TaxCategory.name": "Sales", "TaxRate.name": "Sales tax",
  invoice_prefix: "INV-", credit_prefix: "CR-", grace_days: 3, terms_days: 14, refund_limit_minor: 10000, "DebtStep.after_days": 7, "UseGiftCard.code": "GIFT-7K2M-94QD",
  "SettingsPart.code": "merchant", "SettingsPart.name": "Merchant account", "ProviderKind.code": "pretend", "ProviderKind.name": "Demo, with no real money", "ProviderAccount.key_name": "harbour", "ProviderAccount.state": "on", "DebtStep.action": "message",
  "SharedBill.pays": "50 percent", "SharedBills.mark": "9f2c41d07ab35e8816c4f0aa",
  "OpenPart.because": "The bill of 1 January from the previous system.",

  // Content
  "ContentKind.code": "plan", "ContentKind.name": "Plan", "ContentKind.plural": "Plans", "ContentKind.about": "What a member can join.", "ContentKind.section": "Memberships", "ContentKind.title_from": "name", "ContentKind.summary_from": "cadence",
  "Content.kind": "plan", "ContentFound.kind": "plan", "ContentPreview.kind": "plan", "ContentRelated.kind": "plan", "ContentReleaseItem.kind": "plan", "ContentRow.kind": "plan", "ContentWaiting.kind": "plan", "NewContent.kind": "plan", "Published.kind": "plan",
  "Content.title": "One Club", "ContentFound.title": "One Club", "ContentPreview.title": "One Club", "ContentRelated.title": "One Club", "ContentReleaseItem.title": "One Club", "ContentRow.title": "One Club", "ContentWaiting.title": "One Club", "ContentVersion.title": "One Club", "ContentComing.title": "One Club", "Published.title": "One Club",
  summary: "Monthly, 129.00 USD", "ContentFact.label": "Billed", "ContentFact.value": "Monthly", "ContentField.name": "cadence", "ContentField.label": "Billed", "ContentChange.field": "cadence", "ContentChange.label": "Billed", "ContentRelated.field": "plans",
  "ContentWrong.field": "name", "ContentWrong.message": "This is needed.", "ContentFound.message": "This is needed.", "ContentVersion.number": 3, "Published.number": 3, "ContentVersion.origin": "harbor", held_by: 184,
  "ContentNewRelease.name": "Prices for January", "ContentRelease.name": "Prices for January", "ContentReleaseRow.name": "Prices for January", "ContentReleaseRow.items": 4, to_fix: 1,
  alt: "Two people on a sailing boat", "ContentImageRow.name": "boat.jpg", "ContentNewImage.name": "boat.jpg", "ContentNewImage.size": 248000, "ContentImageRow.used": 2, largest: 10485760, "ContentSize.type": "image/webp", width: 1200, height: 800,

  // Staff, keys and sign-in
  "OwnRole.name": "Front desk", "OwnRole.about": "Members, bookings and check-in.", "RoleTerms.name": "Front desk", "RoleChange.role": "Front desk", "GroupRule.role": "Front desk", "GroupRule.label": "Front desk", group_value: "harbor-front-desk", permissions: "people.read",
  "ApiKey.name": "Website", "MadeKey.name": "Website", "NewKey.name": "Website", key_prefix: "hbr_4fKq", way: "password", "OwnWay.name": "Password", "StaffWay.name": "Password", "StaffMember.name": "Lena Marsh", "StaffMember.email": "lena.marsh@tidewater.example.com",
  "Provider.name": "Tidewater sign-in", "NewProvider.name": "Tidewater sign-in", "NewProvider.kind": "openid", "NewProvider.address": "https://harbor.tidewater.example.com", "Provider.kind": "openid", "Provider.address": "https://harbor.tidewater.example.com", ".address": "https://harbor.tidewater.example.com", "Trip.url": "https://login.tidewater.example.com/authorize?client_id=harbor-tidewater", "Begin.address": "https://harbor.tidewater.example.com", issuer: "https://login.tidewater.example.com", client_id: "harbor-tidewater", domains: "tidewater.example.com", proof_values: "mfa",
  return_address: "https://harbor.tidewater.example.com/sign-in", "Return.state": "Yq7dV2mB0x", "LinkSignIn.token": "c0ZkN3pWb1R4", device: "Firefox on Windows", idle_minutes: 15, session_hours: 12, "HostedHelpFor.hours": 24, "UpdateTo.version": "0.9.0",

  // Moving from another system
  source_key: "M-10482", billing_day: 1, sample: 25, "Move.size": "small", "Move.notes": "The office is closed on Friday.",
  "StepNow.key": "collect", "StepNow.who": "Whoever has the contract with your current provider", "SheetLine.starts_at": "06:30:00", "LineChoice.starts_at": "06:30", "ChangeBack.file": "people", "Incoming.file": "people", "ImportProblem.file": "people", "Refused.file": "people",
  "ChangeBack.before": { phone: "+12125550111" }, "ChangeBack.after": { phone: "+12125550134" }, "Incoming.values": { phone: "+12125550134" }, "StepNow.title": "Collect", "Planned.key": "collect", "StepNow.todo": "Ask your current provider for the files on the list.", "StepNow.proof": "Harbor has received every kind of data you need.", "StepNow.evidence": "9 of 9 kinds of data are here.",
  "Gate.title": "The data agrees", "Gate.evidence": "The last import is in, and it agrees with Harbor.",
  "AskNow.key": "people", "AskNow.label": "Everyone you have a record of", "AskNow.called": "Member list", "AskNow.holds": "Member number, name and birth date.", "Asks.letter": "Hello, we are moving to another system and need these exports.",
  "Need.field": "birth_date", "Need.message": "Say how dates are written.", "Need.table": "members.csv", "Unknown.field": "state", "Unknown.value": "On hold",
  "TableKind.label": "People", "TableKind.about": "One row for each person.", "TableRecipe.name": "members.csv", "NewImportFile.name": "members.csv", "NewImportFile.size": 482000, "Sketch.name": "Move from the old system", "Example.name": "members.csv",
  "Refused.key": "people-birth_date-1", "Refused.message": "This is not a date.", "Refused.lines": 212, "ImportProblem.message": "This is not a date.", "ImportProblem.severity": "refused", "ImportProblem.id": 1, "NewReason.key": "people-birth_date-1",
  held_why: "There are 1210 people. The delivery before had 1840, and you asked to be told when more than 20% are gone.", every_minutes: 1440, full_every_days: 1, shrink_percent: 20,
  file_name: "bills-january.csv", "NewComparison.csv": "member,amount\nM-10482,129.00", "NewProof.csv": "member,amount\nM-10482,129.00", payer_column: "member", amount_column: "amount", differ: 2, different: 2, not_found: 1, only_here: 1, only_there: 1,
  "Cause.key": "plan:One Club:-1000", "Cause.title": "Everyone on One Club differs by the same amount", "Cause.advice": "Usually a price that changed in one of the two systems. Compare the price of the plan.",
  "ChangeLine.field": "Phone", "ChangeLine.was": "+12125550111", "ChangeLine.now": "+12125550134", "Fact.label": "Members", "Fact.value": "1840",
  "DayNow.changes": 14, "DayNow.incoming": 3, "DayNow.staff": 6, open_changes: 0, "RunBy.area": "people", "RunBy.name": "People", "RunBy.runner": "there",
  "AuditEntry.title": "Cancelled the One Club membership of June Harrow", "AuditEntry.action": "membership.cancelled", "AuditEntry.subject_type": "membership", "AuditEntry.details": "Ends 2030-01-31",
  "SheetLine.title": "Print the list of classes", "SheetLine.detail": "One copy for each desk.", "SheetLine.measured": false, "LineChoice.title": "Print the list of classes",

  // One answer must not contradict itself: what is counted, what is left and what is said fit the state beside them.
  starts_local: "2030-01-15T09:00", "ClassSession.starts_local": "2030-01-15T09:00", "Cover.starts_local": "2030-01-15T09:00", "Rental.starts_local": "2030-01-15T20:00", ends_at: "2030-01-15T14:45:00Z", expires_at: "2030-01-16T02:00:00Z", period_end: "2030-01-31", ends_on: "2030-03-31", "Unbilled.to": "2030-01-31", "OpenPart.to": "2030-01-31", "BilledHere.to": "2030-01-31", "Planned.to": "2030-01-18",
  "Gap.why": "The room is closed that day.", "Season.name": "Winter 2030", "Rolled.sessions": 84, "ClassKind.sessions": 126,
  "ClassSession.minutes": 45, "ClassSession.needs_coach": false, "Cover.minutes": 45, "Offering.name": "Junior Sailing", "Offering.activity": "Learn to Sail", "Offering.capacity": 24, "Offering.taken": 21, "Offering.planned_sessions": 10, "Offering.sessions": 10, "Meets.weekdays": [1],
  "Enrolment.state": "enrolled", "Rental.purpose": "Choir practice",
  "Company.agreements": 1, "Company.employees": 1, "Company.members": 1, "Agreement.used_by": 1,
  "IncreaseRow.by": "Lena Marsh", "Increase.by": "Lena Marsh",
  "Invoice.credit_notes": [], "Invoice.settlements": [], "Installment.amount_minor": 13020, "BillingAccount.entries": [], "BillingAccount.booking_fees": [], "BillingAccount.way_to_pay": "chosen",
  "BillingRun.kind": "bill", "BillingRun.odd": [], "BillingRun.payers": 185, "BillingRun.total_minor": 4216404, "BillingRun.net_minor": 3900094, "BillingRun.tax_minor": 316310, "BillingRun.previous_minor": 3575658,
  "Payment.refunds": [], "Payment.disputes": [], "DepositRow.payments": 0,
  "ContentChecked.ready": false, "ContentRelease.ready": false, "ContentDraft.outdated": false, "ContentDraft.retires": false, "ContentVersion.retires": false, "ContentReleaseItem.retires": false, "ContentChange.long": false, "Content.missing": [], "Content.later": [],
  "Import.held_why": [], "NewImportFile.name": "members.csv", "SendTo.name": "members.csv", "Feed.full_late": false, "Feed.waiting": 0, "RunBy.waits_to_charge": false, "Refused.rows": 1,
  "AskNow.why": "Everything else points at a person by member number.", "AskNow.holds": "Member number, name and birth date.", "AskNow.state": "here", "AskNow.later": false, "AskNow.from_payments": false, "Asks.cannot_move": [["Passwords", "No system can read them back. Members choose a new one."]],
  "SampleMember.changed_since": false, "SampleMember.why": ["Pays for somebody else"], "PassOver.reason": "One company pays by bank transfer and is checked by hand.", "NewReason.reason": "Test account", "ChangeBack.kind": "changed", "Turn.rehearsal": false, "Turn.state": "switched", "MoveRow.state": "switched", "Move.state": "switched",
  "Role.name": "Front desk", "Role.about": "Members, bookings and check-in.", "Role.everything": false, "Role.people": 6,
  "DeskStaff.email": "lena.marsh@tidewater.example.com", "DeskStaffChoice.email": "lena.marsh@tidewater.example.com", "StaffProfile.email": "lena.marsh@tidewater.example.com", "OpenSession.locked": false, "Provider.people": 14, "Provider.state": "checked", "Arrived.purpose": "sign_in",

  // Payments that failed, card readers and moving payments. A link's secret and a stored card's reference are made up on purpose.
  "Payment.amount_minor": 12900, "Paid.amount_minor": 12900,
  "Failure.kind": "declined", "Failure.code": "insufficient_funds", "Failure.cause": "no_money", "Failure.next": "again", "Failure.held": false, "Failure.to_say": "Your bank did not accept your payment. We will try again in a few days. You can also pay now, or use another card.",
  "Decide.reason": "They looked at their statement, and this payment is not on it.", "UnplacedNotice.kind": "payment", "UnplacedNotice.notice_id": "example-notice-0041",
  "ReturnRate.debits": 412, "ReturnRate.returned": 9, "ReturnRate.returned_ppm": 21844, "ReturnRate.administrative": 4, "ReturnRate.administrative_ppm": 9708, "ReturnRate.unauthorized": 1, "ReturnRate.unauthorized_ppm": 2427, "ReturnRate.over": false, "ReturnRate.warning": false,
  "Terminal.device": "EXAMPLE-READER-01", "Terminal.name": "Front desk reader", "NewTerminal.device": "EXAMPLE-READER-01", "NewTerminal.name": "Front desk reader",
  "FoundThere.reason": "It is in their list of payments, with the same amount and time.", "LetGo.reason": "The provider has no payment of this amount on that day.",
  "PaymentsReady.ready": false, "PaymentsReady.memberships": 257, "PaymentsReady.payers": 185, "PaymentsReady.proven": 181, "PaymentsReady.blockers": [{ problem: "no_method", count: 3, accepted: 1 }, { problem: "expired", count: 1, accepted: 0 }, { problem: "other_amount", count: 1, accepted: 0 }],
  "PaymentsReady.rules": [{ rule: "named", count: 198 }, { rule: "no_method", count: 3 }, { rule: "usual", count: 56 }], "OldNotices.heard": 171, "OldNotices.no_payer": 0, "OldNotices.no_how": 0, "OldNotices.still": false,
  "Open.problem": "no_method", "PaysWith.rule": "named", "Accept.problem": "no_method", "SwitchException.problem": "no_method", "NewExceptions.note": "They pay at the desk until their new card is here.", "SwitchException.note": "They pay at the desk until their new card is here.",
  "LastRunCompared.month": "2029-12-01", "LastRunCompared.same": 183, "LastRunCompared.explained": 1, "LastRunCompared.unexplained": 1, "LastRunCompared.there_minor": 2385500, "LastRunCompared.here_minor": 2373600,
  "LastRunCompared.differences": [
    { kind: "other_amount", account_id: "01a2a01b-365b-7524-9e54-4ee67f35a849", payer: "June Harrow", plan: "One Club", there_minor: 11900, here_minor: 12900, payments: ["P-20418"], reason: null },
    { kind: "only_there", account_id: "01a2a01f-e192-768f-9964-65d1eab55ff3", payer: "Maya Lindqvist", plan: "One Club", there_minor: 12900, here_minor: 0, payments: ["P-20431"], reason: { ended: { on: "2029-12-20" } } },
  ],
  "Unseen.said": "No notice about a payment of the old system came from your provider in the last 31 days. Harbor will not notice when the old system charges somebody too. Compare the payouts of both every day for the first month.", "Unseen.note": "The office compares the payouts every morning.",
  "SettleUnseen.reason": "The old system took its last payment on 31 December.", "PaidThere.refunded_minor": 0,
  "FileRead.rows": 4, "FileRead.matched": 3, "FileRead.stored": 3, "FileRead.saved": false, "FileRead.not_in_file": ["Maya Lindqvist"], "FileRow.found": "nobody", "FileRow.line": 5, "FileRow.label": "Visa ending 4242", "FileRow.message": "Harbor does not know the number M-10977. The card may be fine.",
  "Proving.findings": [{ finding: "matched", count: 181 }, { finding: "expired", count: 1 }],
  "Fixed.left": [], "ProvedMethod.kind": "card", "ProvedMethod.finding": "matched", "ProvedMethod.holds": [], "ProvedMethod.token_ref": "example-stored-card-0001", "Listed.token": "example-stored-card-0001", "Listed.label": "Visa ending 4242",
  "LinkRow.kind": "card", "LinkRow.expires_at": "2030-02-14T14:00:00Z", "PayLinkMade.expires_at": "2030-02-14T14:00:00Z", "LinkPage.kind": "card", "LinkSecret.secret": "example-link-secret", "OpenLink.secret": "example-link-secret",
  "MethodLinkMade.url": "https://harbor.tidewater.example.com/pay#example-link-secret", "PayLinkMade.url": "https://harbor.tidewater.example.com/pay#example-link-secret",
  "OldPayments.count": 1, "OldPayments.declined": 0, "OldPayments.paid_minor": 12900, "OldPayments.refunded_minor": 0, "OldPayment.refunded_minor": 0,
  "WhatFor.reason": "Their January, paid there before the switch.", "PaidDays.from": "2030-01-01", "PaidDays.to": "2030-01-31", "GivenAgreement.kind": "card",
  "NewExceptions.accept": [{ problem: "no_method", account_id: "{account}", membership_id: "{membership}" }], "Wording.version": CARD_WORDS.version, "Wording.text": CARD_WORDS.text, "Fixed.fixed": 1, "StaffChange.name": "Lena Marsh", "ProviderChange.address": "https://harbor.tidewater.example.com",
};

/** A payment that somebody let go of, and a check of the stored cards. */
const LET_GO = { state: "missed", paid: [], version: 3, decline_text: "Somebody looked at the provider and let go of it.", settled_at: "2030-01-17T15:00:00Z" };
const CHECK = { id: "01a2a01b-365b-7524-9e54-4ee67f35a849", created_at: "2030-01-15T14:00:00Z", next_run: "2030-02-01", started_by: "Lena Marsh", total: 182 };

/** Who ended a membership, as the activity tells it. */
const PERSON = "01a2a01b-365b-7524-9e54-4ee67f35a849", HELD = "01a2a01b-3662-7b0e-8f0c-0c41d2f6a918", STAFF = "01a2a01b-2f10-7d4a-b6a1-5f0e2c7793bd", CLUB = "01a2a01b-2e07-7c33-9a52-81d6c0a4e2f7";
const LINE = {
  id: "01a2a0f4-91c3-7e21-8a6d-3b1f0c5d7e90", occurred_at: "2030-01-15T14:00:00Z", by: "Lena Marsh", title: "Cancelled the One Club membership of June Harrow", details: ["Ends 2030-01-31"], reason: "Moving away",
  club: "Tidewater Harbour", club_id: CLUB, time_zone: "America/New_York", links: [{ kind: "person", id: PERSON, text: "June Harrow" }],
  actor: { kind: "staff", id: STAFF, name: "Lena Marsh" }, action: "membership.cancelled", subject_type: "membership", subject_id: HELD, person_id: PERSON, person_name: "June Harrow", before: { state: "active" }, after: { state: "active", ends_on: "2030-01-31", club_id: CLUB },
};

/** Somebody without a card whom staff took on by name. */
const TAKEN_ON = { account_id: "01a2a01b-365b-7524-9e54-4ee67f35a849", membership_id: "01a2a01b-365b-7524-9e54-4ee67f35a849", payer: "June Harrow", accepted_by: "Lena Marsh" };

/** What a request says that it may leave out, where the answer beside it makes no sense without. */
export const ALSO_SENT = {
  foundPaymentAtProvider: { provider_ref: "example-payment-0117" },
  openMethodLink: { agreed: CARD_WORDS.version },
};

/**
 * What a route leaves behind, where the answer of another route with the same shape says something else: after
 * `commitPriceIncrease` the increase is no draft any more. Only for answers that are not recorded.
 */
export const AFTER = {
  commitPriceIncrease: { state: "scheduling" },
  readAuditLog: { entries: [LINE], next: null },
  askAuditLog: {
    answer: "Lena Marsh, on 2030-01-15 at 09:00", find: { person_id: PERSON, what: "membership cancel" }, shown: [{ field: "about", label: "June Harrow" }, { field: "what", label: "Memberships cancelled" }],
    unsure: [], missed: [], page: { entries: [LINE], next: null },
  },
  listAuditFilters: { what: [{ value: "membership cancel", label: "Memberships cancelled" }], by: [{ value: STAFF, label: "Lena Marsh" }], clubs: [{ value: CLUB, label: "Tidewater Harbour" }] },
  listAuditGaps: { route: "POST /v1/people/{id}/notes", times: 1, last_at: "2030-01-15T14:00:00Z" },
  answerRental: { state: "approved" },
  takeCover: { state: "taken", taken_by: "Maya Lindqvist", taken_at: "2030-01-15T14:00:00Z", candidates: [] },
  addGame: { kind: "game", name: "Harbour League", staff: [] },
  setScore: { kind: "game", name: "Harbour League", staff: [], home_score: 3, away_score: 1 },
  changeBillingRun: { state: "running" },
  useGiftCard: { credit_minor: 5000 },
  settlePayoutLine: { unmatched_minor: 0 },
  publishRelease: { found: [], ready: true, published_at: "2030-01-15T14:00:00Z", items: [{ id: "01a2a01b-365b-7524-9e54-4ee67f35a849", kind: "plan", title: "One Club", summary: ["Monthly, 129.00 USD"], changes: [], retires: false, to_fix: 0 }] },
  checkImport: { state: "checking", rows_done: 2410 },
  loadImport: { state: "loading", rows_done: 2410 },
  startMove: {
    state: "preparing", turns: [],
    gates: [{ key: "data", title: "The data agrees", passed: false, evidence: "Harbor and the files do not agree yet." }],
    steps: [{ key: "collect", title: "Collect", who: "Whoever has the contract with your current provider", todo: "Ask your current provider for the files on the list.", proof: "Harbor has received every kind of data you need.", state: "doing", evidence: "Nothing has come in yet.", in_the_way: [{ step: "collect", message: "Still needed: Everyone you have a record of." }] }],
  },
  closeMove: { state: "closed" },
  dropMove: { state: "dropped", turns: [] },
  markSample: { state: "right" },
  switchToHarbor: { state: "switching" },
  stopSwitch: { state: "stopped" },
  confirmOffBilling: { confirmed_at: "2030-01-15T14:00:00Z", confirmed_by: "Lena Marsh" },
  switchBack: { state: "returning" },
  waiveOpenPart: { state: "waived", reason: "Paid at the desk before the switch." },
  settleChangeBack: { state: "harbor" },
  inviteStaff: { state: "invited" },
  revokeKey: { revoked_at: "2030-01-15T14:00:00Z" },
  switchProviderOn: { state: "on" },
  // Asking to stop a payment changes nothing yet: the provider says later whether it worked.
  cancelPayment: { state: "unknown", paid: [] },
  foundPaymentAtProvider: { state: "unknown", paid: [], version: 3, found_ref: "example-payment-0117", look: "Somebody found this at the provider as example-payment-0117. Harbor waits for the provider's notice, and charges nothing else until then. Have the provider send the notice again." },
  letGoOfPayment: LET_GO,
  decideOnFailure: { ...LET_GO, cause: "run" },
  payAtTerminal: { cause: "desk", settled_at: "2030-01-15T14:00:00Z" },
  pretendToPay: { cause: "link", provider: "demo", settled_at: "2030-01-15T14:00:00Z" },
  markPaymentLookedAt: { version: 3, look: null },
  testProviderAccount: { answer: "works" },
  readProviderTest: { answer: "works" },
  listOpenPayments: { payer: "Maya Lindqvist", plan: "One Club" },
  listSwitchExceptions: TAKEN_ON,
  acceptSwitchExceptions: TAKEN_ON,
  listAgreements: { card: CARD_WORDS, bank: BANK_WORDS },
  readProving: { last: { ...CHECK, state: "done", done: 182, finished_at: "2030-01-15T14:06:00Z" } },
  changeProving: { last: { ...CHECK, state: "running", done: 0 }, findings: [{ finding: "new", count: 182 }] },
  readMethodLink: { words: CARD_WORDS },
  openMethodLink: { state: "ready", url: "https://pay.example.com/store-a-card", words: CARD_WORDS },
  backFromMethodLink: { state: "done", words: CARD_WORDS },
};
