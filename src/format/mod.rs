//! Book-format seam: source extraction, static-site rendering, speech
//! normalization and placeholder rules live behind `BookFormat`.

pub mod asciidoc;
pub mod mdbook;
pub mod multilang_md;

use crate::po::Catalog;
use crate::voice::{Chapter, CodeMode};
use regex::Regex;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechBlock {
    Prose,
    Code,
    AnnounceTable,
    AnnounceFormula,
    Skip,
}

pub trait BookFormat {
    fn name(&self) -> &'static str;

    /// Human-readable markup name used in translator prompts.
    fn markup_name(&self) -> &'static str;

    /// Extract translatable text from `src` into a gettext POT file.
    fn extract(&self, src: &Path, out_pot: &Path) -> Result<(), String>;

    /// Render a static site for `lang` using `<po_dir>/<lang>.po` into `out`.
    fn render(&self, src: &Path, po_dir: &Path, lang: &str, out: &Path) -> Result<(), String>;

    /// Classify one catalog segment for speech / glossary preprocessing.
    fn speech_block(&self, msgid: &str) -> SpeechBlock;

    /// Convert a prose segment into speakable plain text.
    fn speak(&self, text: &str) -> String;

    /// Remove non-prose markup (code, URLs, macros) before term counting.
    fn strip_non_prose(&self, text: &str) -> String;

    /// Tokens that must survive LLM translation byte-for-byte.
    fn protected_tokens(&self, text: &str) -> Vec<String>;

    /// Extra format-specific rules appended to the user prompt (keeps the
    /// cached system prompt stable across formats).
    fn translator_notes(&self) -> &'static str {
        ""
    }

    /// Build the ordered voice timeline. Default: group POT entries by their
    /// `#: <file>` reference. Formats whose extractor omits code blocks can
    /// override this to interleave code from the original sources.
    fn build_chapters(
        &self,
        _src: &Path,
        catalog: &Catalog,
        code_mode: CodeMode,
        chapter_filter: Option<&str>,
    ) -> Vec<Chapter> {
        crate::voice::chapters_from_catalog(self, catalog, code_mode, chapter_filter)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatKind {
    Auto,
    Mdbook,
    Asciidoc,
    MultilangMd,
}

impl FormatKind {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "mdbook" => Ok(Self::Mdbook),
            "asciidoc" => Ok(Self::Asciidoc),
            "multilang-md" => Ok(Self::MultilangMd),
            other => Err(format!(
                "bad --format {other:?}, expected auto|mdbook|asciidoc|multilang-md"
            )),
        }
    }

    pub fn resolve(self, src: &Path) -> Result<Box<dyn BookFormat>, String> {
        let kind = match self {
            Self::Auto => detect(src)?,
            k => k,
        };
        Ok(match kind {
            Self::Mdbook => Box::new(mdbook::Mdbook),
            Self::Asciidoc => Box::new(asciidoc::Asciidoc),
            Self::MultilangMd => Box::new(multilang_md::MultilangMd),
            Self::Auto => unreachable!(),
        })
    }
}

fn detect(src: &Path) -> Result<FormatKind, String> {
    let has_mdbook = src.join("book.toml").exists();
    let has_asciidoc = find_adoc(src)?.len() > 0;
    let has_mlmd = multilang_md::is_multilang_md(src);
    match (has_mdbook, has_asciidoc, has_mlmd) {
        (true, false, false) => Ok(FormatKind::Mdbook),
        (false, true, false) => Ok(FormatKind::Asciidoc),
        (false, false, true) => Ok(FormatKind::MultilangMd),
        (false, false, false) => Err(format!(
            "cannot detect book format in {} (expected book.toml, .adoc files or content/<slug>/<lang>/<slug>.md)",
            src.display()
        )),
        _ => Err(format!(
            "{} matches multiple book formats — pass --format explicitly",
            src.display()
        )),
    }
}

/// All translatable AsciiDoc files, in reading order (`book.adoc` include
/// order when present, otherwise sorted `*.adoc` files).
pub fn find_adoc(src: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let rd = std::fs::read_dir(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    for entry in rd {
        let path = entry.map_err(|e| e.to_string())?.path();
        let is_adoc = matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("adoc" | "asciidoc")
        );
        let is_master = matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("book.adoc" | "book.asciidoc")
        );
        if is_adoc && !is_master {
            files.push(path);
        }
    }
    files.sort();

    let master = src.join("book.adoc");
    if let Ok(content) = std::fs::read_to_string(&master) {
        let inc_re = Regex::new(r"(?m)^include::([^\[\s]+\.asciidoc|[^\[\s]+\.adoc)\[").unwrap();
        let mut ordered = Vec::new();
        for cap in inc_re.captures_iter(&content) {
            let name = &cap[1];
            if let Some(pos) = files.iter().position(|p| p.file_name().map(|n| n == std::ffi::OsStr::new(name)).unwrap_or(false)) {
                ordered.push(files.remove(pos));
            }
        }
        ordered.extend(files);
        return Ok(ordered);
    }

    let atlas = src.join("atlas.json");
    if let Ok(raw) = std::fs::read_to_string(&atlas) {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(list) = val.get("files").and_then(|v| v.as_array()) {
                let mut ordered = Vec::new();
                for item in list.iter().filter_map(|v| v.as_str()) {
                    if let Some(pos) = files.iter().position(|p| p.file_name().map(|n| n == std::ffi::OsStr::new(item)).unwrap_or(false)) {
                        ordered.push(files.remove(pos));
                    }
                }
                if !ordered.is_empty() {
                    return Ok(ordered);
                }
            }
        }
    }
    Ok(files)
}

/// First `#: <file>[:line]` reference, skipping TOC files. Shared by formats.
pub fn chapter_ref(comments: &[String], toc_files: &[&str]) -> Option<(String, usize)> {
    for c in comments {
        let Some(rest) = c.strip_prefix("#: ") else { continue };
        for token in rest.split_whitespace() {
            let (file, line) = match token.rsplit_once(':') {
                Some((f, l)) if l.chars().all(|ch| ch.is_ascii_digit()) => {
                    (f, l.parse().unwrap_or(0))
                }
                _ => (token, 0),
            };
            let name = Path::new(file).file_name()?.to_string_lossy().into_owned();
            if toc_files.contains(&name.as_str()) {
                continue;
            }
            let slug = Path::new(&name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(name);
            return Some((slug, line));
        }
    }
    None
}

pub fn run_cmd(program: &str, args: &[&str], cwd: Option<&Path>, envs: &[(&str, &str)]) -> Result<(), String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let status = cmd
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map_err(|e| format!("failed to run {program}: {e}"))?;
    if !status.success() {
        return Err(format!("{program} failed ({status})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_ref_parses_line_numbers_and_skips_toc() {
        let c = vec!["#: ch01.adoc:12 ch01.adoc:14".to_string()];
        assert_eq!(chapter_ref(&c, &["SUMMARY.md"]), Some(("ch01".into(), 12)));
        let toc = vec!["#: book.adoc:3".to_string()];
        assert_eq!(chapter_ref(&toc, &["book.adoc"]), None);
    }

    #[test]
    fn find_adoc_follows_book_adoc_include_order() {
        let dir = std::env::temp_dir().join(format!("bb-adoc-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["book.adoc", "appa.adoc", "ch01.adoc", "preface.adoc"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        std::fs::write(dir.join("book.adoc"), "include::preface.adoc[]\ninclude::ch01.adoc[]\ninclude::appa.adoc[]\n").unwrap();
        let files = find_adoc(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<_> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["preface.adoc", "ch01.adoc", "appa.adoc"]);
    }

    #[test]
    fn find_adoc_supports_asciidoc_extension_and_atlas_json_order() {
        let dir = std::env::temp_dir().join(format!("bb-adoc-atlas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["01_intro.asciidoc", "02_channels.asciidoc", "appendix.asciidoc", "included_snippet.asciidoc"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        std::fs::write(
            dir.join("atlas.json"),
            r#"{"files": ["cover.html", "01_intro.asciidoc", "02_channels.asciidoc", "appendix.asciidoc"]}"#,
        )
        .unwrap();
        let files = find_adoc(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<_> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["01_intro.asciidoc", "02_channels.asciidoc", "appendix.asciidoc"]);
    }
}
