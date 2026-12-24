/**
 * What somebody is told by email, and when.
 *
 * Every alarm says what is wrong, what to do first, and where the page about it is: docs/alarms.md.
 * None comes from one request that failed, and an install that nobody uses sends none. When it is
 * over, a rule at the end of this file sends one line that says so.
 *
 * Only Failing takes an update back. Many people at once do not, see there. Slow answers do not either: in the ten minutes after an update every
 * function starts anew and nothing is at hand yet, so a good release would be slow as well.
 */
import { arn, att, NAME, policy, ref, sub, when } from "./names.mjs";

export const PAGE = "https://harborforclubs.com/docs/alarms/";

/**
 * Every queue: how long its oldest work may wait, in seconds, and what waits. Longer than the longest
 * piece of work takes, and shorter for work that a person is waiting for.
 */
export const QUEUES = {
  Jobs: { name: "jobs", late: 2700, what: "Imports, exports, billing runs and the hourly work" },
  Events: { name: "events", late: 1800, what: "Events for your other software" },
  UpdateRequests: { name: "update-requests", late: 1800, what: "An update that somebody asked for" },
  Hosted: { name: "hosted", late: 1800, what: "Making organizations or copies" },
  Mail: { name: "mail", late: 900, what: "Emails with sign-in links and invitations" },
  Payments: { name: "payments", late: 900, what: "Charges and refunds on their way to the payment provider" },
  Outgoing: { name: "outgoing", late: 900, what: "Messages to members and calls to your other software" },
  ReaderRequests: { name: "reader-requests", late: 1800, what: "Reads of another system" },
  Errands: { name: "errands", late: 300, what: "What people do in Harbor for a club that still works in another system" },
  DirectoryRequests: { name: "directory-requests", late: 300, what: "Questions to the directory staff sign in with" },
};

/** Every function: what does not work while it fails. */
export const FUNCTIONS = {
  Api: { name: "api", what: "Pages and API requests end without an answer" },
  Worker: { name: "worker", what: "Imports, exports, billing runs or the hourly work stop before they are done" },
  Directory: { name: "directory", what: "Staff may not be able to sign in, and invitations are not sent" },
  Courier: { name: "courier", what: "Members do not get their messages, and your other software is not called" },
  Reader: { name: "reader", what: "Harbor cannot read the other systems it is connected to" },
  Carrier: { name: "carrier", what: "Bookings and other changes do not reach the other system a club still works in" },
  Teller: { name: "payments", what: "Charges and refunds do not reach the payment provider" },
  Relay: { name: "relay", what: "Your other software is not told about changes" },
  Updater: { name: "updater", what: "Harbor cannot look for updates or start one" },
  Mailer: { name: "mailer", what: "Emails with sign-in links and invitations are not sent" },
  Keeper: { name: "keeper", what: "Organizations or copies are not made, copied or thrown away" },
  Operator: { name: "operator", what: "The commands for organizations do not work" },
  Helper: { name: "helper", what: "An install or an update cannot go on" },
  Migrate: { name: "migrate", what: "The database could not be brought up to date, so an update cannot go on" },
};

const HOUR = 3600;
/** What the gateway lets through in a second. The template sets its limits from here. */
export const GATEWAY = { usual: { rate: 500, burst: 1000 }, demo: { rate: 50, burst: 100 } };

export function alarms(add, resources) {
  const conditionOf = (id) => (resources[id].Condition ? { Condition: resources[id].Condition } : {});
  const alarm = (id, name, says, page, properties, rest = {}) => add(id, "AWS::CloudWatch::Alarm", {
    AlarmName: sub(`${NAME}-${name}`), AlarmDescription: `${says} ${PAGE}#${page}`, TreatMissingData: "notBreaching", AlarmActions: [ref("Alerts")], ...properties,
  }, rest);
  const metric = (Namespace, MetricName, dimensions) => ({ Namespace, MetricName, Dimensions: Object.entries(dimensions).map(([Name, Value]) => ({ Name, Value })) });
  /** `most` of the last `of` periods, each of `Period` seconds. */
  const over = (Threshold, Period, most, of) => ({ Threshold, Period, EvaluationPeriods: of, DatapointsToAlarm: most, ComparisonOperator: "GreaterThanOrEqualToThreshold" });
  /** Worked out from several numbers. `parts` are [metric, statistic] by the name the sum uses. */
  const worked = (Expression, parts, period, rest) => {
    const { Period, ...without } = rest;
    return { ...without, Metrics: [
      { Id: "it", Expression, ReturnData: true },
      ...Object.entries(parts).map(([Id, [Metric, Stat]]) => ({ Id, MetricStat: { Metric, Period: period, Stat }, ReturnData: false })),
    ] };
  };

  // --------------------------------------------------------------- answers
  const gateway = (name) => metric("AWS/ApiGateway", name, { ApiId: ref("Gateway") });
  // An update that sets this off within ten minutes is taken back, and that must never happen because many people
  // came at once. So the requests Lambda turned away are left out of what the gateway calls failed. Should the
  // gateway not count them there, that would hide as many real failures. The second sum has those: a function that
  // broke off, and answers of 500 and more that Harbor gave itself (watch.rs). Harbor also counts the answers that say
  // a club's own current system is not there. No version of Harbor mends that, so they are left out too. AWS takes a
  // missing number for 0.
  alarm("Failing", "failing", "Harbor is failing requests. Open Harbor yourself. If it was updated in the last ten minutes, AWS is already taking that back.", "failing-requests",
    worked("MAX([failed - away - there, broke + own])", {
      failed: [gateway("5xx"), "Sum"], away: [metric("AWS/Lambda", "Throttles", { FunctionName: ref("Api") }), "Sum"],
      broke: [metric("AWS/Lambda", "Errors", { FunctionName: ref("Api") }), "Sum"], own: [{ Namespace: sub(NAME), MetricName: "failed" }, "Sum"],
      there: [{ Namespace: sub(NAME), MetricName: "not_here" }, "Sum"],
    }, 60, over(5, 60, 2, 2)));
  // Ten times what is aimed for. A single slow page, a cold start or a quiet night does not count.
  alarm("Slow", "slow", "Pages take longer than two seconds. See whether a large import or a billing run is going on, and how busy the database is.", "slow-answers",
    worked("IF(asked >= 50, wait, 0)", { asked: [gateway("Count"), "Sum"], wait: [gateway("Latency"), "p95"] }, 300, over(2000, 300, 3, 3)));
  alarm("Refused", "refused", "Harbor turns requests away because too many come at the same moment. Look for a program that asks too much, or raise RequestsAtOnce.", "refused-requests",
    { ...metric("AWS/Lambda", "Throttles", { FunctionName: ref("Api") }), Statistic: "Sum", ...over(10, 60, 3, 5) });
  const near = ({ rate }) => rate * 60 * 0.8;
  alarm("NearLimit", "near-limit", "Requests come close to the most that Harbor lets through in a second. Beyond that they are turned away.", "many-requests",
    { ...gateway("Count"), Statistic: "Sum", ...over(when("IsDemo", near(GATEWAY.demo), near(GATEWAY.usual)), 60, 3, 5) });

  // ------------------------------------------------------------- functions
  for (const [id, { name, what }] of Object.entries(FUNCTIONS)) {
    const counts = { ...metric("AWS/Lambda", "Errors", { FunctionName: ref(id) }), Statistic: "Sum" };
    // Work from a queue or a clock is tried again by itself, so one that fails for good fails three times.
    alarm(`${id}Failing`, `${name}-failing`, `${what}. The log of the function ${name} says why.`, "a-failing-function",
      { ...counts, ...(id === "Api" ? over(5, 300, 2, 3) : over(3, HOUR, 1, 2)) }, conditionOf(id));
  }

  // ---------------------------------------------------------------- queues
  for (const [id, { name, late, what }] of Object.entries(QUEUES)) {
    const on = (queue, measured) => ({ ...metric("AWS/SQS", measured, { QueueName: att(queue, "QueueName") }), Statistic: "Maximum" });
    alarm(`${id}Stuck`, `${name}-stuck`, `${what}: some of it was tried several times and given up. It is kept for 14 days in the holding queue.`, "work-that-was-given-up",
      { ...on(`${id}Holding`, "ApproximateNumberOfMessagesVisible"), ...over(1, 300, 1, 1) }, conditionOf(id));
    alarm(`${id}Late`, `${name}-late`, `${what}: the oldest has waited for more than ${late / 60} minutes. Look whether the function that does it is failing.`, "work-that-waits",
      { ...on(id, "ApproximateAgeOfOldestMessage"), ...over(late, 300, 2, 2) }, conditionOf(id));
  }

  // -------------------------------------------------------------- database
  const database = (name) => metric("AWS/RDS", name, { DBClusterIdentifier: ref("Database"), Role: "WRITER" });
  // AWS counts this against DatabaseMax and not against the size of the moment, so it also fits a database
  // of one fixed size. Its memory fills up in any case, and is no reason for an alarm.
  alarm("DatabaseBusy", "database-busy", "The database has worked close to DatabaseMax for half an hour. If this comes back, raise DatabaseMax.", "database-near-its-limit",
    { ...database("CPUUtilization"), Statistic: "Average", ...over(80, 300, 6, 6) });
  // The most it allows follows from DatabaseMax, which is the size of the moment divided by the part of it in use.
  // installer/lib/room.mjs has the same sum and where it comes from.
  alarm("ConnectionsFull", "connections", "Nearly every connection the database allows is taken. Lower RequestsAtOnce or raise DatabaseMax.", "connections-near-the-limit",
    worked("100 * taken / IF(189 + (100 * size / used - 1) * 211 > 2000, 2000, 189 + (100 * size / used - 1) * 211)",
      { taken: [database("DatabaseConnections"), "Maximum"], size: [database("ServerlessDatabaseCapacity"), "Average"], used: [database("ACUUtilization"), "Average"] }, 300, over(80, 300, 2, 3)));
  // One large import does not set it off, and three days in a row are no import.
  alarm("StorageGrows", "storage", "The database has grown by much more than usual, three days in a row. You pay for each GB it stores.", "storage-that-grows",
    worked("DIFF(stored) / 1000000000", { stored: [metric("AWS/RDS", "VolumeBytesUsed", { DBClusterIdentifier: ref("Database") }), "Average"] }, 24 * HOUR, over(when("HoldsMany", 10, 2), 24 * HOUR, 3, 3)));

  // ---------------------------------------------------------- regular work
  // AWS writes nothing down for an hour without a run. The database is always there to measure, also while it
  // sleeps, so an hour with the one and without the other is an hour that was missed. The hours before the
  // install was made have neither.
  const missed = (id, name, clock, says, condition) => alarm(id, name, says, "regular-work-that-did-not-run", {
    ...worked("IF(there >= 0, rung, 1)", { there: [database("ACUUtilization"), "Average"], rung: [metric("AWS/Events", "Invocations", { RuleName: ref(clock) }), "Sum"] }, HOUR, over(1, HOUR, 3, 3)),
    ComparisonOperator: "LessThanThreshold",
  }, { Condition: condition });
  missed("TidyMissed", "hourly-work", "Tidy", "The hourly work has not started for three hours. It bills, tries failed payments again and changes memberships whose day has come.", "RunsByTheClock");
  missed("KeepMissed", "keeper-work", "Keep", "Nobody has looked after the organizations for three hours. New ones are not made and none is copied.", "HoldsMany");
  // What the program writes down itself: work that is overdue, a team whose update failed, a connection to the wrong
  // database. It looks once an hour, so the alarm lasts until an hour has gone by without any.
  alarm("TeamTrouble", "trouble", "Harbor found something that needs a person. The logs of the functions say what, under alarm.", "trouble-that-harbor-found",
    { Namespace: sub(NAME), MetricName: "alarms", Statistic: "Sum", ...over(1, HOUR, 1, 2) });

  alarm("BillingWork", "billing-work", "Part of the hourly billing work failed three times at a club: asking about payments, installments, debts or payouts. The log of the function worker says which part and which club, under billing_work.", "billing-work-that-fails",
    { Namespace: sub(NAME), MetricName: "billing_work", Statistic: "Sum", ...over(1, HOUR, 1, 2) });

  // -------------------------------------------------------- when it is over
  // An OK action would also email for every alarm that is new or was changed by an update.
  const its = arn("cloudwatch", `alarm:${NAME}-*`);
  add("FineAgain", "AWS::Events::Rule", {
    Name: sub(`${NAME}-fine-again`), Description: "Says that an alarm is over.",
    EventPattern: { source: ["aws.cloudwatch"], "detail-type": ["CloudWatch Alarm State Change"], resources: [{ prefix: sub(arn("cloudwatch", `alarm:${NAME}-`)) }], detail: { state: { value: ["OK"] }, previousState: { value: ["ALARM"] } } },
    Targets: [{ Id: "it", Arn: ref("Alerts"), InputTransformer: { InputPathsMap: { alarm: "$.detail.alarmName" }, InputTemplate: `"It is over: <alarm> is fine again. ${PAGE}"` } }],
  });
  add("AlertsPolicy", "AWS::SNS::TopicPolicy", {
    Topics: [ref("Alerts")],
    // A topic takes no two statements without a name of their own.
    PolicyDocument: policy(
      { Sid: "Alarms", Effect: "Allow", Principal: { Service: "cloudwatch.amazonaws.com" }, Action: "sns:Publish", Resource: ref("Alerts"), Condition: { ArnLike: { "aws:SourceArn": sub(its) } } },
      { Sid: "FineAgain", Effect: "Allow", Principal: { Service: "events.amazonaws.com" }, Action: "sns:Publish", Resource: ref("Alerts"), Condition: { ArnEquals: { "aws:SourceArn": att("FineAgain") } } },
    ),
  });
}
