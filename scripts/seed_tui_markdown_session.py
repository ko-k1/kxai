#!/usr/bin/env python3
"""Seed a koteli TUI chat session that exercises every markdown render path.

Idempotent: re-running replaces the same fixed-id session and leaves every
other session in the index untouched.

    python scripts/seed_tui_markdown_session.py                 # writes ~/.koteli/session
    python scripts/seed_tui_markdown_session.py --home /tmp/h   # writes /tmp/h/.koteli/session
    python scripts/seed_tui_markdown_session.py --remove        # drop the test session again
"""

import argparse
import json
import os
import shutil
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

SESSION_ID = "019a0000-7e57-7000-8000-00000000d0c5"
TITLE = "[test] Markdown view & UI/UX review"
AGENT = "Build"
MODEL = "mock/markdown-fixture"

ESC = "\x1b"

# ---------------------------------------------------------------------------
# Turn contents
# ---------------------------------------------------------------------------

T1_USER = "Show me every inline style and heading level you can render."
T1_ASSISTANT = """# H1 — Markdown render fixture
## H2 — Inline styles
### H3 — Heading level three
#### H4 — Heading level four
##### H5 — Heading level five
###### H6 — Heading level six

Setext H1
=========

Setext H2
---------

Plain paragraph with **bold**, *italic*, ***bold italic***, ~~strikethrough~~,
`inline code`, **bold with `code` inside**, and *italic with [a link](https://example.com/docs)*.
A bare autolink <https://example.com/autolink> and a GFM literal https://example.com/gfm-literal.
Reference-style [link][ref] and an image ![alt text for an image](https://example.com/x.png).

Soft line break follows here
and continues on the next source line (should join with a space).
Hard break with two trailing spaces{HARD_BREAK}
lands on its own line.\\
Backslash hard break above.

Escapes: \\*not italic\\*, \\`not code\\`, 1\\. not a list, \\# not a heading, a literal pipe \\| and a < b > c & d.

Long unbroken token: aVeryLongIdentifierThatHasNoSpacesAndShouldForceAHardWrapWhenTheTerminalIsNarrowEnoughToMatter_0123456789.

Long URL: https://example.com/a/very/long/path/that/keeps/going/and/going/until/it/must/wrap/somewhere?query=string&with=many&params=true#fragment

Symbols that are not emoji: © ® ™ ✓ ✗ ★ ☐ ☑ ↔ ↗ ▶ ◀ ‼ ℹ → ⇒ • … — and box ─│┌.

[ref]: https://example.com/reference "Reference title"
""".replace("{HARD_BREAK}", "  ")  # explicit: editors strip trailing spaces

T2_USER = "Now lists: nested, ordered with odd starts, task lists, and loose lists."
T2_ASSISTANT = """## Lists

- Top-level bullet
  - Nested bullet level 2
    - Nested bullet level 3
      - Nested bullet level 4 with a long sentence that should wrap and keep its hanging indent aligned under the text, not under the marker.
- Bullet with `inline code` and **bold**
* Different marker (`*`) starts a new list
+ And `+` another

7. Ordered list starting at 7
8. Eight
9. Nine
10. Ten — check the marker column stays aligned at two digits
11. Eleven

1. Ordered parent
   - unordered child
     1. ordered grandchild
     2. second grandchild
2. Second parent

### Task list

- [x] Parse markdown with pulldown-cmark
- [x] Render tables with stripes
- [ ] Footnotes[^1]
- [ ] Math: $E = mc^2$
  - [ ] Nested unchecked task
  - [x] Nested checked task

### Loose list (blank lines between items)

- First loose item.

  A second paragraph inside the first item.

- Second loose item.

### List containing a code block

1. Install:

   ```bash
   cargo build -p koteli
   ```

2. Run:

   ```bash
   cargo run -p koteli
   ```

[^1]: Footnote definition — currently dropped by the renderer?
"""

T3_USER = "Code blocks please — several languages, long lines, CJK and emoji."
T3_ASSISTANT = """## Code blocks

```rust
/// Doc comment
#[derive(Debug, Clone)]
pub struct Session<'a> {
    id: Uuid,
    title: &'a str, // trailing comment
}

fn main() -> anyhow::Result<()> {
    let s = Session { id: Uuid::now_v7(), title: "hello" };
    println!("{s:?} {}", 42_u64.saturating_sub(1));
    Ok(())
}
```

```python
def fib(n: int) -> int:
    \"\"\"Return the n-th Fibonacci number.\"\"\"
    return n if n < 2 else fib(n - 1) + fib(n - 2)

print([fib(i) for i in range(10)])
```

```diff
- let ch = mpsc::unbounded_channel();
+ let ch = mpsc::channel(256);
  // unchanged context line
```

```json
{"version": 1, "sessions": [{"id": "019a…", "title": "nested \\"quotes\\""}]}
```

```toml
[provider]
default = "mock"
```

```
No language tag. A very long line that definitely exceeds eighty columns so we can see whether the code block wraps or truncates and whether indentation is preserved on continuation lines.
    indented line inside an untagged block
\tline with a literal tab character
```

~~~sh
# tilde fence
echo "tilde fenced block"
~~~

    indented (4-space) code block
    second line

```text
日本語のコードブロック：幅の計算が正しいか確認する
emoji 🚀🎉👍🏽 family 👨‍👩‍👧 flag 🇯🇵 — borders must stay aligned
mixed 漢字🙂abc
```

```
```
(empty code block above)
"""

T4_USER = "Tables: alignment, wrapping, inline code, CJK, emoji."
T4_ASSISTANT = """## Tables

| Left | Center | Right |
|:-----|:------:|------:|
| a | b | 1 |
| longer cell text | `code` | 1,234.56 |
| **bold** | *italic* | ~~0~~ |
| | empty first cell | |
| escaped \\| pipe | [link](https://example.com) | 99 |

### Wide table (must wrap at narrow widths)

| Crate | Responsibility | Depends on | Notes |
|---|---|---|---|
| `koteli-shared` | Cross-process value types, IDs, errors, events | — | No transport types |
| `koteli-core` | Deterministic domain and ports | shared | No provider, filesystem, client, protocol, daemon, or executable dependency at all |
| `koteli-agents` | Worker and coordinator behavior only | core, shared | Never touches infrastructure; never does provider env/key lookup |
| `koteli-application` | Cross-layer composition: profiles, backends, daemon services | everything below | Only consumer of `koteli-semantic` |

### CJK & emoji cells

| 項目 | 状態 | メモ |
|---|:---:|---|
| マークダウン表示 | ✅ | 幅計算は全角2セル |
| コードブロック | 🚧 | 絵文字🙂と漢字の混在 |
| テーブル | ❌ | 折り返しの確認が必要です。長い日本語の文章がセル内で正しく折り返されるかどうかをチェックします。 |

### Single column

| Only |
|---|
| one |
| column |
"""

T5_USER = "Blockquotes, alerts, rules, HTML, and nasty input."
T5_ASSISTANT = f"""## Blockquotes

> A simple blockquote spanning a fairly long line so that the quote bar must repeat on every wrapped visual line of the paragraph.
>
> Second paragraph in the same quote with **bold** and `code`.
>
> > Nested quote level 2
> > > Nested quote level 3

> - list inside a quote
> - second item
>
> ```rust
> // code inside a quote
> let x = 1;
> ```

> [!NOTE]
> GitHub-style alert: is it rendered specially or as plain quote text?

> [!WARNING]
> Destructive operation ahead.

## Rules

Above a `---` rule.

---

Above a `***` rule.

***

Above a `___` rule.

___

## HTML (should be stripped or shown safely)

<details>
<summary>Click to expand</summary>

Hidden content inside details.

</details>

Press <kbd>Ctrl</kbd>+<kbd>C</kbd> to copy.<br>After a br tag.
<span style="color:red">inline span</span> and <!-- an HTML comment -->.

## Hostile input (must not leak terminal escapes)

Red escape: {ESC}[31mTHIS SHOULD NOT BE RED{ESC}[0m — end.
OSC title: {ESC}]0;pwned{chr(7)} — end.
Bell: {chr(7)} carriage return:{chr(13)}overwrite? — end.
Zero-width: a​b‌c‍d — RTL: ‮RTL override‬ — end.

## Math & footnotes

Inline $a^2 + b^2 = c^2$ and display:

$$
\\int_0^1 x\\,dx = \\tfrac{{1}}{{2}}
$$

A claim with a footnote.[^note]

[^note]: The footnote text.
"""

T6_USER = "日本語の長文の折り返しも確認したいです。"
T6_ASSISTANT = """## 日本語テキスト

これは日本語の段落です。ターミナルの幅が狭いときに、全角文字が正しく折り返されるかどうかを確認するための長い文章です。**太字**、*斜体*、`インラインコード`、そして[リンク](https://example.com)も含めています。句読点（、。）や括弧「」『』が行頭に来ないか（禁則処理）も見てください。

- 箇条書きの項目一つ目：少し長めの文章を入れて、ぶら下げインデントが揃っているかを確認します。
- 二つ目の項目
  - ネストした項目

> 引用ブロック内の日本語。引用の縦線が折り返し後の各行にも表示されるか確認します。

English and 日本語 mixed in one sentence, with emoji 🎌 and half-width ｶﾀｶﾅ.
"""

T7_USER = "Read the session index file and summarise it."
T7_TOOL_ARGS = {"path": "~/.koteli/session/sessions.json"}
T7_TOOL_OUTPUT = """{
  "version": 1,
  "sessions": [
    {
      "id": "019a0000-7e57-7000-8000-00000000d0c5",
      "title": "[test] Markdown view & UI/UX review",
      "message_count": 19
    }
  ]
}"""
T7_GREP_ARGS = {"pattern": "fn render_markdown", "path": "apps/tui/src"}
T7_GREP_OUTPUT = "apps/tui/src/markdown/mod.rs:118:pub fn render_markdown(text: &str, options: MarkdownRenderOptions) -> Vec<Line<'static>> {"
T7_REASONING = (
    "The user wants a summary of the index. I should read the file, then locate the "
    "renderer so I can mention where markdown is drawn. Two tool calls, then answer."
)
T7_ASSISTANT = """The index holds **1 session** (this one).

| Field | Value |
|---|---|
| `version` | `1` |
| `title` | [test] Markdown view & UI/UX review |
| `message_count` | 19 |

Markdown is rendered by `render_markdown` in `apps/tui/src/markdown/mod.rs:118`.
"""

T8_USER = "Write a very long answer so I can test scrolling and the scrollbar."


def long_answer() -> str:
    parts = ["## Scrolling stress test\n"]
    for i in range(1, 41):
        parts.append(
            f"{i}. Paragraph **{i}** — Lorem ipsum dolor sit amet, consectetur adipiscing "
            f"elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. `item_{i}`\n"
        )
    parts.append("\n**End of scroll test.** If you can read this, scrolling reached the bottom.\n")
    return "".join(parts)


T9_USER = "Start a long refactor (this turn gets interrupted)."
T9_LOG = [
    {"kind": "thought", "text": "Planning the refactor across three crates…"},
    {"kind": "assistant", "text": "Starting with `crates/core`. I'll **read** the module first."},
    {
        "kind": "tool_call",
        "text": 'read_file {"path":"crates/core/src/lib.rs"}',
        "succeeded": True,
        "output": "pub mod tool;\npub mod session;\n…",
        "duration_ms": 37,
    },
    {
        "kind": "tool_call",
        "text": 'run_command {"cmd":"cargo test -p koteli-core"}',
        "succeeded": False,
        "output": "error[E0433]: failed to resolve: use of undeclared crate `foo`",
        "duration_ms": 8412,
    },
]


# ---------------------------------------------------------------------------
# Builders
# ---------------------------------------------------------------------------


def msg(role, content, *, trust, source=None, tool_calls=None, tool_call_id=None, reasoning=""):
    m = {"role": role, "content": content, "trust": trust}
    if reasoning:
        m["reasoning"] = reasoning
    if tool_call_id:
        m["tool_call_id"] = tool_call_id
    if tool_calls:
        m["tool_calls"] = tool_calls
    if source:
        m["source"] = source
    return m


def user(text):
    return msg("user", text, trust="user_instruction", source="user_request")


def assistant(text, **kw):
    return msg("assistant", text, trust="assistant_output", **kw)


def tool(call_id, text):
    return msg("tool", text, trust="untrusted_data", tool_call_id=call_id)


def build_turns():
    """Return a list of (messages, footer-without-count) tuples."""
    return [
        ([user(T1_USER), assistant(T1_ASSISTANT)], {"elapsed": "2.1s"}),
        ([user(T2_USER), assistant(T2_ASSISTANT)], {"elapsed": "1.8s"}),
        ([user(T3_USER), assistant(T3_ASSISTANT)], {"elapsed": "3.4s"}),
        ([user(T4_USER), assistant(T4_ASSISTANT)], {"elapsed": "2.7s"}),
        ([user(T5_USER), assistant(T5_ASSISTANT)], {"elapsed": "4.0s"}),
        ([user(T6_USER), assistant(T6_ASSISTANT)], {"elapsed": "1.2s"}),
        (
            [
                user(T7_USER),
                assistant(
                    "",
                    reasoning=T7_REASONING,
                    tool_calls=[
                        {"id": "call_read_1", "name": "read_file", "args": T7_TOOL_ARGS},
                        {"id": "call_grep_1", "name": "grep_code", "args": T7_GREP_ARGS},
                    ],
                ),
                tool("call_read_1", T7_TOOL_OUTPUT),
                tool("call_grep_1", T7_GREP_OUTPUT),
                assistant(T7_ASSISTANT),
            ],
            {
                "elapsed": "5.6s",
                "tool_durations_ms": {"call_read_1": 12, "call_grep_1": 148},
            },
        ),
        ([user(T8_USER), assistant(long_answer())], {"elapsed": "9.9s"}),
        # Interrupted turn, as the TUI records one: nothing reaches messages.jsonl,
        # the visible work lives in the footer log and the prompt is staged in
        # pending_retry.json (written in main). A trailing user message would
        # instead look like a crash and trigger orphaned-turn recovery.
        ([], {"elapsed": "14.3s", "status": "interrupted", "log": T9_LOG}),
    ]


def atomic_write(path: Path, data: str):
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(data)
    os.replace(tmp, path)


def load_index(index_path: Path):
    if not index_path.exists():
        return {"version": 1, "sessions": []}
    doc = json.loads(index_path.read_text(encoding="utf-8"))
    if isinstance(doc, list):  # legacy array form
        doc = {"version": 1, "sessions": doc}
    return doc


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--home", type=Path, default=Path.home(), help="HOME whose .koteli to seed")
    ap.add_argument("--remove", action="store_true", help="remove the test session instead")
    args = ap.parse_args()

    sessions_dir = args.home / ".koteli" / "session"
    index_path = sessions_dir / "sessions.json"
    session_dir = sessions_dir / SESSION_ID

    index = load_index(index_path)
    index["sessions"] = [s for s in index["sessions"] if s.get("id") != SESSION_ID]

    if args.remove:
        shutil.rmtree(session_dir, ignore_errors=True)
        atomic_write(index_path, json.dumps(index, indent=2, ensure_ascii=False))
        print(f"removed {SESSION_ID} from {sessions_dir}")
        return

    now = datetime.now(timezone.utc).replace(microsecond=0)
    start = now - timedelta(minutes=30)
    ts = start
    message_lines, footer_lines = [], []
    count = 0
    for messages, footer in build_turns():
        for m in messages:
            ts += timedelta(seconds=20)
            stored = {
                "timestamp": ts.isoformat().replace("+00:00", "Z"),
                "message": m,
                "agent": AGENT,
                "model": MODEL,
                "token_usage": len(m["content"]) // 4 if m["role"] == "assistant" else 0,
            }
            message_lines.append(json.dumps({"version": 1, "stored": stored}, ensure_ascii=False))
            count += 1
        f = {"after_message_count": count, "agent": AGENT, "model": MODEL, "status": None}
        f.update(footer)
        footer_lines.append(json.dumps({"version": 1, "footer": f}, ensure_ascii=False))

    # Start clean so re-runs also drop compactions/ or a stale pending retry.
    shutil.rmtree(session_dir, ignore_errors=True)
    atomic_write(session_dir / "messages.jsonl", "\n".join(message_lines) + "\n")
    atomic_write(session_dir / "footers.jsonl", "\n".join(footer_lines) + "\n")
    # retry_allowed=false: the interrupted turn already ran tools.
    atomic_write(
        session_dir / "pending_retry.json",
        json.dumps({"version": 1, "retry": {"messages": [user(T9_USER)], "retry_allowed": False}}),
    )

    index["sessions"].insert(
        0,
        {
            "id": SESSION_ID,
            "title": TITLE,
            "created_at": start.isoformat().replace("+00:00", "Z"),
            "updated_at": ts.isoformat().replace("+00:00", "Z"),
            "compact_head": 0,
            "token_usage": sum(len(t) // 4 for t in (T1_ASSISTANT, T3_ASSISTANT, T4_ASSISTANT)),
            "message_count": count,
            "agent": AGENT,
            "model": MODEL,
        },
    )
    atomic_write(index_path, json.dumps(index, indent=2, ensure_ascii=False))
    print(f"seeded {SESSION_ID} ({count} messages, {len(footer_lines)} turns) into {sessions_dir}")


if __name__ == "__main__":
    main()
