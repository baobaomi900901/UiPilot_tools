use super::diagnostic_vocabulary::{
    ANCESTRY_CLASSES, ANCESTRY_STAGE, KINDS, ROLE_CLASSES, ROLE_CLASSIFICATION_STAGE, STAGES,
    UNEXPECTED_ROLE_KIND,
};
use serde::{Deserialize, Deserializer, Serialize};

const MAX_LINE_BYTES: usize = 160;
const MAX_RECORDS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(super) struct DirectoryDiagnostic {
    stage: &'static str,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    role_class: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ancestry_class: Option<&'static str>,
}

impl DirectoryDiagnostic {
    fn parse(line: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct WireRecord {
            stage: String,
            kind: String,
            #[serde(default, deserialize_with = "deserialize_present_string")]
            role_class: Option<String>,
            #[serde(default, deserialize_with = "deserialize_present_string")]
            ancestry_class: Option<String>,
        }

        // Only a missing key defaults to None. A present value must be a string.
        fn deserialize_present_string<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<String>, D::Error> {
            String::deserialize(deserializer).map(Some)
        }

        let json = std::str::from_utf8(line).ok()?;
        // Require an object because serde also supports struct-as-array input.
        if !json.trim_ascii_start().starts_with('{') {
            return None;
        }
        let wire: WireRecord = serde_json::from_str(json).ok()?;
        let stage = STAGES.iter().copied().find(|stage| *stage == wire.stage)?;
        let kind = KINDS.iter().copied().find(|kind| *kind == wire.kind)?;
        let (role_class, ancestry_class) = match (
            stage,
            kind,
            wire.role_class.as_deref(),
            wire.ancestry_class.as_deref(),
        ) {
            (ROLE_CLASSIFICATION_STAGE, UNEXPECTED_ROLE_KIND, Some(value), None) => (
                Some(ROLE_CLASSES.iter().copied().find(|role| *role == value)?),
                None,
            ),
            (ANCESTRY_STAGE, UNEXPECTED_ROLE_KIND, None, Some(value)) => (
                None,
                Some(
                    ANCESTRY_CLASSES
                        .iter()
                        .copied()
                        .find(|class| *class == value)?,
                ),
            ),
            (ROLE_CLASSIFICATION_STAGE | ANCESTRY_STAGE, ..) => return None,
            (_, _, None, None) => (None, None),
            _ => return None,
        };
        Some(Self {
            stage,
            kind,
            role_class,
            ancestry_class,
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
    const CLASSIFIED_SCROLL: &[u8] =
        br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXScrollArea"}"#;
    const CLASSIFIED_OTHER: &[u8] =
        br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"other"}"#;
    const WINDOW_ANCESTRY: &[u8] =
        br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"verified_directory_window_ancestor"}"#;
    const APPLICATION_ANCESTRY: &[u8] =
        br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"application_ancestor"}"#;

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

        parser.push(WINDOW_ANCESTRY);
        parser.push(&vec![b' '; MAX_LINE_BYTES - WINDOW_ANCESTRY.len()]);
        parser.push(b"\n");
        parser.push(&vec![b' '; 8192]);
        parser.push(WINDOW_ANCESTRY);
        parser.push(b"\n");
        assert_eq!(parser.records().len(), 1);
        parser.push(WINDOW_ANCESTRY);
        parser.finish();
        assert_eq!(parser.records().len(), 2);
        assert_eq!(
            parser.records()[1].ancestry_class,
            Some("verified_directory_window_ancestor")
        );
    }

    #[test]
    fn accepts_every_role_in_the_closed_vocabulary() {
        assert_eq!(ROLE_CLASSES.len(), 58);
        for &role in ROLE_CLASSES {
            let wire = json!({
                "stage": ROLE_CLASSIFICATION_STAGE,
                "kind": UNEXPECTED_ROLE_KIND,
                "role_class": role,
            });
            let bytes = serde_json::to_vec(&wire).unwrap();
            assert!(bytes.len() < MAX_LINE_BYTES);
            let record = DirectoryDiagnostic::parse(&bytes).unwrap();
            assert_eq!(serde_json::to_value(record).unwrap(), wire);
        }
    }

    #[test]
    fn accepts_every_ancestry_in_the_closed_vocabulary() {
        assert_eq!(ANCESTRY_CLASSES.len(), 11);
        for &class in ANCESTRY_CLASSES {
            let wire = json!({
                "stage": ANCESTRY_STAGE,
                "kind": UNEXPECTED_ROLE_KIND,
                "ancestry_class": class,
            });
            let bytes = serde_json::to_vec(&wire).unwrap();
            assert!(bytes.len() < MAX_LINE_BYTES);
            let record = DirectoryDiagnostic::parse(&bytes).unwrap();
            assert_eq!(serde_json::to_value(record).unwrap(), wire);
        }
    }

    #[test]
    fn ancestry_requires_the_exact_combination_and_three_keys() {
        for line in [
            &br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role"}"#[..],
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":null}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":1}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"other"}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"no_value","ancestry_class":"unreadable"}"#,
            br#"{"stage":"directory.AXRole.identity","kind":"unexpected_role","ancestry_class":"unreadable"}"#,
            br#"{"stage":"directory.AXRole.identity","kind":"unexpected_role","ancestry_class":null}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","ancestry_class":"unreadable"}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","role_class":"AXScrollArea"}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"unreadable","role_class":"AXScrollArea"}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXScrollArea","ancestry_class":"unreadable"}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"unreadable","extra":1}"#,
            br#"{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"unreadable","ancestry_class":"cycle"}"#,
        ] {
            assert!(DirectoryDiagnostic::parse(line).is_none(), "{line:?}");
        }
    }

    #[test]
    fn role_class_requires_the_exact_combination_and_three_keys() {
        for line in [
            &br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role"}"#[..],
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":null}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":true}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXWindow"}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"axscrollarea"}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXPrivate"}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"no_value","role_class":"other"}"#,
            br#"{"stage":"directory.AXRole.identity","kind":"unexpected_role","role_class":"other"}"#,
            br#"{"stage":"directory.AXRole.identity","kind":"unexpected_role","role_class":null}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"other","other":1}"#,
            br#"{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"other","role_class":"AXButton"}"#,
        ] {
            assert!(DirectoryDiagnostic::parse(line).is_none(), "{line:?}");
        }
    }

    #[test]
    fn retains_distinct_classifications_and_deduplicates_across_chunks() {
        let bytes = [
            CLASSIFIED_SCROLL,
            b"\n",
            CLASSIFIED_OTHER,
            b"\r\n",
            CLASSIFIED_SCROLL,
            b"\n",
            WINDOW_ANCESTRY,
            b"\n",
            APPLICATION_ANCESTRY,
            b"\n",
            WINDOW_ANCESTRY,
            b"\n",
        ]
        .concat();
        let mut parser = DirectoryDiagnostics::default();
        for chunk in bytes.chunks(11) {
            parser.push(chunk);
        }
        parser.finish();
        assert_eq!(
            parser.records(),
            [
                DirectoryDiagnostic::parse(CLASSIFIED_SCROLL).unwrap(),
                DirectoryDiagnostic::parse(CLASSIFIED_OTHER).unwrap(),
                DirectoryDiagnostic::parse(WINDOW_ANCESTRY).unwrap(),
                DirectoryDiagnostic::parse(APPLICATION_ANCESTRY).unwrap(),
            ]
        );
    }

    #[test]
    fn caps_mixed_two_and_three_field_records_per_child() {
        let mut parser = DirectoryDiagnostics::default();
        parser.push(CLASSIFIED_SCROLL);
        parser.push(b"\n");
        parser.push(WINDOW_ANCESTRY);
        parser.push(b"\n");
        let mut expected = vec![
            DirectoryDiagnostic::parse(CLASSIFIED_SCROLL).unwrap(),
            DirectoryDiagnostic::parse(WINDOW_ANCESTRY).unwrap(),
        ];
        for &stage in STAGES {
            if matches!(stage, ROLE_CLASSIFICATION_STAGE | ANCESTRY_STAGE) {
                continue;
            }
            for &kind in KINDS {
                let mut line = serde_json::to_vec(&json!({"stage":stage,"kind":kind})).unwrap();
                line.push(b'\n');
                parser.push(&line);
                parser.push(&line);
                if expected.len() < MAX_RECORDS {
                    expected.push(DirectoryDiagnostic {
                        stage,
                        kind,
                        role_class: None,
                        ancestry_class: None,
                    });
                }
            }
        }
        parser.push(APPLICATION_ANCESTRY);
        parser.push(b"\n");
        assert_eq!(expected.len(), MAX_RECORDS);
        assert_eq!(parser.records(), expected);
    }
}
