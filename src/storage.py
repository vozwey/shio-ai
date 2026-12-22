import json
import sqlite3
from collections import deque
from collections.abc import Iterator
from dataclasses import dataclass, field

from pydantic_ai.messages import ModelMessage, TextPart, UserPromptPart


@dataclass
class ChatState:
    """Настройки и история одного разговора.

    История хранится ходами (вопрос и финальный ответ), персона — отдельно от
    неё, поэтому обрезка старых ходов не сбрасывает выбранный скилл.
    """

    turns: deque[list[ModelMessage]]
    persona: str = "default"
    zv: bool = True

    def add_turn(self, messages: list[ModelMessage]) -> None:
        self.turns.append(messages)

    def history(self) -> list[ModelMessage]:
        return [message for turn in self.turns for message in turn]

    def texts(self) -> Iterator[tuple[str, str]]:
        """Пары (роль, текст) по всей истории — для поиска."""
        for message in self.history():
            for part in message.parts:
                if isinstance(part, UserPromptPart) and isinstance(part.content, str):
                    yield "user", part.content
                elif isinstance(part, TextPart):
                    yield "assistant", part.content

    def clear(self) -> None:
        self.turns.clear()
        self.persona = "default"


class DialogStore:
    """Состояния разговоров в RAM.

    scope="chat" — у каждого чата своя история, общая для всех участников;
    scope="global" — одна история на все чаты.

    Гостевые вызовы держатся отдельно: chat_id гостевого сообщения может совпасть
    с id другого чата бота, и тогда чужая переписка попала бы в ответ.
    """

    def __init__(self, context_size: int = 20, scope: str = "chat"):
        # context_size задан в сообщениях, один ход — это два сообщения
        self.max_turns = max(1, context_size // 2)
        self.scope = scope
        self._chats: dict[tuple[bool, int], ChatState] = {}

    def chat(self, chat_id: int, guest: bool = False) -> ChatState:
        key = (False, 0) if self.scope == "global" else (guest, chat_id)
        state = self._chats.get(key)
        if state is None:
            state = self._chats[key] = ChatState(turns=deque(maxlen=self.max_turns))
        return state


@dataclass
class MemoryPair:
    id: int
    name: str
    value: str
    tags: list[str] = field(default_factory=list)
    user_id: int | None = None


class Memory:

    def __init__(self, db_path: str):
        self.db_path = db_path
        self._pairs: list[MemoryPair] = []
        self._init_db()
        self._load()

    def _init_db(self) -> None:
        conn = sqlite3.connect(self.db_path)
        try:
            conn.execute(
                "CREATE TABLE IF NOT EXISTS memory ("
                "id INTEGER PRIMARY KEY AUTOINCREMENT, "
                "name TEXT NOT NULL, "
                "value TEXT NOT NULL, "
                "tags TEXT NOT NULL DEFAULT '[]', "
                "user_id INTEGER)"
            )
            conn.execute("CREATE INDEX IF NOT EXISTS idx_memory_tags ON memory (tags)")
            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_memory_user_id ON memory (user_id)"
            )
            conn.commit()
        finally:
            conn.close()

    def _load(self) -> None:
        conn = sqlite3.connect(self.db_path)
        try:
            cur = conn.execute(
                "SELECT id, name, value, tags, user_id FROM memory ORDER BY id ASC"
            )
            self._pairs = [
                MemoryPair(
                    id=r[0],
                    name=r[1],
                    value=r[2],
                    tags=json.loads(r[3] or "[]"),
                    user_id=r[4],
                )
                for r in cur.fetchall()
            ]
        finally:
            conn.close()

    def add(
        self,
        name: str,
        value: str,
        tags: list[str] | None = None,
        user_id: int | None = None,
    ) -> None:
        tags = tags or []
        conn = sqlite3.connect(self.db_path)
        try:
            cur = conn.execute(
                "INSERT INTO memory (name, value, tags, user_id) VALUES (?, ?, ?, ?)",
                (name, value, json.dumps(tags, ensure_ascii=False), user_id),
            )
            conn.commit()
            # id берём у SQLite: вычисленный «последний + 1» расходится с
            # AUTOINCREMENT после удаления последней записи
            row_id = cur.lastrowid
        finally:
            conn.close()
        self._pairs.append(
            MemoryPair(id=row_id, name=name, value=value, tags=tags, user_id=user_id)
        )

    def get_all(self, limit: int = 100) -> list[tuple[str, str]]:
        return [(p.name, p.value) for p in self._pairs[:limit]]

    def get_all_full(self, limit: int = 100) -> list[MemoryPair]:
        return list(self._pairs[:limit])

    def get_all_tags(self) -> list[str]:
        tags: list[str] = []
        seen: set[str] = set()
        for p in self._pairs:
            for t in p.tags:
                if t not in seen:
                    seen.add(t)
                    tags.append(t)
        return tags

    def get_by_tag(self, tag: str, limit: int = 50) -> list[MemoryPair]:
        q = tag.lower()
        return [p for p in self._pairs if any(q in t.lower() for t in p.tags)][:limit]

    def search(
        self, query: str, tag: str | None = None, limit: int = 20
    ) -> list[MemoryPair]:
        q = query.lower()
        pairs = self._pairs
        if tag:
            t = tag.lower()
            pairs = [p for p in pairs if any(t in x.lower() for x in p.tags)]
        return [
            p
            for p in pairs
            if q in p.name.lower()
            or q in p.value.lower()
            or any(q in x.lower() for x in p.tags)
        ][:limit]

    def delete(self, name: str) -> bool:
        pair = next((p for p in self._pairs if p.name == name), None)
        if pair is None:
            return False
        conn = sqlite3.connect(self.db_path)
        try:
            conn.execute("DELETE FROM memory WHERE id = ?", (pair.id,))
            conn.commit()
        finally:
            conn.close()
        self._pairs = [p for p in self._pairs if p.id != pair.id]
        return True
