# A status page

A small page that says whether a Harbor works right now, how the last 90 days were, and what an operator wrote about incidents. It is meant for a server that holds many teams, and works for a Harbor of your own as well. Nobody has to have one, and nothing installs it by itself.

It is a stack of its own with a bucket, CloudFront and one function. It uses neither Harbor's functions nor its database, so the page is there when they are not.

> It has not been made in an AWS account yet. The page was looked at in a browser, and the check and the commands are tried by tests with a pretend AWS.

## Make it

Sign in to AWS with a person who may make stacks and roles. It is always made in `us-east-1`, because CloudFront takes its certificates from there.

```sh
node infra/status/status.mjs make --watch app.example.com \
  --host status.example.com --zone <Route 53 zone id> --install harbor-hosted --mails
```

| Option | What it does |
| --- | --- |
| `--watch` | The address of the Harbor to look at |
| `--host` and `--zone` | The page's own address. Without them it gets one from CloudFront |
| `--install` | The name of Harbor's stack in the same account. It adds payments to the page |
| `--install-region` | Where that stack is, when it is not `us-east-1` |
| `--mails` | Adds email. For a server with many teams, which sends its own |
| `--club` and `--club-host` | Reads the schedule of one club each minute. See below |
| `--github` | Lets a job on GitHub write about incidents. See below |

Run it again to change something or to put up a newer page. What you leave out stays as it was, and nothing that was measured or written is lost. `--name` makes a second page beside the first.

## What it looks at

Once a minute, with a second try after two seconds:

| Part | Works when |
| --- | --- |
| Sign-in page | The first page arrives |
| API | `/v1/health` says a version |
| Database | `/v1/ready` says that Harbor could read its database |
| Schedule and booking | The schedule of the club you chose can be read |
| Payments | The function that reaches payment providers is there, and none of its alarms ring. Nothing is charged to find out |
| Email | AWS lets the account send, and no alarm about email rings |

The page names no team and no club. A minute in which nobody looked is not counted as a good one, and a day without a look is shown as not measured. When the checks themselves stop, the page says so after five minutes.

A look keeps the database awake, so do not point it at a public demo whose database should sleep.

### The schedule of a club

Use an invented club. On a server with many teams, make a team for it. In its Harbor, make a key that may only see the schedule. Put it where the check reads it, and give the club's id, which is in the address of its page:

```sh
read -rs KEY && aws ssm put-parameter --region us-east-1 --name /harbor-status/key --type SecureString --value "$KEY"; unset KEY
node infra/status/status.mjs make --watch app.example.com --club <id> --club-host invented.app.example.com
```

## Write about an incident

```sh
node infra/status/status.mjs open "Payments are slow" --parts payments --text "We are looking at it."
node infra/status/status.mjs update <id> --text "The provider answers late. Nothing is charged twice."
node infra/status/status.mjs close <id> --text "Payments go through again."
node infra/status/status.mjs list
```

The page shows it within a minute or so. The checks and what you write are apart: closing an incident turns no check green.

From GitHub, use the workflow **Status**. Make an environment `status` that only `main` can use. Give `make` the option `--github repo:<owner>/<repository>:environment:status`, written the way GitHub names your repository: `infra/deploys/README.md` says how to look that up. Then put the outputs `Writer` and `Bucket` in as its secrets `AWS_ROLE` and `STATUS_BUCKET`.

## What it costs

About $1 a month, with prices for US East read in December 2026: up to $0.88 for asking CloudWatch about alarms, at [$0.01 for a thousand questions](https://aws.amazon.com/cloudwatch/pricing/) and with the first million free, $0.24 for [writing and reading the file](https://aws.amazon.com/s3/pricing/), and about $0.30 for [the function](https://aws.amazon.com/lambda/pricing/) if each look takes two seconds, which free use covers in most accounts.

## Take it away

```sh
aws cloudformation delete-stack --region us-east-1 --stack-name harbor-status
aws ssm delete-parameter --region us-east-1 --name /harbor-status/key
```

The bucket with the history stays. Empty and delete it when you no longer want it.
