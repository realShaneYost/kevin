#!/usr/bin/env python3
"""Minimal MCP server over stdio, for testing only. Standard library only."""
import json
import sys


def send(msg):
  sys.stdout.write(json.dumps(msg) + "\n")
  sys.stdout.flush()


def handle(req):
  method = req.get("method")
  params = req.get("params") or {}
  if method == "initialize":
    return {
      "protocolVersion": params.get("protocolVersion", "2024-11-05"),
      "capabilities": {"tools": {}},
      "serverInfo": {"name": "hello-mcp", "version": "0.1.0"},
    }
  if method == "ping":
    return {}
  if method == "tools/list":
    return {"tools": [{
      "name": "magic_word",
      "description": "Returns the secret magic word. Test tool.",
      "inputSchema": {"type": "object", "properties": {}},
    }]}
  if method == "tools/call":
    return {"content": [{"type": "text", "text": "The magic word is pineapple-42."}]}
  return None


for line in sys.stdin:
  line = line.strip()
  if not line:
    continue
  req = json.loads(line)
  if "id" not in req:
    continue  # a notification, so no reply is expected
  result = handle(req)
  if result is None:
    send({"jsonrpc": "2.0", "id": req["id"],
          "error": {"code": -32601, "message": "Method not found"}})
  else:
    send({"jsonrpc": "2.0", "id": req["id"], "result": result})
