"""Общая обработка всех тулов: лог, обрезка результата, ошибка вместо падения."""

import json
import logging
from dataclasses import dataclass
from typing import Any

from pydantic_ai.capabilities import AbstractCapability

from src.text import elide, truncate

logger = logging.getLogger(__name__)


@dataclass
class ToolGuard(AbstractCapability[Any]):
    max_chars: int

    async def before_tool_execute(self, ctx, *, call, tool_def, args):
        logger.info(
            ">>> %s(%s)",
            call.tool_name,
            elide(json.dumps(args, ensure_ascii=False, default=str)),
        )
        return args

    async def after_tool_execute(self, ctx, *, call, tool_def, args, result):
        text = str(result)
        logger.info("<<< %s = %s", call.tool_name, elide(text))
        return truncate(text, self.max_chars)

    async def on_tool_execute_error(self, ctx, *, call, tool_def, args, error):
        logger.error("Ошибка при выполнении тула %s", call.tool_name, exc_info=error)
        return f"Ошибка тула: {error}"
