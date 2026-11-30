//! Upload a snip to a free image host and get a link back.
//!
//! Two hosts, both free and without an account:
//! - Litterbox deletes the image again after 1, 12, 24 or 72 hours.
//! - Catbox keeps it for good (it cannot be deleted later).
//!
//! Anyone who has the link can see the image.

use crate::output::Image;

/// How long an uploaded snip stays online: `1h`, `12h`, `24h`, `72h` or
/// `forever`.
pub const KEEP: [&str; 5] = ["1h", "12h", "24h", "72h", "forever"];

/// A known value of [`KEEP`]; anything else becomes `24h`.
pub fn normalize(keep: &str) -> &'static str {
    let k = keep.trim().to_ascii_lowercase();
    KEEP.iter().copied().find(|v| *v == k).unwrap_or("24h")
}

/// Upload `img` as PNG and return the link.
pub fn upload(img: &Image, keep: &str) -> Result<String, String> {
    let bytes = img.encode("png", 92)?;
    let path = std::env::temp_dir().join(format!(
        "krab-upload-{}-{}.png",
        std::process::id(),
        chrono::Local::now().format("%H%M%S%3f")
    ));
    std::fs::write(&path, bytes).map_err(|e| format!("could not write a temporary file: {e}"))?;
    let result = send(&path, normalize(keep));
    let _ = std::fs::remove_file(&path);
    result
}

fn send(path: &std::path::Path, keep: &str) -> Result<String, String> {
    let mut cmd = crate::update::curl();
    cmd.args(["--max-time", "120"])
        .args(["--form-string", "reqtype=fileupload"]);
    if keep == "forever" {
        cmd.arg("https://catbox.moe/user/api.php");
    } else {
        cmd.arg("--form-string")
            .arg(format!("time={keep}"))
            .arg("https://litterbox.catbox.moe/resources/internals/api.php");
    }
    // `-F name=@file` reads the file; the path is ours, not user input.
    cmd.arg("--form")
        .arg(format!("fileToUpload=@{}", path.display()));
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
            parse_link("https://litter.catbox.moe/abc123.png\n"),
            Ok("https://litter.catbox.moe/abc123.png".into())
        );
        assert!(parse_link("").is_err());
        assert!(parse_link("Internal error").is_err());
        assert!(parse_link("https://a b").is_err());
    }

    #[test]
    fn keep_values() {
        assert_eq!(normalize("1H"), "1h");
        assert_eq!(normalize("forever"), "forever");
        assert_eq!(normalize("week"), "24h");
    }

    /// Uploads a tiny image to Litterbox (gone after an hour).
    /// Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_upload() {
        let img = Image {
            w: 1,
            h: 1,
            rgba: vec![255, 0, 0, 255],
        };
        let link = upload(&img, "1h").unwrap();
        assert!(link.starts_with("https://"), "{link}");
    }
}
