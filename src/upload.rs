//! Temporary public links via https://tmpfiles.org/api.
use crate::output::Image;
use std::io::Write;
use std::process::Stdio;

pub fn upload(img: &Image) -> Result<String, String> {
    let bytes = img.encode("png", 92)?;
    if bytes.len() > 100_000_000 {
        return Err("The PNG exceeds the 100 MB upload limit".into());
    }
    // curl buffers @- before sending the multipart request. No temporary screenshot on disk.
    let mut child = crate::update::curl()
        .args([
            "--no-location",
            "--max-time",
            "120",
            "--form",
            "file=@-;filename=snip.png;type=image/png",
            "--form-string",
            "expire=10800",
            "https://tmpfiles.org/api/v1/upload",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start curl for upload: {e}"))?;
    let written = child.stdin.take().unwrap().write_all(&bytes);
    drop(bytes);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(6) => "Cannot resolve tmpfiles.org. Check your DNS connection.".into(),
            Some(28) => "Upload to tmpfiles.org timed out".into(),
            _ => String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    written.map_err(|e| format!("Could not send PNG to curl: {e}"))?;
    parse_link(&out.stdout)
}

fn parse_link(answer: &[u8]) -> Result<String, String> {
    let response: serde_json::Value =
        serde_json::from_slice(answer).map_err(|_| "Invalid response from tmpfiles.org")?;
    if response["status"] != "success" {
        return Err("tmpfiles.org rejected the upload".into());
    }
    let url = response["data"]["url"].as_str().unwrap_or_default();
    let id = url
        .strip_prefix("https://tmpfiles.org/")
        .and_then(|path| path.strip_suffix("/snip.png"))
        .filter(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        });
    if id.is_none() {
        return Err("Invalid image link from tmpfiles.org".into());
    }
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_or_error() {
        let link = "https://tmpfiles.org/wQA3/snip.png";
        let reply =
            |url: &str| serde_json::json!({"status":"success","data":{"url":url}}).to_string();
        assert_eq!(parse_link(reply(link).as_bytes()).unwrap(), link);
        for bad in [
            "https://tmpfiles.org.example/abc/snip.png",
            "https://tmpfiles.org/../snip.png",
            "https://tmpfiles.org//snip.png",
            "",
        ] {
            assert!(parse_link(reply(bad).as_bytes()).is_err());
        }
        assert!(parse_link(b"Internal error").is_err());
        assert!(parse_link(reply(link).replace("success", "error").as_bytes()).is_err());
    }

    #[test]
    #[ignore]
    fn live_upload() {
        let img = Image {
            w: 1,
            h: 1,
            rgba: vec![255, 0, 0, 255],
        };
        let link = upload(&img).unwrap();
        let mut cmd = crate::update::curl();
        cmd.args(["--max-time", "15", &link]);
        let page = crate::update::run(cmd).unwrap();
        assert!(String::from_utf8_lossy(&page).contains("img_preview"));
    }
}
