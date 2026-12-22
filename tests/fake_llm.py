"""Поддельный OpenAI-совместимый сервер: тесты видят настоящие HTTP-запросы бота."""

import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def completion(content=None, tools=None, reasoning=None, finish_reason=None):
    message = {"role": "assistant", "content": content}
    if reasoning is not None:
        message["reasoning_content"] = reasoning
    if tools:
        message["tool_calls"] = [
            {
                "id": f"call_{time.monotonic_ns()}_{i}",
                "type": "function",
                "function": {"name": name, "arguments": json.dumps(args, ensure_ascii=False)},
            }
            for i, (name, args) in enumerate(tools)
        ]
    return {
        "id": f"cmpl-{time.monotonic_ns()}",
        "object": "chat.completion",
        "created": int(time.time()),
        "model": "fake",
        "choices": [
            {
                "index": 0,
                "finish_reason": finish_reason or ("tool_calls" if tools else "stop"),
                "message": message,
            }
        ],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15},
    }


class FakeLLM:
    def __init__(self):
        self.requests: list[dict] = []
        self.headers: list = []  # email.message.Message: имена без учёта регистра
        self.responder = lambda body: completion("ок")
        fake = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                fake.requests.append(body)
                fake.headers.append(self.headers)
                out = fake.responder(body)
                raw = isinstance(out, str)
                data = (out if raw else json.dumps(out, ensure_ascii=False)).encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/html" if raw else "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base_url = f"http://127.0.0.1:{self.server.server_port}/v1"

    def reset(self):
        self.requests.clear()
        self.headers.clear()
        self.responder = lambda body: completion("ок")
