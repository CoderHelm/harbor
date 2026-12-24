---
time: Most of it is waiting for the first build
needs: Docker, [Rust](https://rustup.rs) and Node.js 22 or newer
also: local docker laptop self host developer sandbox dev
---

# Run Harbor locally

These steps run Harbor on your own computer, with Tidewater, an invented group of clubs, in it. Nothing leaves your machine. To look around without installing anything, use [the demo](start/look-around.md).

```sh
git clone https://github.com/CoderHelm/harbor && cd harbor
./dev
```

The first start takes a few minutes, because it builds the program and the screens. It then:

1. starts a PostgreSQL database in Docker
2. builds the back office and the program
3. loads Tidewater, with about 1,200 invented people
4. prints a link that signs you in, and starts Harbor at `http://127.0.0.1:4600`, and for members at `http://localhost:4601`

Open the link within fifteen minutes. It works once. For another one, leave Harbor running and use a second terminal:

```sh
export DATABASE_URL=postgres://harbor:harbor@127.0.0.1:54330/harbor
./target/debug/harbor sign-in-link you@example.com
```

Stop Harbor with `Ctrl C`. Run `./dev` again and what you changed is still there. `./dev reset` throws the local database away and starts fresh.

[Try the demo](start/look-around.md) is a tour that works here as well, from its second step.

## Try an import with mistakes

Harbor can write the files of an invented club with deliberate mistakes, so you can see how they are reported.

```sh
./target/debug/harbor demo --write /tmp/tidewater --people 300 --mistakes
./target/debug/harbor import check /tmp/tidewater
```

Then drop the files from that folder on **Move data** and go through the same steps on screen.

## Try your own files

This is the most useful thing you can do for the project. Drop the spreadsheets your system exports on **Move data**. They stay on your machine, in `data/files`. [Moving your data in](moving-in.md) goes through each step.

If something does not fit, open an issue with the **names of the columns** and what went wrong. Never attach real member data.
