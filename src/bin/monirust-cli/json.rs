//! Minimal JSON serializer for the command line's `--json` output.
//!
//! Kept in the binary so the app never links it.

use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(&'static str, Json)>),
}

impl Json {
    pub fn string(text: impl Into<String>) -> Self {
        Json::Str(text.into())
    }

    pub fn opt_string(text: Option<String>) -> Self {
        text.map_or(Json::Null, Json::Str)
    }

    pub fn opt_u64(value: Option<u64>) -> Self {
        value.map_or(Json::Null, Json::UInt)
    }

    pub fn opt_i64(value: Option<i64>) -> Self {
        value.map_or(Json::Null, Json::Int)
    }

    pub fn opt_f64(value: Option<f64>) -> Self {
        value.map_or(Json::Null, Json::Float)
    }

    pub fn array(items: impl IntoIterator<Item = Json>) -> Self {
        Json::Array(items.into_iter().collect())
    }

    pub fn object(fields: impl IntoIterator<Item = (&'static str, Json)>) -> Self {
        Json::Object(fields.into_iter().collect())
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Json::Int(value) => {
                let _ = write!(out, "{value}");
            }
            Json::UInt(value) => {
                let _ = write!(out, "{value}");
            }
            Json::Float(value) => {
                if value.is_finite() {
                    let value = if *value == 0.0 { 0.0 } else { *value };
                    let _ = write!(out, "{value}");
                } else {
                    out.push_str("null");
                }
            }
            Json::Str(text) => write_string(text, out),
            Json::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_string(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_nested_objects_and_arrays() {
        let value = Json::object([
            ("schema_version", Json::UInt(1)),
            (
                "items",
                Json::array([
                    Json::object([
                        ("name", Json::string("a \"quoted\" \\ line\n")),
                        ("ok", Json::Bool(true)),
                        ("missing", Json::Null),
                        ("value", Json::Float(1.5)),
                    ]),
                    Json::UInt(2),
                ]),
            ),
        ]);
        assert_eq!(
            value.render(),
            r#"{"schema_version":1,"items":[{"name":"a \"quoted\" \\ line\n","ok":true,"missing":null,"value":1.5},2]}"#
        );
    }

    #[test]
    fn non_finite_floats_become_null_and_controls_are_escaped() {
        assert_eq!(Json::Float(f64::NAN).render(), "null");
        assert_eq!(Json::Float(f64::INFINITY).render(), "null");
        assert_eq!(Json::string("\u{1}").render(), "\"\\u0001\"");
        assert_eq!(Json::Float(-0.0).render(), "0");
    }
}
