use crate::{normalized, Book, Chapter};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(s)) => Ok(s),
        _ => Err(format!("Kobo JSON 的 {key} 必須是字串")),
    }
}

fn literal(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\\' | '`' | '*' | '_' | '[' | ']' | '#' | '!' | '~' | '|' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

struct Entry {
    progress: f64,
    order: usize,
    quote: String,
    note: String,
}
struct Group {
    filename: String,
    title: String,
    index: Option<u64>,
    entries: Vec<Entry>,
}

/// Parses a complete, observed Kobo Reading Services annotations response.
/// A non-null/missing continuation token is rejected rather than exporting a partial book.
pub fn parse_annotations_json(input: &str, title: &str) -> Result<Book, String> {
    if title.trim().is_empty() || title.chars().any(char::is_control) {
        return Err("--title 必須是非空的單行書名".into());
    }
    let root: Value =
        serde_json::from_str(input).map_err(|_| "輸入不是有效的 Kobo JSON（不顯示原始資料）")?;
    if root.get("nextPageOffsetToken") != Some(&Value::Null) {
        return Err("缺少終止分頁資訊或分頁尚未完成；不能輸出不完整書籍".into());
    }
    let annotations = root
        .get("annotations")
        .and_then(Value::as_array)
        .ok_or("Kobo JSON 缺少 annotations 陣列")?;
    let mut groups: Vec<Group> = vec![];
    let mut ids: HashMap<String, Value> = HashMap::new();
    let mut duplicates = 0;
    for (order, a) in annotations.iter().enumerate() {
        let kind = text(a, "type")?.to_ascii_lowercase();
        if kind == "dogear" {
            continue;
        }
        if kind != "highlight" && kind != "note" {
            return Err("遇到未知 annotation type；請先確認 schema".into());
        }
        let id = text(a, "id")?;
        if id.is_empty() {
            return Err("annotation 缺少穩定 id".into());
        }
        if let Some(previous) = ids.get(id) {
            if previous != a {
                return Err("相同 annotation id 出現不同內容；請重新取得一致快照".into());
            }
            duplicates += 1;
            continue;
        }
        ids.insert(id.into(), a.clone());
        let quote = text(a, "highlightedText")?.trim();
        let note = text(a, "noteText")?.trim();
        if quote.is_empty() && note.is_empty() {
            return Err("highlight／note 沒有文字；拒絕靜默遺漏資料".into());
        }
        let span = &a["location"]["span"];
        let cfi = &a["location"]["cfi"];
        let filename = text(span, "chapterFilename")?;
        let filename = if filename.is_empty() {
            text(cfi, "chapterFilename")?
        } else {
            filename
        };
        let chapter_title = text(span, "chapterTitle")?;
        let chapter_title = if chapter_title.is_empty() {
            text(cfi, "chapterTitle")?
        } else {
            chapter_title
        };
        if filename.is_empty() {
            return Err("annotation 缺少 chapterFilename，無法可靠依章節分組".into());
        }
        let index_value = span.get("chapterIndex").or_else(|| cfi.get("chapterIndex"));
        let index = match index_value {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or("chapterIndex 必須為非負整數")?),
        };
        let progress = match span.get("chapterProgress") {
            None | Some(Value::Null) => f64::INFINITY,
            Some(v) => v
                .as_f64()
                // Observed real Kobo response contains 1.015152; do not clamp
                // or drop a valid annotation because of client rounding/layout.
                .filter(|p| p.is_finite() && *p >= 0.0)
                .ok_or("chapterProgress 必須為非負有限數值")?,
        };
        let pos = if let Some(pos) = groups.iter().position(|g| g.filename == filename) {
            pos
        } else {
            groups.push(Group {
                filename: filename.into(),
                title: if chapter_title.is_empty() {
                    filename.into()
                } else {
                    chapter_title.into()
                },
                index,
                entries: vec![],
            });
            groups.len() - 1
        };
        if let (Some(previous), Some(current)) = (groups[pos].index, index) {
            if previous != current {
                return Err("相同 chapterFilename 的 chapterIndex 不一致".into());
            }
        }
        if groups[pos].index.is_none() {
            groups[pos].index = index;
        }
        groups[pos].entries.push(Entry {
            progress,
            order,
            quote: quote.into(),
            note: note.into(),
        });
    }
    // Sort by the server chapter index; stable input order is retained when unavailable.
    groups.sort_by_key(|g| g.index.unwrap_or(u64::MAX));
    let mut chapters = vec![];
    for mut group in groups {
        group.entries.sort_by(|a, b| {
            a.progress
                .total_cmp(&b.progress)
                .then(a.order.cmp(&b.order))
        });
        let mut seen = HashSet::new();
        let mut rendered = vec![];
        for e in group.entries {
            if !seen.insert((normalized(&e.quote), normalized(&e.note))) {
                duplicates += 1;
                continue;
            }
            let quote = if e.quote.is_empty() {
                "（僅有筆記，無劃線文字）"
            } else {
                &e.quote
            };
            let mut block = quote
                .lines()
                .map(|l| format!("> {}", literal(l)))
                .collect::<Vec<_>>()
                .join("\n");
            if !e.note.is_empty() {
                block.push_str("\n\n筆記：\n\n");
                block.push_str(
                    &e.note
                        .lines()
                        .map(|l| format!("> {}", literal(l)))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
            }
            rendered.push(block);
        }
        chapters.push(Chapter {
            title: literal(&group.title.replace(['\r', '\n'], " ")),
            annotations: rendered,
        });
    }
    if chapters.is_empty() {
        return Err("沒有可匯出的 highlights／notes".into());
    }
    Ok(Book {
        title: literal(title.trim()),
        chapters,
        duplicates,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/annotations.json")).unwrap()
    }
    #[test]
    fn groups_by_filename_and_orders_by_chapter_index() {
        let b = parse_annotations_json(&sample().to_string(), "測試書籍").unwrap();
        assert_eq!(b.chapters.len(), 2);
        assert_eq!(b.chapters[0].title, "同名章節");
        assert!(b.chapters[0].annotations[0].contains("第一段"));
        assert_eq!(b.duplicates, 1);
    }
    #[test]
    fn rejects_partial_and_unknown_response() {
        let mut v = sample();
        v["nextPageOffsetToken"] = "next".into();
        assert!(parse_annotations_json(&v.to_string(), "書").is_err());
        v.as_object_mut().unwrap().remove("nextPageOffsetToken");
        assert!(parse_annotations_json(&v.to_string(), "書").is_err());
        assert!(parse_annotations_json("{}", "書").is_err());
    }
    #[test]
    fn preserves_distinct_notes_and_escapes_source_markup() {
        let mut v = sample();
        v["annotations"][0]["noteText"] = "<script> *筆記*".into();
        let b = parse_annotations_json(&v.to_string(), "書").unwrap();
        assert!(b.markdown().contains("&lt;script&gt; \\*筆記\\*"));
    }
    #[test]
    fn refuses_conflicting_ids_and_missing_chapter_identity() {
        let mut v = sample();
        let mut a = v["annotations"][0].clone();
        a["highlightedText"] = "衝突".into();
        v["annotations"].as_array_mut().unwrap().push(a);
        assert!(parse_annotations_json(&v.to_string(), "書").is_err());
        let mut v = sample();
        v["annotations"][0]["location"] = Value::Null;
        assert!(parse_annotations_json(&v.to_string(), "書").is_err());
    }

    #[test]
    fn accepts_real_world_progress_above_one() {
        let mut v = sample();
        v["annotations"][0]["location"]["span"]["chapterProgress"] = 1.015152.into();
        assert!(parse_annotations_json(&v.to_string(), "書").is_ok());
        v["annotations"][0]["location"]["span"]["chapterProgress"] = (-0.1).into();
        assert!(parse_annotations_json(&v.to_string(), "書").is_err());
    }

    #[test]
    fn same_quote_with_different_note_is_retained() {
        let mut v = sample();
        let mut extra = v["annotations"][1].clone();
        extra["id"] = "another-note".into();
        extra["noteText"] = "不同筆記".into();
        v["annotations"].as_array_mut().unwrap().push(extra);
        let b = parse_annotations_json(&v.to_string(), "書").unwrap();
        assert_eq!(b.chapters[0].annotations.len(), 2);
        assert!(b.markdown().contains("不同筆記"));
    }

    #[test]
    fn supports_note_only_and_cfi_location() {
        let mut v = sample();
        let a = &mut v["annotations"][0];
        a["type"] = "note".into();
        a["highlightedText"] = Value::Null;
        a["noteText"] = "只有筆記".into();
        a["location"]["cfi"] = a["location"]["span"].clone();
        a["location"].as_object_mut().unwrap().remove("span");
        let b = parse_annotations_json(&v.to_string(), "書").unwrap();
        assert!(b.markdown().contains("只有筆記"));
    }

    #[test]
    fn exact_duplicate_id_is_counted_once() {
        let mut v = sample();
        let a = v["annotations"][0].clone();
        v["annotations"].as_array_mut().unwrap().push(a);
        let b = parse_annotations_json(&v.to_string(), "書").unwrap();
        assert_eq!(b.duplicates, 2);
        assert_eq!(b.chapters[1].annotations.len(), 1);
    }
}
