"""Тулы памяти.

Они асинхронные, хотя внутри нет await: так они выполняются в event loop, а не в
отдельном потоке, и не читают историю одновременно с её изменением.
"""

from pydantic_ai import RunContext

from src.config import SEARCH_MAX_RESULTS, SNIPPET_CONTEXT_CHARS
from src.core import dialogs, memory
from src.deps import Deps


def _snippet(text: str, query: str, radius: int) -> str | None:
    idx = text.lower().find(query.lower())
    if idx == -1:
        return None
    start = max(0, idx - radius)
    end = min(len(text), idx + len(query) + radius)
    prefix = "..." if start > 0 else ""
    suffix = "..." if end < len(text) else ""
    return f"{prefix}{text[start:end]}{suffix}"


async def add_memory(
    name: str,
    value: str,
    tags: list[str] | None = None,
    owner_uid: int | None = None,
) -> str:
    """Запомнить важный факт о человеке, группе или мире. Передавай название, значение, теги (список, например ['Про nakiperu', 'музыка']) и, при необходимости, uid владельца.

    Args:
        name: Название факта.
        value: Значение факта.
        tags: Список тегов/категорий факта.
        owner_uid: uid владельца факта (если факт о конкретном человеке).
    """
    memory.add(name, value, tags=tags, user_id=owner_uid)
    return f"Сохранено: {name} = {value}"


async def list_memory_tags() -> str:
    """Показать все уникальные теги (категории) сохранённых фактов — например, 'Про nakiperu'. Используй, чтобы узнать, какие категории вообще есть."""
    tags = memory.get_all_tags()
    if not tags:
        return "Тегов пока нет."
    return "\n".join(tags)


async def get_memory_by_tag(tag: str) -> str:
    """Показать все факты из категории (тега). Передавай точное название тега."""
    pairs = memory.get_by_tag(tag)
    if not pairs:
        return f"Фактов с тегом '{tag}' нет."
    return "\n".join(f"{p.name} = {p.value}" for p in pairs)


async def search_memory(ctx: RunContext[Deps], query: str, tag: str | None = None) -> str:
    """Поиск по истории текущего диалога (все участники), сохранённым парам памяти и их тегам. Возвращает сниппеты с найденным словом. Можно дополнительно указать тег для поиска только внутри категории.

    Args:
        query: Искомая строка.
        tag: Искать только внутри тега/категории.
    """
    results: list[str] = []
    for role, text in dialogs.chat(ctx.deps.chat_id, ctx.deps.guest).texts():
        snip = _snippet(text, query, SNIPPET_CONTEXT_CHARS)
        if snip:
            results.append(f"[чат:{role}] {snip}")
    for p in memory.search(query, tag=tag, limit=SEARCH_MAX_RESULTS):
        tags = ", ".join(p.tags) if p.tags else "без тегов"
        owner = f" (uid={p.user_id})" if p.user_id else ""
        results.append(f"[память{owner}] [{tags}] {p.name} = {p.value}")
    if not results:
        return "Ничего не найдено."
    return "\n".join(results)


async def list_memory() -> str:
    """Показать все сохранённые пары «название — значение» с тегами и владельцем."""
    pairs = memory.get_all_full()
    if not pairs:
        return "Память пуста."
    lines: list[str] = []
    for p in pairs:
        tags = ", ".join(p.tags) if p.tags else "без тегов"
        owner = f" (uid={p.user_id})" if p.user_id else ""
        lines.append(f"[{tags}]{owner} {p.name} = {p.value}")
    return "\n".join(lines)


async def delete_memory(name: str) -> str:
    """Удалить пару из памяти по названию."""
    if memory.delete(name):
        return f"Удалено: {name}"
    return f"Пара '{name}' не найдена."
