//! Что тулы знают о текущем запуске (модель этого не видит и не подделает).

use std::sync::Arc;

use crate::storage::Memory;

pub struct Deps {
    pub memory: Arc<Memory>,
    /// Снимок текстов истории текущего диалога на момент хода — для search_memory.
    /// В Python тул читал живую историю; за время хода она не меняется
    /// (ход дописывается только после финального ответа), так что снимок равен.
    pub dialog_texts: Vec<(String, String)>,
    pub snippet_context_chars: usize,
    pub search_max_results: usize,
}
