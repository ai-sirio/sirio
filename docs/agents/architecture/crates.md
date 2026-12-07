# Crate boundaries (`rust/crates/`)

```
sirio_perf       (below everything — no deps at all, not even gpui, so any
                    layer may instrument without inverting the graph. Imported
                    by sirio_git, sirio_persistence, sirio_terminal,
                    sirio_activity, sirio_forge, sirio_lsp, sirio_term_session,
                    sirio_ui, sirio, and the vendored gpui_windows
                    (gpui-pre-windows 0.3.12 plus Sirio's patches, see
                    rust/vendor/README.md), the vendored Ely crates under
                    rust/vendor/ely and the ely-gpui-component facade over them)
sirio_env        (below everything, beside sirio_perf — no dependencies. It is
                    the user environment every child process starts in: the
                    launch snapshot minus the launcher's own variables (APPIMAGE,
                    APPDIR, ARGV0, OWD, SIRIO_LAUNCH_ENV), the stable `sirioctl`
                    directory first on `PATH`, the per-pane names stripped
                    (`SIRIO_WORKTREE_ID`, `SIRIO_PANE_ID`, `TILLER_PANE_ID`,
                    `CLAUDE_CODE_SSE_PORT`), and
                    `for_child()` for a site that cannot spawn through `command`.
                    Its dependents are sirio_acp, sirio_chat, sirio_control,
                    sirio_diagram, sirio_forge, sirio_git, sirio_lsp, sirio_project,
                    sirio_registry, sirio_terminal, sirio_ui, sirio_usage and sirio.
                    With the host's `term.env_exact` (`sirio_host_protocol::term`)
                    a session's environment is exactly the client's map; a host
                    without it gets that map plus an empty value for each app
                    variable the user environment lacks, except `SHELL`
                    (`sirio_env::host_create_env`).
                    The panel resolver (`worktree_environment_resolver` in
                    `sirio/src/main.rs`) sets `SIRIO_WORKTREE_ID` from the deepest
                    worktree holding the pane's starting directory)
    ^
sirio_theme, sirio_project, sirio_git, sirio_persistence,
sirio_activity, sirio_markdown, sirio_registry, sirio_release,
sirio_lsp, sirio_syntax, sirio_claude, sirio_diagram,
sirio_forge, sirio_privacy, sirio_ipc, sirio_host_protocol,
sirio_term_session, sirio_chat_vocab, sirio_opencode_watch, sirio_ide
                                (leaves — no local deps beyond sirio_perf and sirio_env;
                                 sirio_theme takes the vendored `ely-palette`
                                 and no bezel crate; sirio_ui takes
                                 `bezel-syntax`, and no bezel UI crate and not
                                 `bezel-theme`; it
                                 draws Markdown with the vendored
                                 `ely-documents` (`sirio_ui::markdown`);
                                 sirio_syntax takes `bezel-syntax` and
                                 `bezel-theme` (the one crate that names it,
                                 for `HighlightKind`) plus the
                                 fifteen tree-sitter grammars bezel does not
                                 carry; sirio_claude is Claude Code's own
                                 stdio protocol as types and pure functions —
                                 no process, no channels — which is what lets
                                 sirio_agents, sirio_chat and sirio_usage all
                                 take it without inverting the graph;
                                 sirio_forge is GitHub and GitLab change
                                 requests over GraphQL, with the token
                                 handed in by its caller;
                                 sirio_privacy is the macOS TCC permissions
                                 as a pure model plus the one probe that asks
                                 macOS, on the objc2 0.6 family gpui links;
                                 sirio_ipc is the local transport — unix
                                 socket or Windows named pipe, peer identity,
                                 a process's start time — extracted from
                                 sirio_control so the host shares it;
                                 sirio_host_protocol is the host's wire as
                                 types and pure functions — frames, version
                                 negotiation, the liveness verdict — no I/O;
                                 sirio_term_session is the terminal session
                                 engine — PTYs, one resident `libghostty-vt`
                                 terminal per session, the journal a resume
                                 reads — with no GPUI; it takes `sirio_perf`,
                                 `libghostty-vt` and `portable-pty`;
                                 sirio_chat_vocab is the chat vocabulary every
                                 transport emits — `ChatEvent`, `ChatError`,
                                 the trace and permission types — with only
                                 `async-channel` and `serde_json` behind it;
                                 sirio_opencode_watch is OpenCode's own status
                                 read from the background service its TUI talks
                                 to — registration file, one HTTP/SSE watch on a
                                 thread of its own, and the pure `link` of a
                                 session to a pane — with no GPUI and no local
                                 crate: it takes `ureq`, `serde` and `serde_json`
                                 only, `sirio` is its one dependent, and its
                                 `discover` makes no network call;
                                 sirio_ide is Claude Code's IDE protocol,
                                 protocol only — the endpoint, the lockfile and
                                 the server — with no GPUI, and it never writes
                                 user-global Claude config; `sirio` is its one
                                 dependent: `ide_bridge.rs` binds it from `main()`,
                                 owns the switch, the saved port and token and the
                                 lockfile, and hands the port to every terminal as
                                 `CLAUDE_CODE_SSE_PORT`)
    ^
sirio_agents     (-> sirio_claude)
sirio_usage      (-> sirio_claude)
sirio_chat_child (-> sirio_chat_vocab; the supervision every transport's child
                      process shares — activity clock, stderr tail, timeouts, exit reports)
sirio_acp        (-> sirio_chat_vocab, sirio_chat_child; the ACP client and nothing else)
sirio_chat       (-> sirio_acp, sirio_chat_vocab, sirio_chat_child, sirio_claude,
                      sirio_persistence; `ChatClient`, `LaunchSpec`, `ChatSession` and
                      Claude's native transport, re-exporting the chat vocabulary, and runs the
                      user's `!` shell commands (`shell`), with `libc` / `windows-sys`; `sirio`'s
                      `claude_transport` decides which transport a chat launches)
sirio_terminal    (-> sirio_project, sirio_theme, sirio_ui, sirio_host_client, sirio_host_protocol, sirio_term_session)
sirio_control    (-> sirio_chat, sirio_persistence, sirio_ipc, sirio_host_client, sirio_host_protocol)
sirio_host       (-> sirio_ipc, sirio_host_protocol, sirio_term_session; the `sirio-host` binary)
sirio_host_client (-> sirio_ipc, sirio_host_protocol)
sirio_update     (-> sirio_control, sirio_registry, sirio_release)
sirio_apply      (-> sirio_update)
    ^
sirio_ui         (-> sirio_agents, sirio_chat, sirio_diagram, sirio_forge, sirio_git,
                      sirio_lsp, sirio_markdown, sirio_persistence, sirio_privacy,
                      sirio_project, sirio_registry, sirio_syntax, sirio_theme,
                      sirio_usage)
    ^
sirio            (the app: main.rs — the only crate that depends on everything above
                    except sirio_host, which it never links (the boundary host.md,
                    beside this file, draws), including sirio_terminal, sirio_control,
                    sirio_host_client and sirio_activity, which sirio_ui itself does
                    not touch)
```

`sirio_theme` holds Sirio's palette in Ely's vocabulary: `ThemeColors` is
`{ ely: ely_palette::Palette, sirio: SirioColors }`, and `presets.rs` is the only
colour source. Its values were frozen once from what bezel's `Theme::branded` and
Sirio's ladders produced (`docs/THEME-PROVENANCE.md`); nothing derives them any
more, and a colour changes by editing that file. `sirio_ui::ely` feeds Ely's theme
from the `Theme` global, and nothing builds or installs a bezel theme:
`bezel_theme` is named only under `sirio_syntax`, which re-exports its
`HighlightKind` (`bezel-syntax` needs the crate in the build). Every `sirio_ui`
module and the terminal's scrollbar draw from Sirio's own tokens (`Theme::ink`,
`Theme::syntax_colors()` for the file view, `Theme::markdown_code_syntax()` for
Markdown code, two palettes that stay different on purpose), so a bezel bump changes
none of them. `ThemeMode`
is Sirio's own enum (`sirio_theme/src/appearance_mode.rs`, a port of bezel-theme's
`AppearanceMode`); the only other appearance enum
is `sirio_persistence::AppearanceMode`, which carries the serde contract, and
`sirio`'s `main.rs` holds the single conversion between them.

There is no single crate every other crate funnels through the way Swift's `TillerCore` worked — each concern (git, persistence, agent adapters, activity detection, terminal, control socket, UI primitives) lives in its own largely-independent leaf or near-leaf crate, and `sirio`'s `main.rs` is the integration point that wires `PaneRegistry` (`sirio_control`), `AgentActivityModel` (`sirio_activity`), and the ACP/agent/git/persistence layers into the `sirio_ui` components it renders. Run `cargo build -p <crate>` to check one crate compiles in isolation before assuming a change is layered correctly.
