//! Documents and media: docx, pptx, xlsx, images, audio/video, and new downloads.
//!
//! Word, PowerPoint and Excel files are zip packages of XML parts, written here directly
//! (the smallest set of parts each program needs). Every output is a new file; nothing
//! existing is ever overwritten.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use serde_json::{json, Value};

use super::exec::{run, which};
use super::files::write_risk;
use super::paths::resolve_path;
use super::{arg_bool, arg_i64, arg_str, schema, Assessment, Registry, Tool};
use crate::events::EventBus;
use crate::permissions::Risk;

static ARABIC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\x{0600}-\x{06FF}]").unwrap());
const IMAGE_FORMATS: &[&str] = &[".png", ".jpg", ".jpeg", ".webp", ".bmp"];
const MEDIA_SUFFIXES: &[&str] = &[".flac", ".gif", ".m4a", ".mkv", ".mov", ".mp3", ".mp4", ".ogg", ".opus", ".wav", ".webm"];
const PARTIAL: &[&str] = &[".part", ".crdownload", ".tmp", ".download"];
const MAX_SLIDES: usize = 60;
const MAX_SHEETS: usize = 20;
const MAX_ROWS: usize = 20_000;

/// `.docx` of "report.docx", lower case, with the dot ("" when there is none).
fn suffix(path: &Path) -> String {
    path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default()
}

/// A path for a new file: `suffix` added when missing, never one that exists.
pub fn new_path(raw: &str, wanted: &str) -> Result<PathBuf, String> {
    let mut path = resolve_path(raw, false)?;
    if !wanted.is_empty() && suffix(&path) != wanted {
        let name = format!("{}{wanted}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
        path.set_file_name(name);
    }
    if path.exists() {
        return Err(format!("{} already exists; choose another name", path.display()));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    Ok(path)
}

/// Mostly Arabic letters: written right to left.
pub fn is_rtl(text: &str) -> bool {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    letters > 0 && ARABIC.find_iter(text).count() * 2 > letters
}

/// Text for XML: escaped, without the control characters XML cannot hold.
fn xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 || matches!(c as u32, 0xFFFE | 0xFFFF) => {}
            c => out.push(c),
        }
    }
    out
}

/// Write the parts as a zip package, failing if the file appeared meanwhile.
fn package(path: &Path, parts: &[(String, String)]) -> Result<(), String> {
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let written = (|| -> zip::result::ZipResult<()> {
        for (name, body) in parts {
            zip.start_file(name.as_str(), options)?;
            zip.write_all(body.as_bytes())?;
        }
        zip.finish().map(|_| ())
    })();
    written.map_err(|e| {
        let _ = std::fs::remove_file(path);
        e.to_string()
    })
}

const XML_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CT: &str = "application/vnd.openxmlformats-officedocument";

fn content_types(overrides: &[(String, String)]) -> String {
    let parts: String =
        overrides.iter().map(|(part, kind)| format!(r#"<Override PartName="{part}" ContentType="{CT}.{kind}"/>"#)).collect();
    format!(
        r#"{XML_HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{parts}</Types>"#
    )
}

/// A relationships part: (id, kind, target).
fn relationships(items: &[(String, &str, String)]) -> String {
    let rels: String =
        items.iter().map(|(id, kind, target)| format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/>"#)).collect();
    format!(r#"{XML_HEAD}<Relationships xmlns="{PKG_REL}">{rels}</Relationships>"#)
}

fn root_rels(target: &str) -> String {
    relationships(&[("rId1".into(), "officeDocument", target.into())])
}

// -- docx ------------------------------------------------------------------------------
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
static BOLD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\*\*(.+?)\*\*").unwrap());
static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(#{1,4})\s+(.*)").unwrap());
static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-*•]\s+(.*)").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\d+[.)]\s+(.*)").unwrap());
static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^:?-{2,}:?$").unwrap());

/// Plain and **bold** pieces of a line, in order.
fn bold_parts(text: &str) -> Vec<(&str, bool)> {
    let (mut parts, mut at) = (vec![], 0);
    for found in BOLD.captures_iter(text) {
        let whole = found.get(0).unwrap();
        parts.push((&text[at..whole.start()], false));
        parts.push((found.get(1).unwrap().as_str(), true));
        at = whole.end();
    }
    parts.push((&text[at..], false));
    parts.into_iter().filter(|(p, _)| !p.is_empty()).collect()
}

fn docx_paragraph(text: &str, style: &str) -> String {
    let rtl = is_rtl(text);
    let mut properties = String::new();
    if !style.is_empty() {
        properties.push_str(&format!(r#"<w:pStyle w:val="{style}"/>"#));
    }
    if rtl {
        // In a bidi paragraph Word's "left" means the leading (right) side.
        properties.push_str(r#"<w:bidi/><w:jc w:val="left"/>"#);
    }
    let runs: String = bold_parts(text)
        .into_iter()
        .map(|(part, bold)| {
            let look = format!("{}{}", if bold { "<w:b/>" } else { "" }, if rtl { "<w:rtl/>" } else { "" });
            let look = if look.is_empty() { String::new() } else { format!("<w:rPr>{look}</w:rPr>") };
            format!(r#"<w:r>{look}<w:t xml:space="preserve">{}</w:t></w:r>"#, xml(part))
        })
        .collect();
    let properties = if properties.is_empty() { String::new() } else { format!("<w:pPr>{properties}</w:pPr>") };
    format!("<w:p>{properties}{runs}</w:p>")
}

fn docx_table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let grid: String = "<w:gridCol/>".repeat(width);
    let body: String = rows
        .iter()
        .map(|row| {
            let cells: String = (0..width)
                .map(|i| {
                    let text = row.get(i).map_or("", String::as_str);
                    let inner = if text.is_empty() {
                        "<w:p/>".to_string()
                    } else {
                        format!(r#"<w:p><w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>"#, xml(text))
                    };
                    format!(r#"<w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr>{inner}</w:tc>"#)
                })
                .collect();
            format!("<w:tr>{cells}</w:tr>")
        })
        .collect();
    format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"#
    )
}

/// The body of a Word document from text with # headings, - bullets, 1. numbers,
/// | tables | and **bold**.
fn docx_body(title: &str, content: &str) -> String {
    let mut body = String::new();
    if !title.is_empty() {
        body.push_str(&docx_paragraph(title, "Title"));
    }
    let mut table: Vec<Vec<String>> = vec![];
    let flush = |table: &mut Vec<Vec<String>>, body: &mut String| {
        if !table.is_empty() {
            body.push_str(&docx_table(table));
            table.clear();
        }
    };
    for raw in content.lines() {
        let line = raw.trim_end();
        if line.starts_with('|') && line.ends_with('|') {
            let cells: Vec<String> = line.trim_matches('|').split('|').map(|c| c.trim().to_string()).collect();
            if !cells.iter().all(|c| RULE.is_match(c)) {
                table.push(cells);
            }
            continue;
        }
        flush(&mut table, &mut body);
        if let Some(found) = HEADING.captures(line) {
            body.push_str(&docx_paragraph(&found[2], &format!("Heading{}", found[1].len())));
        } else if let Some(found) = BULLET.captures(line) {
            body.push_str(&docx_paragraph(&found[1], "ListBullet"));
        } else if let Some(found) = NUMBER.captures(line) {
            body.push_str(&docx_paragraph(&found[1], "ListNumber"));
        } else if !line.trim().is_empty() {
            body.push_str(&docx_paragraph(line.trim(), ""));
        }
    }
    flush(&mut table, &mut body);
    body
}

fn docx_styles() -> String {
    let heading = |level: u8, size: u16| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="80"/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:b/><w:color w:val="1F3864"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr></w:style>"#,
            level - 1
        )
    };
    let list = |id: &str, name: &str, num: u8| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{name}"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:numPr><w:numId w:val="{num}"/></w:numPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:style>"#
        )
    };
    let headings: String = [(1, 32), (2, 28), (3, 26), (4, 24)].map(|(l, s)| heading(l, s)).concat();
    format!(
        r#"{XML_HEAD}<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Arial" w:eastAsia="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:after="240"/></w:pPr><w:rPr><w:sz w:val="52"/><w:szCs w:val="52"/></w:rPr></w:style>{headings}{}{}<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"#,
        list("ListBullet", "List Bullet", 1),
        list("ListNumber", "List Number", 2),
    )
}

fn docx_numbering() -> String {
    let level = |format: &str, text: &str| {
        format!(
            r#"<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>"#
        )
    };
    format!(
        r#"{XML_HEAD}<w:numbering xmlns:w="{W}"><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="singleLevel"/>{}</w:abstractNum><w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="singleLevel"/>{}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#,
        level("bullet", "•"),
        level("decimal", "%1."),
    )
}

pub fn write_docx(path: &Path, title: &str, content: &str) -> Result<(), String> {
    let document = format!(
        r#"{XML_HEAD}<w:document xmlns:w="{W}" xmlns:r="{REL}"><w:body>{}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#,
        docx_body(title, content)
    );
    let main = "wordprocessingml";
    package(path, &[
        ("[Content_Types].xml".into(), content_types(&[
            ("/word/document.xml".into(), format!("{main}.document.main+xml")),
            ("/word/styles.xml".into(), format!("{main}.styles+xml")),
            ("/word/numbering.xml".into(), format!("{main}.numbering+xml")),
        ])),
        ("_rels/.rels".into(), root_rels("word/document.xml")),
        ("word/_rels/document.xml.rels".into(), relationships(&[
            ("rId1".into(), "styles", "styles.xml".into()),
            ("rId2".into(), "numbering", "numbering.xml".into()),
        ])),
        ("word/document.xml".into(), document),
        ("word/styles.xml".into(), docx_styles()),
        ("word/numbering.xml".into(), docx_numbering()),
    ])
}

// -- pptx --------------------------------------------------------------------------------
const NS_PPT: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;

/// A placeholder shape: `ph` is its `<p:ph …/>` attributes, `place` its position or "".
fn shape(id: u32, name: &str, ph: &str, place: &str, body: &str) -> String {
    let place = if place.is_empty() { "<p:spPr/>".to_string() } else { format!("<p:spPr>{place}</p:spPr>") };
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph {ph}/></p:nvPr></p:nvSpPr>{place}<p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody></p:sp>"#
    )
}

fn box_at(x: u32, y: u32, cx: u32, cy: u32) -> String {
    format!(r#"<a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#)
}

/// Paragraphs of slide text, Arabic ones right to left.
fn slide_text(lines: &[String]) -> String {
    let paragraphs: Vec<String> = lines
        .iter()
        .flat_map(|l| l.split('\n'))
        .map(|line| {
            let look = if is_rtl(line) { r#"<a:pPr algn="r" rtl="1"/>"# } else { "" };
            if line.is_empty() {
                format!(r#"<a:p>{look}<a:endParaRPr lang="en-US"/></a:p>"#)
            } else {
                format!(r#"<a:p>{look}<a:r><a:rPr lang="en-US" dirty="0"/><a:t>{}</a:t></a:r></a:p>"#, xml(line))
            }
        })
        .collect();
    if paragraphs.is_empty() { r#"<a:p><a:endParaRPr lang="en-US"/></a:p>"#.into() } else { paragraphs.concat() }
}

fn theme(name: &str) -> String {
    let color = |n: &str, v: &str| format!(r#"<a:{n}><a:srgbClr val="{v}"/></a:{n}>"#);
    let colors = [
        color("dk1", "000000"), color("lt1", "FFFFFF"), color("dk2", "1F497D"), color("lt2", "EEECE1"),
        color("accent1", "4F81BD"), color("accent2", "C0504D"), color("accent3", "9BBB59"),
        color("accent4", "8064A2"), color("accent5", "4BACC6"), color("accent6", "F79646"),
        color("hlink", "0000FF"), color("folHlink", "800080"),
    ]
    .concat();
    let fonts = |latin: &str| format!(r#"<a:latin typeface="{latin}"/><a:ea typeface=""/><a:cs typeface="Arial"/>"#);
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = |w: u32| format!(r#"<a:ln w="{w}"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#);
    format!(
        r#"{XML_HEAD}<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="{name}"><a:themeElements><a:clrScheme name="Office">{colors}</a:clrScheme><a:fontScheme name="Office"><a:majorFont>{}</a:majorFont><a:minorFont>{}</a:minorFont></a:fontScheme><a:fmtScheme name="Office"><a:fillStyleLst>{fill}{fill}{fill}</a:fillStyleLst><a:lnStyleLst>{}{}{}</a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst>{fill}{fill}{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#,
        fonts("Calibri"),
        fonts("Calibri"),
        line(9525),
        line(25400),
        line(38100),
    )
}

const COLOR_MAP: &str = r#"bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink""#;

fn level_style(tag: &str, size: u32, bullet: bool) -> String {
    let mark = if bullet {
        r#"<a:buFont typeface="Arial"/><a:buChar char="•"/>"#
    } else {
        "<a:buNone/>"
    };
    let indent = if bullet { r#" marL="342900" indent="-342900""# } else { "" };
    format!(r#"<a:{tag}{indent} algn="l"><a:spcBef><a:spcPct val="20000"/></a:spcBef>{mark}<a:defRPr sz="{size}" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:{tag}>"#)
}

fn slide_master() -> String {
    let title = shape(2, "Title Placeholder 1", r#"type="title""#, &box_at(457200, 274638, 8229600, 1143000), "<a:p/>");
    let body = shape(3, "Text Placeholder 2", r#"type="body" idx="1""#, &box_at(457200, 1600200, 8229600, 4525963), "<a:p/>");
    format!(
        r#"{XML_HEAD}<p:sldMaster {NS_PPT}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{GROUP}{title}{body}</p:spTree></p:cSld><p:clrMap {COLOR_MAP}/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/><p:sldLayoutId id="2147483650" r:id="rId2"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="4400" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/><a:ea typeface="+mj-ea"/><a:cs typeface="+mj-cs"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle>{}</p:bodyStyle><p:otherStyle>{}</p:otherStyle></p:txStyles></p:sldMaster>"#,
        level_style("lvl1pPr", 3200, true),
        level_style("lvl1pPr", 1800, false),
    )
}

fn slide_layout(kind: &str, name: &str, shapes: &str) -> String {
    format!(
        r#"{XML_HEAD}<p:sldLayout {NS_PPT} type="{kind}" preserve="1"><p:cSld name="{name}"><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
    )
}

fn notes_master() -> String {
    let image = shape(2, "Slide Image Placeholder 1", r#"type="sldImg" idx="2""#, &box_at(1143000, 685800, 4572000, 3429000), "<a:p/>");
    let body = shape(3, "Notes Placeholder 2", r#"type="body" idx="1""#, &box_at(685800, 4343400, 5486400, 4114800), "<a:p/>");
    format!(
        r#"{XML_HEAD}<p:notesMaster {NS_PPT}><p:cSld><p:spTree>{GROUP}{image}{body}</p:spTree></p:cSld><p:clrMap {COLOR_MAP}/><p:notesStyle>{}</p:notesStyle></p:notesMaster>"#,
        level_style("lvl1pPr", 1200, false),
    )
}

/// One slide of a deck: a title and bullets, or (`first`) a title slide.
struct Slide {
    title: String,
    bullets: Vec<String>,
    notes: String,
    first: bool,
}

fn slide_xml(slide: &Slide) -> String {
    let (title_ph, body_ph) = if slide.first {
        (r#"type="ctrTitle""#, r#"type="subTitle" idx="1""#)
    } else {
        (r#"type="title""#, r#"idx="1""#)
    };
    let title = shape(2, "Title 1", title_ph, "", &slide_text(std::slice::from_ref(&slide.title)));
    let body = shape(3, if slide.first { "Subtitle 2" } else { "Content Placeholder 2" }, body_ph, "", &slide_text(&slide.bullets));
    format!(
        r#"{XML_HEAD}<p:sld {NS_PPT}><p:cSld><p:spTree>{GROUP}{title}{body}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#
    )
}

fn notes_xml(notes: &str) -> String {
    let image = shape(2, "Slide Image Placeholder 1", r#"type="sldImg""#, "", "<a:p/>");
    let body = shape(3, "Notes Placeholder 2", r#"type="body" idx="1""#, "", &slide_text(&[notes.to_string()]));
    format!(
        r#"{XML_HEAD}<p:notes {NS_PPT}><p:cSld><p:spTree>{GROUP}{image}{body}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"#
    )
}

/// A PowerPoint deck (4:3, as python-pptx's own); returns the number of slides.
pub fn write_pptx(path: &Path, title: &str, items: &[Value]) -> Result<usize, String> {
    let mut slides = vec![];
    if !title.is_empty() {
        slides.push(Slide { title: title.into(), bullets: vec![], notes: String::new(), first: true });
    }
    for item in items.iter().take(MAX_SLIDES) {
        let text = |v: &Value| v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, str::to_string);
        slides.push(Slide {
            title: text(&item["title"]),
            bullets: item["bullets"].as_array().map(|b| b.iter().map(text).collect()).unwrap_or_default(),
            notes: text(&item["notes"]),
            first: false,
        });
    }
    let pml = "presentationml";
    let mut types = vec![
        ("/ppt/presentation.xml".to_string(), format!("{pml}.presentation.main+xml")),
        ("/ppt/slideMasters/slideMaster1.xml".into(), format!("{pml}.slideMaster+xml")),
        ("/ppt/slideLayouts/slideLayout1.xml".into(), format!("{pml}.slideLayout+xml")),
        ("/ppt/slideLayouts/slideLayout2.xml".into(), format!("{pml}.slideLayout+xml")),
        ("/ppt/notesMasters/notesMaster1.xml".into(), format!("{pml}.notesMaster+xml")),
        ("/ppt/theme/theme1.xml".into(), "theme+xml".into()),
        ("/ppt/theme/theme2.xml".into(), "theme+xml".into()),
        ("/ppt/presProps.xml".into(), format!("{pml}.presProps+xml")),
        ("/ppt/tableStyles.xml".into(), format!("{pml}.tableStyles+xml")),
    ];
    let mut parts: Vec<(String, String)> = vec![];
    let mut deck_rels = vec![
        ("rId1".to_string(), "slideMaster", "slideMasters/slideMaster1.xml".to_string()),
        ("rId2".into(), "notesMaster", "notesMasters/notesMaster1.xml".into()),
        ("rId3".into(), "theme", "theme/theme1.xml".into()),
        ("rId4".into(), "presProps", "presProps.xml".into()),
        ("rId5".into(), "tableStyles", "tableStyles.xml".into()),
    ];
    let mut ids = String::new();
    for (index, slide) in slides.iter().enumerate() {
        let n = index + 1;
        types.push((format!("/ppt/slides/slide{n}.xml"), format!("{pml}.slide+xml")));
        deck_rels.push((format!("rId{}", n + 10), "slide", format!("slides/slide{n}.xml")));
        ids.push_str(&format!(r#"<p:sldId id="{}" r:id="rId{}"/>"#, 255 + n, n + 10));
        let layout = if slide.first { 1 } else { 2 };
        let mut rels = vec![("rId1".to_string(), "slideLayout", format!("../slideLayouts/slideLayout{layout}.xml"))];
        if !slide.notes.is_empty() {
            types.push((format!("/ppt/notesSlides/notesSlide{n}.xml"), format!("{pml}.notesSlide+xml")));
            rels.push(("rId2".into(), "notesSlide", format!("../notesSlides/notesSlide{n}.xml")));
            parts.push((format!("ppt/notesSlides/notesSlide{n}.xml"), notes_xml(&slide.notes)));
            parts.push((format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"), relationships(&[
                ("rId1".into(), "notesMaster", "../notesMasters/notesMaster1.xml".into()),
                ("rId2".into(), "slide", format!("../slides/slide{n}.xml")),
            ])));
        }
        parts.push((format!("ppt/slides/slide{n}.xml"), slide_xml(slide)));
        parts.push((format!("ppt/slides/_rels/slide{n}.xml.rels"), relationships(&rels)));
    }
    let presentation = format!(
        r#"{XML_HEAD}<p:presentation {NS_PPT} saveSubsetFonts="1"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:notesMasterIdLst><p:notesMasterId r:id="rId2"/></p:notesMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="9144000" cy="6858000" type="screen4x3"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#
    );
    let to_master = |kind: &'static str| relationships(&[("rId1".into(), kind, "../slideMasters/slideMaster1.xml".into())]);
    let title_shapes = [
        shape(2, "Title 1", r#"type="ctrTitle""#, &box_at(685800, 2130425, 7772400, 1470025), "<a:p/>"),
        shape(3, "Subtitle 2", r#"type="subTitle" idx="1""#, &box_at(1371600, 3886200, 6400800, 1752600), "<a:p/>"),
    ]
    .concat();
    let content_shapes = [
        shape(2, "Title 1", r#"type="title""#, "", "<a:p/>"),
        shape(3, "Content Placeholder 2", r#"idx="1""#, "", "<a:p/>"),
    ]
    .concat();
    let mut all = vec![
        ("[Content_Types].xml".to_string(), content_types(&types)),
        ("_rels/.rels".into(), root_rels("ppt/presentation.xml")),
        ("ppt/presentation.xml".into(), presentation),
        ("ppt/_rels/presentation.xml.rels".into(), relationships(&deck_rels)),
        ("ppt/slideMasters/slideMaster1.xml".into(), slide_master()),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), relationships(&[
            ("rId1".into(), "slideLayout", "../slideLayouts/slideLayout1.xml".into()),
            ("rId2".into(), "slideLayout", "../slideLayouts/slideLayout2.xml".into()),
            ("rId3".into(), "theme", "../theme/theme1.xml".into()),
        ])),
        ("ppt/slideLayouts/slideLayout1.xml".into(), slide_layout("title", "Title Slide", &title_shapes)),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), to_master("slideMaster")),
        ("ppt/slideLayouts/slideLayout2.xml".into(), slide_layout("obj", "Title and Content", &content_shapes)),
        ("ppt/slideLayouts/_rels/slideLayout2.xml.rels".into(), to_master("slideMaster")),
        ("ppt/notesMasters/notesMaster1.xml".into(), notes_master()),
        ("ppt/notesMasters/_rels/notesMaster1.xml.rels".into(), relationships(&[("rId1".into(), "theme", "../theme/theme2.xml".into())])),
        ("ppt/theme/theme1.xml".into(), theme("Office Theme")),
        ("ppt/theme/theme2.xml".into(), theme("Notes Theme")),
        ("ppt/presProps.xml".into(), format!("{XML_HEAD}<p:presentationPr {NS_PPT}/>")),
        ("ppt/tableStyles.xml".into(), format!(r#"{XML_HEAD}<a:tblStyleLst xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" def="{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}"/>"#)),
    ];
    all.extend(parts);
    package(path, &all)?;
    Ok(slides.len())
}

// -- xlsx ----------------------------------------------------------------------------------
const SHEET_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
static SHEET_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\[\]:*?/\\]").unwrap());

/// "A", "B", … "Z", "AA" for column 1, 2, … 26, 27.
fn column_letter(mut number: usize) -> String {
    let mut letters = vec![];
    while number > 0 {
        let rest = (number - 1) % 26;
        letters.push((b'A' + rest as u8) as char);
        number = (number - 1) / 26;
    }
    letters.iter().rev().collect()
}

/// A cell's text, as Python's `str()` shows it (for the column width).
fn shown(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => (if *b { "True" } else { "False" }).into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn sheet_xml(rows: &[Value], formulas: bool) -> String {
    let mut data = String::new();
    let mut widths: Vec<usize> = vec![];
    let rows: Vec<Vec<Value>> = rows
        .iter()
        .take(MAX_ROWS)
        .map(|row| row.as_array().cloned().unwrap_or_else(|| vec![row.clone()]))
        .collect();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    widths.resize(width, 0);
    for (r, row) in rows.iter().enumerate() {
        let number = r + 1;
        let style = if number == 1 { r#" s="1""# } else { "" };
        let mut cells = String::new();
        for (c, value) in row.iter().enumerate() {
            widths[c] = widths[c].max(shown(value).chars().count());
            let at = format!("{}{number}", column_letter(c + 1));
            cells.push_str(&match value {
                Value::Null if number == 1 => format!(r#"<c r="{at}"{style}/>"#),
                Value::Null => continue,
                Value::Bool(b) => format!(r#"<c r="{at}"{style} t="b"><v>{}</v></c>"#, u8::from(*b)),
                Value::Number(n) => format!(r#"<c r="{at}"{style}><v>{n}</v></c>"#),
                Value::String(s) if formulas && s.starts_with('=') => {
                    format!(r#"<c r="{at}"{style}><f>{}</f></c>"#, xml(&s[1..]))
                }
                // Text that looks like a formula may come from a web page: it stays text.
                other => format!(r#"<c r="{at}"{style} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#, xml(&shown(other))),
            });
        }
        data.push_str(&format!(r#"<row r="{number}">{cells}</row>"#));
    }
    let columns: String = widths
        .iter()
        .enumerate()
        .map(|(i, w)| format!(r#"<col min="{0}" max="{0}" width="{1}" customWidth="1"/>"#, i + 1, (w + 2).min(48)))
        .collect();
    let columns = if columns.is_empty() { String::new() } else { format!("<cols>{columns}</cols>") };
    let first_row: Vec<String> = rows.first().map(|r| r.iter().map(shown).collect()).unwrap_or_default();
    let rtl = if !rows.is_empty() && is_rtl(&first_row.join(" ")) { r#" rightToLeft="1""# } else { "" };
    format!(
        r#"{XML_HEAD}<worksheet xmlns="{SHEET_NS}" xmlns:r="{REL}"><sheetViews><sheetView workbookViewId="0"{rtl}><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/><selection pane="bottomLeft" activeCell="A2" sqref="A2"/></sheetView></sheetViews><sheetFormatPr defaultRowHeight="15"/>{columns}<sheetData>{data}</sheetData></worksheet>"#
    )
}

/// An Excel workbook; the first row of a sheet is its header. Returns the number of sheets.
pub fn write_xlsx(path: &Path, sheets: &[Value]) -> Result<usize, String> {
    if sheets.is_empty() {
        return Err("sheets must contain at least one sheet".into());
    }
    let mut names: Vec<String> = vec![];
    let mut parts = vec![];
    let mut types = vec![
        ("/xl/workbook.xml".to_string(), "spreadsheetml.sheet.main+xml".to_string()),
        ("/xl/styles.xml".into(), "spreadsheetml.styles+xml".into()),
    ];
    let mut rels = vec![("rId1".to_string(), "styles", "styles.xml".to_string())];
    for (index, item) in sheets.iter().take(MAX_SHEETS).enumerate() {
        let n = index + 1;
        let given = item["name"].as_str().filter(|s| !s.is_empty()).map_or_else(|| format!("Sheet{n}"), str::to_string);
        let cut: String = SHEET_NAME.replace_all(&given, " ").chars().take(31).collect();
        let mut name = if cut.trim().is_empty() { format!("Sheet{n}") } else { cut.trim().to_string() };
        // Two sheets cannot share a name: the second becomes "Data1", as openpyxl does.
        if names.iter().any(|x| x.eq_ignore_ascii_case(&name)) {
            let base = name.clone();
            name = (1..).map(|i| format!("{base}{i}")).find(|c| !names.iter().any(|x| x.eq_ignore_ascii_case(c))).unwrap();
        }
        names.push(name);
        let rows = item["rows"].as_array().map_or(&[][..], Vec::as_slice);
        parts.push((format!("xl/worksheets/sheet{n}.xml"), sheet_xml(rows, arg_bool(item, "formulas", false))));
        types.push((format!("/xl/worksheets/sheet{n}.xml"), "spreadsheetml.worksheet+xml".into()));
        rels.push((format!("rId{}", n + 1), "worksheet", format!("worksheets/sheet{n}.xml")));
    }
    let listed: String = names
        .iter()
        .enumerate()
        .map(|(i, name)| format!(r#"<sheet name="{}" sheetId="{}" r:id="rId{}"/>"#, xml(name), i + 1, i + 2))
        .collect();
    let styles = format!(
        r#"{XML_HEAD}<styleSheet xmlns="{SHEET_NS}"><fonts count="2"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font><font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>"#
    );
    let mut all = vec![
        ("[Content_Types].xml".to_string(), content_types(&types)),
        ("_rels/.rels".into(), root_rels("xl/workbook.xml")),
        ("xl/workbook.xml".into(), format!(r#"{XML_HEAD}<workbook xmlns="{SHEET_NS}" xmlns:r="{REL}"><sheets>{listed}</sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels".into(), relationships(&rels)),
        ("xl/styles.xml".into(), styles),
    ];
    all.extend(parts);
    package(path, &all)?;
    Ok(names.len())
}

// -- images and media -------------------------------------------------------------------
/// Resize, crop, rotate or convert a picture into `dest`; returns its new size.
/// Saving it again drops EXIF, so a shared picture does not carry a GPS position.
pub fn edit_image(source: &Path, dest: &Path, arguments: &Value) -> Result<(u32, u32), String> {
    use image::{DynamicImage, ImageDecoder, ImageReader};

    let kind = suffix(dest);
    if !IMAGE_FORMATS.contains(&kind.as_str()) {
        return Err(format!("format must be one of {}", IMAGE_FORMATS.join(", ")));
    }
    let reader = ImageReader::open(source).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    picture.apply_orientation(orientation);
    if let Some(edges) = arguments["crop"].as_array() {
        let n: Vec<i64> = edges.iter().map(|v| v.as_f64().unwrap_or(0.0) as i64).collect();
        let [left, top, right, bottom] = n[..] else { return Err("crop must be left, top, right, bottom".into()) };
        if left < 0 || top < 0 || right <= left || bottom <= top {
            return Err("crop must be left, top, right, bottom inside the picture".into());
        }
        picture = picture.crop_imm(left as u32, top as u32, (right - left) as u32, (bottom - top) as u32);
    }
    let angle = arguments["rotate"].as_f64().or_else(|| arguments["rotate"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0);
    if angle != 0.0 {
        picture = rotate(&picture, angle);
    }
    let (width, height) = (arg_i64(arguments, "width", 0).max(0) as u32, arg_i64(arguments, "height", 0).max(0) as u32);
    if width > 0 || height > 0 {
        let (w, h) = (if width > 0 { width } else { picture.width() }, if height > 0 { height } else { picture.height() });
        // Only ever smaller, keeping the shape (as a thumbnail).
        if picture.width() > w || picture.height() > h {
            picture = picture.resize(w, h, image::imageops::FilterType::CatmullRom);
        }
    }
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(dest).map_err(|e| e.to_string())?;
    let mut out = std::io::BufWriter::new(file);
    let quality = arg_i64(arguments, "quality", 85).clamp(10, 95) as u8;
    let saved = match kind.as_str() {
        ".jpg" | ".jpeg" => {
            let flat = DynamicImage::ImageRgb8(on_white(&picture));
            flat.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality))
        }
        ".png" => picture.write_to(&mut out, image::ImageFormat::Png),
        ".webp" => DynamicImage::ImageRgba8(picture.to_rgba8()).write_with_encoder(image::codecs::webp::WebPEncoder::new_lossless(&mut out)),
        _ => DynamicImage::ImageRgb8(on_white(&picture)).write_to(&mut out, image::ImageFormat::Bmp),
    };
    let size = (picture.width(), picture.height());
    if let Err(e) = saved.map_err(|e| e.to_string()).and_then(|()| out.flush().map_err(|e| e.to_string())) {
        drop(out);
        let _ = std::fs::remove_file(dest);
        return Err(e);
    }
    Ok(size)
}

/// Transparent parts made white, for formats without transparency.
fn on_white(picture: &image::DynamicImage) -> image::RgbImage {
    let rgba = picture.to_rgba8();
    image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let mix = |c: u8| ((c as u32 * a as u32 + 255 * (255 - a as u32)) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

/// Turned clockwise by `degrees`, grown to hold all of it; the new corners are empty.
fn rotate(picture: &image::DynamicImage, degrees: f64) -> image::DynamicImage {
    let turns = degrees.rem_euclid(360.0);
    match turns {
        0.0 => return picture.clone(),
        90.0 => return picture.rotate90(),
        180.0 => return picture.rotate180(),
        270.0 => return picture.rotate270(),
        _ => {}
    }
    let source = picture.to_rgba8();
    let (w, h) = (source.width() as f64, source.height() as f64);
    let (sin, cos) = turns.to_radians().sin_cos();
    let (nw, nh) = ((w * cos.abs() + h * sin.abs()).ceil(), (w * sin.abs() + h * cos.abs()).ceil());
    let turned = image::RgbaImage::from_fn(nw as u32, nh as u32, |x, y| {
        // The source pixel that lands here (nearest, as Pillow's default).
        let (dx, dy) = (x as f64 + 0.5 - nw / 2.0, y as f64 + 0.5 - nh / 2.0);
        let (sx, sy) = (dx * cos + dy * sin + w / 2.0, -dx * sin + dy * cos + h / 2.0);
        if sx >= 0.0 && sy >= 0.0 && sx < w && sy < h {
            *source.get_pixel(sx as u32, sy as u32)
        } else {
            image::Rgba([0, 0, 0, 0])
        }
    });
    image::DynamicImage::ImageRgba8(turned)
}

static TIME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{1,2}(:\d{2}){0,2}(\.\d+)?|\d+(\.\d+)?)$").unwrap());

pub fn ffmpeg_command(source: &Path, dest: &Path, arguments: &Value) -> Result<Vec<String>, String> {
    let mut command: Vec<String> = ["ffmpeg", "-nostdin", "-n", "-loglevel", "error"].map(String::from).to_vec();
    for (key, flag) in [("start", "-ss"), ("end", "-to")] {
        let value = arg_str(arguments, key);
        if !value.is_empty() {
            if !TIME.is_match(&value) {
                return Err(format!("{key} must look like 90 or 00:01:30"));
            }
            command.extend([flag.to_string(), value]);
        }
    }
    command.extend(["-i".into(), format!("file:{}", source.display())]);
    let height = arg_i64(arguments, "height", 0);
    if height != 0 {
        command.extend(["-vf".into(), format!("scale=-2:{}", height.clamp(120, 2160))]);
    }
    let kind = dest.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    if arg_bool(arguments, "compress", false) {
        let video = [".mp4", ".mkv"].contains(&kind.as_str());
        command.extend(if video { ["-crf", "30"] } else { ["-b:a", "96k"] }.map(String::from));
    }
    if [".mp3", ".wav", ".ogg", ".opus", ".m4a", ".flac"].contains(&kind.as_str()) {
        command.push("-vn".into());
    }
    command.push(format!("file:{}", dest.display()));
    Ok(command)
}

// -- downloads -------------------------------------------------------------------------------
/// Announces files that finished downloading. Only names are looked at.
pub struct DownloadWatcher {
    bus: Option<EventBus>,
    pub folder: PathBuf,
    interval: Duration,
    state: Mutex<Seen>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[derive(Default)]
struct Seen {
    sizes: HashMap<String, u64>,
    known: HashSet<String>,
}

impl DownloadWatcher {
    pub fn new(bus: Option<EventBus>, folder: Option<PathBuf>) -> Arc<Self> {
        let folder = folder.unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Downloads"));
        Arc::new(Self { bus, folder, interval: Duration::from_secs(5), state: Mutex::default(), task: Mutex::default() })
    }

    pub fn running(&self) -> bool {
        self.task.lock().unwrap().as_ref().is_some_and(|t| !t.is_finished())
    }

    fn scan(&self) -> HashMap<String, u64> {
        let Ok(entries) = std::fs::read_dir(&self.folder) else { return HashMap::new() };
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let meta = std::fs::metadata(entry.path()).ok().filter(|m| m.is_file())?;
                (!name.starts_with('.')).then_some((name, meta.len()))
            })
            .collect()
    }

    /// Names that are new and stopped growing since the last look.
    pub fn poll(&self) -> Vec<String> {
        let sizes = self.scan();
        let mut seen = self.state.lock().unwrap();
        let mut done: Vec<String> = sizes
            .iter()
            .filter(|(name, size)| {
                !seen.known.contains(*name)
                    && !PARTIAL.iter().any(|p| name.ends_with(p))
                    && **size > 0
                    && seen.sizes.get(*name) == Some(size)
                    && !sizes.contains_key(&format!("{name}.part"))
            })
            .map(|(name, _)| name.clone())
            .collect();
        done.sort();
        seen.known = seen.known.iter().filter(|n| sizes.contains_key(*n)).cloned().chain(done.iter().cloned()).collect();
        seen.sizes = sizes;
        done
    }

    pub fn start(self: &Arc<Self>) {
        let mut task = self.task.lock().unwrap();
        if task.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        self.state.lock().unwrap().known = self.scan().into_keys().collect();
        let watcher = self.clone();
        *task = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(watcher.interval).await;
                let w = watcher.clone();
                let done = tokio::task::spawn_blocking(move || w.poll()).await.unwrap_or_default();
                for name in done {
                    if let Some(bus) = &watcher.bus {
                        let path = watcher.folder.join(&name).to_string_lossy().into_owned();
                        bus.publish("download_done", json!({"name": name, "path": path}));
                    }
                }
            }
        }));
    }

    pub fn stop(&self) {
        if let Some(task) = self.task.lock().unwrap().take() {
            task.abort();
        }
    }
}

// -- tools -------------------------------------------------------------------------------------
fn out_risk(wanted: &'static str) -> impl Fn(&Value) -> Assessment + Send + Sync {
    move |a| {
        let raw = arg_str(a, "path");
        let path = if raw.to_lowercase().ends_with(wanted) { raw } else { format!("{raw}{wanted}") };
        write_risk(&json!({"path": path}))
    }
}

fn dest_risk(a: &Value) -> Assessment {
    write_risk(&json!({"path": a["dest"]}))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn kilobytes(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len() / 1024)
}

async fn make_document(a: Value) -> Result<String, String> {
    let path = new_path(&arg_str(&a, "path"), ".docx")?;
    let (title, content) = (arg_str(&a, "title"), arg_str(&a, "content"));
    let p = path.clone();
    blocking(move || write_docx(&p, &title, &content)).await?;
    Ok(format!("created {}", path.display()))
}

async fn make_slides(a: Value) -> Result<String, String> {
    let path = new_path(&arg_str(&a, "path"), ".pptx")?;
    let slides: Vec<Value> = a["slides"].as_array().into_iter().flatten().filter(|s| s.is_object()).cloned().collect();
    if slides.is_empty() {
        return Err("slides must be a non-empty list".into());
    }
    let (title, p) = (arg_str(&a, "title"), path.clone());
    let count = blocking(move || write_pptx(&p, &title, &slides)).await?;
    Ok(format!("created {} with {count} slides", path.display()))
}

async fn make_sheet(a: Value) -> Result<String, String> {
    let path = new_path(&arg_str(&a, "path"), ".xlsx")?;
    let sheets: Vec<Value> = a["sheets"].as_array().into_iter().flatten().filter(|s| s.is_object()).cloned().collect();
    let p = path.clone();
    let count = blocking(move || write_xlsx(&p, &sheets)).await?;
    Ok(format!("created {} with {count} sheets", path.display()))
}

async fn image_edit(a: Value) -> Result<String, String> {
    let source = resolve_path(&arg_str(&a, "path"), true)?;
    let dest = new_path(&arg_str(&a, "dest"), "")?;
    let d = dest.clone();
    let (width, height) = blocking(move || edit_image(&source, &d, &a)).await?;
    Ok(format!("created {} ({width}x{height}, {} KB)", dest.display(), kilobytes(&dest)))
}

async fn media_convert(a: Value) -> Result<String, String> {
    if which("ffmpeg").is_none() {
        return Err("ffmpeg is not installed: sudo apt install ffmpeg".into());
    }
    let source = resolve_path(&arg_str(&a, "path"), true)?;
    let dest = new_path(&arg_str(&a, "dest"), "")?;
    if !MEDIA_SUFFIXES.contains(&suffix(&dest).as_str()) {
        return Err(format!("format must be one of {}", MEDIA_SUFFIXES.join(", ")));
    }
    let command = ffmpeg_command(&source, &dest, &a)?;
    let out = run(&command, Duration::from_secs(1800), None, None, None).await;
    if out.code != 0 {
        let tail: String = out.stderr.chars().rev().take(600).collect::<Vec<_>>().into_iter().rev().collect();
        let detail = [tail.trim(), out.stdout.trim()].into_iter().find(|d| !d.is_empty()).map(str::to_string);
        return Err(format!("converting failed: {}", detail.unwrap_or_else(|| format!("exit code {}", out.code))));
    }
    Ok(format!("created {} ({} KB)", dest.display(), kilobytes(&dest)))
}

pub fn register(registry: &mut Registry, watcher: &Arc<DownloadWatcher>) {
    let text = json!({"type": "string"});
    let number = json!({"type": "integer"});
    let label = |kind: &'static str| move |a: &Value| format!("إنشاء {kind}: {}", arg_str(a, "path"));
    registry.add(
        Tool::new(
            "make_document",
            "Create a Word document (.docx) from text with # headings, - bullets, 1. numbers, | tables | and \
             **bold**. Arabic becomes right-to-left.",
            schema(json!({"path": text, "title": text, "content": text}), &["path", "content"]),
            Risk::Write,
            make_document,
        )
        .with_assess(out_risk(".docx"))
        .with_summary(label("مستند Word"))
        .tags(&["office"]),
    );
    let slide = json!({"type": "object", "properties": {"title": text, "bullets": {"type": "array", "items": text}, "notes": text}});
    registry.add(
        Tool::new("make_slides", "Create a PowerPoint deck (.pptx).",
            schema(json!({"path": text, "title": text, "slides": {"type": "array", "items": slide}}), &["path", "slides"]),
            Risk::Write, make_slides)
        .with_assess(out_risk(".pptx"))
        .with_summary(label("عرض PowerPoint"))
        .tags(&["office"]),
    );
    let sheet = json!({"type": "object", "properties": {
        "name": text,
        "rows": {"type": "array", "items": {"type": "array", "items": {}}},
        "formulas": {"type": "boolean", "description": "cells starting with = are formulas"},
    }});
    registry.add(
        Tool::new("make_sheet", "Create an Excel workbook (.xlsx). The first row of a sheet is its header.",
            schema(json!({"path": text, "sheets": {"type": "array", "items": sheet}}), &["path", "sheets"]),
            Risk::Write, make_sheet)
        .with_assess(out_risk(".xlsx"))
        .with_summary(label("جدول Excel"))
        .tags(&["office"]),
    );
    registry.add(
        Tool::new(
            "image_edit",
            "Resize, crop, rotate, compress or convert an image into a new file.",
            schema(
                json!({"path": text, "dest": text, "width": number, "height": number, "rotate": {"type": "number"},
                       "quality": number, "crop": {"type": "array", "items": number, "description": "left, top, right, bottom"}}),
                &["path", "dest"],
            ),
            Risk::Write,
            image_edit,
        )
        .with_assess(dest_risk)
        .with_summary(|a| format!("تعديل صورة {} إلى {}", arg_str(a, "path"), arg_str(a, "dest")))
        .tags(&["media"]),
    );
    registry.add(
        Tool::new(
            "media_convert",
            "Convert, cut or compress audio/video into a new file (ffmpeg).",
            schema(
                json!({"path": text, "dest": text, "start": text, "end": text, "height": number, "compress": {"type": "boolean"}}),
                &["path", "dest"],
            ),
            Risk::Write,
            media_convert,
        )
        .with_assess(dest_risk)
        .with_summary(|a| format!("تحويل {} إلى {}", arg_str(a, "path"), arg_str(a, "dest")))
        .tags(&["media"])
        .timeout(Some(Duration::from_secs(1900))),
    );
    let watcher = watcher.clone();
    registry.add(
        Tool::new("watch_downloads", "Announce files when they finish downloading (on/off).",
            schema(json!({"on": {"type": "boolean"}}), &[]), Risk::Safe, move |a| {
                let watcher = watcher.clone();
                async move {
                    if arg_bool(&a, "on", true) {
                        watcher.start();
                        Ok(format!("watching {}", watcher.folder.display()))
                    } else {
                        watcher.stop();
                        Ok("stopped watching downloads".into())
                    }
                }
            })
        .tags(&["media"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> Vec<(String, String)> {
        let kind = suffix(path);
        super::super::documents::read_local(path, &kind[1..]).unwrap()
    }

    #[test]
    fn word_documents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.docx");
        let content = "# Plan\n- one **two**\n1. first\n| a | b |\n|---|---|\n| 1 | 2 |\n\nمرحبا بالعالم";
        write_docx(&path, "Title & more", content).unwrap();
        let text = &read(&path)[0].1;
        assert_eq!(text, "Title & more\nPlan\none two\nfirst\na | b\n1 | 2\nمرحبا بالعالم");
        assert!(write_docx(&path, "", "x").is_err()); // never over an existing file
        assert_eq!(bold_parts("a **b** c **d**"), [("a ", false), ("b", true), (" c ", false), ("d", true)]);
        assert!(docx_paragraph("مرحبا", "").contains("<w:bidi/>"));
    }

    #[test]
    fn slides_and_sheets() {
        let dir = tempfile::tempdir().unwrap();
        let deck = dir.path().join("a.pptx");
        let slides = [json!({"title": "One", "bullets": ["a", "b"], "notes": "say hi"}), json!({"title": "اثنان"})];
        assert_eq!(write_pptx(&deck, "Deck", &slides).unwrap(), 3);
        let shown: Vec<String> = read(&deck).into_iter().map(|(_, t)| t).collect();
        assert_eq!(shown, ["Deck", "One\na\nb", "اثنان"]);

        let book = dir.path().join("a.xlsx");
        let sheets = [
            json!({"name": "Data: 1", "rows": [["name", "n", "ok"], ["=1+1", 2.5, true], [null, 3]]}),
            json!({"name": "Data  1", "rows": [["=SUM(1)"]], "formulas": true}),
        ];
        assert_eq!(write_xlsx(&book, &sheets).unwrap(), 2);
        let sheet = sheet_xml(sheets[0]["rows"].as_array().unwrap(), false);
        assert!(sheet.contains(r#"<c r="A2" t="inlineStr"><is><t xml:space="preserve">=1+1</t>"#));
        assert!(sheet.contains(r#"<col min="1" max="1" width="6" customWidth="1"/>"#));
        assert!(sheet_xml(&[json!(["=SUM(1)"])], true).contains("<f>SUM(1)</f>"));
        assert_eq!((column_letter(1), column_letter(27), column_letter(703)), ("A".into(), "AA".into(), "AAA".into()));
        assert!(write_xlsx(&dir.path().join("b.xlsx"), &[]).is_err());
    }

    #[test]
    fn pictures_and_media() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("a.png");
        image::RgbaImage::from_pixel(40, 20, image::Rgba([255, 0, 0, 128])).save(&source).unwrap();
        let args = json!({"crop": [0, 0, 30, 20], "rotate": 90, "width": 10});
        assert_eq!(edit_image(&source, &dir.path().join("b.jpg"), &args).unwrap(), (10, 15));
        assert_eq!(edit_image(&source, &dir.path().join("c.webp"), &json!({"rotate": 45})).unwrap(), (43, 43));
        assert!(edit_image(&source, &dir.path().join("d.gif"), &json!({})).is_err());

        let command = ffmpeg_command(Path::new("/a.mp4"), Path::new("/b.mp3"), &json!({"start": "01:30", "height": 50, "compress": true})).unwrap();
        assert_eq!(command.join(" "), "ffmpeg -nostdin -n -loglevel error -ss 01:30 -i file:/a.mp4 -vf scale=-2:120 -b:a 96k -vn file:/b.mp3");
        assert!(ffmpeg_command(Path::new("/a"), Path::new("/b.mp4"), &json!({"end": "1; rm"})).is_err());
    }

    #[test]
    fn finished_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let watcher = DownloadWatcher::new(None, Some(dir.path().to_path_buf()));
        std::fs::write(dir.path().join("old.txt"), "x").unwrap();
        watcher.state.lock().unwrap().known = watcher.scan().into_keys().collect();
        std::fs::write(dir.path().join("film.mp4"), "xx").unwrap();
        std::fs::write(dir.path().join("big.iso.part"), "x").unwrap();
        std::fs::write(dir.path().join("big.iso"), "x").unwrap();
        assert!(watcher.poll().is_empty()); // seen once: maybe still growing
        assert_eq!(watcher.poll(), ["film.mp4"]);
        assert!(watcher.poll().is_empty());
    }
}
