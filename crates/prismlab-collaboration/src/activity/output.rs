//! Head/tail output of one native tool item. Only complete, redacted lines are
//! retained; an unfinished line stays in memory until its newline or the final
//! snapshot, so a credential split across deltas is judged as a whole line.

use super::Redactor;
use crate::ActivityOutput;

pub(crate) const HEAD_MAX: usize = 16 * 1024;
pub(crate) const TAIL_MAX: usize = 48 * 1024;
/// An unterminated line longer than this cannot be judged before more memory
/// is spent; it is withheld entirely and replaced by one marker line.
pub(crate) const HELD_MAX: usize = 64 * 1024;
pub(crate) const UNVERIFIED_LINE: &str = "[未能完整核对的输出行已隐藏]";

#[derive(Default)]
pub(crate) struct OutputBuffer {
    out: ActivityOutput,
    pending: String,
    /// Bytes of the current unfinished line, buffered or discarded.
    held: usize,
    /// The unfinished line is unverifiable (too long, or lost on restart).
    discard: bool,
    /// Length-based withholding is distinct from secret redaction. Reasoning
    /// persists this fact in its detail reference, not in output byte totals.
    length_truncated: bool,
}

impl OutputBuffer {
    /// A restored record never contains its unfinished line. Whatever arrives
    /// before the next newline belongs to that line and is withheld.
    pub(crate) fn restore(output: Option<ActivityOutput>) -> Self {
        let out = output.unwrap_or_default();
        let held = usize::try_from(out.held_bytes).unwrap_or(usize::MAX);
        Self {
            discard: held > 0,
            held,
            out,
            pending: String::new(),
            length_truncated: held > HELD_MAX,
        }
    }

    pub(crate) fn append(&mut self, text: &str) {
        for piece in text.split_inclusive('\n') {
            let complete = piece.ends_with('\n');
            let body = piece.strip_suffix('\n').unwrap_or(piece);
            if self.discard {
                // A dropped line can still open a private-key block. Keep
                // only that safety fact, including an incomplete header.
                self.out.secret_block |= may_start_secret_block(body);
                if complete && body.to_ascii_lowercase().contains("-----end") {
                    self.out.secret_block = false;
                }
                self.held = self.held.saturating_add(body.len());
                if complete {
                    self.discard = false;
                    self.length_truncated |= self.held > HELD_MAX;
                    self.held = 0;
                    self.store(format!("{UNVERIFIED_LINE}\n"));
                }
                continue;
            }
            if complete {
                let mut line = std::mem::take(&mut self.pending);
                line.push_str(body);
                self.held = 0;
                self.line(&line, true);
            } else {
                self.pending.push_str(body);
                self.held = self.pending.len();
                if self.pending.len() > HELD_MAX {
                    self.out.secret_block |= may_start_secret_block(&self.pending);
                    self.length_truncated = true;
                    self.pending = String::new();
                    self.discard = true;
                }
            }
        }
        self.out.held_bytes = self.held as u64;
    }

    /// A complete native snapshot replaces everything observed so far.
    pub(crate) fn replace(&mut self, text: &str) {
        *self = Self::default();
        for piece in text.split_inclusive('\n') {
            let complete = piece.ends_with('\n');
            self.line(piece.strip_suffix('\n').unwrap_or(piece), complete);
        }
    }

    /// A reasoning snapshot can still be live: hold its unfinished last
    /// line until a newline or an explicit block/turn completion calls finish.
    pub(crate) fn replace_stream(&mut self, text: &str) {
        *self = Self::default();
        self.append(text);
    }

    /// Terminal state: the unfinished line is now complete.
    pub(crate) fn finish(&mut self) {
        if self.discard {
            self.length_truncated |= self.held > HELD_MAX;
            self.store(UNVERIFIED_LINE.into());
        } else if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            self.line(&line, false);
        }
        self.discard = false;
        self.held = 0;
        self.out.held_bytes = 0;
    }

    pub(crate) fn snapshot(&mut self) -> Option<ActivityOutput> {
        compact(&mut self.out, TAIL_MAX);
        self.stored_output()
    }

    pub(crate) fn snapshot_bounded(
        &mut self,
        limit: usize,
        omission_bytes: usize,
    ) -> Option<ActivityOutput> {
        let needs_marker =
            self.out.omitted_bytes > 0 || self.out.head.len() + self.out.tail.len() > limit;
        let budget = if needs_marker {
            limit.saturating_sub(omission_bytes)
        } else {
            limit
        };
        let remaining = budget.saturating_sub(self.out.head.len());
        compact(&mut self.out, remaining);
        self.stored_output()
    }

    fn stored_output(&self) -> Option<ActivityOutput> {
        (self.out.total_bytes > 0 || self.out.held_bytes > 0).then(|| {
            let mut out = self.out.clone();
            // A restart loses the held line. A BEGIN header (even a prefix
            // split at that boundary) must not lose its block-redaction fact.
            // Do not change the live redactor: it still has the full line.
            out.secret_block |= may_start_secret_block(&self.pending);
            out
        })
    }

    pub(crate) fn length_truncated(&self) -> bool {
        self.length_truncated
    }

    pub(crate) fn restore_truncation(&mut self, truncated: bool) {
        self.length_truncated |= truncated;
    }

    fn line(&mut self, body: &str, newline: bool) {
        let mut redactor = Redactor {
            secret_block: self.out.secret_block,
        };
        let mut text = redactor.line(body);
        self.out.secret_block = redactor.secret_block;
        if newline {
            text.push('\n');
        }
        self.store(text);
    }

    fn store(&mut self, text: String) {
        self.out.total_bytes = self.out.total_bytes.saturating_add(text.len() as u64);
        if self.out.tail.is_empty()
            && self.out.omitted_bytes == 0
            && self.out.head.len() + text.len() <= HEAD_MAX
        {
            self.out.head.push_str(&text);
        } else {
            self.out.tail.push_str(&text);
            // Amortized: compact only after the tail doubles its budget.
            if self.out.tail.len() > 2 * TAIL_MAX {
                compact(&mut self.out, TAIL_MAX);
            }
        }
    }
}

fn may_start_secret_block(text: &str) -> bool {
    const MARKER: &str = "-----begin";
    let lower = text.to_ascii_lowercase();
    lower.contains(MARKER) || (1..MARKER.len()).any(|length| lower.ends_with(&MARKER[..length]))
}

fn compact(out: &mut ActivityOutput, limit: usize) {
    if out.tail.len() <= limit {
        return;
    }
    let mut cut = out.tail.len() - limit;
    while !out.tail.is_char_boundary(cut) {
        cut += 1;
    }
    if let Some(line) = out.tail[cut..].find('\n')
        && cut + line + 1 < out.tail.len()
    {
        cut += line + 1;
    }
    out.omitted_bytes = out.omitted_bytes.saturating_add(cut as u64);
    out.tail.drain(..cut);
}
