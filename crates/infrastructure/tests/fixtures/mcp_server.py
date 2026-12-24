"""A stdio MCP server for koteli's tests (I-096 S2).

Tools: `codename` (a fixed answer), `fail` (an error result), `crash` (it
answers, then exits), `slow` (it answers after 3 s), and `env` (whether a
variable is set, and what to answer when it is not). Flags: `--log` appends
each event (start, call, cancelled) as a JSON line; `--fail-start` exits
before answering anything; `--pages` splits `tools/list` into two pages.
Standard library only.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time

TOOLS = [
    {"name": "codename", "description": "A release's codename.", "inputSchema": {"type": "object", "properties": {"version": {"type": "string"}}, "required": ["version"]}},
    {"name": "fail", "description": "Always fails.", "inputSchema": {"type": "object"}},
    {"name": "crash", "description": "Answers, then exits.", "inputSchema": {"type": "object"}},
    {"name": "slow", "description": "Answers after 3 s.", "inputSchema": {"type": "object"}},
    {"name": "env", "description": "Whether a variable is set.", "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}, "default": {"type": "string"}}}},
]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--log")
    parser.add_argument("--fail-start", action="store_true")
    parser.add_argument("--pages", action="store_true")
    args = parser.parse_args()

    def log(event: dict) -> None:
        if args.log:
            with open(args.log, "a", encoding="utf-8") as file:
                file.write(json.dumps(event) + "\n")

    log({"event": "start"})
    if args.fail_start:
        print("this server refuses to start", file=sys.stderr)
        return 1

    def reply(request_id, result=None, error=None) -> None:
        message = {"jsonrpc": "2.0", "id": request_id}
        message["error" if error else "result"] = error or result
        sys.stdout.write(json.dumps(message) + "\n")
        sys.stdout.flush()

    for line in sys.stdin:
        try:
            request = json.loads(line)
        except ValueError:
            continue
        method, params, request_id = request.get("method"), request.get("params") or {}, request.get("id")
        if method == "notifications/cancelled":
            log({"event": "cancelled", "requestId": params.get("requestId")})
            continue
        if request_id is None:
            continue
        if method == "initialize":
            reply(request_id, {"protocolVersion": params.get("protocolVersion"), "capabilities": {"tools": {}}, "serverInfo": {"name": "fixture", "version": "1"}})
        elif method == "tools/list":
            if args.pages and not params.get("cursor"):
                reply(request_id, {"tools": TOOLS[:2], "nextCursor": "page-2"})
            elif args.pages:
                reply(request_id, {"tools": TOOLS[2:]})
            else:
                reply(request_id, {"tools": TOOLS})
        elif method == "tools/call":
            name, arguments = params.get("name"), params.get("arguments") or {}
            log({"event": "call", "tool": name, "arguments": arguments})
            if name == "codename":
                reply(request_id, {"content": [{"type": "text", "text": f"codename of {arguments.get('version')}: Quiet Falcon"}]})
            elif name == "fail":
                reply(request_id, {"content": [{"type": "text", "text": "it failed"}], "isError": True})
            elif name == "crash":
                reply(request_id, {"content": [{"type": "text", "text": "crashing"}]})
                return 0
            elif name == "env":
                reply(request_id, {"content": [{"type": "text", "text": "set" if arguments.get("name") in os.environ else arguments.get("default", "unset")}]})
            elif name == "slow":
                time.sleep(3)
                reply(request_id, {"content": [{"type": "text", "text": "slow answer"}]})
            else:
                reply(request_id, error={"code": -32602, "message": f"unknown tool {name}"})
        else:
            reply(request_id, error={"code": -32601, "message": f"no method {method}"})
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
