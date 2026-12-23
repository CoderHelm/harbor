import { DEMO, REPO } from "../config.mjs";
import { SECTIONS } from "../lib/pages.mjs";
import { billing, charges, desk, freeze, members, phone, proof, schedule, twice, website, who } from "./product.mjs";

const CLONE = "git clone https://github.com/CoderHelm/harbor && cd harbor\n./dev";
const colors = `theme={{ main: "#0d5147", round: 6 }}`;
const WEB = `<HarborProvider\n  harbor={harbor}\n  ${colors}>\n  <Plans />\n</HarborProvider>`;
const APP = `<HarborProvider\n  harbor={harbor}\n  ${colors}>\n  <Schedule />\n</HarborProvider>`;

export function home({ photo, code }) {
  const demo = (kind, words) => (DEMO.live ? `<a class="pill ${kind}" href="${DEMO.url}">${words}</a>` : `<a class="pill ${kind}" href="/docs/try-it/">Try it on your machine</a>`);
  const guide = SECTIONS.find((s) => s.name === "Moving to Harbor").pages[0].path;
  const at = (time, title, text) => `<div class="at"><p class="time">${time}</p><div><h3>${title}</h3><p>${text}</p></div></div>`;
  return `
<section class="hero">
  ${photo("swimmer", "A swimmer lifts an arm out of dark, still water", { first: true })}
  <div class="wrap"><h1>Club software that belongs to your club</h1>
  <p>Members, families, memberships and classes in one place. Open source, hosted by us or run by you.</p>
  <p class="go">${demo("white", "Look around the demo")}<a class="pill clear" href="/docs/">Read the docs</a></p></div>
</section>

<section class="part ways"><div class="wrap">
  <h2>Our servers or yours</h2>
  <div class="halves">
    <div><h3>We run it</h3><p>You will get an address, a database and a sign-in that belong to your club alone. We will look after updates and backups.</p><p class="go"><a class="pill black" href="/docs/start/your-account-or-ours/">Let us host it</a></p></div>
    <div><h3>You run it</h3><p>Free and complete, in your own AWS account, from one template. It is the same program, with nothing left out.</p><p class="go"><a class="pill black" href="/docs/install/">Host it yourself</a></p></div>
  </div>
  <p class="more"><a href="/docs/start/what-harbor-does/">What Harbor does</a>, what it costs and what you need to try it.</p>
</div></section>

<section class="part"><div class="wrap">
  <h2>One day at a club</h2>
  <p class="lead">Tidewater is an invented company with four clubs. This is a Tuesday there with Harbor.</p>
  ${at("6:10 AM", "The owner checks who owes", "Everyone at every club is on one list. One press shows who owes.")}
  ${members}
  ${at("9:30 AM", "A class needs a coach", "It starts at 10:15 AM and eight people are booked. Find cover from the same line.")}
  ${schedule}
  ${at("12:15 PM", "A member will be away for a month", "Set the days of the freeze, and read the next payment before you save it.")}
  ${freeze}
</div></section>

<section class="part evening"><div class="wrap">
  ${photo("weights", "Two hands lift a dumbbell from a rack in a dark room", { half: true })}
  <div>${at("6:25 PM", "The evening rush", "Scan a card, or type a few letters of a name. The answer can be read from across the desk.")}${desk}</div>
</div></section>

<section class="night">${photo("lockers", "Numbered steel lockers and an empty bench")}
  <div class="wrap"><p class="time">10:40 PM</p><h2>Tomorrow is ready</h2>
  <p>The last person has left. Every class tomorrow has its coach, and whoever still owes is on one list for the morning.</p></div>
</section>

<section class="part leap" id="moving"><div class="wrap">
  <h2>Move without stopping your club</h2>
  <p class="lead">Harbor stands in front of the system your club has now. Staff and members use Harbor from the first day, while your current system still gives the answers.</p>
  ${twice}
  <p class="same">The person at the door sees no difference.</p>
  <dl class="rows">
    <div><dt>What goes through</dt><dd>A scan at the door, a booking, a freeze, a cancelled membership. Harbor passes each one on and comes back with the answer.</dd></div>
    <div><dt>Compared first</dt><dd>For each booking Harbor also works out what it would have said itself. You see every difference before you switch.</dd></div>
    <div><dt>One club at a time</dt><dd>The switch is one setting for each club. Until Harbor has billed or taken money there, going back is one press.</dd></div>
  </dl>
  <p class="go"><a class="pill white" href="${guide}">Read the moving guide</a></p>
</div></section>

<section class="part"><div class="wrap beside">
  <div><h2>Your data comes along</h2><p>Send the spreadsheets your current system exports, as they are. Every row is loaded, or refused with a reason.</p><p>Then the money is added up twice, from your files and from Harbor, club by club.</p><p><a href="/docs/how-a-move-goes/">How a move goes</a></p></div>
  ${proof}
</div></section>

<section class="part"><div class="wrap beside">
  <div><h2>Never charged twice</h2><p>While two systems run, one of them charges each member. Never both.</p><p>If nobody can say for certain how a payment ended, it is not tried again. It waits until a person has looked.</p></div>
  ${charges}
</div></section>

<section class="part"><div class="wrap">
  <h2>The first of the month</h2>
  <p class="lead">See what the run will charge and why it changed, before it charges anybody.</p>
  ${billing}
</div></section>

<section class="part"><div class="wrap beside">
  <div><h2>Who cancelled this membership?</h2><p class="answer">Lena Marsh, on Tuesday at 9:41&nbsp;AM, because Jon is moving away.</p><p>Ask the same about a price or a role.</p><p><a href="/docs/using/who-did-it/">Who did it?</a></p></div>
  ${who}
</div></section>

<section class="part"><div class="wrap">
  <h2>In your own website and app</h2>
  <p class="lead">Put joining and booking into your own pages. The elements are made for React and React Native, and they take your colors, your font and your words.</p>
  <div class="build">
    <figure>${website}<figcaption>Joining, on a club’s own website</figcaption></figure>
    <figure>${phone}<figcaption>Booking, in its own app</figcaption></figure>
    ${code(WEB, 'tsx title="React"')}
    ${code(APP, 'tsx title="React Native"')}
  </div>
  <p class="after">Or draw everything yourself on the <a href="/docs/api/">API</a>. Harbor’s own screens use the same one.</p>
</div></section>

<section class="part"><div class="wrap">
  <h2>Yours, all of it</h2>
  <dl class="rows">
    <div><dt>Your members</dt><dd>One button writes your members, families, memberships and balances out as plain files. <a href="/docs/taking-data-out/">Taking your data out</a></dd></div>
    <div><dt>Your money</dt><dd>PostgreSQL itself refuses to change or delete a ledger line, or to save one that does not balance. <a href="/docs/data-model/">The data model</a></dd></div>
    <div><dt>Your code</dt><dd>Apache 2.0. Read it, change it, run it, build on it. <a href="${REPO}">Harbor on GitHub</a></dd></div>
  </dl>
</div></section>

<section class="part" id="start"><div class="wrap beside">
  <div><h2>Try it</h2><p>Harbor is new. Parts of this page are still being finished, and it is not ready to run a club yet.</p><p>Look around the demo, or start it on your own machine with Docker, Rust and Node.js.</p><p class="go">${demo("black", "Look around the demo")}<a class="pill" href="/docs/try-it/">On your machine</a></p></div>
  ${code(CLONE, "sh")}
</div></section>`;
}
