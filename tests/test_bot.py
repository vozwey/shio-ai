"""Апдейты Telegram проходят через настоящие хендлеры, агента и HTTP-клиент."""

import asyncio
import time

import src.tools.web
from src.core import dialogs, memory
from src.llm import IMAGE_PLACEHOLDER, WRAP_UP_PROMPT, presets
from src.text import zv
from tests.conftest import feed, message, run, send, user
from tests.fake_llm import completion


def system_of(body):
    assert body["messages"][0]["role"] == "system"
    return body["messages"][0]["content"]


def users_of(body):
    return [m["content"] for m in body["messages"] if m["role"] == "user"]


def tool_results(body):
    return [m["content"] for m in body["messages"] if m["role"] == "tool"]


def calls_then(answer, *calls, reasoning=None):
    """Один раунд тулов, потом ответ."""

    def responder(body):
        if body["messages"][-1]["role"] == "tool":
            return completion(answer, reasoning=reasoning)
        return completion(tools=list(calls), reasoning=reasoning)

    return responder


def test_request_and_reply(llm, telegram):
    llm.responder = lambda body: completion("Слава всем")
    send("Привет", sender=user(1, "Вася", "vasya"))

    [body], [headers] = llm.requests, llm.headers
    assert headers["User-Agent"] == "claude-cli/2.0.0 (external, cli)"
    assert headers["Authorization"] == "Bearer test-key"
    assert body["model"] == "deepseek-v4-flash"
    assert body["max_tokens"] == 1500 and "max_completion_tokens" not in body
    assert body["temperature"] == 1.0
    assert "reasoning_effort" not in body and "stream_options" not in body
    assert sorted(t["function"]["name"] for t in body["tools"]) == sorted(
        ["search_web", "fetch_url", "add_memory", "search_memory", "list_memory_tags",
         "get_memory_by_tag", "list_memory", "delete_memory"]
    )
    assert system_of(body).startswith(presets["default"])
    assert users_of(body) == ["[Автор: Вася (@vasya), uid=1]\n\nПривет"]
    assert telegram.sent == [zv("Слава всем")]
    # в истории остаётся оригинал, а не версия с заменой букв
    assert ("assistant", "Слава всем") in list(dialogs.chat(1).texts())


def test_tool_descriptions_reach_the_model(llm, telegram):
    send("Привет")
    tools = {t["function"]["name"]: t["function"] for t in llm.requests[0]["tools"]}
    assert tools["search_web"]["description"].startswith("Поиск ссылок в интернете")
    add = tools["add_memory"]["parameters"]
    assert add["properties"]["owner_uid"]["description"].startswith("uid владельца")
    assert sorted(add["required"]) == ["name", "value"]
    assert "ctx" not in tools["search_memory"]["parameters"]["properties"]


def test_skill_survives_history_trimming(llm, telegram):
    send("/skill pidr")
    for i in range(15):
        send(f"сообщение {i}")

    last = llm.requests[-1]
    assert system_of(last).startswith(presets["pidr"])
    # CONTEXT_SIZE=20 сообщений = 10 прошлых ходов плюс текущий вопрос
    assert len(users_of(last)) == 11
    assert users_of(last)[0].endswith("сообщение 4")


def test_unknown_skill_is_rejected(llm, telegram):
    send("/skill нет-такого")
    assert telegram.sent[0].startswith("Скилла нет-такого нет")
    assert dialogs.chat(1).persona == "default"


def test_context_is_per_chat_and_shared_inside_group(llm, telegram):
    send("мой секрет из лички", chat_id=1)
    send("@ShioBot я первый", chat_id=-100, chat_type="supergroup", sender=user(2, "Петя"))
    send("@ShioBot а что он сказал?", chat_id=-100, chat_type="supergroup", sender=user(3, "Оля"))

    last = users_of(llm.requests[-1])
    assert last == [
        "[Автор: Петя, uid=2]\n\nя первый",
        "[Автор: Оля, uid=3]\n\nа что он сказал?",
    ]


def test_global_scope_shares_context(llm, telegram, monkeypatch):
    monkeypatch.setattr(dialogs, "scope", "global")
    send("из первого чата", chat_id=1)
    send("из второго", chat_id=2)
    assert len(users_of(llm.requests[-1])) == 2


def test_guest_mode_does_not_see_direct_chat(llm, telegram):
    send("личное", chat_id=5)
    guest = message("@ShioBot привет", chat_id=5, guest_query_id="q1")
    run(feed(guest, "guest_message"))

    assert users_of(llm.requests[-1]) == ["[Автор: Вася, uid=5]\n\nпривет"]
    assert type(telegram.calls[-1]).__name__ == "AnswerGuestQuery"


def test_clear_resets_history_and_skill(llm, telegram):
    send("/skill pidr")
    send("раз")
    send("/clear")
    send("два")
    assert system_of(llm.requests[-1]).startswith(presets["default"])
    assert users_of(llm.requests[-1]) == ["[Автор: Вася, uid=1]\n\nдва"]


def test_group_commands(llm, telegram):
    group = dict(chat_id=-100, chat_type="supergroup")
    send("/skill@ShioBot pidr", **group)
    assert dialogs.chat(-100).persona == "pidr"
    send("/clear", **group)
    assert dialogs.chat(-100).persona == "default"
    before = len(telegram.sent)
    send("/clear@OtherBot", **group)
    send("/weather", **group)
    send("просто болтовня", **group)
    assert len(telegram.sent) == before and not llm.requests


def test_zv_toggle(llm, telegram):
    llm.responder = lambda body: completion("все свои")
    send("раз")
    send("/zv")
    send("два")
    send("/zv on")
    send("три")
    assert [telegram.sent[0], telegram.sent[2], telegram.sent[4]] == [
        zv("все свои"), "все свои", zv("все свои"),
    ]
    send("/zv off", chat_id=2)
    send("четыре", chat_id=1)
    assert telegram.sent[-1] == zv("все свои")  # настройка другого чата не влияет


def test_links_keep_their_case(llm, telegram):
    send("@shiobot Открой https://youtu.be/AbCdEf", chat_id=-100, chat_type="group")
    assert users_of(llm.requests[-1])[0].endswith("\n\nОткрой https://youtu.be/AbCdEf")


def test_reply_to_bot_in_group_includes_quoted_text(llm, telegram):
    replied = message("прошлый ответ", chat_id=-100, chat_type="group",
                      sender={"id": 999, "is_bot": True, "first_name": "Shio"})
    send("а подробнее?", chat_id=-100, chat_type="group", reply_to_message=replied)
    assert '[В ответ на сообщение от Shio: "прошлый ответ"]' in users_of(llm.requests[-1])[0]


def test_tool_round(llm, telegram):
    llm.responder = calls_then(
        "Запомнил",
        ("add_memory", {"name": "кот", "value": "Барсик", "tags": ["питомцы"], "owner_uid": 1}),
        reasoning="думаю",
    )
    send("запомни: кота зовут Барсик")

    assert memory.get_all() == [("кот", "Барсик")]
    second = llm.requests[1]
    assert tool_results(second) == ["Сохранено: кот = Барсик"]
    assistant = next(m for m in second["messages"] if m["role"] == "assistant")
    assert assistant["reasoning_content"] == "думаю"

    llm.reset()
    send("спасибо")
    history = llm.requests[0]["messages"][1:-1]
    # между ходами остаются вопрос и ответ (с reasoning_content), без вызовов тулов
    assert [m["role"] for m in history] == ["user", "assistant"]
    assert history[1] == {"role": "assistant", "content": "Запомнил", "reasoning_content": "думаю"}


def test_all_tool_rounds_are_visible_within_one_answer(llm, telegram):
    def responder(body):
        done = len(tool_results(body))
        if done < 2:
            return completion(tools=[("get_memory_by_tag", {"tag": f"тег{done}"})])
        return completion("готово")

    llm.responder = responder
    send("проверь")
    assert tool_results(llm.requests[-1]) == [
        "Фактов с тегом 'тег0' нет.", "Фактов с тегом 'тег1' нет.",
    ]


def test_search_memory_sees_chat_history_and_facts(llm, telegram):
    memory.add("еда", "Петя любит пиццу", tags=["Петя"])
    send("вчера ели пиццу")
    llm.responder = calls_then("нашёл", ("search_memory", {"query": "пиццу"}))
    send("что было?")
    [result] = tool_results(llm.requests[-1])
    assert "[чат:user]" in result and "[Петя] еда = Петя любит пиццу" in result


def test_tool_error_goes_to_model_and_result_is_truncated(llm, telegram, monkeypatch):
    def broken(*args, **kwargs):
        raise OSError("диск полон")

    monkeypatch.setattr(memory, "add", broken)
    llm.responder = calls_then("не вышло", ("add_memory", {"name": "a", "value": "b"}))
    send("запомни")
    assert tool_results(llm.requests[-1]) == ["Ошибка тула: диск полон"]
    assert telegram.sent[-1] == zv("не вышло")

    monkeypatch.undo()
    memory.add("длинный", "x" * 5000)
    llm.responder = calls_then("много", ("list_memory", {}))
    send("покажи")
    [result] = tool_results(llm.requests[-1])
    assert len(result) == 2000 + len("...[обрезано]") and result.endswith("...[обрезано]")


def test_bad_tool_arguments_are_returned_to_model(llm, telegram):
    def responder(body):
        if body["messages"][-1]["role"] == "tool":
            return completion("исправился")
        reply = completion(tools=[("add_memory", {})])
        reply["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] = "{не json"
        return reply

    llm.responder = responder
    send("запомни")
    assert telegram.sent[-1] == zv("исправился")


def test_iteration_limit_ends_with_answer(llm, telegram):
    def responder(body):
        if body.get("tool_choice") == "none":
            return completion("итог")
        return completion(tools=[("list_memory_tags", {})])

    llm.responder = responder
    send("зациклись")
    assert len(llm.requests) == 6  # TOOL_MAX_ITERATIONS + 1
    assert llm.requests[-1]["messages"][-1] == {"role": "system", "content": WRAP_UP_PROMPT}
    assert telegram.sent == [zv("итог")]


def test_long_answer_is_cut(llm, telegram):
    llm.responder = lambda body: completion("а" * 9000)
    send("много")
    assert len(telegram.sent[-1]) == 4000


def test_image_is_sent_but_not_stored(llm, telegram):
    send(None, photo=[{"file_id": "f", "file_unique_id": "u", "width": 1, "height": 1}],
         caption="что тут?")
    content = users_of(llm.requests[-1])[0]
    assert content[0]["text"].endswith("что тут?")
    assert content[1]["image_url"]["url"].startswith("data:image/jpeg;base64,")

    send("а ещё?")
    previous = users_of(llm.requests[-1])[0]
    assert previous.endswith(f"что тут?\n{IMAGE_PLACEHOLDER}")
    assert "base64" not in str(llm.requests[-1]["messages"])


def test_slow_search_does_not_block_other_updates(llm, telegram, monkeypatch):
    class SlowSearch:
        def text(self, *args, **kwargs):
            time.sleep(1)
            return [{"title": "t", "href": "https://example.com"}]

    monkeypatch.setattr(src.tools.web, "DDGS", SlowSearch)
    llm.responder = calls_then("нашёл", ("search_web", {"query": "q"}))

    async def scenario():
        gaps, last = [], time.monotonic()

        async def heartbeat():
            nonlocal last
            while True:
                await asyncio.sleep(0.02)
                gaps.append(time.monotonic() - last)
                last = time.monotonic()

        beat = asyncio.create_task(heartbeat())
        started = time.monotonic()
        await feed(message("поищи"))
        beat.cancel()
        return time.monotonic() - started, max(gaps)

    elapsed, worst_gap = run(scenario())
    assert elapsed >= 1 and worst_gap < 0.5
    assert tool_results(llm.requests[-1]) == ["1. t\nURL: https://example.com"]


def test_gateway_returning_html_is_reported(llm, telegram):
    llm.responder = lambda body: "<html>not an API</html>"
    send("привет")
    assert telegram.sent[-1].startswith("Произошла ошибка:")


def test_reasoning_ate_all_tokens(llm, telegram):
    llm.responder = lambda body: completion(None, reasoning="долго думаю", finish_reason="length")
    send("сложный вопрос")
    assert telegram.sent[-1].startswith("Произошла ошибка:")
    assert not dialogs.chat(1).history()
