//! The request headers the GitHub stand-in acts on.

use std::io::BufRead;

/// The request headers the stub acts on.
#[derive(Default)]
pub struct Headers {
    /// Value of `Authorization`, empty when absent.
    pub authorization: String,
    /// Value of `Content-Length`, zero when absent or malformed.
    pub content_length: usize,
}

impl Headers {
    /// Read header lines up to the blank line that ends them.
    pub fn read(reader: &mut impl BufRead) -> std::io::Result<Self> {
        let mut headers = Self::default();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let header = line.trim_end();
            if header.is_empty() {
                return Ok(headers);
            }
            if let Some((name, value)) = header.split_once(':') {
                headers.note(name, value.trim());
            }
        }
    }

    /// Keep `value` if `name` is a header the stub acts on.
    fn note(&mut self, name: &str, value: &str) {
        match name.to_ascii_lowercase().as_str() {
            "authorization" => value.clone_into(&mut self.authorization),
            "content-length" => self.content_length = value.parse().unwrap_or(0),
            _ => {}
        }
    }
}
