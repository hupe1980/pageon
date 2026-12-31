//! Separated values (CSV, TSV, or with semicolons as spreadsheets in many countries export
//! them), read as a table.

use super::{linked, page, text};

/// Most cells shown as a table; a larger file stays text, which costs less to lay out.
const MAX_CELLS: usize = 20_000;

/// The records of `source`: fields may stand in quotes, which hold separators, line ends and
/// doubled quotes. `None` when a quote does not end or the file has too many cells.
fn records(source: &str, separator: char) -> Option<Vec<Vec<String>>> {
    let (mut rows, mut row, mut field) = (Vec::new(), Vec::new(), String::new());
    let mut cells = 0;
    let mut chars = source.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if field.is_empty() => quoted = true,
            c if quoted => field.push(c),
            '\r' if chars.peek() == Some(&'\n') => {}
            c if c == separator || c == '\n' => {
                row.push(std::mem::take(&mut field));
                cells += 1;
                if cells > MAX_CELLS {
                    return None;
                }
                if c == '\n' {
                    rows.push(std::mem::take(&mut row));
                }
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    // An empty line is no record.
    rows.retain(|r: &Vec<String>| r.len() > 1 || r.iter().any(|f| !f.trim().is_empty()));
    (!quoted).then_some(rows)
}

/// A table of the values, or the text as it is when it is no regular table.
pub(crate) fn table(source: &str) -> String {
    let first = source.lines().next().unwrap_or_default();
    let count = |s: &char| first.matches(*s).count();
    let separator = [',', ';', '\t'].into_iter().max_by_key(count);
    let rows = separator
        .filter(|s| first.contains(*s))
        .and_then(|s| records(source, s));
    let regular = |rows: &Vec<Vec<String>>| {
        let columns = rows.first().map_or(0, Vec::len);
        columns > 1 && rows.len() > 1 && rows.iter().all(|r| r.len() == columns)
    };
    let Some(rows) = rows.filter(regular) else {
        return text(source);
    };
    // Names of columns are words, not values.
    let is_name = |f: &String| {
        let f = f.trim();
        !f.is_empty() && !f.starts_with(|c: char| c.is_ascii_digit() || c == '-')
    };
    let names = rows.first().is_some_and(|r| r.iter().all(is_name));
    let mut body = String::from("<table>");
    for (i, row) in rows.iter().enumerate() {
        let cell = if names && i == 0 { "th" } else { "td" };
        body.push_str("<tr>");
        for field in row {
            body.push_str(&format!("<{cell}>"));
            linked(&mut body, field.trim());
        }
    }
    body.push_str("</table>");
    page("", &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_become_a_table() {
        let t = table("thing,price\r\n\"clock, red\",\"4 \"\"new\"\"\"\r\nlamp,<b>7</b>\r\n");
        assert!(
            t.contains("<tr><th>thing<th>price<tr><td>clock, red<td>4 &quot;new&quot;"),
            "{t}"
        );
        assert!(t.contains("<td>lamp<td>&lt;b&gt;7&lt;/b&gt;"), "{t}");
        // Semicolons, where the comma is in the numbers; and no names.
        let t = table("Ding;Preis\nUhr;5,50\n");
        assert!(t.contains("<td>Uhr<td>5,50"), "{t}");
        let t = table("1\t2\n3\t4");
        assert!(t.contains("<tr><td>1<td>2<tr><td>3<td>4"), "{t}");
    }

    #[test]
    fn what_is_no_table_stays_text() {
        let long = "a,b\n".repeat(MAX_CELLS);
        for s in [
            "",
            "a",
            "a,b",
            "a,b\n1,2,3\n",
            "a,b\n\"1,2\n",
            "one\ntwo",
            &long,
        ] {
            let t = table(s);
            assert!(t.contains("<pre>") && !t.contains("<table>"), "{t:.200}");
        }
    }
}
