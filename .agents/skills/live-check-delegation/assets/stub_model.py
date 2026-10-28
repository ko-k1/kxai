"""Scripted OpenAI-compatible model for live delegation checks.

Usage: python3 -I stub_model.py <port> <log-file>

Chat turns (tools include run_coding_task) delegate the targets named after
`TARGETS:` in the user's prompt; workers (tools include write_file) append a
comment to each file their context shows; anything that already has a tool
result answers with text.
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


def decide(request):
    messages = request.get("messages", [])
    tools = {tool["function"]["name"] for tool in request.get("tools") or []}
    if any(message.get("role") == "tool" for message in messages):
        # The delegation report reaches only this request; ask prints none of it.
        for message in messages:
            if message.get("role") == "tool":
                LOG.write("tool result:\n" + text_of(message) + "\n")
        return {"content": "done", "tool_calls": []}
    if "run_coding_task" in tools:
        prompt = next(text_of(m) for m in reversed(messages) if m.get("role") == "user")
        targets = re.search(r"TARGETS:\s*(.+)", prompt).group(1).split()
        args = {"description": "Append a marker comment to each target.", "targets": targets}
        LOG.write(f"chat delegates {targets}\n")
        return {"content": "", "tool_calls": [("run_coding_task", args)]}
    if "write_file" in tools:
        calls = []
        for message in messages:
            text = text_of(message)
            try:
                text = json.loads(text)["koteli_untrusted_data"]["content"]
            except (ValueError, KeyError, TypeError):
                pass
            match = re.match(r"file: (\S+)\n(.*)", text, re.S)
            if match and match.group(1).endswith(".rs"):
                path, content = match.groups()
                calls.append(("write_file", {"path": path, "content": content + "// touched\n"}))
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
