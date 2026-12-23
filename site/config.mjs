/** What changes about the site without changing the site. */
export const SITE = "https://harborforclubs.com";
export const REPO = "https://github.com/CoderHelm/harbor";

/** The public demo of Tidewater. Turn `live` on when it answers, and the first button on the front page goes there. */
export const DEMO = { url: "https://demo.harborforclubs.com", live: true };

/**
 * The docs: areas, then sections, then pages in reading order. `file` is where the text lives. There is no second copy.
 * Every Markdown file in a section's `folder` is added by itself, after the pages named here or before them if `first` is set.
 * A section without pages is not shown, so a folder can be named before anything is in it.
 * With `waits` the folder is left out until no link or picture in it is missing, and the build says what it waits for.
 * docs/contributing/writing-docs.md says how to write a page.
 */
export const AREAS = [
  { name: "Start", sections: [
    { name: "Start", folder: "docs/start", first: true, pages: [
      { slug: "try-it", file: "docs/try-it.md", name: "Run it on your machine", about: "The whole of Harbor on your own computer, with an invented club in it." },
    ] },
  ] },
  { name: "Use Harbor", sections: [
    { name: "Every day", folder: "docs/using", pages: [] },
    { name: "Front desk", folder: "docs/desk", pages: [] },
    { name: "Members and families", folder: "docs/members", pages: [] },
    { name: "Memberships", folder: "docs/memberships", pages: [] },
    { name: "Billing and payments", folder: "docs/payments", waits: true, pages: [] },
    { name: "Schedule", folder: "docs/schedule", pages: [] },
    { name: "Papers to sign", folder: "docs/papers", pages: [] },
    { name: "Messages", folder: "docs/messages", pages: [] },
    { name: "Staff", folder: "docs/staff", pages: [] },
  ] },
  { name: "Move in", sections: [
    { name: "Moving to Harbor", folder: "docs/moving", waits: true, first: true, pages: [
      { slug: "how-a-move-goes", file: "docs/how-a-move-goes.md", name: "How a move goes", about: "The steps from the first test to the day you switch, and how to go back." },
      { slug: "moving-in", file: "docs/moving-in.md", name: "Bring your data in", about: "Send the files your current system exports, check every row, load them and see the proof." },
      { slug: "taking-data-out", file: "docs/taking-data-out.md", name: "Take your data out", about: "Everything Harbor holds, as plain files, whenever you ask." },
      { slug: "import-format", file: "docs/import-format-v1.md", name: "Import format", about: "Every file and every column, version 1." },
      { slug: "recipes", file: "docs/recipe.md", name: "Recipes", about: "How Harbor reads the database of another system." },
    ] },
  ] },
  { name: "Run Harbor", sections: [
    { name: "On your own AWS account", folder: "docs/running", pages: [
      { slug: "install", file: "docs/install.md", name: "Host it yourself on AWS", about: "One stack in your own account, from a browser or a terminal." },
      { slug: "costs", file: "docs/costs.md", name: "What it costs", about: "What AWS charges for, with the sums and where each price comes from." },
      { slug: "updating", file: "docs/updating.md", name: "Update", about: "One press, and it is taken back if requests start to fail." },
      { slug: "backups", file: "docs/backups.md", name: "Back up and restore", about: "What is kept, for how long, and how to go back." },
      { slug: "uninstalling", file: "docs/uninstalling.md", name: "Uninstall", about: "What goes, what is kept, and how to come back." },
      { slug: "running/demo", file: "docs/demo.md", name: "Run a public demo", about: "A Harbor anyone can walk into, with a copy for each visitor." },
    ] },
    { name: "Sign-in", folder: "docs/sign-in", first: true, pages: [
      { slug: "signing-in", file: "docs/sign-in.md", name: "How sign-in works", about: "Who gets in, what Harbor checks, and how long a sign in lasts." },
      { slug: "security", file: "docs/spec/07-security.md", name: "Security and privacy", about: "Sign-in, permissions, personal data and the install." },
    ] },
  ] },
  { name: "Developers", sections: [
    { name: "Build with the API", folder: "docs/developers", waits: true, pages: [] },
    { name: "API reference", api: true, pages: [
      { slug: "api", file: "docs/api.md", name: "All routes", about: "Every route by what you want to do, with an example request and its answer." },
    ] },
    { name: "Look up", pages: [
      { slug: "events", file: "docs/events.md", name: "Hear about changes", about: "What Harbor tells your other software, and when." },
      { slug: "commands", file: "docs/commands.md", name: "Commands", about: "The harbor program and the installer, with every option." },
    ] },
  ] },
  { name: "Work on Harbor", sections: [
    { name: "Taking part", folder: "docs/contributing", pages: [
      { slug: "contributing", file: "CONTRIBUTING.md", name: "Contribute", about: "How to help, and what never goes in the repository." },
      { slug: "reporting", file: "SECURITY.md", name: "Report a security problem", about: "How to tell us about a security hole, privately." },
      { slug: "contributing/adding-a-route", file: "docs/routes.md", name: "Add a route", about: "How a new route says who may use it, and how that is tested." },
    ] },
    { name: "How Harbor is built", pages: [
      { slug: "architecture", file: "docs/spec/02-architecture.md", name: "Architecture", about: "Rust, PostgreSQL, serverless on AWS, and why." },
      { slug: "data-model", file: "docs/spec/03-data-model.md", name: "Data model", about: "The tables, and what the database itself refuses." },
      { slug: "api-rules", file: "docs/spec/04-api-and-events.md", name: "API and events", about: "What every route and every event has in common, as it is meant to stay." },
      { slug: "billing", file: "docs/spec/10-billing.md", name: "Billing", about: "The ledger, the monthly run, payments, debts and matching." },
      { slug: "moving-your-data", file: "docs/spec/05-moving-your-data.md", name: "Moving your data", about: "How a load works, what it refuses, and the rules every move follows." },
    ] },
  ] },
];

/** Pages that are gone, and the one that took their place. Their old address sends people on, and so does a link to the file. */
export const MOVED = {
  // Without `to` the address leads to the first page.
  status: { file: "docs/status.md" },
  roadmap: { file: "docs/spec/08-roadmap.md" },
  spec: {},
  product: {},
  "back-office": {},
  "move-without-stopping": { file: "docs/move-without-stopping.md", to: "docs/how-a-move-goes.md" },
  "using/everyday": { file: "docs/using/everyday.md", to: "docs/using/find-somebody.md" },
  "using/memberships": { file: "docs/using/memberships.md", to: "docs/memberships/sell.md" },
  "using/schedule": { file: "docs/using/schedule.md", to: "docs/schedule/a-day-of-classes.md" },
};

/**
 * The API reference has a page for each thing one wants to do. `tags` are the groups the code gives its routes.
 * A tag nobody names here gets a page of its own, so a new part of the API is never missing.
 */
export const API = [
  { slug: "people", name: "People and families", about: "Find, add and change people, and say who may do what for whom.", tags: ["People"] },
  { slug: "memberships", name: "Memberships and plans", about: "See what plans there are, sell a membership, freeze it, change it and end it.", tags: ["Catalog", "Memberships"] },
  { slug: "companies", name: "Companies", about: "Employers that pay a part for their people.", tags: ["Companies"] },
  { slug: "schedule", name: "Schedule", about: "Read the timetable, and plan, publish, move and cancel classes.", tags: ["Schedule"] },
  { slug: "bookings", name: "Bookings", about: "Check whether somebody can come, book them, and check them in.", tags: ["Bookings"] },
  { slug: "coaches", name: "Coaches and cover", about: "Who teaches, what they are qualified for, and who takes a class over.", tags: ["Instructors"] },
  { slug: "programs", name: "Lessons, camps and leagues", about: "Seasons, what runs in them, and who is enrolled.", tags: ["Programs"] },
  { slug: "billing", name: "Bills and the monthly run", about: "Who pays, what is on a bill, the monthly run, shared bills and credit.", tags: ["Billing"] },
  { slug: "payments", name: "Payments and debts", about: "Take a payment, give it back, keep a card on file, and follow what is owed.", tags: ["Payments"] },
  { slug: "books", name: "Payouts and the ledger", about: "Match what arrived in the bank, and hand the books to finance.", tags: ["Books"] },
  { slug: "front-desk", name: "Front desk and sales", about: "Read a card, let somebody in, bring guests, sell from the shelf and count the drawer.", tags: ["Front desk", "Desk sales", "Stock"] },
  { slug: "doors", name: "Doors and machines", about: "Who may come in and when, cards, desks and doors, and the machines beside them.", tags: ["Access", "Machines"] },
  { slug: "papers", name: "Papers and signing", about: "Write a text, ask for a signature, sign with a link, and keep or delete what was signed.", tags: ["Documents", "Signing"] },
  { slug: "messages", name: "Messages", about: "Which messages a club sends, their words, who agreed to them, and what became of each.", tags: ["Messages"] },
  { slug: "webhooks", name: "Webhooks", about: "The addresses that hear events, and every try to reach them.", tags: ["Webhooks"] },
  { slug: "your-site", name: "Your own site", about: "Apps, what anybody may see, signing members in, and what a member sees and does.", tags: ["Developers", "Public", "Member sign-in", "Me"] },
  { slug: "moving-data", name: "Moving data", about: "Bring files in, prove them, and take everything out.", tags: ["Moving data"] },
  { slug: "clubs", name: "Clubs and the day", about: "The clubs there are, how they stand today, and who changed what.", tags: ["Clubs", "Overview", "Audit"] },
  { slug: "administration", name: "Staff, roles and keys", about: "Who can sign in, what they may do, and the keys of other programs.", tags: ["Administration"] },
  { slug: "public", name: "What a club shows everybody", about: "Clubs, plans and the timetable, for a website with a publishable key.", tags: ["Public"] },
  { slug: "member-sign-in", name: "Members signing in", about: "Send a member to Harbor's page, swap the code for tokens, and sign them out.", tags: ["Member sign-in"] },
  { slug: "me", name: "A signed in member", about: "What an app may read and change for the member who signed in, and for their children.", tags: ["Me"] },
  { slug: "apps", name: "Websites and apps", about: "Let a website or an app in, and say how members sign in.", tags: ["Developers"] },
  { slug: "session", name: "Sign-in and the install", about: "The session of a person in a browser, the health of the install and its updates.", tags: ["Session", "Health", "Updates"] },
];

/** The code calls everything about money Billing. That is too much for one page, so it is three. */
export const groupOf = (path, tag = "Other") => (tag !== "Billing" ? tag : /journal|ledger|matching|payout|deposit/.test(path) ? "Books" : /payments|methods|setups|gift-card|debts|write-off/.test(path) ? "Payments" : tag);

/** Words that people use for the same thing. Searching for one finds the others too. */
export const SAME = [
  ["freeze", "pause", "hold", "suspend", "break"],
  ["end", "cancel", "quit", "leave", "stop", "terminate"],
  ["member", "customer", "client", "person", "somebody", "people"],
  ["coach", "instructor", "teacher", "trainer"],
  ["class", "session", "lesson"],
  ["cover", "substitute", "sub", "replacement", "sick"],
  ["sign-in", "signing", "login", "log-in", "password", "sso", "authenticator"],
  ["role", "permission", "rights", "access"],
  ["household", "family", "parent", "child", "guardian"],
  ["merge", "duplicate", "twice", "double"],
  ["block", "ban"],
  ["price", "cost", "fee", "rate"],
  ["bill", "invoice", "billing", "charge"],
  ["owe", "debt", "balance", "unpaid", "overdue"],
  ["import", "upload", "migrate", "move", "bring"],
  ["export", "download", "copy"],
  ["restore", "recover", "backup"],
  ["update", "upgrade"],
  ["undo", "revert"],
  ["room", "court", "pool", "studio", "space"],
  ["waitlist", "waiting", "full"],
  ["check", "attendance"],
  ["key", "token"],
  ["paging", "pagination", "cursor", "next"],
  ["idempotency", "repeat", "retry"],
  ["webhook", "event", "notification"],
  ["delete", "remove", "uninstall"],
  ["note", "comment"],
  ["waiver", "paper", "document", "contract", "sign", "signature"],
  ["sell", "sale", "shop", "receipt", "till"],
  ["entry", "door", "scan", "gate", "visit"],
  ["message", "email", "text", "sms", "mail"],
  ["guest", "visitor", "pass"],
];
