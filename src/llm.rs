//! Агент на Rig: модель, персоны и один ход диалога.
//!
//! Тул-луп написан вручную поверх completion-модели Rig (как в примере
//! manual_tool_calls у Rig), потому что нужна семантика Python-версии:
//! ToolGuard (лог/обрезка/ошибка строкой) и WrapUpAtLimits — на последнем
//! разрешённом запросе тулы отключаются, модель отвечает тем, что есть.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use base64::Engine;
use rig_core::completion::CompletionRequest;
use rig_core::driver::Model;
use rig_core::message::{
    AssistantContent, AssistantMessage, Image, ImageDetail, ImageMediaType, Message, ToolChoice,
    UserContent,
};
use rig_core::providers::openai::wire::{Chat, DEEPSEEK as DEEPSEEK_DIALECT, OPENAI as OPENAI_DIALECT};
use rig_core::providers::openai::OpenAIConfig;

use crate::config::Config;
use crate::deps::Deps;
use crate::storage::{DialogStore, turn_texts};
use crate::text::{elide, truncate, truncate_chars, zv};
use crate::tools::Tools;

mod generated_prompts {
    include!(concat!(env!("OUT_DIR"), "/prompts.rs"));
}

pub const IMAGE_PLACEHOLDER: &str = "[изображение]";
pub const WRAP_UP_PROMPT: &str = "Это последний запрос: инструменты вызывать больше нельзя. Ответь сейчас по тому, \
что уже узнал, а если чего-то выяснить не удалось — скажи об этом.";

fn presets() -> &'static HashMap<String, String> {
    static PRESETS: OnceLock<HashMap<String, String>> = OnceLock::new();
    PRESETS.get_or_init(|| {
        generated_prompts::PROMPTS
            .iter()
            .map(|(name, text)| (name.to_string(), text.trim().to_string()))
            .collect()
    })
}

pub fn get_presets() -> Vec<String> {
    let mut names: Vec<String> = presets().keys().cloned().collect();
    names.sort();
    names
}

pub fn system_prompt(persona: &str) -> String {
    let presets = presets();
    let prompt = presets.get(persona).unwrap_or_else(|| &presets["default"]);
    format!(
        "{prompt}\n\n## Доступные инструменты\nУ тебя есть инструменты: {}. Используй их эффективно и по делу.",
        crate::tools::TOOL_NAMES.join(", ")
    )
}

#[derive(Debug, Clone)]
pub struct UserInfo {
    pub id: u64,
    pub first_name: String,
    pub last_name: Option<String>,
    pub username: Option<String>,
}

pub fn author_line(user: &UserInfo) -> String {
    let mut who = user.first_name.clone();
    if let Some(last) = &user.last_name {
        who.push(' ');
        who.push_str(last);
    }
    if let Some(username) = &user.username {
        who.push_str(&format!(" (@{username})"));
    }
    format!("[Автор: {who}, uid={}]", user.id)
}

#[derive(Debug, Clone)]
pub struct Img {
    pub data: Vec<u8>,
    pub mime: String,
}

fn rig_media_type(mime: &str, bytes: &[u8]) -> Option<ImageMediaType> {
    let mapped = match mime {
        "image/jpeg" | "image/jpg" => Some(ImageMediaType::JPEG),
        "image/png" => Some(ImageMediaType::PNG),
        "image/gif" => Some(ImageMediaType::GIF),
        "image/webp" => Some(ImageMediaType::WEBP),
        "image/heic" => Some(ImageMediaType::HEIC),
        "image/heif" => Some(ImageMediaType::HEIF),
        "image/svg+xml" => Some(ImageMediaType::SVG),
        _ => None,
    };
    mapped.or_else(|| ImageMediaType::sniff(bytes))
}

pub struct Llm {
    model: Model<Chat>,
    config: Arc<Config>,
    http: reqwest::Client,
    memory: Arc<crate::storage::Memory>,
}

pub fn build_llm(
    config: Arc<Config>,
    rig_http: reqwest::Client,
    app_http: reqwest::Client,
    memory: Arc<crate::storage::Memory>,
) -> Llm {
    // DeepSeek-диалект нужен не ради температуры, а ради reasoning_content:
    // Rig возвращает его в историю только когда диалект/модель его знают,
    // а DeepSeek без него в истории с тулами отвечает ошибкой.
    let dialect = if config.openai_model.to_lowercase().contains("deepseek") {
        &DEEPSEEK_DIALECT
    } else {
        &OPENAI_DIALECT
    };
    let mut provider = OpenAIConfig::with_key(dialect, config.openai_api_key.as_str());
    provider.base_url = config.openai_base_url.trim_end_matches('/').to_string();
    let client = provider.connect(rig_reqwest::ReqwestClient::from(rig_http));
    // Именнно chat(wire), а не completion(): у официального OpenAI completion —
    // это Responses API, а нам (и шлюзам) нужен Chat Completions с max_tokens.
    let model = client.chat(config.openai_model.as_str());
    Llm { model, config, http: app_http, memory }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

impl Llm {
    async fn call_with_retries(
        &self,
        request: CompletionRequest,
    ) -> Result<rig_core::completion::CompletionResponse, BoxError> {
        let mut attempt = 0;
        loop {
            match self.model.call(request.clone()).await {
                Ok(response) => return Ok(response),
                Err(e) => {
                    attempt += 1;
                    if attempt > 2 {
                        return Err(e.to_string().into());
                    }
                    tracing::warn!("LLM request failed (attempt {attempt}/3): {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(300 * attempt)).await;
                }
            }
        }
    }

    pub async fn ask(
        &self,
        dialogs: &DialogStore,
        chat_id: i64,
        text: &str,
        user_info: Option<UserInfo>,
        images: Vec<Img>,
        guest: bool,
    ) -> Result<String, BoxError> {
        let config = &self.config;
        let state = dialogs.snapshot(chat_id, guest);

        let full_text = truncate_chars(text, config.answer_max_char);
        let full_text = match &user_info {
            Some(user) => format!("{}\n\n{full_text}", author_line(user)),
            None => full_text,
        };

        tracing::debug!(
            ">>> LLM: чат {chat_id}, персона {}, в истории {} сообщений: {}",
            state.persona,
            state.history.len(),
            elide(&full_text, 25, 25)
        );

        // Промпт на первый запрос: текст + картинки.
        let mut prompt_content = vec![UserContent::text(full_text.clone())];
        for image in &images {
            let b64 = base64::engine::general_purpose::STANDARD.encode(&image.data);
            prompt_content.push(UserContent::Image(Image {
                data: rig_core::message::DocumentSourceKind::Base64(b64),
                media_type: rig_media_type(&image.mime, &image.data),
                detail: Some(ImageDetail::Auto),
                native: None,
            }));
        }
        let prompt = Message::User { content: prompt_content };

        // Что остаётся в истории после хода: вопрос (картинки → пометка) и
        // финальный ответ с reasoning_content, если провайдер его дал.
        let mut compact_parts = vec![full_text.clone()];
        for _ in &images {
            compact_parts.push(IMAGE_PLACEHOLDER.to_string());
        }
        let compact_user = Message::user(compact_parts.join("\n"));

        let deps = Arc::new(Deps {
            memory: self.memory.clone(),
            dialog_texts: turn_texts(&state.history),
            snippet_context_chars: config.snippet_context_chars,
            search_max_results: config.search_max_results,
        });
        let tools = Tools::new(deps, self.http.clone());
        let definitions = tools.definitions();
        let preamble = system_prompt(&state.persona);

        let mut transcript: Vec<Message> = state.history.clone();
        transcript.push(prompt);

        let total_rounds = config.tool_max_iterations + 1;
        for round in 0..total_rounds {
            let last = round + 1 == total_rounds;
            let (prompt_msg, history) = if last {
                (Message::system(WRAP_UP_PROMPT.to_string()), transcript.clone())
            } else {
                let prompt = transcript.last().cloned().unwrap_or_else(|| Message::user(""));
                let history = transcript[..transcript.len().saturating_sub(1)].to_vec();
                (prompt, history)
            };

            let mut request = CompletionRequest::new(prompt_msg)
                .preamble(preamble.clone())
                .messages(history)
                .tools(definitions.clone())
                .temperature(config.openai_temperature)
                .max_tokens(config.openai_max_tokens);
            if last {
                request = request.tool_choice(ToolChoice::None);
            }
            if let Some(effort) = &config.openai_reasoning_effort {
                request = request.additional_params(serde_json::json!({ "reasoning_effort": effort }));
            }

            let response = self.call_with_retries(request).await?;
            let texts: Vec<String> = response
                .choice
                .iter()
                .filter_map(|part| match part {
                    AssistantContent::Text(text) => Some(text.text.clone()),
                    _ => None,
                })
                .collect();
            let tool_calls: Vec<_> = response
                .choice
                .iter()
                .filter_map(|part| match part {
                    AssistantContent::ToolCall(call) => Some(call.clone()),
                    _ => None,
                })
                .collect();

            if tool_calls.is_empty() || last {
                if texts.is_empty() {
                    // Reasoning съел все токены или провайдер вернул пусто:
                    // в Python это исключение pydantic-ai, ход не пишется.
                    return Err("модель не вернула текст ответа".into());
                }
                let answer = texts.join("");
                tracing::info!("<<< LLM answer: {}", elide(&answer, 25, 25));

                // Compact-ход берём из response.message(): там origin провайдера.
                // AssistantMessage::new(...) без origin Rig считает reasoning
                // «чужим» и при сериализации следующего хода сливает его в content.
                let compact_assistant = match response.message() {
                    Some(Message::Assistant(mut m)) => {
                        m.content.retain(|part| {
                            matches!(part, AssistantContent::Text(_) | AssistantContent::Reasoning(_))
                        });
                        m
                    }
                    _ => AssistantMessage::new(
                        response
                            .choice
                            .iter()
                            .filter(|part| {
                                matches!(part, AssistantContent::Text(_) | AssistantContent::Reasoning(_))
                            })
                            .cloned()
                            .collect(),
                    ),
                };
                dialogs.add_turn(
                    chat_id,
                    guest,
                    vec![
                        compact_user,
                        Message::Assistant(compact_assistant),
                    ],
                );

                let answer = truncate_chars(&answer, config.answer_max_char);
                return Ok(if state.zv { zv(&answer) } else { answer });
            }

            // Ход с тулами: промежуточные вызовы в постоянную историю не пишем.
            let assistant_msg = response
                .message()
                .unwrap_or_else(|| Message::Assistant(AssistantMessage::new(response.choice.clone())));
            transcript.push(assistant_msg);

            for call in &tool_calls {
                let name = call.function.name.to_string();
                let args_json = serde_json::Value::Object(call.function.arguments.clone()).to_string();
                tracing::info!(">>> {name}({})", elide(&args_json, 25, 25));
                let result = match tools
                    .execute(
                        &name,
                        &call.function.arguments,
                        call.function.invalid_arguments.as_deref(),
                    )
                    .await
                {
                    Ok(text) => text,
                    Err(e) => {
                        tracing::error!("Ошибка при выполнении тула {name}: {e}");
                        format!("Ошибка тула: {e}")
                    }
                };
                tracing::info!("<<< {name} = {}", elide(&result, 25, 25));
                let result = truncate(&result, config.tool_result_max_char);
                transcript.push(Message::tool_result(
                    call.id.clone(),
                    call.function.name.clone(),
                    result,
                ));
            }
        }

        Err("превышен лимит итераций тул-коллинга".into())
    }
}
