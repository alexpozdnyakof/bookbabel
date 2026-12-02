//! Glossary files: flat TOML maps ("smart contract" = "смарт-контракт")
//! that live in the book's repository, not in this tool. Load with
//! `--glossary`, generate with `bookbabel glossary`.

use std::collections::BTreeMap;

pub type Glossary = BTreeMap<String, String>;

/// Load a flat TOML map from disk. Comments are allowed (TOML-native).
pub fn load(path: &str) -> Result<Glossary, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let map: Glossary =
        toml::from_str(&text).map_err(|e| format!("cannot parse {path}: {e}"))?;
    Ok(map)
}

/// Render for the system prompt: one `"en" = "target"` line per term.
pub fn render_lines(g: &Glossary) -> String {
    g.iter()
        .map(|(k, v)| format!("   \"{k}\" = \"{v}\""))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Serialize with a header comment block so the file is self-describing.
pub fn to_toml(g: &Glossary, lang: &str, book: &str, model: &str) -> String {
    let body = toml::to_string(g).expect("glossary map always serializes");
    format!(
        "# bookbabel glossary — {lang}\n\
         # book: {book} | model: {model}\n\
         # REVIEW BEFORE USE: check that translations fit your book's domain,\n\
         # delete terms you don't need, add missing ones.\n\
         \n\
         {body}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_ethereum_example() {
        let g = load("examples/glossary-ethereum.ru.toml").unwrap();
        assert_eq!(g["smart contract"], "смарт-контракт");
        assert_eq!(g["private key"], "закрытый ключ");
        assert!(g.len() >= 10);
    }

    #[test]
    fn toml_roundtrip_with_header() {
        let mut g = Glossary::new();
        g.insert("mesh network".to_string(), "ячеистая сеть".to_string());
        g.insert("firmware".to_string(), "прошивка".to_string());
        let text = to_toml(&g, "Russian", "a book on mesh networks", "grok-4.6");
        assert!(text.contains("# REVIEW BEFORE USE"));
        // header comments must not break parsing
        let back: Glossary = toml::from_str(&text).unwrap();
        assert_eq!(back, g);
    }

    #[test]
    fn render_lines_format() {
        let mut g = Glossary::new();
        g.insert("gas".to_string(), "燃料".to_string());
        assert_eq!(render_lines(&g), "   \"gas\" = \"燃料\"");
    }
}
