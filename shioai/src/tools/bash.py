import asyncio
import os
import secrets
import select
import signal

from src.config import TOOL_RESULT_MAX_CHAR
from src.tools.registry import tool

_terminal = asyncio.Lock()


async def _read_output(stream: asyncio.StreamReader) -> str:
    output = bytearray()
    while chunk := await stream.read(65536):
        if len(output) < TOOL_RESULT_MAX_CHAR:
            output.extend(chunk[: TOOL_RESULT_MAX_CHAR - len(output)])
    return output.decode(errors="replace")


@tool(
    "Выполнить команду Bash на хосте после подтверждения в локальном терминале. "
    "Каждый вызов запускает новую оболочку без stdin. При отказе не повторяй запрос."
)
async def bash(command: str, user_id: int) -> str:
    if not isinstance(command, str) or not command.strip() or "\0" in command:
        return "Некорректная команда Bash."
    if _terminal.locked():
        return "Терминал занят. Команда не запущена."

    proc = await asyncio.create_subprocess_exec(
        "bash",
        "-c",
        command,
        stdin=asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
        start_new_session=True,
    )
    try:
        async with asyncio.timeout(67):
            status, stdout, stderr = await asyncio.gather(
                proc.wait(), _read_output(proc.stdout), _read_output(proc.stderr)
            )
    except (TimeoutError, asyncio.CancelledError) as exc:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        await proc.wait()
        if isinstance(exc, asyncio.CancelledError):
            raise
        return "Превышено время выполнения Bash (67 секунд)."
    return f"exit_code: {status}\nstdout:\n{stdout}\nstderr:\n{stderr}"
