# Harbor specification

Harbor is an open source system of record for clubs: gyms, sports centers, swim and racquet clubs, and anyone who runs memberships, classes, courses and a front desk.

This folder says what Harbor is and how it is built. When code and spec disagree, one of them is a bug: fix it in the same pull request.

| Page | What it settles |
| --- | --- |
| [1. Product](01-product.md) | Who it is for, what it does, the rules every feature follows |
| [2. Architecture](02-architecture.md) | Rust, PostgreSQL, serverless on AWS, and why |
| [3. Data model](03-data-model.md) | The modules, their tables and what the database itself refuses |
| [4. API and events](04-api-and-events.md) | How other software reads, changes and reacts |
| [5. Moving your data](05-moving-your-data.md) | Getting out of an old system safely, and out of Harbor too |
| [6. The back office](06-back-office.md) | What staff see, and the standard every screen meets |
| [7. Security and privacy](07-security.md) | Sign-in, permissions, personal data, reporting a problem |
| [9. Hosted clubs](09-hosted-clubs.md) | Many teams on one server, each apart: what is built and what is still a plan |
| [10. Billing](10-billing.md) | The ledger, the monthly run, payments, debts and matching |
| [11. Building on Harbor](11-developers.md) | Who may call the API, member sign-in, and the elements for a club's own site |
| [12. Side by side](12-side-by-side.md) | The design for two systems at once, and no payer charged by both |
| [13. Connected systems](13-connected.md) | Working in Harbor while the current system stays the system of record |
| [14. Connectors](14-connectors.md) | Picking the app a club uses today, what a connector reads and may never guess |
| [15. Content](15-content.md) | How everything a club sells and says is written, approved, published and brought back |
| [18. How members sign in](18-member-sign-in.md) | The ways a member proves who they are, and what their tokens are tied to |

The import file format is a contract with its own page: [Import format, version 1](../import-format-v1.md). It is generated from the code.

## Changing the spec

Open a pull request that edits the page. Say what changes for someone running Harbor and what happens to data they already have. A change to the API, an event or the import format also follows the compatibility rules on the page that covers it.
