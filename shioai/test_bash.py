import json
import unittest
from unittest.mock import patch

from src.tools.registry import TOOLS_REGISTRY, execute_tool


class BashTests(unittest.IsolatedAsyncioTestCase):
    async def test_confirmation(self):
        tool = TOOLS_REGISTRY["bash"]
        self.assertEqual(list(tool.schema["properties"]), ["command"])
        command = "printf ok | cat; printf err >&2; exit 7"
        with patch("src.tools.bash._confirm", return_value=True) as confirm:
            result = await execute_tool(42, "bash", json.dumps({
                "command": command, "user_id": 999
            }))
        confirm.assert_called_once_with(42, command)
        self.assertEqual(result, "exit_code: 7\nstdout:\nok\nstderr:\nerr")

    async def test_no_terminal(self):
        with patch("os.open", side_effect=OSError), patch("asyncio.create_subprocess_exec") as run:
            result = await execute_tool(42, "bash", '{"command":"true"}')
        run.assert_not_called()
        self.assertIn("не запущена", result)

    async def test_wrong_code(self):
        with (
            patch("os.open", return_value=123),
            patch("os.close"),
            patch("os.tcgetpgrp", return_value=1),
            patch("os.getpgrp", return_value=1),
            patch("os.write", side_effect=lambda fd, data: len(data)),
            patch("select.select", return_value=([123], [], [])),
            patch("os.read", return_value=b"\n"),
            patch("asyncio.create_subprocess_exec") as run,
        ):
            await execute_tool(42, "bash", '{"command":"true"}')
        run.assert_not_called()
