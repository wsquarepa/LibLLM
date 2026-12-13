//! Row formatters for the `db sql` and `db shell` output paths.
//!
//! `--format <name>` and the in-shell `.mode <name>` pick from the same four formats.

use rusqlite::types::Value;
use serde::{Serialize, Serializer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Table,
    Pipe,
    Csv,
    Json,
}

impl Format {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "table" => Some(Self::Table),
            "pipe" => Some(Self::Pipe),
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// The rows as text ending in a newline. `show_headers` adds the header line, or makes the
    /// JSON rows objects keyed by column name instead of arrays.
    pub fn render(self, headers: &[String], rows: &[Vec<Value>], show_headers: bool) -> String {
        match self {
            Self::Table => table(headers, rows, show_headers),
            Self::Pipe => pipe(headers, rows, show_headers),
            Self::Csv => csv(headers, rows, show_headers),
            Self::Json => json(headers, rows, show_headers),
        }
    }
}

fn cell_to_display(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Integer(i) => i.to_string(),
        Value::Real(f) => f.to_string(),
        Value::Text(s) => s.clone(),
        Value::Blob(b) => format!("<blob:{} bytes>", b.len()),
    }
}

fn table(headers: &[String], rows: &[Vec<Value>], show_headers: bool) -> String {
    let column_count = headers.len();
    let mut widths = vec![0usize; column_count];
    if show_headers {
        for (idx, header) in headers.iter().enumerate() {
            widths[idx] = widths[idx].max(header.chars().count());
        }
    }
    let display: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(cell_to_display).collect())
        .collect();
    for row in &display {
        for (idx, cell) in row.iter().enumerate() {
            widths[idx] = widths[idx].max(cell.chars().count());
        }
    }

    let mut out = String::new();
    if show_headers {
        for (idx, header) in headers.iter().enumerate() {
            if idx > 0 {
                out.push_str("  ");
            }
            let pad = widths[idx] - header.chars().count();
            out.push_str(header);
            for _ in 0..pad {
                out.push(' ');
            }
        }
        out.push('\n');
        for (idx, width) in widths.iter().enumerate() {
            if idx > 0 {
                out.push_str("  ");
            }
            for _ in 0..*width {
                out.push('-');
            }
        }
        out.push('\n');
    }
    for row in &display {
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                out.push_str("  ");
            }
            let pad = widths[idx] - cell.chars().count();
            out.push_str(cell);
            for _ in 0..pad {
                out.push(' ');
            }
        }
        out.push('\n');
    }
    out
}

fn pipe(headers: &[String], rows: &[Vec<Value>], show_headers: bool) -> String {
    let mut out = String::new();
    if show_headers {
        out.push_str(&headers.join("|"));
        out.push('\n');
    }
    for row in rows {
        let cells: Vec<String> = row.iter().map(cell_to_display).collect();
        out.push_str(&cells.join("|"));
        out.push('\n');
    }
    out
}

fn csv_escape(field: &str) -> String {
    if field.contains(',') || field.contains('"') || field.contains('\n') || field.contains('\r') {
        let escaped = field.replace('"', "\"\"");
        format!("\"{escaped}\"")
    } else {
        field.to_owned()
    }
}

fn csv(headers: &[String], rows: &[Vec<Value>], show_headers: bool) -> String {
    let mut out = String::new();
    if show_headers {
        let escaped: Vec<String> = headers.iter().map(|h| csv_escape(h)).collect();
        out.push_str(&escaped.join(","));
        out.push('\n');
    }
    for row in rows {
        let cells: Vec<String> = row
            .iter()
            .map(|value| csv_escape(&cell_to_display(value)))
            .collect();
        out.push_str(&cells.join(","));
        out.push('\n');
    }
    out
}

struct JsonCell<'a>(&'a Value);

impl Serialize for JsonCell<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Null => serializer.serialize_none(),
            Value::Integer(i) => serializer.serialize_i64(*i),
            // JSON has no infinity; serde_json writes it as `null`.
            Value::Real(f) => serializer.serialize_f64(*f),
            Value::Text(text) => serializer.serialize_str(text),
            Value::Blob(_) => serializer.serialize_str(&cell_to_display(self.0)),
        }
    }
}

/// One result row: an object in column order (a repeated column name stays repeated) when
/// `headers` is given, an array otherwise.
struct JsonRow<'a> {
    headers: Option<&'a [String]>,
    cells: &'a [Value],
}

impl Serialize for JsonRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.headers {
            Some(headers) => serializer.collect_map(
                headers
                    .iter()
                    .zip(self.cells)
                    .map(|(header, cell)| (header, JsonCell(cell))),
            ),
            None => serializer.collect_seq(self.cells.iter().map(JsonCell)),
        }
    }
}

fn json(headers: &[String], rows: &[Vec<Value>], show_headers: bool) -> String {
    let rows: Vec<JsonRow<'_>> = rows
        .iter()
        .map(|cells| JsonRow {
            headers: show_headers.then_some(headers),
            cells,
        })
        .collect();
    #[expect(
        clippy::expect_used,
        reason = "keys are strings and no cell fails to serialize, so serde_json cannot error"
    )]
    let mut out = serde_json::to_string(&rows).expect("rows of strings and scalars serialize");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Vec<String>, Vec<Vec<Value>>) {
        let headers = ["id", "name", "note"].map(str::to_owned).to_vec();
        let rows = vec![
            vec![
                Value::Integer(1),
                Value::Text("Alice".to_owned()),
                Value::Null,
            ],
            vec![
                Value::Integer(2),
                Value::Text("Bo,b".to_owned()),
                Value::Text("hi\n".to_owned()),
            ],
        ];
        (headers, rows)
    }

    #[test]
    fn each_format_renders_rows_with_and_without_headers() {
        let (headers, rows) = fixture();
        let cases = [
            (
                Format::Table,
                true,
                "id  name   note\n--  -----  ----\n1   Alice  NULL\n2   Bo,b   hi\n \n",
            ),
            (Format::Table, false, "1  Alice  NULL\n2  Bo,b   hi\n \n"),
            (
                Format::Pipe,
                true,
                "id|name|note\n1|Alice|NULL\n2|Bo,b|hi\n\n",
            ),
            (Format::Pipe, false, "1|Alice|NULL\n2|Bo,b|hi\n\n"),
            (
                Format::Csv,
                true,
                "id,name,note\n1,Alice,NULL\n2,\"Bo,b\",\"hi\n\"\n",
            ),
            (Format::Csv, false, "1,Alice,NULL\n2,\"Bo,b\",\"hi\n\"\n"),
            (
                Format::Json,
                true,
                "[{\"id\":1,\"name\":\"Alice\",\"note\":null},{\"id\":2,\"name\":\"Bo,b\",\"note\":\"hi\\n\"}]\n",
            ),
            (
                Format::Json,
                false,
                "[[1,\"Alice\",null],[2,\"Bo,b\",\"hi\\n\"]]\n",
            ),
        ];
        for (format, show_headers, expected) in cases {
            assert_eq!(
                format.render(&headers, &rows, show_headers),
                expected,
                "{format:?} with show_headers={show_headers}"
            );
        }
    }

    #[test]
    fn csv_doubles_embedded_quotes() {
        let headers = vec!["v".to_owned()];
        let rows = vec![vec![Value::Text("say \"hi\"".to_owned())]];
        assert_eq!(
            Format::Csv.render(&headers, &rows, false),
            "\"say \"\"hi\"\"\"\n"
        );
    }

    #[test]
    fn reals_and_blobs_are_written_as_numbers_and_sizes() {
        let headers = ["r", "b"].map(str::to_owned).to_vec();
        let rows = vec![vec![Value::Real(2.5), Value::Blob(vec![0x00, 0x01, 0x02])]];
        assert_eq!(
            Format::Pipe.render(&headers, &rows, false),
            "2.5|<blob:3 bytes>\n"
        );
        assert_eq!(
            Format::Json.render(&headers, &rows, true),
            "[{\"r\":2.5,\"b\":\"<blob:3 bytes>\"}]\n"
        );
    }

    #[test]
    fn json_round_trips_text_that_needs_escaping() {
        let text = "quote \" slash \\ newline \n tab \t bell \u{7} nul \u{0} unit \u{1f} é 🦀";
        let rows = vec![vec![
            Value::Text(text.to_owned()),
            Value::Real(f64::INFINITY),
        ]];
        let out = Format::Json.render(&["t".to_owned(), "r".to_owned()], &rows, true);
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed[0]["t"], text);
        assert_eq!(parsed[0]["r"], serde_json::Value::Null);
    }

    #[test]
    fn json_keeps_the_column_order_of_the_query() {
        let rows = vec![vec![
            Value::Integer(1),
            Value::Integer(2),
            Value::Integer(3),
        ]];
        let headers = ["z", "a", "a"].map(str::to_owned);
        assert_eq!(
            Format::Json.render(&headers, &rows, true),
            "[{\"z\":1,\"a\":2,\"a\":3}]\n"
        );
    }

    #[test]
    fn parse_format() {
        assert_eq!(Format::parse("table"), Some(Format::Table));
        assert_eq!(Format::parse("pipe"), Some(Format::Pipe));
        assert_eq!(Format::parse("csv"), Some(Format::Csv));
        assert_eq!(Format::parse("json"), Some(Format::Json));
        assert_eq!(Format::parse("xml"), None);
    }
}
