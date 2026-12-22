/**
 * Harbor's own screens, drawn as text that can be read and not as pictures.
 * The words in them are the product speaking, so they never say he, she, his or her about anybody.
 */
import { mark } from "./shell.mjs";

const AREAS = ["Today", "Schedule", "Members", "Billing", "Plans"];
/** The pages of an area, as the second bar shows them. */
const PAGES = {
  Schedule: ["Classes", "Weekly plan", "Programs", "Courts and pools", "Coaches"], Members: ["Everyone", "Coming changes", "Companies"],
  Billing: ["Runs", "Owed", "Invoices", "Payments", "Matching"], Settings: ["Users", "Roles", "Sign-in", "API keys", "Move data", "Activity"],
};
/** One screen: the black bar with the areas, the bar with the pages of one, the page, and a line under it. */
const screen = (area, page, says, body) => `<figure class="screen"><div class="glass">
<div class="ui-bar" aria-hidden="true"><b>${mark}Harbor</b>${AREAS.map((a) => `<span${a === area ? ' class="on"' : ""}>${a}</span>`).join("")}<span class="far">Search</span><span${area === "Settings" ? ' class="on"' : ""}>Settings</span><i>GL</i></div>
<div class="ui-pages" aria-hidden="true"><b>${area}</b>${PAGES[area].map((a) => `<span${a === page ? ' class="on"' : ""}>${a}</span>`).join("")}</div>
<div class="ui">${body}</div></div>
<figcaption>${says}</figcaption></figure>`;
const top = (title, sub, buttons = "") => `<div class="ui-top"><div><p class="ui-title">${title}</p><p class="ui-sub">${sub}</p></div>${buttons ? `<p class="ui-go">${buttons}</p>` : ""}</div>`;
const pill = (text, kind = "") => `<span class="pill ${kind}">${text}</span>`;
const bad = (text) => `<strong class="bad">${text}</strong>`;
/** Rows of cells. A cell is text, or a text and the quieter line under it. The last cell stands on the right. */
const cell = (c) => (Array.isArray(c) ? `<b>${c[0]}</b>${c[1] ? `<small>${c[1]}</small>` : ""}` : c);
const list = (label, heads, rows, cls = "") => `<div class="ui-list ${cls}"><table aria-label="${label}"><thead><tr>${heads.map((h) => (h ? `<th>${h}</th>` : "<td></td>")).join("")}</tr></thead><tbody>${rows.map((r) => `<tr>${r.map((c) => `<td>${cell(c)}</td>`).join("")}</tr>`).join("")}</tbody></table></div>`;
const facts = (pairs) => `<dl class="ui-facts">${pairs.map(([k, v, small]) => `<div><dt>${k}</dt><dd>${v}${small ? `<small>${small}</small>` : ""}</dd></div>`).join("")}</dl>`;

const owes = (sum) => bad(`Owes ${sum}`);

export const members = screen("Members", "Everyone", "One list for all clubs. Find anybody by name, email, phone or card number.", top("Members", "1,205 people in 4 clubs.", pill("Sell a membership") + pill("Add a member", "black"))
  + `<p class="ui-views"><span>All 1,205</span><b>Owing 21</b><span>Frozen 80</span><span>Leaving soon 11</span></p>`
  + list("Members who owe", ["Name", "Plan", "Club", "Account"], [
    [["Hugo Ito", "hugo.ito@example.com"], "Off Peak", "Tidewater Harbour", owes("$79.00")],
    [["Bartholomew Lindqvist", "b.lindqvist@example.com"], "All Clubs", "Tidewater Harbour", owes("$189.00")],
    [["Petra Moss", "petra.moss@example.com"], "One Club", "Tidewater Lakeside", owes("$129.00")],
    [["Omar Seaborne", "omar.seaborne@example.com"], "Family", "Tidewater North Shore", owes("$24.50")],
  ], "first"));

export const schedule = screen("Schedule", "Classes", "Coaches, rooms and places, for one club or all of them.", top("Tuesday, December 22", "14 classes, 163 people booked at Tidewater Harbour.", pill("Publish") + pill("Add a class", "black"))
  + `<p class="ui-days" aria-hidden="true">${["Monday 21", "Tuesday 22", "Wednesday 23", "Thursday 24", "Friday 25", "Saturday 26", "Sunday 27"].map((d) => { const [a, b] = d.split(" "); return `<span${b === "22" ? ' class="on"' : ""}><em>${a.slice(0, 3)}<i>${a.slice(3)}</i></em><b>${b}</b></span>`; }).join("")}</p>`
  + list("Classes on Tuesday", ["Time", "Class", "Coach", "Room", "Booked", ""], [
    [["9:30 AM", "45 min"], ["Aqua Fit", "Swimming"], "Rafael Moss", "Small Pool", "12 of 24", pill("View")],
    [["10:15 AM", "50 min"], ["Slow Yoga", "Yoga"], bad("Needs cover"), "Studio 1", "8 of 22", pill("Find cover")],
    [["5:15 PM", "45 min"], ["Swimmers", "Swimming"], "Rafael Moss", "Small Pool", "7 of 8", pill("View")],
    [["6:30 PM", "45 min"], ["Row 45", "Rowing"], "Maya Lindqvist", "Rowing Loft", "12 of 12<small>3 waiting</small>", pill("View")],
  ], "times"));

export const freeze = screen("Members", "Everyone", "Every change is shown like this first, and can be undone before its day.", top("Freeze", "Off Peak, $79.00 a month")
  + `<div class="ui-half"><div><p class="ui-head">The freeze</p>${facts([["First day", "Jan 1, 2027"], ["Last day", "Jan 31, 2027"], ["Reason", "Working abroad for a month"]])}</div>`
  + `<div><p class="ui-head">What changes</p>${facts([["Jan 1, 2027", "Frozen, $15.00 a month"], ["Feb 1, 2027", "$79.00 a month"], ["Next payment", "$15.00 on Jan 1, 2027", "It was $79.00 on Jan 1, 2027."]])}</div></div>`
  + `<p class="ui-go ui-end">${pill("Cancel")}${pill("Freeze until Jan 31, 2027", "black")}</p>`);

/** What the desk shows when a card is scanned. `under` is what stands below the answer. */
const person = (under) => `<div class="ui-who"><span class="face big" aria-hidden="true">TO</span><div><p class="ui-name">Theo Okafor</p><p class="ui-sub">One Club</p><p class="ui-answer good">Come in</p>${under}</div></div>`;
export const desk = `<figure class="screen"><div class="glass"><div class="ui-top-bar" aria-hidden="true"><b>${mark}Harbor</b><span>Tidewater Harbour</span><time>6:25 PM</time></div>
<div class="ui ui-desk"><p class="ui-find">theo</p>${person("<p>Booked for Row 45 at 6:30 PM, Rowing Loft.</p>")}<p class="ui-go">${pill("Check in", "black")}${pill("Sell")}</p></div></div>
<figcaption>Three answers, always as words: Come in, Ask first, Please wait.</figcaption></figure>`;

/** The same scan before and after a club switches. Only who was asked is different. */
const scan = (when, head, asked) => `<figure class="scan"><figcaption><strong>${when}</strong><span>${head}</span></figcaption><div class="glass"><div class="ui">${person("")}${facts([["Card scanned", "6:25 PM"], ["Decided by", `<b>${asked}</b>`]])}</div></div></figure>`;
export const twice = `<div class="twice">${scan("Today", "Harbor asks your current system.", "Your current system")}${scan("After the switch", "Harbor decides.", "Harbor")}</div>`;

const panel = (says, body) => `<figure class="screen"><div class="glass"><div class="ui">${body}</div></div><figcaption>${says}</figcaption></figure>`;
export const proof = panel("Balances are compared the same way.", top("Every row is accounted for and all money agrees", "Four clubs, 1,205 people.") + list("Money, in your files and in Harbor", ["Membership prices", "Your files", "Harbor"], [
  [["Tidewater Foundry", ""], "$24,310.00", "$24,310.00"], [["Tidewater Harbour", ""], "$43,995.00", "$43,995.00"], [["Tidewater Lakeside", ""], "$19,768.00", "$19,768.00"], [["Tidewater North Shore", ""], "$30,439.00", "$30,439.00"],
], "money"));

export const charges = panel("Whoever waits is on the list with the days and the amount.", top("Who charges whom", "Tidewater Lakeside, January 2027") + list("Members and who charges them", ["Member", "Charged by", "January"], [
  [["Amara Okafor", ""], "Your current system", "$145.00"], [["Mira Solberg", ""], "Harbor", "$189.00"], [["Jon Bell", ""], `${bad("Nobody yet")}<small>The last payment has no certain end</small>`, "$129.00"],
], "short"));

const sum = (title, lines) => `<div><p class="ui-head">${title}</p><dl class="ui-sum">${lines.map(([k, v], n) => `<div${n === lines.length - 1 ? ' class="sum"' : ""}><dt>${k}</dt><dd>${v}</dd></div>`).join("")}</dl></div>`;
export const billing = screen("Billing", "Runs", "Nothing is charged until somebody starts it.", top("$47,889.74", "January 2027 at Tidewater Harbour. Nobody has been billed yet.", pill("More") + pill("Start billing", "blue"))
  + `<div class="ui-half">${sum("Why it changed", [["Last month before tax", "$41,180.00"], ["31 memberships started", "+$4,126.00"], ["14 memberships ended", "-$1,806.00"], ["9 back from a freeze", "+$1,161.00"], ["22 prices changed", "+$612.50"], ["3 corrected for days billed before", "-$94.50"], ["Tax", "+$2,710.74"], ["This month", "$47,889.74"]])}${sum("How it is paid", [["Card, 402 payers", "$42,315.20"], ["Bank account, 31 payers", "$3,488.54"], ["Sent an invoice, 6 payers", "$1,247.00"], ["No way to pay, 7 payers", "$839.00"], ["Total", "$47,889.74"]])}</div>`);

export const who = panel("Every change has its line, with who made it.", top("Jon Bell", "What was done") + list("What was done", ["When", "What", "By"], [
  ["Dec 22, 9:41 AM", ["Cancelled the One Club membership of Jon Bell", "Ends Jan 31, 2027. Reason: Moving away"], "Lena Marsh"],
  ["Nov 3, 5:12 PM", ["Froze the One Club membership of Jon Bell", "From Nov 10, 2026. Reason: Knee surgery"], "Lena Marsh"],
  ["Mar 9, 8:30 AM", ["Sold a One Club membership to Jon Bell", "Starts Mar 9, 2026. $129.00 a month"], "Rafael Moss"],
], "log"));

/** A club's own website and app, in its own colors, with Harbor's elements in them. They look the same by day and by night, as the club made them. */
const button = (text, main = false) => `<span class="own-button${main ? " main" : ""}">${text}</span>`;
const plan = (name, says, price, last) => `<li><div><b>${name}</b><small>${says}</small></div><div><b>${price}</b><small>a month</small></div>${last}</li>`;
export const website = `<div class="own"><div class="own-bar" aria-hidden="true"><b>Tidewater</b><span>Classes</span><span class="on">Memberships</span><span>Your account</span></div>
<div class="own-page"><p class="own-title">Memberships</p><ul class="own-plans">
${plan("All Clubs", "Every club, every day, with pool and courts.", "$189.00", button("Join"))}
<li class="open"><div><b>One Club</b><small>Your home club, every day.</small></div><div><b>$129.00</b><small>a month</small></div>
<dl><div><dt>First day</dt><dd>Jan 4, 2027</dd></div><div><dt>Due now</dt><dd>$129.00</dd></div><div><dt>To leave</dt><dd>30 days notice</dd></div></dl>${button("Join and pay $129.00", true)}</li>
${plan("Off Peak", "Weekdays between ten and four.", "$79.00", button("Join"))}</ul></div></div>`;
const lesson = (time, name, room, last) => `<li><b>${time}</b><div><b>${name}</b><small>${room}</small></div>${last}</li>`;
export const phone = `<div class="own phone"><div class="own-bar" aria-hidden="true"><b>Tidewater</b></div>
<div class="own-page"><p class="own-title">Tuesday, Dec 29</p><p class="own-days" aria-hidden="true">${["Tue 29", "Wed 30", "Thu 31", "Fri 1"].map((d, n) => { const [a, b] = d.split(" "); return `<span${n ? "" : ' class="on"'}>${a}<b>${b}</b></span>`; }).join("")}</p><ul class="own-classes">
${lesson("7:15 AM", "Morning Flow", "Studio 1, 7 of 22 left", button("Book"))}
${lesson("5:15 PM", "Swimmers", "Small Pool, 1 of 8 left", button("Book"))}
${lesson("6:30 PM", "Row 45", "Booked: Noor", button("Cancel"))}
${lesson("7:30 PM", "Slow Yoga", "Studio 1, 14 of 22 left", button("Book"))}</ul></div></div>`;
