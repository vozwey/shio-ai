import asyncio
import itertools
import os
import tempfile
from datetime import datetime, timezone
from types import SimpleNamespace

import pytest

from tests.fake_llm import FakeLLM

# настройки читаются при импорте src, поэтому окружение задаётся до него
llm_server = FakeLLM()
os.environ.update(
    TELEGRAM_BOT_TOKEN="123456:TEST-token",
    OPENAI_API_KEY="test-key",
    OPENAI_BASE_URL=llm_server.base_url,
    OPENAI_MODEL="deepseek-v4-flash",
    OPENAI_TEMPERATURE="1.0",
    OPENAI_MAX_TOKENS="1500",
    OPENAI_USER_AGENT="claude-cli/2.0.0 (external, cli)",
    OPENAI_REASONING_EFFORT="",
    MEMORY_DB_PATH=os.path.join(tempfile.mkdtemp(), "memory.db"),
    CONTEXT_SIZE="20",
    CONTEXT_SCOPE="chat",
    ANSWER_MAX_CHAR="4000",
    TOOL_MAX_ITERATIONS="5",
    TOOL_RESULT_MAX_CHAR="2000",
    SNIPPET_CONTEXT_CHARS="25",
    SEARCH_MAX_RESULTS="20",
)

from aiogram.client.session.base import BaseSession  # noqa: E402
from aiogram.types import File, Message, SentGuestMessage, Update, User  # noqa: E402

from src import bot as _handlers  # noqa: E402,F401
from src.core import bot, dialogs, dp, memory  # noqa: E402

BOT_USER = User(id=999, is_bot=True, first_name="Shio", username="ShioBot")


class FakeTelegram(BaseSession):
    """Вместо api.telegram.org: запоминает вызовы и отдаёт правдоподобные ответы."""

    def __init__(self):
        super().__init__()
        self.calls = []
        self.file_bytes = b"\xff\xd8\xff\xe0fake-jpeg"

    async def make_request(self, bot, method, timeout=None):
        self.calls.append(method)
        name = type(method).__name__
        if name == "GetMe":
            # до aiogram 3.34 getMe возвращает User, начиная с неё — BotFullInfo
            returning = type(method).__returning__
            required = [n for n, f in returning.model_fields.items() if f.is_required()]
            return returning.model_validate(
                {**dict.fromkeys(required, False), **BOT_USER.model_dump(exclude_none=True)}
            )
        if name == "GetChat":
            return SimpleNamespace(active_usernames=None)
        if name == "SendMessage":
            return Message(
                message_id=len(self.calls),
                date=datetime.now(timezone.utc),
                chat={"id": method.chat_id, "type": "private"},
                text=method.text,
            )
        if name == "GetFile":
            return File(file_id=method.file_id, file_unique_id="u", file_path="photos/1.jpg")
        if name == "AnswerGuestQuery":
            return SentGuestMessage(inline_message_id="inline-1")
        return True

    async def stream_content(self, url, headers=None, timeout=30, chunk_size=65536, raise_for_status=True):
        yield self.file_bytes

    async def close(self):
        pass

    @property
    def sent(self) -> list[str]:
        out = []
        for call in self.calls:
            if type(call).__name__ == "SendMessage":
                out.append(call.text)
            elif type(call).__name__ == "AnswerGuestQuery":
                out.append(call.result.input_message_content.message_text)
        return out


_loop = asyncio.new_event_loop()
_update_ids = itertools.count(1)


def run(coro):
    return _loop.run_until_complete(coro)


def user(uid=1, first_name="Вася", username=None):
    return {"id": uid, "is_bot": False, "first_name": first_name, "username": username}


def message(text=None, *, chat_id=1, chat_type="private", sender=None, **extra):
    data = {
        "message_id": next(_update_ids),
        "date": int(datetime.now(timezone.utc).timestamp()),
        "chat": {"id": chat_id, "type": chat_type},
        "from": sender or user(chat_id if chat_type == "private" else 1),
    }
    if text is not None:
        data["text"] = text
    data.update(extra)
    return data


def feed(data: dict, kind: str = "message"):
    update = Update.model_validate(
        {"update_id": next(_update_ids), kind: data}, context={"bot": bot}
    )
    return dp.feed_update(bot, update)


def send(text=None, **kwargs):
    return run(feed(message(text, **kwargs)))


@pytest.fixture
def llm():
    llm_server.reset()
    return llm_server


@pytest.fixture
def telegram():
    session = FakeTelegram()
    bot.session = session
    bot._me = None
    return session


@pytest.fixture(autouse=True)
def clean_state():
    dialogs._chats.clear()
    for pair in memory.get_all_full(limit=10_000):
        memory.delete(pair.name)
    yield
