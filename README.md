# ShioAI — настраиваемый Telegram-бот с памятью (Rust)

Telegram-бот на Rust: **[teloxide](https://github.com/teloxide/teloxide)** (Telegram API) + **[Rig](https://github.com/0xPlaygrounds/rig)** (LLM, OpenAI-совместимый Chat Completions API) + **[Turso](https://github.com/tursodatabase/turso)** (память) — вместо прежнего стека aiogram / Pydantic AI / SQLite на Python.

Бинарь собирается **полностью статическим** (musl + `crt-static`, включая libc): один файл `shio-ai`, ему не нужны ни Python, ни системная libc, ни CA-сертификаты хоста.

## Возможности

- Все настройки задаются через `.env` (`.env.example` для шаблона), имена переменных те же, что в Python-версии
- Работает в личных сообщениях, в группах (по упоминанию или ответу на сообщение бота) и через **Guest Mode** (ответы через `@bot` в любом чате)
- Контекст диалога общий для всех участников чата и хранится в оперативной памяти (последние `CONTEXT_SIZE` сообщений) — при перезапуске переписки теряются. В историю попадают вопрос с именем автора и финальный ответ; вызовы тулов и картинки не сохраняются
- Персоны — файлы в `src/prompts/` (встраиваются в бинарь при сборке; новый файл = новый скилл). Выбранный скилл и настройка `/zv` не входят в историю, поэтому не слетают при её обрезке
- Постоянная память — единое Turso-хранилище пар «название — значение» с тегами и опциональной привязкой к uid владельца. Схема базы совпадает с прежней SQLite-схемой: существующий `porno.db`/`memory.db` открывается как есть. Локально писаться может как в файл, так и (если заданы `TURSO_DATABASE_URL`/`TURSO_AUTH_TOKEN`) с синхронизацией в Turso Cloud. Загружается из Turso при старте, дальше живёт в RAM
- Тул-коллинг: `search_web`, `fetch_url`, `add_memory` (с тегами и `owner_uid`), `search_memory` (поиск по диалогам + парам + тегам), `list_memory_tags` (все категории), `get_memory_by_tag` (факты категории), `list_memory`, `delete_memory`
- `search_memory(query, tag)` ищет подстроку (case-insensitive) по истории текущего диалога, названиям, значениям и тегам фактов; `tag` фильтрует поиск внутри категории
- Лимит ответа: `max_tokens` через API + жёсткая обрезка до `ANSWER_MAX_CHAR` символов
- Модель сама решает, когда вызвать инструмент, и может сделать несколько кругов подряд, видя все результаты. На последнем разрешённом запросе тулы отключаются (`tool_choice=none` + wrap-up подсказка), и она отвечает тем, что есть. Результаты инструментов в ответ пользователю не попадают. Ошибки тулов уходят модели строкой «Ошибка тула: …», а не роняют бота
- Картинки (фото и image-документы, в том числе прикреплённые к сообщению-ответу) отправляются модели; в историю пишется пометка `[изображение]`

## Команды

Работают в личке, в группах (`/команда` или `/команда@имя_бота`) и в Guest Mode.

| Команда | Что делает |
| --- | --- |
| `/skill <имя>` | Выбрать персону; без имени — список |
| `/ls` | Список персон |
| `/clear` | Очистить историю и вернуть персону по умолчанию |
| `/zv` | Выключить или включить замену букв в ответах (`/zv on`, `/zv off`); по умолчанию включена |

## Быстрый старт (Linux x86_64)

В каталоге с правом записи скачай последний статический релиз одной командой.

```bash
curl -fL https://github.com/vozwey/shio-ai/releases/latest/download/shio-ai -o shio-ai.new && chmod +x shio-ai.new && mv -fT shio-ai.new shio-ai
```

Положи рядом с `shio-ai` файл `.env` по [полному шаблону](.env.example) или заполни минимум для OpenAI.

```dotenv
TELEGRAM_BOT_TOKEN=
OPENAI_API_KEY=
OPENAI_BASE_URL=https://api.openai.com/v1
```

Запуск — `./shio-ai`. При запуске из другого каталога бот найдёт соседний `.env` и создаст базу относительно него. Переменные процесса имеют приоритет. Если рядом файла нет, сохраняется поиск `.env` из рабочего каталога.

Инструмент `bash` доступен во всех чатах. Разрешены только точные команды из `ALLOWED` в [bash.rs](src/tools/bash.rs). Бот запускает утилиты напрямую через PATH. Результат видит модель.

## Сборка из исходников

Нужны Rust (cargo) и `musl-tools`, если собираешь на своей машине:

```bash
git clone https://github.com/vozwey/shio-ai.git
cd shio-ai
cp .env.example .env   # вписать TELEGRAM_BOT_TOKEN и OPENAI_API_KEY
./build-static.sh      # соберёт ./shio-ai — полностью статичный бинарь
./start.sh
```

`build-static.sh` собирает таргет `x86_64-unknown-linux-musl` (см. `.cargo/config.toml`: musl + `+crt-static` + `link-self-contained`), копирует бинарь в корень репозитория и проверяет `ldd` — должна быть строка `not a dynamic executable`. Дальше этот один файл можно копировать на сервер без всего остального репозитория (рядом нужен только `.env` и файл базы памяти — персоны уже зашиты в бинарь).

Если Rust ставить не хочется: в GitHub Actions каждое событие собирает такой же статичный бинарь и кладёт его в артефакт запуска (`shio-ai-static`, плюс `shio-ai.sha256`).

## Установка на сервер

Скрипт `install.sh` делает всё сам: клонирует бота в `~/shio-ai`, скачивает статичный бинарь из GitHub Releases, настраивает systemd-сервис `shio` (автозапуск после перезагрузки + перезапуск при падении) и запускает бота. Запускать от root.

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
| `OPENAI_BASE_URL` | *(обязательно)* | Базовый URL API (можно любой OpenAI-совместимый сервис) |
| `OPENAI_MODEL` | `gpt-4o-mini` | Имя модели |
| `OPENAI_TEMPERATURE` | `0.7` | Температура генерации |
| `OPENAI_MAX_TOKENS` | `1500` | Лимит токенов ответа **через API** |
| `OPENAI_REASONING_EFFORT` | *(не задан)* | `reasoning_effort` для reasoning-моделей |
| `OPENAI_USER_AGENT` | `claude-cli/2.0.0 (external, cli)` | User-Agent запросов к LLM API (agentrouter отклоняет незнакомые); пустая строка — стандартный |
| `MEMORY_DB_PATH` | `memory.db` | Путь к Turso-базе памяти (загружается при старте) |
| `TURSO_DB_PATH` | — | То же, приоритетнее `MEMORY_DB_PATH` |
| `TURSO_DATABASE_URL` | *(не задан)* | Если задан — синхронизация с Turso Cloud (локальный файл — рабочая копия) |
| `TURSO_AUTH_TOKEN` | *(не задан)* | Токен Turso Cloud |
| `LOG_LEVEL` | `INFO` | Уровень логирования (или EnvFilter-директивы вида `shio_ai=debug`) |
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

## Как устроено внутри (и что чем заменено)

| Python-версия | Rust-версия |
| --- | --- |
| aiogram 3 (Bot, Dispatcher) | teloxide 0.17 (Bot, Dispatcher) |
| Pydantic AI `Agent` | Rig: completion-модель OpenAI-провайдера (`rig_core`), ручной тул-луп в `src/llm.rs` |
| `ToolGuard` + `WrapUpAtLimits` | своя обёртка в том же лупе: лог, обрезка результата, wrap-up на последнем круге |
| sqlite3 (файл памяти) | Turso (`turso`): локальный файл, опционально Turso Cloud sync |
| ddgs + trafilatura | DuckDuckGo HTML + свой экстрактор текста на `scraper` (`src/tools/web.rs`) |
| pydantic-settings | `src/config.rs` (dotenvy + парсинг из env) |
| logging | tracing / tracing-subscriber |

Пара мест, где teloxide пока не дотягивает до aiogram, поэтому сделан минимально свой код:

- **Guest Mode.** teloxide 0.17 не знает апдейты `guest_message` и метод `answerGuestQuery`. Поэтому поллинг не штатный, а `GuestAwareListener` в `src/bot.rs`: он ходит в `getUpdates` (`allowed_updates=["message","guest_message"]`), guest-сообщения обрабатывает сам, остальные отдаёт в Dispatcher как обычные Update. Ответ guest'у уходит прямым POST `answerGuestQuery`.
- **TLS.** Чтобы бинарь остался статическим, `native-tls`/OpenSSL не используется вообще: один reqwest-клиент на rustls с **ring** (без aws-lc-rs, которому нужен cmake) и провайдером крипты, установленным вручную. Корни — системные плюс встроенные Mozilla (`webpki-root-certs`), поэтому HTTPS работает без системных CA-сертификатов. Этот клиент передаётся и в teloxide (`Bot::with_client`), и в Rig (`rig_reqwest::ReqwestClient::from`), и в веб-тулы.

Нюансы совместимости с прежним поведением:

- В API всегда уходит `max_tokens`, а не `max_completion_tokens` (DeepSeek и OpenAI-совместимые шлюзы ждут именно его) — Rig для этого используется через Chat Completions wire (`client.chat(...)`), а не Responses.
- Для моделей с `deepseek` в имени выбирается DeepSeek-диалект Rig: без него Rig не возвращает `reasoning_content` в историю, а DeepSeek без него в истории с тулами отвечает ошибкой. Reasoning финального ответа сохраняется (как раньше) и уходит обратно в следующих запросах.
- `OPENAI_USER_AGENT` по-прежнему можно задать — agentrouter иначе отвечает 401.

## Тесты

```bash
cargo test
```

Сеть и токены не нужны: вместо модели — локальный поддельный OpenAI-сервер (тесты видят настоящие HTTP-запросы Rig: заголовки, `max_tokens`, тулы, `reasoning_content`), вместо Telegram — JSON-сообщения teloxide напрямую в хендлеры/роутинг, вместо «память с нуля» — настоящая Turso-база, включая открытие файла, созданного старой Python-версией (`tests/fixtures/legacy.db`).
