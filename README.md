# DevCode

A coding agent for your terminal. It reads your repo, proposes edits, runs your tests, and can roll everything back.

It is a beta. It runs on Apple Silicon macOS, Linux (ARM64 and x86_64, glibc) and Windows (x86_64, early support).

## install

```sh
curl -fsSL https://raw.githubusercontent.com/RishiiShah/DevCode/main/install.sh | sh
```

This downloads the release binary, checks its SHA-256, and installs it to `~/.local/bin`. It never uses `sudo` and never edits your shell profile. Run it again to upgrade.

On Linux it needs glibc 2.39 or newer (Ubuntu 24.04, Debian 13) and `libdbus-1-3`. On an older system, build from source.

On Windows, install [Git for Windows](https://git-scm.com/download/win) and run both the command above and `devcode` in Git Bash, because DevCode runs commands through `sh`. Windows support is early: it passes the automated tests, but it has had no manual testing, and OS sandboxing is not available.

### from source

You need [Rust](https://www.rust-lang.org/tools/install) and Git. On macOS also run `xcode-select --install`. On Debian/Ubuntu also run `sudo apt install build-essential git pkg-config libdbus-1-dev`.

```sh
cargo install --locked --git https://github.com/RishiiShah/DevCode.git --tag v0.1.0-beta.7 devcode
```

## quick start

```sh
cd your-project
devcode --profile ask
```

Type `/connect`, pick a provider, paste your key. Then ask something:

```
Where does this project start, and how do I run its tests?
```

`ask` is read-only: no edits, no shell. Your prompts and file contents go to the model provider you pick, which may charge you.

NVIDIA NIM is the default. For another provider, set its API key variable and run `devcode --provider anthropic` (or `openai`, `gemini`, `openrouter`).

## let it edit

Start on a clean git branch, then:

```sh
devcode          # build mode
```

Run `/init` once. It writes `.devcode.json`, with a test command if it can guess one. Check it:

```json
{"verification": {"test_command": "cargo test --locked"}}
```

Now ask for a change. You approve each diff. DevCode calls a change verified only when your tests pass after it. Don't like the result?

```sh
devcode rollback
```

## handy

```sh
devcode "explain the retry logic"           # one prompt, then exit
devcode -c                                  # continue the last chat here
git diff | devcode --profile ask -          # prompt from stdin
devcode --output jsonl --profile ask "..."  # for scripts and CI
```

Inside: `/help` lists everything, `/model` switches models, `Shift+Tab` switches mode, `/exit` quits.

## safety

The approval prompts and command checks catch mistakes. They are **not** a sandbox against hostile code or a hostile repo. You can [restrict shell writes](docs/guide.md#sandbox), but host files stay readable and the network stays open by default.

## more

- [Guide](docs/guide.md): keys, config, sandbox, scripting, troubleshooting
- [Design docs](docs/) and [roadmap](TODO.md), for contributors
- [Report a bug](https://github.com/RishiiShah/DevCode/issues/new). Include OS and `devcode --version`. Leave out keys and private code.

To build a local checkout: `cargo install --locked --path .`

## license

[Apache-2.0](LICENSE). [Third-party notices](devcode-THIRD-PARTY-NOTICES.txt).
