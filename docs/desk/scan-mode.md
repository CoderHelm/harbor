---
menu: Scan mode
description: One large answer after each scan, on a screen that stands further away or that members look at themselves.
order: 12
who: Any role that can check members in, such as Front desk or Club manager
also: kiosk pair unattended nobody signed in entrance screen tablet stand hall lobby far away big full screen green red sound self check in scan mode turnstile gate camera
---

# Put a screen at the entrance

After each scan the whole screen says whether somebody may come in, with a sound. It is read from the other side of the hall.

1. Open **Front desk** on the computer or tablet that stands at the entrance, and press **Scan mode**. On a phone it is under **More**.
2. Choose who looks at the screen, **Members** or **Staff**.
3. Without a scanner, tick **Read codes with the camera of this device**.
4. Press the three sounds once and turn the volume up.
5. Press **Start**.

This computer keeps the choice. The next time, scan mode begins at once. **Change** leads back to it.

![The screen for members after a scan: a green screen with a large check mark, the words Come in and a first name](../images/scan-mode-wide-light.webp)

## What the screen says

| For members | For staff | It means |
| --- | --- | --- |
| **Come in**, green with a check mark | **Let in** | The visit is written down. |
| **Please see the front desk**, red with a cross and a white frame | **Don’t let in** | The person now stands under **At the desk** on every desk of the club, with the reason. |
| **Scan again**, with a yellow edge | **Scan again** | The code was old, or only a part of it was read. |
| **No answer** | **No answer** | Harbor could not be reached. Look the person up at the desk. |

Two short rising notes are a yes, three low ones a no, and one dull click means scan again.

Members read a first name and nothing else. The screen never says why somebody has to go to the desk. Staff see the photo, the full name, the plan and the class of today, and the reason when somebody may not come in.

When several people scan one after another, each answer stands for a moment with its own name, in their order. Somebody who scans twice within a minute gets the same answer, and it counts as one visit.

## When somebody may not come in

The front desk makes the sound of a no as well, and the person stands in the line there. Press the name and settle it as [at the desk](let-somebody-in.md). Once you let them in, the screen at the entrance turns green while they still stand in front of it.

Guests always check in at the desk.

## With the camera

The camera stays on while scan mode is open. Members hold the code of their phone or card into the picture. A code that is held there counts once. Pictures are looked at on this device only, and none is kept.

## Leave scan mode

Press **Back to the desk** at the top left, or `Esc`.

This computer stays signed in as you, and one press leads to the front desk. Where nobody watches the screen, pair it instead.

## Without anybody signed in

A paired screen has a key of its own. It sends a scan at its club and shows the answer for members. It opens no list, no member and no other page, and there is no way from it to the front desk.

1. Open **Settings**, **Access and doors**, **Machines** and press **Add a machine**. Choose **Screen at the entrance** and the desk it stands near. This takes a role that can manage doors.
2. On the screen, open the address Harbor shows, such as `https://harbor.example.com/screen`.
3. Type the code. It works once, for 15 minutes.
4. Tick the camera if there is no scanner, try the sounds and press **Pair**.

The screen starts by itself from then on, also after the computer was off. **Machines** shows when it was last seen. If it is lost, open it there and press **Switch off**. Its key stops working at once, and within a minute the screen asks for a new code.

## Troubleshooting

| What you see | What to do |
| --- | --- |
| A loudspeaker with a cross | Press it. After the page was loaded again, a browser is silent until the first scan or press. |
| This browser lets the screen go dark | Switch off the sleep of the screen in the settings of the computer. |
| **Checking** stays for some seconds | Harbor is still asking. Without an answer after ten seconds the screen says **No answer**. |
| The sign in page | The session ended. Sign in again, and open **Scan mode**. |
| **Pair this screen** | The screen was switched off, or the browser forgot it. Make a new code under **Machines**. |
| **Scan again** for everybody | One paired screen takes 120 scans a minute. Wait a moment. |

## Next steps

- [Let somebody in](let-somebody-in.md)
- [Scan with a camera](scan-with-a-camera.md)
