import { existsSync } from "node:fs";
import { join } from "node:path";
import { DEMO, REPO } from "../config.mjs";
import { esc } from "../lib/html.mjs";

const PHOTOS = join(import.meta.dirname, "../photos");

/** A day of classes and its response, shortened from site/record/examples.json. */
const CALL = `curl -G "$HARBOR/v1/schedule" \\
  -H "X-Api-Key: $HARBOR_KEY" \\
  -d club_id=$CLUB \\
  -d from=2026-12-23 \\
  -d to=2026-12-23`;
const ANSWER = `{
  "time_zone": "America/New_York",
  "sessions": [
    {
      "name": "Ride 45",
      "space": "Ride Room",
      "starts_local": "2026-12-23T06:00",
      "minutes": 45,
      "capacity": 20,
      "taken": 17,
      "state": "published"
    }
  ]
}`;

/** The front page. It has one look, for every reader. Its pictures of the product are made by shots/home.mjs. */
export function home({ file, code }) {
  const at = (name) => file(join(PHOTOS, name));
  const size = ({ size: [w, h] }, by = 1) => `width="${Math.round(w / by)}" height="${Math.round(h / by)}"`;
  /** A screen of the product. `phone` names the picture a small screen gets, and `wide` says how much of the page it fills. */
  const screen = (name, alt, { phone = `${name}-phone`, wide, first = false } = {}) => {
    const one = at(`app/${name}-1x.webp`), two = at(`app/${name}-2x.webp`), path = join(PHOTOS, `app/${phone}-2x.webp`), small = existsSync(path) && file(path);
    return `<picture class="screen">${small ? `<source media="(max-width: 700px)" srcset="${small.url}" ${size(small, 2)}>` : ""}<img src="${one.url}" srcset="${one.url} ${one.size[0]}w, ${two.url} ${two.size[0]}w" sizes="${wide}" ${size(one)} alt="${esc(alt)}" ${first ? 'fetchpriority="high"' : 'loading="lazy"'} decoding="async"></picture>`;
  };
  const gym = [1200, 2400, 3840].map((w) => [at(`gym-${w}.webp`), w]);
  const go = `<p class="go"><a class="button main" href="${DEMO.live ? DEMO.url : "/docs/try-it/"}">Open the demo</a><a class="button" href="/docs/">Read the docs</a></p>`;
  const facts = (rows) => `<dl class="facts-of">${rows.map(([name, text]) => `<div><dt>${name}</dt><dd>${text}</dd></div>`).join("")}</dl>`;

  return `
<section class="opening">
<img class="photo" src="${gym[1][0].url}" srcset="${gym.map(([f, w]) => `${f.url} ${w}w`).join(", ")}" sizes="(max-width: 700px) 1200px, 100vw" ${size(gym[1][0])} alt="" fetchpriority="high" decoding="async">
<div class="wrap">
  <h1>Club management software for members, billing and classes</h1>
  <div><p class="lead">One system for every club you run. Harbor is open source and runs in your own AWS account.</p>${go}</div>
</div></section>
<div class="stage">
  <div class="wrap">${screen("week", "The calendar of one club for a week, with the time, the coach and the number of people booked for each class", { wide: "(max-width: 1408px) calc(100vw - 64px), 1344px", first: true })}</div>
</div>

<section class="part"><div class="wrap members">
  <div class="words">
    <h2>One record for every member and family</h2>
    <p>Family, membership, payments and history are on one page, across all your clubs. It shows who is covered and who pays.</p>
    <p>See how a freeze, plan change or cancellation affects the next payment before you save it.</p>
  </div>
  <div class="over">
    ${screen("member", "The page of a member with a family plan: the price, the four people it covers, the next payment and who pays it", { wide: "(max-width: 1000px) calc(100vw - 64px), 872px" })}
    ${screen("freeze", "What a freeze changes: the price while frozen, credit for the days already billed, and the next payment with its parts", { wide: "520px" })}
  </div>
  <p class="all">The member list covers every club you have access to. Search, filter and choose your columns.</p>
  ${screen("members", "The list of members of all four clubs, with the status, the plan, the club, the phone number and the day each person joined", { wide: "(max-width: 1408px) calc(100vw - 64px), 1344px" })}
</div></section>

<section class="part tint"><div class="wrap billing">
  ${screen("run", "The billing runs of a club: when the next one starts by itself, its payers, its total, the difference to last month and what needs attention", { wide: "(max-width: 1000px) calc(100vw - 64px), 820px" })}
  <div class="words">
    <h2>Automatic billing every month</h2>
    <p>Harbor bills every payer on the club's billing day and charges the stored card or bank account. Anyone who needs a decision from your staff is set aside, and billing continues for everyone else.</p>
    <p>If the total does not add up, the run does not start and nobody is charged. Harbor sends an alarm to the address given at the install and shows the reason on the billing page.</p>
  </div>
</div></section>

<section class="part"><div class="wrap">
  <div class="across">
    <h2>Scan a card to check members in</h2>
    <div><p>A scan opens the member with their photo and plan, and shows right away whether they can check in. If not, it shows why and how to fix it.</p>
    <p>Staff can sell and collect payments on the same page. They see that member's account, never the club's totals.</p></div>
  </div>
  ${screen("desk", "The front desk after a scan: a member who may not come in, the reason and what settles it, the buttons for this member, and who came in today", { wide: "(max-width: 1408px) calc(100vw - 64px), 1344px" })}
</div></section>

<section class="part"><div class="wrap">
  <div class="across">
    <h2>Every class, coach and room in one calendar</h2>
    <p>See bookings, waitlists and classes without a coach, by day or by week. When a coach is away, Harbor shows who is available and qualified to take the class.</p>
  </div>
  ${screen("day", "The classes of a day, and beside them one class with its coach, its room and the people booked, each with a button to check them in", { phone: "day-list-phone", wide: "(max-width: 1408px) calc(100vw - 64px), 1344px" })}
</div></section>

<section class="part tint"><div class="wrap moving">
  <div class="words">
    <h2>Move from your current system, one club at a time</h2>
    <p>Harbor loads the files your current system exports. That system stays in charge until the day you switch.</p>
    ${facts([
      ["Every row is accounted for", "Every row is loaded, or rejected with a reason. Totals are compared for each club."],
      ["Billing is compared first", "Harbor calculates months you have already billed and lists every difference. Nobody is charged."],
      ["Only one system charges", "After the switch, Harbor charges nobody until you confirm that billing in the old system has stopped."],
    ])}
    <p class="more"><a href="/docs/moving/">How a move works</a></p>
  </div>
  ${screen("steps", "The steps of a move, from collecting the files to closing it, each with who does it, its dates and its status", { wide: "(max-width: 1000px) calc(100vw - 64px), 808px" })}
</div></section>

<section class="part"><div class="wrap own">
  <div class="words">
    <h2>Run it in your own AWS account</h2>
    <p>Harbor is free under the Apache 2.0 license. You pay AWS for the servers it uses.</p>
    <p class="more"><a href="/install/">Install Harbor</a><a href="/docs/costs/">What it costs to run</a></p>
  </div>
  ${facts([
    ["Your data", "Members, bills and files stay in your account. You can export members, memberships, balances and bookings as plain files at any time."],
    ["Access", "Each role sees only its own work, at the clubs you choose."],
    ["Audit log", "Every change is recorded with who made it and when. Nobody can edit or delete an entry, not even an administrator."],
    ["Backups and updates", "Backups are automatic. An update takes one click."],
  ])}
</div></section>

<section class="part line"><div class="wrap">
  <div class="across">
    <h2>Connect your website and your other systems</h2>
    <div><p>Show the schedule on your own website, look up members and book classes from your own software. Each key can only do what you allow, at the clubs you choose, and its changes are recorded in the audit log.</p>
    <p class="more"><a href="/docs/api/">API reference</a><a href="${REPO}">Source code on GitHub</a></p></div>
  </div>
  <div class="calls">${code(CALL, 'sh title="List a day\'s classes"')}${code(ANSWER, 'json title="Response"')}</div>
</div></section>

<section class="part tint last"><div class="wrap across">
  <h2>Try Harbor with a sample club</h2>
  <div><p>The demo is the complete product with sample data for a company with four clubs. You don't need an account, and nobody else sees your changes.</p>${go}</div>
</div></section>`;
}
