/** What changes about the site without changing the site. */
export const SITE = "https://harborforclubs.com";
export const REPO = "https://github.com/CoderHelm/harbor";

/** The public demo of Tidewater. Turn `live` on when it answers, and the first button on the front page goes there. */
export const DEMO = { url: "https://demo.harborforclubs.com", live: true };

/**
 * The docs: areas, then sections, then pages in reading order. An area is a tab in the header and has a menu of its own.
 * `file` is where the text lives. There is no second copy.
 * Every Markdown file in a section's `folder` is added by itself, after the pages named here or before them if `first` is set.
 * A section without pages is not shown, so a folder can be named before anything is in it.
 * With `waits` the folder is left out until no link or picture in it is missing, and the build says what it waits for.
 * Sections can share a folder: each lists in `takes` the files it shows, in reading order. `numbered` keeps the number of a step in its name.
 * docs/contributing/writing-docs.md says how to write a page.
 */
export const AREAS = [
  { name: "Guides", sections: [
    { name: "Start", folder: "docs/start", first: true, pages: [
      { slug: "try-it", file: "docs/try-it.md", name: "Run Harbor locally", about: "The whole of Harbor on your own computer, with an invented club in it." },
    ] },
    { name: "Daily work", folder: "docs/using", pages: [] },
    { name: "Front desk", folder: "docs/desk", pages: [] },
    { name: "Members and families", folder: "docs/members", pages: [] },
    { name: "Memberships", folder: "docs/memberships", pages: [] },
    { name: "Billing and payments", folder: "docs/payments", waits: true, pages: [] },
    { name: "Schedule", folder: "docs/schedule", pages: [] },
    { name: "Papers to sign", folder: "docs/papers", pages: [] },
    { name: "Messages", folder: "docs/messages", pages: [] },
    { name: "Staff", folder: "docs/staff", pages: [] },
  ] },
  { name: "Migration", sections: [
    { name: "Overview", folder: "docs/moving", waits: true, takes: ["README", "how-long-it-takes", "what-to-ask-for", "when-they-refuse", "questions"], pages: [] },
    { name: "The eleven steps", folder: "docs/moving", waits: true, numbered: true, takes: [/^\d+-/, "run-sheet"], pages: [] },
    { name: "Payments and billing", folder: "docs/moving", waits: true, takes: ["payments", "billing-proof", "who-pays-what"], pages: [] },
    { name: "Classes and part of a club", folder: "docs/moving", waits: true, takes: ["classes", "some-people-first"], pages: [] },
    { name: "Files and programs", folder: "docs/moving", waits: true, takes: ["your-app", "connect", "by-a-program", "matching"], pages: [
      { slug: "moving-in", file: "docs/moving-in.md", name: "Import data", about: "Send the files your current system exports, check every row, load them and see the proof." },
      { slug: "taking-data-out", file: "docs/taking-data-out.md", name: "Export data", about: "Members, memberships, balances and bookings as plain files, at any time." },
      { slug: "import-format", file: "docs/import-format-v1.md", name: "Import format", about: "Every file and every column, version 1." },
      { slug: "recipes", file: "docs/recipe.md", name: "Recipes", about: "How Harbor reads the database of another system." },
    ] },
    { name: "Going back", folder: "docs/moving", waits: true, takes: ["going-back", "changes-to-type-in", "money-when-you-go-back"], pages: [] },
  ] },
  { name: "Run Harbor", sections: [
    { name: "On your own AWS account", folder: "docs/running", pages: [
      { slug: "install", file: "docs/install.md", name: "Install on AWS", about: "One stack in your own account, from a browser or a terminal." },
      { slug: "costs", file: "docs/costs.md", name: "AWS costs", about: "What AWS charges for, what makes it more or less, and how to set a budget." },
      { slug: "alarms", file: "docs/alarms.md", name: "Alarms", about: "What each email from AWS means, and what to do first." },
      { slug: "speed", file: "docs/speed.md", name: "Speed and scaling", about: "What grows by itself, what holds it back, and how to measure how fast Harbor is." },
      { slug: "updating", file: "docs/updating.md", name: "Update Harbor", about: "One press, and it is taken back if requests start to fail." },
      { slug: "backups", file: "docs/backups.md", name: "Back up and restore", about: "What is kept, for how long, and how to go back." },
      { slug: "uninstalling", file: "docs/uninstalling.md", name: "Uninstall Harbor", about: "What goes, what is kept, and how to come back." },
      { slug: "running/demo", file: "docs/demo.md", name: "Run a public demo", about: "A Harbor anyone can walk into, with a copy for each visitor." },
    ] },
    { name: "Sign-in", folder: "docs/sign-in", first: true, pages: [
      { slug: "signing-in", file: "docs/sign-in.md", name: "How sign-in works", about: "Who gets in, what Harbor checks, and how long a sign in lasts." },
      { slug: "security", file: "docs/spec/07-security.md", name: "Security and privacy", about: "Sign-in, permissions, personal data and the install." },
    ] },
    { name: "Reference", pages: [
      { slug: "commands", file: "docs/commands.md", name: "Commands", about: "The harbor program and the installer, with every option." },
    ] },
  ] },
  { name: "API", sections: [
    // The pages about every route, these guides with whatever else is in the folder, and then a part for each group of resources in reference.mjs.
    { name: "API", api: true, folder: "docs/developers", waits: true, pages: [], guides: [
      { slug: "developers/first-call", file: "docs/developers/first-call.md", name: "Quickstart", about: "Ask the public demo for its clubs and members from a terminal, without an account or a key." },
      { slug: "developers/book-a-class", file: "docs/developers/book-a-class.md", name: "Book a class from your website", about: "Show tomorrow's classes on a page of your own and let a signed in member book one." },
      { slug: "events", file: "docs/events.md", name: "Events", about: "What Harbor tells your other software, and when." },
    ] },
  ] },
  { name: "Contribute", sections: [
    { name: "Contributing", folder: "docs/contributing", pages: [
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

/** The first pages of the API reference. `parts` are headings of `file`, and `rest` is where a heading goes that nobody names here. */
export const API = {
  file: "docs/developers/keys-and-rules.md",
  pages: [
    { slug: "api", name: "Introduction", about: "Read and change Harbor's data over HTTP: a first call, how data is written, and every resource.", text: "pages/api.md", parts: ["Dates, times and money", "OpenAPI description"], rest: true, also: "reference endpoints routes rest openapi api overview" },
    { slug: "api/authentication", name: "Authentication", about: "Send a key with every request, and give it only the permissions it needs.", lead: "A program signs in with a key. Every request carries it in one header.", parts: ["Keys", "Permissions", "What only a person can do"], also: "auth api key token header scope" },
    { slug: "api/errors", file: "docs/developers/errors.md", name: "Errors", about: "Every kind of refusal the API can answer with, why it comes, and what your program should do." },
    { slug: "api/paging", name: "Paging", about: "Read a long list one page after another.", lead: "A route that lists many records answers with one page of them and says how to get the next.", parts: ["Page through a list"], also: "pagination cursor next limit after" },
    { slug: "api/repeating-a-request", name: "Repeating a request safely", about: "Send a change again without doing it twice, and never overwrite the change of another person.", lead: "A connection can break before the answer arrives. Two headers make it safe to send a request again.", parts: ["Repeat a request safely", "Avoid overwriting changes"], also: "idempotency retry etag version if-match" },
  ],
};

/** Pages that are gone, and the one that took their place. Their old address sends people on, and so does a link to the file. */
export const MOVED = {
  // Without `to` or `page` the address leads to the first page.
  status: { file: "docs/status.md" },
  roadmap: { file: "docs/spec/08-roadmap.md" },
  spec: {},
  product: {},
  "back-office": {},
  "developers/keys-and-rules": { file: "docs/developers/keys-and-rules.md", page: "api/authentication" },
  "developers/errors": { page: "api/errors" },
  "move-without-stopping": { file: "docs/move-without-stopping.md", to: "docs/moving/README.md" },
  "how-a-move-goes": { file: "docs/how-a-move-goes.md", to: "docs/moving/README.md" },
  "using/everyday": { file: "docs/using/everyday.md", to: "docs/using/find-somebody.md" },
  "using/memberships": { file: "docs/using/memberships.md", to: "docs/memberships/sell.md" },
  "using/schedule": { file: "docs/using/schedule.md", to: "docs/schedule/a-day-of-classes.md" },
};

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
