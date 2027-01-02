---
also: cli terminal command line options environment variables installer
---

# Commands

There are two programs. `harbor` is Harbor itself, on your machine or beside its database. The installer puts Harbor in your AWS account and needs nothing but Node.js and the AWS CLI.

## harbor

Every command prints its own help with `--help`.

| Command | What it does |
| --- | --- |
| `harbor serve` | Runs Harbor on this machine, and applies database changes first. With `--demo` it runs [a public demo](demo.md), and with `--past` as well its clubs have six months of billing |
| `harbor migrate` | Applies database changes and stops |
| `harbor demo` | Loads Tidewater, an invented group of clubs |
| `harbor serve --teams <address>` | The same for [many teams](spec/09-hosted-clubs.md), each at a name below that address |
| `harbor serve --teams <address> --sign-up <terms>` | Lets anybody make a team there who agrees to the terms at that address |
| `harbor teams ...` | Looks after those teams on this machine: `list`, `close`, `open`, `help`, `invite`, `copies` and `restore` |
| `harbor sign-in-link <email>` | Prints a link that signs a staff member in once, within fifteen minutes |
| `harbor api-key <name> <permission>...` | Makes a key another program can use. It is shown once |
| `harbor import ...` | Moves data in. See below |
| `harbor export <folder>` | Exports the records of your clubs to a new folder |
| `harbor openapi` | Prints the API description |
| `harbor restored` | Pauses automatic charges until somebody [resumes them](backups.md#billing-after-a-restore). Run it after every restore, before `harbor serve` |
| `harbor tidy` | Does the hourly work once. A running Harbor does it by itself, so this is only needed while none runs. Ends with an error when the files folder is not the one that belongs to the database |

### Settings

| Option | Variable | Used for |
| --- | --- | --- |
| `--database-url` | `DATABASE_URL` | The PostgreSQL database. Needed by every command that reads or writes data |
| `--files` | `HARBOR_FILES` | Where uploaded and exported files are kept. `data/files` unless you say otherwise. Give commands the same folder as the server, and keep it when the server restarts. `demo`, `import run`, `import deliver` and `tidy` end with an error when the folder belongs to another database |
| `--listen` | `HARBOR_LISTEN` | The address `serve` answers on. `127.0.0.1:4600` unless you say otherwise |
| `--url` | `HARBOR_URL` | The address `sign-in-link` puts in the link |
| | `HARBOR_INSTALL_ID` | A value of your own that differs on every server, so Harbor notices a database that [came from another one](backups.md#on-your-own-server) |
| | `HARBOR_LOG` | How much is logged, such as `info` or `debug` |
| | `HARBOR_CONNECTORS` | A folder with [connectors](connectors.md) to add to the list |

`harbor serve` is for trying Harbor and for working on it. It speaks plain HTTP, so keep it on your own machine. Stop it with Ctrl and C. While a payment provider still has to answer, it waits up to 50 seconds for that before it ends, so let whatever ends it wait 60.

A minute after it starts, and then every hour, `harbor serve` does the hourly work: it asks what became of payments without an answer, looks at debts and payouts, and removes old uploads, answers and sessions. When several run on one database, one of them does it each time.

### harbor import

The folder holds Harbor's own files, or another system's files with the `mapping.json` that says what they are. See [moving your data in](moving-in.md).

| Command | What it does |
| --- | --- |
| `harbor import format` | Prints the [format reference](import-format-v1.md) |
| `harbor import template <folder>` | Writes blank files with the right headings |
| `harbor import check <folder>` | Lists every problem. Needs no database, and fails if a row would be refused |
| `harbor import preview <folder>` | Says what a load would do. Writes nothing |
| `harbor import run <folder>` | Loads it, then proves it. Fails if the money or the rows do not agree |
| `harbor import reconcile <folder>` | Proves that Harbor holds what the folder says |

`preview` and `run` take `--overwrite`, which replaces records that staff changed in Harbor since they were loaded. Without it they are left alone and counted.

### harbor demo

| Option | What it does |
| --- | --- |
| `--people 300` | About how many people to invent. 1,200 unless you say otherwise, and a million with `--large` |
| `--large` | Fills an empty database with 250 clubs, a million members and their bills, to see how Harbor does at that size. The database user has to be a superuser. It takes about 20 minutes and 6 GB, or less with `--people` |
| `--mistakes` | Puts mistakes in the files, to see how they are reported |
| `--write <folder>` | Writes the files instead of loading them |

### harbor api-key

```sh
harbor api-key "Reports" people.read audit.read
```

[Keys, permissions, repeats and pages](developers/keys-and-rules.md) lists the permissions and what each allows. A key that can change something or see something sensitive works for a year. Any other works until you turn it off.

This needs to reach the database, so on AWS make the key on screen instead, under **Settings, API keys**. There you can also give it clubs and a last day.

## The installer

```sh
npx -y github:CoderHelm/harbor
```

| Command | What it does |
| --- | --- |
| *(none)* | Installs Harbor, one question at a time |
| `status` | Where it is, what it runs and whether an alarm is ringing. Fails if something is wrong |
| `update` | [Updates](updating.md) to the newest release |
| `teams` | On a server with many teams: which there are, their version, size and last use |
| `teams close <team>`, `teams open <team>` | Lets nobody in any more, or opens it again. Nothing is thrown away |
| `teams copies <team>` | The copies there are of a team, when each was last put back to try it, and every restore |
| `teams restore <team> --from <copy>` | [Puts one team back](spec/09-hosted-clubs.md#putting-one-team-back). The others are not touched |
| `teams help <team>` | A link into a team, to read, while an administrator of that team lets support in |
| `uninstall` | [Deletes it](uninstalling.md), after you type its name |

| Option | What it does |
| --- | --- |
| `--name prod` | The short name of the install |
| `--region us-east-1` | The AWS region |
| `--version v1.2.3` | A release other than the newest |
| `--email you@example.com` | The first admin, who also gets the alarms |
| `--restore <snapshot>` | Installs with the database kept from an earlier install |
| `--by "Your name"` | Who closes, opens or helps a team. The team sees it |
| `--from <copy>` | For `teams restore`: the id of a copy, `before` to take back the last restore, or the address of a server that AWS brought back |
| `--yes` | Answers yes, for a script. Installing with it needs `--email` too |

It uses the AWS account you are signed in to in that terminal, and says which one before it does anything.
