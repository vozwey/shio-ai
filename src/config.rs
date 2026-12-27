//! Все настройки — в одном TOML-файле (образец: config.example.toml).
//! Переменные окружения не читаются.

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContextScope {
    #[default]
    Chat,
    Global,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub telegram_bot_token: String,

    pub llm_api_key: String,
    pub llm_base_url: String,
    pub llm_model: String,
    pub llm_temperature: f64,
    pub llm_max_tokens: u64,
    pub llm_reasoning_effort: Option<String>,
    /// Пустая строка в config.toml — без переопределения User-Agent.
    pub llm_user_agent: Option<String>,

    /// Локальный файл базы памяти.
    pub turso_db_path: String,
    /// Turso Cloud: если задан URL (и токен) — синхронизация с облаком,
    /// локальный файл остаётся рабочей копией.
    pub turso_database_url: Option<String>,
    pub turso_auth_token: Option<String>,

    pub log_level: String,

    pub context_size: usize,
    pub context_scope: ContextScope,
    pub snippet_context_chars: usize,
    pub search_max_results: usize,

    pub answer_max_char: usize,
    pub tool_result_max_char: usize,
    pub tool_max_iterations: usize,
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

// Секции файла. deny_unknown_fields: опечатка в имени настройки — ошибка, а не тихий дефолт.

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    telegram: Telegram,
    llm: Llm,
    #[serde(default)]
    memory: Memory,
    #[serde(default)]
    bot: Bot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Telegram {
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Llm {
    api_key: String,
    base_url: String,
    model: String,
    temperature: Option<f64>,
    max_tokens: Option<u64>,
    reasoning_effort: Option<String>,
    user_agent: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Memory {
    path: Option<String>,
    turso_url: Option<String>,
    turso_token: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Bot {
    log_level: Option<String>,
    context_size: Option<usize>,
    context_scope: ContextScope,
    snippet_context_chars: Option<usize>,
    search_max_results: Option<usize>,
    answer_max_chars: Option<usize>,
    tool_result_max_chars: Option<usize>,
    tool_max_iterations: Option<usize>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

fn at_least_one(name: &str, value: u64) -> Result<u64, BoxError> {
    if value == 0 {
        return Err(format!("{name}: должно быть не меньше 1").into());
    }
    Ok(value)
}

fn count(name: &str, value: Option<usize>, default: usize) -> Result<usize, BoxError> {
    let value = value.unwrap_or(default);
    if value == 0 {
        return Err(format!("{name}: должно быть не меньше 1").into());
    }
    Ok(value)
}

impl Config {
    pub fn from_toml(text: &str) -> Result<Config, BoxError> {
        let File { telegram, llm, memory, bot } = toml::from_str(text)?;

        for (name, value) in [
            ("telegram.token", &telegram.token),
            ("llm.api_key", &llm.api_key),
            ("llm.base_url", &llm.base_url),
            ("llm.model", &llm.model),
        ] {
            if value.is_empty() {
                return Err(format!("{name}: не заполнено").into());
            }
        }
        let temperature = llm.temperature.unwrap_or(0.7);
        if !(0.0..=2.0).contains(&temperature) {
            return Err("llm.temperature: ожидается от 0 до 2".into());
        }

        Ok(Config {
            telegram_bot_token: telegram.token,
            llm_api_key: llm.api_key,
            llm_base_url: llm.base_url,
            llm_model: llm.model,
            llm_temperature: temperature,
            llm_max_tokens: at_least_one("llm.max_tokens", llm.max_tokens.unwrap_or(1500))?,
            llm_reasoning_effort: non_empty(llm.reasoning_effort),
            llm_user_agent: match llm.user_agent {
                None => Some("claude-cli/2.0.0 (external, cli)".into()),
                some => non_empty(some),
            },
            turso_db_path: non_empty(memory.path).unwrap_or_else(|| "memory.db".into()),
            turso_database_url: non_empty(memory.turso_url),
            turso_auth_token: non_empty(memory.turso_token),
            log_level: bot.log_level.unwrap_or_else(|| "info".into()),
            context_size: count("bot.context_size", bot.context_size, 20)?,
            context_scope: bot.context_scope,
            snippet_context_chars: count("bot.snippet_context_chars", bot.snippet_context_chars, 25)?,
            search_max_results: count("bot.search_max_results", bot.search_max_results, 20)?,
            answer_max_char: count("bot.answer_max_chars", bot.answer_max_chars, 4000)?,
            tool_result_max_char: count("bot.tool_result_max_chars", bot.tool_result_max_chars, 2000)?,
            tool_max_iterations: count("bot.tool_max_iterations", bot.tool_max_iterations, 5)?,
        })
    }

    pub fn load(path: &Path) -> Result<Config, BoxError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("не открыть конфиг {}: {e}", path.display()))?;
        Config::from_toml(&text).map_err(|e| format!("{}: {e}", path.display()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: &str = "[telegram]\ntoken = 't'\n[llm]\napi_key = 'k'\nbase_url = 'u'\nmodel = 'm'\n";

    #[test]
    fn minimal_config_gets_defaults() {
        let c = Config::from_toml(MIN).unwrap();
        assert_eq!(c.llm_max_tokens, 1500);
        assert_eq!(c.turso_db_path, "memory.db");
        assert_eq!(c.context_scope, ContextScope::Chat);
        assert_eq!(c.tool_max_iterations, 5);
    }

    #[test]
    fn example_file_parses() {
        let text = include_str!("../config.example.toml")
            .replace("token = \"\"", "token = \"t\"")
            .replace("api_key = \"\"", "api_key = \"k\"");
        Config::from_toml(&text).unwrap();
    }

    #[test]
    fn bad_values_and_typos_are_rejected() {
        assert!(Config::from_toml("").is_err());
        assert!(Config::from_toml(&format!("{MIN}temperature = 3.0\n")).is_err());
        assert!(Config::from_toml(&format!("{MIN}max_token = 5\n")).is_err());
        assert!(Config::from_toml(&format!("{MIN}[bot]\ncontext_size = 0\n")).is_err());
        assert!(Config::from_toml(&format!("{MIN}[bot]\ncontext_scope = 'x'\n")).is_err());
    }
}
