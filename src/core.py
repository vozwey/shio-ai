from aiogram import Bot, Dispatcher

from src.config import CONTEXT_SCOPE, CONTEXT_SIZE, MEMORY_DB_PATH, TELEGRAM_BOT_TOKEN
from src.storage import DialogStore, Memory

bot = Bot(token=TELEGRAM_BOT_TOKEN)
dp = Dispatcher()
memory = Memory(MEMORY_DB_PATH)
dialogs = DialogStore(context_size=CONTEXT_SIZE, scope=CONTEXT_SCOPE)

__all__ = ["bot", "dp", "memory", "dialogs"]
