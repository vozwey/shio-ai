//! Telegram-обвязка на teloxide: хендлеры сообщений, команд и Guest Mode.
//!
//! Guest Mode: teloxide 0.17 пока не знает апдейты guest_message и метод
//! answerGuestQuery (неизвестные виды апдейтов он превращает в пустой Error).
//! Поэтому вместо штатного polling-listener стоит наш GuestAwareListener:
//! он поллит getUpdates по сырому HTTP с allowed_updates=["message",
//! "guest_message"], guest-сообщения обрабатывает сам, остальные отдаёт
//! в Dispatcher как обычные teloxide Update.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::Arc;

use futures::Stream;
use teloxide::dispatching::Dispatcher;
use teloxide::error_handlers::LoggingErrorHandler;
use teloxide::prelude::*;
use teloxide::stop::{StopFlag, StopToken, mk_stop_token};
use teloxide::types::{BotCommand, ChatId, Message, Update};
use teloxide::update_listeners::{AsUpdateStream, UpdateListener};

use crate::config::Config;
use crate::llm::{Img, Llm, UserInfo, get_presets};
use crate::storage::{DialogStore, Memory};
use crate::text::truncate_chars;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub const COMMANDS: [&str; 4] = ["clear", "skill", "ls", "zv"];

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub bot: Bot,
    /// Клиент без LLM-овского User-Agent: Telegram, файлы, guest-ответы, поллинг.
    pub http: reqwest::Client,
    pub memory: Arc<Memory>,
    pub dialogs: Arc<DialogStore>,
    pub llm: Arc<Llm>,
    pub bot_id: u64,
    pub bot_username: String,
}

// ---------- Чистые помощники (покрыты юнит-тестами) ----------

/// '/skill@shio pirate' -> ('skill', Some('shio'), ['pirate'])
pub fn parse_command(text: &str) -> (String, Option<String>, Vec<String>) {
    let mut parts = text.split_whitespace();
    let head = parts.next().unwrap_or("");
    let head = head.strip_prefix('/').unwrap_or(head);
    let (cmd, target) = match head.split_once('@') {
        Some((cmd, target)) => (cmd.to_string(), Some(target.to_string())),
        None => (head.to_string(), None),
    };
    (cmd, target.filter(|t| !t.is_empty()), parts.map(str::to_string).collect())
}

/// Убрать только упоминание бота `@username` (не [A-Za-z0-9_]),
/// регистр остального не трогаем — иначе ломаются ссылки.
pub fn strip_mention(text: &str, username: &str) -> String {
    if username.is_empty() {
        return text.trim().to_string();
    }
    let needle: Vec<char> = format!("@{username}").chars().collect();
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let matches = chars[i] == '@'
            && i + needle.len() <= chars.len()
            && chars[i..i + needle.len()]
                .iter()
                .zip(&needle)
                .all(|(a, b)| a.to_lowercase().eq(b.to_lowercase()));
        if matches {
            let after = i + needle.len();
            let boundary = after >= chars.len()
                || !(chars[after].is_ascii_alphanumeric() || chars[after] == '_');
            if boundary {
                i = after;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.trim().to_string()
}

pub fn collect_text(msg: &Message, bot_username: &str) -> String {
    let mut parts: Vec<String> = Vec::new();

    let reply = msg.reply_to_message();
    if let Some(rt) = reply {
        let sender = rt
            .from
            .as_ref()
            .map(|u| u.first_name.as_str())
            .unwrap_or("Собеседник");
        let replied_text = rt
            .text()
            .or_else(|| rt.caption())
            .unwrap_or("[медиафайл/картинка]");
        parts.push(format!("[В ответ на сообщение от {sender}: \"{replied_text}\"]"));
    } else if let Some(quote) = msg.quote() {
        parts.push(format!("[Цитата: \"{}\"]", quote.text));
    }

    let current = msg.text().or_else(|| msg.caption()).unwrap_or("");
    let clean_query = strip_mention(current, bot_username);

    if !clean_query.is_empty() {
        parts.push(clean_query);
    } else if reply.is_some() {
        parts.push("Ответь на сообщение выше или опиши прикреплённое медиа.".to_string());
    }

    parts.join("\n\n")
}

fn image_file(msg: &Message) -> Option<(String, String)> {
    // (file_id, mime) картинки в сообщении, если она есть.
    if let Some(photos) = msg.photo() {
        if let Some(last) = photos.last() {
            return Some((last.file.id.to_string(), "image/jpeg".to_string()));
        }
    }
    if let Some(document) = msg.document() {
        if let Some(mime) = &document.mime_type {
            let mime = mime.to_string();
            if mime.starts_with("image/") {
                return Some((document.file.id.to_string(), mime));
            }
        }
    }
    None
}

#[derive(Debug, PartialEq)]
pub enum Route {
    Command(String),
    Process,
    Ignore,
}

fn processable(msg: &Message) -> bool {
    msg.text().is_some()
        || msg.caption().is_some()
        || msg.photo().is_some()
        || image_file(msg).is_some()
}

pub fn route_message(msg: &Message, bot_username: &str, bot_id: u64, guest: bool) -> Route {
    if !processable(msg) {
        return Route::Ignore;
    }
    let raw = msg.text().or_else(|| msg.caption()).unwrap_or("");

    if guest {
        // Guest Mode: как в Python — команды по '/', остальное в работу.
        return if raw.starts_with('/') {
            Route::Command(raw.to_string())
        } else {
            Route::Process
        };
    }

    if msg.chat.is_private() {
        return if raw.starts_with('/') {
            Route::Command(raw.to_string())
        } else {
            Route::Process
        };
    }

    // В группах выполняем только свои команды, чужие не перехватываем.
    if raw.starts_with('/') {
        let (cmd, target, _) = parse_command(raw);
        let bot_tag = format!("@{}", bot_username.to_lowercase());
        let ours = COMMANDS.contains(&cmd.as_str())
            && (target.is_none() || format!("@{}", target.unwrap().to_lowercase()) == bot_tag);
        if ours {
            return Route::Command(raw.to_string());
        }
        // Как в Python: дальше всё равно проверяем упоминание/ответ боту.
    }

    let bot_tag = format!("@{}", bot_username.to_lowercase());
    let is_replied_to_bot = msg
        .reply_to_message()
        .and_then(|rt| rt.from.as_ref())
        .is_some_and(|user| user.id.0 == bot_id);

    if raw.to_lowercase().contains(&bot_tag) || is_replied_to_bot {
        Route::Process
    } else {
        Route::Ignore
    }
}

// ---------- Работа с сообщениями ----------

async fn collect_images(app: &AppState, msg: &Message) -> Result<Vec<Img>, BoxError> {
    let mut images = Vec::new();
    let sources: Vec<Message> = [Some(msg.clone()), msg.reply_to_message().cloned()]
        .into_iter()
        .flatten()
        .collect();
    for source in &sources {
        if let Some((file_id, mime)) = image_file(source) {
            let file = app
                .bot
                .get_file(teloxide::types::FileId(file_id))
                .send()
                .await
                .map_err(|e| -> BoxError { e.to_string().into() })?;
            let url = format!(
                "https://api.telegram.org/file/bot{}/{}",
                app.config.telegram_bot_token, file.path
            );
            let bytes = app.http.get(&url).send().await?.error_for_status()?.bytes().await?;
            images.push(Img { data: bytes.to_vec(), mime });
        }
    }
    Ok(images)
}

async fn answer(app: &AppState, msg: &Message, guest_query_id: Option<&str>, text: &str) {
    if let Some(guest_query_id) = guest_query_id {
        // answerGuestQuery: в teloxide этого метода пока нет, зовём по HTTP.
        let result_id = format!("{:x}", md5::compute(format!("g_{guest_query_id}").as_bytes()));
        let body = serde_json::json!({
            "guest_query_id": guest_query_id,
            "result": {
                "type": "article",
                "id": result_id,
                "title": "Ответ",
                "input_message_content": { "message_text": text }
            }
        });
        let url = format!(
            "https://api.telegram.org/bot{}/answerGuestQuery",
            app.config.telegram_bot_token
        );
        match app.http.post(&url).json(&body).send().await {
            Ok(resp) if resp.status().is_success() => {}
            Ok(resp) => tracing::warn!("answerGuestQuery: HTTP {}", resp.status()),
            Err(e) => tracing::warn!("answerGuestQuery: {e}"),
        }
        return;
    }
    if let Err(e) = app.bot.send_message(ChatId(msg.chat.id.0), text).send().await {
        tracing::warn!("send_message: {e}");
    }
}

async fn process_and_reply(app: &AppState, msg: &Message, guest_query_id: Option<String>) {
    let Some(from_user) = &msg.from else {
        return;
    };

    let prompt_text = collect_text(msg, &app.bot_username);
    if prompt_text.is_empty() {
        return;
    }

    let images = match collect_images(app, msg).await {
        Ok(images) => images,
        Err(e) => {
            tracing::warn!("Не удалось загрузить изображение: {e}");
            Vec::new()
        }
    };

    let user_info = UserInfo {
        id: from_user.id.0,
        first_name: from_user.first_name.clone(),
        last_name: from_user.last_name.clone(),
        username: from_user.username.clone(),
    };

    let guest = guest_query_id.is_some();
    let reply_text = match app.llm.ask(
        &app.dialogs,
        msg.chat.id.0,
        &prompt_text,
        Some(user_info),
        images,
        guest,
    )
    .await
    {
        Ok(answer) => answer,
        Err(e) => {
            tracing::error!("Ошибка ask_llm: {e}");
            truncate_chars(&format!("Произошла ошибка: {e}"), app.config.answer_max_char)
        }
    };

    if reply_text.is_empty() {
        tracing::warn!("Пустой ответ от LLM, пропускаю отправку");
        return;
    }

    answer(app, msg, guest_query_id.as_deref(), &reply_text).await;
}

async fn handle_command(app: &AppState, msg: &Message, raw: &str, guest_query_id: Option<&str>) {
    let guest = guest_query_id.is_some();
    let chat_id = msg.chat.id.0;
    let (cmd, _, args) = parse_command(raw);

    match cmd.as_str() {
        "start" => {
            answer(
                app,
                msg,
                guest_query_id,
                "Привет! Я - момащка шио. Отправь мне сообщение, или вызови через @ в любом чате.",
            )
            .await;
            let commands = vec![BotCommand::new("start", "Запустить бота")];
            if let Err(e) = app.bot.set_my_commands(commands).send().await {
                tracing::warn!("set_my_commands: {e}");
            }
        }
        "clear" => {
            app.dialogs.clear(chat_id, guest);
            answer(app, msg, guest_query_id, "Контекст диалога очищен.").await;
        }
        "skill" => {
            let available = get_presets().join(", ");
            let Some(name) = args.first() else {
                answer(
                    app,
                    msg,
                    guest_query_id,
                    &format!("Доступные скиллы: {available}.\nИспользование: /skill <имя>"),
                )
                .await;
                return;
            };
            if !get_presets().contains(name) {
                answer(
                    app,
                    msg,
                    guest_query_id,
                    &format!("Скилла {name} нет. Доступные: {available}."),
                )
                .await;
                return;
            }
            app.dialogs.set_persona(chat_id, guest, name);
            answer(app, msg, guest_query_id, &format!("Скилл {name} применён.")).await;
        }
        "ls" => {
            answer(app, msg, guest_query_id, &get_presets().join(", ")).await;
        }
        "zv" => {
            // /zv — переключить; /zv on и /zv off — задать явно
            let current = app.dialogs.snapshot(chat_id, guest).zv;
            let choice = args.first().map(|a| a.to_lowercase());
            let new = match choice.as_deref() {
                Some("on") => true,
                Some("off") => false,
                _ => !current,
            };
            app.dialogs.set_zv(chat_id, guest, new);
            answer(
                app,
                msg,
                guest_query_id,
                if new { "Замена букв включена." } else { "Замена букв выключена." },
            )
            .await;
        }
        _ => {
            answer(app, msg, guest_query_id, "пошел нахуй").await;
        }
    }
}

pub async fn handle_message(app: &AppState, msg: Message) {
    match route_message(&msg, &app.bot_username, app.bot_id, false) {
        Route::Command(raw) => handle_command(app, &msg, &raw, None).await,
        Route::Process => process_and_reply(app, &msg, None).await,
        Route::Ignore => {}
    }
}

pub async fn handle_guest(app: &AppState, msg: Message, guest_query_id: String) {
    match route_message(&msg, &app.bot_username, app.bot_id, true) {
        Route::Command(raw) => handle_command(app, &msg, &raw, Some(&guest_query_id)).await,
        Route::Process => process_and_reply(app, &msg, Some(guest_query_id)).await,
        Route::Ignore => {}
    }
}

/// Сырой guest_message из getUpdates: объект Message + поле guest_query_id.
async fn handle_guest_value(app: &AppState, mut value: serde_json::Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    let Some(guest_query_id) = object
        .remove("guest_query_id")
        .and_then(|v| v.as_str().map(str::to_string))
    else {
        tracing::warn!("guest_message без guest_query_id");
        return;
    };
    let msg: Message = match serde_json::from_value(value) {
        Ok(msg) => msg,
        Err(e) => {
            tracing::warn!("не удалось разобрать guest_message: {e}");
            return;
        }
    };
    handle_guest(app, msg, guest_query_id).await;
}

// ---------- teloxide-обвязка ----------

async fn on_message(app: AppState, msg: Message) -> Result<(), BoxError> {
    handle_message(&app, msg).await;
    Ok(())
}

/// Начальный offset: скинуть уже накопленные апдейты (drop_pending_updates).
pub async fn initial_offset(http: &reqwest::Client, token: &str) -> i32 {
    let url = format!("https://api.telegram.org/bot{token}/getUpdates");
    let body = serde_json::json!({ "offset": -1, "limit": 1, "timeout": 0 });
    match http.post(&url).json(&body).send().await {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(json) => json["result"]
                .as_array()
                .and_then(|list| list.last())
                .and_then(|last| last["update_id"].as_i64())
                .map(|id| (id + 1) as i32)
                .unwrap_or(0),
            Err(_) => 0,
        },
        Err(e) => {
            tracing::warn!("initial getUpdates: {e}");
            0
        }
    }
}

struct ListenerState {
    http: reqwest::Client,
    token: String,
    app: AppState,
    offset: i32,
    buffer: VecDeque<Update>,
    stop_flag: StopFlag,
}

impl ListenerState {
    async fn next_update(&mut self) -> Option<Update> {
        loop {
            if self.stop_flag.is_stopped() {
                return None;
            }
            if let Some(update) = self.buffer.pop_front() {
                return Some(update);
            }
            if let Err(e) = self.poll_once().await {
                tracing::warn!("getUpdates: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }
    }

    async fn poll_once(&mut self) -> Result<(), BoxError> {
        let url = format!("https://api.telegram.org/bot{}/getUpdates", self.token);
        let body = serde_json::json!({
            "offset": self.offset,
            "timeout": 15,
            "limit": 100,
            "allowed_updates": ["message", "guest_message"]
        });
        let response = self
            .http
            .post(&url)
            .json(&body)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await?;
        let json: serde_json::Value = response.json().await?;
        if json["ok"].as_bool() != Some(true) {
            return Err(format!("getUpdates не ок: {json}").into());
        }
        for raw in json["result"].as_array().cloned().unwrap_or_default() {
            if let Some(id) = raw["update_id"].as_i64() {
                self.offset = (id + 1) as i32;
            }
            if let Some(guest) = raw.get("guest_message").cloned() {
                let app = self.app.clone();
                tokio::spawn(async move {
                    handle_guest_value(&app, guest).await;
                });
                continue;
            }
            match serde_json::from_value::<Update>(raw) {
                Ok(update) => self.buffer.push_back(update),
                Err(e) => tracing::warn!("не удалось разобрать update: {e}"),
            }
        }
        Ok(())
    }
}

pub struct GuestAwareListener {
    app: AppState,
    http: reqwest::Client,
    token: String,
    offset: i32,
    stop_token: StopToken,
    stop_flag: StopFlag,
}

impl GuestAwareListener {
    pub fn new(app: AppState, offset: i32) -> Self {
        let (stop_token, stop_flag) = mk_stop_token();
        Self {
            token: app.config.telegram_bot_token.clone(),
            http: app.http.clone(),
            app,
            offset,
            stop_token,
            stop_flag,
        }
    }
}

impl UpdateListener for GuestAwareListener {
    type Err = std::convert::Infallible;

    fn stop_token(&mut self) -> StopToken {
        self.stop_token.clone()
    }

    fn hint_allowed_updates(&mut self, _hint: &mut dyn Iterator<Item = teloxide::types::AllowedUpdate>) {
        // allowed_updates у нас захардкожены в поллинге: message + guest_message.
    }
}

impl<'a> AsUpdateStream<'a> for GuestAwareListener {
    type StreamErr = std::convert::Infallible;
    type Stream = Pin<Box<dyn Stream<Item = Result<Update, Self::StreamErr>> + Send + 'a>>;

    fn as_stream(&'a mut self) -> Self::Stream {
        let state = ListenerState {
            http: self.http.clone(),
            token: self.token.clone(),
            app: self.app.clone(),
            offset: self.offset,
            buffer: VecDeque::new(),
            stop_flag: self.stop_flag.clone(),
        };
        Box::pin(futures::stream::unfold(state, |mut state| async move {
            state.next_update().await.map(|update| (Ok(update), state))
        }))
    }
}

pub async fn dispatch(app: AppState, offset: i32) {
    let schema = Update::filter_message().endpoint(on_message);
    let mut dispatcher = Dispatcher::builder(app.bot.clone(), schema)
        .dependencies(teloxide::dptree::deps![app.clone()])
        .enable_ctrlc_handler()
        .build();
    let listener = GuestAwareListener::new(app, offset);
    dispatcher
        .dispatch_with_listener(
            listener,
            LoggingErrorHandler::with_custom_text("An error from the update listener"),
        )
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(json: serde_json::Value) -> Message {
        serde_json::from_value(json).expect("test message must deserialize")
    }

    fn base_message(extra: serde_json::Value) -> Message {
        let mut value = serde_json::json!({
            "message_id": 1,
            "date": 1_700_000_000,
            "chat": { "id": 1, "type": "private" },
            "from": { "id": 1, "is_bot": false, "first_name": "Вася" }
        });
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        message(value)
    }

    #[test]
    fn parse_command_splits_target_and_args() {
        assert_eq!(
            parse_command("/skill@shio pirate"),
            ("skill".to_string(), Some("shio".to_string()), vec!["pirate".to_string()])
        );
        assert_eq!(parse_command("/zv"), ("zv".to_string(), None, Vec::<String>::new()));
    }

    #[test]
    fn strip_mention_keeps_other_text_and_case() {
        assert_eq!(
            strip_mention("@shiobot Открой https://youtu.be/AbCdEf", "ShioBot"),
            "Открой https://youtu.be/AbCdEf"
        );
        // Не трогаем похожие ники и адреса, где после ника буква или цифра
        assert_eq!(strip_mention("@shiobot2 привет", "ShioBot"), "@shiobot2 привет");
    }

    #[test]
    fn collect_text_includes_reply_quote() {
        let replied = base_message(serde_json::json!({ "text": "прошлый ответ" }));
        let mut value = serde_json::json!({
            "message_id": 2, "date": 1_700_000_000,
            "chat": { "id": -100, "type": "group" },
            "from": { "id": 1, "is_bot": false, "first_name": "Вася" },
            "text": "а подробнее?", "reply_to_message": serde_json::to_value(&replied).unwrap()
        });
        let msg = message(std::mem::take(&mut value));
        let text = collect_text(&msg, "ShioBot");
        assert!(text.contains("[В ответ на сообщение от Вася: \"прошлый ответ\"]"), "{text}");
        assert!(text.contains("а подробнее?"), "{text}");
    }

    #[test]
    fn group_routing_matches_python() {
        let group = |extra: serde_json::Value| {
            let mut value = serde_json::json!({
                "message_id": 3, "date": 1_700_000_000,
                "chat": { "id": -100, "type": "supergroup" },
                "from": { "id": 2, "is_bot": false, "first_name": "Петя" }
            });
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            message(value)
        };
        // Своя команда — в работу, чужая и болтовня — мимо
        assert_eq!(
            route_message(&group(serde_json::json!({"text": "/skill@ShioBot pidr"})), "ShioBot", 999, false),
            Route::Command("/skill@ShioBot pidr".into())
        );
        assert_eq!(
            route_message(&group(serde_json::json!({"text": "/clear@OtherBot"})), "ShioBot", 999, false),
            Route::Ignore
        );
        assert_eq!(
            route_message(&group(serde_json::json!({"text": "/weather"})), "ShioBot", 999, false),
            Route::Ignore
        );
        assert_eq!(
            route_message(&group(serde_json::json!({"text": "просто болтовня"})), "ShioBot", 999, false),
            Route::Ignore
        );
        assert_eq!(
            route_message(&group(serde_json::json!({"text": "@ShioBot привет"})), "ShioBot", 999, false),
            Route::Process
        );
    }
}
