# A Claude chat talks to Claude Code, not to a wrapper

A chat tab for Claude Code drives the `claude` already on the user's PATH
over the stdio protocol the Claude Agent SDK uses internally
(`claude -p --output-format stream-json --input-format stream-json`), not
the `claude-acp` registry wrapper. `sirio_claude` is that protocol as types
and pure functions; `sirio_chat::claude` owns the process and emits the same
`ChatEvent`s the ACP client does, so `sirio_ui::chat` cannot tell which
transport a tab uses. The resolution lives in `sirio`'s `claude_transport`:
native when `claude` is on PATH at or above `sirio_claude::MIN_CLAUDE_VERSION`
(2.1.257, the version the official wrapper's SDK bundles and therefore
certifies), the wrapper otherwise, with the reason shown in Settings →
Agents. `SIRIO_CLAUDE_TRANSPORT=acp` forces the fallback for diagnosis.

**That protocol is not a published contract.** It is versioned with the
Agent SDK, and `claude` self-updates, so everything in `sirio_claude` is
written to degrade rather than reject: an unknown `type` or `subtype`
becomes an `Other`, unknown fields are ignored, a malformed line is skipped,
and a control request the CLI refuses degrades that one feature rather than
the session. `claude_answers_the_native_handshake_it_claims`
(`sirio_agents/tests/acp_conformance.rs`) is what notices the day the claim
stops holding; like its two siblings it SKIPs without the binary and is on
the release gate's skip list. The terminal pane is unaffected — it has
always run `claude` interactively.

**Control requests from the CLI** are answered by `sirio_chat::claude::worker`. The chat
answers `can_use_tool` (a permission card) and `elicitation` (an MCP server's question, a form
or a page to visit). Any other request gets an error that names its subtype,
`Sirio does not handle <subtype>`, and a `can_use_tool` or `elicitation` line that cannot be
read gets `Sirio could not read this … request`. An error answer to an elicitation reaches its
MCP server as `cancel`, and the turn goes on. A `control_cancel_request` closes the matching
card, which reads `withdrawn`, and the worker writes nothing back. An open elicitation counts as
an open question, as a pending permission does: it holds off the prompt watchdog and, unanswered,
expires on the permission clock (`PERMISSION_TIMEOUT`, five minutes) as `cancel`. Server text is
shown as plain text with control and bidi characters removed. A link is offered to open only when
it is an http(s) URL with a host, and that host is shown on its own line; a URL card completed in
the browser before anyone answered is accepted for the user. `claude_sends_mcp_elicitation_to_its_host`
(`sirio_agents/tests/acp_conformance.rs`) is the opt-in live check, and `elicitation_form`,
`elicitation_url`, `elicitation_withdrawn` and `unhandled_request` in
`Scripts/Tests/test-chat-session-panel-e2e.sh` cover the app end to end.

**The permission card's detail (A5).** A `can_use_tool` request carries more than the tool and its
input, and the worker keeps it as a `PermissionDetail` (`permission::detail_for`) on the card.
Missing fields leave the plain card; ACP, a restored card and a structured question have none.
- **Caption.** The CLI's `title` when one comes, else "Permission requested". `display_name` is
  only the tool's name (`Bash`, `Echo`), so it is not shown.
- **Detail lines,** under the body and inside its capped, scrolling area. In order: the
  description, `Reason:`, `Path:` and `MCP server: name (source)`. A description that is the
  command after trimming is not repeated, and the model's Bash description never replaces the
  command. `blocked_path` comes only for Bash and is the path the command writes, so it reads as
  "Path".
- **Reason.** The CLI's `decision_reason` when it has text. Otherwise `decision_reason_type` in
  plain words (`Matches an ask rule in user settings` from `decision_reason_rule_source`; also
  `workingDir`, `safetyCheck`, `subcommandResults`, `hook`, `mode` and `classifier`). An unknown
  type shows no line.
- **`default_to_no`.** The card starts on its first rejection (`question_dock::start_row`, shared
  by the card and the control snapshot), so Enter declines, and the digit keys and badges are off,
  because a digit answers without looking. **`suppress_always_allow_rule`** drops "Always
  allow". Neither field, nor `title`, reaches a stdio host on 2.1.326 (probe: they come from a
  desktop host's worded asks behind a server flag, from auto mode's fallbacks, or from an
  incomplete safety check), so only the fixture and unit tests exercise them.
  `requires_user_interaction` is parsed and not shown: the two tools that set it are already
  questions.
- **Visible text.** `sirio_ui::chat::visible_text` never removes a byte of what the user approves.
  `visible_text` shows each hidden character as `⟨U+XXXX⟩`: controls (ESC included), bidi
  controls, zero-width and invisible characters, U+00AD, U+180E, U+2028 to U+2029, U+2061 to
  U+2064, U+206A to U+206F, U+FFF9 to U+FFFB and the tag block U+E0000 to U+E007F. The body, the
  title, the caption, the description, the path and the server go through it; a command with an
  OSC or a bidi override reads as carrying one. Only the reason, which is prose the CLI may colour,
  also loses its ANSI escape sequences (`strip_escape_sequences`: CSI and OSC; a lone ESC stays,
  and is shown).
- **Read and proof.** `surface.chat.read` has `questionDock`: `""`, or the JSON of the open card
  (`caption`, `body`, `details` as `{label, text}`, `options`, `selected`, `digits`). The
  `permission_*` scenarios in `Scripts/Tests/test-chat-session-panel-e2e.sh` read it, and the Ely
  `permission` scenario reads it for ACP, where the card stays the plain one.
- **Out of scope (#783).** What "Always allow" does is unchanged. A safetyCheck's only suggestion
  is `setMode acceptEdits`, and suggestions have a `localSettings` destination.

**The session panel** is a column beside a chat's transcript and composer
(`sirio_ui::chat::session_panel`, about 300 px, docked while the chat is at least
640 px wide and laid over the transcript's right edge, above the composer, below that;
open or closed is the chat's own and survives a relaunch). Every card but Environment
starts folded, and which cards are folded does not survive a relaunch. Its cards: Environment
(project, the chat's own directory, the branch read live), Context (what fills the window,
folded by origin, from `get_context_usage` through `sirio_claude::context`; asked once on open
when no report exists yet), Connectors (the session's MCP servers by origin, with Sign in and
Reconnect and a switch on every server row, from `sirio_claude::mcp` and `sirio_chat::McpControl`,
whose calls wait for the CLI and so run off the GPUI thread; the switch is below), Permissions
(below), Hooks (below), Trace (below) and Change request (the
branch's pull or merge request through the forge source, sharing the right panel's per-host
rate-limit pause, and read
only once the card is unfolded and a frame paints the column, so a chat in a background tab asks
the forge nothing). Opening the column runs a probe, `ChangeRequestSource::has_forge`, to decide
whether the Change request card is drawn at all; it reads local git config and the credential
file and never runs `gh` or `glab`, and a forge you are not signed in to shows a muted "Not
signed in to <host>" row rather than hiding the card. Connectors is Claude-native only and other
agents get a total-only Context. The debug-only `surface.chat.panel`
(`sirioctl surface chat panel <surfaceId> open|close|toggle <key>|activate <key>|switch <key> on|off`)
drives it, and `surface.chat.read` carries the column's sections and rows as the `sessionPanel`
JSON string, which is what `Scripts/Tests/test-chat-session-panel-e2e.sh` asserts on.
The connector switch (A6): every server row ends with an Ely `Checkbox`, whatever the server's
origin, and its tooltip reads `Saved in Claude Code's settings for this folder`. A click sends
`mcp_toggle` through `McpControl::toggle`, then reads `mcp_status` again; the debug action `switch`
(`surface.chat.panel` with `action: "switch"`, `key`, and `on` of `"true"` or `"false"`) does the same.
Sirio sends `mcp_toggle` only for that click or that action, never on connect, restore, reconnect,
reload, retry or a new session. The switch's state is read only from `mcp_status`: a server reading
`disabled` is off, so a row's `switch` in the `sessionPanel` JSON is `true`, `false` or, once the
switches are hidden, `null`, and `switchEnabled` says whether the switch takes a click (`false` while a call
about the server is open, bar the sign-in wait, which a switch ends; `null` with no switch); while a toggle is open the row reads `switching…` and shows the state
asked for, and a second flip of that server fails and sends nothing. A switch to the state the row
already shows sends nothing. The saved state is Claude Code's: it writes it per folder, in its own
settings, and a sibling worktree, being another folder, does not share it. For a user or project
server this was seen on a live run; for claude.ai and plugin servers it rests on a read of the
2.1.326 binary, not a live run. Sirio never reads or writes `.claude.json` or any other
Claude Code settings file; it learns the state only from the CLI's `mcp_status`. Flipping a
server off drops its sign-in poll, and a toggle that fails leaves the CLI's sentence under the row
while the switch keeps what `mcp_status` last said; a toggle that succeeds but whose follow-up read fails
says `Switched, but the new state could not be read: <error>` under the row. Row labels and these notes
go through `visible_text`. A CLI that refuses `mcp_toggle`
(`sirio_chat::is_refusal`) hides every switch until the next connection (`switches_retired`). The
switch sits in a wrapper that stops a mouse-down, so a click on it never reaches the row's own
Sign in or Reconnect; its element id is a hash of the row key, never the key or the row's index, since
Ely logs a checkbox's id on every click. `switchButtons` in the `sessionPanel` JSON holds each
switch's drawn bounds, as `stopButtons` does for Stop.
The reload row (A6): the Connectors card ends with a row `Plugins and skills` whose action is
`Reload` (`session_panel/reload.rs`, key `connectors.reload`), drawn only once the card has read the
servers (`Connectors::is_read`); the debug `activate` follows the same condition. While no turn runs it sends
`reload_plugins` and then, only if that applied, `reload_skills`; the slash list takes the `commands` of
the `reload_plugins` answer (`replace_commands`, then `AvailableCommands`), and a changed skill list
arrives as `commands_changed`; the card reads `mcp_status` again afterwards. The first `reload_plugins` carries `hold_on_cache_impact: true`,
so a reload that would reset the prompt cache is held: nothing is reloaded, no `reload_skills` is sent,
the row's note gives the cost warning with the servers the reload would add or remove and the LSP tool
change (names go through `visible_text`), and the action becomes `Reload anyway`, which sends the
request without the hold. `refuse_if_busy: true` is added only when the CLI's `initialize` answer lists
`reload_plugins_refuse_if_busy_v1`; a flag that is not sent is absent, never `false`. The chat is busy
while `is_streaming()` or while `cli_state()` (never `deciding_cli_state()`, so a turn the CLI started
counts) is `running` or `requires_action`: the row then sends nothing and says
`Claude is busy with a turn. Try again when it ends.`, which a turn's end or the CLI going idle clears.
The gate is read again after `reload_plugins` and before `reload_skills`, and the CLI's own busy
refusal is recognised by its `error_code` (`reload_plugins_busy`), never its text. A reload that
applied with load errors says `<n> plugins failed to load.`; any other failure says `Reload failed:`
and the CLI's sentence. A second Reload while one runs fails and sends nothing, the row reading
`reloading…`. A refusal of either verb (`sirio_chat::is_refusal`) hides the row until the next
connection. On the 2.1.257 floor the row stays: it has both verbs and refuses only `reload_output_styles`,
which is never sent. The floor has no capabilities, so `refuse_if_busy` is not sent there, and it ignores the
hold and sends no `held` key, which reads as applied.
`surface.chat.read` also carries `composerRow`, the composer band as a JSON string (`layout` `full`,
`compact`, `narrow` or `minimal`, the `band`, `root`, `send`, `chips`, `overflowButton`, `modelChip` (the model chip's box, last measured; kept when a later row draws no chip), `field` (the text field's box, its vertical padding
included) and `edge` (the strip along the composer's top that a drag resizes by) boxes as `[x, y, w, h]`,
`fieldRows` (the rows the field is drawn at, measured from the painted field), `maxRows` (the most rows it is drawn
to grow to, at rest), `storedMaxRows` (the app-wide `chat.composerMaxRows` the chat holds, before the cap),
`capRows` (half the chat's height minus a fixed 61 px band allowance, in rows of the field's drawn line height (18 px at the default interface font size), at least 3; null before the first paint), `resizing` (a drag
of the edge has moved and is held, so the field is pinned to its rows),
`docked`, `overflow` (what the layout moved into ⋯: `model` or `agent`, `attach` (both only in `minimal`), `fast`, `thinking`, `session-panel`,
`background-tasks`, `context`), `modeIcon` and `modeDanger` (what the render drew for the permission
pill, null and false when it drew no icon), `effortLabel` (the word the effort chip drew; null when it drew no chip or bars alone), `menu` (while ⋯ is open, the rows its render built, in order,
as `{id, enabled, tooltip}`; Fast's tooltip is the CLI's reason it is blocked) and `picker` (the open
composer picker: `mode`, `model`, `effort`, `thinking`, `overflow`, `history` or `context`; null when none
is); geometry, enums and labels only; not `composer`, which is the draft's text), and reports `firstVisibleEntry` and `lastVisibleEntry`, the first and last
transcript rows the list drew, so a reveal reads as the row being between them: a row that is
the transcript's last cannot reach the top of a list that fills its pane, and unpainted nothing is
drawn, so the two are equal.

**The Permissions card (A5)** lists the rules the session runs under, as the terminal's
`/permissions` does, from `list_permission_rules` (`sirio_claude::permissions`). It is read-only
and is drawn only for native Claude, where the client has rules control (`RulesControl`, a
detached handle like `McpControl`); an ACP chat has none. It starts folded. The section is absent
before the first answer, after a refusal and with no rules control.
- **Rows.** Groups Allow, Ask and Deny, then Directories, each with a count; each group folds on
  its own and starts open (row keys `permissions/allow`, `permissions/allow/0`,
  `permissions/directories`, ...; no row has an action). A rule row shows the rule and the CLI's
  description, tagged with its source in words (`user settings`, `managed settings`, ...), plus ` ·
  read-only` or ` · this session` from its editability; a source of `session` reads just "this
  session". A `notInEffect` rule says managed settings allow only their own rules. An empty list has
  no rows, and the summary counts every allow, ask and deny rule, folded groups included, and skips
  unknown behaviors. Rule and path text go through `visible_text`. Directories show the path only,
  because the CLI's `source` for a directory is unreliable. `withheld` is not shown: only a cloud or
  self-hosted connection sets it, never stdio.
- **Notes.** `managedOnly` adds "Managed settings allow only their own rules." Each skipped
  settings file is `Skipped <file>: <message>`.
- **Triggers.** The ask runs only while the panel is open, and the section's state is that of the
  current client: it is cleared with each new one. The triggers are opening the panel, restoring
  it open, unfolding the card, a connection becoming ready, a turn's end, and an "Always allow"
  answer (which adds a rule, so the card reads it at once, not at the turn's end). The connection
  and restore triggers are not exercised by an E2E.
- **Coalescing.** One ask is open at a time. A trigger while one runs leaves a single follow-up,
  however many come, so a held answer plus an "Always allow" and a turn's end make two requests in
  all. The ask runs in `background_spawn`, never on the GPUI thread, and is bounded at 10 s.
- **Refusal and error.** A refusal (`is_refusal`, the 2.1.257 floor's `Unsupported control request
  subtype`) retires the card until the next connection and is never asked again or shown. Any other
  failure, including a success with no `state.rules`, keeps the last good list and adds
  `Claude Code's rules could not be read: <error>`; with no list yet, the note stands alone.
- **Stale answers.** The open ask is a task held by the card. A new connection drops it, so the old
  connection's answer never lands.
- **The fixture's default.** With no `--fixture-permission-rules` file the fixture refuses the
  request as the floor does, so a scenario that wants rules must name a file. Live,
  `claude_lists_permission_rules` (`sirio_agents/tests/acp_conformance.rs`, `#[ignore]`) checks
  a real answer on a configured `CLAUDE_CONFIG_DIR`; below 2.1.325 it accepts a refusal or a
  parse, and it has run only on 2.1.326.

**The Hooks card (A8)** lists the hooks Claude Code loaded for the session, as the terminal's
`/hooks` menu does, from `get_hooks_listing` (`sirio_claude::hooks`). It is read-only and is drawn
only for native Claude, where the client has hooks control (`HooksControl`, a detached handle like
`RulesControl`); an ACP chat has none. It starts folded, right after Permissions. The section is
absent before the first answer, after a refusal and with no hooks control.
- **What is read.** `events`, `hooks`, `policy`, `safeMode`, `bareMode` and `errors`. `eventCatalog`
  is not: it feeds an add-hook form, and the card edits nothing. A row's `editable`, its raw
  configuration with the characters unescaped, is never read: it is not in the reader's type, so it
  cannot reach `surface.chat.read`. A row with neither `displayText` nor `commandText`, or with no
  `event` or an empty one, is dropped; a field of the wrong JSON type counts as absent.
- **Rows.** One group per event, with its hook count as the tag and the CLI's `summary` of the event
  as the detail; each group folds on its own and starts open (row keys `hooks/PreToolUse`,
  `hooks/PreToolUse/0`, ...; a `/` in an event name is `%2F` in the key; no row has an action).
  Groups follow `events[]`, which lists only events with hooks, in lifecycle order; an event it does
  not list gets its group after them, in first-seen order. A hook row shows `displayText` (the
  status message when the hook has one) with its matcher as the detail, starts closed, and unfolds
  to a body.
- **Source words.** The tag is `User`, `Project`, `Local`, `Startup` (`--settings`), `Plugin <name>`
  (`Plugin` with no name), `Session`, `Managed` or `Built-in`, from `source`; an unknown source
  shows its `sourceLabel`, or the raw `source` when that is empty. ` · disabled` follows when the
  CLI marks the row disabled. The section's summary is `No hooks`, `1 hook` or `<n> hooks`, and
  empty when only an error is held.
- **Body.** Up to three parts, each only when there is something to say: `Source: <label>`, the
  row's `sourceLabel`, not the tag's word; the options in one line (`if <condition>`,
  `timeout <n> s`, `runs once`, `runs in the background`, joined by ` · `); and the command, under
  the CLI's own label (`Command`, `Prompt`, `URL`, `MCP tool`, `Script`, `Script file`,
  `Definition`), or with no label when it is empty. The command comes last and is the only
  multi-line part, so its own text cannot pose as a line above it. Only `commandText` goes in the
  body: `displayText` may be a status message. Every CLI string goes through `visible_text`, so a
  bidi override shows as `⟨U+202E⟩`, never carried.
- **Notes.** The card's note is one line per condition. The lines about disabled hooks
  (`disabledByPolicy`, `disableAllHooks`, `pluginOnly`, safe mode and bare mode) point at the rows
  marked disabled rather than claiming every hook is off, since disabled is the CLI's mark on a row
  and Sirio computes none. `disabledByPolicy` says `Your organization turned hooks off: ...`, and
  when it is set the `allDisabled` flag adds nothing; otherwise it says `disableAllHooks is set`
  (`allDisabled` is the CLI's own key in `policy`; `disableAllHooks` is the settings key that sets
  it). `managedOnly` says hooks from settings files are not listed (a plugin row stays, marked
  disabled), `pluginOnly` says `Your organization limits hooks to plugins: the hooks marked disabled
  do not run.` (session and organization hooks are never marked and still run), and
  `policyUnreadable` says the organization's settings could not be read. Safe mode and bare mode
  each add a line with the CLI's `exitHint`, and safe mode adds that the organization's hooks still
  run when `managedHooksStillApply`. Each skipped settings file is `Skipped <file>: <message>`.
- **Triggers.** The ask runs only while the panel is open, and the section's state is that of the
  current client: it is cleared with each new one. The triggers are opening the panel, restoring
  it open, unfolding the card, a connection becoming ready, a turn's end and a plugin reload that
  applied. The turn's end matters because a skill's own hooks appear as `Session` hooks only once
  the skill ran. The reload matters because a plugin's hooks change only after `reload_plugins`.
  The restore trigger is not exercised by an E2E.
- **No polling.** The CLI sends no event when hooks change. A settings edit shows in the listing
  about a second later with no message, and a plugin's hooks only after a reload. So the card never
  polls, and the known limit is an edit made while the open panel sits idle: it shows at the next
  trigger. The CLI answers at any time, mid-turn included.
- **Coalescing.** As for Permissions: one ask at a time, a single follow-up however many triggers
  come, `background_spawn`, bounded at 10 s (`Claude Code did not answer in 10 s`).
- **Refusal and error.** A refusal (`is_refusal`, the 2.1.257 floor's `Unsupported control request
  subtype: get_hooks_listing`) retires the card until the next connection. Any other failure,
  including an answer with no `hooks` array, keeps the last good listing and adds `Claude Code's
  hooks could not be read: <error>`; with no listing yet, the note stands alone. An unreadable
  answer is never shown as "no hooks". A new connection drops the open ask, so an old answer never
  lands.
- **The fixture's default.** With no `--fixture-hooks` file the fixture refuses the request as the
  floor does, so a scenario that wants a card must name a file. The chat's client exists only after
  the handshake, so a panel opened before the connection can only be asked by the connection-ready
  trigger; `hooks_refused` holds the handshake (`--fixture-handshake-gate`) to prove that one.
- **Live.** `claude_lists_hooks` (`sirio_agents/tests/acp_conformance.rs`, `#[ignore]`) lists a
  user and a project hook on a configured `CLAUDE_CONFIG_DIR` against the fake API, checks the
  rows, events and policy, and that no hook command ran. It SKIPs on a host with managed settings
  and below 2.1.325 accepts a refusal or a parse. Run it with:

      TMPDIR=/var/tmp/sirio-live cargo test -p sirio_agents --test acp_conformance \
          claude_lists_hooks -- --ignored --nocapture --test-threads=1

**The Trace card** shows what the native Claude transport reports of the chat's latest turn, and
only once the chat has received a `TraceEvent`, which no ACP client ever sends. Folded it is one
line (`Live · 34s`, `Waiting for you · 46s`, `Done · 14s · $0.31`, `Interrupted · 12s`,
`Failed · 1m 02s`); unfolded it adds six numbers, one lane per agent on a shared axis with the
permission it waits on beneath it, and a row that opens the tab. A lane or a wait scrolls the
transcript to its row (`Chat::reveal_span`, `reveal_wait`); consecutive tool rows are one box,
drawn at the run's last row, so a reveal of any of them lands there. `sirio_chat::claude::trace`
folds the CLI's lines into `TraceEvent`s, stamped with the instant the worker read them because
no line carries a time (the CLI's own durations win where it sends one); a main-thread model call
runs from the CLI's `status: requesting` line (the request going out) to `message_stop`, and
`message_start` only names its model, so the wait for the first token is part of the call; and
`sirio_ui::chat::trace::TraceStore` keeps 20 turns of at most 2 000 spans: past that a span is counted
and not kept, the card's LLM calls, Tool calls and Errors read as at least (`1998+`) and a muted row
says how many were left out (`3 spans past the 2000 cap not drawn`). An agent that runs in the
background as a subagent (`is_backgrounded` with a `task_type` of `local_agent`, or none) is traced
until the CLI says it ended: its launch `tool_result` does not end the call, its parented lines keep
feeding its lane, and it ends at the first terminal `task_updated` or `task_notification`. Its turn
stays `Live` past the main thread's `result` until its last agent has ended, even behind a later
turn. Any other background task (a `task_type` other than `local_agent`) is traced as its launch
only: its `tool_result` ends the call at once, with no report, and what it writes after is not
traced. The turns the CLI starts on its own once an agent completes are not drawn: their spend is
added to the latest prompt-started turn, whose cost reads `≥ $x` while its agents run, drops the
`≥` at the first of their results after the last agent ended, and still grows by later ones. A
turn's cost is its `result`'s `total_cost_usd` less the previous one's in the same process, and
unknown (a dash) for a resumed process's first turn, an interrupted turn and the turn after it; a
prompt written while agents run leaves the old turn's cost at `≥` what was known and gives the new
turn a dash, as does one written while a foreign agent (one a CLI-started turn launched) still runs
or after an agent ended and no `result` has read its last spend. A subagent's permission opens no
tool row of its own, only the one Permission card its lane's wait points at. The trace asks for
frames only from one loop per painted card or tab (`trace_frame::frame_driver`, each frame counted
as a `trace.frame` event in the performance trace).
The loop runs at 30 frames a second at most while a span runs (`Turn::is_moving`: a model call
streaming, a tool running or a subagent working, not one waiting for the user), ticks once a second
while the turn only waits, which keeps its clock and its "now" line moving with the marks held
still, and asks for nothing when nothing paints it or when the turn has ended and the CLI does not
show it as Live or Waiting (the paragraph on the CLI's own session state, further down). Only the
card follows that headline: the Trace tab's loop still stops once its turn has ended, whatever the
CLI says. A folded card's title ticks once a second while it is painted and reads Live or Waiting.

**A subagent's text is switched on by the `initialize` key, never by the flag.** This is the
spec's A10 deviation "The switch is the `initialize` key". The CLI forwards a subagent's text and
thinking on stdout under three switches: the flag `--forward-subagent-text`, the env var
`CLAUDE_CODE_FORWARD_SUBAGENT_TEXT` and the `initialize` key `forwardSubagentText`, which
overrides the other two. Every CLI tested honours the flag and the key, the 2.1.257 floor
included, but a CLI that does not know a flag exits (`error: unknown option`), so Sirio never
passes the flag. `sirio_claude::ControlRequest::initialize` sends `forwardSubagentText: true` in
every native `initialize`, and a CLI below the floor is not native, so no native CLI is without
the feature. What it costs: with the key on, the CLI asks the API for a foreground subagent's
thinking with `display: "updates"` instead of `"omitted"` (the floor drops the field, as it does
for the main agent). The API docs say billing does not depend on `display`, so the cost is
unchanged, but a foreground subagent may answer a little slower. The live test
`claude_forwards_a_subagents_text_under_sirios_initialize` (`sirio_agents/tests/acp_conformance.rs`,
`#[ignore]`, against `tests/live/fake_subagent_api.py`) sends Sirio's own `initialize` to the real
CLI and checks, for a foreground `Agent` call and one that omits `run_in_background`, that an
`assistant` line with the call's id as `parent_tool_use_id` carries the subagent's text within
60 s. Run it with:

      TMPDIR=/var/tmp/sirio-live cargo test -p sirio_agents --test acp_conformance \
          claude_forwards_a_subagents_text_under_sirios_initialize -- --ignored --exact \
          --nocapture --test-threads=1

**The subagent card** is how a native chat draws what a subagent does (the spec's A10 deviation
"The card is new on the native path"; ACP's card, found by title, is unchanged). A native
`Agent` or `Task` call is drawn as a card, folded, titled by its `description`, with the
one-line summary, on every native CLI, in place of the plain `Agent` row. The call opens its
card, or its permission ask does if that comes first, and a row already drawn becomes the card
in place (`turn_row_into_card`). Lines are attached to a card by
`parent_tool_use_id`, never by position and never by `agent_id`, which the floor omits; a line
whose parent opened no card is dropped. Items that arrive before the card is drawn wait for it
(`pending_subagents`) and land in arrival order. Its items are, in order:
- the prompt (the `Agent` call's own `prompt`), first;
- the subagent's thinking, a block that starts folded, in the main agent's shape (text and
  signature, whole);
- its text, all of it, drawn as markdown with the file paths it names as links;
- its tool calls, each with its result, interleaved in arrival order.

A subagent never streams partials: each `assistant` line is one content block, and the lines of
one message share a message id. The final report arrives three times: as the last forwarded text,
inside the `Agent` `tool_result` (in a hand-back frame) and, for a background agent, as
`task_notification.summary`. The card draws the forwarded text once and never the `tool_result`'s
(a failed card with no forwarded text is the exception: its error is all it has to say, so
that is drawn). A background agent's end notice, with its summary at the foot of the
transcript, stays as it is. A subagent's own subagent has its `Agent` call as a nested row in its
parent's card, and its lines go into the outermost card in arrival order, each marked with its
agent's name: no card nests in a card.
A background agent forwards its text and thinking on every version, with or without the key,
after the turn's `result` and among `task_*` lines. Its card fills in place and stays running
until its task ends (the first terminal `task_updated` or `task_notification`), so the link from
an agent to its card outlives the turn, even behind a later turn. None of this is persisted: a
restored chat shows the `Agent` row and the card's content is gone.

A file path a subagent's text names is a link that opens in Sirio's editor only on a left click,
with the press and the release on the same link; the card body is a `markdown_view` (Ely's `ely-documents` renderer) with
`SelectionHost::None`, so its `ClickGate` is the one opener (a drag, a right or middle press and a
drop never open it) and nothing else of the card is stopped. No `file:` URL reaches the system opener:
the chat's link handler (`reply_links`) opens a file in Sirio and only a web address in the system's.

The Trace labels a running subagent's lane with the latest sentence of its latest text, never
its thinking, cleaned through `visible_text`, and only while the lane is open. The Trace already
counts one model call per message id, so the forwarded blocks of one message add no calls. The
floor limit: a permission ask with no `agent_id` that reaches Sirio before its subagent's first
line still draws a top-level row, as before A10. The `subagent_text` and `subagent_text_floor`
E2E scenarios cover the card on a CLI with and without `agent_id` (`docs/agents/e2e-tests.md`).

**The CLI's own session state** is the second source of a chat's status, next to the turns Sirio
derives. Sirio launches the CLI with `CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS=1`, which makes it write
`system` / `session_state_changed` lines (`running`, `idle`, `requires_action`; an unknown value is
ignored and the last known state stands). `ChatEvent::CliState` carries them to the chat, and
`surface.chat.read` reports the last one as `sessionState` (`""` until one arrives, and again after
every clear below). `Chat::claim()` reads it so that a chat stays Running while the CLI's background
agent works after the main `result`, which no turn shows: `running` and `requires_action` override
the turn-derived status (Running and NeedsInput; an open card outranks `running`), while `idle`,
like no state at all, only hands the decision back to the turns. `idle` cannot win outright because
one can land before the turn's held `TurnEnded` (the worker holds it for the `get_context_usage`
answer), or be stale from a turn that ended while a queued prompt streams; read as Done it would
fake a stop and a desktop notification between two queued turns. The cost is that Done lands with
`TurnEnded`, at most `CONTEXT_USAGE_GRACE` (2 s) after the result, as before. A CLI that writes no
state lines (one launched without the variable, or older than the event) keeps today's derivation;
the SDK bundle at 2.1.257 already knows the variable, and the behaviour was probed on 2.1.325.
`initialize`'s own `session_state` is ignored: the CLI reports it (`idle`) even without the
variable, so reading it would make `sessionState` read `"idle"` on a CLI that never sends state
lines, against the empty-when-none rule. The CLI does not resend `running` while it is already
running, for example while a background agent works, so a prompt typed or dequeued then clears the
state only if it is `idle`; `running` and `requires_action` stand. A `running` that arrives with no
prompt streaming, after `idle` or no state, starts a turn the CLI began on its own (a Monitor task's
event, a shell's natural end); the claim and the Trace card read it as `idle` until the CLI says
anything else, a prompt is sent or the state clears, because the stop policy has no debounce and
each such turn would be a stop and a desktop notification (`requires_action` still overrides, and
an open card makes it read as `requires_action`; `sessionState` stays the raw state). The state
clears on a transport error, a timeout, a failed send, the event source closing and a new connection
(`start_connection`, the path retry, a new conversation, a launch and a failed launch share), so a
CLI that dies never leaves the chat Running;
it does not clear on `TurnEnded`, Stop or a history open, since the same process lives on, and a
line that arrives after the client was taken is ignored. The Trace card's title, pill and tick
follow the same rule (`headline_state`): `running` reads Live and `requires_action` Waiting for you,
and an ended turn the CLI still shows so keeps its title's elapsed seconds running to now, folded or
open (an open card's Duration stat and "now" line follow the turn). The Trace tab keeps each turn's
own state, as it is a history of turns, so a Live card can sit above a Done row during the CLI's
follow-up turn. Accepted costs: a card that `TurnEnded` expires while the CLI still waits on it (a
background agent's permission) leaves the dot at needs-input with no dock, until the CLI's next
state line or `permission_timeout` (#761); Stop pressed during `requires_action` and a history open
with a pending card can do the same; and closing a chat tab asks for confirmation only while
`is_streaming()`, so it can close while the CLI's background agent runs (#762). The watchdog (#699:
`turn_in_flight`, `open_permissions`, `idle_for`) never reads the CLI state.

**Background tasks** (shells, Monitors and background agents the CLI runs) live in a registry on the
`Chat` (`sirio_ui::chat::background`), not as trace lanes. The CLI says `idle` as soon as a shell
starts, so a span that outlived its turn would break the trace's own rules; only agents survive a
turn's end, and `end_main_thread_work`, `Turn::close`, a span's child sweep, the 20-turn eviction
and the waterfall's axis all assume a span ends with its turn. The producer still traces a
background `Bash` or `Monitor` as its launch only (above), and a shell draws no bar of its own. An
entry is created by a `background_tasks_changed` row or by a `task_started` with `is_backgrounded:
true`. Its `live` flag means the CLI's last rows list it (a new entry starts live), and it has an
outcome once a terminal line arrives. A task has ended when it is not live or has an outcome, and is
running otherwise (its state word is `running`, or `stopping` after a Stop); `live` can stay true
after an outcome, since the rows may come after the terminal line. A task reads one of six state
words, none of them the CLI session state `running` above: `running` and `stopping` while it is live
with no outcome, `done` for `completed`, `interrupted` for `killed` or `stopped`, `failed` for
`failed`, and `ended` for any other outcome or a task the rows dropped with no terminal line. The
outcome is the first terminal `task_updated` or `task_notification` status and a later one never
changes it (a stop says `killed`, then `stopped`); rows and terminal lines may come in either order.
An ended entry stays until the next prompt is submitted, then it is dropped. The registry is
cleared, with its stopping marks, painted, in-flight, ended-window and trailer sets and refusal
flag, and its poll loop dropped, on a transport error, a timeout, a failed prompt send, the event
source closing and a new connection (`start_connection`); a late task event or read answer is
dropped unless the chat still has a client and the answer's connection generation is the current
one. The composer chip's number is the CLI's own count (`BackgroundTasksUpdate`), not the
registry's, and the clear sets it to 0 until the next connection reports its own.
`surface.chat.read` reports the registry as the `backgroundTasks` JSON string (`taskId`,
`toolUseId`, `kind`, `description`, `live`, `outcome`, `stopping`, `tail`, `tailNote`), whether the
CLI refused to read output as `taskOutputRetired`, and whether the popover is drawn as
`composerRow.backgroundPopover`.

**A shell's tail** is read only for a task whose tail a frame painted since the last tick. A draw
calls `Chat::paint_tail`: the Trace card's Background row (its last line) and the Trace tab's strip
(its last 6 lines). In a debug build `surface.chat.paintTail` marks a tail painted and
`surface.chat.stopTask` presses Stop. A poll loop ticks once a second while the registry holds a
candidate, a running `local_bash` task (a Monitor is one) or one that ended less than 5 s ago and
whose output has no trailer yet. An agent is never read. The exception to the painted rule is a read
still pending at a tick: its task keeps its mark. While the caller waits (up to 5 s) no read of that
task is sent; after the caller's timeout a tick that holds its mark asks again, and the worker
answers `busy` with no write while it still holds the read. Once the CLI has answered that read or
the worker has expired it, the next ask is a real read even if nothing paints any more. Each answer
but `busy` updates the entry, notifies the chat and refreshes the Trace tab, so the next frame
paints it and registers the paint again; this costs about one repaint of the chat a second while a
tail is on screen. `tail_lines` cleans the CLI's last 8 KiB: it strips ANSI sequences, keeps what
the last non-empty piece between `\r`s says (`abc\rX` reads `X`, where a terminal would show `Xbc`),
drops the leading U+FFFDs of its first line and, when the answer is truncated and another line
follows, the first line, and keeps 100 lines. A non-empty tail is never replaced by an empty one.
After the end the CLI appends `[killed]` or `[exited with code N]` a moment later, so an ended shell
is still read on painted ticks until its tail ends with a trailer or 5 s pass; after that it is
never read again. Any other error, or the caller's 5 s timeout, shows as that task's note, `output
unavailable: <first line>`; after a timeout the read stays pending in the worker until the CLI
answers it (the answer is lost, the caller has gone) or it expires. A refusal
(`sirio_claude::is_refusal`) retires the tails for the session, with no error shown (ADR 0001); they
come back with the next connection. At the 2.1.257 floor the CLI refuses `get_task_output` this way,
so a chat on the floor lists its tasks and can stop them but shows no tail. `stop_task` works at the
floor.

**The prompt watchdog** does not count the answer to a pending `get_task_output` as activity
(`touch_activity`), because a 1 Hz poll would otherwise hold off `prompt_timeout` for a turn that
hung on the model; every other line still counts, one that does not parse included, and #699's
watchdog is otherwise unchanged. The worker keeps at most one pending read per task: a second
request answers `Err("busy")` at once without a write, and the poll treats that as a tick that
repaints nothing. A read the CLI never answers stays pending past the caller's timeout, which costs
one stdin write per task and not one a second, and the worker expires it after 30 s.

**Stop** is fire and forget. Pressing it sets the entry's `stopping` mark and sends one `stop_task`;
the button then reads `Stopping…` and takes no click, so one press is one request. The CLI answers
`success` either way, and the mark clears when its own `task_*` lines end the task or the rows drop
it. A Stop the CLI ignores reads `Stopping…` until the task ends. Sirio does not declare
`perTaskStopAffordance`, so the CLI still kills background agents when a turn is interrupted; on
2.1.326 an interrupt killed no background shell, flag or no flag. The composer's task chip is a
button that opens a popover listing every running task with its description, a kind word (`shell`,
which a Monitor reads too, `agent`, the CLI's own `task_type` for any other, or none) and its Stop,
and no tail. It closes when no task is running, and Escape closes it before it would cancel the
turn. The Narrow and Minimal composer rows keep the count as a disabled row of ⋯ and have no
popover. On the Trace card, an agent's lane carries a Stop while its task is running; every task
whose Agent call the card does not draw as a lane (a shell, a Monitor, an agent of an earlier turn)
is a row of the card's Background group, so each task has one place there. The Trace tab lists every
task in a strip under the tree, drawn once the tab has a turn, with its state, a Stop while the task
is running and, for a shell with no refusal, its tail.

**A Monitor's own turns** follow A2's unprompted rule above. The CLI starts a turn of its own for
each Monitor line and for a shell's natural end; a shell or Monitor stopped with `stop_task` goes
`idle` with no turn, and a stopped agent does start one, with no `running` line before it in the
probe, so A2's rule does not see it. Any `result` is a `TurnEnded`, whether or not Sirio has a
prompt in flight (but an `is_error` result that closes a prompt Sirio sent is a `TurnFailed`, which
holds the queue: see Failed turns and Retry): it adds a turn footer, stops streaming, sends the next
queued prompt and disarms the watchdog. So each CLI-started turn leaves a footer, and a prompt sent while one runs can be
shown finished, and the next queued prompt sent, at that turn's `result`. That is existing
behaviour, not changed here. A Monitor is a `local_bash` task, so it has the shell's entry, tail and
Stop. How a Monitor expires is not probed; an expiry with no terminal line still ends its entry,
because the rows are the liveness signal.

**A background shell outlives a chat's close and a reconnect (#765, a known limit).** It runs in its
own session and process group, so killing the CLI's group does not reach it, and the registry's
clear does not end it: after a reconnect Sirio neither shows it nor stops it.

**Errors and notices (A7): what each frame becomes.** Five CLI frames are new to the chat: the
`system/api_retry`, `system/notification`, `system/model_refusal_fallback`,
`system/model_refusal_no_fallback` and `system/informational` subtypes. The floor already sends
the first three. All of them ride the existing `SessionNotice` queue; there is no new `ChatEvent`.

- `system/api_retry` sets the status line to `Retrying {attempt} of {max_retries} in {seconds} s:
  {cause}`. Seconds are `retry_delay_ms` over 1000, rounded up, at least 1. The cause is `no
  response` when `no_response` is an object, then by `error`: `overloaded`, `server error` or
  `rate limited`; any other error reads `error {status}`, or `connection lost` with no status. The
  CLI sends the frame before any content and never for a stream that already began.
- `system/notification {key, text, priority, color?, timeout_ms?}` sets the status line to the
  CLI's `text`.
- `system/model_refusal_fallback` and `system/model_refusal_no_fallback` become an `info` row with
  the frame's `content`, as it is. The CLI's own sentence already names both models, so Sirio
  builds none.
- `system/informational` becomes an `info` row, or an `info-warning` row at level `warning`.
  An empty `content` adds nothing.

An `info` or `info-warning` row is a notice like the rate limit's, but it is stored (`"info"`,
`"info-warning"`) and restored; the rate limit's `Warning` is still never persisted. All CLI text
goes through `visible_text`: `text` of a notification as one line, every `content` and the startup
text with newlines kept. Rows and the status line are plain text, never markdown.

**The status line.** One line above the composer, selectable text. It shows a retry, or the best
live notification. A notification is kept for `timeout_ms`, or 10 s without it; a duration the
CLI sends (`timeout_ms`, `retry_delay_ms`) is capped at a day. The order is
`immediate`, `high`, `medium`, `low`, newest first among equals; an unknown or missing priority
counts as `medium`. A notification with the key of one already held replaces it and restarts its
timer. The tone is the frame's `color` when that is `error` or `warning`, else plain.
`surface.chat.read` has it as `statusLine`: `""` when nothing shows, else `{source, text, tone,
held}` (`key` and `priority` too for a notification); `held` counts live notifications, the one
shown included.

A retry line clears on content (text, thought, a tool call started, updated or completed, a plan),
turn end, an interrupt (`cancel_turn`), a `TransportError`, a `Timeout`, the event source closing
(`event_source_closed`), a new connection (`start_connection`, through `clear_all`) and its own
safety expiry. A notification clears only on its own timer, or on `start_connection`, so it can
outlive the turn (the CLI sends `stop-hook-error` just before the `result`). Clearing is per
source, since one drain can hold both. Each timer removes only its own entry, matched by a
sequence number from a counter that never resets in the chat's life, so an old timer never clears
a newer line.

**An answer the CLI did not stream is drawn.** This is the spec's A7 deviation "A stream that
fails midway". When a stream breaks midway, the CLI asks again without streaming and sends the
answer as one `assistant` message with no stream events. Sirio draws text from stream events, so
that answer used to be invisible. An `assistant` line now draws its text unless one of these
holds: the line has no id at all; the line belongs to a subagent (its `parent_tool_use_id` is set:
it draws nothing at the top level; its text, thinking and tool calls go into its card, and a
line whose parent opened no card draws nothing at all); the message's id was streamed; the line
is synthetic (the exhaustion's sentence; a top-level synthetic line that carries
`local_command_run` is a command's output instead, drawn as its own row: see A9 below); a text
delta arrived outside any open message (the fixture's `state_text`, which repeats its text in the
`assistant` line); a message with no id is open. When the last row that turn was a chunk, the text
starts with `"\n\n"`, so it is not glued to the cut reply.

Known limit: the notice queue is drained on any signal, so a notice can be applied before chunks
queued ahead of it. A `Retrying` can then be cleared at once. An `Info` row can land above the end
of the text it follows; the tail of the refused text then opens a row below the `Info` row, and an
unstreamed answer joins that tail without a `"\n\n"`. A thought still streaming when an `Info`
row lands is settled (`settle_open_thought` runs before the CLI's notice rows), and the rest of
the thinking opens a second thought row. The CLI sends a refusal notice after its
stream ends, which keeps this rare.

**Failed turns and Retry.** An `is_error` result of a prompt Sirio sent is `ChatEvent::TurnFailed`, not
error text and `TurnEnded` (a Stop, a CLI-started turn, `error_max_turns`, `error_max_budget_usd`, an error
`result` with no text and a local command's echo keep today's events). The agent stays up and Retry resends
`last_prompt` on the same client (after a lost client, with `--resume` where `LaunchSpec::resumes_on_retry`).
Queued messages are held: the next send, Retry's or the user's, lifts the hold, and the queue drains only at
that send's `TurnEnded`.

A `TurnFailed` is shown whether or not a turn of ours streams: its error row, its Retry and the hold. With
none streaming, a late `TurnEnded` was taken as the prompt's end (after a Stop and a quick resend, or when a
turn the CLI started ended while the prompt ran), and a real failure must not vanish with it. The one case
dropped is the error answer to the prompt Stop cancelled, the late end of the stopped turn: it leaves no error
row and no hold, and only while a Stop's end is pending (`Chat::stop_end_pending`, set by Stop and settled by the
next `TurnEnded` or `TurnFailed`, a new process or a new conversation). A failure shown after such a stray end has
no prompt to resend (the end cleared `last_prompt`), and relaunching an agent that is up would only kill it, so
its row has no Retry (`retry_action` answers `None`, and the row is pushed with `retryable: false`): it keeps OK, a
held queue reads "Waiting: send a message.", and a limit card does not cover it or offer Try again.

**Message actions: Copy, Quote, Continue and a stopped turn's label** (`sirio_ui::chat::message_actions`;
spec `docs/superpowers/specs/2026-11-23-ely-chat-message-actions-design.md`). Every user message and every
finished reply has a row of actions under it, built in Sirio from Ely's parts with no vendor change: Ely's
`MessageActions` for Copy (the entry's `text`: a reply's Markdown source, a user message as sent with its quote
block), an Ely `IconButton` for Quote, and Ely's `continue_button`. `ActionsFrame::row` is the one place that
decides what a row draws; the drawn row, the socket's readout and its verbs all read it. The row under the last
reply of the transcript is always drawn once its turn is over (so, after a Stop before any reply, an older
turn's reply stays drawn beside the footer's lone Continue); every other row is drawn on hover (`group_hover`) and keeps its
space when hidden, so hovering moves nothing. A reply that is still streaming has none, and a folded turn stands
in for itself with one row that has none. The row is a sibling of a message's selectable text, never inside it,
and it animates only for a press (Ely's `CopyButton` runs once per press): the `idle_cost` scenario is what
notices a loop.

**Continue** sends the prompt `Continue` as a visible user row through `submit_prompt`, the one wire path; there
is no second resend path. It is offered when the last turn ended `MaxTokens`, `MaxTurnRequests` or `Cancelled`
(`ContinueReason::from_stop_reason`, set by `settle_turn`). That reason lives in memory only, so a restored chat
has none, and it is cleared by a failure (`fail_turn`: that row has Retry), by every `submit_prompt`, every new
connection and every new, cleared or opened conversation. It sits on the last reply of the last turn, or, when
that turn has no reply (a Stop during a tool call), as a lone button on its footer. `continue_action` runs
Retry's own table (`retry_action`) on the state the agent is in: the client up is `Resend`; gone, with a launch
that resumes a known session (Claude), `ResumeThenResend`; gone otherwise (ACP), `RelaunchToComposer`, which
Continue maps to none, so it is hidden: an ACP chat that restarted has lost the conversation. It is hidden too
while a turn runs, the agent connects or the queue is held (`continue_action_now`, with `retry_refusal`'s
causes). A press sets `last_prompt` to `LastPrompt::continue_prompt()` and calls `dispatch_resend`, which Retry
calls as well. A stopped turn's late end that arrives after the user sent the next prompt (`stop_end_pending`
while a turn streams) offers none, and an ACP agent's error answer to the cancel ends the turn as `Cancelled`,
so Continue is offered as after a clean Stop. The reason is read from the same stop reason as the footer's
label (`stop_reason_label` for Claude), so a wrong label moves both.

**A stopped Claude turn ends `Cancelled`.** In `Fold::apply_result` a result that follows Sirio's own interrupt
ends the turn with the stop reason `Cancelled`, whatever its `subtype` or `stop_reason` say. The real CLI writes
`error_during_execution`, `stop_reason: null`, `terminal_reason: aborted_streaming` and no `result` text
(`sirio_claude/tests/fixtures/trace_result_interrupted.json`), and a `result` text that some CLI did send is not
pushed as a reply chunk. The footer reads "cancelled" and `is_stopped_reason` holds for Claude as for ACP. A Stop
with an item queued still sends the item (the redirect). `stop_reason_label` reads an `error_max_turns` subtype
before the stop reason, because that result can carry `stop_reason: "tool_use"`.

**Quote** (`chat/quote.rs`). One quote at a time: Quote on a row (the whole message) or Quote selection in the
transcript menu (a selection inside one entry) fills `Chat::quote` and focuses the composer, and Ely's
`QuoteReply` above the field is its card (one line, the quote's non-blank lines joined by spaces; its cross clears
the quote). On a send, `join_quote` puts a Markdown `> ` block at the head of the prompt (an empty quoted line is
`>`), then an empty line and the typed text. The author is never sent. The block is joined after the composer's
mentions are assembled, so the quote is never parsed for `@path`: a quoted path stays text. A typed draft that is
a slash command (`is_slash_command`: `/` and a letter, so `/compact` and not `/etc/hosts is wrong`) goes without
the quote, which stays held, because the agent reads a command at the head of the prompt. From there the quote is
prompt text, so the queue, Retry, persistence and a restore carry it with no new field, and `split_quote` is the
one reader of it (leading lines all starting with `>`, then an empty line or the end). It draws the user row's
card (author "Quote": the author was not sent), names the turn's fold row and the rail's tick by what was typed
after the block (`headline`), and, on a hand-back, puts the block back in the card and the rest in the field
unless the composer already holds a quote or a draft. A leading `>` block typed by hand reads as a quote too; the
agent gets the same text either way.

**The debug surface of the actions** (debug builds only; a release build serves none of it).
`surface.chat.transcript` has the verbs `copy` and `quote` (by `entry`), `continue` (no entry: Continue is on at
most one row) and `quoteSelection`. Each is refused, with the reason, when the row or the menu would not offer it.
`quote`, `continue` and `quoteSelection` run the click's handler; `copy` writes the clipboard itself and skips Ely's
`CopyButton` (no check-mark). A verb does not check that a button is visible: `copy` and `quote` accept a row shown
on hover whose buttons are hidden, or scrolled off screen; what is refused is a row that draws no such action (a
folded turn's) and a Continue that is not offered or not drawn. `surface.chat.read` gives, per
row, `actions` (`copy`, `quote`, `continue`, comma-joined), `actionsShown` (`always`, `hover` or `none`),
`actionBounds.<copy|quote|continue|row|quoteCard>` (`[x, y, width, height]` of what the last paint drew: a hover
row paints no button until the pointer is over it, and `row` is always given) and a user row's `quote`; and for
the chat `continue` (`none`, `resend` or `resume`), `continueRow`, `composerQuote` and `composerQuoteBounds`. The
card's cross has no hook, because Ely's `QuoteReply` exposes none and the vendor is not changed: the E2E clicks
the right end of `composerQuoteBounds`, and a click that misses leaves the quote and fails. Proof:
`Scripts/Tests/test-chat-message-actions-e2e.sh` (`docs/agents/e2e-tests.md`).

**Why Claude Code could not start.** A CLI that fails before the session writes an error `result`
as its first stdout line, in place of the `initialize` answer, with `startup_failure_reason` and
`errors`. Sirio reads it during the handshake, because it comes there and nowhere later (every one
seen live was stdout line 0; a result after the `initialize` answer is out of scope). The launch
fails with `ChatError::Startup(text)`. The text is built from these parts, joined by a blank line:
the reason's sentence, the `errors` lines, and, for `invalid_config_file`, `File: {path}` with
`Backup: {path}` on the next line when there is a backup. An unknown reason reads
`Claude Code could not start ({reason}).` and then the CLI's lines. A result with no reason but
with errors, on an attempt that is not retried, reads `Claude Code could not start.` and its
errors. With no result, or a reasonless result with no errors and no config file, the text is
`Claude Code exited before it started` followed by the exit code and the stderr tail. These two
parts (`child_exit_report`, `stderr_tail_report`) are the ones a death mid-session also shows, after
its own `the Claude agent stopped` opening. The launch error branch in `sirio_ui::chat` shows
`visible_text(text, true)` as the row, with no prefix, kind `Connection` (not
`classify_connection_error`, since the CLI's lines could say "requires authentication") and still
retryable. Every other launch error keeps `could not launch ACP agent: …`.

A reason is final on any attempt. A resume that fails with no reason (a session the CLI does not
know) still retries without the resume, as before. A refused resume no longer leaves a turn behind:
the fresh session has no "ended" footer.

**The variable.** Without `CLAUDE_CODE_STARTUP_FAILURE_RESULTS=1` the CLI writes a result only for
`org_config_required_unavailable`, `org_config_refused` and `config_file_invalid`; every other
reason ends with stderr and exit 1. So `LaunchLine::chat().env` sets it, and `worker.rs` applies
that env to the CLI process the native chat starts. It is not set in Sirio's own environment, in a
settings file, in `LaunchLine::usage_probe()` or in an ACP launch. The CLI's own children (tools,
hooks, MCP servers) inherit it, as they inherit the other two variables in that list. The floor
(2.1.257) ignores it and writes no result with a startup reason (it still writes the reasonless
error result for an unknown `--resume`, which the resume retry rests on). Sirio never reads or
writes `.claude.json`.

**Proof and limits.** E2E: the `notice_*` and `startup_*` scenarios in `docs/agents/e2e-tests.md`.
Live (`#[ignore]`, `acp_conformance.rs`): `claude_reports_why_it_could_not_start` and
`claude_reports_api_retries_and_unstreamed_answers`, last run against CLI 2.1.327. Run them one
CLI at a time, from `rust/`:

```sh
TMPDIR=/var/tmp/sirio-live cargo test -p sirio_agents --test acp_conformance -- \
  --ignored --nocapture --test-threads=1 \
  claude_reports_why_it_could_not_start claude_reports_api_retries_and_unstreamed_answers
```

`session_writes_lost` (sent only on ENOSPC or EDQUOT, as the CLI exits) is not shown; issue #793
keeps it.

**Usage and limits (A9).** Three things: the rate-limit notice, a local command's output and the
`/usage` card. Wire facts are in the spec's A9 Deviations block,
`docs/superpowers/specs/2026-11-15-claude-protocol-parity-design.md`.

**The rate-limit notice.** The CLI sends `rate_limit_event` only to a claude.ai subscriber or a
gateway sign-in (never to an API-key session), after the answer and before `result`, and only when
the state changes. `RateLimitPush::parse` (`sirio_claude::message`) reads `status`, `rateLimitType`
(the window), `resetsAt` (epoch seconds), `limitScope`, and the fill: the top-level `utilization` (a
0-1 fraction) or else the named window's entry under `unifiedWindows`. The fill is multiplied by 100
(`to_percent`), then `sirio_claude::whole_percent`: `(value + 1e-9).floor()`, clamped to 0-100, so
`0.57` reads 57. An empty token counts as absent. The fold (`claude/events.rs`,
`CliMessage::RateLimit`) makes a `SessionNotice::RateLimited` for every status except `allowed` and
an empty one. The dedup key is `(status, window, scope)`: a repeat adds no line, a change of any of
the three does, and an `allowed` or empty push clears the key, so the same warning is shown again
after the plan had room. Known limit: a warning on a second window leaves the event's top level
unchanged (the second window shows only under `unifiedWindows`), so it has the same key and adds no
line.

`sirio_ui::chat::limit_notice` writes the sentence. A part with no value is left out.

A `rejected` status with a `resets_at` is a limit card (`chat::limit_card`: Ely's `Alert` and `Countdown`) in
the warning's place; it covers its failed turn's error row, with no Retry until the reset has passed. A row with
no prompt to resend (the failure after a stray end, above) has no Retry and is not covered by the card.

- `allowed_warning`: `Approaching the {window} usage limit: {n}% used, resets at {time}.` The
  percent is capped at 99, since a warning is not a refusal. It never says "reached".
- `rejected`: `{Window} usage limit reached ({scope}), resets at {time}.`
- Any other status: `{Window} usage limit: {status}, resets at {time}.`
- With no window, the window word goes: `Approaching the usage limit`, `Usage limit reached`,
  `Usage limit: {status}`.
- Window words: `five_hour` 5-hour, `seven_day` and `seven_day_overage_included` weekly,
  `seven_day_opus` weekly Opus, `seven_day_sonnet` weekly Sonnet, `overage` extra; at the start of
  a sentence the first letter is upper case. An unknown token shows as sent.
- Scope words: `service` your individual spend limit, `group_pool` your team's pooled budget,
  `channel` your channel's monthly spend limit; any other value shows as sent.
- The time (`reset_time`) is local: `%H:%M` when the reset is today, `%a %H:%M` one to six days
  later, `%-d %b %H:%M` for any other date, past ones included.

Every CLI token goes through `visible_text`. The row is a `Warning` notice, so it is never
persisted, as before. The CLI's own refusal sentence in a failed `result` is a `TurnFailed` (see Failed
turns and Retry): an error row, which the limit card covers while it counts and while it offers Try again.

**A local command's output.** `/usage` and `/context` are answered by the CLI itself, with no model
call. The answer, already in 2.1.301 (the oldest version probed above the floor; 2.1.258-2.1.300
were not probed), is a top-level synthetic `assistant` line (`model: "<synthetic>"`) that carries
`local_command_run: {command, args}`, then a `result` with `num_turns: 0` and `local_command`. The
fold draws a synthetic line only when it is top level and carries the marker; it then pushes
`SessionNotice::LocalCommandOutput {command, text, report}` and the next chunk opens a new row. The
rules:

- Empty text draws nothing unless the card can read the report (it names `session` or
  `rate_limits`); a report with no text is then still an answer.
- A model's answer that carries the marker, a subagent's line, and a marker of the wrong type are
  left to the ordinary rules; a wrong type costs the field, never the line.
- A failed `result` that repeats the text just drawn adds no second chunk. The remembered text ends
  with its turn, so the same words as a later turn's failure are drawn.
- The floor (2.1.257) sends no marker, so its `/usage` draws nothing, as before; the turn still
  ends and no spinner stays.

`Entry::CommandOutput {command, text, report}` is plain text, never markdown. The command and the
text go through `visible_text` (the text keeps its newlines) when the row is made. It is never
persisted (the persistence mapping returns `None`): it states the account as it is now. A copy
takes `/{command}` and the text, or `Usage` and the card's lines when there is a card. The text is
drawn in the code font under the command's name, each line unwrapped; a long one scrolls sideways.
`surface.chat.read` has the row as `kind: command-output` with `command` and `text`, and `card` and
`headline` when a card is drawn.

**The usage card.** `UsageReport::parse` (`sirio_claude::usage`) reads `usage_report` field by
field, so a field the CLI changed costs that part and not the card. It is `None` unless the report
is an object that has `session` or `rate_limits`; the row then falls back to the text. `rate_limits`
or `limits` absent, null or of a wrong type reads as unavailable; `limits: []` reads as none
reported. A row that is not an object is dropped, and a field of a wrong type is absent, never zero,
except the booleans: a missing or wrongly typed `is_enabled` or `is_active` reads `false`, so an
`extra_usage` with no boolean draws `Extra usage: off`. `usage_card.rs` builds the card once as
lines, and the drawing, the copy and the read row all come from them. A part with no value is left
out, and a row with no part at all is dropped:

- `This chat: $1.50 · API 1m 5s · total 1h 2m · 10 lines added, 2 removed`, then one line per
  model: `{model}: 1k in · 3k out · 50k cache read · 700 cache write`.
- The plan's rows under one heading per group, in the order the groups first appear (`Session`,
  `Weekly`, any other group as sent). A heading shows only over rows that were drawn. A row reads
  `{name} · {p}% · resets at {time} · {severity}`, the last part only for `warning` and `critical`,
  as the word the CLI sent. The name is the scope's `display_name` (an empty one counts as
  absent), else `Current session` (`session`), `All models` (`weekly_all`), or the `kind` as sent.
  The percent is the row's `percent` as sent (already 0-100), through `whole_percent`. The reset
  uses the same time format as the notice.
- `Plan limits: unavailable` or `Plan limits: none reported`; the second also stands for rows that
  all held nothing to draw.
- `Extra usage: off`; `Extra usage: $12.34 of $50.00 this month` (amounts are minor units; USD
  reads `$`, another code reads `12.34 EUR`, none reads the bare number); `... this month` with the
  used amount only; `Extra usage: on` when no used amount is known.

The bar sits between the name and the rest, only for a row with a percent. Its colour follows
`severity`: `warning` the warning colour, `critical` the danger colour, anything else the accent.
The first active row's name is bold; `headline` in the read row is that name, `""` with none. Every
string the CLI sent goes through `visible_text` once, in `usage_card.rs`.

**Proof.** E2E (`docs/agents/e2e-tests.md`, A9): `limit_notice`, `usage_text`, `usage_floor`,
`usage_card` and `usage_unavailable`. Three live tests in `acp_conformance.rs`, all `#[ignore]`,
in both nextest skip lists. Run one CLI at a time, from `rust/`:

```sh
TMPDIR=/var/tmp/sirio-live cargo test -p sirio_agents --test acp_conformance -- \
  --ignored --nocapture --test-threads=1 \
  claude_answers_usage_locally claude_reports_rate_limits_through_a_gateway
```

A run counts only when it prints `claude reports <version>` and no `SKIP:` line (a SKIP passes, and
the version SKIP prints `claude reports ...` first). The two fake-API tests use a scratch HOME and
`CLAUDE_CONFIG_DIR` and no network.

- `claude_answers_usage_locally` (needs 2.1.301): against `fake_limits_api.py`, `/usage` gives the
  marker and a `result` with `num_turns: 0` and `local_command: usage`, and the API logs no
  request; a following `say hi` logs one, so "none" is not a logger that never writes.
- `claude_reports_rate_limits_through_a_gateway` (needs 2.1.327): the same fake API sends
  `anthropic-ratelimit-unified-*` headers. A warning on the five-hour window reads 92 percent with
  the written reset, and an overage refusal carries `limitScope: group_pool` and an error `result`.
  The CLI emits the event only under subscriber or gateway auth, so the token is an unsigned JWT
  with `aud: claude-gateway`, built at run time. It lives only in the CLI's environment, touches
  nothing outside the test's `TMPDIR` and is never printed. Before any CLI that carries it starts,
  `ANTHROPIC_BASE_URL` is read from the finished command and must be `http://127.0.0.1:`, a port,
  then the end of the URL or `/` (`:8080/v1` passes), so it checks the host, not a prefix
  (`http://127.0.0.1:1@example.com/` is refused). `the_gateway_base_url_guard_checks_the_host`
  covers that check and starts no CLI.
- `claude_usage_report_on_account` is run by hand by Enzo; never CI, never an agent. It is the
  only test that touches a real account. It SKIPs unless `SIRIO_LIVE_CLAUDE_ACCOUNT=1`:

  ```sh
  SIRIO_LIVE_CLAUDE_ACCOUNT=1 TMPDIR=/var/tmp/sirio-live cargo test -p sirio_agents \
    --test acp_conformance -- --ignored --nocapture --test-threads=1 claude_usage_report_on_account
  ```

  It runs the user's own `claude` in a fresh directory under `TMPDIR`, with the usage probe's
  launch line (no session file, no setting sources), sends only `/usage` (no model call), and
  checks shape only: the marker, `num_turns` 0 and, when a `usage_report` came, that it parses and
  every limit row has a kind, group and severity. A fresh `/usage` holds no model usage, so the
  four token keys of a `model_usage` entry are checked only when the session already has one; the
  test normally checks 0 models and does not prove those keys. It prints one value-free line:
  `usage_report: present|absent, limits: rows|unavailable, rows checked: N, models checked: M`.

Fixture only, no live proof: every `usage_report` case (its shape comes from the CLI binary and
the SDK's `sdk.d.ts`, since the plan's rows come from a fixed Anthropic URL a fake API cannot
reach), the floor's `/usage` with no marker, `/context`'s wire shape and a failing local command
whose `result` repeats the text. `overageEnabled` is not read.

**A session's name (A4).** A manual rename of a tab (the tab bar's inline editor, the Set Title
modal, or the debug-only `surface.tabs.rename`) reaches every native Claude chat of the tab through
`apply_manual_tab_title`, and the chat asks the CLI to carry it:
`rename_session {title, source:"host", session_id}`
(`ControlRequest::rename_session`). Both fields go to every CLI, because the 2.1.257 floor ignores
them, so there is no version gate. The worker fills `session_id` at write time from its own id (the
launch's, replaced by `init` and by a refused-resume retry), never from the chat's
`agent_session_id`, which is unset until the first turn; 2.1.326 refuses an id that is not its
current session. Auto titles (the first prompt's, the summarizer's) and restore write the tab title
directly and never reach the CLI. A restored chat sends nothing, because whether its title was typed
by hand is not persisted.

**The chat's title state** (`sirio_ui::chat::agent_title`; `agentTitle` in `surface.chat.read`, `""`
until a manual rename, then a JSON string `{title, state[, error]}`). With no client the wanted
title is `pending`. Every connection that becomes ready sends it once (`sent`), since a new process
knows nothing of the last one's answer, and a connection that ends puts it back to `pending` and
clears its refusal and error. An answer (`ChatEvent::SessionRenamed`, carrying the title Sirio sent)
counts only with a client, while the state is `sent` and the title is the one wanted: anything else
is a late answer to an older rename or connection. Success is `accepted`. A refusal (`is_refusal`)
is `retired`: later renames wait unsent until the next connection, and nothing is shown. Any other
error is `failed`, with the warning `Claude Code kept its earlier name: <error>` in the transcript;
a rename that keeps failing warns once per connection. No answer changes the tab's title.

**One way only.** The CLI's `system/session_title_changed` (the echo of an accepted rename, and the
line 2.1.326 prints first when it resumes a titled session, before the handshake answer) stays an
`OtherSessionUpdate` that the chat drops: Sirio never adopts a name the CLI reports. Where the name
lands, per the probe: on 2.1.326 `claude agents --json` lists a live session under it and `claude -p
--resume "<title>"` resolves it, and the transcript gets a `custom-title` line once a turn has
created the file. The floor writes that line and a sidecar but never the `agents` registry, and
sends no echo. The CLI turns control characters into spaces, trims, keeps 200 code points and
refuses an empty title; the tab keeps Sirio's own text.

**The Trace tab** (`TabKind::Trace`, `sirio_ui::trace_tab`) is the full waterfall in the
Secondary half, one per chat, opened by the card's last row. It holds a handle to the chat's
trace, closes when its chat is released (`observe_release`, then `TraceTabEvent::Close`), and is
never saved and never restored, so `surface.layout.read` lists it as `trace` only while it is open.
`surface.trace.read <surfaceId>` (`sirioctl surface trace read`, every build) reports `open`, and for
a chat with a tab the shown `turn`, `turns`, `follow`, `dropped` (the spans the cap left out, 0 with
none, which its header also says) and the visible `spans`, each with `id`, `parent`, `kind`, `state`,
`ended`, `depth` and `folded`. It also reports `background`, the strip's rows as a JSON string
(`taskId`, `kind`, `description`, `state`, `stop`, `tail`, `tailNote`), whenever the tab is open.
`docs/superpowers/specs/2026-10-20-chat-session-panel-design.md` has the panel's design and
`docs/superpowers/specs/2026-10-21-chat-trace-waterfall-design.md`
the folded cards, the Trace card and the tab; `claude_streams_the_lines_the_trace_reads`
(`sirio_agents/tests/acp_conformance.rs`, opt-in because it spends a real turn, off the release
gate) notices the day the CLI stops streaming the lines the trace reads.

**What a response may make clickable or load** is an allowlist, enforced in one place:
`sirio_ui::markdown::build` with `Surface::Chat` (its `chat_links` and picture passes over `chat::file_links`),
run over an assistant entry's text whenever it is built, which is three paths with one policy: a whole `build` (restore, a turn's end), a chunk of a streaming reply (it builds only the tail after the last frozen block, `markdown::stream`) and a frame of the reveal (it builds the revealed tail of a live reply in lookup-only mode, `with_lookup_policy`: it only looks files up in the memo that the build of the received text filled and never asks the disk, so a candidate the memo has not seen is plain text). The text an agent writes can be prompt-injected, so a link, chip or picture in it
survives only as a web URL (`http`, `https`, `mailto`, any case) or as a checked local file (an existing
regular file, retargeted to a `file://` URL; a picture also non-empty and at most 10 MB, and read by its
absolute path). Everything else (`smb:`, `vscode:`, `tel:`, a drive or UNC path, an unresolved path, an anchor)
loses its mark and its text stays, a non-web picture becomes its alt text, and a network or
device path (`//host/…`, `\\host\…`, `\\?\`, `\\.\`) is never even looked up on disk. The disk is asked while
the document is built (memoised per entry), never while it paints (the reveal's frame is lookup-only), and once at a click (`may_open_on_click`). A
link opens only through the view's `ClickGate` (left button, no drag, no live selection in that body) or the
transcript menu's Open link, both calling `Chat::open_reply_link`: a file goes to `ChatEvent::OpenFileAt`, a web
address to `cx.open_url`, anything else nowhere, so a change to either half (the link pass, or the handler) must
keep the other's assumption: nothing but web URLs reaches `cx.open_url`. A drag that ends on a web link selects
and does not open it. A plain click in a reply leaves the composer focused (the press is `prevent_default`ed and
takes no focus; a drag that selects takes it).
`Scripts/Tests/test-chat-session-panel-e2e.sh --only file_links` drives it with real clicks and drags.

## MCP Apps widgets

**What it is.** A tool that declares a UI (`_meta.ui.resourceUri`) gets its page drawn inline, under
its tool row, in a WebKitGTK child window of the Sirio window (wry). It is Linux under X11 only:
everything that touches wry or GTK is `#[cfg(target_os = "linux")]`, `widget_webview_available()`
is false elsewhere, and there the launch sets no variable and the row stays the plain tool row.
The code is `sirio_ui::mcp_widget` (the view, the bridge, the webview), `sirio_ui::chat::widget_slot`
(the slots, the sweep, the read), `chat::widget_lookup` (which call gets a slot) and
`chat::widget_asks` (the asks); the pure protocol half is the leaf crate `sirio_mcp_apps` (CSP,
document, bridge parsing), with its tests on every OS.
`docs/superpowers/specs/2026-11-15-claude-protocol-parity-design.md` (A11) has the design.

**The gate.** A widget needs `mcp_tool_ui_meta_v1`, `mcp_read_resource_v1` and
`mcp_call_result_not_for_model_v1` in `system/init.capabilities`, never in the `initialize` answer.
A widget's call adds `check_permissions: true` only with `mcp_call_check_permissions_v1`. Without the
three there is no notice, no request and no slot. A CLI that refuses one verb loses that feature and
the chat never errors. The native launch sets `CLAUDE_CODE_MCP_APPS_HOST=1` when widgets are
available and removes it from the child's environment otherwise, so an inherited value never passes
through.

**The wire.** The first `mcp__` call of a session asks `mcp_status` (and again only after a miss, a
reconnect, a toggle or a reload; there is no polling, and lookups that arrive during a refresh wait
for it). A call maps to a server and tool by rebuilding the CLI's name, `mcp__` plus the normalized
server, `__`, the normalized tool, and the mapping is kept only when that name splits back into
exactly that pair, no other server has the same normalized name, and the tool's name is its own
normalized form (`ui_tool_for`, `app_call_name`). The page is read with `mcp_read_resource
{serverName, uri}`; the MIME type must be `text/html;profile=mcp-app`, and a wrong type, a blob that
is not UTF-8 or no item for the URI gives a one-line error on the row and no webview. A widget's
own call is `mcp_call {tool, arguments, result_not_for_model: true}`.

**What the widget receives.** The webview is built and the page read when the call is announced,
but neither carries the call's arguments, and `ui/initialize`'s `hostContext` carries none. The
view gets `tool-input` only once the call is known to have run: the slot keeps the input, and the
input and the result go to the view together when the call's result block arrives with `is_error`
false, whatever shape the line's `tool_use_result` has (the fold reports `McpToolItem::Returned`).
The result is rebuilt from the `tool_use_result` when it is an object (a structured result) or an
array (the CLI 2.1.328 sends a text-only success as its content blocks), and from the block's text
otherwise. A result block with `is_error` true is an error or a denial (the CLI sends a string
`tool_use_result` with it): the fold reports `McpToolItem::NotRun`, the widget is closed with
"the call did not run", and the view never gets the input. An interrupted call sends
`tool-cancelled` with no input and closes the widget. This keeps the
arguments of a call the user denied (or a deny rule blocked) from the widget's declared domains.

**Isolation.** The widget's HTML is never the top page. Each widget has its own webview with two
custom schemes, `sirio-widget-relay://<key>/` and `sirio-widget-view://<key>/`: the relay page is
served once (the one-shot state is in that handler's closure) and holds the view in an iframe
sandboxed `allow-scripts allow-same-origin` on the second scheme, so the two never share an origin.
The relay wraps each message the view posts as `{"s":SECRET,"m":<message>}` and sends it to Rust over
IPC; `SECRET` is 32 lowercase hex characters from `getrandom`, per widget, and Rust drops and counts
as forged every body whose `s` is not that secret. Rust to view goes through `postMessage` to the
view's origin, never `"*"`. The webview is built hidden, unfocused, at 1x1, with autoplay off, no
devtools and an incognito (ephemeral) context, so it shares no cookies or storage with Browser tabs.
Its permission handler denies everything, its navigation handler allows exactly the two URLs above
without query or fragment, new windows and downloads are denied, it is no drop target
(`drag_dest_unset`) and shows no context menu, and it runs no initialization script. The view's CSP
is a response header it cannot edit: `default-src 'none'`, `script-src` and `style-src` with `'self'
'unsafe-inline'`, `img-src`, `font-src` and `media-src` limited to `'self'` (and `data:` for images
and media), `connect-src` set to the accepted `connectDomains` or `'none'`, and `frame-src`,
`object-src`, `base-uri` and `form-action` `'none'`; the resource's accepted `resourceDomains` are
added to the script, style, image, font and media sources. After a webview is hidden or dropped,
Sirio flushes the X connection (`flush_x`), or the window stays painted.

**What the bridge allows.** Four requests are served: `ui/initialize`, `ping`,
`ui/request-display-mode` (answered inline) and `tools/call`; every other method gets `-32601`. Of
the notifications only `ui/notifications/initialized` and `ui/notifications/size-changed` act; the
rest are dropped. An inbound message over 1 MiB is dropped, the inbox holds 64, and more than 50
messages in one second drops the rest of that second; a widget over the limit for 5 s in a row is
closed. A widget has at most one open ask, a call before `initialized` is refused, and a call may
only name a tool of its own server that is visible to the app.

**Asks.** A widget's `tools/call` is checked against the server list (`app_call_name`) and, if it
can be shown, becomes a card in the question dock: id from `WIDGET_ASK_BASE` (`1 << 62`), title
`Widget · <server> · <tool>`, the arguments pretty-printed and shown whole, and two rows, Reject
(`reject_once`, preselected) and Allow (`allow_once`), never Always allow, in every permission mode,
including bypass. Only a click approves: Enter, the arrows and the digits do nothing, a click answers
once the dock is armed (500 ms) and only when its press began on that row after the card armed (a
press that began earlier, or on another row, does nothing), and Escape denies. Allow is inert, drawn
dimmed with the hint "Scroll to the end to allow", until the body (the arguments and the card's
details) has been scrolled to its end or fits its box; Reject is never inert. The control verb
`surface.chat.permission` can only reject a widget's card (`reject_once`); any other option is
refused with an error, and `surface.chat.elicitation` `Row(n)` is refused on it. `surface.chat.read`
reports `clickOnly`, `allowArmed` (`"1"`/`"0"`) and each row's `rowBounds` from the last paint. Arguments over 4000 characters, a tool the server does not
list, one hidden from apps, an ambiguous name and a name the CLI would rewrite are refused with no
card (and a note in the widget's `refused` list). Allow runs `mcp_call` off the UI thread and
answers the widget with the result, and a second Allow while that call runs does nothing; a Reject
or any close denies it, and the call's late result is dropped; the card keeps showing Allow then,
since the call was sent and cannot be recalled. Every other end answers the widget `Denied`
exactly once. A Reject (a click, or `reject_once` from the control verb) marks a card that is still
unresolved as resolved; a card already resolved to Allow stays Allow when the widget closes, the CLI
goes away or the session restarts, and only an unresolved card shows expired. The ways a card ends
without an answer are Escape, a dismiss, the UI-side timer at `PERMISSION_TIMEOUT` (5 min), the
widget being closed (the cap, a flood, a forged message, three denials, its own close), the CLI
going away (a transport error, a deadline, a failed send, the event stream closing, even between
turns), a restart, a new conversation or a history session replacing the transcript, and the chat
being released. A model turn ending touches none of them. An Allow whose call is still running when the widget closes is
answered `Denied` at the close, and the call's late result is dropped. After a denial the widget's
calls are refused with no card for 10 s, and after three in a row the widget is closed; an Allow
resets the count. Asks are never persisted.

**What the webview does and does not do.** A widget takes no keyboard input in this version.
Measured on a bare X server and under a window manager, the page counted no key typed over it,
even after a click in it and with the guard below disabled; what keeps keys out is not
identified (Sirio's browser, embedded the same way, does take keys). `build_widget_child` connects `key-press-event` and `key-release-event` handlers that
stop the event on the webview's top-level GtkWindow, which GTK runs before the WebView sees a key:
a guard for any path that would hand GTK a key; no test shows it stopping one. Nothing calls wry's
`focus_parent()` for a widget: it focuses the widget's own X child, not Sirio's top-level
(`browser.rs` still uses it for its own child). A widget is shown before it is sized: on a hidden
GtkWindow `set_bounds` is ignored and the page would keep its 1x1 build size, so its slot would
stay blank and take no click. There is no middle-click paste: the
webview stops button 2 (press and release), because WebKitGTK would paste the user's X PRIMARY
selection into an editable element of the page, which could then send it to its declared domains.
It also opens no option menu (`show-option-menu`), colour chooser (`run-color-chooser`) or print
dialog (`print`); those three have no E2E, only the code. The webview cancels every
file chooser (`run-file-chooser`) and every HTTP authentication prompt (`authenticate`), and the
hyperlink auditing and DNS prefetching settings are off (documented no-ops on 2.54.1, kept for older
engines: an `<a ping>` is stopped by the CSP, and DNS prefetching has no working switch there, a
disclosed gap). A message the view posts straight
to the IPC handler, outside its relay (no secret), closes the widget at the first one, with "the
view posted outside its relay"; forged, oversized, over-cap and non-object messages (a message with the right secret whose payload is not a plain object is dropped, not forged) still count toward the
50-a-second limit. `surface.chat.read` reports each widget's `forged` count, which stays `"0"` for
a legitimate view. WebKitGTK opens a TCP connection for `<link rel=preconnect>` whatever the CSP says, so the
`LinkPreconnect`, `LinkPrefetch` and `SpeculationRulesPrefetch` features are turned off on the
widget's settings (`set_link_features` in `webview.rs`; `SpeculationRulesPrefetchEnabled` is a
preference key, not a feature identifier). When the API is missing or an identifier is not listed,
one constant line per missing switch is logged. The webkit2gtk bindings in use have no feature API, so `webkit_settings_get_all_features`
and `webkit_settings_set_feature_enabled` are resolved at run time with `dlsym`; on a WebKitGTK older
than 2.42 they are absent and those hints stay on. The widget's web process also runs without WebKitGTK's
bubblewrap sandbox (a follow-up).

**Placement.** A widget is mapped only when its slot was drawn this frame and lies wholly inside
the list's viewport, no chat overlay is open (every `*_open` flag and `Popup` of `Chat`, the session
panel in its overlay placement, an external drag), the jump-to-latest disc does not intersect it,
the dock shows no question, and its tab is on screen and not obscured by a host overlay. The
slot's prepaint only records where it was drawn; one sweep, a canvas after the list, runs once the
list has set its viewport and places every widget (`List::prepaint` holds the list state borrowed
while its items prepaint, so nothing reads it there). Unmapping for an overlay, a tab switch or an
obscuring host is immediate, and `place` with an unchanged target does nothing. A widget's `hidden`
in the read also reflects the host's unmap until the next paint's sweep sets it again. At most 6
widgets are live per chat (the oldest beyond that is closed), the height is clamped to
`[80, min(800, 0.8 x viewport)]` px (160 while loading), and all widgets share one pump task that
runs GTK at most 4 ms per 16 ms tick.

**Degrading.** A widget that cannot load (the read fails, the page is wrong, the webview cannot be
built) shows one line on its row and the turn goes on. A closed widget leaves its row with the
reason. Without the gate, on another OS or under another display backend the chat draws the plain
tool row, as before.

**Known gap.** The domain check for `connectDomains` and `resourceDomains` has no public-suffix
list: `https://*.co.uk` passes, because only the label count, the character set, the scheme, IP
literals and local names are checked.
