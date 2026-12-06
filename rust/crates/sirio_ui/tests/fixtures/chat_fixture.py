#!/usr/bin/env python3
"""Deterministic ACP v1 agent for the sirio_ui chat-surface drawn tests.

Modes (argv[1], optional argv[2] is a scratch directory):

  staged <dir>     Stream chunk "first ", block until <dir>/go exists, then
                   stream the rest of a rich turn (second chunk, thought,
                   tool call, usage update, end_turn). The go-file gate makes
                   the "transcript grows in place" assertion deterministic:
                   the fixture cannot emit chunk two before the test allows it.
  permission       On every prompt, request a permission with Allow/Deny
                   options, read whichever answer the client sends, and end
                   the turn.
  permission-unrenderable
                   Request a permission with no options and no structured
                   question, read the client's cancellation, and end the turn.
  subagent         Emit a Task tool call followed by a nested Read call. One process handles several prompts, so both
                   answers can be exercised against one connection.
  question         On every prompt, ask a structured question with no wire
                   options (F-CHAT-25 text answers), read the answer, echo
                   it back as an assistant chunk, and end the turn.
  question-options On every prompt, ask a structured question WITH wire
                   options (F-CHAT-25 listed-option answers): the client
                   must render clickable pills instead of a text field.
                   Read the chosen option id, echo it back, end the turn.
  question-expire  Ask a question and end the turn without reading an
                   answer: the client must expire the card (F-CHAT-27).
  plan             Publish a plan, request approval with Approve/Keep
                   options, read the answer, advance the plan entries, and
                   end the turn (F-CHAT-24).
  cancel           The first prompt streams a partial reply then waits for a
                   session/cancel notification and answers the prompt with
                   stopReason "cancelled". Later prompts complete normally.
  plain            Every prompt completes immediately: one chunk, end_turn.
  reply-file <dir> Every prompt is answered with the text of <dir>/reply.md as one chunk, then
                   end_turn: a way to put an exact Markdown document in the transcript.
  death-then-ok <dir>  On the first invocation (no <dir>/died marker) stream a
                   partial reply and die; later invocations stream normally.
                   Lets the drawn Retry click be followed by a real recovery.
  richer           The agent of Scripts/Tests/test-chat-richer-messages-e2e.sh, over ACP. Its start, every
                   `session/new` and every `session/prompt` is appended to $SIRIO_STUB_LOG as
                   `<kind>\t<pid>\t<json>` (kinds `start`, `session_new`, `prompt`, `cancel`, `cancel_answered`), the prompt's JSON
                   being `{"text": ..., "sessionId": ...}`. The prompt's text picks the turn, and what
                   a retry resends is the same text, so a turn that fails does so on the FIRST prompt
                   of that text only (counted over every process in the log):
                     `fail prompt`  streams a partial reply, then answers the prompt with a JSON-RPC
                                    error and stays up; the next `fail prompt` answers `recovered`;
                     `die`          streams a partial reply and exits mid-turn (status 17); the next
                                    `die` answers `recovered`;
                     `cancel fail`  streams a partial reply, waits for `session/cancel`, then answers
                                    with a JSON-RPC error: the late end of a stopped turn (the log gets a
                                    `cancel` line when the notification arrives and a `cancel_answered`
                                    line once the error is written);
                     `max tokens`   streams a cut reply and answers stopReason `max_tokens`;
                     `max turns`    answers stopReason `max_turn_requests`;
                     `max tokens drop`  `max tokens`, then the agent closes its stdin and writes a line that is not
                                    JSON, and exits: the client's error reply to that line cannot be written, which is
                                    how the chat learns the agent is gone with nothing in flight (an exit alone is
                                    not noticed);
                     `slow`         streams a piece every 0.2 s until `session/cancel`, then answers stopReason
                                    `cancelled` (the log gets a `cancel` line);
                     `switch hold` streams `before the switch`, runs a tool call, waits for the file
                                    $SIRIO_FIXTURE_GATE.<n> (n = how often the text was sent, as the claude stub's
                                    `hold` turns do) and streams `after the switch`: two replies in one turn, with a
                                    window between them for the chat's model to be changed;
                     anything else  answers `reply ok`.
                   With SIRIO_FIXTURE_MODELS=1 in its environment, `session/new` carries the `composer` selectors
                   (the model selector, `sonnet` selected, named `Sonnet`), which is how a reply's header names a model.
                   A prompt that opens with a quote block (`> ` lines and an empty line, what Quote puts at its
                   head) picks its turn by the text after the block; the log keeps the whole text, and the
                   prompt's `blocks` (each block's type and, for a link, its uri or name).
  ely-catalogue    Like `composer`, with every catalogue an agent can report: three
                   session modes, models with long names, four effort levels and
                   an 85% context fill. The native pass over the chat's popups.
  effort-full      Like `composer`, but the whole effort ladder an agent can offer, in
                   this order: default, low, medium, high, xhigh, max, ultracode.
                   It starts on "default" and settles on whatever it is asked for.
  effort-stubborn  Like `composer`, but an agent that keeps its own effort:
                   `session/set_config_option` is answered with the effort
                   still at "medium", whatever was asked for.
  effort-error     Like `composer`, but an agent that refuses a change of
                   effort outright: `session/set_config_option` is answered
                   with a JSON-RPC error (the request is still logged).
  effort-codex     Codex's wire shape (codex-acp), as far as the chat reads it: `session/new`'s
                   result itself carries codex-acp's three session modes (read-only, agent,
                   agent-full-access; it starts on "agent") and its selectors `mode`, `model`
                   and `reasoning_effort`, in that order, and no `config_option_update` follows.
                   The effort selector has the id `reasoning_effort` (low, medium, high, xhigh,
                   max, ultra; it starts on "xhigh"), not `effort`, while its category is ACP's
                   standard `thought_level`. The modes are real ones, not a copy of the levels:
                   the chat must keep its mode catalogue. It leaves out codex-acp's
                   `collaboration_mode` and fast-mode selectors.
  effort-pi        Pi's wire shape (pi-acp): `session/new`'s result carries both `modes` and
                   `configOptions`, and the thinking levels (off, minimal, low, medium, high,
                   xhigh; it starts on "medium") are published twice: as the session modes
                   and as an option under the id `thought_level` with ACP's standard
                   `thought_level` category (not `effort`), after a model selector. Setting
                   `thought_level` sends a `current_mode_update` and a `config_option_update`
                   before the answer, as pi-acp does. `session/set_mode`, which pi-acp serves
                   as the same change of level, sends the same two notifications and answers
                   `{}`, so a stray set_mode can never hang the fixture.
  auth-required    initialize advertises one login auth method, then every
                   session/new is rejected with wire code -32000
                   "Authentication required" — ACP's auth_required shape, so
                   the client must draw its dedicated auth banner (naming the
                   advertised method) instead of the generic connection card.
                   Stateless: a Retry launches a fresh process that rejects
                   the same way, which is what makes a second attempt
                   observable.
  broken-transport initialize and session/new succeed, then the first
                   session/prompt answers with a line that is not JSON at all
                   and exits non-zero: the connection itself dies rather than
                   one request being refused, which is the shape that lands
                   the "Agent disconnected" banner. Every invocation starts
                   clean, so a Restart click reconnects and then sits idle.

Every mode answers `session/set_config_option` with the options it advertised
(`ely-catalogue`, `effort-full`, `effort-codex` and `effort-pi` their own, every other mode
`composer`'s, advertised or not), the requested one set to the requested value;
`effort-stubborn` and `effort-error` answer as their entries above say. When the environment variable
CHAT_FIXTURE_CONFIG_LOG names a file, the request's params are appended to it
as one JSON line, before the answer goes out: the file is what a test reads to
see what actually reached the agent.

Wire shapes mirror the sirio_acp integration fixture (acp_fixture.py).
"""

import json
import os
import re
import sys
import threading
import time


SESSION_ID = "chat-fixture-session"

# The modes that advertise composer's commands, options and context fill.
COMPOSER_LIKE = ("composer", "effort-stubborn", "effort-error", "effort-full")

# The modes whose effort selector is tagged with ACP's `thought_level` category under an id other
# than `effort`. They do not advertise composer's options by a `config_option_update`: the
# selectors arrive in the `session/new` result, as with the real adapters.
THOUGHT_LEVEL_MODES = ("effort-codex", "effort-pi")

# pi-acp's thinking levels, in its order.
PI_THINKING_LEVELS = ("off", "minimal", "low", "medium", "high", "xhigh")

# codex-acp's approval presets: (id, name, description, `_meta.kind`). It publishes them twice, as
# the session's modes and as the options of its `mode` selector.
CODEX_MODES = (
    ("read-only", "Ask for approval", "Always ask to edit external files and use the internet", "standard"),
    ("agent", "Approve for me", "Only ask for actions detected as potentially unsafe", "auto_review"),
    (
        "agent-full-access",
        "Full access",
        "Unrestricted access to the internet and any file on your computer",
        "full_access",
    ),
)


def send(message):
    sys.stdout.write(json.dumps(message, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def response(request_id, result):
    send({"jsonrpc": "2.0", "id": request_id, "result": result})


def error(request_id, message, code=-32000):
    send(
        {
            "jsonrpc": "2.0",
            "id": request_id,
            "error": {"code": code, "message": message},
        }
    )


def notification(update):
    send(
        {
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": SESSION_ID, "update": update},
        }
    )


def message_chunk(text):
    notification(
        {
            "sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": text},
        }
    )


def thought_chunk(text):
    notification(
        {
            "sessionUpdate": "agent_thought_chunk",
            "content": {"type": "text", "text": text},
        }
    )


def tool_call(tool_id, title, status, raw_input=None):
    update = {
        "sessionUpdate": "tool_call",
        "toolCallId": tool_id,
        "title": title,
        "status": status,
    }
    if raw_input is not None:
        update["rawInput"] = raw_input
    notification(update)


def tool_call_update(tool_id, status):
    notification(
        {
            "sessionUpdate": "tool_call_update",
            "toolCallId": tool_id,
            "status": status,
        }
    )


def usage_update(used, size):
    notification({"sessionUpdate": "usage_update", "used": used, "size": size})


def composer_config_options():
    """The model and effort selectors a `composer` agent announces."""
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "sonnet",
            "options": [
                {"value": "sonnet", "name": "Sonnet"},
                {"value": "opus", "name": "Opus"},
            ],
        },
        {
            "id": "effort",
            "name": "Reasoning effort",
            "category": "effort",
            "type": "select",
            "currentValue": "medium",
            "options": [
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"},
            ],
        },
    ]


def effort_full_config_options():
    """`composer`'s selectors with the whole effort ladder an agent can offer.

    The values are the ones Sirio splits the list by: `default` is the reset
    (`EFFORT_RESET`) and `ultracode` is Ultracode (`EFFORT_ULTRACODE`)."""
    options = composer_config_options()
    for option in options:
        if option["id"] == "effort":
            option["currentValue"] = "default"
            option["options"] = [
                {"value": "default", "name": "Default"},
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"},
                {"value": "xhigh", "name": "Extra high"},
                {"value": "max", "name": "Max"},
                {"value": "ultracode", "name": "Ultracode"},
            ]
    return options


def codex_modes():
    """codex-acp's session modes: its three approval presets, "agent" current."""
    return {
        "currentModeId": "agent",
        "availableModes": [
            {"id": mode_id, "name": name, "description": description, "_meta": {"kind": kind}}
            for mode_id, name, description, kind in CODEX_MODES
        ],
    }


def codex_config_options():
    """The selectors of codex-acp that the chat reads: `mode` (its approval presets, ACP's `mode`
    category), `model`, and the effort selector, tagged with ACP's `thought_level` category under
    the id `reasoning_effort`. It leaves out `collaboration_mode` and fast-mode."""
    return [
        {
            "id": "mode",
            "name": "Mode",
            "description": "Approval and sandboxing preset for the session",
            "category": "mode",
            "type": "select",
            "currentValue": "agent",
            "options": [
                {"value": mode_id, "name": name, "description": description, "_meta": {"kind": kind}}
                for mode_id, name, description, kind in CODEX_MODES
            ],
        },
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "gpt-6-astra",
            "options": [
                {"value": "gpt-6-astra", "name": "6 Astra"},
                {"value": "gpt-5.6-sol", "name": "5.6 Sol"},
            ],
        },
        {
            "id": "reasoning_effort",
            "name": "Reasoning effort",
            "description": "How much reasoning effort the model should use",
            "category": "thought_level",
            "type": "select",
            "currentValue": "xhigh",
            "options": [
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"},
                {"value": "xhigh", "name": "Xhigh"},
                {"value": "max", "name": "Max"},
                {"value": "ultra", "name": "Ultra"},
            ],
        },
    ]


def pi_config_options():
    """The selectors pi-acp announces: a model selector, then the thinking levels as an option
    under the id `thought_level`, tagged with ACP's `thought_level` category."""
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "openai/gpt-6-luna",
            "options": [
                {"value": "openai/gpt-6-luna", "name": "GPT-6 Luna"},
                {"value": "anthropic/claude-sonnet-5-5", "name": "Claude Sonnet 5.5"},
            ],
        },
        {
            "id": "thought_level",
            "name": "Thinking",
            "description": "Set the reasoning effort for this session",
            "category": "thought_level",
            "type": "select",
            "currentValue": "medium",
            "options": [
                {"value": level, "name": f"Thinking: {level}"} for level in PI_THINKING_LEVELS
            ],
        },
    ]


def pi_modes():
    """pi-acp's session modes: the same thinking levels, published a second time."""
    return {
        "currentModeId": "medium",
        "availableModes": [
            {"id": level, "name": f"Thinking: {level}"} for level in PI_THINKING_LEVELS
        ],
    }


def config_options(mode):
    """The selectors a mode advertises, and answers `set_config_option` with."""
    if mode == "ely-catalogue":
        return catalogue_config_options()
    if mode == "effort-full":
        return effort_full_config_options()
    if mode == "effort-codex":
        return codex_config_options()
    if mode == "effort-pi":
        return pi_config_options()
    return composer_config_options()


def catalogue_config_options():
    """The selectors of a talkative agent: long labels are the point."""
    return [
        {
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "sonnet",
            "options": [
                {"value": "opus", "name": "Opus Extended Reasoning Preview with a very long marketing name"},
                {"value": "sonnet", "name": "Sonnet"},
                {"value": "haiku", "name": "Haiku"},
            ],
        },
        {
            "id": "effort",
            "name": "Reasoning effort",
            "category": "effort",
            "type": "select",
            "currentValue": "medium",
            "options": [
                {"value": "low", "name": "Low"},
                {"value": "medium", "name": "Medium"},
                {"value": "high", "name": "High"},
                {"value": "max", "name": "Maximum"},
            ],
        },
    ]


def advertise(mode="composer"):
    """Advertise slash commands, model/effort config options, and an 85%
    context fill, the way a real agent announces its composer affordances."""
    notification(
        {
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                {
                    "name": "cr",
                    "description": "Code review the diff",
                    "input": {"hint": "<pr#>|<branch>"},
                },
                {"name": "create-plan", "description": "Draft an implementation plan"},
                {"name": "research", "description": "Research a topic"},
            ],
        }
    )
    notification(
        {
            "sessionUpdate": "config_option_update",
            "configOptions": config_options(mode),
        }
    )
    usage_update(170000, 200000)


def advertise_catalogue():
    """The catalogues of a talkative agent: long labels are the point."""
    notification(
        {
            "sessionUpdate": "config_option_update",
            "configOptions": catalogue_config_options(),
        }
    )
    usage_update(170000, 200000)


def answer_set_config_option(request, mode):
    """Log the request, then answer with the options the mode advertised and
    the requested one set to the requested value. `effort-stubborn` is an
    agent that keeps its own level: it answers with every option unchanged.
    `effort-error` refuses with a JSON-RPC error, after logging the request.
    `effort-pi`, asked for a thinking level, first announces the new level as a session mode
    and the options as they now stand, the two notifications pi-acp sends before it answers."""
    params = request.get("params", {})
    log_path = os.environ.get("CHAT_FIXTURE_CONFIG_LOG")
    if log_path:
        with open(log_path, "a", encoding="utf-8") as log:
            log.write(json.dumps(params, separators=(",", ":")) + "\n")
    if mode == "effort-error":
        error(request["id"], "effort cannot be changed")
        return
    options = config_options(mode)
    if mode != "effort-stubborn":
        for option in options:
            if option["id"] == params.get("configId"):
                option["currentValue"] = params.get("value")
    if mode == "effort-pi" and params.get("configId") == "thought_level":
        notification({"sessionUpdate": "current_mode_update", "currentModeId": params.get("value")})
        notification({"sessionUpdate": "config_option_update", "configOptions": options})
    response(request["id"], {"configOptions": options})


def answer_set_mode(request, mode):
    """pi-acp's `session/set_mode`: its modes are its thinking levels, so this is the same change
    as `session/set_config_option` on `thought_level`, announced in the same order: a
    `current_mode_update` with the new id, a `config_option_update` with the options carrying that
    level, then the answer, `{}`."""
    level = request.get("params", {}).get("modeId")
    options = config_options(mode)
    for option in options:
        if option["id"] == "thought_level":
            option["currentValue"] = level
    notification({"sessionUpdate": "current_mode_update", "currentModeId": level})
    notification({"sessionUpdate": "config_option_update", "configOptions": options})
    response(request["id"], {})


def rich_turn(request):
    """The full anatomy of one streamed turn."""
    message_chunk("first ")
    if wait_for_go(sys.argv[2]):
        message_chunk("streamed")
    thought_chunk("thinking hard")
    tool_call("tool-1", "write nonce", "pending")
    time.sleep(0.02)
    tool_call_update("tool-1", "completed")
    usage_update(53000, 200000)
    response(request["id"], {"stopReason": "end_turn"})


def request_unrenderable_permission():
    send(
        {
            "jsonrpc": "2.0",
            "id": 9001,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION_ID,
                "toolCall": {
                    "toolCallId": "tool-unrenderable",
                    "title": "Unknown permission",
                    "status": "pending",
                },
                "options": [],
            },
        }
    )


def request_permission():
    send(
        {
            "jsonrpc": "2.0",
            "id": 9001,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION_ID,
                "toolCall": {
                    "toolCallId": "tool-1",
                    "title": "write nonce",
                    "status": "pending",
                },
                "options": [
                    {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Deny once", "kind": "reject_once"},
                ],
            },
        }
    )


def plan_update(entries):
    notification(
        {
            "sessionUpdate": "plan",
            "entries": [
                {"content": content, "status": status, "priority": "medium"}
                for content, status in entries
            ],
        }
    )


def request_question():
    """A structured question with no wire options: the client must offer a
    free-text answer field (F-CHAT-25) and the answer travels back as the
    selected option id."""
    send(
        {
            "jsonrpc": "2.0",
            "id": 9001,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION_ID,
                "toolCall": {
                    "toolCallId": "tool-q",
                    "title": "Ask user question",
                    "status": "pending",
                    "rawInput": {
                        "questions": [
                            {
                                "header": "Which color?",
                                "question": "Which color should the button be?",
                                "options": [
                                    {"label": "Blue", "description": "The ocean"},
                                    {"label": "Green", "description": "The grass"},
                                ],
                            }
                        ],
                        "_sirioTextInput": {
                            "placeholder": "Type a color",
                            "prefill": "",
                        },
                    },
                },
                "options": [],
            },
        }
    )


def request_question_with_options():
    """A structured question WITH wire options: unlike `request_question`
    (top-level `options: []`, forcing a free-text field), this populates the
    top-level `options` the client renders as clickable pills -- the "listed
    option" arm of F-CHAT-25 that `request_question` deliberately does not
    exercise. Same rendering path as a plain permission request's options,
    just carrying the "Ask user question" title and a `rawInput.questions`
    payload like a real structured question would."""
    send(
        {
            "jsonrpc": "2.0",
            "id": 9001,
            "method": "session/request_permission",
            "params": {
                "sessionId": SESSION_ID,
                "toolCall": {
                    "toolCallId": "tool-q-opts",
                    "title": "Ask user question",
                    "status": "pending",
                    "rawInput": {
                        "questions": [
                            {
                                "header": "Which color?",
                                "question": "Which color should the button be?",
                                "options": [
                                    {"label": "Blue", "description": "The ocean"},
                                    {"label": "Green", "description": "The grass"},
                                ],
                            }
                        ]
                    },
                },
                "options": [
                    {"optionId": "blue", "name": "Blue", "kind": "allow_once"},
                    {"optionId": "green", "name": "Green", "kind": "allow_once"},
                ],
            },
        }
    )


def wait_for_go(dir_path):
    deadline = time.time() + 120
    while time.time() < deadline:
        if os.path.exists(os.path.join(dir_path, "go")):
            return True
        time.sleep(0.02)
    return False


def subagent_turn(request):
    tool_call(
        "task-1",
        "Task",
        "in_progress",
        {
            "description": "Inspect the chat transcript",
            "subagent_type": "explorer",
        },
    )
    time.sleep(0.02)
    tool_call("child-1", "Read chat.rs", "in_progress")
    time.sleep(0.02)
    tool_call_update("child-1", "completed")
    tool_call_update("task-1", "completed")
    response(request["id"], {"stopReason": "end_turn"})


def ely_permission(request_id, title, question=False):
    send({"jsonrpc": "2.0", "id": request_id, "method": "session/request_permission",
          "params": {"sessionId": SESSION_ID,
                     "toolCall": {"toolCallId": "opaque-" + str(request_id), "title": title,
                                  "status": "pending", **({"rawInput": {"questions": [{"question": title}]}} if question else {})},
                     "options": [{"optionId": "allow:this-call", "name": "Run this call", "kind": "allow_once"},
                                 {"optionId": "deny:this-call", "name": "Skip this call", "kind": "reject_once"}]}})


def record_ely_response(directory, message):
    with open(os.path.join(directory, "wire.jsonl"), "a", encoding="utf-8") as log:
        log.write(json.dumps(message) + "\n")


def richer_log(kind, payload):
    """One `<kind>\t<pid>\t<json>` line in $SIRIO_STUB_LOG, when the run names one."""
    path = os.environ.get("SIRIO_STUB_LOG")
    if path:
        with open(path, "a", encoding="utf-8") as log:
            log.write(f"{kind}\t{os.getpid()}\t{json.dumps(payload)}\n")


def richer_seen(text):
    """How many prompts of exactly this text the log holds already, over every process."""
    path = os.environ.get("SIRIO_STUB_LOG")
    if not path or not os.path.exists(path):
        return 0
    count = 0
    with open(path, encoding="utf-8") as log:
        for line in log:
            parts = line.rstrip("\n").split("\t", 2)
            if len(parts) == 3 and parts[0] == "prompt" and json.loads(parts[2]).get("text") == text:
                count += 1
    return count


def richer_gate(number):
    """Waits (for up to two minutes) for the file $SIRIO_FIXTURE_GATE.<number>, which the E2E writes: a turn held half way.
    Returns at once when the run names no gate."""
    base = os.environ.get("SIRIO_FIXTURE_GATE")
    if not base:
        return
    deadline = time.time() + 120
    while time.time() < deadline and not os.path.exists(f"{base}.{number}"):
        time.sleep(0.02)


# -32000 is the wire code `sirio_acp` reads as "authentication required": a failed prompt must not use it.
INTERNAL_ERROR = -32603
RICHER_PARTIAL = ["I started on it. Here is **what I found** so far:\n\n", "- the first point\n- the second\n\n", "The next step is"]
# What `max tokens` writes before the model runs out of room.
RICHER_CUT = "The answer is long, so it is cut off right in the middle of a sen"


# The shell blocks (`!cmd` in the chat) that a prompt carries at its head, in Claude Code's tags: one or more
# `<bash-input>..</bash-input>\n<bash-stdout>..</bash-stdout>\n` (and a `<bash-exit>..</bash-exit>\n` when the exit is not
# 0) and an empty line after them. Output and command arrive with the four tag names neutralised, so the first closing tag
# of each block is the real one. They come before the quote block.
RICHER_SHELL_CONTEXT = re.compile(
    r"\A(?:<bash-input>.*?</bash-input>\n<bash-stdout>.*?</bash-stdout>\n(?:<bash-exit>[^<\n]*</bash-exit>\n)?)+\n?", re.S)


def without_shell_context(text):
    """The prompt less the shell blocks at its head."""
    return RICHER_SHELL_CONTEXT.sub("", text, count=1)


def richer_base(text):
    """The text that picks the turn: the prompt without the shell blocks and the quote block at its head (`> ` lines,
    then an empty line)."""
    text = without_shell_context(text)
    if text.startswith(">") and "\n\n" in text:
        return text.split("\n\n", 1)[1]
    return text


def richer_blocks(params):
    """The prompt's blocks for the log: each one's type and, for a link, its uri or name."""
    blocks = []
    for block in params.get("prompt", []):
        entry = {"type": block.get("type")}
        for key in ("uri", "name"):
            if key in block:
                entry[key] = block[key]
        blocks.append(entry)
    return blocks


def richer_slow(request, text):
    """Streams a piece every 0.2 s (for up to a minute) until the client's `session/cancel`, which it answers
    `cancelled`. The pieces come from a thread so that the one reading stdin can block on the notification, as
    `cancel fail` does."""
    stop = threading.Event()

    def stream():
        for number in range(1, 301):
            if stop.is_set():
                return
            message_chunk(f"slow reply part {number}. ")
            stop.wait(0.2)

    thread = threading.Thread(target=stream, daemon=True)
    thread.start()
    while True:
        line = sys.stdin.readline()
        if not line:
            stop.set()
            return
        if json.loads(line).get("method") == "session/cancel":
            richer_log("cancel", {"text": text})
            break
    stop.set()
    thread.join()
    response(request["id"], {"stopReason": "cancelled"})


def richer_prompt(request):
    params = request.get("params", {})
    text = "".join(
        block.get("text", "") for block in params.get("prompt", []) if block.get("type") == "text"
    ).strip()
    number = richer_seen(text) + 1
    richer_log("prompt", {"text": text, "sessionId": params.get("sessionId"), "blocks": richer_blocks(params)})
    base = richer_base(text)
    if base == "fail prompt" and number == 1:
        for piece in RICHER_PARTIAL:
            message_chunk(piece)
        error(request["id"], "the prompt failed", code=INTERNAL_ERROR)
    elif base == "die" and number == 1:
        for piece in RICHER_PARTIAL:
            message_chunk(piece)
        sys.stdout.flush()
        os._exit(17)
    elif base == "max tokens":
        message_chunk(RICHER_CUT)
        response(request["id"], {"stopReason": "max_tokens"})
    elif base == "max tokens drop":
        message_chunk(RICHER_CUT)
        response(request["id"], {"stopReason": "max_tokens"})
        # An agent that goes away with nothing pending is not noticed. A line the protocol layer cannot read is: it
        # answers it with an error written to our stdin, and that write is what fails. With stdin closed first it fails
        # whenever it happens, not only when it falls after our exit.
        os.close(sys.stdin.fileno())
        sys.stdout.write("not json at all\n")
        sys.stdout.flush()
        time.sleep(2)
        os._exit(1)
    elif base == "max turns":
        message_chunk("Working on it.")
        response(request["id"], {"stopReason": "max_turn_requests"})
    elif base == "slow":
        richer_slow(request, text)
    elif base == "switch hold":
        message_chunk("before the switch")
        tool_call("switch-tool", "a tool call between the two replies", "pending")
        tool_call_update("switch-tool", "completed")
        richer_gate(number)
        message_chunk("after the switch")
        response(request["id"], {"stopReason": "end_turn"})
    elif base == "cancel fail":
        for piece in RICHER_PARTIAL:
            message_chunk(piece)
        while True:
            line = sys.stdin.readline()
            if not line:
                return
            if json.loads(line).get("method") == "session/cancel":
                richer_log("cancel", {"text": text})
                error(request["id"], "the prompt was cancelled", code=INTERNAL_ERROR)
                richer_log("cancel_answered", {"text": text, "code": INTERNAL_ERROR})
                break
    elif base in ("fail prompt", "die"):
        message_chunk("recovered")
        response(request["id"], {"stopReason": "end_turn"})
    else:
        message_chunk("reply ok")
        response(request["id"], {"stopReason": "end_turn"})


def main():
    mode = sys.argv[1]
    extra = sys.argv[2] if len(sys.argv) > 2 else None
    first_prompt = True
    if mode == "richer":
        richer_log("start", sys.argv[1:])

    for line in sys.stdin:
        if not line:
            return
        try:
            request = json.loads(line)
        except json.JSONDecodeError:
            return
        method = request.get("method")
        if mode in ("ely-permission", "ely-expiry") and method is None:
            record_ely_response(extra, request)
            continue
        if method == "initialize":
            result = {"protocolVersion": 1, "agentCapabilities": {}}
            if mode == "auth-required":
                # The banner must be able to name the method the agent
                # itself advertised, so the login guidance is the agent's,
                # not invented by the client.
                result["authMethods"] = [
                    {"id": "login", "name": "Login", "description": "agent auth login"}
                ]
            response(request["id"], result)
        elif method == "session/new":
            if mode == "richer":
                richer_log("session_new", {"cwd": request.get("params", {}).get("cwd")})
            if mode == "auth-required":
                # -32000 is the wire code sirio_acp maps to a typed
                # auth_required failure (see the sirio_acp fixture's own
                # session_creation_auth_required_error_becomes_typed_auth_required).
                error(request["id"], "Authentication required")
                continue
            if mode == "ely-catalogue":
                response(
                    request["id"],
                    {
                        "sessionId": SESSION_ID,
                        "modes": {
                            "currentModeId": "ask",
                            "availableModes": [
                                {"id": "ask", "name": "Ask before editing"},
                                {"id": "plan", "name": "Plan only"},
                                {"id": "auto", "name": "Auto: accept every edit without asking"},
                            ],
                        },
                    },
                )
                advertise_catalogue()
            elif mode in THOUGHT_LEVEL_MODES:
                # The selectors ride on the result itself, as with codex-acp and pi-acp.
                result = {"sessionId": SESSION_ID, "configOptions": config_options(mode)}
                if mode == "effort-codex":
                    result["modes"] = codex_modes()
                elif mode == "effort-pi":
                    result["modes"] = pi_modes()
                response(request["id"], result)
            elif mode == "richer" and os.environ.get("SIRIO_FIXTURE_MODELS") == "1":
                response(request["id"], {"sessionId": SESSION_ID, "configOptions": composer_config_options()})
            else:
                response(request["id"], {"sessionId": SESSION_ID})
            if mode in COMPOSER_LIKE:
                advertise(mode)
        elif method == "session/set_config_option":
            answer_set_config_option(request, mode)
        elif method == "session/set_mode" and mode == "effort-pi":
            answer_set_mode(request, mode)
        elif method == "session/prompt" and mode == "richer":
            richer_prompt(request)
        elif method == "session/prompt":
            if mode == "staged":
                # The first prompt is the go-gated rich turn; any later
                # prompt (e.g. a queued item draining at turn end) is
                # answered like `plain` so a queue test can watch the
                # whole completion path.
                if first_prompt:
                    first_prompt = False
                    rich_turn(request)
                else:
                    message_chunk("reply ")
                    response(request["id"], {"stopReason": "end_turn"})
            if mode == "plain":
                message_chunk("reply ")
                response(request["id"], {"stopReason": "end_turn"})
            if mode == "reply-file":
                with open(os.path.join(extra, "reply.md"), encoding="utf-8") as reply:
                    message_chunk(reply.read())
                response(request["id"], {"stopReason": "end_turn"})
            if mode in COMPOSER_LIKE or mode in THOUGHT_LEVEL_MODES or mode == "ely-catalogue":
                message_chunk("reply ")
                response(request["id"], {"stopReason": "end_turn"})
            if mode == "echo-blocks":
                # Name every content block of the prompt back, so a test
                # can prove what actually reached the agent: an image block
                # by its media type, everything else by its type alone.
                names = []
                for block in request.get("params", {}).get("prompt", []):
                    kind = block.get("type", "?")
                    if kind == "image":
                        names.append("image(" + block.get("mimeType", "?") + ")")
                    else:
                        names.append(kind)
                message_chunk("blocks: " + ",".join(names))
                response(request["id"], {"stopReason": "end_turn"})
            if mode == "ely-permission":
                ely_permission(9001, "Inspect src/α.rs")
                answer = json.loads(sys.stdin.readline())
                record_ely_response(extra, answer)
                message_chunk("Echoed option: " + answer.get("result", {}).get("outcome", {}).get("optionId", ""))
                response(request["id"], {"stopReason": "end_turn"})
            if mode == "ely-expiry":
                if first_prompt:
                    first_prompt = False
                    ely_permission(9001, "Inspect first file")
                    while not os.path.exists(os.path.join(extra, "expire")):
                        time.sleep(0.01)
                    response(request["id"], {"stopReason": "end_turn"})
                else:
                    ely_permission(9002, "Inspect next file")
                    answer = json.loads(sys.stdin.readline())
                    record_ely_response(extra, answer)
                    message_chunk("Second option: " + answer.get("result", {}).get("outcome", {}).get("optionId", ""))
                    response(request["id"], {"stopReason": "end_turn"})
            if mode == "ely-activity":
                thought_chunk("Analisi 🌙 del risultato e delle modifiche.\n" * 12)
                for tool_id, kind, status, title in [
                    ("shell", "execute", "completed", "Inspect Unicode output"),
                    ("read-failed", "read", "failed", "missing.rs"),
                    ("read-running", "read", "in_progress", "src/α.rs"),
                ]:
                    update = {"sessionUpdate": "tool_call", "toolCallId": tool_id,
                              "title": title, "kind": kind, "status": status}
                    if tool_id == "shell":
                        update["rawInput"] = {"command": "inspect src/α.rs"}
                        update["content"] = [
                            {"type": "content", "content": {"type": "text", "text": "".join(f"line {n:03}: risultato 🌙\n" for n in range(80))}},
                            {"type": "diff", "path": "src/α.rs", "oldText": "old 🌙\n", "newText": "new β\n"},
                        ]
                    notification(update)
                message_chunk("Verifica native dei tool e del diff Unicode.")
                response(request["id"], {"stopReason": "end_turn"})
            if mode == "ely-wide":
                # Content wider than the transcript column: a diff row, a
                # fenced code line and an 8-column table, so the horizontal
                # overflow of each can be looked at in one frame.
                wide_json = '{"entries": [' + ", ".join(f'"value-{n:03}"' for n in range(40)) + "]}"
                notification({"sessionUpdate": "tool_call", "toolCallId": "wide-edit",
                              "title": "Edit src/wide.json", "kind": "edit", "status": "completed",
                              "content": [{"type": "diff", "path": "src/wide.json",
                                           "oldText": '{"entries": []}\n',
                                           "newText": wide_json + "\n"}]})
                header = "| " + " | ".join(f"column-{n}" for n in range(1, 9)) + " |\n"
                rule = "|" + "---|" * 8 + "\n"
                rows_md = "".join(
                    "| " + " | ".join(f"row-{row}-cell-{n}-with-some-text" for n in range(1, 9)) + " |\n"
                    for row in (1, 2)
                )
                message_chunk("Wide JSON:\n\n```json\n" + wide_json + "\n```\n\n" + header + rule + rows_md)
                response(request["id"], {"stopReason": "end_turn"})
            if mode == "permission":
                request_permission()
                sys.stdin.readline()  # the client's answer to the permission
                response(request["id"], {"stopReason": "end_turn"})
            elif mode == "permission-unrenderable":
                request_unrenderable_permission()
                answer_line = sys.stdin.readline()
                if not answer_line:
                    return
                answer = json.loads(answer_line)
                outcome = answer.get("result", {}).get("outcome", {})
                if outcome.get("outcome") != "cancelled":
                    error(request["id"], message="expected cancelled dismissal")
                    return
                response(request["id"], {"stopReason": "end_turn"})
            elif mode == "subagent":
                subagent_turn(request)
            elif mode == "question":
                # A structured question with no wire options: the client
                # must offer a free-text answer, and the answer comes back
                # as the selected option id. Echo the answer so the test
                # can assert the round trip end to end. A cancelled
                # question (F-CHAT-25 Cancel) is also a valid outcome.
                request_question()
                answer_line = sys.stdin.readline()
                if not answer_line:
                    return
                answer = json.loads(answer_line)
                outcome = answer.get("result", {}).get("outcome", {})
                if outcome.get("outcome") == "cancelled":
                    response(request["id"], {"stopReason": "end_turn"})
                    return
                if outcome.get("outcome") != "selected":
                    error(request["id"], message="expected selected answer")
                    return
                message_chunk("You chose: " + outcome.get("optionId", ""))
                response(request["id"], {"stopReason": "end_turn"})
            elif mode == "question-options":
                # F-CHAT-25's "listed option" arm: wire options are
                # populated, so the client must render clickable pills
                # (not a free-text field). Echo the chosen option id.
                request_question_with_options()
                answer_line = sys.stdin.readline()
                if not answer_line:
                    return
                answer = json.loads(answer_line)
                outcome = answer.get("result", {}).get("outcome", {})
                if outcome.get("outcome") == "cancelled":
                    response(request["id"], {"stopReason": "end_turn"})
                    return
                if outcome.get("outcome") != "selected":
                    error(request["id"], message="expected selected answer")
                    return
                message_chunk("You picked: " + outcome.get("optionId", ""))
                response(request["id"], {"stopReason": "end_turn"})
            elif mode == "question-expire":
                # First prompt: ask a question, then wait for the client to
                # withdraw it — Escape cancels the turn, which answers the
                # pending permission with `cancelled` (the protocol requires
                # it) and ends the turn. The client must expire the card
                # instead of waiting forever (F-CHAT-27). Later prompts
                # complete normally so a follow-up turn can be exercised.
                if first_prompt:
                    first_prompt = False
                    request_question()
                    permission_was_cancelled = False
                    cancel_was_received = False
                    while not (permission_was_cancelled and cancel_was_received):
                        line = sys.stdin.readline()
                        if not line:
                            return
                        message = json.loads(line)
                        if message.get("id") == 9001:
                            outcome = message.get("result", {}).get("outcome", {})
                            permission_was_cancelled = outcome.get("outcome") == "cancelled"
                        elif message.get("method") == "session/cancel":
                            cancel_was_received = True
                    response(request["id"], {"stopReason": "cancelled"})
                else:
                    message_chunk("reply ")
                    response(request["id"], {"stopReason": "end_turn"})
            elif mode == "plan":
                # A plan that advances, then asks for approval: the Plan
                # card must show the entries, attach the approval buttons,
                # and reflect the entries advancing (F-CHAT-24).
                plan_update([("Read the design", "pending"), ("Implement it", "pending")])
                send(
                    {
                        "jsonrpc": "2.0",
                        "id": 9001,
                        "method": "session/request_permission",
                        "params": {
                            "sessionId": SESSION_ID,
                            "toolCall": {
                                "toolCallId": "tool-plan",
                                "title": "Exit plan mode",
                                "status": "pending",
                            },
                            "options": [
                                {
                                    "optionId": "approve",
                                    "name": "Approve plan",
                                    "kind": "allow_once",
                                },
                                {
                                    "optionId": "keep",
                                    "name": "Keep planning",
                                    "kind": "reject_once",
                                },
                            ],
                        },
                    }
                )
                answer_line = sys.stdin.readline()
                if not answer_line:
                    return
                answer = json.loads(answer_line)
                outcome = answer.get("result", {}).get("outcome", {})
                if outcome.get("outcome") != "selected" or outcome.get("optionId") != "approve":
                    error(request["id"], message="expected approve selection")
                    return
                plan_update(
                    [("Read the design", "completed"), ("Implement it", "in_progress")]
                )
                message_chunk("approved")
                response(request["id"], {"stopReason": "end_turn"})
            elif mode == "cancel":
                if first_prompt:
                    first_prompt = False
                    message_chunk("partial ")
                    while True:
                        line = sys.stdin.readline()
                        if not line:
                            return
                        message = json.loads(line)
                        if message.get("method") == "session/cancel":
                            response(request["id"], {"stopReason": "cancelled"})
                            break
                else:
                    message_chunk("done ")
                    response(request["id"], {"stopReason": "end_turn"})
            elif mode == "death-then-ok":
                marker = os.path.join(extra, "died")
                if os.path.exists(marker):
                    message_chunk("alive ")
                    response(request["id"], {"stopReason": "end_turn"})
                else:
                    with open(marker, "w") as f:
                        f.write("1")
                    message_chunk("partial ")
                    os._exit(17)
            elif mode == "broken-transport":
                # Deliberately not `error(...)`: a refused request would
                # leave the agent alive and land a per-request "prompt
                # failed" message. This writes something the protocol layer
                # cannot parse as a response to anything and exits non-zero,
                # so the connection itself dies. `os._exit` skips
                # interpreter teardown, so nothing else can reach stdout
                # after the garbage line.
                sys.stdout.write("not json at all\n")
                sys.stdout.flush()
                os._exit(1)


if __name__ == "__main__":
    main()
