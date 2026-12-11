//! Document writers (.docx / .xlsx / .pptx / HTML) for Tasks.
//!
//! Clean-room Rust port of the dependency-free OOXML writers in
//! `~/agentic-browser-v2/agentic/ooxml/` (same owner's earlier app),
//! following the same OOXML part structures. The design rule carries
//! over: the model supplies knowledge (markdown), code supplies
//! structure (typed cells, slide layouts, valid packages).
//! ZIP output is hand-rolled (stored, no compression) so there are no
//! new dependencies.

const XML_DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
const NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

// ---------- text helpers (ported from agentic/text.py) ----------

pub fn xml_text(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .filter(|c| {
            let n = *c as u32;
            !(n <= 0x08
                || n == 0x0B
                || n == 0x0C
                || (0x0E..=0x1F).contains(&n)
                || (0x7F..=0x9F).contains(&n))
        })
        .collect();
    cleaned
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn strip_markdown_inline(s: &str) -> String {
    let mut t = s.replace("**", "").replace('`', "");
    // single * emphasis markers
    t = t.replace('*', "");
    let t = t.trim_start_matches('#').trim_start().to_string();
    collapse_ws(&t)
}

pub fn normalize_newlines(s: &str) -> String {
    let lines: Vec<String> = s
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(|l| l.trim_end().to_string())
        .collect();
    let mut out = lines.join("\n");
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    out.trim().to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading { level: usize, text: String },
    Bullet { text: String },
    Paragraph { text: String },
}

/// Split markdown-ish text into headings/bullets/paragraphs (ported
/// from `document_blocks` in agentic/text.py).
pub fn document_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    for raw in normalize_newlines(text).split('\n') {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let hashes = line.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
            blocks.push(Block::Heading {
                level: hashes,
                text: strip_markdown_inline(line[hashes..].trim()),
            });
            continue;
        }
        let bullet = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("• "));
        if let Some(b) = bullet {
            blocks.push(Block::Bullet {
                text: strip_markdown_inline(b),
            });
            continue;
        }
        // numbered list "1. text" / "2) text"
        let numbered: Option<String> = {
            let mut digits = String::new();
            for c in line.chars() {
                if c.is_ascii_digit() && digits.len() < 3 {
                    digits.push(c);
                } else {
                    break;
                }
            }
            if !digits.is_empty() {
                let rest = &line[digits.len()..];
                rest.strip_prefix(". ")
                    .or_else(|| rest.strip_prefix(") "))
                    .map(|s| s.to_string())
            } else {
                None
            }
        };
        if let Some(n) = numbered {
            blocks.push(Block::Bullet {
                text: strip_markdown_inline(&n),
            });
            continue;
        }
        let cleaned = strip_markdown_inline(line);
        if !cleaned.is_empty() {
            blocks.push(Block::Paragraph { text: cleaned });
        }
    }
    if blocks.is_empty() {
        let t = strip_markdown_inline(text);
        if !t.is_empty() {
            blocks.push(Block::Paragraph { text: t });
        }
    }
    blocks
}

pub fn wrap_lines(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in text.lines().chain(std::iter::once("")) {
        let collapsed = collapse_ws(raw);
        let mut current = String::new();
        for word in collapsed.split(' ') {
            if word.is_empty() {
                continue;
            }
            if current.len() + word.len() + 1 > width && !current.is_empty() {
                lines.push(current);
                current = word.to_string();
            } else if current.is_empty() {
                current = word.to_string();
            } else {
                current = format!("{current} {word}");
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

pub fn slugify(s: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "task-output".to_string()
    } else {
        slug
    }
}

// ---------- ZIP (stored) writer ----------

/// Standard reflected CRC32 (IEEE), used for ZIP entries.
fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB88320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

pub fn zip_store(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in entries {
        let crc = crc32_ieee(data);
        let offset = out.len() as u32;
        let name_b = name.as_bytes();
        // local file header
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 filename flag
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0x21u16.to_le_bytes()); // mod date 1980-01-01
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_b);
        out.extend_from_slice(data);
        // central directory entry
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0x21u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_b);
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

pub fn zip_store_owned(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let refs: Vec<(&str, Vec<u8>)> = entries
        .iter()
        .map(|(n, d)| (n.as_str(), d.clone()))
        .collect();
    zip_store(&refs)
}

fn relationships(entries: &[(&str, &str, &str)]) -> String {
    let rels: String = entries
        .iter()
        .map(|(id, ty, target)| {
            format!("<Relationship Id=\"{id}\" Type=\"{ty}\" Target=\"{target}\"/>")
        })
        .collect();
    format!("{XML_DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{rels}</Relationships>")
}

const OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const STYLES_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
const NUMBERING_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering";
const WORKSHEET_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
const SLIDE_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide";
const SLIDE_MASTER_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster";
const SLIDE_LAYOUT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout";
const THEME_REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";

// ---------- DOCX ----------

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

pub fn write_docx(title: &str, content: &str) -> Vec<u8> {
    let ct = format!(
        "{XML_DECL}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
         <Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
         <Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/>\
         </Types>"
    );
    zip_store(&[
        ("[Content_Types].xml", ct.into_bytes()),
        (
            "_rels/.rels",
            relationships(&[("rId1", OFFICE_DOCUMENT, "word/document.xml")]).into_bytes(),
        ),
        (
            "word/_rels/document.xml.rels",
            relationships(&[
                ("rId1", STYLES_REL, "styles.xml"),
                ("rId2", NUMBERING_REL, "numbering.xml"),
            ])
            .into_bytes(),
        ),
        (
            "word/document.xml",
            docx_document_xml(title, content).into_bytes(),
        ),
        ("word/styles.xml", docx_styles_xml().into_bytes()),
        ("word/numbering.xml", docx_numbering_xml().into_bytes()),
    ])
}

fn docx_paragraph(text: &str, style: &str, bullet: bool) -> String {
    let mut props = format!("<w:pPr><w:pStyle w:val=\"{style}\"/>");
    if bullet {
        props.push_str("<w:numPr><w:ilvl w:val=\"0\"/><w:numId w:val=\"1\"/></w:numPr>");
    }
    props.push_str("</w:pPr>");
    format!(
        "<w:p>{props}<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
        xml_text(text)
    )
}

fn docx_document_xml(title: &str, content: &str) -> String {
    let mut body = docx_paragraph(title, "Title", false);
    for block in document_blocks(content) {
        match block {
            Block::Heading { level, text } => {
                body.push_str(&docx_paragraph(
                    &text,
                    if level <= 2 { "Heading1" } else { "Heading2" },
                    false,
                ));
            }
            Block::Bullet { text } => body.push_str(&docx_paragraph(&text, "ListParagraph", true)),
            Block::Paragraph { text } => body.push_str(&docx_paragraph(&text, "Normal", false)),
        }
    }
    format!(
        "{XML_DECL}<w:document xmlns:w=\"{W_NS}\"><w:body>{body}\
         <w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/>\
         <w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"
    )
}

fn docx_styles_xml() -> String {
    format!(
        "{XML_DECL}<w:styles xmlns:w=\"{W_NS}\">\
         <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"160\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/><w:sz w:val=\"22\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Title\"><w:name w:val=\"Title\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr><w:spacing w:after=\"240\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/><w:b/><w:color w:val=\"17201B\"/><w:sz w:val=\"42\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"280\" w:after=\"120\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/><w:b/><w:color w:val=\"0F7F6F\"/><w:sz w:val=\"30\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Heading2\"><w:name w:val=\"heading 2\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"220\" w:after=\"100\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/><w:b/><w:color w:val=\"314F8F\"/><w:sz w:val=\"25\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:ind w:left=\"720\" w:hanging=\"360\"/></w:pPr><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/><w:sz w:val=\"22\"/></w:rPr></w:style>\
         </w:styles>"
    )
}

fn docx_numbering_xml() -> String {
    format!(
        "{XML_DECL}<w:numbering xmlns:w=\"{W_NS}\"><w:abstractNum w:abstractNumId=\"0\">\
         <w:multiLevelType w:val=\"hybridMultilevel\"/><w:lvl w:ilvl=\"0\"><w:start w:val=\"1\"/>\
         <w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"&#8226;\"/><w:lvlJc w:val=\"left\"/>\
         <w:pPr><w:tabs><w:tab w:val=\"num\" w:pos=\"720\"/></w:tabs>\
         <w:ind w:left=\"720\" w:hanging=\"360\"/></w:pPr>\
         <w:rPr><w:rFonts w:ascii=\"Symbol\" w:hAnsi=\"Symbol\" w:hint=\"default\"/></w:rPr>\
         </w:lvl></w:abstractNum><w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num></w:numbering>"
    )
}

// ---------- XLSX ----------

const S_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

pub fn column_ref(mut index: u64) -> String {
    let mut refr = String::new();
    while index > 0 {
        let rem = ((index - 1) % 26) as u8;
        refr.insert(0, (b'A' + rem) as char);
        index = (index - 1) / 26;
    }
    refr
}

fn has_leading_zero(text: &str) -> bool {
    let t = text.trim();
    let b = t.as_bytes();
    b.len() > 1 && b[0] == b'0' && b[1] != b'.'
}

fn as_number(text: &str) -> Option<f64> {
    let mut cleaned: String = text
        .trim()
        .chars()
        .filter(|c| !matches!(c, ',' | '$' | '%'))
        .collect();
    if cleaned.starts_with('(') && cleaned.ends_with(')') {
        cleaned = format!("-{}", &cleaned[1..cleaned.len() - 1]);
    }
    if cleaned.is_empty() || cleaned == "-" || cleaned == "." {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

fn xlsx_cell_xml(rref: &str, value: &str, header: bool) -> String {
    if header {
        return format!(
            "<c r=\"{rref}\" s=\"1\" t=\"inlineStr\"><is><t>{}</t></is></c>",
            xml_text(value)
        );
    }
    if let Some(formula) = value.strip_prefix('=') {
        return format!("<c r=\"{rref}\" s=\"4\"><f>{}</f></c>", xml_text(formula));
    }
    if !has_leading_zero(value) {
        if let Some(n) = as_number(value) {
            let style = if value.contains('$') {
                5
            } else if value.contains('%') {
                6
            } else if n.fract() == 0.0 {
                3
            } else {
                4
            };
            let num = if n.fract() == 0.0 && n.abs() < 1e15 {
                format!("{}", n as i64)
            } else {
                format!("{n}")
            };
            return format!("<c r=\"{rref}\" s=\"{style}\"><v>{num}</v></c>");
        }
    }
    format!(
        "<c r=\"{rref}\" s=\"2\" t=\"inlineStr\"><is><t>{}</t></is></c>",
        xml_text(value)
    )
}

pub fn write_xlsx(headers: &[String], rows: &[Vec<String>], sheet_name: &str) -> Vec<u8> {
    let headers: Vec<String> = if headers.is_empty() {
        vec!["Value".to_string()]
    } else {
        headers.to_vec()
    };
    let widths: String = headers
        .iter()
        .enumerate()
        .map(|(i, h)| {
            let mut longest = h.chars().count();
            for row in rows.iter().take(200) {
                if let Some(v) = row.get(i) {
                    longest = longest.max(v.chars().count());
                }
            }
            let w = (longest + 3).clamp(9, 46);
            format!(
                "<col min=\"{}\" max=\"{}\" width=\"{}\" customWidth=\"1\"/>",
                i + 1,
                i + 1,
                w
            )
        })
        .collect();
    let mut body = String::new();
    let header_cells: String = headers
        .iter()
        .enumerate()
        .map(|(i, h)| xlsx_cell_xml(&format!("{}{}", column_ref((i + 1) as u64), 1), h, true))
        .collect();
    body.push_str(&format!(
        "<row r=\"1\" ht=\"22\" customHeight=\"1\">{header_cells}</row>"
    ));
    for (ri, row) in rows.iter().enumerate() {
        let r = ri + 2;
        let cells: String = row
            .iter()
            .enumerate()
            .map(|(ci, v)| {
                xlsx_cell_xml(&format!("{}{}", column_ref((ci + 1) as u64), r), v, false)
            })
            .collect();
        body.push_str(&format!("<row r=\"{r}\">{cells}</row>"));
    }
    let last = format!("{}{}", column_ref(headers.len() as u64), rows.len() + 1);
    let sheet = format!(
        "{XML_DECL}<worksheet xmlns=\"{S_NS}\" xmlns:r=\"{NS}\">\
         <dimension ref=\"A1:{last}\"/>\
         <sheetViews><sheetView workbookViewId=\"0\">\
         <pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/>\
         </sheetView></sheetViews>\
         <sheetFormatPr defaultRowHeight=\"15\"/><cols>{widths}</cols>\
         <sheetData>{body}</sheetData>\
         <autoFilter ref=\"A1:{last}\"/></worksheet>"
    );
    let clean_name: String = sheet_name
        .chars()
        .filter(|c| !"[]:*?/\\'\"".contains(*c))
        .take(31)
        .collect();
    let sheet_name = if clean_name.is_empty() {
        "Sheet1".to_string()
    } else {
        clean_name
    };
    let workbook = format!(
        "{XML_DECL}<workbook xmlns=\"{S_NS}\" xmlns:r=\"{NS}\"><sheets>\
         <sheet name=\"{}\" sheetId=\"1\" r:id=\"rId1\"/></sheets>\
         <calcPr fullCalcOnLoad=\"1\"/></workbook>",
        xml_text(&sheet_name)
    );
    let ct = format!(
        "{XML_DECL}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>\
         </Types>"
    );
    zip_store(&[
        ("[Content_Types].xml", ct.into_bytes()),
        (
            "_rels/.rels",
            relationships(&[("rId1", OFFICE_DOCUMENT, "xl/workbook.xml")]).into_bytes(),
        ),
        ("xl/workbook.xml", workbook.into_bytes()),
        (
            "xl/_rels/workbook.xml.rels",
            relationships(&[
                ("rId1", WORKSHEET_REL, "worksheets/sheet1.xml"),
                ("rId2", STYLES_REL, "styles.xml"),
            ])
            .into_bytes(),
        ),
        ("xl/styles.xml", xlsx_styles_xml().into_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.into_bytes()),
    ])
}

fn xlsx_styles_xml() -> String {
    format!(
        "{XML_DECL}<styleSheet xmlns=\"{S_NS}\">\
         <numFmts count=\"1\"><numFmt numFmtId=\"164\" formatCode=\"&quot;$&quot;#,##0.00\"/></numFmts>\
         <fonts count=\"2\">\
         <font><sz val=\"11\"/><name val=\"Arial\"/></font>\
         <font><b/><sz val=\"11\"/><color rgb=\"FFFFFFFF\"/><name val=\"Arial\"/></font>\
         </fonts>\
         <fills count=\"3\">\
         <fill><patternFill patternType=\"none\"/></fill>\
         <fill><patternFill patternType=\"gray125\"/></fill>\
         <fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF0F7F6F\"/><bgColor indexed=\"64\"/></patternFill></fill>\
         </fills>\
         <borders count=\"1\"><border/></borders>\
         <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
         <cellXfs count=\"8\">\
         <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"0\" fontId=\"1\" fillId=\"2\" borderId=\"0\" xfId=\"0\" applyFont=\"1\" applyFill=\"1\" applyAlignment=\"1\"><alignment vertical=\"center\"/></xf>\
         <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"3\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>\
         <xf numFmtId=\"4\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>\
         <xf numFmtId=\"164\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>\
         <xf numFmtId=\"10\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>\
         <xf numFmtId=\"14\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>\
         </cellXfs>\
         <cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>\
         </styleSheet>"
    )
}

// ---------- PPTX ----------

const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
// ST_SlideSizeType: only these enum values are valid; "wide" is not one
// (PowerPoint repair-dialog lesson carried over from agentic-browser-v2).
const SLIDE_SIZE_TYPE: &str = "screen16x9";

fn pptx_para(text: &str, size: u32, bold: bool) -> String {
    format!(
        "<a:p><a:pPr marL=\"0\" indent=\"0\" algn=\"l\"><a:spcAft><a:spcPts val=\"600\"/></a:spcAft><a:buNone/></a:pPr>\
         <a:r><a:rPr lang=\"en-US\" sz=\"{}\" b=\"{}\" dirty=\"0\">\
         <a:solidFill><a:srgbClr val=\"17201B\"/></a:solidFill>\
         <a:latin typeface=\"Arial\"/></a:rPr><a:t>{}</a:t></a:r></a:p>",
        size * 100,
        if bold { 1 } else { 0 },
        xml_text(text)
    )
}

fn pptx_textbox(id: u32, x: i64, y: i64, cx: i64, cy: i64, paras: &[String]) -> String {
    let body: String = paras.iter().map(|p| p.as_str()).collect();
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Text {id}\"/>\
         <p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr>\
         <p:spPr><a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>\
         <p:txBody><a:bodyPr wrap=\"square\" anchor=\"t\"><a:normAutofit/></a:bodyPr>\
         <a:lstStyle/>{body}</p:txBody></p:sp>"
    )
}

pub fn write_pptx(slides: &[(String, String)]) -> Vec<u8> {
    let slides: Vec<(String, String)> = if slides.is_empty() {
        vec![("Untitled".into(), String::new())]
    } else {
        slides.to_vec()
    };
    let count = slides.len();
    let mut slide_overrides = String::new();
    for i in 1..=count {
        slide_overrides.push_str(&format!(
            "<Override PartName=\"/ppt/slides/slide{i}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        ));
    }
    let ct = format!(
        "{XML_DECL}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
         <Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
         {slide_overrides}</Types>"
    );
    let slide_ids: String = (1..=count)
        .map(|i| format!("<p:sldId id=\"{}\" r:id=\"rId{i}\"/>", 255 + i))
        .collect();
    let presentation = format!(
        "{XML_DECL}<p:presentation xmlns:a=\"{A_NS}\" xmlns:r=\"{NS}\" xmlns:p=\"{P_NS}\">\
         <p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId{}\"/></p:sldMasterIdLst>\
         <p:sldIdLst>{slide_ids}</p:sldIdLst>\
         <p:sldSz cx=\"12192000\" cy=\"6858000\" type=\"{SLIDE_SIZE_TYPE}\"/>\
         <p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>",
        count + 1
    );
    let pres_rels: Vec<(String, String, String)> = (1..=count)
        .map(|i| {
            (
                format!("rId{i}"),
                SLIDE_REL.to_string(),
                format!("slides/slide{i}.xml"),
            )
        })
        .chain(std::iter::once((
            format!("rId{}", count + 1),
            SLIDE_MASTER_REL.to_string(),
            "slideMasters/slideMaster1.xml".to_string(),
        )))
        .collect();
    let pres_rels_refs: Vec<(&str, &str, &str)> = pres_rels
        .iter()
        .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
        .collect();
    let entries: Vec<(&str, Vec<u8>)> = vec![
        ("[Content_Types].xml", ct.into_bytes()),
        (
            "_rels/.rels",
            relationships(&[("rId1", OFFICE_DOCUMENT, "ppt/presentation.xml")]).into_bytes(),
        ),
        ("ppt/presentation.xml", presentation.into_bytes()),
        (
            "ppt/_rels/presentation.xml.rels",
            relationships(&pres_rels_refs).into_bytes(),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml",
            pptx_master_xml().into_bytes(),
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            relationships(&[
                ("rId1", SLIDE_LAYOUT_REL, "../slideLayouts/slideLayout1.xml"),
                ("rId2", THEME_REL, "../theme/theme1.xml"),
            ])
            .into_bytes(),
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml",
            pptx_layout_xml().into_bytes(),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            relationships(&[("rId1", SLIDE_MASTER_REL, "../slideMasters/slideMaster1.xml")])
                .into_bytes(),
        ),
        ("ppt/theme/theme1.xml", pptx_theme_xml().into_bytes()),
    ];
    let owned: Vec<(String, Vec<u8>)> = entries
        .iter()
        .map(|(n, d)| (n.to_string(), d.clone()))
        .collect();
    let mut owned = owned;
    for (idx, (title, body)) in slides.iter().enumerate() {
        let xml = pptx_slide_xml(title, body);
        owned.push((format!("ppt/slides/slide{}.xml", idx + 1), xml.into_bytes()));
        owned.push((
            format!("ppt/slides/_rels/slide{}.xml.rels", idx + 1),
            relationships(&[("rId1", SLIDE_LAYOUT_REL, "../slideLayouts/slideLayout1.xml")])
                .into_bytes(),
        ));
    }
    zip_store_owned(&owned)
}

fn pptx_slide_xml(title: &str, body: &str) -> String {
    let title_box = pptx_textbox(
        2,
        650000,
        500000,
        10900000,
        900000,
        &[pptx_para(title, 36, true)],
    );
    let paras: Vec<String> = wrap_lines(body, 76)
        .iter()
        .map(|l| pptx_para(l, 21, false))
        .collect();
    let body_box = pptx_textbox(3, 900000, 1650000, 10300000, 4100000, &paras);
    format!(
        "{XML_DECL}<p:sld xmlns:a=\"{A_NS}\" xmlns:r=\"{NS}\" xmlns:p=\"{P_NS}\"><p:cSld><p:spTree>\
         <p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>\
         {title_box}{body_box}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    )
}

fn pptx_master_xml() -> String {
    format!(
        "{XML_DECL}<p:sldMaster xmlns:a=\"{A_NS}\" xmlns:r=\"{NS}\" xmlns:p=\"{P_NS}\"><p:cSld><p:spTree>\
         <p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>\
         </p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" \
         accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" \
         accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
         <p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst>\
         <p:txStyles/></p:sldMaster>"
    )
}

fn pptx_layout_xml() -> String {
    format!(
        "{XML_DECL}<p:sldLayout xmlns:a=\"{A_NS}\" xmlns:r=\"{NS}\" xmlns:p=\"{P_NS}\" type=\"blank\">\
         <p:cSld name=\"Blank\"><p:spTree>\
         <p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>\
         </p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"
    )
}

fn pptx_theme_xml() -> String {
    let scheme = "<a:dk1><a:srgbClr val=\"17201B\"/></a:dk1><a:lt1><a:srgbClr val=\"FFFFFF\"/></a:lt1>\
        <a:dk2><a:srgbClr val=\"314F8F\"/></a:dk2><a:lt2><a:srgbClr val=\"F7F6F0\"/></a:lt2>\
        <a:accent1><a:srgbClr val=\"0F7F6F\"/></a:accent1><a:accent2><a:srgbClr val=\"B44E36\"/></a:accent2>\
        <a:accent3><a:srgbClr val=\"F1C84B\"/></a:accent3><a:accent4><a:srgbClr val=\"314F8F\"/></a:accent4>\
        <a:accent5><a:srgbClr val=\"80C7BD\"/></a:accent5><a:accent6><a:srgbClr val=\"D8E98A\"/></a:accent6>\
        <a:hlink><a:srgbClr val=\"0F7F6F\"/></a:hlink><a:folHlink><a:srgbClr val=\"5C6861\"/></a:folHlink>";
    let solid = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let fill_lst = format!("<a:fillStyleLst>{solid}{solid}{solid}</a:fillStyleLst>");
    let ln = format!("<a:ln>{solid}</a:ln>");
    let ln_lst = format!("<a:lnStyleLst>{ln}{ln}{ln}</a:lnStyleLst>");
    let eff = "<a:effectStyle><a:effectLst/></a:effectStyle>";
    let eff_lst = format!("<a:effectStyleLst>{eff}{eff}{eff}</a:effectStyleLst>");
    let bg_lst = format!("<a:bgFillStyleLst>{solid}{solid}{solid}</a:bgFillStyleLst>");
    format!(
        "{XML_DECL}<a:theme xmlns:a=\"{A_NS}\" name=\"MCPrs\"><a:themeElements>\
         <a:clrScheme name=\"MCPrs\">{scheme}</a:clrScheme>\
         <a:fontScheme name=\"MCPrs\"><a:majorFont><a:latin typeface=\"Arial\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont>\
         <a:minorFont><a:latin typeface=\"Arial\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>         <a:fmtScheme name=\"MCPrs\">{fill_lst}{ln_lst}{eff_lst}{bg_lst}</a:fmtScheme></a:themeElements></a:theme>"
    )
}

// ---------- markdown tables + HTML ----------

pub fn markdown_table_rows(md: &str) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in md.lines() {
        let t = line.trim();
        if !t.starts_with('|') || !t[1..].contains('|') {
            continue;
        }
        let cells: Vec<String> = t
            .trim_matches('|')
            .split('|')
            .map(|c| c.trim().to_string())
            .collect();
        let is_separator = cells
            .iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')));
        if is_separator {
            continue;
        }
        rows.push(cells);
    }
    rows
}

fn inline_html(s: &str) -> String {
    let mut t = html_escape(s);
    // **bold**, then `code`, then *italic* — simple, order-safe enough
    // for model output (already escaped text, markers unaffected).
    let mut out = String::new();
    let mut rest = t.as_str();
    while let Some(start) = rest.find("**") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("**") {
            Some(end) => {
                out.push_str("<strong>");
                out.push_str(&after[..end]);
                out.push_str("</strong>");
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    t = out;
    t = t.replace('`', "");
    t
}

pub fn markdown_to_html(title: &str, md: &str) -> String {
    let mut body = String::new();
    let mut in_list = false;
    let mut in_code = false;
    let mut in_table = false;
    let close_list = |body: &mut String, in_list: &mut bool| {
        if *in_list {
            body.push_str("</ul>");
            *in_list = false;
        }
    };
    for raw in md.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_code {
                body.push_str("</code></pre>");
                in_code = false;
            } else {
                close_list(&mut body, &mut in_list);
                body.push_str("<pre><code>");
                in_code = true;
            }
            continue;
        }
        if in_code {
            body.push_str(&html_escape(line));
            body.push('\n');
            continue;
        }
        if trimmed.starts_with('|') && trimmed[1..].contains('|') {
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|c| c.trim().to_string())
                .collect();
            if cells
                .iter()
                .all(|c| !c.is_empty() && c.chars().all(|ch| matches!(ch, '-' | ':' | ' ')))
            {
                continue;
            }
            if !in_table {
                close_list(&mut body, &mut in_list);
                body.push_str("<table>");
                in_table = true;
                body.push_str("<tr>");
                for c in &cells {
                    body.push_str(&format!("<th>{}</th>", inline_html(c)));
                }
                body.push_str("</tr>");
            } else {
                body.push_str("<tr>");
                for c in &cells {
                    body.push_str(&format!("<td>{}</td>", inline_html(c)));
                }
                body.push_str("</tr>");
            }
            continue;
        }
        if in_table {
            body.push_str("</table>");
            in_table = false;
        }
        if trimmed.is_empty() {
            close_list(&mut body, &mut in_list);
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            close_list(&mut body, &mut in_list);
            let lvl = hashes.min(3);
            body.push_str(&format!(
                "<h{lvl}>{}</h{lvl}>",
                inline_html(trimmed[hashes..].trim())
            ));
            continue;
        }
        let bullet = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "));
        if let Some(b) = bullet {
            if !in_list {
                body.push_str("<ul>");
                in_list = true;
            }
            body.push_str(&format!("<li>{}</li>", inline_html(b)));
            continue;
        }
        close_list(&mut body, &mut in_list);
        body.push_str(&format!("<p>{}</p>", inline_html(trimmed)));
    }
    if in_code {
        body.push_str("</code></pre>");
    }
    if in_table {
        body.push_str("</table>");
    }
    close_list(&mut body, &mut in_list);
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title>\
         <style>body{{font-family:-apple-system,Arial,sans-serif;max-width:760px;margin:40px auto;padding:0 20px;line-height:1.55;color:#17201B}}\
         h1{{color:#0F7F6F}}h2{{color:#314F8F}}table{{border-collapse:collapse}}th,td{{border:1px solid #999;padding:4px 10px}}\
         pre{{background:#f4f4f4;padding:12px;overflow-x:auto}}code{{background:#f4f4f4;padding:1px 4px}}pre code{{background:none;padding:0}}</style>\
         </head><body><h1>{}</h1>{}</body></html>",
        html_escape(title),
        html_escape(title),
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_names(data: &[u8]) -> Vec<String> {
        // crude local-header scan for tests
        let mut names = Vec::new();
        let mut i = 0;
        while i + 30 <= data.len() {
            if data[i..i + 4] != [0x50, 0x4b, 0x03, 0x04] {
                break;
            }
            let nlen = u16::from_le_bytes([data[i + 26], data[i + 27]]) as usize;
            let elen = u16::from_le_bytes([data[i + 28], data[i + 29]]) as usize;
            let clen = u32::from_le_bytes([data[i + 18], data[i + 19], data[i + 20], data[i + 21]])
                as usize;
            names.push(String::from_utf8_lossy(&data[i + 30..i + 30 + nlen]).to_string());
            i += 30 + nlen + elen + clen;
        }
        names
    }

    #[test]
    fn crc32_ieee_known_vector() {
        assert_eq!(crc32_ieee(b"123456789"), 0xCBF43926);
    }

    #[test]
    fn zip_store_roundtrip_names() {
        let z = zip_store(&[
            ("a.txt", b"hello".to_vec()),
            ("dir/b.xml", b"<x/>".to_vec()),
        ]);
        assert_eq!(
            zip_names(&z),
            vec!["a.txt".to_string(), "dir/b.xml".to_string()]
        );
        assert!(z.windows(4).any(|w| w == [0x50, 0x4b, 0x05, 0x06]));
    }

    #[test]
    fn docx_has_document_and_styles() {
        let z = write_docx("My Title", "# Head\n\n- one\n- two\n\nPara text.");
        let names = zip_names(&z);
        assert!(
            names.contains(&"word/document.xml".to_string()),
            "{names:?}"
        );
        assert!(names.contains(&"[Content_Types].xml".to_string()));
        let body = String::from_utf8_lossy(&z).to_string();
        assert!(body.contains("Heading1") && body.contains("ListParagraph"));
    }

    #[test]
    fn xlsx_typed_cells_and_formulas() {
        let headers = vec!["Item".to_string(), "Qty".to_string(), "Price".to_string()];
        let rows = vec![
            vec!["Widget".into(), "3".into(), "$1,234.50".into()],
            vec!["08701".into(), "=SUM(B2:B2)".into(), "10%".into()],
        ];
        let z = write_xlsx(&headers, &rows, "Sheet1");
        let names = zip_names(&z);
        assert!(
            names.contains(&"xl/worksheets/sheet1.xml".to_string()),
            "{names:?}"
        );
        let xml = String::from_utf8_lossy(&z).to_string();
        assert!(xml.contains("<f>SUM(B2:B2)</f>"), "formula cell");
        assert!(xml.contains("1234.5"), "money parsed to number");
        assert!(xml.contains("08701"), "leading zero kept as text");
        assert_eq!(column_ref(27), "AA");
        assert_eq!(column_ref(1), "A");
    }

    #[test]
    fn pptx_has_slides_and_valid_size_type() {
        let z = write_pptx(&[("Deck Title".into(), "first line\nsecond line".into())]);
        let names = zip_names(&z);
        assert!(
            names.contains(&"ppt/slides/slide1.xml".to_string()),
            "{names:?}"
        );
        assert!(names.contains(&"ppt/presentation.xml".to_string()));
        let xml = String::from_utf8_lossy(&z).to_string();
        assert!(xml.contains("screen16x9"));
        assert!(!xml.contains("type=\"wide\""));
        // Regression: theme effectStyleLst must nest/close correctly
        // (a mismatched tag here makes PowerPoint reject the deck).
        assert!(
            xml.contains(
                "<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>"
            ),
            "theme effectStyleLst nesting"
        );
    }

    #[test]
    fn html_renders_blocks_and_tables() {
        let html = markdown_to_html(
            "T <x>",
            "# Head\n\n- a\n- b\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n**bold** para",
        );
        assert!(html.contains("<h1>Head</h1>"), "{html}");
        assert!(html.contains("<li>a</li>"));
        assert!(html.contains("<th>A</th>") && html.contains("<td>2</td>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("T &lt;x&gt;"));
    }

    #[test]
    fn blocks_and_tables_parse() {
        let blocks = document_blocks("# H1\n\n## H2\n\n1. first\nplain");
        assert_eq!(blocks.len(), 4);
        let rows = markdown_table_rows("| A | B |\n|---|---|\n| 1 | 2 |");
        assert_eq!(
            rows,
            vec![
                vec!["A".to_string(), "B".into()],
                vec!["1".into(), "2".into()]
            ]
        );
    }
}
