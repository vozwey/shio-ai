//! Turso-память: совместимость со старой SQLite-базой и roundtrip.

mod common;

use common::temp_db_path;
use shio_ai::storage::Memory;

#[tokio::test]
async fn turso_opens_python_sqlite_memory_db() {
    // База создана Python sqlite3 той же схемой, что была у бота до переписывания.
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/legacy.db");
    let path = temp_db_path();
    std::fs::copy(fixture, &path).expect("copy legacy fixture");

    let memory = Memory::open_local(&path).await.expect("open legacy db");
    let all = memory.get_all_full(100);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].name, "еда");
    assert_eq!(all[0].value, "Петя любит пиццу");
    assert_eq!(all[0].tags, vec!["Петя".to_string()]);
    assert_eq!(all[0].user_id, None);
    assert_eq!(all[1].name, "кот");
    assert_eq!(all[1].user_id, Some(1));

    // И запись в ту же базу работает, id не конфликтует
    memory.add("новый", "факт", vec![], None).await.unwrap();
    let reopened = Memory::open_local(&path).await.unwrap();
    assert_eq!(reopened.len(), 3);
    let _ = std::fs::remove_file(&path);
}
