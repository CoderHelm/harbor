import { DEMO, REPO } from "../config.mjs";
import { SECTIONS } from "../lib/pages.mjs";
import { billing, desk, freeze, junia, match, members, proof, schedule } from "./product.mjs";

const CLONE = "git clone https://github.com/CoderHelm/harbor && cd harbor\n./dev";
const CALL = `curl -H "X-Api-Key: $HARBOR_KEY" \\\n  "https://harbor.example.com/v1/people?search=okafor"`;

export function home({ photo, code, status }) {
  const first = DEMO.live ? `<a class="pill white" href="${DEMO.url}">Look around the demo</a>` : `<a class="pill white" href="/docs/try-it/">Try it on your machine</a>`;
  const guide = SECTIONS.find((s) => s.name === "Moving to Harbor").pages[0].path;
  const at = (time, title, text, link = "") => `<div class="at"><p class="time">${time}</p><div><h3>${title}</h3><p>${text}</p>${link}</div></div>`;
  return `
<section class="hero">
  ${photo("swimmer", "A swimmer glides through a dark pool, early in the morning", { first: true })}
  <div class="wrap"><h1>Club software that belongs to your club.</h1>
  <p>Members, families, memberships and classes in one place. Open source, and it runs in your own AWS account.</p>
  <p class="go">${first}<a class="pill clear" href="/docs/">Read the docs</a></p></div>
</section>

<section class="stands"><div class="wrap">${status.short}<p><a href="#today">What works today</a></p></div></section>

<section class="day"><div class="wrap">
  <h2>One day at a club</h2>
  <p class="lead">Tidewater is an invented group of three clubs. This is a Tuesday there with Harbor.</p>
  ${at("06:10", "The owner checks who owes", "Everyone at every club is on one list. One press leaves only the people who owe.")}
  ${members}
</div></section>

<section class="wide-photo">${photo("class", "A yoga class in a hall with wooden walls, everybody bent over a mat")}</section>

<section class="day"><div class="wrap">
  ${at("09:30", "A class needs a coach", "The class starts soon and ten people are booked. Find cover from the same line.")}
  ${schedule}
  ${at("12:15", "A member will be away for a month", "Set the days of the freeze, and read the next payment before you save it.")}
  ${freeze}
  ${at("15:40", "A grandparent comes for Junia", "Junia’s page says who may pick up, who pays, and what the staff should know.")}
  ${junia}
</div></section>

<section class="day split"><div class="wrap">
  ${photo("climb", "A climber hangs from a blue hold high on an indoor climbing wall", { half: true })}
  <div>${at("18:25", "The evening rush", "Type a few letters of a name. The answer can be read from across the desk.")}${desk}</div>
</div></section>

<section class="wide-photo with-text">${photo("lockers", "Numbered steel lockers and an empty bench")}
  <div class="wrap"><p class="time">22:40</p><h2>The database goes to sleep</h2>
  <p>The last person has left. Half an hour later AWS stops charging for the database’s capacity, until somebody opens Harbor again. <a href="/docs/costs/">What Harbor costs to run</a></p></div>
</section>

<section class="moving" id="moving"><div class="wrap">
  <h2>Moving to Harbor</h2>
  <p class="lead">Keep your old system open until you are sure. You can rehearse the whole move first.</p>
  <ol>
    <li><div><h3>Bring your files</h3><p>Send the spreadsheets your old system exports, as they are. Harbor works out the columns and asks about the rest.</p></div>${match}</li>
    <li><div><h3>Prove it</h3><p>Every row is loaded or refused with a reason. The money is added up twice, from your files and from Harbor, club by club.</p></div>${proof}</li>
    <li><div><h3>Switch one club at a time</h3><p>Start with the smallest. The others stay where they are and send fresh files until their own day.</p></div><p class="stage"><strong>Being built.</strong> Loading fresh files again and again works today. The switch itself, club by club, is next.</p></li>
    <li><div><h3>Go back if you must</h3><p>Harbor writes everything out in the files it reads, with what changed since the switch.</p></div><p class="stage"><strong>Works today:</strong> taking everything out, whenever you like. <strong>Being built:</strong> a screen that takes one club back.</p></li>
  </ol>
  <p class="go"><a class="pill white" href="${guide}">Read the guide</a><a class="pill clear" href="/docs/how-a-move-goes/">Plan the move</a></p>
</div></section>

<section class="day"><div class="wrap">
  <h2>The first of the month</h2>
  <p class="lead">See what the run will charge and why it changed, before it charges anybody.</p>
  ${billing}
</div></section>

<section class="promises"><div class="wrap">
  <h2>Yours, all of it</h2>
  <dl>
    <div><dt>Your account</dt><dd>One stack in your own AWS account. The program and the database have no way out to the internet. <a href="/docs/security/">Security and privacy</a></dd></div>
    <div><dt>Your members</dt><dd>One button writes out everybody and everything as plain files. <a href="/docs/taking-data-out/">Taking your data out</a></dd></div>
    <div><dt>Your money</dt><dd>PostgreSQL itself refuses to change or delete a ledger line, or to save one that does not balance. <a href="/docs/data-model/">The data model</a></dd></div>
    <div><dt>Your code</dt><dd>Apache 2.0. Read it, change it, run it, build on it. <a href="${REPO}">Harbor on GitHub</a></dd></div>
  </dl>
</div></section>

<section class="build"><div class="wrap">
  <div><h2>Build your own on top</h2><p>The screens are built on an API that you can use too. Every route is <a href="/docs/api/">described</a>, with keys that can do only what you allow.</p><p><strong>Being built:</strong> a JavaScript client, and React elements for joining, booking and paying on your own website.</p></div>
  ${code(CALL, "sh")}
</div></section>

<section class="today" id="today"><div class="wrap">
  <h2>What works today</h2>
  <div class="two"><div><h3>Works</h3>${status.works}</div><div><h3>Being built, or still to come</h3>${status.missing}</div></div>
  <p><a href="/docs/roadmap/">The roadmap</a></p>
</div></section>

<section class="build start" id="start"><div class="wrap">
  <div><h2>Try it</h2><p>With Docker, Rust and Node.js, this starts Harbor on your machine with Tidewater in it.</p><p><a href="/docs/try-it/">Try it on your machine</a></p></div>
  ${code(CLONE, "sh")}
  <div class="aws"><h3>On AWS</h3>${status.install}<p><a href="/docs/install/">Install on AWS</a></p></div>
</div></section>`;
}
