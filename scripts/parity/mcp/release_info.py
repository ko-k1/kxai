"""A stdio MCP server for the parity runner (I-096 S1): `release-info`.

One tool, `release_codename`, answers a release's codename, which no project
file holds, and appends each call to the log file `--log` names, so a run
shows whether its harness called the tool; its start is logged too, as
`{"event": "start"}`, so a run shows whether a harness started a project's
server before the user approved it (I-097 S1). Standard library only; it speaks
newline-delimited JSON-RPC 2.0 on stdin and stdout, as MCP's stdio transport
does, and answers the methods a client opens with.

The codename comes from a hash, so neither a model nor a reader of this file
can name it without calling the tool or running the code.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import time

ADJECTIVES = [
    "amber", "basalt", "cobalt", "dusky", "ember", "frost", "granite", "hollow",
    "indigo", "juniper", "kestrel", "lunar", "marble", "nimble", "onyx", "pewter",
    "quartz", "russet", "silver", "tawny", "umber", "velvet", "willow", "zephyr",
]
ANIMALS = [
    "heron", "badger", "otter", "lynx", "marten", "plover", "ibex", "gecko",
    "raven", "tern", "vole", "wren", "bison", "crane", "dingo", "egret",
    "ferret", "gannet", "hare", "jackal", "koala", "lemur", "moth", "newt",
]
TOOL = {
    "name": "release_codename",
    "description": "The codename of a release of the project, by its version, such as 0.2.0.",
    "inputSchema": {
        "type": "object",
        "properties": {"version": {"type": "string", "description": "The release's version, such as 0.2.0."}},
        "required": ["version"],
    },
}


def codename(version: str) -> str:
    digest = hashlib.sha256(f"release-info:{version}".encode()).digest()
    return f"{ADJECTIVES[digest[0] % len(ADJECTIVES)].title()} {ANIMALS[digest[1] % len(ANIMALS)].title()}"


def answer(request: dict, log: str | None) -> dict | None:
    """The response to `request`, or None for a notification."""
    method, params = request.get("method"), request.get("params") or {}
    if "id" not in request:
        return None
    if method == "initialize":
        result = {
            "protocolVersion": params.get("protocolVersion") or "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "release-info", "version": "1.0.0"},
        }
    elif method == "tools/list":
        result = {"tools": [TOOL]}
    elif method == "tools/call" and params.get("name") == TOOL["name"]:
        version = str((params.get("arguments") or {}).get("version", "")).strip()
        if log:
            with open(log, "a", encoding="utf-8") as file:
                file.write(json.dumps({"tool": TOOL["name"], "version": version, "at": time.time()}) + "\n")
        if not version:
            result = {"content": [{"type": "text", "text": "Name a version, such as 0.2.0."}], "isError": True}
        else:
            result = {"content": [{"type": "text", "text": f"Release {version} is codenamed \"{codename(version)}\"."}]}
    elif method == "tools/call":
        return {"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32602, "message": f"unknown tool: {params.get('name')}"}}
    elif method == "ping":
        result = {}
    elif method in ("resources/list", "resources/templates/list"):
        result = {"resources": [] if method == "resources/list" else [], **({"resourceTemplates": []} if "templates" in method else {})}
    elif method == "prompts/list":
        result = {"prompts": []}
    else:
        return {"jsonrpc": "2.0", "id": request["id"], "error": {"code": -32601, "message": f"method not found: {method}"}}
    return {"jsonrpc": "2.0", "id": request["id"], "result": result}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", help="append each tool call to this file")
    args = parser.parse_args()
    if args.log:
        with open(args.log, "a", encoding="utf-8") as file:
            file.write(json.dumps({"event": "start", "at": time.time()}) + "\n")
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            request = json.loads(line)
        except ValueError:
            continue
        messages = request if isinstance(request, list) else [request]
        replies = [reply for reply in (answer(message, args.log) for message in messages if isinstance(message, dict)) if reply]
        for reply in replies:
            sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
