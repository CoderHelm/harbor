import { ADDRESS } from "../../infra/lib/releases.mjs";
import { esc } from "../lib/html.mjs";

/** The regions that are on in a new account without being asked for. */
export const REGIONS = [
  ["us-east-1", "US East, N. Virginia"], ["us-east-2", "US East, Ohio"], ["us-west-2", "US West, Oregon"], ["ca-central-1", "Canada, Montreal"], ["sa-east-1", "South America, São Paulo"],
  ["eu-west-1", "Europe, Ireland"], ["eu-west-2", "Europe, London"], ["eu-west-3", "Europe, Paris"], ["eu-central-1", "Europe, Frankfurt"], ["eu-north-1", "Europe, Stockholm"],
  ["ap-south-1", "Asia Pacific, Mumbai"], ["ap-southeast-1", "Asia Pacific, Singapore"], ["ap-southeast-2", "Asia Pacific, Sydney"], ["ap-northeast-1", "Asia Pacific, Tokyo"], ["ap-northeast-2", "Asia Pacific, Seoul"],
];
const DAYS = { daily: "Every day", mon: "Monday", tue: "Tuesday", wed: "Wednesday", thu: "Thursday", fri: "Friday", sat: "Saturday", sun: "Sunday" };

const option = (value, text, chosen) => `<option value="${value}"${chosen ? " selected" : ""}>${esc(text)}</option>`;
const answer = (name, value, title, text, on = false) => `<label class="answer"><input type="radio" name="${name}" value="${value}"${on ? " checked" : ""}><span><b>${title}</b><span>${text}</span></span></label>`;
const field = (id, label, help, { placeholder = "", value = "", max = 300 } = {}) => `<div class="field"><label for="${id}">${label}</label><p id="${id}-help">${help}</p>
<input id="${id}" name="${id}" type="text" value="${value}" placeholder="${placeholder}" maxlength="${max}" autocomplete="off" autocapitalize="none" spellcheck="false" aria-describedby="${id}-help ${id}-wrong"><p class="wrong" id="${id}-wrong"></p></div>`;
const question = (title, about, inside) => `<fieldset><legend>${title}</legend>${about ? `<p class="about">${about}</p>` : ""}${inside}</fieldset>`;

/** The guided install. Everything on it happens in the browser of whoever reads it: client/install.js. */
export function install({ asset, code }) {
  const line = (text, id) => code(text, "sh").replace("<code>", id ? `<code id="${id}">` : `<code data-version="${esc(text)}">`);
  return `<div class="wrap">
<header class="intro"><h1>Install Harbor on AWS</h1>
<p>Answer a few questions, and AWS CloudFormation opens with every setting filled in. Harbor runs in your own AWS account. Your answers stay in this browser.</p></header>
<div class="setup">
<form id="questions" data-releases="${ADDRESS}" novalidate>
${question("Region", "Where the database and the files are. Choose one near your clubs. It cannot be changed later.", `<div class="field"><label for="region">AWS region</label><select id="region" name="region">${REGIONS.map(([id, name]) => option(id, `${name} (${id})`, id === "us-east-1")).join("")}</select></div>
<p class="note" id="firewall" hidden>Outside us-east-1, Harbor is installed without the firewall, and it cannot make a certificate for your domain by itself.</p>`)}
${question("Address", "What staff and members type to open Harbor.", `<div class="answers">
${answer("address", "aws", "An address from AWS", "Free and ready at once. It looks like d1234abcd.cloudfront.net.", true)}
${answer("address", "zone", "A domain in Route 53", "Its zone is in the same AWS account. Harbor makes the certificate and the records.")}
${answer("address", "certificate", "A domain somewhere else", "You make the certificate first, and add one record at the end.")}
</div>
<div class="more" data-when="address zone" hidden>${field("zone", "Hosted zone ID", 'In the <a href="https://console.aws.amazon.com/route53/v2/hostedzones">Route 53 console</a>, open <b>Hosted zones</b>. The zone has to be public and in the account you install in.', { placeholder: "Z0123456789ABCDEFGHIJ", max: 32 })}</div>
<div class="more" data-when="address certificate" hidden>${field("certificate", "Certificate ARN", 'In <a href="https://us-east-1.console.aws.amazon.com/acm/home?region=us-east-1#/certificates/request">AWS Certificate Manager in us-east-1</a>, request a public certificate for your address and add the record it shows where your domain is managed. When the status is <b>Issued</b>, copy the ARN.', { placeholder: "arn:aws:acm:us-east-1:..." })}</div>
<div class="more host" id="host-box">${field("host", "Your address", "Without https://, such as harbor.example.com.", { placeholder: "harbor.example.com", max: 253 })}</div>`)}
${question("Size", "The least the database runs at. It grows by itself when it is busy, and you can change this later.", `<div class="answers">
${answer("size", "0.5", "One club, or a few", "The database is always awake.", true)}
${answer("size", "1", "Many clubs", "Twice the room before it has to grow.")}
${answer("size", "0", "Only trying it out", "The database sleeps after 30 minutes without use. The first person after that waits 15 seconds or more, so never use this at a club.")}
</div>`)}
${question("Standby copy", "A second copy of the database in another data center, ready to take over. Backups are there either way.", `<div class="answers two">
${answer("standby", "off", "No standby", "If the database fails, AWS makes a new one from the same data. Harbor is away until it is there.", true)}
${answer("standby", "on", "Keep a standby", "It costs as much as the database again.")}
</div>`)}
${question("Updates", "An update that makes requests fail is taken back by itself.", `<div class="answers two">
${answer("updates", "off", "When I press Update", "Harbor shows a new release under Settings, Updates.", true)}
${answer("updates", "on", "By itself", "Once a week or every day, in the hour you choose.")}
</div>
<div class="more row" data-when="updates on" hidden>
<div class="field"><label for="day">Day</label><select id="day" name="day">${Object.entries(DAYS).map(([id, name]) => option(id, name, id === "sun")).join("")}</select></div>
<div class="field"><label for="hour">Hour</label><select id="hour" name="hour">${Array.from({ length: 24 }, (_, h) => option(h, `${String(h).padStart(2, "0")}:00`, h === 3)).join("")}</select></div>
<div class="field"><label for="timezone">Time zone</label><input id="timezone" name="timezone" type="text" value="UTC" readonly></div></div>`)}
${question("Name", "", field("stage", "Install name", "Everything Harbor makes in the account starts with harbor and this name. Change it only if you install Harbor twice.", { value: "prod", max: 15 }))}
</form>
<aside aria-label="Your install">
<h2>Cost per month</h2>
<dl id="parts"><div><dt>Database</dt><dd>$43.80</dd></div><div><dt>Firewall</dt><dd>$8.00</dd></div><div><dt>Secrets</dt><dd>$0.80</dd></div></dl>
<p class="total"><span>Fixed parts</span><span id="total">$52.60</span></p>
<p class="small">You pay AWS. Storage and use come on top. These are the prices of us-east-1, read in December 2026, before tax. <a href="/docs/costs/">How this is worked out</a></p>
<div class="launch"><a class="button main" id="launch" target="_blank" rel="noopener noreferrer" hidden>Launch stack</a><button class="button main" id="launch-off" type="button">Launch stack</button>
<p class="small" id="state" role="status">This button needs JavaScript. You can install from a terminal instead.</p></div>
</aside></div>

<section class="before"><h2>Before you launch</h2>
<ul><li><b>Paid plan.</b> An account on the AWS Free plan cannot make this database. <a href="https://docs.aws.amazon.com/awsaccountbilling/latest/aboutv2/free-tier-plans.html">Change the plan</a> first. Credits you have left still count.</li>
<li><b>Room for a network.</b> A region holds five unless you asked AWS for more, and Harbor makes one.</li>
<li><b>A new account.</b> AWS may have to verify it before it can use CloudFront. The stack then stops and says so.</li></ul></section>

<section class="next"><h2>In the AWS console</h2>
<ol>
<li><h3>Sign in</h3><p>Use an administrator of the account Harbor goes into, and not its root user. An account that holds nothing else you need is best.</p></li>
<li><h3>Type your email</h3><p>In <b>AdminEmail</b>. You become the first administrator, and alarms go there. The other settings are filled in.</p></li>
<li><h3>Tick the box about IAM</h3><p>It says <b>I acknowledge that AWS CloudFormation might create IAM resources with custom names</b>. Harbor makes a role for each of its functions, and each can reach only this install.</p></li>
<li><h3>Press Create stack</h3><p>It takes 10 to 25 minutes, most of it waiting for the database and the address. You can close the page. AWS keeps going.</p></li>
<li><h3>Confirm the alarms</h3><p>AWS sends an email with the subject <b>AWS Notification - Subscription Confirmation</b>. Until you follow its link, no alarm reaches you.</p></li>
<li><h3>Open Harbor</h3><p>When the stack says <b>CREATE_COMPLETE</b>, open <b>Outputs</b> and follow <b>Address</b>. Your first password is in another email. Harbor then takes you through the rest.</p></li>
<li id="target" hidden><h3>Point your domain</h3><p>Add a CNAME record for your address where your domain is managed. Its value is the output <b>HostnameTarget</b>.</p></li>
</ol>
<p class="stops">If the stack says <b>ROLLBACK_COMPLETE</b>, see <a href="/docs/running/when-the-install-stops/">When the install stops</a>.</p></section>

<section class="made"><h2>What it makes in your account</h2>
<dl><div><dt>Database</dt><dd>Aurora PostgreSQL, encrypted, with 35 days of backups. It has no address on the internet.</dd></div>
<div><dt>Files</dt><dd>Two private buckets, one for your files and one for the program.</dd></div>
<div><dt>Program</dt><dd>Lambda functions behind API Gateway and CloudFront. Nothing runs while nobody asks, except the database.</dd></div>
<div><dt>Sign-in</dt><dd>A Cognito user pool for your staff, with a second step for everybody.</dd></div>
<div><dt>Alarms</dt><dd>CloudWatch alarms that send an email when Harbor fails.</dd></div>
<div><dt>Roles</dt><dd>One for each function, and one that applies updates. None can reach anything that is not Harbor's.</dd></div></dl></section>

<section class="other"><div><h2>Install from a terminal</h2>
<p>With Node.js 20 and the AWS CLI. It asks the same things, shows what it is about to do and waits for a yes.</p>${line("npx -y github:CoderHelm/harbor", "terminal")}</div>
<div><h2>Check the template first</h2>
<p>CloudFormation fetches the template from Amazon S3. This compares it with the hash in the signed release on GitHub. The two lines have to be the same.</p>
${line(`curl -fsSL ${ADDRESS}/VERSION/harbor.json | shasum -a 256\ncurl -fsSL https://github.com/CoderHelm/harbor/releases/download/VERSION/SHA256SUMS | grep harbor.json`)}
<p>The template holds the hash of the program, and the install refuses any other. <a href="/docs/install/#check-the-signature">Check the signature</a></p></div></section>
</div>
<script src="${asset("install.js")}" type="module"></script>`;
}
