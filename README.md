# ShioAI — настраиваемый Telegram-бот с памятью

Telegram-бот на aiogram 3 + [Pydantic AI](https://ai.pydantic.dev) + OpenAI-совместимый API, с общим контекстом диалога на чат.

## Возможности

- Все настройки задаются через `.env` (`.env.example` для шаблона)
- Работает в личных сообщениях, в группах (по упоминанию или ответу на сообщение бота) и через **Guest Mode** (ответы через `@bot` в любом чате)
- Контекст диалога общий для всех участников чата и хранится в оперативной памяти (последние `CONTEXT_SIZE` сообщений) — при перезапуске переписки теряются. В историю попадают вопрос с именем автора и финальный ответ; вызовы тулов и картинки не сохраняются
- Персоны — файлы в `src/prompts/`. Выбранный скилл и настройка `/zv` не входят в историю, поэтому не слетают при её обрезке
- Постоянная память — единое SQLite-хранилище пар «название — значение» с тегами и опциональной привязкой к uid владельца. Личные факты о человеке пишутся с тегом (например, «Про nakiperu»), глобальные факты — без владельца. Загружается из SQLite при старте, дальше живёт в RAM
- Тул-коллинг: `search_web`, `fetch_url`, `add_memory` (с тегами и `owner_uid`), `search_memory` (поиск по диалогам + парам + тегам), `list_memory_tags` (все категории), `get_memory_by_tag` (факты категории), `list_memory`, `delete_memory`
- `search_memory(query, tag)` ищет подстроку (case-insensitive) по истории текущего диалога, названиям, значениям и тегам фактов; `tag` фильтрует поиск внутри категории
- Лимит ответа: `max_tokens` через API + жёсткая обрезка до `ANSWER_MAX_CHAR` символов
- Модель сама решает, когда вызвать инструмент, и может сделать несколько кругов подряд, видя все результаты. На последнем разрешённом запросе тулы отключаются, и она отвечает тем, что есть. Результаты инструментов в ответ пользователю не попадают.

## Команды

Работают в личке, в группах (`/команда` или `/команда@имя_бота`) и в Guest Mode.

| Команда | Что делает |
| --- | --- |
| `/skill <имя>` | Выбрать персону; без имени — список |
| `/ls` | Список персон |
| `/clear` | Очистить историю и вернуть персону по умолчанию |
| `/zv` | Выключить или включить замену букв в ответах (`/zv on`, `/zv off`); по умолчанию включена |

## Быстрый старт

Одна команда — и всё: клонирует репозиторий в текущую папку, создаёт venv, ставит зависимости, готовит `.env` и запускает бота. Нужны только `git` и Python 3.11+:

```bash
[ -d shio-ai/.git ] || git clone https://github.com/vozwey/shio-ai.git
cd shio-ai
python3 -m venv .venv
.venv/bin/pip install -r requirements.txt
[ -f .env ] || cp .env.example .env
./start.sh
```

Что произойдёт:

1. В текущей директории появится папка `shio-ai/` — клон репозитория (если она уже есть, клонирование пропускается)
2. Создастся виртуальное окружение `.venv` и встанут все зависимости из `requirements.txt`
3. Из `.env.example` создастся `.env` (если его ещё нет — существующий не трогается)
4. Бот запустится через `start.sh` и будет работать в этом терминале (`Ctrl+C` — остановить)

> Перед первым запуском впиши токены в `.env` (`TELEGRAM_BOT_TOKEN` и `OPENAI_API_KEY`), иначе бот упадёт на старте.

Повторный запуск, когда всё уже настроено:

```bash
cd shio-ai && ./start.sh
```

Обновление до последней версии с GitHub (`git pull` + переустановка зависимостей):

```bash
cd shio-ai && ./update.sh
```

> Если `python3 -m venv` ругается — на Debian/Ubuntu поставь `sudo apt install python3-venv`.

### Windows (PowerShell)

```powershell
git clone https://github.com/vozwey/shio-ai.git
cd shio-ai
python -m venv .venv
.\.venv\Scripts\pip.exe install -r requirements.txt
if (-not (Test-Path .env)) { Copy-Item .env.example .env }
notepad .env
.\.venv\Scripts\python.exe main.py
```

## Установка вручную

Если хочется по шагам (или репозиторий уже склонирован):

```bash
python3 -m venv .venv
.venv/bin/pip install -r requirements.txt
cp .env.example .env
# отредактируйте .env — обязательны TELEGRAM_BOT_TOKEN и OPENAI_API_KEY
.venv/bin/python main.py
```

## Установка на сервер

Скрипт `install.sh` делает всё сам: клонирует бота в `~/shio-ai`, ставит зависимости, настраивает systemd-сервис `shio` (автозапуск после перезагрузки + перезапуск при падении) и запускает бота. Запускать от root — `sudo` не нужен; git и Python 3.11+ уже должны быть установлены.

Одна команда — скачивает `install.sh` и сразу его запускает:

```bash
curl -fsSL https://raw.githubusercontent.com/vozwey/shio-ai/main/install.sh | bash
```

Если нет `curl` — то же через `wget`:

```bash
wget -qO- https://raw.githubusercontent.com/vozwey/shio-ai/main/install.sh | bash
```

Или привычнее вручную, через клон:

```bash
git clone https://github.com/vozwey/shio-ai.git
cd shio-ai
./install.sh
```

Если токены в `~/shio-ai/.env` ещё пустые — впиши их и сделай `systemctl start shio`.

Обновление до новой версии:

```bash
cd ~/shio-ai && ./update.sh && systemctl restart shio
```

Логи: `journalctl -u shio -f`.

## Настройки (.env)

| Параметр | По умолчанию | Описание |
| --- | --- | --- |
| `TELEGRAM_BOT_TOKEN` | *(обязательно)* | Токен от [@BotFather](https://t.me/BotFather) |
| `OPENAI_API_KEY` | *(обязательно)* | API-ключ |
| `OPENAI_BASE_URL` | `https://api.openai.com/v1` | Базовый URL API (можно любой OpenAI-совместимый сервис) |
| `OPENAI_MODEL` | `gpt-4o-mini` | Имя модели |
| `OPENAI_TEMPERATURE` | `0.7` | Температура генерации |
| `OPENAI_MAX_TOKENS` | `1500` | Лимит токенов ответа **через API** |
| `OPENAI_REASONING_EFFORT` | *(не задан)* | `reasoning_effort` для reasoning-моделей |
| `OPENAI_USER_AGENT` | `claude-cli/2.0.0 (external, cli)` | User-Agent запросов к API (agentrouter отклоняет незнакомые); пустая строка — стандартный |
| `MEMORY_DB_PATH` | `memory.db` | Путь к SQLite-базе памяти (загружается при старте) |
| `LOG_LEVEL` | `INFO` | Уровень логирования |
| `ANSWER_MAX_CHAR` | `4000` | Жёсткий лимит символов финального ответа |
| `CONTEXT_SIZE` | `20` | Размер контекста диалога (сообщений в RAM) |
| `CONTEXT_SCOPE` | `chat` | `chat` — своя история, скилл и `/zv` у каждого чата; `global` — одна на все чаты |
| `SNIPPET_CONTEXT_CHARS` | `25` | Символов контекста вокруг найденного слова в search_memory |
| `SEARCH_MAX_RESULTS` | `20` | Максимум сниппетов, возвращаемых search_memory |
| `TOOL_RESULT_MAX_CHAR` | `2000` | Лимит символов результата тула для модели |
| `TOOL_MAX_ITERATIONS` | `5` | Максимум итераций тул-коллинга за один ответ (защита от бесконечного цикла) |

> `*.env` добавлен в `.gitignore` — не коммитьте реальные ключи.

> OpenAI-совместимое API лимитирует вывод только в токенах, не в символах.
> `OPENAI_MAX_TOKENS=1500` ≈ 4000–6000 русских символов; если модель всё же вернёт больше,
> ответ будет обрезан до `ANSWER_MAX_CHAR`.

## Тесты

```bash
.venv/bin/pip install -r requirements-dev.txt
.venv/bin/python -m pytest
```

Сеть и токены не нужны: вместо модели — локальный поддельный OpenAI-сервер, вместо Telegram — поддельная сессия aiogram, апдейты проходят через настоящие хендлеры.
