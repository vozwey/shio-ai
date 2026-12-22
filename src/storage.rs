//! Хранилища: диалоги в RAM (как в Python) и постоянная память на Turso.
//!
//! Схема Turso-базы совпадает с прежней SQLite-схемой один в один —
//! существующий файл памяти (memory.db / porno.db) открывается как есть.

use std::collections::{HashMap, VecDeque};
use std::sync::RwLock;

use rig_core::message::{AssistantContent, Message, UserContent};
use turso::{Builder, Connection, Database, Value};

use crate::config::{Config, ContextScope};

// ---------- Диалоги (RAM) ----------

#[derive(Debug)]
pub struct ChatState {
    turns: VecDeque<Vec<Message>>,
    max_turns: usize,
    pub persona: String,
    pub zv: bool,
}

impl ChatState {
    fn new(max_turns: usize) -> Self {
        Self {
            turns: VecDeque::new(),
            max_turns,
            persona: "default".to_string(),
            zv: true,
        }
    }

    pub fn add_turn(&mut self, turn: Vec<Message>) {
        self.turns.push_back(turn);
        while self.turns.len() > self.max_turns {
            self.turns.pop_front();
        }
    }

    pub fn history(&self) -> Vec<Message> {
        self.turns.iter().flatten().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.turns.clear();
        self.persona = "default".to_string();
    }
}

#[derive(Debug, Clone)]
pub struct ChatSnapshot {
    pub history: Vec<Message>,
    pub persona: String,
    pub zv: bool,
}

/// Пары (роль, текст) по всей истории — для тулa search_memory.
pub fn turn_texts(history: &[Message]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for message in history {
        match message {
            Message::User { content } => {
                for part in content {
                    if let UserContent::Text(text) = part {
                        out.push(("user".to_string(), text.text.clone()));
                    }
                }
            }
            Message::Assistant(reply) => {
                for part in &reply.content {
                    if let AssistantContent::Text(text) = part {
                        out.push(("assistant".to_string(), text.text.clone()));
                    }
                }
            }
            Message::System { .. } => {}
        }
    }
    out
}

/// Состояния разговоров в RAM.
///
/// scope=chat — у каждого чата своя история, общая для всех участников;
/// scope=global — одна история на все чаты.
///
/// Гостевые вызовы держатся отдельно: chat_id гостевого сообщения может
/// совпасть с id другого чата бота, и тогда чужая переписка попала бы в ответ.
pub struct DialogStore {
    max_turns: usize,
    scope: ContextScope,
    chats: RwLock<HashMap<(bool, i64), ChatState>>,
}

impl DialogStore {
    pub fn new(context_size: usize, scope: ContextScope) -> Self {
        Self {
            // context_size задан в сообщениях, один ход — это два сообщения
            max_turns: (context_size / 2).max(1),
            scope,
            chats: RwLock::new(HashMap::new()),
        }
    }

    fn key(&self, chat_id: i64, guest: bool) -> (bool, i64) {
        match self.scope {
            ContextScope::Global => (false, 0),
            ContextScope::Chat => (guest, chat_id),
        }
    }

    fn with_state<R>(&self, chat_id: i64, guest: bool, f: impl FnOnce(&mut ChatState) -> R) -> R {
        let key = self.key(chat_id, guest);
        let max_turns = self.max_turns;
        let mut chats = self.chats.write().unwrap();
        let state = chats.entry(key).or_insert_with(|| ChatState::new(max_turns));
        f(state)
    }

    pub fn snapshot(&self, chat_id: i64, guest: bool) -> ChatSnapshot {
        self.with_state(chat_id, guest, |state| ChatSnapshot {
            history: state.history(),
            persona: state.persona.clone(),
            zv: state.zv,
        })
    }

    pub fn add_turn(&self, chat_id: i64, guest: bool, turn: Vec<Message>) {
        self.with_state(chat_id, guest, |state| state.add_turn(turn));
    }

    pub fn clear(&self, chat_id: i64, guest: bool) {
        self.with_state(chat_id, guest, |state| state.clear());
    }

    pub fn persona(&self, chat_id: i64, guest: bool) -> String {
        self.with_state(chat_id, guest, |state| state.persona.clone())
    }

    pub fn set_persona(&self, chat_id: i64, guest: bool, persona: &str) {
        self.with_state(chat_id, guest, |state| state.persona = persona.to_string());
    }

    pub fn set_zv(&self, chat_id: i64, guest: bool, zv: bool) {
        self.with_state(chat_id, guest, |state| state.zv = zv);
    }
}

// ---------- Постоянная память (Turso) ----------

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryPair {
    pub id: i64,
    pub name: String,
    pub value: String,
    pub tags: Vec<String>,
    pub user_id: Option<i64>,
}

enum DbKeepAlive {
    Local(Database),
    Remote(turso::sync::Database),
}

/// Единое хранилище пар «название — значение» с тегами и опциональной
/// привязкой к uid владельца. Загружается из Turso при старте, дальше
/// живёт в RAM; записи синхронно пишутся в базу.
pub struct Memory {
    conn: Connection,
    _db: DbKeepAlive,
    pairs: RwLock<Vec<MemoryPair>>,
    // Сериализует запись в БД + обновление RAM, чтобы порядок и rowid
    // не расходились при параллельных тулах.
    write_lock: tokio::sync::Mutex<()>,
}

const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS memory (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, value TEXT NOT NULL, tags TEXT NOT NULL DEFAULT '[]', user_id INTEGER)",
    "CREATE INDEX IF NOT EXISTS idx_memory_tags ON memory (tags)",
    "CREATE INDEX IF NOT EXISTS idx_memory_user_id ON memory (user_id)",
];

fn value_text(value: &Value) -> String {
    match value {
        Value::Text(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Real(r) => r.to_string(),
        Value::Blob(b) => String::from_utf8_lossy(b).into_owned(),
        Value::Null => String::new(),
    }
}

impl Memory {
    pub async fn open(config: &Config) -> Result<Memory, turso::Error> {
        match &config.turso_database_url {
            Some(url) => Self::open_remote(&config.turso_db_path, url, config.turso_auth_token.as_deref()).await,
            None => Self::open_local(&config.turso_db_path).await,
        }
    }

    pub async fn open_local(path: &str) -> Result<Memory, turso::Error> {
        let db = Builder::new_local(path).build().await?;
        let conn = db.connect()?;
        Self::init(conn, DbKeepAlive::Local(db)).await
    }

    /// Turso Cloud: локальный файл — синхронизируемая копия, после каждой
    /// записи делаем push (best effort: локально факт уже сохранён).
    async fn open_remote(path: &str, url: &str, token: Option<&str>) -> Result<Memory, turso::Error> {
        let mut builder = turso::sync::Builder::new_remote(path).with_remote_url(url);
        if let Some(token) = token {
            builder = builder.with_auth_token(token);
        }
        let db = builder.build().await?;
        let conn = db.connect().await?;
        Self::init(conn, DbKeepAlive::Remote(db)).await
    }

    async fn init(conn: Connection, db: DbKeepAlive) -> Result<Memory, turso::Error> {
        for statement in SCHEMA {
            conn.execute(statement, ()).await?;
        }
        let mut pairs = Vec::new();
        let mut rows = conn
            .query("SELECT id, name, value, tags, user_id FROM memory ORDER BY id ASC", ())
            .await?;
        while let Some(row) = rows.next().await? {
            let id = match row.get_value(0)? {
                Value::Integer(i) => i,
                _ => continue,
            };
            let tags: Vec<String> =
                serde_json::from_str(&value_text(&row.get_value(3)?)).unwrap_or_default();
            let user_id = match row.get_value(4)? {
                Value::Integer(i) => Some(i),
                _ => None,
            };
            pairs.push(MemoryPair {
                id,
                name: value_text(&row.get_value(1)?),
                value: value_text(&row.get_value(2)?),
                tags,
                user_id,
            });
        }
        Ok(Memory {
            conn,
            _db: db,
            pairs: RwLock::new(pairs),
            write_lock: tokio::sync::Mutex::new(()),
        })
    }

    async fn push_remote(&self) {
        if let DbKeepAlive::Remote(db) = &self._db {
            if let Err(e) = db.push().await {
                tracing::warn!("Turso Cloud push: {e}");
            }
        }
    }

    pub async fn add(
        &self,
        name: &str,
        value: &str,
        tags: Vec<String>,
        user_id: Option<i64>,
    ) -> Result<(), turso::Error> {
        let _guard = self.write_lock.lock().await;
        let tags_json = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
        let user_param = match user_id {
            Some(id) => Value::Integer(id),
            None => Value::Null,
        };
        self.conn
            .execute(
                "INSERT INTO memory (name, value, tags, user_id) VALUES (?1, ?2, ?3, ?4)",
                turso::params![name, value, tags_json.as_str(), user_param],
            )
            .await?;
        // id берём у базы: вычисленный «последний + 1» расходится с
        // AUTOINCREMENT после удаления последней записи
        let row_id = self.conn.last_insert_rowid();
        self.pairs.write().unwrap().push(MemoryPair {
            id: row_id,
            name: name.to_string(),
            value: value.to_string(),
            tags,
            user_id,
        });
        drop(_guard);
        self.push_remote().await;
        Ok(())
    }

    pub fn get_all(&self, limit: usize) -> Vec<(String, String)> {
        self.pairs
            .read()
            .unwrap()
            .iter()
            .take(limit)
            .map(|p| (p.name.clone(), p.value.clone()))
            .collect()
    }

    pub fn get_all_full(&self, limit: usize) -> Vec<MemoryPair> {
        self.pairs.read().unwrap().iter().take(limit).cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.pairs.read().unwrap().len()
    }

    pub fn get_all_tags(&self) -> Vec<String> {
        let pairs = self.pairs.read().unwrap();
        let mut tags = Vec::new();
        for pair in pairs.iter() {
            for tag in &pair.tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
        }
        tags
    }

    pub fn get_by_tag(&self, tag: &str, limit: usize) -> Vec<MemoryPair> {
        let q = tag.to_lowercase();
        self.pairs
            .read()
            .unwrap()
            .iter()
            .filter(|p| p.tags.iter().any(|t| t.to_lowercase().contains(&q)))
            .take(limit)
            .cloned()
            .collect()
    }

    pub fn search(&self, query: &str, tag: Option<&str>, limit: usize) -> Vec<MemoryPair> {
        let q = query.to_lowercase();
        let pairs = self.pairs.read().unwrap();
        let filtered: Vec<&MemoryPair> = match tag {
            Some(tag) => {
                let t = tag.to_lowercase();
                pairs
                    .iter()
                    .filter(|p| p.tags.iter().any(|x| x.to_lowercase().contains(&t)))
                    .collect()
            }
            None => pairs.iter().collect(),
        };
        filtered
            .into_iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_lowercase().contains(&q)
                    || p.value.to_lowercase().contains(&q)
                    || p.tags.iter().any(|x| x.to_lowercase().contains(&q))
            })
            .take(limit)
            .cloned()
            .collect()
    }

    pub async fn delete(&self, name: &str) -> Result<bool, turso::Error> {
        let _guard = self.write_lock.lock().await;
        let pair = self
            .pairs
            .read()
            .unwrap()
            .iter()
            .find(|p| p.name == name)
            .cloned();
        let Some(pair) = pair else {
            return Ok(false);
        };
        self.conn
            .execute("DELETE FROM memory WHERE id = ?1", turso::params![pair.id])
            .await?;
        self.pairs.write().unwrap().retain(|p| p.id != pair.id);
        drop(_guard);
        self.push_remote().await;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ids_match_database_after_delete() {
        // Порт test_storage.py::test_ids_match_database_after_delete
        let path = std::env::temp_dir().join(format!("shio-test-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let path = path.to_string_lossy().into_owned();

        let memory = Memory::open_local(&path).await.unwrap();
        memory.add("a", "1", vec![], None).await.unwrap();
        memory.add("b", "2", vec![], None).await.unwrap();
        assert!(memory.delete("b").await.unwrap());
        memory.add("c", "3", vec![], None).await.unwrap();
        assert!(memory.delete("c").await.unwrap());

        let reopened = Memory::open_local(&path).await.unwrap();
        assert_eq!(reopened.get_all(100), vec![("a".to_string(), "1".to_string())]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn dialog_store_trims_turns_but_keeps_persona() {
        let store = DialogStore::new(20, ContextScope::Chat);
        store.set_persona(1, false, "pidr");
        for i in 0..15 {
            store.add_turn(
                1,
                false,
                vec![Message::user(format!("сообщение {i}")), Message::assistant("ок")],
            );
        }
        let snap = store.snapshot(1, false);
        assert_eq!(snap.persona, "pidr");
        // CONTEXT_SIZE=20 сообщений = 10 ходов
        assert_eq!(snap.history.len(), 20);
        let texts = turn_texts(&snap.history);
        assert_eq!(texts[0].1, "сообщение 5");
    }

    #[test]
    fn guest_dialog_is_separate_from_direct_chat() {
        let store = DialogStore::new(20, ContextScope::Chat);
        store.add_turn(5, false, vec![Message::user("личное")]);
        assert!(store.snapshot(5, true).history.is_empty());
        assert_eq!(store.snapshot(5, false).history.len(), 1);
    }

    #[test]
    fn global_scope_shares_one_history() {
        let store = DialogStore::new(20, ContextScope::Global);
        store.add_turn(1, false, vec![Message::user("из первого чата")]);
        store.add_turn(2, false, vec![Message::user("из второго")]);
        assert_eq!(store.snapshot(2, false).history.len(), 2);
    }

    #[test]
    fn clear_resets_turns_and_persona_but_keeps_zv() {
        let store = DialogStore::new(20, ContextScope::Chat);
        store.set_persona(1, false, "pidr");
        store.set_zv(1, false, false);
        store.add_turn(1, false, vec![Message::user("раз")]);
        store.clear(1, false);
        let snap = store.snapshot(1, false);
        assert!(snap.history.is_empty());
        assert_eq!(snap.persona, "default");
        assert!(!snap.zv);
    }
}
