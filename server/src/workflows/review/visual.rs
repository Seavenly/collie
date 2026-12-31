use super::*;

pub(in crate::workflows) fn requested(job: &V) -> bool {
    if job["role"] != "verifier" {
        return false;
    }
    if job["lens"] == "overview" {
        return true;
    }
    if job["lens"] != "recheck" {
        return false;
    }
    let data = &job["data"];
    let items = data["items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    for note in data["annotations"].as_array().into_iter().flatten() {
        if !matches!(note["state"].as_str(), Some("changed" | "kept")) {
            continue;
        }
        let id = note["id"].as_str().unwrap_or_default();
        if id == "page.structure" {
            return true;
        }
        if let Some(key) = id.strip_prefix("item.")
            && let Some(item) = items.iter().find(|item| item["id"] == key)
            && item["figure"]["html"]
                .as_str()
                .is_some_and(|html| !html.is_empty())
        {
            return true;
        }
    }
    false
}

#[test]
fn only_recheck_disputed_figures() {
    let mut job = json!({"role":"verifier","lens":"recheck","data":{
        "items":[{"id":"a","figure":{"html":"<div>Diagram</div>"}}],
        "annotations":[{"id":"item.a","state":"supported"},{"id":"effort","state":"changed"}]}});
    assert!(!requested(&job));
    job["data"]["annotations"][0]["state"] = json!("changed");
    assert!(requested(&job));
    job["data"]["items"][0]["figure"]["html"] = json!("");
    assert!(!requested(&job));
}

fn browser() -> Option<std::path::PathBuf> {
    ["google-chrome", "chromium", "chromium-browser"]
        .into_iter()
        .find_map(host::executable)
        .or_else(|| {
            let mac = Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
            mac.is_file().then(|| mac.to_owned())
        })
}

// Use the same validated markup and layout as the report. The verdict and
// evidence are not part of the sheet and need not be sent to the browser.
fn preview(data: &V) -> Result<String> {
    let mut presentation = data.clone();
    presentation["summary"] = data["takeaway"].clone();
    let view = json!({"presentation":presentation,"entries":data["entries"],
        "target":"preview#1","head":"","counts":[0,0,0,0],"coverage_gaps":[],
        "coverage_notes":[],"optional_failures":[],"draft_blockers":[],
        "votes":{},"findings":[],"posture":"Preview","program":"quick"});
    page::html(&view, "")
}

async fn capture(browser: &Path, html: &str, dir: &Path) -> Result<Vec<u8>> {
    // Only the bundled measurement script may run. Never relax the published CSP.
    let nonce = host::random_hex::<16>()?;
    let source = html
        .replacen(
            "<html lang=\"en\">",
            "<html lang=\"en\" data-theme=\"dark\">",
            1,
        )
        .replacen(
            "default-src 'none';",
            &format!("default-src 'none'; script-src 'nonce-{nonce}';"),
            1,
        )
        .replace(
            "</body>",
            &format!(
                "<script nonce=\"{nonce}\">{}</script></body>",
                include_str!("page/inspect.js")
            ),
        );
    let path = dir.join("preview.html");
    fs::write(&path, source)?;
    let mut chrome = tokio::process::Command::new(browser);
    chrome
        .current_dir(dir)
        .env_clear()
        .env("HOME", dir)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-default-browser-check",
            "--no-first-run",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-sync",
            "--host-resolver-rules=MAP * ~NOTFOUND",
            "--hide-scrollbars",
            "--window-size=1200,1200",
            "--force-device-scale-factor=1",
            "--screenshot=figures.png",
        ])
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg(path);
    // Chrome can linger after writing the screenshot. Drop the isolated
    // process group when the PNG is complete, even on cancellation.
    let path = dir.join("figures.png");
    let complete = |png: &[u8]| png.ends_with(b"IEND\xae\x42\x60\x82");
    let png = tokio::select! {
        result = provider::output(chrome, 65536, 12, true) => {
            result?;
            fs::read(&path)?
        },
        png = async {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(png) = fs::read(&path) && complete(&png) {break png}
            }
        } => png,
    };
    ensure!(
        png.len() <= 1024 * 1024 && complete(&png) && png.starts_with(b"\x89PNG\r\n\x1a\n"),
        "Invalid screenshot"
    );
    Ok(png)
}

pub(in crate::workflows) async fn screenshot(data: &V) -> Result<Vec<u8>> {
    let browser = browser().context("No browser")?;
    let dir = tempfile::tempdir()?;
    capture(&browser, &preview(data)?, dir.path()).await
}

#[tokio::test]
#[ignore = "Requires local Chrome or Chromium"]
async fn dark_sheet_flags_invisible_connectors() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let html = include_str!("page/shell.html")
        .replace("<head>", r#"<head><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">"#)
        .replace("<!--CONTENT-->", r#"<figure id="picture"><svg viewBox="0 0 300 50">
            <path class="e" style="stroke:none" d="M10 25H200"/></svg></figure>"#);
    let png = capture(&browser().context("No browser")?, &html, dir.path()).await?;
    let sheet = image::load_from_memory(&png)?.to_rgb8();
    assert_eq!(sheet.dimensions(), (1200, 1200));
    assert_eq!(sheet.get_pixel(0, 0).0, [20, 21, 23]);
    // Amber warning text extends beyond the page.structure label.
    assert!((12..31).any(|y| (190..320).any(|x| sheet.get_pixel(x, y).0 == [231, 176, 79])));
    Ok(())
}
