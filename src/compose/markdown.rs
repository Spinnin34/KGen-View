//! Markdown documents become the same blocks as the JSON description.
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, MetadataBlockKind, Parser, Tag,
    TagEnd,
};
use serde_json::{Map, Value, json};

use super::{
    json::{self, Warnings},
    text::{Inline, MARKDOWN, Span},
};

#[derive(Default)]
pub(super) struct Front {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
}

pub(super) struct Parsed {
    pub blocks: Vec<Value>,
    pub front: Front,
}

struct Reader<'a> {
    events: std::iter::Peekable<Parser<'a>>,
    path: &'a str,
    warnings: &'a Warnings,
    front: Front,
    notes: Map<String, Value>,
}

pub(super) fn parse(text: &str, path: &str, warnings: &Warnings) -> Result<Parsed, String> {
    let mut reader = Reader {
        events: Parser::new_ext(text, MARKDOWN).peekable(),
        path,
        warnings,
        front: Front::default(),
        notes: Map::new(),
    };
    let mut blocks = reader.blocks(None)?;
    if !reader.notes.is_empty() {
        attach_notes(&mut blocks, &reader.notes);
    }
    Ok(Parsed {
        blocks,
        front: reader.front,
    })
}

/// The notes travel next to their reference, so they work in any place of the document.
fn attach_notes(blocks: &mut [Value], notes: &Map<String, Value>) {
    for block in blocks {
        match block {
            Value::Object(map) => {
                if let Some(Value::String(name)) = map.get("note")
                    && let Some(text) = notes.get(name)
                {
                    let text = text.clone();
                    map.insert("note_text".into(), text);
                }
                for (_, value) in map.iter_mut() {
                    if let Value::Array(list) = value {
                        attach_notes(list, notes);
                    }
                }
            }
            Value::Array(list) => attach_notes(list, notes),
            _ => {}
        }
    }
}

fn values(spans: &[Span]) -> Value {
    spans.iter().map(Span::to_value).collect()
}

fn is_blank(spans: &[Span]) -> bool {
    spans
        .iter()
        .all(|span| span.text.trim().is_empty() && span.note.is_none())
}

impl Reader<'_> {
    /// Inline content until the end of its block.
    fn inline(&mut self, end: TagEnd) -> (Vec<Span>, Vec<Value>) {
        let mut inline = Inline::default();
        let mut images = Vec::new();
        while let Some(event) = self.events.next() {
            match event {
                Event::End(tag) if tag == end => break,
                Event::Start(Tag::Image {
                    dest_url, title, ..
                }) => {
                    let (alt, _) = self.inline(TagEnd::Image);
                    let alt = super::plain(&alt);
                    let mut image = json!({"type": "image", "path": dest_url.as_ref(), "alt": alt});
                    if !title.is_empty() {
                        image["caption"] = title.as_ref().into();
                    }
                    images.push(image);
                }
                event => {
                    inline.event(&event);
                }
            }
        }
        (inline.spans, images)
    }

    fn blocks(&mut self, end: Option<TagEnd>) -> Result<Vec<Value>, String> {
        let mut blocks = Vec::new();
        // Tight lists have their text without a paragraph.
        let mut loose = Inline::default();
        while let Some(event) = self.events.next() {
            if matches!(&event, Event::End(tag) if Some(*tag) == end) {
                break;
            }
            if loose.event(&event) {
                continue;
            }
            flush(&mut loose, &mut blocks);
            match event {
                Event::Start(tag) => self.start(tag, &mut blocks)?,
                Event::Rule => blocks.push(json!({"type": "divider"})),
                Event::Html(html) => {
                    let text = html.trim().to_ascii_lowercase();
                    if text.contains("pagebreak") || text.contains("page-break") {
                        blocks.push(json!({"type": "page_break"}));
                    } else if text.contains("<!-- toc") {
                        blocks.push(json!({"type": "toc"}));
                    } else if !text.is_empty() && !text.starts_with("<!--") {
                        json::warn(
                            self.warnings,
                            format!(
                                "{}: HTML blocks are ignored; use the KGen blocks.",
                                self.path
                            ),
                        );
                    }
                }
                Event::TaskListMarker(done) => blocks.push(json!({"checked": done})),
                _ => {}
            }
        }
        flush(&mut loose, &mut blocks);
        Ok(blocks)
    }

    fn start(&mut self, tag: Tag<'_>, blocks: &mut Vec<Value>) -> Result<(), String> {
        match tag {
            Tag::Paragraph => {
                let (spans, images) = self.inline(TagEnd::Paragraph);
                if let [span] = &spans[..]
                    && span.math
                {
                    blocks.push(json!({"type": "math", "tex": span.text}));
                } else if !is_blank(&spans) {
                    blocks.push(json!({"type": "paragraph", "text": values(&spans)}));
                }
                match images.len() {
                    0 => {}
                    1 => blocks.extend(images),
                    // Several pictures together go side by side.
                    _ => {
                        let columns: Vec<_> =
                            images.into_iter().map(|image| json!([image])).collect();
                        blocks.push(json!({"type": "columns", "columns": columns}));
                    }
                }
            }
            Tag::Heading { level, id, .. } => {
                let (spans, _) = self.inline(TagEnd::Heading(level));
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                let mut heading =
                    json!({"type": "heading", "level": level, "text": values(&spans)});
                if let Some(id) = id {
                    heading["id"] = id.as_ref().into();
                }
                blocks.push(heading);
            }
            Tag::BlockQuote(kind) => {
                let inner = self.blocks(Some(TagEnd::BlockQuote(kind)))?;
                blocks.push(match kind {
                    None => json!({"type": "quote", "blocks": inner}),
                    Some(kind) => {
                        let kind = match kind {
                            BlockQuoteKind::Note => "note",
                            BlockQuoteKind::Tip => "tip",
                            BlockQuoteKind::Important => "important",
                            BlockQuoteKind::Warning => "warning",
                            BlockQuoteKind::Caution => "danger",
                        };
                        json!({"type": "callout", "kind": kind, "blocks": inner})
                    }
                });
            }
            Tag::CodeBlock(kind) => {
                let mut code = String::new();
                for event in self.events.by_ref() {
                    match event {
                        Event::Text(text) => code.push_str(&text),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split([' ', ',']).next().unwrap_or_default().to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                if matches!(language.as_str(), "kgen" | "chart") {
                    let mut value: Value = serde_json::from_str(&code).map_err(|error| {
                        format!(
                            "{}: the {language} block is not valid JSON: {error}",
                            self.path
                        )
                    })?;
                    if language == "chart" {
                        value["type"] = "chart".into();
                    }
                    match value {
                        Value::Array(list) => blocks.extend(list),
                        value => blocks.push(value),
                    }
                } else {
                    blocks.push(json!({"type": "code", "language": language, "code": code}));
                }
            }
            Tag::List(start) => {
                let ordered = start.is_some();
                let mut items = Vec::new();
                let mut loose = false;
                let mut tasks = false;
                while let Some(event) = self.events.next() {
                    match event {
                        Event::End(TagEnd::List(_)) => break,
                        Event::Start(Tag::Item) => {
                            loose |=
                                matches!(self.events.peek(), Some(Event::Start(Tag::Paragraph)));
                            let mut inner = self.blocks(Some(TagEnd::Item))?;
                            let mut item = Map::new();
                            if let Some(at) = inner
                                .iter()
                                .position(|block| block.get("checked").is_some())
                            {
                                tasks = true;
                                let done = inner.remove(at);
                                item.insert("checked".into(), done["checked"].clone());
                            }
                            if inner
                                .first()
                                .is_some_and(|block| block["type"] == "paragraph")
                            {
                                item.insert("text".into(), inner.remove(0)["text"].take());
                            }
                            if !inner.is_empty() {
                                item.insert("blocks".into(), inner.into());
                            }
                            items.push(Value::Object(item));
                        }
                        _ => {}
                    }
                }
                if items.is_empty() {
                    return Ok(());
                }
                let style = match (ordered, tasks) {
                    (true, _) => "number",
                    (_, true) => "check",
                    _ => "bullet",
                };
                let mut list =
                    json!({"type": "list", "style": style, "items": items, "loose": loose});
                if let Some(start) = start.filter(|start| *start != 1) {
                    list["start"] = start.into();
                }
                blocks.push(list);
            }
            Tag::Table(aligns) => {
                let mut rows: Vec<Vec<Value>> = Vec::new();
                while let Some(event) = self.events.next() {
                    match event {
                        Event::End(TagEnd::Table) => break,
                        Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                        Event::Start(Tag::TableCell) => {
                            let (spans, _) = self.inline(TagEnd::TableCell);
                            if let Some(row) = rows.last_mut() {
                                row.push(values(&spans));
                            }
                        }
                        _ => {}
                    }
                }
                if rows.is_empty() {
                    return Ok(());
                }
                let columns: Vec<_> = rows
                    .remove(0)
                    .into_iter()
                    .zip(aligns)
                    .map(|(header, align)| {
                        let mut column = json!({"header": header});
                        let align = match align {
                            Alignment::None => return column,
                            Alignment::Left => "left",
                            Alignment::Center => "center",
                            Alignment::Right => "right",
                        };
                        column["align"] = align.into();
                        column
                    })
                    .collect();
                blocks.push(json!({"type": "table", "columns": columns, "rows": rows}));
            }
            Tag::FootnoteDefinition(name) => {
                let inner = self.blocks(Some(TagEnd::FootnoteDefinition))?;
                let mut text = Vec::new();
                for block in &inner {
                    if let Some(spans) = block["text"].as_array() {
                        if !text.is_empty() {
                            text.push(json!({"text": " "}));
                        }
                        text.extend(spans.iter().cloned());
                    }
                }
                self.notes.insert(name.to_string(), text.into());
            }
            Tag::DefinitionList => {
                let mut title = Value::Null;
                while let Some(event) = self.events.next() {
                    match event {
                        Event::End(TagEnd::DefinitionList) => break,
                        Event::Start(Tag::DefinitionListTitle) => {
                            let (mut spans, _) = self.inline(TagEnd::DefinitionListTitle);
                            spans.iter_mut().for_each(|span| span.bold = true);
                            title = values(&spans);
                        }
                        Event::Start(Tag::DefinitionListDefinition) => {
                            let inner = self.blocks(Some(TagEnd::DefinitionListDefinition))?;
                            if !title.is_null() {
                                blocks.push(json!({
                                    "type": "paragraph",
                                    "text": title.take(),
                                    "keep_with_next": true,
                                }));
                            }
                            for mut block in inner {
                                if block["type"] == "paragraph" {
                                    block["indent"] = 14.into();
                                    block["gap"] = 1.into();
                                }
                                blocks.push(block);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Tag::MetadataBlock(MetadataBlockKind::YamlStyle) => {
                for event in self.events.by_ref() {
                    match event {
                        Event::End(_) => break,
                        Event::Text(text) => {
                            for line in text.lines() {
                                let Some((name, value)) = line.split_once(':') else {
                                    continue;
                                };
                                let value = value.trim().trim_matches(['"', '\'']).to_owned();
                                let slot = match name.trim() {
                                    "title" => &mut self.front.title,
                                    "subtitle" => &mut self.front.subtitle,
                                    "author" => &mut self.front.author,
                                    "date" => &mut self.front.date,
                                    _ => continue,
                                };
                                *slot = Some(value).filter(|value| !value.is_empty());
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn flush(inline: &mut Inline, blocks: &mut Vec<Value>) {
    let spans = std::mem::take(inline).spans;
    if !is_blank(&spans) {
        blocks.push(json!({"type": "paragraph", "text": values(&spans)}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_becomes_blocks() {
        let text = "---\ntitle: Informe\nauthor: \"Ana\"\n---\n# Uno {#uno}\n\nHola **mundo**[^1].\n\n- a\n- b\n  1. c\n\n- [x] hecho\n\n> [!TIP]\n> Consejo\n\n| A | B |\n|---|--:|\n| x | 1 |\n\n$$x^2$$\n\n![Alt](a.png \"Pie\")\n\n```chart\n{\"kind\":\"bar\",\"data\":[[\"a\",1]]}\n```\n\n<!-- pagebreak -->\n\n[^1]: Nota.\n";
        let parsed = parse(text, "markdown", &Warnings::default()).unwrap();
        let kinds: Vec<_> = parsed
            .blocks
            .iter()
            .map(|block| block["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            [
                "heading",
                "paragraph",
                "list",
                "callout",
                "table",
                "math",
                "image",
                "chart",
                "page_break"
            ]
        );
        assert_eq!(parsed.front.title.as_deref(), Some("Informe"));
        assert_eq!(parsed.front.author.as_deref(), Some("Ana"));
        assert_eq!(parsed.blocks[0]["id"], "uno");
        assert_eq!(parsed.blocks[1]["text"][2]["note"], "1");
        assert_eq!(parsed.blocks[1]["text"][2]["note_text"][0]["text"], "Nota.");
        assert_eq!(parsed.blocks[4]["columns"][1]["align"], "right");
        assert_eq!(parsed.blocks[6]["caption"], "Pie");
    }

    #[test]
    fn broken_blocks_explain_the_error() {
        let error = parse("```kgen\n{oops}\n```", "markdown", &Warnings::default())
            .err()
            .unwrap();
        assert!(error.contains("not valid JSON"), "{error}");
    }
}
