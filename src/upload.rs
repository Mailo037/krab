//! Upload a snip to a free image host and get a link back.
//!
//! The host is uguu.se: free, no account, and the image is deleted again
//! after 3 hours. Anyone who has the link can see the image.

use crate::output::Image;

const HOST: &str = "https://uguu.se/upload?output=text";

/// Upload `img` as PNG and return the link.
pub fn upload(img: &Image) -> Result<String, String> {
    let bytes = img.encode("png", 92)?;
    let path = std::env::temp_dir().join(format!(
        "krab-upload-{}-{}.png",
        std::process::id(),
        chrono::Local::now().format("%H%M%S%3f")
    ));
    std::fs::write(&path, bytes).map_err(|e| format!("could not write a temporary file: {e}"))?;
    let result = send(&path);
    let _ = std::fs::remove_file(&path);
    result
}

fn send(path: &std::path::Path) -> Result<String, String> {
    let mut cmd = crate::update::curl();
    cmd.args(["--max-time", "120"]);
    // `-F name=@file` reads the file; the path is ours, not user input.
    cmd.arg("--form")
        .arg(format!("files[]=@{}", path.display()))
        .arg(HOST);
    let out = crate::update::run(cmd).map_err(|e| {
        if e.starts_with("curl is not installed") {
            "curl is not installed - install it to upload snips".into()
        } else {
            e
        }
    })?;
    parse_link(&String::from_utf8_lossy(&out))
}

/// The host answers with the bare link, or with an error message.
fn parse_link(answer: &str) -> Result<String, String> {
    let a = answer.trim();
    if a.starts_with("https://") && !a.contains(char::is_whitespace) {
        Ok(a.to_string())
    } else if a.is_empty() {
        Err("the upload service sent no link".into())
    } else {
        Err(a.chars().take(200).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_or_error() {
        assert_eq!(
            parse_link("https://h.uguu.se/abc123.png\n"),
            Ok("https://h.uguu.se/abc123.png".into())
        );
        assert!(parse_link("").is_err());
        assert!(parse_link("Internal error").is_err());
        assert!(parse_link("https://a b").is_err());
    }

    /// Uploads a tiny image (deleted by the host after 3 hours).
    /// Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_upload() {
        let img = Image {
            w: 1,
            h: 1,
            rgba: vec![255, 0, 0, 255],
        };
        let link = upload(&img).unwrap();
        assert!(link.starts_with("https://"), "{link}");
    }
}
