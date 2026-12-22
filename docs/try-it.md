# Try it on your machine

Run Harbor with Tidewater, an invented group of clubs, and look around. Nothing leaves your machine.

You need Docker, [Rust](https://rustup.rs) and Node.js 22 or newer.

```sh
git clone https://github.com/CoderHelm/harbor && cd harbor
./dev
```

The first start takes a few minutes, because it builds the program and the screens. It then:

1. starts a PostgreSQL database in Docker
2. builds the back office and the program
3. loads Tidewater, with about 1,200 invented people
4. prints a link that signs you in, and starts Harbor at `http://127.0.0.1:4600`

![The overview of Tidewater: how many people are active, frozen and owing, and what needs a look](../site/static/shots/overview-wide-light.webp)

Open the link within fifteen minutes. It works once. For another one, leave Harbor running and use a second terminal:

```sh
export DATABASE_URL=postgres://harbor:harbor@127.0.0.1:54330/harbor
./target/debug/harbor sign-in-link you@example.com
```

Stop Harbor with `Ctrl C`. Run `./dev` again and what you changed is still there. `./dev reset` throws the local database away and starts fresh.

## Things to try

- Press `Ctrl K` or `Cmd K` and type part of a name.
- Open a child, and look at who may book, pay and sign for them.
- Change a birth date, then open **Activity** to see who changed what.
- Under **Move data**, choose **Make a copy** and look inside the zip.

## Try a move with mistakes in it

Harbor can write the files of an invented club with deliberate mistakes, so you can see how they are reported.

```sh
./target/debug/harbor demo --write /tmp/tidewater --people 300 --mistakes
./target/debug/harbor import check /tmp/tidewater
```

Then drop the files from that folder on **Move data** and go through the same steps on screen.

## Try it with your own export

This is the most useful thing you can do for the project. Drop the spreadsheets your system exports on **Move data**. They stay on your machine, in `data/files`. [Moving your data in](moving-in.md) goes through each step.

If something does not fit, open an issue with the **names of the columns** and what went wrong. Never attach real member data.
