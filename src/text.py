_ZV_TABLE = str.maketrans(
    {"з": "z", "З": "Z", "с": "z", "С": "Z", "в": "v", "В": "V"}
)


def zv(text: str) -> str:
    return text.translate(_ZV_TABLE)


def truncate(text: str, limit: int) -> str:
    if len(text) <= limit:
        return text
    return text[:limit] + "...[обрезано]"


def elide(text: str, head: int = 25, tail: int = 25) -> str:
    """Середина длинной строки заменяется на «...» — для логов."""
    if len(text) <= head + tail + 3:
        return text
    return f"{text[:head]}...{text[-tail:]}"
