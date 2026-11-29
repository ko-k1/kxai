"""Scripted OpenAI-compatible model for live delegation checks.

Usage: python3 -I stub_model.py <port> <log-file>

Chat turns (tools include run_coding_task) delegate the targets named after
`TARGETS:` in the user's prompt, and answer any other prompt with text; the policy gateway (its system prompt asks
which files "must change together") gets one JSON answer that groups the
first two targets; workers (tools include write_file) append a marker comment
to each `.rs` or `.md` file their context shows; anything that already has a
tool result answers with text.
"""
import json
import re
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG = open(sys.argv[2], "a", buffering=1)


def text_of(message):
    content = message.get("content")
    if isinstance(content, list):
        return "\n".join(part.get("text", "") for part in content if isinstance(part, dict))
    return content or ""


def unwrapped(text):
    """The text inside koteli's untrusted-data wrapper, or the text itself."""
    try:
        return json.loads(text)["koteli_untrusted_data"]["content"]
    except (ValueError, KeyError, TypeError):
        return text


# What a worker appends, by file type, so the edit stays valid in each.
MARKERS = {".rs": "// touched\n", ".md": "<!-- touched -->\n"}


def gateway_answer(messages):
    """One group of the first two targets: the gateway accepts no smaller group."""
    question = "\n".join(unwrapped(text_of(m)) for m in messages if m.get("role") == "user")
    listed = question.split("Targets:\n", 1)[-1].split("\n\n", 1)[0]
    targets = sorted(re.findall(r"^- (\S+)$", listed, re.M)[:2])
    return json.dumps({
        "groups": [targets] if len(targets) == 2 else [],
        "uncertainty": "low",
        "rationale": "scripted answer from the stub model",
        "recommended_mode": "single",
        "missing_information": [],
    })


def decide(request):
    messages = request.get("messages", [])
    tools = {tool["function"]["name"] for tool in request.get("tools") or []}
    if any(m.get("role") == "system" and "must change together" in text_of(m) for m in messages):
        answer = gateway_answer(messages)
        LOG.write(f"gateway answers {answer}\n")
        return {"content": answer, "tool_calls": []}
    if any(message.get("role") == "tool" for message in messages):
        # The delegation report reaches only this request; ask prints none of it.
        for message in messages:
            if message.get("role") == "tool":
                LOG.write("tool result:\n" + text_of(message) + "\n")
        return {"content": "done", "tool_calls": []}
    if "run_coding_task" in tools:
        prompt = next(text_of(m) for m in reversed(messages) if m.get("role") == "user")
        named = re.search(r"TARGETS:\s*(.+)", prompt)
        if not named:
            # A plain question: answer it, so a manual run can ask one.
            LOG.write("chat answers a question\n")
            return {"content": f"stub answer to: {prompt.strip()}", "tool_calls": []}
        targets = named.group(1).split()
        args = {
            "description": "Append a marker comment to each target.",
            "targets": targets,
            # A high-risk target (auth, secrets, migrations) is refused without criteria.
            "acceptance_criteria": ["each target ends with a marker comment"],
        }
        LOG.write(f"chat delegates {targets}\n")
        return {"content": "", "tool_calls": [("run_coding_task", args)]}
    if "write_file" in tools:
        calls = []
        for message in messages:
            match = re.match(r"file: (\S+)\n(.*)", unwrapped(text_of(message)), re.S)
            marker = MARKERS.get(match.group(1)[-3:]) if match else None
            if marker:
                path, content = match.groups()
                calls.append(("write_file", {"path": path, "content": content + marker}))
        LOG.write(f"worker writes {[args['path'] for _, args in calls]}\n")
        return {"content": "", "tool_calls": calls}
    return {"content": "ok", "tool_calls": []}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        answer = decide(request)
        calls = [
            {"index": i, "id": f"call_{i}", "type": "function",
             "function": {"name": name, "arguments": json.dumps(args)}}
            for i, (name, args) in enumerate(answer["tool_calls"])
        ]
        finish = "tool_calls" if calls else "stop"
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        if request.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            delta = {"role": "assistant", "content": answer["content"]}
            if calls:
                delta["tool_calls"] = calls
            for chunk in (
                {"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
                {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}], "usage": usage},
            ):
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
            self.wfile.write(b"data: [DONE]\n\n")
            return
        message = {"role": "assistant", "content": answer["content"]}
        if calls:
            message["tool_calls"] = [{k: v for k, v in c.items() if k != "index"} for c in calls]
        body = json.dumps({"choices": [{"index": 0, "message": message, "finish_reason": finish}],
                           "usage": usage}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
