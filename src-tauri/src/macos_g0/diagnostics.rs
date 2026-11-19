use super::diagnostic_vocabulary::{KINDS, STAGES};
use serde::{Deserialize, Serialize};

const MAX_LINE_BYTES: usize = 160;
const MAX_RECORDS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct DirectoryDiagnostic {
    stage: &'static str,
    kind: &'static str,
}

impl DirectoryDiagnostic {
    fn parse(line: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WireRecord {
            stage: String,
            kind: String,
        }

        let json = std::str::from_utf8(line).ok()?;
        // Require an object because serde also supports struct-as-array input.
        if !json.trim_ascii_start().starts_with('{') {
            return None;
        }
        let wire: WireRecord = serde_json::from_str(json).ok()?;
        Some(Self {
            stage: STAGES.iter().copied().find(|stage| *stage == wire.stage)?,
            kind: KINDS.iter().copied().find(|kind| *kind == wire.kind)?,
        })
    }
}

#[derive(Default)]
pub(super) struct DirectoryDiagnostics {
    line: Vec<u8>,
    overlong: bool,
    records: Vec<DirectoryDiagnostic>,
}

impl DirectoryDiagnostics {
    pub fn push(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if byte == b'\n' {
                // The Provider's limit includes the line terminator.
                if self.line.len() < MAX_LINE_BYTES {
                    self.finish_line();
                }
                self.line.clear();
                self.overlong = false;
            } else if !self.overlong {
                if self.line.len() < MAX_LINE_BYTES {
                    self.line.push(byte);
                } else {
                    self.line.clear();
                    self.overlong = true;
                }
            }
        }
    }

    pub fn finish(&mut self) {
        // A complete final JSON record can end at EOF; broken or overlong
        // input still has to pass the same strict parser.
        self.finish_line();
        self.line.clear();
    }

    fn finish_line(&mut self) {
        if !self.overlong && self.records.len() < MAX_RECORDS {
            if let Some(record) = DirectoryDiagnostic::parse(&self.line) {
                if !self.records.contains(&record) {
                    self.records.push(record);
                }
            }
        }
    }

    pub fn records(&self) -> &[DirectoryDiagnostic] {
        &self.records
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ROLE: &[u8] = br#"{"stage":"directory.AXRole.read","kind":"no_value"}"#;
    const MINIMIZED: &[u8] = br#"{"kind":"unsupported","stage":"directory.AXMinimized.read"}"#;

    #[test]
    fn framing_accepts_chunked_multiple_crlf_and_complete_eof_lines() {
        let bytes = [ROLE, b"\r\n", MINIMIZED, b"\n", ROLE].concat();
        for chunk_size in [1, 7, bytes.len()] {
            let mut parser = DirectoryDiagnostics::default();
            for chunk in bytes.chunks(chunk_size) {
                parser.push(chunk);
            }
            parser.finish();
            assert_eq!(
                serde_json::to_value(parser.records()).unwrap(),
                json!([
                    {"stage":"directory.AXRole.read","kind":"no_value"},
                    {"stage":"directory.AXMinimized.read","kind":"unsupported"},
                ])
            );
        }
        let mut at_eof = DirectoryDiagnostics::default();
        at_eof.push(MINIMIZED);
        assert!(at_eof.records().is_empty());
        at_eof.finish();
        assert_eq!(at_eof.records().len(), 1);
    }

    #[test]
    fn rejects_unknown_duplicate_or_missing_fields_nonobjects_and_invalid_bytes() {
        let mut parser = DirectoryDiagnostics::default();
        for line in [
            &br#"{"stage":"directory.AXRole.read","kind":"secret"}"#[..],
            br#"{"stage":"other","kind":"no_value"}"#,
            br#"{"stage":"directory.AXRole.read","kind":"no_value","extra":true}"#,
            br#"{"stage":"directory.AXRole.read","kind":"no_value","kind":"no_value"}"#,
            br#"{"stage":"directory.AXRole.read"}"#,
            br#"{"stage":"directory.AXRole.read","kind":12}"#,
            br#"["directory.AXRole.read","no_value"]"#,
            br#"{"stage":"directory.AXRole.read","kind":"no_value"}{}"#,
            b"{\"stage\":\"directory.AXRole.read\",\"kind\":\"\xff\"}",
            b"{",
        ] {
            parser.push(line);
            parser.push(b"\n");
        }
        parser.push(&ROLE[..ROLE.len() - 1]);
        parser.finish();
        assert!(parser.records().is_empty());
    }

    #[test]
    fn enforces_line_limit_and_resynchronizes_at_the_next_newline() {
        let mut parser = DirectoryDiagnostics::default();
        parser.push(ROLE);
        parser.push(&vec![b' '; MAX_LINE_BYTES - ROLE.len() - 1]);
        parser.push(b"\n");
        assert_eq!(parser.records().len(), 1);

        parser.push(MINIMIZED);
        parser.push(&vec![b' '; MAX_LINE_BYTES - MINIMIZED.len()]);
        parser.push(b"\n");
        parser.push(&vec![b' '; 8192]);
        parser.push(MINIMIZED);
        parser.push(b"\n");
        assert_eq!(parser.records().len(), 1);
        parser.push(MINIMIZED);
        parser.finish();
        assert_eq!(parser.records().len(), 2);
    }

    #[test]
    fn deduplicates_pairs_in_order_and_caps_records_per_child() {
        let mut parser = DirectoryDiagnostics::default();
        let mut expected = Vec::new();
        for &stage in STAGES {
            for &kind in KINDS {
                let mut line = serde_json::to_vec(&json!({"stage":stage,"kind":kind})).unwrap();
                line.push(b'\n');
                parser.push(&line);
                parser.push(&line);
                if expected.len() < MAX_RECORDS {
                    expected.push(DirectoryDiagnostic { stage, kind });
                }
            }
        }
        assert_eq!(expected.len(), MAX_RECORDS);
        assert_eq!(parser.records(), expected);
    }
}
