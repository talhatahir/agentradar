# agentradar

A terminal dashboard for the Claude Code sessions running on your machine. You can see at a glance which sessions are working, which are waiting for you and which have finished. It also shows how much context, quota, memory and CPU each session uses.

**It supports Claude Code only, for now.** Other coding agents may come later.

## Themes

Press `t`, move through the list to preview, and press `Enter` to keep one.

<table>
<tr>
<td><img src="docs/themes/default.png" alt="default theme"><br><code>default</code></td>
<td><img src="docs/themes/dracula.png" alt="dracula theme"><br><code>dracula</code></td>
</tr>
<tr>
<td><img src="docs/themes/gruvbox.png" alt="gruvbox theme"><br><code>gruvbox</code></td>
<td><img src="docs/themes/nord.png" alt="nord theme"><br><code>nord</code></td>
</tr>
<tr>
<td><img src="docs/themes/vice.png" alt="vice theme"><br><code>vice</code></td>
<td><img src="docs/themes/kanagawa.png" alt="kanagawa theme"><br><code>kanagawa</code></td>
</tr>
<tr>
<td><img src="docs/themes/ayu.png" alt="ayu theme"><br><code>ayu</code></td>
<td><img src="docs/themes/phosphor.png" alt="phosphor theme"><br><code>phosphor</code></td>
</tr>
</table>

There is also `terminal`, which uses your terminal's own colours.

## It costs no tokens

agentradar never calls the model and never sends anything anywhere. It only reads what Claude Code already makes available on your machine:

- `claude agents --json` for the session list;
- `claude auth status --json` for how you are signed in;
- the status line data Claude Code already sends on every update;
- the system's process list, git files and `lsof`.

It never reads your conversations (transcript files).

## Requirements

- **macOS.** That is the only platform it is built and tested on. Windows is not supported.
- **Claude Code**, a recent version that has `claude agents --json`.
- **Rust**, to build it. Install it from [rustup.rs](https://rustup.rs) if `cargo --version` does not work.
- **Any terminal.** Going to a session's tab (`Enter`, or a click) works in Ghostty, iTerm2, Terminal and WezTerm. In other terminals, and inside tmux, everything else still works. The first time, macOS asks whether agentradar may control that terminal.
- **Claude Desktop sessions** are listed too. `Enter` brings the Claude Desktop app to the front, where you pick the session; there is no documented way to open a given session in it. The desktop app runs no status line, so their context, tokens and model do not show.

## Install

```sh
git clone https://github.com/talhatahir/agentradar.git
cd agentradar
cargo install --path .
```

This puts `agentradar` in `~/.cargo/bin`. If your shell says `command not found`, add that folder to your `PATH`.

Then turn on context, tokens, model and usage limits. They come from Claude Code's status line data, so agentradar needs a copy of it:

```sh
agentradar setup
```

It shows the change and asks before making it (`--dry-run` only shows it). New figures appear in a session the next time its status line updates. Without it you still see each session's status, name, folder, branch, memory, CPU and ports.

To start it:

```sh
agentradar
```

To update later, run `git pull` and `cargo install --path .` again.

### What `setup` changes in your Claude settings

`setup` changes exactly one value, `statusLine.command`, in `~/.claude/settings.json`. Nothing else in the file changes, not even spacing or key order.

- **If you already have a status line,** your command is wrapped. agentradar saves a copy of the data, then passes it to your command unchanged, so your status line looks the same. For example, `bash ~/.claude/statusline-command.sh` becomes:

  ```sh
  /bin/sh -c '"$0" statusline 2>/dev/null || cat' '/home/you/.cargo/bin/agentradar' | eval 'bash ~/.claude/statusline-command.sh'
  ```

- **If you have no status line,** it adds a short one, such as `Demo Large · 12% context`.
- **A backup** of `settings.json` goes to `~/.local/state/agentradar/backup/` first.
- **The saved copies** go to `~/.local/state/agentradar/status/`, one small file per session.
- **If agentradar is deleted,** your status line keeps working. Only the saving stops.

Running `setup` twice is safe. A project's own `.claude/settings.json` that sets its own status line overrides this, and its sessions show no figures.

### Undo

```sh
agentradar uninstall
```

This puts your original status line command back, or removes the one `setup` added. Then delete `~/.local/state/agentradar` if you want the saved data gone too.

## Using it

| Command | What it does |
|---|---|
| `agentradar` | The dashboard |
| `agentradar --demo` | The dashboard with invented sessions |
| `agentradar doctor` | Check every data source and say what is wrong |
| `agentradar setup` / `uninstall` | Turn status line capture on or off (above) |

| Key | What it does |
|---|---|
| `↓` `↑` | Move the selection |
| `g` `G` | First or last session |
| `Enter` or click | Go to that session's tab (Ghostty, iTerm2, Terminal or WezTerm), or bring Claude Desktop to the front |
| `x` | Stop the selected session (asks first) |
| `X` | Stop ports left open by ended sessions (asks first) |
| `d` | Show or hide the detail panel |
| `t` | Choose a theme |
| `b` | Turn the bell on or off |
| `r` | Refresh now |
| `?` | Help |
| `q` or `Esc` | Quit |

While the mouse is on, hold Shift and drag to select text.

### Status

| Status | Meaning |
|---|---|
| `busy` | Working |
| `waiting` | Needs you, for example a permission question. The line under it says what it waits for |
| `done` | Finished a run you have not looked at yet. The line under it says what it did. `Enter` clears it |
| `idle` | Nothing happening |
| anything else | A status word this version does not know, shown as Claude Code gives it (`paused` in the demo) |

Newest sessions are on top, and a row never moves when its status changes.

A session's **name** is the one you gave it (`claude -n` or `/rename`), or else the short title Claude Code writes from your first message. Both come from the status line data, so a session without it, such as one in Claude Desktop, shows its default name: the folder and a short suffix, like `my-app-3f`.

The **bell** rings once when a session becomes `done` or `waiting`. It is your terminal's normal bell, so it works in any terminal, and the terminal's settings decide whether it is a sound, a flash or a notification.

### Usage limits

The second line shows your current (5-hour) and weekly limits. Claude Code reports these for Pro and Max plans only. The arrow says whether you are using them faster or slower than time passes:

- `⇡8%` (yellow or red): 8 points ahead, and the limit may run out before it resets;
- `⇣31%` (green): 31 points behind, with room to spare.

## Config file

Optional, at `~/.config/agentradar/config.toml`. Every line is optional:

```toml
interval = 10       # seconds between reads of the session list, 2 to 3600
theme = "default"   # saved for you when you pick one with t
bell = true         # saved for you when you press b

[panels]
detail = true       # the detail panel
quota = true        # the usage limit bars
ports = true        # the ports column; false means lsof is never run
```

## How light it is

Reading the session list starts the Claude Code CLI, which takes about 0.16 s of CPU. At the default 10-second interval that is about 2% of one core. Everything else adds about 0.2%. That is why a change of status can take up to 10 seconds to show; press `r` to refresh at once.

Built in Rust with [ratatui](https://ratatui.rs).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in agentradar, as defined in the Apache-2.0 license, is dual licensed as above, without any additional terms or conditions.
