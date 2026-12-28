//! Parse a server-sent events stream incrementally.
//!
//! Bytes arrive in chunks of any size, so the parser keeps the unfinished
//! line and the unfinished frame between calls and yields the same items
//! however the stream was cut. A frame is bounded: a server that never ends
//! a line or a frame cannot make the watch buffer without limit.

use thiserror::Error;

/// Largest frame, in bytes, that is buffered before the stream is abandoned.
pub(crate) const MAX_FRAME_BYTES: usize = 64 * 1024;

/// The UTF-8 byte-order mark a stream may begin with.
const BYTE_ORDER_MARK: &[u8] = "\u{feff}".as_bytes();

/// A frame grew past [`MAX_FRAME_BYTES`].
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[error("an event stream frame exceeded 64 KiB")]
pub(crate) struct FrameTooLarge;

/// One dispatched event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Frame {
    /// The `event` field; empty when the frame did not name one.
    pub(crate) event: String,
    /// The `data` lines joined with newlines.
    pub(crate) data: String,
}

/// Something the stream delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    /// A comment line, which servers send as a heartbeat.
    Comment,
    /// A complete event.
    Event(Frame),
}

/// Incremental parser state.
#[derive(Debug, Default)]
pub(crate) struct Parser {
    /// Bytes of the line that has not ended yet.
    line: Vec<u8>,
    /// `event` field of the frame being assembled.
    event: String,
    /// `data` field of the frame being assembled.
    data: String,
    /// Whether the frame being assembled has a `data` line.
    has_data: bool,
    /// Whether the previous byte was a carriage return, so that a line feed
    /// arriving next, even in a later chunk, ends the same line.
    is_after_carriage_return: bool,
    /// Whether a line has ended, so that only the stream's first line may
    /// shed a byte-order mark.
    has_read_a_line: bool,
}

impl Parser {
    /// Consume `chunk` and return what it completed, in order.
    ///
    /// # Errors
    ///
    /// Returns [`FrameTooLarge`] when the frame being assembled passes the
    /// bound. The parser must not be fed again afterwards.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// let mut parser = Parser::default();
    /// assert_eq!(parser.feed(b"event: a\ndata: 1\n"), Ok(vec![]));
    /// let frame = Frame { event: "a".into(), data: "1".into() };
    /// assert_eq!(parser.feed(b"\n"), Ok(vec![Item::Event(frame)]));
    /// ```
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Item>, FrameTooLarge> {
        let mut items = Vec::new();
        for &byte in chunk {
            let was_after_carriage_return =
                std::mem::replace(&mut self.is_after_carriage_return, byte == b'\r');
            match byte {
                // The second half of a CRLF pair; the line already ended.
                b'\n' if was_after_carriage_return => {}
                b'\n' | b'\r' => items.extend(self.end_line()),
                _ => self.line.push(byte),
            }
            if self.buffered() > MAX_FRAME_BYTES {
                return Err(FrameTooLarge);
            }
        }
        Ok(items)
    }

    /// Bytes held for the frame that has not been dispatched yet.
    const fn buffered(&self) -> usize {
        self.line.len() + self.event.len() + self.data.len()
    }

    /// Interpret the line that just ended.
    fn end_line(&mut self) -> Option<Item> {
        let line = std::mem::take(&mut self.line);
        // A stream may open with one byte-order mark, which is not part of
        // the first field's name.
        let is_first_line = !std::mem::replace(&mut self.has_read_a_line, true);
        let bytes = match line.strip_prefix(BYTE_ORDER_MARK) {
            Some(rest) if is_first_line => rest,
            _ => line.as_slice(),
        };
        if bytes.is_empty() {
            return self.dispatch();
        }
        let decoded_line = String::from_utf8_lossy(bytes);
        let (name, value) = decoded_line.split_once(':').unwrap_or((&decoded_line, ""));
        let stripped_value = value.strip_prefix(' ').unwrap_or(value);
        match name {
            "" => return Some(Item::Comment),
            "event" => stripped_value.clone_into(&mut self.event),
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(stripped_value);
                self.has_data = true;
            }
            // `id` and `retry` are not used: the stream has no replay, and
            // reconnection is paced by the listener.
            _ => {}
        }
        None
    }

    /// End the frame being assembled, yielding it unless it is empty.
    fn dispatch(&mut self) -> Option<Item> {
        let frame = Frame {
            event: std::mem::take(&mut self.event),
            data: std::mem::take(&mut self.data),
        };
        let has_data = std::mem::take(&mut self.has_data);
        (has_data || !frame.event.is_empty()).then_some(Item::Event(frame))
    }
}

#[cfg(test)]
#[path = "parser_tests.rs"]
mod tests;
