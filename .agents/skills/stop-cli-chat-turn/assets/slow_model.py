"""A slow OpenAI-compatible model for stopping a chat turn in a pty.

Usage: python3 -I slow_model.py <port> <log-file>

The last user message decides the turn's first answer: SLOW streams one
word a second for a minute, RUN asks to run `bash ls`; a request whose
last user message has a tool result after it, or any other, answers
with one line. Each request, and a stream its client closed, is logged.
"""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

LOG = open(sys.argv[2], "a", buffering=1)


def text(content):
    if isinstance(content, list):
        return " ".join(p.get("text", "") for p in content if isinstance(p, dict))
    return content or ""


def last_user(messages):
    for index in range(len(messages) - 1, -1, -1):
        if messages[index].get("role") == "user":
            return index, text(messages[index].get("content"))
    return -1, ""


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_chunk(self, obj):
        self.wfile.write(f"data: {json.dumps(obj)}\n\n".encode())
        self.wfile.flush()

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = request.get("messages", [])
        at, prompt = last_user(messages)
        after_tool = any(m.get("role") == "tool" for m in messages[at + 1:])
        tools = [t.get("function", {}).get("name") for t in request.get("tools") or []]
        LOG.write(f"request: stream={request.get('stream')} tools={len(tools)} "
                  f"after_tool={after_tool} last_user={prompt[-60:]!r}\n")
        for m in messages:
            if m.get("role") == "system":
                continue
            names = [c.get("function", {}).get("name") for c in m.get("tool_calls") or []]
            LOG.write(f"    {m.get('role')}: {text(m.get('content'))[:70]!r}"
                      + (f" calls={names}" if names else "") + "\n")
        calls, words = [], ["ok"]
        slow = [f"word{i}" for i in range(60)]
        bash = [{"index": 0, "id": "call_0", "type": "function",
                 "function": {"name": "bash", "arguments": json.dumps({"command": "ls"})}}]
        if "RUNSLOW" in prompt and after_tool:
            words = slow
        elif "RUNSLOW" in prompt and "bash" in tools:
            calls, words = bash, []
        elif not after_tool and "SLOW" in prompt:
            words = slow
        elif not after_tool and "RUN" in prompt and "bash" in tools:
            calls = [{"index": 0, "id": "call_0", "type": "function",
                      "function": {"name": "bash", "arguments": json.dumps({"command": "ls"})}}]
            words = []
        finish = "tool_calls" if calls else "stop"
        usage = {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
        if not request.get("stream"):
            message = {"role": "assistant", "content": " ".join(words)}
            if calls:
                message["tool_calls"] = [{k: v for k, v in c.items() if k != "index"} for c in calls]
            body = json.dumps({"choices": [{"index": 0, "message": message,
                                            "finish_reason": finish}], "usage": usage}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        sent = 0
        try:
            if calls:
                self.send_chunk({"choices": [{"index": 0, "delta": {"role": "assistant", "content": "", "tool_calls": calls}, "finish_reason": None}]})
            for word in words:
                self.send_chunk({"choices": [{"index": 0, "delta": {"role": "assistant", "content": word + " "}, "finish_reason": None}]})
                sent += 1
                if len(words) > 1:
                    time.sleep(1.0)
            self.send_chunk({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}], "usage": usage})
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
            LOG.write(f"answered: {sent} words, finish={finish}\n")
        except (BrokenPipeError, ConnectionResetError):
            LOG.write(f"client closed the stream after {sent} words\n")


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
