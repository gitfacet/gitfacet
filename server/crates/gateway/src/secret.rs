//! Valeur secrète (jeton amont, en-tête d'autorisation) : jamais affichée par `Debug` ni
//! `Display` (SEC-25). La valeur ne sort que par [`Secret::expose`], à l'endroit où elle est
//! envoyée.

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

/// Texte venu de l'extérieur (jeton, émetteur, josh) pour un journal : échappé (`{:?}`, donc
/// sans retour à la ligne) et tronqué à `max` caractères.
pub fn loggable(text: &str, max: usize) -> String {
    let cut: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        format!("{cut:?}…")
    } else {
        format!("{cut:?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_printed() {
        let s = Secret::new("Basic c3ZjOnNlY3JldA==");
        assert_eq!(format!("{s}"), "***");
        assert_eq!(format!("{s:?}"), "***");
        assert_eq!(format!("{:?}", Some(s.clone())), "Some(***)");
        assert_eq!(s.expose(), "Basic c3ZjOnNlY3JldA==");
    }

    #[test]
    fn loggable_escapes_and_truncates() {
        assert_eq!(loggable("k1\r\nINJECTE", 200), "\"k1\\r\\nINJECTE\"");
        assert_eq!(loggable("abcdef", 3), "\"abc\"…");
        assert!(!loggable("a\nb", 10).contains('\n'));
    }
}
