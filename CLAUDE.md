# float

A Windows tray app, in Rust, that runs the two programs of
[screed](https://github.com/rarrarrarr/screed): `server`, and `cast`, which puts a
dashboard on a TV. See `README.md` for what it does and how to run it.

## Ground rules

- **Every change goes through a pull request.** GitHub refuses pushes to `main`. Start a
  branch from an up-to-date `main` before editing.
- **Ask before adding a crate**, and keep them few. Look up versions. `windows-sys` is
  held at the newest version `tray-icon` accepts, so that there's only one copy.
- **This repo is public.** Keep the user's TV, home setup and folder paths out of code,
  docs and commits. Paths go in `float.conf`, which git ignores, and notes about the
  user's own setup in `CLAUDE.local.md`, which it ignores too.
- **Don't change screed from here.** float runs whatever is checked out there.
- **Never kill cast to stop it.** That leaves the page on the TV. Close its input, and
  wait. The only exception is after 90 seconds.
- Memory on the user's PC is tight, which is why this is in Rust.

## How it fits together

- `control.rs` decides everything: it takes an `Event` and returns `Action`s. It has no
  Windows code, so change behavior there, with a test.
- `app.rs` carries the actions out. `windows.rs` has the hidden window, and turns
  Windows messages into events. `process.rs` starts and watches programs, and `tray.rs`
  has the icon and menu.
- One thread does all the work. Other threads only wait for something, then post a
  message to the window.
- Windows can call the window while the app is busy, so `deliver` in `windows.rs` queues
  messages. Don't borrow the app anywhere else.

## Easy to break

- The server is in a job that Windows kills along with float. Cast must stay out of
  it, because it has to outlive a killed float to clean up the TV.
- Cast that exits by itself isn't restarted until someone unlocks the PC or picks Cast
  now. A fresh cast ignores screed's quiet hours, so it could turn the TV on at night.
- `cast.pid` lets a new float wait for the cast of one that was killed. Two casts at
  once would fight over the TV and port 4399.
- The 90 seconds are counted in timer ticks, not by a clock, so that sleep doesn't
  use them up.
- Use `CREATE_NO_WINDOW`, not `DETACHED_PROCESS`. The server runs `git` and `gh`, which
  would open windows if they had no hidden console to share.
- The window is a normal one that's never shown. Message-only windows aren't told about
  sign-outs or new taskbars.

## Checking a change

- Run `cargo fmt`, `cargo clippy --all-targets` and `cargo test`. GitHub runs all three
  on every pull request, where lint warnings fail too, and scans the code with CodeQL.
- `cargo build --release` fails while float is running from `target\release`. Quit it
  from its menu first, and never kill the user's copy.
- To try it without the TV, put a copy of `float.exe` in a temporary folder, with a
  `float.conf` that has another `port` and a toy `screed` folder. The toy needs a
  `src/server/server.ts` that answers on `PORT`, and a `src/cast/cast.ts` that handles
  `--stop-with-stdin`. Only one float can run at a time.
- `float.log` shows each event and what float did about it.
