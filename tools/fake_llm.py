#!/usr/bin/env python3
"""A pretend model for trying Loriner without a key or a network.

Speaks the four protocols Loriner knows, streaming: OpenAI chat completions and
responses, Anthropic messages and Gemini generateContent.

    python3 tools/fake_llm.py [PORT] [-d FILE] [-v]

Port 0 takes any that is free, and prints it. -d writes every request to FILE.

What it does depends on the last thing the user wrote:
    "run: CMD"     calls the shell tool with CMD, then says it is done
    "write: PATH"  writes a file, then says it is done
    "plan"         makes a plan, then says it is done
    "slow"         answers with many small pieces, slowly
    "say: TEXT"    answers with TEXT
    "call: N JSON" calls the tool N with JSON, then says it is done
    "forget"       looks around, and then has to be reminded of the file
anything else      answers with some Markdown
"""
import json, sys, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ANSWER = ("Här är ett svar med **Markdown**.\n\n1. Första punkten\n2. Andra med `kod`\n\n"
          "```rust\nfn main() {\n    println!(\"Hej!\");\n}\n```\n\nKlart.")


def text_of(content):
    if isinstance(content, str):
        return content
    return "\n".join(p.get("text", "") for p in content or [] if isinstance(p, dict)
                     and p.get("type") in (None, "text", "input_text"))


def decide(user, after_tool, tools):
    """-> (thinking, text, tool call or None)"""
    if user.startswith("<check>The request names"):
        if after_tool:
            return "", "Klart: nu finns filen.", None
        return "", "", ("write", {"path": "svar.txt", "content": "42\n"})
    if after_tool:
        return "", "Klart: verktyget har körts.", None
    last = user.strip().splitlines()[-1] if user.strip() else ""
    has = lambda *names: next((n for n in names if n in tools), None)
    if last.startswith("run: "):
        cmd = last[5:]
        if name := has("bash", "Bash"):
            return "Jag kör kommandot.", "Jag kör det.", (name, {"command": cmd, "description": "Kör"})
        if name := has("exec_command"):
            return "", "Jag kör det.", (name, {"cmd": cmd})
        if name := has("shell_command"):
            return "", "Jag kör det.", (name, {"command": cmd})
        if name := has("shell"):
            return "", "Jag kör det.", (name, {"command": ["bash", "-lc", cmd]})
    if last.startswith("write: "):
        path = last[7:]
        if has("write"):
            return "", "Jag skriver filen.", ("write", {"path": path, "content": "rad ett\nrad två\nrad tre\n"})
        if has("Write"):
            return "", "Jag skriver filen.", ("Write", {"file_path": path, "content": "rad ett\n"})
    if last == "plan" and has("plan"):
        return "", "", ("plan", {"steps": [
            {"text": "Läs koden", "status": "done"}, {"text": "Skriv ändringen", "status": "doing"},
            {"text": "Kör testerna", "status": "todo"}]})
    if last.startswith("say: "):
        return "", last[5:], None
    if last.startswith("call: "):
        name, args = last[6:].split(" ", 1)
        if name := next((t for t in tools if t == name or t.endswith("__" + name)), None):
            return "", "", (name, json.loads(args))
    if last.startswith("forget"):
        return "", "", ("ls", {})
    if last == "slow":
        return "Funderar.", "ord " * 60, None
    return "Användaren vill ha ett svar.", ANSWER, None


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        if "-v" in sys.argv:
            super().log_message(fmt, *args)

    def reply(self, obj, status=200):
        body = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def start(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()

    def event(self, obj, name=None):
        head = f"event: {name}\n" if name else ""
        self.wfile.write(f"{head}data: {json.dumps(obj, ensure_ascii=False)}\n\n".encode())
        self.wfile.flush()

    def pieces(self, text):
        for i in range(0, len(text), 12):
            time.sleep(0.05 if text.startswith("ord ") else 0.004)
            yield text[i:i + 12]

    def do_GET(self):
        self.reply({"object": "list", "data": [
            {"id": "fake-large", "object": "model", "name": "Fake Large", "context_length": 200000},
            {"id": "fake-small", "object": "model", "name": "Fake Small", "context_length": 32000}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or "{}")
        if "-d" in sys.argv:
            with open(sys.argv[sys.argv.index("-d") + 1], "a") as f:
                f.write(json.dumps({"path": self.path, "body": body}, ensure_ascii=False) + "\n")
        self.close_connection = True
        path = self.path.split("?")[0]
        if path.startswith("/nowhere"):
            self.reply({"error": {"message": f"no such path: {path}"}}, 404)
        elif path.endswith("/chat/completions"):
            self.say_chat(body)
        elif path.endswith("/responses"):
            self.say_responses(body)
        elif path.endswith("/messages"):
            self.say_messages(body)
        elif "GenerateContent" in path:
            self.say_gemini(body)
        elif path.endswith("/count_tokens"):
            self.reply({"input_tokens": 10})
        else:
            self.reply({"error": {"message": f"no such path: {path}"}}, 404)

    def say_chat(self, body):
        msgs = body["messages"]
        user = next((text_of(m["content"]) for m in reversed(msgs) if m["role"] == "user"), "")
        tools = [t["function"]["name"] for t in body.get("tools", [])]
        think, text, call = decide(user, msgs[-1]["role"] == "tool", tools)
        self.start()
        chunk = lambda d, fin=None: self.event({"id": "c1", "object": "chat.completion.chunk",
                                                "choices": [{"index": 0, "delta": d, "finish_reason": fin}]})
        for p in self.pieces(think):
            chunk({"reasoning_content": p})
        for p in self.pieces(text):
            chunk({"content": p})
        if call:
            args = json.dumps(call[1])
            chunk({"tool_calls": [{"index": 0, "id": "call_1", "type": "function",
                                   "function": {"name": call[0], "arguments": ""}}]})
            for p in self.pieces(args):
                chunk({"tool_calls": [{"index": 0, "function": {"arguments": p}}]})
        chunk({}, "tool_calls" if call else "stop")
        self.event({"id": "c1", "choices": [], "usage": {"prompt_tokens": 1200, "completion_tokens": 80,
                    "prompt_tokens_details": {"cached_tokens": 1000}}})
        self.wfile.write(b"data: [DONE]\n\n")

    def say_responses(self, body):
        items = body["input"] if isinstance(body["input"], list) else [{"role": "user", "content": body["input"]}]
        user = next((text_of(i["content"]) for i in reversed(items) if i.get("role") == "user"), "")
        tools = [t.get("name", "") for t in body.get("tools", [])]
        think, text, call = decide(user, items[-1].get("type", "").endswith("_output"), tools)
        self.start()
        ev = lambda t, **k: self.event({"type": t, **k}, t)
        ev("response.created", response={"id": "r1", "object": "response", "status": "in_progress", "output": []})
        out = []
        if text:
            item = {"type": "message", "id": "m1", "role": "assistant", "status": "in_progress", "content": []}
            ev("response.output_item.added", output_index=0, item=item)
            ev("response.content_part.added", item_id="m1", output_index=0, content_index=0,
               part={"type": "output_text", "text": "", "annotations": []})
            for p in self.pieces(text):
                ev("response.output_text.delta", item_id="m1", output_index=0, content_index=0, delta=p)
            item = {**item, "status": "completed",
                    "content": [{"type": "output_text", "text": text, "annotations": []}]}
            ev("response.output_item.done", output_index=0, item=item)
            out.append(item)
        if call:
            item = {"type": "function_call", "id": "f1", "call_id": f"call_{len(items)}", "name": call[0],
                    "arguments": "", "status": "in_progress"}
            n = len(out)
            ev("response.output_item.added", output_index=n, item=item)
            item = {**item, "arguments": json.dumps(call[1]), "status": "completed"}
            ev("response.function_call_arguments.delta", item_id="f1", output_index=n, delta=item["arguments"])
            ev("response.output_item.done", output_index=n, item=item)
            out.append(item)
        ev("response.completed", response={"id": "r1", "object": "response", "status": "completed", "output": out,
           "usage": {"input_tokens": 1200, "input_tokens_details": {"cached_tokens": 1000}, "output_tokens": 80,
                     "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 1280}})

    def say_messages(self, body):
        msgs = body["messages"]
        last = msgs[-1]["content"]
        after = isinstance(last, list) and any(p.get("type") == "tool_result" for p in last)
        user = next((text_of(m["content"]) for m in reversed(msgs)
                     if m["role"] == "user" and text_of(m["content"]).strip()), "")
        think, text, call = decide(user, after, [t["name"] for t in body.get("tools", [])])
        if not body.get("stream"):
            return self.reply({"id": "msg_1", "type": "message", "role": "assistant", "model": body["model"],
                               "content": [{"type": "text", "text": text}], "stop_reason": "end_turn",
                               "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 10}})
        self.start()
        ev = lambda t, **k: self.event({"type": t, **k}, t)
        ev("message_start", message={"id": "msg_1", "type": "message", "role": "assistant", "model": body["model"],
           "content": [], "stop_reason": None, "stop_sequence": None,
           "usage": {"input_tokens": 200, "cache_read_input_tokens": 1000, "cache_creation_input_tokens": 0,
                     "output_tokens": 1}})
        n = 0
        if think and "thinking" in body:
            ev("content_block_start", index=n, content_block={"type": "thinking", "thinking": "", "signature": ""})
            ev("content_block_delta", index=n, delta={"type": "thinking_delta", "thinking": think})
            ev("content_block_delta", index=n, delta={"type": "signature_delta", "signature": "c2ln"})
            ev("content_block_stop", index=n)
            n += 1
        if text:
            ev("content_block_start", index=n, content_block={"type": "text", "text": ""})
            for p in self.pieces(text):
                ev("content_block_delta", index=n, delta={"type": "text_delta", "text": p})
            ev("content_block_stop", index=n)
            n += 1
        if call:
            ev("content_block_start", index=n, content_block={"type": "tool_use", "id": f"toolu_{len(msgs)}",
                                                              "name": call[0], "input": {}})
            for p in self.pieces(json.dumps(call[1])):
                ev("content_block_delta", index=n, delta={"type": "input_json_delta", "partial_json": p})
            ev("content_block_stop", index=n)
        ev("message_delta", delta={"stop_reason": "tool_use" if call else "end_turn", "stop_sequence": None},
           usage={"output_tokens": 80})
        ev("message_stop")

    def say_gemini(self, body):
        contents = body["contents"]
        last = contents[-1]["parts"]
        after = any("functionResponse" in p for p in last)
        user = next(("\n".join(p.get("text", "") for p in c["parts"]) for c in reversed(contents)
                     if c.get("role") == "user" and any("text" in p for p in c["parts"])), "")
        tools = [f["name"] for t in body.get("tools", []) for f in t.get("functionDeclarations", [])]
        think, text, call = decide(user, after, tools)
        self.start()
        part = lambda p: self.event({"candidates": [{"content": {"role": "model", "parts": [p]}, "index": 0}]})
        if think:
            part({"text": think, "thought": True})
        for p in self.pieces(text):
            part({"text": p})
        if call:
            part({"functionCall": {"name": call[0], "args": call[1]}, "thoughtSignature": "c2ln"})
        self.event({"candidates": [{"content": {"role": "model", "parts": [{"text": ""}]}, "finishReason": "STOP"}],
                    "usageMetadata": {"promptTokenCount": 1200, "cachedContentTokenCount": 1000,
                                      "candidatesTokenCount": 80}})


if __name__ == "__main__":
    port = int(sys.argv[1]) if sys.argv[1:2] and sys.argv[1].isdigit() else 8099
    server = ThreadingHTTPServer(("127.0.0.1", port), Handler)
    print(server.server_port, flush=True)
    server.serve_forever()
