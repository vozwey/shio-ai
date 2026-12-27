//! ShioAI: Telegram-бот с LLM-бэкендом (teloxide + Rig + Turso), полностью
//! статичный бинарь (musl, см. .cargo/config.toml).

pub mod bot;
pub mod config;
pub mod deps;
pub mod llm;
pub mod storage;
pub mod text;
pub mod tools;

use std::sync::Arc;
use std::time::Duration;

use teloxide::prelude::*;

use crate::config::Config;
use crate::storage::{DialogStore, Memory};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Корни: системные + встроенные Mozilla (работает и в scratch без /etc/ssl).
fn root_certs() -> Vec<reqwest::Certificate> {
    let mut certs: Vec<reqwest::Certificate> = Vec::new();
    let native = rustls_native_certs::load_native_certs();
    if !native.errors.is_empty() {
        tracing::warn!("rustls-native-certs: {} ошибок загрузки", native.errors.len());
    }
    for der in &native.certs {
        if let Ok(cert) = reqwest::Certificate::from_der(der.as_ref()) {
            certs.push(cert);
        }
    }
    for der in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
        if let Ok(cert) = reqwest::Certificate::from_der(der) {
            certs.push(cert);
        }
    }
    certs
}

/// Один reqwest-клиент на весь процесс (пул, rustls на ring, корни —
/// системные + встроенные Mozilla, чтобы работало и без /etc/ssl).
pub fn build_http_client(user_agent: Option<&str>, timeout: Option<Duration>) -> reqwest::Client {
    let certs = root_certs();

    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(10));
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    if let Some(ua) = user_agent {
        builder = builder.user_agent(ua);
    }
    if !certs.is_empty() {
        builder = builder.tls_certs_only(certs);
    }
    match builder.build() {
        Ok(client) => client,
        Err(e) => {
            // TLS-конфиг мог не собраться только если нет ни одного корня;
            // повторяем без своего набора — заработает на хостах с /etc/ssl.
            tracing::warn!("reqwest без своих корней: {e}");
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(15))
                .build()
                .expect("reqwest client build")
        }
    }
}

/// Отдельный клиент только для веб-тулов (search_web / fetch_url), которыми
/// управляет модель. Весь его трафик идёт через `proxy` (WEB_PROXY, например
/// Tor/Privoxy), поэтому сайты видят не IP сервера. Редиректы на внутренние
/// адреса не выполняются.
pub fn build_web_client(proxy: Option<&str>) -> reqwest::Client {
    let certs = root_certs();
    let make = |with_certs: bool| {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 5 {
                    attempt.error("слишком много редиректов")
                } else if tools::guard::check_url(attempt.url().as_str()).is_err() {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }));
        if let Some(p) = proxy {
            let proxy = reqwest::Proxy::all(p).expect("WEB_PROXY: некорректный адрес прокси");
            builder = builder.proxy(proxy);
        }
        if with_certs {
            builder = builder.tls_certs_only(certs.clone());
        }
        builder.build()
    };
    match make(!certs.is_empty()) {
        Ok(client) => client,
        Err(e) => {
            tracing::warn!("web-клиент без своих корней: {e}");
            make(false).expect("web client build")
        }
    }
}

/// ring — крипто-провайдер rustls (reqwest собран с rustls-no-provider,
/// без aws-lc-rs: статика на musl собирается простым cc, без cmake).
/// Вызывать до сборки любого reqwest-клиента; второй вызов — no-op.
#[allow(deprecated)] // ring::default_provider помечен deprecated (pq), но нам он и нужен
pub fn install_crypto_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn init_logging(level: &str) {
    let filter = tracing_subscriber::EnvFilter::try_new(level)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).init();
}

pub async fn run() -> Result<(), BoxError> {
    let config = Arc::new(Config::from_env()?);
    init_logging(&config.log_level);

    install_crypto_provider();

    let memory = Arc::new(Memory::open(&config).await?);
    tracing::info!("Загружено пар в общую память: {}", memory.len());

    let dialogs = Arc::new(DialogStore::new(config.context_size, config.context_scope.clone()));

    let llm_http = build_http_client(config.openai_user_agent.as_deref(), None);
    let app_http = build_http_client(None, Some(Duration::from_secs(120)));

    // Веб-тулы модели ходят в интернет только через WEB_PROXY.
    let web_proxy = std::env::var("WEB_PROXY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    match &web_proxy {
        Some(_) => tracing::info!("search_web/fetch_url идут через WEB_PROXY"),
        None => tracing::warn!(
            "WEB_PROXY не задан: search_web/fetch_url выходят в интернет напрямую, \
             сайты увидят IP сервера"
        ),
    }
    let web_http = build_web_client(web_proxy.as_deref());

    // teloxide-core внутри на reqwest 0.12, а rig-reqwest — на 0.13: общий клиент
    // не скомпилируется. Bot собирает свой клиент (фича rustls у teloxide),
    // наш app_http идёт на polling, guest-ответы и скачивание картинок.
    let bot = Bot::new(config.telegram_bot_token.clone());

    if let Err(e) = bot.delete_webhook().drop_pending_updates(true).send().await {
        tracing::warn!("delete_webhook: {e}");
    }
    let offset = bot::initial_offset(&app_http, &config.telegram_bot_token).await;

    let mut me = None;
    for attempt in 1..=10 {
        match bot.get_me().send().await {
            Ok(user) => {
                me = Some(user);
                break;
            }
            Err(e) => {
                tracing::warn!("get_me (attempt {attempt}/10): {e}");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    let me = me.ok_or_else(|| -> BoxError { "get_me: не удалось получить информацию о боте".into() })?;

    let llm = Arc::new(llm::build_llm(config.clone(), llm_http, web_http, memory.clone()));

    let app = bot::AppState {
        config,
        bot,
        http: app_http,
        memory,
        dialogs,
        llm,
        bot_id: me.user.id.0,
        bot_username: me.user.username.clone().unwrap_or_default(),
    };

    bot::dispatch(app, offset).await;
    Ok(())
}
