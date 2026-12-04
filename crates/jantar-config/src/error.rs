use std::fmt;
use std::path::{Path, PathBuf};

/// A configuration error with an optional location in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub path: Option<PathBuf>,
    /// 1-based line and column of the offending value, when known.
    pub line: Option<usize>,
    pub column: Option<usize>,
    /// The source line, shown to help find the key.
    pub source_line: Option<String>,
    pub message: String,
}

impl ConfigError {
    pub(crate) fn message(message: String) -> Self {
        Self {
            path: None,
            line: None,
            column: None,
            source_line: None,
            message,
        }
    }

    pub(crate) fn io(path: &Path, err: &std::io::Error) -> Self {
        Self::message(format!("cannot read file: {err}")).with_path(path)
    }

    pub(crate) fn from_toml(err: &toml::de::Error, text: &str) -> Self {
        let mut out = Self::message(err.message().trim().to_owned());
        if let Some(span) = err.span() {
            let (line, column) = line_col(text, span.start);
            out.line = Some(line);
            out.column = Some(column);
            out.source_line = text.lines().nth(line - 1).map(|l| l.trim_end().to_owned());
        }
        out
    }

    pub(crate) fn with_path(mut self, path: &Path) -> Self {
        self.path = Some(path.to_owned());
        self
    }
}

/// 1-based line and column (in characters) of a byte offset.
fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let before = text.get(..offset).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = before.get(line_start..).map_or(0, |s| s.chars().count()) + 1;
    (line, column)
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let file = self
            .path
            .as_deref()
            .map_or_else(|| "jantar.toml".into(), |p| p.display().to_string());
        match (self.line, self.column) {
            (Some(line), Some(col)) => write!(f, "{file}:{line}:{col}: {}", self.message)?,
            _ => write!(f, "{file}: {}", self.message)?,
        }
        if let Some(src) = &self.source_line {
            write!(f, "\n    {src}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigError {}
