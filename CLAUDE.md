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
  has the icon and menu. `install.rs` is only for `--install`.
- `status.rs` reads `.cast/status.json` in screed's folder, where cast says how each TV is
  doing. screed's README describes it. float deletes it before starting cast, because a
  killed one leaves its last status behind.
- `tv.rs` turns a Samsung TV off, by pressing a button on its network remote. This is in
  float because only float knows that the PC was locked. To screed, every stop is the same.
  It can also tell if the TV is on, but only the Chromecast turns it on, by starting a cast.
- `icon.rs` draws the icon. `build.rs` uses it too, and writes the resource file that gives
  `float.exe` its icon and version details. So `icon.rs` can't use the rest of float.
- One thread does all the work. Other threads only wait for something, then post a
  message to the window.
- Windows can call the window while the app is busy, so `deliver` in `windows.rs` queues
  messages. Don't borrow the app anywhere else.

## Easy to break

- The server is in a job that Windows kills along with float. Cast must stay out of
  it, because it has to outlive a killed float to clean up the TV.
- Cast that exits by itself isn't restarted until someone unlocks the PC or picks Cast
  now. A fresh cast ignores screed's quiet hours, so it could turn the TV on at night.
- Only Cast now may replace what's on the TV, by starting cast with `--take-over`. Every other
  start has to leave a video alone. If that cast can't start soon, the click no longer counts.
- `cast.pid` lets a new float wait for the cast of one that was killed. Two casts at
  once would fight over the TV and port 4399.
- The TV is turned off only after cast has exited, only if the PC is still locked, and only
  if the page was up. Otherwise it could turn off a video that someone is watching. A TV that
  asks for permission can take a minute, so `tv_wanted` calls it off if cast starts again.
- A TV can miss the Chromecast turning it on, so float checks, and restarts cast if it's off.
  It does this only if float turned the TV off, and only once, or an unplugged TV would make
  it restart cast forever. A TV that was just turned off may still answer, so don't check early.
- The 90 seconds are counted in timer ticks, not by a clock, so that sleep doesn't
  use them up.
- Use `CREATE_NO_WINDOW`, not `DETACHED_PROCESS`. The server runs `git` and `gh`, which
  would open windows if they had no hidden console to share.
- `GetSystemMetrics` goes by the screen's scale when float started. For sizes now, use
  `GetSystemMetricsForDpi` with the taskbar's DPI.
- The window is a normal one that's never shown. Message-only windows aren't told about
  sign-outs or new taskbars.

## Checking a change

- Run `cargo fmt`, `cargo clippy --all-targets` and `cargo test`. GitHub runs all three
  on every pull request, where lint warnings fail too, and scans the code with CodeQL.
- The user's float is in `%LOCALAPPDATA%\Programs\float`, with its own `float.conf` and
  `float.log`. `cargo install-float` updates it, which takes the page off the TV for
  a moment, so ask first. Never kill it.
- `tests/programs.rs` runs the real `float.exe` with toy programs, which the test program
  plays itself. Add a test there for anything about starting, stopping or killing. Wait for
  something to happen, never for a length of time, because GitHub's PCs are slow.
- Those tests can run next to the user's float, because each has its own folder, port and
  `FLOAT_TEST`. That names its window, its only-one lock and its login entry, so a test
  can't reach the real ones. Keep it that way.
- `float.log` shows each event and what float did about it.
