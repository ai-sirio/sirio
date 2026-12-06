<p align="center">
  <a href="https://sirioai.app"><img src="assets/sirio-logo.png" width="112" alt="Sirio logo" /></a>
</p>

<h1 align="center">Sirio</h1>

<p align="center">
  <a href="https://github.com/ai-sirio/sirio/stargazers"><img src="https://img.shields.io/github/stars/ai-sirio/sirio?style=flat-square&label=%E2%98%85&color=4c71f2" alt="GitHub stars" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-lightgrey?style=flat-square" alt="MIT license" /></a>
  <img src="https://img.shields.io/badge/macOS%20%7C%20Linux%20%7C%20Windows-4493F8?style=flat-square" alt="Runs on macOS, Linux and Windows" />
  <img src="https://img.shields.io/badge/Rust%20%2B%20gpui-orange?style=flat-square&logo=rust&logoColor=white" alt="Built in Rust on gpui" />
  <a href="https://www.linkedin.com/in/enzo-palmisano-b16363147/"><img src="https://img.shields.io/badge/LinkedIn-0077B5?style=flat-square&logo=linkedin&logoColor=white" alt="Enzo Palmisano on LinkedIn" /></a>
</p>

<p align="center">
  <a href="https://www.producthunt.com/products/sirio-2?embed=true&amp;utm_source=badge-featured&amp;utm_medium=badge&amp;utm_campaign=badge-sirio-2" target="_blank" rel="noopener noreferrer"><picture><source media="(prefers-color-scheme: dark)" srcset="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1314575&amp;theme=dark&amp;t=1794518018220" /><img alt="Sirio - Every coding agent. One native window | Product Hunt" width="250" height="54" src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1314575&amp;theme=light&amp;t=1794517977101" /></picture></a>
</p>

<p align="center">
  <strong>Every coding agent. One native window.</strong><br/>
  Run Claude Code, Codex, OpenCode, Pi and Oh-My-Pi side by side: one sidebar for every project and session,<br/>
  terminals and chats in every git worktree, one glance at who needs you.
</p>

<h3 align="center">
  <a href="https://sirioai.app"><ins>sirioai.app</ins></a>
  &nbsp;·&nbsp; <a href="https://sirioai.app/docs/get-started/what-sirio-is">Docs</a>
  &nbsp;·&nbsp; <a href="https://sirioai.app/changelog">Changelog</a>
</h3>

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/hero.png" />
    <img src="assets/readme/sirio-promo.gif" alt="A short tour of Sirio in five chapters: Sessions, one sidebar with every session and its live status, an unread worktree and the bell; Chat, Pi and OpenCode in split terminals beside a Claude Code chat, then a chat that runs a ! shell command and another whose permission request waits above the composer; Context, what fills the context and a trace of every call; Editor, a file's errors next to the agent, find in a file, and an edit Claude Code proposes from the terminal; and Change requests, a pull request read in Sirio and its fixes handed to an agent" width="960" />
  </picture>
</p>

## Features

<table>
<tr>
<td width="50%" valign="middle">

### One sidebar, every worktree

Each project lists its git worktrees, one row per branch, sorted by who needs you. Agents appear under the worktree they run in with a live status dot — running, idle, waiting for input — and selecting a row switches the centre column while the terminals underneath keep running. A Sessions tab lists every agent session across your projects, most recent first, and carries a badge when one needs you. A chat you close waits under Closed, ready to reopen.

[Docs →](https://sirioai.app/docs/workspace/sidebar)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/workspace/sidebar"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-sidebar.png" /><img src="assets/readme/feature-sidebar.gif" alt="Sirio's window zooming onto the sidebar of the orbit project, with its worktrees main, fix/login-redirect and feat/rate-limit, the agents open in main and feat/rate-limit, and the unread mark on feat/rate-limit" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### A real terminal, split any way

Terminal panes on [libghostty-vt](https://github.com/ghostty-org/ghostty), the VT core behind Ghostty, with tabs and recursive splits per worktree. The centre holds two panes: drag a terminal or a chat across, use its right-click menu, or press `Ctrl+Shift+M`, and it keeps running. A scrollbar follows the scrollback. Terminals run in a [background host](https://sirioai.app/docs/workspace/tray#terminals-that-outlive-the-app), so an agent keeps running through Quit, a crash or an update, and the next launch reattaches it with its scrollback.

[Docs →](https://sirioai.app/docs/workspace/tabs)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/workspace/tabs"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-terminal.png" /><img src="assets/readme/feature-terminal.gif" alt="Pi over OpenCode in a split terminal beside a native Claude Code chat, zooming onto OpenCode's pane" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Chat natively

Run an agent in a chat tab instead of a terminal. Claude Code speaks its own protocol when your `claude` is new enough, and the others speak ACP, so a chat carries the agent's real tool calls, permissions and plan approvals. When the agent asks something, the question opens in a panel above the composer: move with the arrows, pick with Enter or its number.

[Docs →](https://sirioai.app/docs/agents/chats)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/agents/chats"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-chat.png" /><img src="assets/readme/feature-chat.gif" alt="Sirio's window zooming onto a Claude Code chat whose permission request for PLAN.md waits above the composer, with Allow, Always allow and Reject" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### See the session beside the chat

The button after a chat's composer opens a column of cards beside it: Environment, what fills the Context window, the Connectors of the Claude session, a Trace of the current turn, and the Change request of the chat's branch. Trace draws one lane per agent on a shared time axis, subagents included, and follows background agents until they finish, with the cost reading as a floor until the last one is done.

[Docs →](https://sirioai.app/docs/agents/chats#the-session-panel)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/agents/chats#the-session-panel"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-session-panel.png" /><img src="assets/readme/feature-session-panel.gif" alt="Sirio's window zooming onto the session panel beside a Claude Code chat, on its Trace card, with one lane for Claude Code and one for each of three subagents" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Markdown that keeps up with your agents

Click a `.md` link in the terminal, drag a file in, or press `Ctrl+O`: it opens in a tab as a rendered preview or in code mode, and reloads live while an agent is still writing to it. The preview reads a README's HTML and draws Mermaid diagrams in place, and PlantUML diagrams with the `plantuml` on your `PATH`.

[Docs →](https://sirioai.app/docs/editor/markdown-preview)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/editor/markdown-preview"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-markdown.png" /><img src="assets/readme/feature-markdown.gif" alt="Sirio's window zooming onto PLAN.md rendered in a tab, with its checklist and a flow diagram from Request to 429 + Retry-After" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### An editor next to the agent

A file an agent names in a chat opens in the editor with a click, at the line it names. The editor marks added, changed and removed lines in the gutter, finds and replaces in a bar above the code, shows a breadcrumb of the path and the symbols around the cursor, and colours twenty-three languages. A drawer under the code lists the language servers' Problems across the worktree and searches its files, and their findings are underlined in the code.

[Docs →](https://sirioai.app/docs/editor/overview)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/editor/overview"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-editor.png" /><img src="assets/readme/feature-editor.gif" alt="Sirio's window zooming onto the editor, with two tabs, a breadcrumb and the code of rates.ts, where a red squiggle and an error mark flag line 8" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Review what the agent changed

A git-status-aware Changes surface for every worktree: stage, unstage, discard, and open a path-specific diff tab — without leaving the window or the agent's terminal.

[Docs →](https://sirioai.app/docs/workspace/right-panel)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/workspace/right-panel"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-changes.png" /><img src="assets/readme/feature-changes.gif" alt="Sirio's window zooming onto the Changes surface, with PLAN.md open to its diff and Discard and Stage beside it, and README.md changed below" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Pull requests, start to finish

Your pull and merge requests from github.com, GitHub Enterprise Server, gitlab.com and self-managed GitLab sit in the right panel: this worktree's own on top, then Mine, To review, All open and Closed & merged. Open one in a tab to read its conversation, commits, checks and diff, then comment, review with threads on the diff, merge from a bar that says what blocks it, re-run CI and read a job's log, open its branch in a worktree, or hand it to an agent with Hand off. Sirio signs in with the `gh` or `glab` you already use, or a token, and a token with write access lets it act.

[Docs →](https://sirioai.app/docs/workspace/pull-requests)

</td>
<td width="50%">
  <a href="https://sirioai.app/docs/workspace/pull-requests"><picture><source media="(prefers-reduced-motion: reduce)" srcset="assets/readme/feature-pull-requests.png" /><img src="assets/readme/feature-pull-requests.gif" alt="Sirio's window zooming onto a pull request of ai-sirio/sirio-demo open on its Files tab, with the merge bar blocked by a failing check and a review thread on src/session.ts offering Reply and Fix with agent" width="100%" /></picture></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Agents drive Sirio too

`sirioctl` talks to Sirio over its control socket: run an agent in a background panel, wait for it to exit, read what it printed, or split the window you are looking at with `sirioctl pane split`. `sirioctl surface` opens and reads Changes, Settings, pull requests and every open tab. It is also how agent lifecycle hooks report status back, and the [`skills/sirio`](skills/sirio/SKILL.md) skill that Install Skill in Settings writes for Claude Code, Codex, Pi, OpenCode and Oh-My-Pi teaches them to use it.

[Docs →](https://sirioai.app/docs/sirioctl/overview)

</td>
<td width="50%">

```bash
WORKER=$(sirioctl panel create \
  --cmd "claude -p 'Implement the parser change'")
sirioctl panel wait --id "$WORKER"
sirioctl panel read --id "$WORKER"
sirioctl panel close --id "$WORKER"
```

</td>
</tr>
</table>

**Also in the box:**

- **[Embedded browser](https://sirioai.app/docs/workspace/surfaces)** — a native web view beside the terminal, for previewing a dev server without leaving the window.
- **[Tray roster](https://sirioai.app/docs/workspace/tray)** — a tray icon that switches to an attention mark when an agent needs input, and a menu with a row for each worktree whose agent is running, waiting, done or failed; click to land in the right worktree, even with the window closed on macOS and Linux.
- **Desktop notifications** — a heads-up when an agent finishes or stalls.
- **Sessions that survive restarts** — SQLite-backed: reopen Sirio and your projects, worktrees and tabs are back, each tab in the pane you left it in, and a closed chat stays ready to reopen.
- **Usage at a glance** — Claude, Codex, OpenCode Go and Ollama Cloud usage in the status bar.
- **Select and copy** — text in Settings, dialogs, diffs, Markdown previews and tool output selects with the mouse and copies with `Ctrl+C`, or `Cmd+C` on macOS.
- **[Onice](https://sirioai.app/docs/settings/appearance)** — a base colour with no hue whose dark mode starts at pure black, beside Neutral and the rest.
- **[macOS permissions](https://sirioai.app/docs/settings/permissions)** — Settings → Permissions shows each permission's real state and asks for the ones you choose.
- **[Signed updates](https://sirioai.app/docs/settings/updates)** — Ed25519-signed release manifests, verified before anything touches the install.

**Deliberately not doing:** remote SSH, mobile relay, scheduling. Sirio is a terminal and agent hub, not an IDE.

---

## Supported Agents

Five adapters, each aware of its CLI's lifecycle — startup banners, resume flags, exit signals, title conventions.

<p>
  <a href="https://docs.anthropic.com/claude/docs/claude-code"><kbd><img src="https://www.google.com/s2/favicons?domain=docs.anthropic.com&sz=64" alt="Claude Code logo" width="16" valign="middle" /> Claude Code</kbd></a>&nbsp;
  <a href="https://github.com/openai/codex"><kbd><img src="https://www.google.com/s2/favicons?domain=openai.com&sz=64" alt="Codex logo" width="16" valign="middle" /> Codex</kbd></a>&nbsp;
  <a href="https://opencode.ai/docs/cli/"><kbd><img src="https://www.google.com/s2/favicons?domain=opencode.ai&sz=64" alt="OpenCode logo" width="16" valign="middle" /> OpenCode</kbd></a>&nbsp;
  <a href="https://pi.dev"><kbd><img src="https://www.google.com/s2/favicons?domain=pi.dev&sz=64" alt="Pi logo" width="16" valign="middle" /> Pi</kbd></a>&nbsp;
  <a href="https://omp.sh"><kbd><img src="https://www.google.com/s2/favicons?domain=omp.sh&sz=64" alt="Oh-My-Pi logo" width="16" valign="middle" /> Oh-My-Pi</kbd></a>
</p>

[How adapters work →](https://sirioai.app/docs/agents/adapters)

---

## Install

Sirio is pre-release. Every tagged release publishes a macOS `.dmg`, a Linux AppImage and a Windows installer to [GitHub Releases](https://github.com/ai-sirio/sirio/releases) — macOS first, Linux and Windows behind it.

**macOS and Linux**

```bash
curl -fsSL https://dl.sirioai.app/install.sh | sh
```

**Windows**

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://dl.sirioai.app/install.ps1 | iex"
```

The script downloads the release for your platform and puts it where the OS expects it: `Sirio.app` in `/Applications`, the AppImage in `~/.local/bin`, the per-user installer under `%LOCALAPPDATA%\Programs\Sirio` — no elevated access anywhere. Pin a version with `SIRIO_VERSION=0.28.0`, and pick the Linux directory with `SIRIO_INSTALL_DIR`. Both scripts live in this repo ([`install.sh`](install.sh), [`install.ps1`](install.ps1)) if you would rather read before piping.

Or build from source:

```bash
git clone https://github.com/ai-sirio/sirio
cd sirio/rust
cargo run -p sirio --release
```

You need a stable Rust toolchain and **Zig exactly 0.15.2** (libghostty-vt pins it — a newer Zig fails too), plus the MSVC toolchain on Windows or GTK 3 + WebKitGTK 4.1 headers on Linux. Full details in [CONTRIBUTING.md](CONTRIBUTING.md) and the [build guide](https://sirioai.app/docs/contributing/build-from-source).

Sirio asks for no elevated access and sends no telemetry. On its own it goes online for the signed update check on release builds, which you can switch off in Settings, for the usage meters, and to refresh the list of installable agents, which it caches for a day. The rest happens when you ask: a Markdown preview loads its remote images, the pull request view talks to GitHub or GitLab once you open it, a pull request's diff fetches its commits with git, and a PlantUML server receives a diagram only if you name one in Settings.

---

## Keyboard Shortcuts

| Action | Shortcut |
|--------|----------|
| Command palette | `Ctrl+Shift+P` |
| New terminal tab | `Ctrl+T` |
| Close active tab | `Ctrl+Shift+W` |
| Move tab to the other pane | `Ctrl+Shift+M` |
| Open file | `Ctrl+O` |
| Save file | `Ctrl+S` |
| Toggle sidebar | `Ctrl+Shift+S` |
| Toggle right panel | `Ctrl+Shift+I` |
| Toggle right pane | `Ctrl+Shift+B` |
| New browser tab | `Ctrl+Shift+L` |
| Focus browser address bar | `Ctrl+L` |
| Restore previous launch | `Ctrl+Shift+O` |
| Settings | `Ctrl+,` |

While a terminal has focus, `Ctrl+T`, `Ctrl+O`, `Ctrl+S`, `Ctrl+L` and `Ctrl+W` go to the program running in it; the `Ctrl+Shift` chords work everywhere. On macOS these are Control chords too, and `Cmd+W` also closes the active tab.

On Windows three chords move one family over, because the originals are system-wide hotkeys there: toggle sidebar is `Ctrl+Shift+D`, toggle right panel `Ctrl+Shift+R`, restore previous launch `Ctrl+Shift+H`. The command palette always shows the chord that works on your platform.

---

## Community & Support

- **Bugs and ideas:** open an [issue](https://github.com/ai-sirio/sirio/issues) — small fixes can go straight to a PR, bigger changes start as an issue.
- **What's new:** the [changelog](https://sirioai.app/changelog) on sirioai.app.
- **Author:** [Enzo Palmisano](https://www.linkedin.com/in/enzo-palmisano-b16363147/).
- **Show support:** [star the repo](https://github.com/ai-sirio/sirio) to follow along.

---

## Developing

Want to contribute or run locally? [CONTRIBUTING.md](CONTRIBUTING.md) covers the toolchain, the 25-crate workspace layout, the verification gate and the rules a change has to follow. The architecture notes an agent needs start in [`CLAUDE.md`](CLAUDE.md).

---

## Acknowledgements

 Sirio runs on the GPUI packages of [bezel](https://github.com/crabtalk/bezel) and draws its UI with [Ely GPUI Components](https://github.com/ELY-Open-Source/Ely-GPUI-Components); the terminal runs on [libghostty-vt](https://github.com/ghostty-org/ghostty) with [portable-pty](https://github.com/wez/wezterm). Designed and built with [Claude Code](https://claude.ai/code) and [OpenCode](https://opencode.ai/) as pair programmers.

## License

Sirio is free and open source under the [MIT License](LICENSE).
