use sage_acp_core::{Frame, sanitize_diagnostic_text};

const MAX_LINES: u32 = 16;
const MAX_BYTES: usize = 8_192;

#[derive(Default)]
pub(crate) struct StdoutPreamble {
    lines: u32,
    bytes: usize,
    is_over: bool,
}

impl StdoutPreamble {
    pub(crate) fn skips(&mut self, frame: &Frame) -> bool {
        if self.is_over {
            return false;
        }
        self.lines += 1;
        self.bytes = self.bytes.saturating_add(frame.len());
        self.is_over =
            opens_json_container(frame) || self.lines > MAX_LINES || self.bytes > MAX_BYTES;
        if !self.is_over {
            tracing::warn!(
                activation_checkpoint = "stdout.preamble_skipped",
                preamble_lines = self.lines,
                preamble_bytes = self.bytes,
                preamble_max_lines = MAX_LINES,
                preamble_max_bytes = MAX_BYTES,
                preamble_line = %sanitize_diagnostic_text(&String::from_utf8_lossy(frame.as_bytes())),
                "skipped non-protocol stdout preamble before the first frame"
            );
        }
        !self.is_over
    }
}

fn opens_json_container(frame: &Frame) -> bool {
    let mut bytes = frame.as_bytes().iter();
    let first = bytes.find(|byte| !byte.is_ascii_whitespace());
    matches!(first, Some(b'{' | b'['))
}
