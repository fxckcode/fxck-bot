import json
import os
import sys
import time
from pathlib import Path


def recv():
    message = json.loads(sys.stdin.readline())
    assert message["jsonrpc"] == "2.0"
    return message


def send(**message):
    print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)


def request(method):
    message = recv()
    assert message["method"] == method
    return message["id"], message["params"]


def chunk(session, kind, text):
    send(
        method="session/update",
        params={
            "sessionId": session,
            "update": {"sessionUpdate": kind, "content": {"type": "text", "text": text}},
        },
    )


assert "GITHUB_WEBHOOK_SECRET" not in os.environ
assert "ANTHROPIC_API_KEY" not in os.environ
assert os.environ["INITIAL_AGENT_MODE"] == "read-only"
request_id, params = request("initialize")
assert params == {"protocolVersion": 1, "clientCapabilities": {}}
send(id=request_id, result={"protocolVersion": 1, "authMethods": []})

request_id, params = request("session/new")
requested, actual = Path(params["cwd"]), Path.cwd()
if sys.platform == "win32" or requested != actual:
    print(
        f"Fake ACP agent: python={sys.executable} cwd={actual} session/new cwd={requested}",
        file=sys.stderr,
        flush=True,
    )
assert requested == actual
assert not list(actual.iterdir())
assert params["mcpServers"] == []
assert params["_meta"]["claudeCode"]["options"]["tools"] == []
if sys.argv[1] == "auth required":
    send(id=request_id, error={"code": -32000, "message": "private detail"})
    sys.exit(0)

send(id=request_id, result={"sessionId": "review-session"})
request_id, params = request("session/prompt")
assert params["sessionId"] == "review-session"
assert params["prompt"][0]["type"] == "text"
prompt = params["prompt"][0]["text"]
assert "ONLY a JSON object" in prompt
assert "Do not use tools" in prompt
if sys.argv[1] == "stall review":
    assert "<title>The title</title>" in prompt
    assert "    2  two" in prompt
else:
    assert "<title>Add hello</title>" in prompt
    assert "+hello\n" in prompt

if sys.argv[1] in ("provider quota", "provider rate", "provider auth", "provider unknown"):
    data = {
        "provider quota": {"errorName": "provider.free-limit", "status": 429},
        "provider rate": {"status": 429},
        "provider auth": {"status": 401},
        "provider unknown": {"status": 418},
    }[sys.argv[1]]
    data["detail"] = "private provider data"
    send(id=request_id, error={"code": -32603, "message": "private detail", "data": data})
    sys.exit(0)

if sys.argv[1] in ("cancel prompt", "ignore cancel", "stall review"):
    update = '{"jsonrpc":"2.0","method":"session/update","params":{}}'
    if sys.argv[1] == "cancel prompt":
        print(update[:20], end="", flush=True)
    assert recv() == {
        "jsonrpc": "2.0",
        "method": "session/cancel",
        "params": {"sessionId": "review-session"},
    }
    marker = Path(sys.argv[2])
    marker.write_text("cancel received")
    if sys.argv[1] != "cancel prompt":
        time.sleep(30)
    else:
        print(update[20:], flush=True)
        send(
            id="agent-cancelling",
            method="session/request_permission",
            params={
                "sessionId": "review-session",
                "options": [{"kind": "reject_once", "optionId": "deny"}],
            },
        )
        assert recv() == {
            "jsonrpc": "2.0",
            "id": "agent-cancelling",
            "result": {"outcome": {"outcome": "cancelled"}},
        }
        send(id=request_id, result={"stopReason": "cancelled"})
        assert sys.stdin.readline() == ""
        marker.write_text("clean exit")
    sys.exit(0)

assert sys.argv[1] == "review"
allow_options = [
    {"kind": "allow_once", "optionId": "allow"},
    {"kind": "allow_always", "optionId": "always"},
]
send(
    id="agent-reject",
    method="session/request_permission",
    params={
        "sessionId": "review-session",
        "options": allow_options + [
            {"kind": "reject_once", "optionId": ""},
            {"kind": "reject_always", "optionId": "persistent"},
            {"kind": "reject_once", "optionId": "deny"},
        ],
    },
)
assert recv() == {
    "jsonrpc": "2.0",
    "id": "agent-reject",
    "result": {"outcome": {"outcome": "selected", "optionId": "deny"}},
}
send(
    id="agent-1",
    method="session/request_permission",
    params={"sessionId": "review-session", "options": allow_options},
)
assert recv() == {
    "jsonrpc": "2.0",
    "id": "agent-1",
    "result": {"outcome": {"outcome": "cancelled"}},
}
send(id=42, method="fs/read_text_file", params={"path": "/not-permitted"})
reply = recv()
assert reply["id"] == 42 and reply["error"]["code"] == -32601

chunk("other-session", "agent_message_chunk", "other session {")
chunk("review-session", "agent_thought_chunk", "thinking {")
chunk("review-session", "agent_message_chunk", '{"summary":"Adds hello via ACP.",')
chunk("review-session", "agent_message_chunk", '"labels":["feature","admin"]}')
send(id=request_id, result={"stopReason": "end_turn"})
