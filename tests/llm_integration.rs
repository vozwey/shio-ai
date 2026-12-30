//! Порт tests/test_bot.py на Rust: настоящие HTTP-запросы Rig к фейковому
//! OpenAI-серверу, настоящие тулы и Turso-память. Telegram тут нет —
//! маршрутизация и сборка текста покрыты юнит-тестами в src/bot.rs.

mod common;

use common::*;
use serde_json::{Value, json};
use shio_ai::llm::{Img, WRAP_UP_PROMPT, system_prompt};
use shio_ai::text::{char_count, zv};

fn calls_then(server: &FakeLlm, final_text: &str, calls: Vec<(String, String)>, reasoning: Option<&str>) {
    let final_text = final_text.to_string();
    let reasoning = reasoning.map(str::to_string);
    server.set_responder(move |body| {
        if tool_results_of(body).is_empty() {
            Resp::Json(completion_full(None, Some(calls.clone()), reasoning.as_deref(), None))
        } else {
            Resp::Json(completion_full(Some(&final_text), None, reasoning.as_deref(), None))
        }
    });
}

#[tokio::test]
async fn request_and_reply() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|_| Resp::Json(completion("Слава всем")));

    let answer = llm
        .ask(&dialogs, 1, "Привет", Some(user_info(1, "Вася", Some("vasya"))), vec![], false)
        .await
        .unwrap();

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let body = &requests[0];
    assert_eq!(server.header(0, "User-Agent").as_deref(), Some(TEST_UA));
    assert_eq!(server.header(0, "Authorization").as_deref(), Some("Bearer test-key"));
    assert_eq!(body["model"], "deepseek-v4-flash");
    assert_eq!(body["max_tokens"], 1500);
    assert!(body.get("max_completion_tokens").is_none(), "max_tokens, а не max_completion_tokens");
    assert_eq!(body["temperature"].as_f64(), Some(1.0));
    assert!(body.get("reasoning_effort").is_none());
    assert!(body.get("stream_options").is_none());

    let mut tool_names: Vec<String> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect();
    tool_names.sort();
    let mut expected = vec![
        "bash", "search_web", "fetch_url", "add_memory", "search_memory", "list_memory_tags",
        "get_memory_by_tag", "list_memory", "delete_memory",
    ];
    expected.sort();
    assert_eq!(tool_names, expected);

    assert_eq!(system_of(body), system_prompt("default"));
    assert_eq!(users_of(body), vec!["[Автор: Вася (@vasya), uid=1]\n\nПривет"]);
    assert_eq!(answer, zv("Слава всем"));
    // В истории остаётся оригинал, а не версия с заменой букв
    let texts = shio_ai::storage::turn_texts(&dialogs.snapshot(1, false).history);
    assert!(texts.contains(&("assistant".to_string(), "Слава всем".to_string())));
}

#[tokio::test]
async fn tool_descriptions_reach_the_model() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;

    llm.ask(&dialogs, 1, "Привет", None, vec![], false).await.unwrap();

    let body = &server.requests()[0];
    let tools: std::collections::HashMap<String, Value> = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["function"]["name"].as_str().unwrap().to_string(), t["function"].clone()))
        .collect();

    assert!(tools["search_web"]["description"].as_str().unwrap().starts_with("Поиск ссылок в интернете"));
    let add = &tools["add_memory"]["parameters"];
    assert!(add["properties"]["owner_uid"]["description"]
        .as_str()
        .unwrap()
        .starts_with("uid владельца"));
    let mut required: Vec<&str> = add["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    required.sort();
    assert_eq!(required, ["name", "value"]);
    assert!(tools["search_memory"]["parameters"]["properties"].get("ctx").is_none());
}

#[tokio::test]
async fn tool_round() {
    let server = FakeLlm::new();
    let (llm, dialogs, memory) = make_env(&server).await;
    let args = json!({ "name": "кот", "value": "Барсик", "tags": ["питомцы"], "owner_uid": 1 }).to_string();
    calls_then(
        &server,
        "Запомнил",
        vec![("add_memory".into(), args)],
        Some("думаю"),
    );

    let answer = llm.ask(&dialogs, 1, "запомни: кота зовут Барсик", None, vec![], false).await.unwrap();
    assert_eq!(answer, zv("Запомнил"));
    assert_eq!(memory.get_all(100), vec![("кот".to_string(), "Барсик".to_string())]);

    let second = &server.requests()[1];
    assert_eq!(tool_results_of(second), vec!["Сохранено: кот = Барсик"]);
    let assistant = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "assistant")
        .unwrap();
    assert_eq!(assistant["reasoning_content"], "думаю");

    // Следующий ход: в истории только вопрос и ответ (с reasoning_content)
    server.reset();
    server.set_responder(|_| Resp::Json(completion("ок")));
    llm.ask(&dialogs, 1, "спасибо", None, vec![], false).await.unwrap();
    let history = &server.requests()[0]["messages"];
    let roles: Vec<&str> = history.as_array().unwrap().iter().map(|m| m["role"].as_str().unwrap()).collect();
    // system, user, assistant, user(текущий)
    assert_eq!(roles, ["system", "user", "assistant", "user"]);
    let stored_assistant = &history.as_array().unwrap()[2];
    assert_eq!(content_text(stored_assistant), "Запомнил");
    assert_eq!(stored_assistant["reasoning_content"], "думаю");
}

#[tokio::test]
async fn all_tool_rounds_are_visible_within_one_answer() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|body| {
        let done = tool_results_of(body).len();
        if done < 2 {
            let args = json!({ "tag": format!("тег{done}") }).to_string();
            Resp::Json(completion_tools(vec![("get_memory_by_tag".into(), args)]))
        } else {
            Resp::Json(completion("готово"))
        }
    });

    llm.ask(&dialogs, 1, "проверь", None, vec![], false).await.unwrap();
    assert_eq!(
        tool_results_of(server.requests().last().unwrap()),
        vec!["Фактов с тегом 'тег0' нет.", "Фактов с тегом 'тег1' нет."]
    );
}

#[tokio::test]
async fn search_memory_sees_chat_history_and_facts() {
    let server = FakeLlm::new();
    let (llm, dialogs, memory) = make_env(&server).await;
    memory.add("еда", "Петя любит пиццу", vec!["Петя".into()], None).await.unwrap();
    llm.ask(&dialogs, 1, "вчера ели пиццу", None, vec![], false).await.unwrap();

    let args = json!({ "query": "пиццу" }).to_string();
    calls_then(&server, "нашёл", vec![("search_memory".into(), args)], None);
    llm.ask(&dialogs, 1, "что было?", None, vec![], false).await.unwrap();

    let result = &tool_results_of(server.requests().last().unwrap())[0];
    assert!(result.contains("[чат:user]"), "{result}");
    assert!(result.contains("[Петя] еда = Петя любит пиццу"), "{result}");
}

#[tokio::test]
async fn tool_error_goes_to_model_and_result_is_truncated() {
    let server = FakeLlm::new();
    let (llm, dialogs, memory) = make_env(&server).await;

    // Битые аргументы: нет поля value — модель видит «Ошибка тула: ...» и чинится
    let bad_args = json!({ "name": "a" }).to_string();
    calls_then(&server, "не вышло", vec![("add_memory".into(), bad_args)], None);
    let answer = llm.ask(&dialogs, 1, "запомни", None, vec![], false).await.unwrap();
    let result = tool_results_of(server.requests().last().unwrap())[0].clone();
    assert!(result.starts_with("Ошибка тула:"), "{result}");
    assert_eq!(answer, zv("не вышло"));

    // Длинный результат тула обрезается ToolGuard-обёрткой
    memory.add("длинный", &"x".repeat(5000), vec![], None).await.unwrap();
    calls_then(
        &server,
        "много",
        vec![("list_memory".into(), "{}".into())],
        None,
    );
    llm.ask(&dialogs, 1, "покажи", None, vec![], false).await.unwrap();
    let result = tool_results_of(server.requests().last().unwrap())[0].clone();
    assert_eq!(char_count(&result), 2000 + char_count("...[обрезано]"));
    assert!(result.ends_with("...[обрезано]"));
}

#[tokio::test]
async fn bad_tool_arguments_are_returned_to_model() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|body| {
        if tool_results_of(body).is_empty() {
            // arguments — не JSON, как прислал бы кривой шлюз
            Resp::Json(completion_tools(vec![("add_memory".into(), "{не json".into())]))
        } else {
            Resp::Json(completion("исправился"))
        }
    });

    let answer = llm.ask(&dialogs, 1, "запомни", None, vec![], false).await.unwrap();
    assert_eq!(answer, zv("исправился"));
}

#[tokio::test]
async fn iteration_limit_ends_with_answer() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|body| {
        if body["tool_choice"] == "none" {
            Resp::Json(completion("итог"))
        } else {
            Resp::Json(completion_tools(vec![("list_memory_tags".into(), "{}".into())]))
        }
    });

    let answer = llm.ask(&dialogs, 1, "зациклись", None, vec![], false).await.unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 6, "TOOL_MAX_ITERATIONS + 1"); // 5 + 1
    let last = requests.last().unwrap();
    let last_message = last["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(last_message["role"], "system");
    assert_eq!(content_text(last_message), WRAP_UP_PROMPT);
    assert_eq!(answer, zv("итог"));
}

#[tokio::test]
async fn long_answer_is_cut() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|_| Resp::Json(completion(&"а".repeat(9000))));

    let answer = llm.ask(&dialogs, 1, "много", None, vec![], false).await.unwrap();
    assert_eq!(char_count(&answer), 4000);
}

#[tokio::test]
async fn image_is_sent_but_not_stored() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;

    let images = vec![Img { data: b"\xff\xd8\xff\xe0fake-jpeg".to_vec(), mime: "image/jpeg".into() }];
    llm.ask(&dialogs, 1, "что тут?", None, images, false).await.unwrap();

    let first_users = users_of(&server.requests()[0]);
    assert!(first_users[0].contains("что тут?"), "текстовая часть присутствует: {first_users:?}");
    let raw = server.requests()[0].to_string();
    assert!(raw.contains("data:image/jpeg;base64,"), "картинка ушла в API");
    assert!(raw.contains("что тут?"));

    llm.ask(&dialogs, 1, "а ещё?", None, vec![], false).await.unwrap();
    let requests = server.requests();
    let second = requests.last().unwrap();
    let previous = &users_of(second)[0];
    assert!(previous.ends_with("что тут?\n[изображение]"), "{previous}");
    assert!(!second.to_string().contains("base64"), "base64 в историю не попадает");
}

#[tokio::test]
async fn gateway_returning_html_is_reported() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|_| Resp::Raw("<html>not an API</html>".into()));

    let result = llm.ask(&dialogs, 1, "привет", None, vec![], false).await;
    assert!(result.is_err(), "HTML вместо JSON должен быть ошибкой: {result:?}");
}

#[tokio::test]
async fn reasoning_ate_all_tokens() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|_| {
        Resp::Json(completion_full(None, None, Some("долго думаю"), Some("length")))
    });

    let result = llm.ask(&dialogs, 1, "сложный вопрос", None, vec![], false).await;
    assert!(result.is_err());
    assert!(dialogs.snapshot(1, false).history.is_empty(), "ход не должен записаться в историю");
}

#[tokio::test]
async fn skill_survives_history_trimming() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    dialogs.set_persona(1, false, "pidr");
    for i in 0..15 {
        llm.ask(&dialogs, 1, &format!("сообщение {i}"), None, vec![], false).await.unwrap();
    }

    let last = server.requests().last().unwrap().clone();
    assert_eq!(system_of(&last), system_prompt("pidr"));
    let users = users_of(&last);
    // CONTEXT_SIZE=20 сообщений = 10 прошлых ходов плюс текущий вопрос
    assert_eq!(users.len(), 11);
    assert!(users[0].ends_with("сообщение 4"), "{}", users[0]);
}

#[tokio::test]
async fn context_is_per_chat_and_shared_inside_group() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;

    llm.ask(&dialogs, 1, "мой секрет из лички", Some(user_info(1, "Вася", None)), vec![], false)
        .await
        .unwrap();
    llm.ask(&dialogs, -100, "@ShioBot я первый", Some(user_info(2, "Петя", None)), vec![], false)
        .await
        .unwrap();
    llm.ask(&dialogs, -100, "@ShioBot а что он сказал?", Some(user_info(3, "Оля", None)), vec![], false)
        .await
        .unwrap();

    let users = users_of(server.requests().last().unwrap());
    assert_eq!(
        users,
        vec![
            "[Автор: Петя, uid=2]\n\n@ShioBot я первый",
            "[Автор: Оля, uid=3]\n\n@ShioBot а что он сказал?",
        ]
    );
}

#[tokio::test]
async fn guest_mode_does_not_see_direct_chat() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;

    llm.ask(&dialogs, 5, "личное", Some(user_info(5, "Вася", None)), vec![], false)
        .await
        .unwrap();
    llm.ask(&dialogs, 5, "@ShioBot привет", Some(user_info(5, "Вася", None)), vec![], true)
        .await
        .unwrap();

    assert_eq!(
        users_of(server.requests().last().unwrap()),
        vec!["[Автор: Вася, uid=5]\n\n@ShioBot привет"]
    );
}

#[tokio::test]
async fn zv_toggle_is_per_chat() {
    let server = FakeLlm::new();
    let (llm, dialogs, _memory) = make_env(&server).await;
    server.set_responder(|_| Resp::Json(completion("все свои")));

    let on = llm.ask(&dialogs, 1, "раз", None, vec![], false).await.unwrap();
    dialogs.set_zv(2, false, false);
    let off = llm.ask(&dialogs, 2, "четыре", None, vec![], false).await.unwrap();
    assert_eq!(on, zv("все свои"));
    assert_eq!(off, "все свои");
}

#[tokio::test]
async fn bash_checks_commands_without_user_info() {
    let server = FakeLlm::new();
    let (llm, dialogs, _) = make_env(&server).await;
    calls_then(&server, "готово", vec![
        ("bash".into(), json!({"command": "date -u"}).to_string()),
        ("bash".into(), json!({"command": "date; id"}).to_string()),
    ], None);
    llm.ask(&dialogs, -1, "test", None, vec![], false).await.unwrap();
    let results = tool_results_of(server.requests().last().unwrap());
    assert!(results[0].contains("UTC"), "{results:?}");
    assert!(results[1].contains("пропущена"));
}
