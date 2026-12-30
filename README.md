# float

A small Windows tray app that runs [screed](https://github.com/rarrarrarr/screed), a
dashboard for TVs, with no terminals to keep open. While the PC is locked, it takes the
dashboard off the TV. It can turn some Samsung TVs off then too.

It uses about 2 MB of memory (its private working set, measured on Windows 11). Task
Manager shows screed's own two programs separately, as `bun.exe`.

## Setting it up

You need [Rust](https://rustup.rs/), Bun, and a copy of screed that already works,
with a `cast.toml` and a `cast` that has `--stop-with-stdin` and writes
`.cast/status.json`.

1. Copy `float.example.conf` to `float.conf`, and fill in where Bun and screed are.
   Use `bun.exe` itself, not a shim.
2. Stop any copies of screed's `bun start` and `bun run cast`.
3. Run `cargo install-float`.

That builds float, copies it and its settings to `%LOCALAPPDATA%\Programs\float`, starts
it, and has Windows start it whenever you sign in. It needs no admin rights.

- **To change a setting** after that, edit the `float.conf` in that folder, then quit float
  and start it again.
- **To update float**, run `cargo install-float` again. It has the running float
  quit first, and keeps your settings.
- **To stop it starting when you sign in**, run `float.exe --no-start-at-login`.
  `--start-at-login` turns that on again.
- **To remove it**, do that, quit float, and delete the folder.

### Turning the TV off when you lock the PC

This is optional, and works with Samsung TVs from about 2010 to 2013 that are on your
network. Later ones need a different method, which float doesn't have.

1. Find the TV's IP address, in its network settings or your router's list. Have the
   router reserve it, so that it doesn't change.
2. Add it to `float.conf` as `samsung-tv = <its address>`, then quit float and start it again.
3. Lock the PC while the dashboard is on the TV. The first time, the TV asks whether to
   allow float. Allow it with the TV's remote within a minute.

Unlocking the PC casts again, which turns the TV back on if its HDMI-CEC setting is on.
Samsung calls that Anynet+. Sometimes the TV misses it, so float checks 20 seconds after
the dashboard is back. If the TV isn't on the network, float restarts the cast, once. So if
you turn the TV off yourself in that time, float may turn it back on.

float leaves the TV on if the dashboard wasn't up, such as during a video, or in the few
seconds after you unlock the PC. It also does if you pause casting or quit. But it can't
tell if someone has switched the TV to another input with the dashboard still up, so
locking the PC then turns the TV off while they're watching.

## The icon

It's a small TV. Point at it to see why it looks the way it does:

- **Green:** the dashboard is on every TV, as far as cast can tell. A Chromecast doesn't
  say whether its TV is on.
- **Empty:** it isn't, but nothing is wrong. Casting is off or just starting, a TV is in
  use, or it's screed's quiet hours.
- **Red with a "!":** something is wrong. For example, cast can't find a Chromecast, or the
  server has stopped.

Its menu has:

- **Open Glance** opens the dashboard in your browser.
- **Cast now** resumes casting if it's paused, and otherwise restarts it. It replaces
  whatever is on your TVs, even a video. Casts that start any other way wait until a TV is
  idle.
- **Pause casting** lasts until you resume it, even if you lock the PC or restart float.
- **Open logs** opens screed's logs.
- **Quit** takes the dashboard off the TV, then stops the server. This usually takes a
  second or two, but can take longer if a cast was just starting.

## What it does

- **Locking** the PC stops cast. **Unlocking** starts it again, even in screed's quiet
  hours. The server keeps running, so its charts have no gaps.
- **If float knows your Samsung TV**, locking the PC also turns it off, once the dashboard is
  off it. If the TV is still off soon after you unlock the PC, float casts once more.
- **If the server crashes**, float restarts it, waiting longer each time, up to 5 minutes.
  Unlocking the PC or picking Cast now restarts it right away.
- **If the server freezes**, float restarts it. It checks once a minute, and gives up on the
  server after three misses in a row. The dashboard stays on the TV meanwhile.
- **If the server doesn't answer** within 30 seconds, the icon says so. float keeps asking,
  and starts cast once it does.
- **If cast exits by itself**, float leaves it off until you unlock the PC or pick Cast
  now, so that it can't turn the TV on at night.
- **If the server's port is in use**, float says so and tries again at the next unlock or
  Cast now. Another copy of the server is the likely reason.
- **If cast won't stop**, float kills it after 90 seconds. The icon then says that the TV may
  still show the dashboard, until the next cast replaces it.
- **If float crashes or is killed**, the server stops with it, and cast takes the
  dashboard off the TV first. Ending the whole process tree kills cast too, which leaves
  the dashboard on the TV.

float writes what it does to `float.log`, next to `float.conf`. The log can name your TVs
and what's on them, so read it before sharing it.

## Working on it

Run `cargo fmt`, `cargo clippy --all-targets` and `cargo test`. Some of the tests run
float itself with toy programs in place of screed's, so its icons show up in the taskbar
for a few seconds. They don't touch the TV, or the float you're using.

You can also run `target\release\float.exe` without installing it, after quitting the one
that's running. It looks for `float.conf` in its own folder, then in each folder above it.
