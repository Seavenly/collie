//! Image bytes stay out of normal history pages. An explicit request may
//! read an embedded image from a visible record, never a referenced URL.
use super::{File, WINDOW, parse};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use collie_protocol::chat::Kind;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

pub(super) fn images(record: &Value, codex: bool) -> Vec<&str> {
    let parts = if codex {
        let p = &record["payload"];
        match p["type"].as_str() {
            Some("message") => &p["content"],
            Some("function_call_output" | "custom_tool_call_output") => &p["output"],
            _ => return vec![],
        }
    } else {
        &record["message"]["content"]
    };
    let mut found = Vec::new();
    for block in parts.as_array().into_iter().flatten() {
        if block["type"] == "tool_result" {
            found.extend(
                block["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(data),
            );
        } else if let Some(encoded) = data(block) {
            found.push(encoded)
        }
    }
    found.truncate(8);
    found
}

fn data(b: &Value) -> Option<&str> {
    match b["type"].as_str()? {
        "image" if b["source"]["type"] == "base64" => b["source"]["data"].as_str(),
        "input_image" | "output_image" => {
            let url = b["image_url"].as_str()?;
            url.strip_prefix("data:image/png;base64,")
                .or_else(|| url.strip_prefix("data:image/jpeg;base64,"))
        }
        _ => None,
    }
}

pub(super) fn read(
    file: &mut File,
    id: &str,
    codex: bool,
    offset: u64,
    index: usize,
) -> Result<Vec<u8>> {
    ensure!(offset < file.metadata()?.len(), "Invalid attachment");
    file.seek(SeekFrom::Start(offset.saturating_sub(1)))?;
    if offset > 0 {
        let mut boundary = [0];
        file.read_exact(&mut boundary)?;
        ensure!(boundary == [b'\n'], "Invalid record");
    }
    let mut line = Vec::new();
    BufReader::new(file.take(WINDOW)).read_until(b'\n', &mut line)?;
    ensure!(line.ends_with(b"\n"), "Incomplete record");
    let record = serde_json::from_slice(&line)?;
    ensure!(
        parse::parse(&record, codex, id, offset)
            .iter()
            .any(|e| matches!(
                e.kind,
                Kind::User | Kind::Assistant | Kind::Progress | Kind::Result
            )),
        "Not a visible message"
    );
    let data = images(&record, codex);
    let bytes = STANDARD.decode(data.get(index).context("Missing attachment")?)?;
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "Unsupported image"
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    #[test]
    fn attachments_require_a_visible_complete_record_boundary() -> Result<()> {
        let mut file = tempfile::tempfile()?;
        let block = json!({"type":"image","source":{"type":"base64","data":"iVBORw0KGgo="}});
        let record = json!({"sessionId":"one","type":"user","message":{"content":[block]}});
        writeln!(file, "{record}")?;
        assert_eq!(read(&mut file, "one", false, 0, 0)?, b"\x89PNG\r\n\x1a\n");
        assert!(read(&mut file, "two", false, 0, 0).is_err());
        assert!(read(&mut file, "one", false, 1, 0).is_err());
        assert!(read(&mut file, "one", false, 0, 1).is_err());
        let codex = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
            {"type":"input_image","image_url":"https://example.invalid/remote.jpg"},
            {"type":"input_image","image_url":"data:image/jpeg;base64,/9j/"}
        ]}});
        let offset = file.seek(SeekFrom::End(0))?;
        writeln!(file, "{codex}")?;
        assert_eq!(read(&mut file, "test", true, offset, 0)?, [255, 216, 255]);
        Ok(())
    }
}
