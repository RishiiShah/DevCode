# Guide

## keys

```sh
devcode auth login nim            # hidden prompt, or --with-stdin
devcode auth login nim:work       # a second, named key
devcode auth switch nim:work      # use it (beats the environment variable)
devcode auth login gemini --oauth # Google login in the browser (NO_BROWSER=1 to paste a code)
devcode auth list
devcode auth logout NAME
```

Keys are stored as plaintext files with mode `0600` in the config directory. To use the OS keyring (Keychain, Secret Service), start with `DEVCODE_CREDENTIALS_STORE=auto devcode`. If your login exists only in Keychain, use that variable or log in again.

KeePassXC 2.7.10 on Debian 13 can [crash with `--pw-stdin`](https://github.com/keepassxreboot/keepassxc/issues/13521). Unlock the database before starting DevCode, or enable the tray icon and add `--minimized`.

## config

Project settings live in `.devcode.json`. User settings live in `settings.json` under `DEVCODE_CONFIG_DIR`, then `XDG_CONFIG_HOME/devcode`, then the platform config directory. Project provider settings beat user settings, then `--provider` applies its preset. All fields: [ARCH §7.4](devcode.md#74-configuration-schema-devcodejson).

Custom OpenAI-compatible endpoint: set `base_url`, `api_key_env` and a tool-capable `model` under `provider` in **user** settings. A repo's `.devcode.json` may only use built-in presets.

## modes

| mode | can | result |
| :--- | :--- | :--- |
| `ask` | read and search | answers |
| `plan` | read and search | a plan |
| `build` | edit and run commands | verified by your test command |

Without a test command, changes stay unverified. For a code change, add or update a test, or run a failing test before the edit.

## in the terminal UI

- `@` mentions a file; `Esc` in its list keeps the plain text. `Ctrl-V` attaches a clipboard image. `Ctrl-G` opens your `$EDITOR`.
- `!COMMAND` runs a command yourself (build mode, idle). Its output is not sent to the model.
- `/tree` browses chat branches. `Esc Esc` or `/rewind` goes back to an earlier prompt. `/fork ID` copies a chat.
- `/theme` changes colors ([custom themes](themes.md)). `/vim` turns on Vim keys. `/tools` shows available programs.
- `--plain` is a line-based REPL. `--no-alt-screen` keeps terminal scrollback.
- `DEVCODE_NOTIFY=auto` alerts you when a run finishes or needs approval.

## scripting

`--output jsonl` prints progress records and one final record. It never prompts: resume with `--continue` or `--resume ID`, and pass `--yes` to approve edits. Destructive commands stay denied. `--skip-tests` finishes without fresh tests; it is logged and the result is `unverified`. Direct prompts exit nonzero when they stop early or end unverified ([exit codes](devcode.md#77-headless-execution-dc-018)).

## undo

```sh
devcode rollback               # the latest run
devcode recover SESSION STEP   # get original files back, without overwriting yours
devcode gc --dry-run           # what old checkpoints would be removed
```

Rollback does not cover gitignored files or very large files.

## sandbox

Add to `.devcode.json` and start a new session:

```json
{"sandbox": {"workspace_write": true, "timeout_seconds": 600}}
```

This limits where shell commands can write. macOS uses `sandbox-exec`; Linux needs `bwrap`. On Linux `"linux_unshare_network": true` also cuts off the network. The workspace stays writable and host files stay readable. This does not contain untrusted code.

Shell commands time out after 30 s by default, and the configured test command after 600 s. `timeout_seconds` sets one limit for both. Long-running servers run as managed processes. To approve one exact server command for good, add it to user `settings.json`:

```json
{"approved_processes": {"/absolute/project/path": ["npm run dev"]}}
```

## debugging

`--trace` writes timing and token counts (no file contents) to `~/.local/share/devcode/projects/<folder>-<hash>/trace.jsonl`. `DEVCODE_STREAM=0` turns off streaming. `/status` and `/usage` show the current setup and token use.

## troubleshooting

- **command not found**: add `$HOME/.cargo/bin` to your `PATH`.
- **no model connected**: `/connections` lists, `/connect` adds, `/provider` switches.
- **uninstall**: `curl -fsSL https://raw.githubusercontent.com/RishiiShah/DevCode/main/install.sh | sh -s -- --uninstall`, or `cargo uninstall devcode` if you built from source. Settings and chats stay.
- **go back to the version before an upgrade**: `curl -fsSL https://raw.githubusercontent.com/RishiiShah/DevCode/main/install.sh | sh -s -- --rollback`.
- **two copies**: `which -a devcode` lists them. The first one on your `PATH` runs, so remove the one you do not want.
- **old beta installed with `--root`**: `cargo uninstall --root "$HOME/.local/share/devcode-beta" devcode`, then remove its `PATH` line.
