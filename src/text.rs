//! Мелочи текста: замена букв (zv), обрезка и « elide » для логов.
//! Семантика — как в Python: длина и срезы считаются в символах (codepoints).

pub fn zv(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'з' => 'z',
            'З' => 'Z',
            'с' => 'z',
            'С' => 'Z',
            'в' => 'v',
            'В' => 'V',
            other => other,
        })
        .collect()
}

/// Первые `limit` символов; если строка длиннее — суффикс «...[обрезано]».
pub fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit).collect();
    format!("{head}...[обрезано]")
}

/// Обрезка до `limit` символов без суффикса (жёсткий лимит ответа).
pub fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

pub fn char_count(text: &str) -> usize {
    text.chars().count()
}

/// Середина длинной строки заменяется на «...» — для логов.
pub fn elide(text: &str, head: usize, tail: usize) -> String {
    let total = char_count(text);
    if total <= head + tail + 3 {
        return text.to_string();
    }
    let left: String = text.chars().take(head).collect();
    let right: String = text.chars().skip(total - tail).collect();
    format!("{left}...{right}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zv_replaces_only_mapped_letters() {
        assert_eq!(zv("Здравствуй, мир"), "Zдраvzтvуй, мир"); // только з/с/в, как в Python
        assert_eq!(zv("abc XYZ"), "abc XYZ");
    }

    #[test]
    fn truncate_counts_chars_not_bytes() {
        let s = "а".repeat(10);
        assert_eq!(truncate(&s, 10), s);
        let cut = truncate(&s, 4);
        assert_eq!(cut, "аааа...[обрезано]");
        assert_eq!(char_count("привет"), 6);
    }

    #[test]
    fn elide_keeps_head_and_tail() {
        assert_eq!(elide("коротко", 25, 25), "коротко");
        let long = "0123456789".repeat(10);
        assert_eq!(elide(&long, 3, 3), "012...789");
    }
}
