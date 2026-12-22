# Harbor

Open source club management: members, households, memberships, billing, bookings and access. One Rust program on PostgreSQL, with a documented way to move your data in and out.

> **Harbor is being built and is not ready to run a club yet.** The [roadmap](docs/spec/08-roadmap.md) says exactly what works today.

## Why

- **People first.** A person has one record for life. Families, payers and logins are separate, so a parent can pay and book for a child.
- **Money you can trust.** A ledger that is only added to, and that the database itself refuses to unbalance.
- **Moving is a feature.** Check, preview, load, reconcile, repeat. Then leave just as easily: export writes the same files import reads.
- **Yours to run.** One program, one database, Apache 2.0.

## Read more

- [Specification](docs/spec/README.md)
- [Moving your data](docs/spec/05-moving-your-data.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)

## License

[Apache 2.0](LICENSE)
