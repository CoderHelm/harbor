/** What changes about the site without changing the site. */
export const SITE = "https://harborforclubs.com";
export const REPO = "https://github.com/CoderHelm/harbor";

/** The public demo of Tidewater. Turn `live` on when it answers, and the first button on the front page goes there. */
export const DEMO = { url: "https://demo.harborforclubs.com", live: true };

/**
 * The docs, in reading order. `file` is where the text lives in the repository. There is no second copy.
 * Every Markdown file in a section's `folder` is added by itself, after the pages named here or before them if `first` is set.
 * With `waits` the folder is left out until no link or picture in it is missing, and the build says what it waits for.
 * Take `waits` away once the folder is out, so that a broken link stops the build and cannot hide the section.
 * Its front matter may say title, menu, description, order, version, building (true) and print (true).
 */
export const DOCS = [
  { name: "Start", folder: "docs/start", pages: [
    { slug: "try-it", file: "docs/try-it.md", name: "Try it on your machine", about: "Harbor with an invented club, in one command." },
    { slug: "status", file: "docs/status.md", name: "What works today", about: "What works, what is being built, and what has been proven." },
  ] },
  { name: "Moving to Harbor", folder: "docs/moving", waits: true, first: true, pages: [
    { slug: "moving-in", file: "docs/moving-in.md", name: "Moving your data in", about: "Send any export, match, check, load, prove." },
    { slug: "how-a-move-goes", file: "docs/spec/05-moving-your-data.md", name: "How a move goes", about: "Every step from the first test to the day you switch, and back if you must." },
    { slug: "move-without-stopping", file: "docs/move-without-stopping.md", name: "Move without stopping your club", about: "Use Harbor while your current system still decides, and switch one club at a time." },
    { slug: "import-format", file: "docs/import-format-v1.md", name: "Import format", about: "Every file and every column, version 1." },
    { slug: "recipes", file: "docs/recipe.md", name: "Recipes", about: "How Harbor reads the database of another system." },
    { slug: "taking-data-out", file: "docs/taking-data-out.md", name: "Taking your data out", about: "The same plain files, whenever you ask." },
  ] },
  { name: "Using Harbor", folder: "docs/using", first: true, pages: [] },
  { name: "Payments", folder: "docs/payments", waits: true, first: true, pages: [] },
  { name: "Developers", folder: "docs/developers", waits: true, first: true, pages: [
    { slug: "api", file: "docs/api.md", name: "API reference", about: "Every route, generated from the code." },
    { slug: "api-rules", file: "docs/spec/04-api-and-events.md", name: "API and events", about: "What every route and every event has in common." },
    { slug: "events", file: "docs/events.md", name: "Events and webhooks", about: "What Harbor tells your other software." },
    { slug: "commands", file: "docs/commands.md", name: "Commands", about: "The harbor program and the installer." },
  ] },
  { name: "Running it", folder: "docs/running", pages: [
    { slug: "install", file: "docs/install.md", name: "Install on AWS", about: "From a browser or a terminal, as one stack in your own account." },
    { slug: "signing-in", file: "docs/sign-in.md", name: "Signing in", about: "Microsoft, Okta, Google or a password, with a second step, and who may do what." },
    { slug: "costs", file: "docs/costs.md", name: "What it costs", about: "What AWS charges for, with the sums and where each price comes from." },
    { slug: "updating", file: "docs/updating.md", name: "Updating", about: "One press, and it is taken back if requests start to fail." },
    { slug: "backups", file: "docs/backups.md", name: "Backups and restoring", about: "What is kept, for how long, and how to go back." },
    { slug: "security", file: "docs/spec/07-security.md", name: "Security and privacy", about: "Sign-in, permissions, personal data and the install." },
    { slug: "uninstalling", file: "docs/uninstalling.md", name: "Uninstalling", about: "What goes, what is kept, and how to come back." },
  ] },
  { name: "The project", folder: "docs/spec", pages: [
    { slug: "roadmap", file: "docs/spec/08-roadmap.md", name: "Roadmap", about: "What comes next, and when each part counts as done." },
    { slug: "contributing", file: "CONTRIBUTING.md", name: "Contributing", about: "How to help, and what never goes in the repository." },
    { slug: "reporting", file: "SECURITY.md", name: "Reporting a problem", about: "How to tell us about a security hole, privately." },
    { slug: "spec", file: "docs/spec/README.md", name: "The specification", about: "What Harbor is, page by page." },
    { slug: "product", file: "docs/spec/01-product.md", name: "Product", about: "Who it is for and the rules every feature follows." },
    { slug: "architecture", file: "docs/spec/02-architecture.md", name: "Architecture", about: "Rust, PostgreSQL, serverless on AWS, and why." },
    { slug: "data-model", file: "docs/spec/03-data-model.md", name: "Data model", about: "The tables, and what the database itself refuses." },
    { slug: "back-office", file: "docs/spec/06-back-office.md", name: "The back office", about: "The standard every screen meets." },
  ] },
];
