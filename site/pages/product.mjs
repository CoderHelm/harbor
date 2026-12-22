/**
 * Harbor's own screens, drawn as text that can be read and not as pictures.
 * The words in them are the product speaking, so they never say he, she, his or her about anybody.
 */
import { mark } from "./shell.mjs";

/** What works today is drawn as it is in Harbor now, with the areas it has now. */
const NOW = ["Today", "Schedule", "Members", "Plans"], NEXT = ["Today", "Schedule", "Members", "Billing", "Plans"];
/** One screen: the black bar, the name of the area, the page, and a line under it that says whether it exists. */
const screen = (area, says, body, { building = true, cls = "" } = {}) => `<figure class="screen ${cls}"><div class="glass">
<div class="ui-bar" aria-hidden="true"><b>${mark}Harbor</b>${(building ? NEXT : NOW).map((a) => `<span${a === area ? ' class="on"' : ""}>${a}</span>`).join("")}<span class="far">Settings</span><i>MM</i></div>
<div class="ui">${body}</div></div>
<figcaption>${building ? "<strong>Being built.</strong>" : "<strong>Works today.</strong>"} ${says}</figcaption></figure>`;
const top = (title, sub, buttons = "") => `<div class="ui-top"><div><p class="ui-title">${title}</p><p class="ui-sub">${sub}</p></div>${buttons ? `<p class="ui-go">${buttons}</p>` : ""}</div>`;
const pill = (text, kind = "") => `<span class="pill ${kind}">${text}</span>`;
const bad = (text) => `<strong class="bad">${text}</strong>`;
/** Rows of cells. A cell is text, or a text and the quieter line under it. The last cell stands on the right. */
const cell = (c) => (Array.isArray(c) ? `<b>${c[0]}</b>${c[1] ? `<small>${c[1]}</small>` : ""}` : c);
const list = (label, heads, rows, cls = "") => `<div class="ui-list ${cls}"><table aria-label="${label}"><thead><tr>${heads.map((h) => (h ? `<th>${h}</th>` : "<td></td>")).join("")}</tr></thead><tbody>${rows.map((r) => `<tr>${r.map((c) => `<td>${cell(c)}</td>`).join("")}</tr>`).join("")}</tbody></table></div>`;
const facts = (pairs) => `<dl class="ui-facts">${pairs.map(([k, v, small]) => `<div><dt>${k}</dt><dd>${v}${small ? `<small>${small}</small>` : ""}</dd></div>`).join("")}</dl>`;

export const members = screen("Members", "Find anybody by name, email, phone or card number.", top("Members", "818 people in 3 clubs.", pill("Sell a membership") + pill("Add a member", "black"))
  + `<p class="ui-views"><b>All 818</b><span>Owing 25</span><span>Frozen 26</span></p>`
  + list("Members", ["Name", "Plan", "Club", "Account"], [
    [["Bartholomew Lindqvist", "b.lindqvist@example.com"], "All Clubs", "Tidewater Harbour", "Nothing due"],
    [["Hugo Ito", "hugo.ito@example.com"], "Off Peak", "Tidewater Harbour", bad("Owes $79.00")],
    [["Jon Bell", "jon.bell@example.com"], "One Club<small>Frozen</small>", "Tidewater Lakeside", "Nothing due"],
    [["Junia Okafor", "9 years old"], "Junior Swim Team", "Tidewater North Shore", "Nothing due"],
    [["Mira Solberg", "mira@example.com"], "All Clubs", "Tidewater Harbour", "Nothing due"],
  ], "first"), { building: false });

export const junia = screen("Members", "Everything about one person on one page.", `<div class="ui-top"><div class="ui-who"><span class="face" aria-hidden="true">JO</span><div><p class="ui-title">Junia Okafor</p><p class="ui-sub">Junior Swim Team member since November 2025</p></div></div><p class="ui-go">${pill("More")}${pill("Edit details", "black")}</p></div>
<div class="ui-two"><div><p class="ui-head">Membership</p>${facts([["Plan", "Junior Swim Team, $145.00 a month"], ["Status", "Active since Nov 15, 2025"], ["Covers", "Junia Okafor"], ["Next payment", "$145.00 on Jan 1, 2027"], ["Paid by", "<u>Amara Okafor</u>"], ["Club", "Tidewater North Shore"]])}</div>
<div class="ui-aside"><p><b>Household</b></p><p><u>Amara Okafor</u><br><u>Emeka Okafor</u><br><u>Theo Okafor</u>, 13<small>Amara can book, pay, pick up, and sign for Junia</small><small>Emeka can book and pick up for Junia</small></p>
<p><b>Notes</b></p><p>Allergic to latex. Swim caps are in the drawer under the desk.<small>Front desk, Sep 17, 2026</small></p></div></div>`, { building: false });

export const schedule = screen("Schedule", "Members cannot book for themselves yet.", top("Tuesday, December 22", "9 classes, 128 people booked.", pill("Add a class", "black"))
  + `<p class="ui-days" aria-hidden="true">${["Mon 21", "Tue 22", "Wed 23", "Thu 24", "Fri 25", "Sat 26", "Sun 27"].map((d) => { const [a, b] = d.split(" "); return `<span${b === "22" ? ' class="on"' : ""}>${a}<b>${b}</b></span>`; }).join("")}</p>`
  + list("Classes on Tuesday", ["Time", "Class", "Coach", "Room", "Booked", ""], [
    [["7:00 AM", "60 min"], ["Morning Flow", "Yoga"], "Ines", "Studio 1", "14 of 16", pill("View")],
    [["10:00 AM", "50 min"], ["Mat Pilates", "Pilates"], bad("Needs cover"), "Studio 2", "10 of 14", pill("Find cover")],
    [["5:15 PM", "45 min"], ["Swimmers", "Swimming"], "Rafael", "Small Pool", "7 of 8", pill("View")],
    [["6:30 PM", "45 min"], ["Row 45", "Rowing"], "Maya", "Rowing Loft", "12 of 12<small>3 waiting</small>", pill("View")],
  ], "times"), { building: false });

export const freeze = screen("Members", "Every change is shown like this first, and can be undone before its day.", top("Freeze", "Off Peak, $71.00 a month")
  + facts([["First day", "Jan 1, 2027"], ["Last day", "Jan 31, 2027"], ["Reason", "Working abroad for a month"]])
  + `<p class="ui-head">What changes</p>` + facts([["Jan 1, 2027", "Frozen, $15.00 a month"], ["Feb 1, 2027", "$71.00 a month"], ["Next payment", "$15.00 on Jan 1, 2027", "It was $71.00 on Jan 1, 2027."]])
  + `<p class="ui-go ui-end">${pill("Cancel")}${pill("Freeze until Jan 31, 2027", "black")}</p>`, { building: false });

export const desk = `<figure class="screen desk-screen"><div class="glass"><div class="ui ui-desk"><p class="ui-find">theo</p><div class="ui-who"><span class="face big" aria-hidden="true">TO</span><div><p class="ui-name">Theo Okafor</p><p class="ui-answer good">Come in</p><p class="ui-sub">One Club. Booked for Row 45 at 18:30, Studio 2.</p></div></div><p class="ui-go">${pill("Check in", "black")}${pill("Somebody else")}</p></div></div>
<figcaption><strong>Being built.</strong> The front desk gives one of three answers, as words: Come in, Ask first, Please wait.</figcaption></figure>`;

export const billing = screen("Billing", "Read the run before it happens. Nothing is charged until somebody approves it.", top("$77,515.00", "January run. 439 people will be charged on Jan 1", pill("Approve the run", "blue"))
  + `<p class="ui-head">Why it changed</p>` + `<dl class="ui-sum">${[["December", "$74,180.00"], ["31 joined", "$4,126.00"], ["14 left", "-$1,806.00"], ["9 back from a freeze", "$1,161.00"], ["New price for Off Peak", "$612.50"], ["Fewer one time charges", "-$758.50"], ["January", "$77,515.00"]].map(([k, v], n, all) => `<div${n === 0 || n === all.length - 1 ? ' class="sum"' : ""}><dt>${k}</dt><dd>${v}</dd></div>`).join("")}</dl>`
  + `<p class="ui-head">Look at first</p>` + list("People to look at", ["Who", "Why", ""], [[["12 people", ""], "No way to pay on file", pill("Send a link")], [["Hugo Ito", ""], "Refused twice in December", pill("Open")]], "short"));

const pick = (text) => `<span class="ui-pick">${text}</span>`;
export const match = `<figure class="screen"><div class="glass"><div class="ui">${top("Agreements.csv", "602 rows.")}${list("Columns of a file", ["In your file", "In Harbor"], [
  [["Agreement No", "A70000, A70007, A70014"], pick("Membership number")], [["Member No", "10403, 10406, 10409"], pick("Person")], [["Payer No", "10400, 10406, 10409"], pick("Who pays")], [["Begin Date", "11/15/2025, 6/7/2026"], pick("Start date")],
], "match")}<p class="ui-head">What the files do not say</p>${list("Words to settle", ["In your file", "In Harbor"], [[["Status “Winter pause”", "12 rows"], pick("Means frozen")]], "match")}</div></div><figcaption><strong>Works today.</strong> Harbor guesses, and you correct it.</figcaption></figure>`;

export const proof = `<figure class="screen"><div class="glass"><div class="ui">${top("Every row is accounted for and all money agrees", "6 rows were refused. They are listed below.")}${list("Money, in your files and in Harbor", ["Membership prices", "Your files", "Harbor"], [
  [["Tidewater Harbour", ""], "$43,995.00", "$43,995.00"], [["Tidewater Lakeside", ""], "$19,768.00", "$19,768.00"], [["Tidewater North Shore", ""], "$30,439.00", "$30,439.00"],
], "money")}</div></div><figcaption><strong>Works today.</strong> Balances are compared the same way.</figcaption></figure>`;
