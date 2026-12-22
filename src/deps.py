from dataclasses import dataclass


@dataclass
class Deps:
    """Что тулы знают о текущем запуске (модель этого не видит и не подделает)."""

    chat_id: int
    guest: bool = False
