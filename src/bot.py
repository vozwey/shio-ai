import hashlib
import logging
import re

from aiogram import F
from aiogram.filters import CommandStart
from aiogram.types import BotCommand, InlineQueryResultArticle, InputTextMessageContent, Message
from pydantic_ai import BinaryContent

from src.config import ANSWER_MAX_CHAR
from src.core import bot, dialogs, dp
from src.llm import UserInfo, ask_llm, get_presets

logger = logging.getLogger(__name__)

COMMANDS = {"clear", "skill", "ls", "zv"}


@dp.message(CommandStart())
async def cmd_start(message: Message):
    await answer_gquery(
        message,
        "Привет! Я - момащка шио. Отправь мне сообщение, или вызови через @ в любом чате.",
    )
    await bot.set_my_commands(
        [BotCommand(command="start", description="Запустить бота")]
    )


def _image_file(message: Message) -> tuple[str, str] | None:
    """(file_id, mime) картинки в сообщении, если она есть."""
    if message.photo:
        return message.photo[-1].file_id, "image/jpeg"
    document = message.document
    if document and document.mime_type and document.mime_type.startswith("image/"):
        return document.file_id, document.mime_type
    return None


async def _collect_images(message: Message) -> list[BinaryContent]:
    images: list[BinaryContent] = []
    for source in (message, message.reply_to_message):
        found = source and _image_file(source)
        if found:
            file_id, mime = found
            file = await bot.get_file(file_id)
            content = await bot.download_file(file.file_path)
            images.append(BinaryContent(data=content.read(), media_type=mime))
    return images


def _collect_text(message: Message, bot_username: str) -> str:
    parts: list[str] = []

    rt = message.reply_to_message
    if rt:
        sender = rt.from_user.first_name if rt.from_user else "Собеседник"
        replied_text = rt.text or rt.caption or "[медиафайл/картинка]"
        parts.append(f'[В ответ на сообщение от {sender}: "{replied_text}"]')
    elif message.quote:
        parts.append(f'[Цитата: "{message.quote.text}"]')

    current = message.text or message.caption or ""
    # убираем только упоминание бота; регистр остального не трогаем, иначе ломаются ссылки
    mention = rf"@{re.escape(bot_username)}(?![A-Za-z0-9_])"
    clean_query = re.sub(mention, "", current, flags=re.IGNORECASE).strip()

    if clean_query:
        parts.append(clean_query)
    elif rt:
        parts.append("Ответь на сообщение выше или опиши прикреплённое медиа.")

    return "\n\n".join(parts)


async def process_and_reply(message: Message):
    if not message.from_user:
        return

    bot_info = await bot.get_me()

    prompt_text = _collect_text(message, bot_info.username)

    if not prompt_text:
        return

    try:
        images = await _collect_images(message)
    except Exception as e:
        logger.warning("Не удалось загрузить изображение: %s", e)
        images = []

    user_info = UserInfo(
        id=message.from_user.id,
        first_name=message.from_user.first_name or "Unknown",
        last_name=message.from_user.last_name,
        username=message.from_user.username,
    )

    try:
        answer = await ask_llm(
            message.chat.id, prompt_text, user_info, images, guest=_is_guest(message)
        )
    except Exception as e:
        logger.exception("Ошибка ask_llm")
        answer = f"Произошла ошибка: {e}"[:ANSWER_MAX_CHAR]

    if not answer:
        logger.warning("Пустой ответ от LLM, пропускаю отправку")
        return

    await answer_gquery(message, answer)


def _is_guest(message: Message) -> bool:
    return bool(getattr(message, "guest_query_id", None))


async def answer_gquery(message: Message, text: str):
    if _is_guest(message):
        result_id = hashlib.md5(f"g_{message.guest_query_id}".encode()).hexdigest()
        result = InlineQueryResultArticle(
            id=result_id,
            title="Ответ",
            input_message_content=InputTextMessageContent(message_text=text),
        )
        await message.answer_guest_query(result=result)
    else:
        await message.answer(text)


def _parse_command(text: str) -> tuple[str, str | None, list[str]]:
    """'/skill@shio pirate' -> ('skill', 'shio', ['pirate'])"""
    head, *args = text.split()
    cmd, _, target = head[1:].partition("@")
    return cmd, target or None, args


async def _handle_command(message: Message, text: str) -> None:
    state = dialogs.chat(message.chat.id, _is_guest(message))
    cmd, _, args = _parse_command(text)

    match cmd:
        case "clear":
            state.clear()
            await answer_gquery(message, "Контекст диалога очищен.")
        case "skill":
            available = ", ".join(get_presets())
            if not args:
                await answer_gquery(
                    message,
                    f"Доступные скиллы: {available}.\nИспользование: /skill <имя>",
                )
                return
            if args[0] not in get_presets():
                await answer_gquery(
                    message, f"Скилла {args[0]} нет. Доступные: {available}."
                )
                return
            state.persona = args[0]
            await answer_gquery(message, f"Скилл {args[0]} применён.")
        case "ls":
            await answer_gquery(message, ", ".join(get_presets()))
        case "zv":
            # /zv — переключить; /zv on и /zv off — задать явно
            choice = args[0].lower() if args else None
            state.zv = {"on": True, "off": False}.get(choice, not state.zv)
            await answer_gquery(
                message, "Замена букв включена." if state.zv else "Замена букв выключена."
            )
        case _:
            await answer_gquery(message, "пошел нахуй")


@dp.guest_message()
async def handle_guest(message: Message):
    text = str(message.text)
    if text.startswith("/"):
        await _handle_command(message, text)
    else:
        await process_and_reply(message)


@dp.message(
    F.text
    | F.caption
    | F.photo
    | (F.document & F.document.mime_type.startswith("image/"))
)
async def handle_normal_message(message: Message):
    bot_info = await bot.get_me()
    bot_tag = f"@{bot_info.username.lower()}"
    raw = message.text or message.caption or ""

    if message.chat.type == "private":
        if raw.startswith("/"):
            await _handle_command(message, raw)
        else:
            await process_and_reply(message)
        return

    # в группах выполняем только свои команды, чужие не перехватываем
    if raw.startswith("/"):
        cmd, target, _ = _parse_command(raw)
        if cmd in COMMANDS and (target is None or f"@{target.lower()}" == bot_tag):
            await _handle_command(message, raw)
            return

    is_replied_to_bot = (
        message.reply_to_message
        and message.reply_to_message.from_user
        and message.reply_to_message.from_user.id == bot_info.id
    )

    if bot_tag in raw.lower() or is_replied_to_bot:
        await process_and_reply(message)
