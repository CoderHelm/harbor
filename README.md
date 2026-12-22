# Harbor

Open source club management: members, households, memberships, billing, bookings and access. Rust and PostgreSQL, serverless in your own AWS account, with a documented way to move your data in and out.

> **Harbor is being built and is not ready to run a club yet.** [Where it stands](docs/status.md) says exactly what works today.

## Why

- **People first.** A person has one record for life. Families, payers and logins are separate, so a parent can pay and book for a child.
- **Money you can trust.** A ledger that is only added to, and that the database itself refuses to unbalance.
- **Moving is a feature.** Check, preview, load, reconcile, repeat. Then leave just as easily: export writes the same files import reads.
- **Yours to run.** One CloudFormation template in your own account. No servers, nothing shared, Apache 2.0.

## Try it

You need Docker, [Rust](https://rustup.rs) and Node.js 22 or newer.

```sh
git clone https://github.com/CoderHelm/harbor && cd harbor
./dev
```

It starts a database, loads an invented club and prints a link that signs you in.

## Install it

[Install in your AWS account](docs/install.md), from a browser or with one command. Read [what works today](docs/status.md) first.

## Read more

- [Documentation](https://harborforclubs.com/docs/)
- [Moving your data in](docs/moving-in.md)
- [Specification](docs/spec/README.md)
- [Moving a club to Harbor](docs/moving/README.md), step by step
- [Moving your data](docs/spec/05-moving-your-data.md), how it works
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)

## License

[Apache 2.0](LICENSE)
