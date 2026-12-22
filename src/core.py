from aiogram import Bot, Dispatcher
from openai import AsyncOpenAI

from src.config import (
    CONTEXT_SIZE,
    MEMORY_DB_PATH,
    OPENAI_API_KEY,
    OPENAI_BASE_URL,
    OPENAI_USER_AGENT,
    TELEGRAM_BOT_TOKEN,
)
from src.storage import DialogMemory, Memory

bot = Bot(token=TELEGRAM_BOT_TOKEN)
dp = Dispatcher()
client = AsyncOpenAI(
    api_key=OPENAI_API_KEY,
    base_url=OPENAI_BASE_URL,
    default_headers={"User-Agent": OPENAI_USER_AGENT} if OPENAI_USER_AGENT else None,
)
memory = Memory(MEMORY_DB_PATH)
dialog_memory = DialogMemory(context_size=CONTEXT_SIZE)

__all__ = ["bot", "dp", "client", "memory", "dialog_memory"]
