from src.tools.memory import (
    add_memory,
    delete_memory,
    get_memory_by_tag,
    list_memory,
    list_memory_tags,
    search_memory,
)
from src.tools.web import fetch_url, search_web

TOOLS = [
    search_web,
    fetch_url,
    add_memory,
    search_memory,
    list_memory_tags,
    get_memory_by_tag,
    list_memory,
    delete_memory,
]

__all__ = ["TOOLS"]
