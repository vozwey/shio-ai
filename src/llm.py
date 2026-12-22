"""Агент на Pydantic AI: модель, персоны и один ход диалога."""

import logging
from collections.abc import Sequence
from dataclasses import dataclass, replace
from pathlib import Path

from openai import AsyncOpenAI
from pydantic_ai import Agent, BinaryContent, UsageLimits
from pydantic_ai.messages import (
    ModelMessage,
    ModelRequest,
    ModelResponse,
    TextPart,
    ThinkingPart,
    UserPromptPart,
)
from pydantic_ai.models.openai import OpenAIChatModel, OpenAIChatModelSettings
from pydantic_ai.profiles.openai import OpenAIModelProfile
from pydantic_ai.providers.openai import OpenAIProvider
from pydantic_ai_harness.wrap_up_at_limits import WrapUpAtLimits

from src.config import (
    ANSWER_MAX_CHAR,
    OPENAI_API_KEY,
    OPENAI_BASE_URL,
    OPENAI_MAX_TOKENS,
    OPENAI_MODEL,
    OPENAI_REASONING_EFFORT,
    OPENAI_TEMPERATURE,
    OPENAI_USER_AGENT,
    TOOL_MAX_ITERATIONS,
    TOOL_RESULT_MAX_CHAR,
)
from src.core import dialogs
from src.deps import Deps
from src.text import elide, zv
from src.tool_guard import ToolGuard
from src.tools import TOOLS

logger = logging.getLogger(__name__)

PROMPTS_DIR = Path(__file__).parent / "prompts"

presets = {
    f.name: f.read_text(encoding="utf-8").strip()
    for f in PROMPTS_DIR.iterdir()
    if f.is_file()
}

IMAGE_PLACEHOLDER = "[изображение]"
WRAP_UP_PROMPT = (
    "Это последний запрос: инструменты вызывать больше нельзя. Ответь сейчас по тому, "
    "что уже узнал, а если чего-то выяснить не удалось — скажи об этом."
)


def build_agent() -> Agent[Deps, str]:
    model = OpenAIChatModel(
        OPENAI_MODEL,
        provider=OpenAIProvider(
            openai_client=AsyncOpenAI(api_key=OPENAI_API_KEY, base_url=OPENAI_BASE_URL)
        ),
        # OpenAI-совместимые шлюзы и DeepSeek ждут max_tokens, а не max_completion_tokens
        profile=OpenAIModelProfile(openai_chat_supports_max_completion_tokens=False),
    )
    settings = OpenAIChatModelSettings(
        temperature=OPENAI_TEMPERATURE,
        max_tokens=OPENAI_MAX_TOKENS,
    )
    if OPENAI_USER_AGENT:
        # именно extra_headers: User-Agent клиента Pydantic AI заменяет своим
        settings["extra_headers"] = {"User-Agent": OPENAI_USER_AGENT}
    if OPENAI_REASONING_EFFORT:
        settings["openai_reasoning_effort"] = OPENAI_REASONING_EFFORT
    return Agent(
        model,
        deps_type=Deps,
        tools=TOOLS,
        model_settings=settings,
        retries=2,
        capabilities=[
            ToolGuard(max_chars=TOOL_RESULT_MAX_CHAR),
            # на последнем разрешённом запросе тулы отключаются, и модель отвечает
            WrapUpAtLimits(prompt=WRAP_UP_PROMPT),
        ],
    )


agent = build_agent()


@dataclass
class UserInfo:
    id: int
    first_name: str
    last_name: str | None = None
    username: str | None = None


def get_presets() -> list[str]:
    return sorted(presets)


def system_prompt(persona: str) -> str:
    prompt = presets.get(persona, presets["default"])
    names = ", ".join(tool.__name__ for tool in TOOLS)
    return (
        f"{prompt}\n\n## Доступные инструменты\n"
        f"У тебя есть инструменты: {names}. Используй их эффективно и по делу."
    )


def author_line(user: UserInfo) -> str:
    who = " ".join(filter(None, [user.first_name, user.last_name]))
    if user.username:
        who += f" (@{user.username})"
    return f"[Автор: {who}, uid={user.id}]"


def _compact_turn(messages: list[ModelMessage]) -> list[ModelMessage]:
    """Что из хода остаётся в истории: вопрос и финальный ответ.

    Промежуточные вызовы тулов не сохраняются, картинки заменяются пометкой.
    reasoning_content финального ответа сохраняется: DeepSeek требует возвращать
    его, когда в запросе есть тулы.
    """
    prompt = next(p for p in messages[0].parts if isinstance(p, UserPromptPart))
    content = prompt.content
    if not isinstance(content, str):
        content = "\n".join(
            item if isinstance(item, str) else IMAGE_PLACEHOLDER for item in content
        )
    response = messages[-1]
    assert isinstance(response, ModelResponse)
    parts = [p for p in response.parts if isinstance(p, (ThinkingPart, TextPart))]
    return [
        ModelRequest(parts=[replace(prompt, content=content)]),
        replace(response, parts=parts),
    ]


async def ask_llm(
    chat_id: int,
    text: str,
    user_info: UserInfo | None = None,
    images: Sequence[BinaryContent] = (),
    guest: bool = False,
) -> str:
    state = dialogs.chat(chat_id, guest)
    text = text[:ANSWER_MAX_CHAR]
    if user_info:
        text = f"{author_line(user_info)}\n\n{text}"

    history = state.history()
    logger.debug(
        ">>> LLM: чат %s, персона %s, в истории %d сообщений: %s",
        chat_id,
        state.persona,
        len(history),
        elide(text),
    )
    result = await agent.run(
        [text, *images] if images else text,
        message_history=history,
        instructions=system_prompt(state.persona),
        deps=Deps(chat_id=chat_id, guest=guest),
        usage_limits=UsageLimits(request_limit=TOOL_MAX_ITERATIONS + 1),
    )
    answer = result.output
    logger.info("<<< LLM answer: %s", elide(answer))

    state.add_turn(_compact_turn(result.new_messages()))

    answer = answer[:ANSWER_MAX_CHAR]
    return zv(answer) if state.zv else answer
