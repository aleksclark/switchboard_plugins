#!/usr/bin/env python3
"""Regenerate catalog.json from a Berea service's full-mode MCP tools/list.

Usage (the key is read from the environment, never from argv or a URL):

    BEREA_URL=http://127.0.0.1:8780 BEREA_KEY=... \
        plugins/berea/scripts/update-catalog.py

Prefer `local-berea.sh <berea-checkout> <rev> catalog`, which runs this
against an offline local build with a synthetic key.

Only each tool's name, description, inputSchema and annotations are kept;
output schemas are dropped to keep the WASM artifact small. The service must run
in full MCP mode (the default), not BEREA_MCP_MODE=progressive.
"""
import json
import os
import pathlib
import sys
import urllib.request

PROTOCOL = "2025-06-18"


def rpc(url, key, method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    req = urllib.request.Request(
        url,
        data=body,
        method="POST",
        headers={
            "Authorization": "Bearer " + key,
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL,
        },
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        text = resp.read().decode()
    if not text.lstrip().startswith("{"):
        text = "\n".join(line[5:].strip() for line in text.splitlines() if line.startswith("data:"))
    msg = json.loads(text)
    if "error" in msg:
        sys.exit(f"{method}: {msg['error']}")
    return msg["result"]


def main():
    base = os.environ.get("BEREA_URL", "").rstrip("/")
    key = os.environ.get("BEREA_KEY", "")
    if not base or not key:
        sys.exit("set BEREA_URL and BEREA_KEY")
    url = base if base.endswith("/mcp") else base + "/mcp"
    tools, cursor = [], None
    while True:
        result = rpc(url, key, "tools/list", {"cursor": cursor} if cursor else {})
        tools += result["tools"]
        cursor = result.get("nextCursor")
        if not cursor:
            break
    names = {t["name"] for t in tools}
    if "find_tools" in names and len(names) <= 7:
        sys.exit("service is in progressive mode; regenerate against full mode")
    keep = ("name", "description", "inputSchema", "annotations")
    catalog = sorted(({k: t[k] for k in keep if k in t} for t in tools), key=lambda t: t["name"])
    out = pathlib.Path(__file__).resolve().parent.parent / "catalog.json"
    out.write_text(json.dumps(catalog, indent=1, sort_keys=True, ensure_ascii=False) + "\n")
    print(f"wrote {len(catalog)} tools to {out}")


if __name__ == "__main__":
    main()
