# The Ely chat page, complete: jump count, your name, and who answered

Date: 2026-12-05. Status: approved by Enzo on 2026-12-05; implemented on this branch. Branch: `feature/ely_migration`.

## 1. Intent

Enzo audited Sirio's chat against Ely's "AI Chat" page, the one that documents `ChatContainer`, `MessageList`,
`MessageBubble`, `MessageAvatar`, `MessageHeader`, `MessageFooter`, `DateSeparator` and
`ScrollToBottomButton`. The page draws its example on a canvas; its source is upstream's
`crates/ely-gallery/src/pages/chat/talk.rs`, and upstream's `ely-chat` `message.rs` and `list.rs` have not changed
since 2026-10-23, so the vendored copies (rev `8d7723ec`) are current. Three things the page shows are missing from
Sirio's chat, and Enzo wants them closed, so that the chat uses these components the way Ely's own example does:

1. **The jump-to-latest button never counts.** Sirio passes `0` to `ScrollToBottomButton`
   (`sirio_ui/src/chat/list_scroll.rs`), so it always reads "Latest", never "3 new messages".
2. **Your messages have no avatar and no header.** Ely's example gives the person a picture or initials and a
   name line with the time.
3. **Replies name the agent only.** `MessageHeader` is built with the agent's name and never gets `.at()` (when)
   or `.model()` (which model answered).

This is the first of three projects agreed for this round, in this order: (1) this one, (2) `bezel_theme` out of
the UI code with zero pixel change, (3) the code ported from bezel-ui/bezel-motion replaced by Ely components where
the role is the same. Projects 2 and 3 get their own designs.

## 2. Goals

- **G1.** While the transcript is scrolled away from its newest row, the jump button says how many agent replies
  arrived since: Ely's own words, "Latest" for none, "1 new message", "N new messages".
- **G2.** Each of your messages carries Ely's user avatar (initials) and a header with your name and when you sent
  it. Your name is the `user.name` git reads in the chat's folder; with none, "You".
- **G3.** Each agent reply's header carries, after the agent's name, the model that answered and when, each only
  when known (model rule in §5.3).
- **G4.** The reply's time and model are saved with the chat, so a restored chat shows them; a chat saved by an
  earlier build shows neither for its old replies.

## 3. Non-goals

- `MessageList` stays unused: Sirio keeps its own `gpui::list` and `ListState` (2026-09-30 spec, LOCAL-CHANGES
  row 26), which the scrollbar, follow mode, turn rail and selection need.
- `Role::Error` / `ErrorMessage` stay unused: the error row with Retry is Sirio's (2026-11-21 spec).
- No token or cost facts in the footer (programme exclusion), no 👍/👎, no Regenerate or Edit (delivery 3 of the chat
  programme), no Stop on the row (2026-11-23 spec).
- No photo: no picture is fetched from GitHub or anywhere else.
- No per-reply model for ACP agents beyond the one selected in the chat: ACP does not name the model per reply.
- The turn footer (`Entry::TurnFooter`, "12:04 · Cancelled") is unchanged: besides the time, it says why a turn
  ended.
- Nothing about bezel: projects 2 and 3.
- No change to vendored Ely: every API used exists (`MessageAvatar::new(.., Role::User, name)`,
  `MessageHeader::at`, `MessageHeader::model`, `ScrollToBottomButton::new(id, fresh, ..)`).

## 4. Anti-goals

The delivery fails, even with every element on screen, if:
- a header names a model that did not answer: the picker's "Default", the literal "Claude Code" that
  `Chat::selected_model_name` falls back to, or today's model stamped on a reply restored from an older save;
- the count includes tool calls, thoughts, notices, your own messages, or a reply that began before you scrolled
  away;
- the count is still shown, or keeps growing, once you are back at the newest row;
- reading your name blocks the UI thread, runs on every frame, or leaves the machine (a perf label, a log line at
  info, a socket reply in a release build);
- the relative times make the chat redraw more often than Ely's `RelativeTime` tick (30 s) per visible header, or
  start any per-frame loop;
- a chat saved by this build no longer opens in the previous release.

## 5. Design

### 5.1 Decided by Enzo

- Scope: the three gaps above; tree-sitter stays (so `bezel-syntax` and `bezel-theme` stay in `Cargo.lock`).
- Your identity: **option B**, git's `user.name` for the chat's folder, falling back to "You"; no network photo.
- The model: **approach C** (§6).
- Order of the three projects: chat, then bezel theme, then bezel ports.

### 5.2 Proposed by me and not contested (Enzo can still correct them)

- The count counts agent replies (`Entry::Assistant` rows), not rows of any kind.
- The time and model are saved with each reply.
- The header time is Ely's relative time ("2 min ago").
- The header shows on every reply, including the several replies of one turn split by tool calls (each already
  carries the mark and name today), each with its own time and model.

### 5.3 What each part does

**Jump count (G1).** The chat remembers where you left: the number of transcript entries at the moment the list
stopped following its tail. The count is the number of `Entry::Assistant` rows at or after that index, computed when
the button is drawn, and passed as `fresh`. It is forgotten when the list follows its tail again (the scroll handler
in `Chat::new` re-pins it; the button's press does too) and whenever the transcript is replaced (restore, clear,
rewind). An index past the end (entries removed) is clamped to the end. A reply that started before you left and
keeps streaming is not counted; each reply that started after counts once, however much it grows.

**Your name (G2).** When a chat is created or restored, Sirio reads `git config --get user.name` in the chat's
`cwd` on a background task, with the helper `sirio_git` already uses for `config --get`
(`git::run_accepting`, as in `remote.rs`). The result, trimmed, is kept on the chat. It follows git's own lookup: the repository's value, else the
global one, and outside a repository the global one; "You" only when git names nobody or fails (my call after the
builder check: the global name is still a name you chose, and it stays on the machine). A change to git's config shows in the next chat opened, not live. The
user row draws `MessageBubble::new(Role::User)` with `.avatar(MessageAvatar::new(.., Role::User, name))` (initials,
no picture) and `.header(MessageHeader::new(.., name).at(t))`, `t` being `Entry::User.at`; an undated message gets
no time. The actions row (Copy, Quote, Continue) stays the bubble's sibling under it, right-aligned, and lines up with
the bubble, not with the avatar.

**Who answered and when (G3, G4).** `Entry::Assistant` gains `at` (the local time the entry was created by a live
reply) and `model: Option<String>`. The header becomes `MessageHeader::new(.., agent_name)` plus `.model(m)` and
`.at(t)` when each is known.

The model, approach C:
1. **What the agent says answered.** Native Claude names the model on each main-thread message: `message_start`'s
   `message.model` (already parsed by `sirio_claude::message`, `MessageLifecycle::Start`, for the Trace), or the
   `assistant` line's `message.model` when no stream events came. The Claude event fold in
   `sirio_chat/src/claude/events.rs` carries it to the UI with the reply it opened (a subagent's messages are already
   filtered out there). An empty or missing name counts as not said.
2. **Otherwise, the model selected in the chat** when the turn's prompt was sent (a queued prompt: when it is
   sent), so that a model picked while the turn runs does not relabel the rest of it: the name of the
   `available_models` option whose id is that selection, or the selected id itself when the catalogue has no such
   option (my call: the id is still what was selected). A turn the CLI started with no send of ours has no such
   moment, nor has a send made before any model was selected: their replies take the selection when the reply's
   entry is created. The value is fixed when the entry is created; a catalogue that arrives or changes later does
   not rewrite it.
3. **Otherwise nothing.** No selected model, or a selected value that is the agent's own placeholder for "no
   override", shows no model. A placeholder is an id equal to `default` in any case (Claude's catalogue) or an
   option whose name begins with "Default" (my call, so that an ACP catalogue's no-override entry, should one exist,
   cannot reach a header either). `selected_model_name()` is not used for this: its
   fallback is the literal "Claude Code".

A name the agent says is shown as the agent says it (`claude-opus-5-5`); a selected one as the picker names it.

**Saving.** `ChatEntry::AssistantMessage` gains `#[serde(default)] at: Option<i64>` (unix seconds, as
`UserMessage.at`) and `#[serde(default)] model: Option<String>`, written only when known. No migration: the entries
are serde inside the chat record, `ChatEntry` does not deny unknown fields, and `UserMessage.at` was added the same
way. The conversions in `sirio_ui/src/chat/mod.rs` (`Entry` ↔ `ChatEntry`) carry both fields.

### 5.4 Readouts for the end-to-end test

`surface.chat.read` (debug readouts, as the richer-messages delivery added) gains: a user row's `name`, a reply's
`model` and `at`, and the jump button's count as `jumpFresh` (absent while the list follows its tail). The button's
words are Ely's, drawn inside `ScrollToBottomButton`, so they are not read out: the captures show them (plan-time
change: the spec first asked for a `label` readout too).

## 6. Approaches considered (the model)

- **A. The model selected in the composer**, stamped when a reply starts. Same for every agent; but with "Default"
  selected the header says "Default", and it is wrong when the agent changes model on its own.
- **B. The model the agent says answered.** Exact for native Claude, which names it per message; ACP agents name
  none per reply, so they would show nothing.
- **C. B where the agent says it, otherwise A, but never a placeholder.** **Chosen by Enzo.** True for Claude even
  when the model changes mid-session, still useful for the others, and it follows the 2026-09-30 spec's "metadata
  appears only when known".

The rest has one sensible way each (§5.3): a remembered index for the count rather than a counter bumped at every
push site (one field, and correct across replace/rewind by clamping); a git read once per chat rather than per
frame; serde-default fields rather than a migration.

## 7. Proving it

End to end, in the shape the chat deliveries already use: extend `Scripts/Tests/chat_richer_messages_e2e.py` (run by
`Scripts/Tests/test-chat-richer-messages-e2e.sh`), whose isolated worlds have a native Claude stub
(`Scripts/Tests/stubs/richer/claude`) and an ACP stub (`.../richer/opencode`), with a scenario `headers`:

- **Claude, model said:** the stub's `message_start` names `claude-test-model`; the reply's `model` is that and its
  `at` falls inside the turn. After Sirio restarts, the restored reply has the same `model` and `at`.
- **Claude, nothing said, `default` selected:** `model` absent.
- **ACP:** the stub's catalogue selects a named model; the reply's `model` is that name.
- **Your name:** a world whose repository config has `user.name = Ada Park` reads `name` "Ada Park"; a world with no
  `user.name` anywhere (`GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` pointed at empty files) reads "You"; a world whose
  repository has no `user.name` and whose HOME's `.gitconfig` says `Grace Lin` reads "Grace Lin". (Plan-time change:
  the harness opens chats only in its repository, so a folder that is not one rests on git's own lookup, which reads
  the global file there too.)
- **Count:** with the transcript scrolled to its top, a turn with two replies split by a tool call and a thought
  gives `fresh` 2 and "2 new messages"; pressing the button follows the tail again and the readout goes away;
  scrolling away with nothing arriving reads "Latest".
- With `--display`, captures of a user row, a reply header and the counting button, kept in `--out-dir` with the
  socket transcript.

Every new check is shown to go red under a mutation before it counts (the message-actions delivery shipped checks
that could never fail). Two units are proven in isolation, their failure lists written before their code: the count
(counts a tool row, a thought, a user row, a reply begun before leaving; counts after the return; panics when entries
shrank below the index) and the model choice (shows "Default" or an option named "Default…", shows "Claude Code", prefers the selection
over what the agent said, shows an empty name, drops a selected id the catalogue does not list).

## 8. Constraints

- Ely's look for every component used ("Aspetto di Ely", 2026-10-25); no vendored change.
- Perf labels stay content-free `&'static str`; your name never goes into one.
- `feat:` commit: the first of the 0.50.1 cycle, so this PR moves the version to 0.51.0 with
  `Scripts/set-workspace-version.sh`.
- Iterate with `cargo build/test -p <crate>` (`sirio_chat`, `sirio_persistence`, `sirio_ui`, then `-p sirio`,
  since a public field can break downstream literals); `Scripts/ci.sh` only on Enzo's request.

## 9. Left to the builder

- How the Claude model reaches the UI (a new `ChatEvent` variant or a field on an existing one) and where the UI
  holds it until the reply's entry is created.
- Where the "left at" index is set: the list's scroll handler runs while `ListState` is borrowed, so anything it does
  goes through `cx.defer` (see the comment in `Chat::new`).
- The exact layout of the user row with Ely's avatar beside the bubble and the actions row under it.
- Whether a real ACP catalogue (Codex, Pi, OpenCode, omp) offers a no-override entry under another id or name: check
  it in the opt-in live tests or the agents' own catalogues, and widen the placeholder rule if one does.

## 10. Not verifiable here

macOS and Windows looks (Enzo's hand check); the relative time's i18n beyond English (Sirio ships English).
