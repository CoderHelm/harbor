---
menu: Classes on your website
description: Put a club's schedule on a web page, with a button to book, using one script and one line of HTML.
order: 1
needs: Docker, Rust, Node.js and Python 3 on your machine
also: quickstart quick start getting started embed widget script html schedule timetable booking wordpress
---

# Show your classes on your own website

At the end you have a web page with a week of classes, the places left and a button to book each one. You start with Tidewater, an invented club, so nothing here needs an account or a real club.

## 1. Start Harbor with the invented club

```sh
git clone https://github.com/CoderHelm/harbor && cd harbor
./dev
```

The first start builds everything, so read on while it runs. It is ready when it prints a link. Leave it running.

## 2. Make a page

Save this as `index.html` in an empty folder:

```html title="index.html"
<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Classes at Tidewater</title>
    <style>
      body { max-width: 1040px; margin: 40px auto; padding: 0 20px; }
    </style>
    <script defer src="http://127.0.0.1:4600/elements/harbor.js"
      data-key="hbp_tidewater_demo"></script>
  </head>
  <body>
    <main>
      <harbor-schedule level="1"></harbor-schedule>
    </main>
  </body>
</html>
```

## 3. Open it

In a second terminal, in that folder:

```sh
python3 -m http.server 4620 --bind 127.0.0.1
```

Go to `http://127.0.0.1:4620`. The classes of the week are there.

## 4. Use your own colors

Add this inside `<style>` and load the page again:

```css title="Your colors"
harbor-schedule {
  --harbor-main: #0b5c4a;
  --harbor-chosen: #0b5c4a;
  --harbor-round: 6px;
}
```

[Elements](elements.md#look) has every variable.

## 5. Add another element

`<harbor-memberships></harbor-memberships>` shows the plans with prices and lets people join. Put it under the schedule. [Without React](elements.md#without-react) lists them all, down to the member's own account.

## If it does not work

| What you see | What to do |
| --- | --- |
| The page stays empty | Open the browser's console. If the script could not be loaded, look whether `./dev` is still running |
| The browser says that the origin is not allowed | Tidewater's key works only for pages on port 4620 of your own machine. Open the address in step 3 letter by letter |

## Next

- [Connect your website to your club](your-club.md)
- [Use the elements in React](react.md)
- [A whole site to copy from](../../examples/club-site)
