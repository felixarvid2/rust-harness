# Loriner

**English** · [Svenska](README.sv.md)

An AI agent for Linux, written in Rust, with an app of its own. You choose a folder and a model; the agent reads, writes and runs commands there, and asks before anything is changed. You can also have standing agents, with tasks and times of their own, that work while you do other things.

*A loriner is the smith who makes the metal parts of a harness.*

![A conversation where the agent has changed a file and asks to run the tests](docs/loriner.png)

![An agent's page, with what it has done and a question that waits for an answer](docs/agents.png)

![A group's board, where several agents work at the same time](docs/groups.png)

![An agent's browser, which the user has taken over to sign in](docs/browser.png)

*The pictures were taken with a pretend model; the change and the commands are real.*

- **Sign in in the browser** with your Claude, ChatGPT (Codex) or Google (Antigravity) account.
- **API keys** for DeepSeek, OpenCode, OpenScale, OpenRouter, Anthropic, OpenAI, Gemini, Grok, Mistral, Kimi, GLM, Qwen, MiniMax, Groq and more, or an address of your own that speaks the OpenAI, Anthropic or Gemini protocol.
- **Models on your own computer**: Ollama, LM Studio, llama-server.
- **Standing agents** with a name, instructions, a memory, skills and routines.
- **Groups of agents** that share a board and a chat, and work at the same time. They can also be reached from Linear.
- **A browser** for the agents, which you can watch and take over.
- **Web search** for the agents, with a key for Brave, Tavily or Exa, or a SearXNG of your own.
- **Gmail** for the agents: search, read, sort, write drafts and send.
- **The system agent and the local model** of the [LFS build](https://github.com/felixarvid2/LFS), when the app runs there.
- **Go back** to an earlier question, with the files or without, or branch off from any answer.
- **Tell it something while it works**, and it gets to know at its next step.
- **Git in the window**: see what is changed, commit, and let a conversation have a working copy of its own.
- **Search** all conversations, **`@file`** and **`/prompts`** as you write, and skills.
- A plan, changed files with undo, MCP servers, pictures, effort, what it has cost, and several conversations at a time.
- The same engine in the terminal: `loriner run "…"`.
- In English and Swedish. The language follows the computer, and can be changed under *Settings → General*.

## Install

On Pop!_OS and Ubuntu 24.04, Debian 13, and later: download the `.deb` from [the releases](https://github.com/felixarvid2/rust-harness/releases/latest), and in the folder it is in:

```bash
sudo apt install ./loriner_*_amd64.deb
```

In the LFS build: `sudo lpkg install loriner`.

### From the source

Rust 1.93 or later and `libxkbcommon` are needed.

```bash
cargo build --release --locked
```

```bash
sudo install -Dm755 target/release/loriner /usr/local/bin/loriner
sudo install -Dm644 crates/app/data/io.github.felixarvid2.Loriner.desktop -t /usr/local/share/applications
sudo install -Dm644 crates/app/data/io.github.felixarvid2.Loriner.metainfo.xml -t /usr/local/share/metainfo
sudo install -Dm644 crates/app/data/io.github.felixarvid2.Loriner.svg -t /usr/local/share/icons/hicolor/scalable/apps
```

`tools/deb.sh` makes the `.deb`, in `target/deb`.

The app uses COSMIC's toolkit and follows the desktop's theme. It runs under Wayland and X11 (which needs `libxkbcommon-x11`). The window is drawn by the processor, so the graphics card can sleep.

## Accounts

| Account | Sign in with | The program that does it |
|---|---|---|
| Claude | Pro, Max, Team or Enterprise | [`claude`](https://code.claude.com/docs) |
| ChatGPT | your ChatGPT account | [`codex`](https://developers.openai.com/codex) |
| Google | your Google account | [`agy`](https://antigravity.google) (Antigravity) |

Signing in is done by the maker's own, unchanged program, which also answers in the conversation. Loriner starts the program, opens the page in the browser and draws what is said. This is on purpose: the makers do not allow other apps to use the accounts' sign-in directly. If the program is missing, a button shows and runs the maker's install command.

With an API key none of the programs are needed; Loriner then does everything itself.

## What the agent may do

| Mode | |
|---|---|
| Ask first | asks before anything is changed or run |
| Edit files | edits in the folder, asks about commands |
| On its own | does everything without asking |
| Plan | reads and plans, changes nothing |

Commands run as you, without a sandbox. Read what the question says before you answer, and use *On its own* only where a mistake does no harm.

## The conversation

**While it works** you can write on. An agent with an API key, and Codex, gets it at its next step; the others when they are done.

**Go back** with the arrow beside a question. It is put where you write, so that you can ask in another way. The files that have been changed since then can go back too, whoever changed them: what the agent's tools have written always, and in a git project also what its commands have done. Files that git ignores, or over 1 MB, are only known if the agent's tools wrote them. Nothing is lost until you send something new. The branch sign under an answer makes a new conversation from there.

**`@`** finds a file in the folder. **`/`** finds a prompt that is saved: `/review`, `/init`, or your own, as `NAME.md` in `.loriner/prompts` in the project or in `~/.config/loriner/prompts`. Those in `.claude/commands` are found too. `$ARGUMENTS` is what you write after the name.

**Skills** are instructions for certain tasks, as `NAME/SKILL.md` in `.agents/skills` or `.claude/skills` in the project, or in `~/.config/loriner/skills`. The agent sees a line about each, and reads the whole when it is of use.

**Changes** (the branch sign at the top, in a git project) shows what is not committed. Choose the files, write what they do, and commit.

**A working copy of its own**, in the folder menu of a new conversation, lets it work on a branch in a folder beside yours, so that several can change the same project at once. *Bring home and finish* merges it into the branch you were on. If the two do not fit together, nothing is merged and you are told. The conversation goes on in your folder. What git ignores in the copy goes with it, and is listed first.

A project that names programs of its own in its git settings, other than git-lfs, is not looked through: git would run them.

Under the dots beside a conversation you can rename it, pin it at the top, copy it or save it as Markdown. What the models have read, written and cost is under *Settings → Usage*.

## Standing agents

Under *Agents* in the list you make one from a template – one that reads the news, one that keeps an eye on the computer, one that builds and tests a project, one that follows a subject – or from nothing. Each has:

- **Routines**: "daily 07:00", "weekdays 8:30", "every 30m", a date, or cron. It can also wake by itself to see what is useful to do.
- **A memory** of at most 6000 characters, which it keeps itself and reads every time. You can read and change it.
- **Skills**: what it has learnt to do, as `SKILL.md` files. Your own, for every agent, go in `~/.config/loriner/skills/NAME/SKILL.md`.
- **A folder**, a model and permissions of its own.

Every waking is a new conversation, which you can open and go on with. If it has nothing to tell, it is silent. Otherwise you get a notification. If it wants to do something that it may not, it asks, in the window and in the notification, and waits for you for up to twelve hours. *Always allow* is saved as a rule that you can take away again.

This keeps them in check: at most 24 times a day, 30 minutes each time, and if you like an amount of money a day; three failures in a row pause the agent; messages between agents are off to begin with, and go through at most four; and changes to Loriner's own settings, theirs or another agent's, always need your yes unless you have chosen *On its own*. Nobody watches while they work, and what they read on the net may try to fool them. So let them ask, and give them only what they need.

They work for as long as the window is open. *Work also when the window is closed* starts a small service in your own systemd. In the terminal:

```bash
loriner agents new keeper
```

```bash
loriner agents run system-keeper "Why does the computer start slowly?"
```

`loriner agents help` shows the rest. `loriner agents tell` is for scripts, when something other than the clock is to wake an agent.

## Groups

Under *Groups* several agents work together. There are two templates, a team that builds and one that looks things up, or you choose the members yourself. A group has:

- **A board** with issues. Write what is to be done and give it to one of them, or to the one who leads, who may split it into parts and hand them out. An issue can wait for another. What is finished lands under *In review*, for you.
- **A chat**, and a thread on each issue. `@name` wakes the one you mean, and they can call each other the same way.
- **A folder** that they share. In a git project each issue gets a branch and a worktree of its own, so that many can change the code at once. Nothing is merged by itself.

At most six agents work at the same time; `together` in `config.toml` changes that. A group rests after 40 runs without a word from you, and then there is a button to go on. What each member may do is set on that agent, and its questions show on the board too. Many agents cost many times as much as one.

```bash
loriner groups new build -C ~/src/my-project
```

```bash
loriner groups add BUIL "Add a dark theme"
```

`loriner groups help` shows the rest.

### From Linear

An agent can be an app of its own in your [Linear](https://linear.app/developers/agents) workspace, with its own name and `@`. What is delegated to it there, or where it is mentioned, becomes an issue on the board here, and the answer is written in Linear. You need to be an admin of the workspace:

1. Under the group's *Settings → Linear*, choose *Connect* by the agent, and make the app in Linear. Give it the agent's name and picture, and turn on *Client credentials*.
2. Paste its Client ID and Client secret.

Loriner asks Linear for news every fifteen seconds, since a computer at home has no address that Linear can call. So it answers only while the window or the service is running. Everyone in the workspace who can delegate to the agent can give it work on your computer: let it ask before it does something.

## The browser

An agent has a browser of its own for pages that need JavaScript, a login or a click. It needs Chromium, Chrome, Brave or Edge on the computer (not as a snap, which may not read the profile), runs without a window, and is started when it is needed. The globe shows what is on its screen. With *Take over* you use it yourself, to sign in or to get past something, and the agent waits until you hand it back.

- It never uses your own browser's profile. Each agent has one of its own and the conversations share one; what you sign in to stays there.
- It asks before it is used, with every step in the question. *Always allow*, or the switch in the agent's settings, is for all pages, also those where it is signed in. What a page says may try to fool it.
- No port is opened: only programs that run as you can reach it.
- An agent that answers through Claude's, Codex's or Google's program gets the browser when that switch is on. Ordinary conversations with those programs have only what the program itself has.

`browser` in `config.toml` chooses the program, or `"off"`. Some sites turn away browsers without a window.

## Web search

Claude, Codex and Google's program search with their own. For models with an API key, choose a service under *Settings → Tools*: Brave Search, Tavily or Exa with a key, or the address of a [SearXNG](https://docs.searxng.org) that has `json` among `search.formats`. Without one the agents have no such tool, but can still fetch pages. They do not ask before they search, and what they search for is sent to the service. `search` in `config.toml` chooses between several, or `"off"`.

## Gmail

With [Himalaya](https://github.com/pimalaya/himalaya) the agents can search, read and sort your mail, save attachments, write drafts and send. To connect:

1. Open *Settings → Mail*. If Himalaya 3 is missing, a button shows and runs the installation.
2. Make an [app password](https://myaccount.google.com/apppasswords) at Google. 2-Step Verification has to be on, and some accounts from work or school may not make any.
3. Type the address and the app password. Loriner signs in before anything is saved.

Then ask for what you want, or give an agent a routine, such as “every 30 minutes: go through the unread, draft replies, and tell me only about what is urgent”.

- The agent asks before it uses the mail. *Always allow*, or the switch in the agent's settings, is for reading, sorting and writing drafts. To throw away is to move to the trash.
- Before a letter is sent you see all of it, with those who really get it. *Always allow* is for one recipient at a time and never for letters with attachments. The mode *On its own* sends without asking.
- What the agent reads is sent to the model you have chosen, and what a letter says may try to fool it. Think twice before the same agent may both read the mail and use the internet without asking.
- An agent that answers through Claude's, Codex's or Google's program gets the mail when the switch is on. It cannot wait for an answer, so letters to others than those you have added become drafts.

In the terminal: `loriner mail add ADDRESS`. Another server than Gmail's, if it takes a password, is set in `config.toml`:

```toml
[mail."me@example.org"]
name = "My Name"
imap = "imaps://imap.example.org:993"
smtp = "smtps://smtp.example.org:465"
```

## In the LFS build

Where `/etc/ai/agent.toml` exists, *The computer's own AI* is in the settings:

- **The system agent**: goose, with its own tools and its own questions through polkit. Loriner talks to it over ACP, as the applet in the panel does.
- **The local model**: llama-server, on the port in `[local]`. It is started with `sudo ai-local on`.
- **Let every model look at the system**: the build's MCP servers for services, packages, network and hardware, for reading only. Off to begin with, since what is read is sent to the provider you have chosen.

## The terminal

```bash
loriner key deepseek
```

```bash
loriner run -m deepseek/deepseek-v4-pro "What does the project do?"
```

```bash
loriner run -c "And how is it tested?"
```

`-c` goes on with the folder's latest conversation, and `loriner find WORDS` searches them all. `loriner --help` shows the rest. Questions about permission are answered in the terminal; without one they are denied, unless `--mode` says otherwise.

## Shortcuts

| | |
|---|---|
| Enter / Shift+Enter | send / new line |
| Ctrl N | new conversation |
| Ctrl F | search all conversations |
| `@` / `/` | a file / a saved prompt |
| Ctrl K | change the model |
| Ctrl B | the list of conversations |
| Ctrl , | settings |
| Ctrl Y / Ctrl D | allow / deny |
| Ctrl V | paste text or a picture |
| Esc | close, or stop the agent |

## Files

| | |
|---|---|
| `~/.config/loriner/config.toml` | settings, providers of your own, MCP servers |
| `~/.local/share/loriner/keys.json` | the API keys, Linear's secrets and the app passwords, in plain text but readable only by you |
| `~/.config/loriner/prompts/`, `skills/` | your own prompts and skills |
| `~/.local/share/loriner/sessions/` | the conversations |
| `~/.local/share/loriner/copies/` | the conversations' own working copies |
| `~/.local/share/loriner/agents/` | the agents: `agent.toml`, `memory.md`, `skills/`, `files/` and `browser/` for each |
| `~/.local/share/loriner/groups/` | the groups, with their boards |
| `~/.local/share/loriner/browser/` | the conversations' browser |
| `~/.local/share/loriner/mail/` | Himalaya's settings, without passwords |
| `~/.cache/loriner/downloads/`, `mail/` | what the browsers have downloaded, and saved attachments |

Keys are also read from the environment (`DEEPSEEK_API_KEY` and so on). An `AGENTS.md` or `CLAUDE.md` in the folder goes along as instructions.

## The code

`crates/core` is the engine without a window: providers, protocols, the agent loop, tools, the other programs' protocols, the standing agents with their groups and Linear (`bots`), the browser (`browser`) and the mail (`mail`). `crates/app` is the window and the command line. `tools/fake_llm.py` is a pretend model to try things with, without a network and without cost.

```bash
cargo test --workspace
```

The browser's test needs a Chromium, and does nothing without one.

`vendor/iced_tiny_skia` is the part of COSMIC's toolkit that draws the window, made faster, and `vendor/sctk-adwaita` stands in for a title bar that is never shown. Their READMEs tell what is changed.

### Is it any good?

`tools/eval/run.py` gives real models eighteen small jobs, such as finding a bug, renaming through a project or getting something out of a long log, and checks what they did. It runs their commands in a box (`bubblewrap`), and costs what the models cost. Two versions can be compared:

```bash
python3 tools/eval/run.py -m deepseek/deepseek-v4.1-flash -o new.jsonl
```

```bash
python3 tools/eval/run.py --show old.jsonl new.jsonl
```

The engine is made for strong models, and leaves the work to them. It has a short instruction and nine tools, and one more each for searching the web, the browser and the mail, does not correct, comment on or remind of anything, and the model has the last word. What it does see to:

- Your files and your computer: what needs your yes, and that a file is not written over unread.
- That each provider gets the conversation the way it wants it.
- Room: when the conversation gets too long, old bulky results go first, and only then is it summed up.

The speed of the engine, without a model:

```bash
cargo run --release -p loriner-core --example speed
```

A release: raise the version in `Cargo.toml` and tell what is new in `docs/releases/vX.Y.Z.md`. When both are merged to `main`, the `.deb` is built and published.

Licence: MIT.
