//! Общее для интеграционных тестов: поддельный OpenAI-совместимый сервер
//! (порт tests/fake_llm.py) — тесты видят настоящие HTTP-запросы бота.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use shio_ai::config::Config;
use shio_ai::llm::{Llm, build_llm};
use shio_ai::storage::{DialogStore, Memory};

pub const TEST_UA: &str = "claude-cli/2.0.0 (external, cli)";

pub enum Resp {
    Json(Value),
    Raw(String),
}

pub struct FakeLlm {
    pub requests: Arc<Mutex<Vec<Value>>>,
    pub headers: Arc<Mutex<Vec<Vec<(String, String)>>>>,
    responder: Arc<Mutex<Box<dyn Fn(&Value) -> Resp + Send>>>,
    pub base_url: String,
}

impl FakeLlm {
    pub fn new() -> Self {
        let requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let headers: Arc<Mutex<Vec<Vec<(String, String)>>>> = Arc::new(Mutex::new(Vec::new()));
        let responder: Arc<Mutex<Box<dyn Fn(&Value) -> Resp + Send>>> =
            Arc::new(Mutex::new(Box::new(|_| Resp::Json(completion("ок")))));

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake llm");
        let port = listener.local_addr().unwrap().port();

        let (reqs, hdrs, resp) = (requests.clone(), headers.clone(), responder.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (reqs, hdrs, resp) = (reqs.clone(), hdrs.clone(), resp.clone());
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                    let Some((head, body)) = read_request(&mut stream) else {
                        return;
                    };
                    let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    reqs.lock().unwrap().push(parsed.clone());
                    hdrs.lock().unwrap().push(head);
                    let out = {
                        let responder = resp.lock().unwrap();
                        responder(&parsed)
                    };
                    let (content_type, payload) = match out {
                        Resp::Json(v) => ("application/json", v.to_string()),
                        Resp::Raw(s) => ("text/html", s),
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.flush();
                });
            }
        });

        Self {
            requests,
            headers,
            responder,
            base_url: format!("http://127.0.0.1:{port}/v1"),
        }
    }

    pub fn set_responder<F>(&self, f: F)
    where
        F: Fn(&Value) -> Resp + Send + 'static,
    {
        *self.responder.lock().unwrap() = Box::new(f);
    }

    pub fn reset(&self) {
        self.requests.lock().unwrap().clear();
        self.headers.lock().unwrap().clear();
        self.set_responder(|_| Resp::Json(completion("ок")));
    }

    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    pub fn header(&self, request: usize, name: &str) -> Option<String> {
        self.headers.lock().unwrap().get(request).and_then(|head| {
            head.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
        })
    }
}

fn read_request(stream: &mut std::net::TcpStream) -> Option<(Vec<(String, String)>, Vec<u8>)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut headers = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    if headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("expect") && v.contains("100-continue")) {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
    }
    let get = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let body: Vec<u8> = if get("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        let mut out = Vec::new();
        loop {
            let mut size_line = String::new();
            if reader.read_line(&mut size_line).ok()? == 0 {
                break;
            }
            let size = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or("0"), 16)
                .unwrap_or(0);
            if size == 0 {
                // трейлер до пустой строки
                loop {
                    let mut trailer = String::new();
                    if reader.read_line(&mut trailer).ok().unwrap_or(0) == 0 || trailer.trim().is_empty() {
                        break;
                    }
                }
                break;
            }
            let mut chunk = vec![0u8; size];
            reader.read_exact(&mut chunk).ok()?;
            out.extend_from_slice(&chunk);
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).ok()?;
        }
        out
    } else {
        let len: usize = get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut buf = vec![0u8; len];
        if len > 0 {
            reader.read_exact(&mut buf).ok()?;
        }
        buf
    };
    Some((headers, body))
}

// ---------- фабрика completion-ответов ----------

pub fn completion(content: &str) -> Value {
    completion_full(Some(content), None, None, None)
}

/// calls: (имя, arguments-JSON-строка как отправит модель)
pub fn completion_tools(calls: Vec<(String, String)>) -> Value {
    completion_full(None, Some(calls), None, None)
}

pub fn completion_full(
    content: Option<&str>,
    tools: Option<Vec<(String, String)>>,
    reasoning: Option<&str>,
    finish_reason: Option<&str>,
) -> Value {
    let mut message = json!({ "role": "assistant", "content": content });
    if let Some(reasoning) = reasoning {
        message["reasoning_content"] = json!(reasoning);
    }
    if let Some(calls) = &tools {
        message["tool_calls"] = Value::Array(
            calls
                .iter()
                .enumerate()
                .map(|(i, (name, args))| {
                    json!({
                        "id": format!("call_{i}"),
                        "type": "function",
                        "function": { "name": name, "arguments": args }
                    })
                })
                .collect(),
        );
    }
    json!({
        "id": "cmpl-test",
        "object": "chat.completion",
        "created": 1_700_000_000,
        "model": "fake",
        "choices": [{
            "index": 0,
            "finish_reason": finish_reason.unwrap_or(if tools.is_some() { "tool_calls" } else { "stop" }),
            "message": message
        }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
    })
}

// ---------- разбор запросов ----------

pub fn content_text(message: &Value) -> String {
    match &message["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| {
                if let Some(text) = part["text"].as_str() {
                    // Часть с картинкой тоже может нести text-поле? Нет: картинки — image_url.
                    text.to_string()
                } else if part["type"] == "image_url" {
                    format!("<image_url:{}>", part["image_url"]["url"].as_str().unwrap_or(""))
                } else if part["type"] == "tool_result" {
                    part["content"].to_string()
                } else {
                    String::new()
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

pub fn system_of(body: &Value) -> String {
    content_text(&body["messages"][0])
}

pub fn users_of(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(content_text)
        .collect()
}

pub fn tool_results_of(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(content_text)
        .collect()
}

// ---------- среда теста ----------

static COUNTER: AtomicU32 = AtomicU32::new(0);

pub fn temp_db_path() -> String {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!("shio-test-{}-{n}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path.to_string_lossy().into_owned()
}

pub fn test_config(base_url: &str) -> Arc<Config> {
    let mut vars: HashMap<String, String> = HashMap::new();
    for (k, v) in [
        ("TELEGRAM_BOT_TOKEN", "123456:TEST-token"),
        ("OPENAI_API_KEY", "test-key"),
        ("OPENAI_MODEL", "deepseek-v4-flash"),
        ("OPENAI_TEMPERATURE", "1.0"),
        ("OPENAI_MAX_TOKENS", "1500"),
        ("OPENAI_USER_AGENT", TEST_UA),
        ("OPENAI_REASONING_EFFORT", ""),
        ("CONTEXT_SIZE", "20"),
        ("CONTEXT_SCOPE", "chat"),
        ("ANSWER_MAX_CHAR", "4000"),
        ("TOOL_MAX_ITERATIONS", "5"),
        ("TOOL_RESULT_MAX_CHAR", "2000"),
        ("SNIPPET_CONTEXT_CHARS", "25"),
        ("SEARCH_MAX_RESULTS", "20"),
    ] {
        vars.insert(k.to_string(), v.to_string());
    }
    vars.insert("OPENAI_BASE_URL".to_string(), base_url.to_string());
    vars.insert("MEMORY_DB_PATH".to_string(), temp_db_path());
    Arc::new(Config::from_vars(&vars).expect("test config"))
}

pub async fn make_env(server: &FakeLlm) -> (Arc<Llm>, Arc<DialogStore>, Arc<Memory>) {
    shio_ai::install_crypto_provider();
    let config = test_config(&server.base_url);
    let memory = Arc::new(Memory::open(&config).await.expect("memory"));
    let dialogs = Arc::new(DialogStore::new(config.context_size, config.context_scope.clone()));
    let rig_http = shio_ai::build_http_client(Some(TEST_UA), None);
    let app_http = shio_ai::build_http_client(None, Some(std::time::Duration::from_secs(30)));
    let llm = Arc::new(build_llm(config, rig_http, app_http, memory.clone()));
    (llm, dialogs, memory)
}

pub fn user_info(id: u64, first_name: &str, username: Option<&str>) -> shio_ai::llm::UserInfo {
    shio_ai::llm::UserInfo {
        id,
        first_name: first_name.to_string(),
        last_name: None,
        username: username.map(str::to_string),
    }
}
