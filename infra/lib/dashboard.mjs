/**
 * One page in CloudWatch with everything docs/speed.md and docs/alarms.md speak of, so that whoever gets an
 * email sees at once what was going on. It counts nothing itself: AWS keeps these numbers in any case.
 *
 * AWS charges nothing for the first three dashboards of an account that show at most 50 numbers each. A test
 * keeps this one below that.
 */
import { FUNCTIONS, QUEUES } from "./alarms.mjs";
import { NAME, sub, when } from "./names.mjs";

/** Two have a chart of their own. The other two only run in an install or an update, which says itself what went wrong. */
const ELSEWHERE = ["worker", "payments", "helper", "migrate"];
const WIDTH = 12, HEIGHT = 6;

/** Every install has one but a public demo, whose clubs are invented. */
export function dashboard(add, resources) {
  const has = (many) => (id) => many || !["HoldsMany", "MakesDatabases"].includes(resources[id].Condition);
  const body = (many) => sub(drawn(has(many)));
  add("Dashboard", "AWS::CloudWatch::Dashboard", { DashboardName: sub(NAME), DashboardBody: when("HoldsMany", body(true), body(false)) }, { Condition: "RunsByTheClock" });
}

/** `there` says whether an install has a function or a queue. */
function drawn(there) {
  const named = (all) => Object.entries(all).filter(([id]) => there(id)).map(([, { name }]) => name);
  const queues = named(QUEUES), functions = named(FUNCTIONS);
  const widgets = [];
  /** `lines` are [namespace, metric, dimension, value, ..., { label, stat }] as CloudWatch writes them. */
  const chart = (title, lines, { stat = "Sum", period = 60, left, marks } = {}) => {
    const n = widgets.length;
    widgets.push({ type: "metric", x: (n % 2) * WIDTH, y: Math.floor(n / 2) * HEIGHT, width: WIDTH, height: HEIGHT, properties: {
      title, metrics: lines, stat, period, view: "timeSeries", region: "${AWS::Region}", yAxis: { left: { min: 0, showUnits: false, ...left } },
      ...(marks && { annotations: { horizontal: marks } }),
    } });
  };
  const gateway = (metric, label, stat) => ["AWS/ApiGateway", metric, "ApiId", "${Gateway}", { label, ...(stat && { stat }) }];
  const lambda = (metric, name, label, stat) => ["AWS/Lambda", metric, "FunctionName", `${NAME}-${name}`, { label, ...(stat && { stat }) }];
  const database = (metric, label, stat) => ["AWS/RDS", metric, "DBClusterIdentifier", "${Database}", "Role", "WRITER", { label, ...(stat && { stat }) }];
  const queue = (metric, name, label) => ["AWS/SQS", metric, "QueueName", `${NAME}-${name}`, { label }];
  const own = (metric, label) => [NAME, metric, { label }];

  chart("Requests a minute", [gateway("Count", "All")]);
  chart("Requests that did not work, a minute", [gateway("5xx", "Harbor failed"), gateway("4xx", "Refused"), lambda("Throttles", "api", "Turned away, too many at once")]);
  chart("How long an answer takes, in milliseconds", ["p50", "p95", "p99"].map((p) => gateway("Latency", { p50: "Half are faster", p95: "95 in 100 are faster", p99: "99 in 100 are faster" }[p], p)));
  chart("Requests answered at the same moment", [lambda("ConcurrentExecutions", "api", "Requests"), lambda("ConcurrentExecutions", "worker", "Longer work")], { stat: "Maximum" });
  chart("Size of the database, in capacity units", [database("ServerlessDatabaseCapacity", "Most", "Maximum"), database("ServerlessDatabaseCapacity", "Average", "Average")],
    { marks: [{ label: "DatabaseMax", value: "<DatabaseMax>" }, { label: "DatabaseMin", value: "<DatabaseMin>" }] });
  chart("How busy the database is, in percent", [database("CPUUtilization", "Processor"), database("ACUUtilization", "Of DatabaseMax")], { stat: "Average", left: { max: 100 } });
  chart("Connections to the database", [database("DatabaseConnections", "Open")], { stat: "Maximum" });
  chart("What the database stores, in bytes", [["AWS/RDS", "VolumeBytesUsed", "DBClusterIdentifier", "${Database}", { label: "Stored" }]], { stat: "Average", period: 3600 });
  chart("Work that waits: age of the oldest, in seconds", queues.map((name) => queue("ApproximateAgeOfOldestMessage", name, name)), { stat: "Maximum" });
  chart("Work that was given up", queues.map((name) => queue("ApproximateNumberOfMessagesVisible", `${name}-holding`, name)), { stat: "Maximum" });
  chart("Billing and other longer work", [
    lambda("Invocations", "worker", "Pieces of work begun"), lambda("Errors", "worker", "Pieces that stopped halfway"), lambda("Errors", "payments", "Charges and refunds that did not reach the provider"),
    own("billing_work", "Billing work that failed three times"), own("alarms", "Things that need a person"),
  ], { period: 300 });
  chart("Functions that fail", functions.filter((name) => !ELSEWHERE.includes(name)).map((name) => lambda("Errors", name, name)), { period: 300 });

  // The two sizes are numbers in there, and a number in quotes would be refused.
  return JSON.stringify({ start: "-PT12H", widgets }).replace(/"<(\w+)>"/g, "${$1}");
}
