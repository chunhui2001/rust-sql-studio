//! Minimal XLSX (Office Open XML) writer for result-grid export.

use std::io::{Cursor, Write};

use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::models::CellValue;

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

const WORKBOOK: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;

const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="1"><font><sz val="11"/><name val="Calibri"/></font></fonts>
  <fills count="1"><fill><patternFill patternType="none"/></fill></fills>
  <borders count="1"><border/></borders>
  <cellStyleXfs count="1"><xf/></cellStyleXfs>
  <cellXfs count="1"><xf xfId="0"/></cellXfs>
</styleSheet>"#;

/// Build an `.xlsx` buffer: header row then data rows (same visible columns as CSV).
pub fn write_xlsx(headers: &[&str], rows: &[Vec<&CellValue>]) -> Result<Vec<u8>, String> {
    let sheet = sheet_xml(headers, rows);
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        write_part(&mut zip, "[Content_Types].xml", CONTENT_TYPES, opts)?;
        write_part(&mut zip, "_rels/.rels", ROOT_RELS, opts)?;
        write_part(&mut zip, "xl/workbook.xml", WORKBOOK, opts)?;
        write_part(&mut zip, "xl/_rels/workbook.xml.rels", WORKBOOK_RELS, opts)?;
        write_part(&mut zip, "xl/styles.xml", STYLES, opts)?;
        write_part(&mut zip, "xl/worksheets/sheet1.xml", &sheet, opts)?;
        zip.finish().map_err(|e| e.to_string())?;
    }
    Ok(cursor.into_inner())
}

fn write_part(
    zip: &mut zip::ZipWriter<&mut Cursor<Vec<u8>>>,
    name: &str,
    body: &str,
    opts: SimpleFileOptions,
) -> Result<(), String> {
    zip.start_file(name, opts).map_err(|e| e.to_string())?;
    zip.write_all(body.as_bytes()).map_err(|e| e.to_string())
}

fn sheet_xml(headers: &[&str], rows: &[Vec<&CellValue>]) -> String {
    let mut out = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
"#,
    );
    out.push_str(&row_xml(1, headers.iter().map(|h| CellRef::Text(h))));
    for (i, row) in rows.iter().enumerate() {
        let excel_row = (i + 2) as u32;
        out.push_str(&row_xml(
            excel_row,
            row.iter().map(|cell| match cell {
                CellValue::Null => CellRef::Empty,
                CellValue::Int(v) => CellRef::Int(*v),
                CellValue::Float(v) => CellRef::Float(*v),
                CellValue::Text(v) => CellRef::Text(v.as_str()),
            }),
        ));
    }
    out.push_str("  </sheetData>\n</worksheet>");
    out
}

enum CellRef<'a> {
    Empty,
    Int(i64),
    Float(f64),
    Text(&'a str),
}

fn row_xml<'a>(row_num: u32, cells: impl IntoIterator<Item = CellRef<'a>>) -> String {
    let mut out = format!("    <row r=\"{row_num}\">\n");
    for (col, cell) in cells.into_iter().enumerate() {
        let r = format!("{}{row_num}", col_name(col as u32));
        match cell {
            CellRef::Empty => {}
            CellRef::Int(v) => {
                out.push_str(&format!("      <c r=\"{r}\"><v>{v}</v></c>\n"));
            }
            CellRef::Float(v) => {
                out.push_str(&format!("      <c r=\"{r}\"><v>{v}</v></c>\n"));
            }
            CellRef::Text(text) => {
                out.push_str(&format!(
                    "      <c r=\"{r}\" t=\"inlineStr\"><is><t>{}</t></is></c>\n",
                    xml_escape(text)
                ));
            }
        }
    }
    out.push_str("    </row>\n");
    out
}

fn col_name(mut col: u32) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, char::from(b'A' + (col % 26) as u8));
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    s
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{col_name, write_xlsx, xml_escape};
    use crate::models::CellValue;

    #[test]
    fn column_letters() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
    }

    #[test]
    fn escapes_xml() {
        assert_eq!(xml_escape("a<b&c"), "a&lt;b&amp;c");
    }

    #[test]
    fn write_xlsx_produces_zip_header() {
        let a = CellValue::Int(1);
        let b = CellValue::Text("hi".into());
        let row = vec![&a, &b];
        let bytes = write_xlsx(&["id", "name"], &[row]).unwrap();
        assert!(bytes.starts_with(b"PK"));
        assert!(bytes.len() > 100);
    }
}
