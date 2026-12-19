//! "Text actions": pull text and QR codes out of a snip.
//!
//! Windows uses the OCR engine that ships with the OS (no downloads, works
//! offline). On macOS and Linux Krab shells out to `tesseract` if installed.
//! QR codes are decoded in-process on every platform.

use crate::geom::RectF;
use crate::output::Image;

/// A recognized word and where it is (image pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub rect: RectF,
}

/// What text can be translated to: Google's language code and the name.
pub const LANGUAGES: [(&str, &str); 33] = [
    ("de", "German"),
    ("en", "English"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("ru", "Russian"),
    ("tr", "Turkish"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("no", "Norwegian"),
    ("fi", "Finnish"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("id", "Indonesian"),
    ("af", "Afrikaans"),
    ("cs", "Czech"),
    ("sk", "Slovak"),
    ("uk", "Ukrainian"),
    ("ro", "Romanian"),
    ("hu", "Hungarian"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("vi", "Vietnamese"),
    ("th", "Thai"),
];

/// The name of a language code from [`LANGUAGES`].
pub fn language_name(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or("German", |(_, name)| name)
}

/// A translated OCR line and its position in the selected image.
#[derive(Clone, Debug, PartialEq)]
pub struct Translation {
    pub text: String,
    pub rect: RectF,
}

/// The words of one line of text, left to right.
pub type Line = Vec<Word>;

fn lines_to_text(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|l| {
            l.iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Luma of a pixel, with transparency flattened onto white.
fn luma(p: &[u8]) -> u8 {
    let a = p[3] as u32;
    let f = |c: u8| (c as u32 * a + 255 * (255 - a)) / 255;
    ((f(p[0]) * 299 + f(p[1]) * 587 + f(p[2]) * 114) / 1000) as u8
}

#[derive(Debug)]
pub(crate) struct QrCode {
    pub text: String,
    // Relative coordinates survive overlay surface resizes.
    pub bounds: RectF,
}

pub(crate) fn detect_qr(w: usize, h: usize, gray: impl FnMut(usize, usize) -> u8) -> Vec<QrCode> {
    if w < 21 || h < 21 {
        return Vec::new();
    }
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, gray);
    prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| {
            let (_, text) = grid.decode().ok()?;
            let xs = grid.bounds.map(|p| p.x);
            let ys = grid.bounds.map(|p| p.y);
            let x = *xs.iter().min()? as f32;
            let y = *ys.iter().min()? as f32;
            let bounds = RectF::new(
                x / w as f32,
                y / h as f32,
                (*xs.iter().max()? as f32 - x) / w as f32,
                (*ys.iter().max()? as f32 - y) / h as f32,
            );
            Some(QrCode { text, bounds })
        })
        .collect()
}

pub fn read_qr_codes(img: &Image) -> Vec<String> {
    let w = img.w as usize;
    detect_qr(w, img.h as usize, |x, y| {
        let i = (y * w + x) * 4;
        luma(&img.rgba[i..i + 4])
    })
    .into_iter()
    .map(|code| code.text)
    .collect()
}

/// Preserve QR payloads verbatim. Only run OCR when no code decoded.
pub fn extract_text(img: &Image) -> Result<String, String> {
    let codes = read_qr_codes(img);
    if !codes.is_empty() {
        return Ok(codes.join("\n"));
    }
    Ok(lines_to_text(&recognize(img)?).trim().to_owned())
}

/// Translate the lines of text in `img` with Google Translate, keeping where
/// each line is, so the translation can be put in its place.
pub fn translate_lines(img: &Image, language: &str) -> Result<Vec<Translation>, String> {
    let lines: Vec<Translation> = recognize(img)?
        .iter()
        .filter_map(|line| {
            let rect = line.iter().map(|w| w.rect).reduce(|a, b| a.union(&b))?;
            let words: Vec<&str> = line.iter().map(|w| w.text.as_str()).collect();
            let text = words.join(" ").replace('\n', " ");
            (!text.trim().is_empty()).then_some(Translation { text, rect })
        })
        .collect();
    if lines.is_empty() {
        return Ok(lines);
    }
    // All lines in one request: quicker, and they are understood together.
    let source: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let answer = translate_text(&source.join("\n"), language)?;
    let translated: Vec<&str> = answer.trim_end().split('\n').collect();
    if translated.len() != lines.len() {
        return Err("Google Translate mixed up the lines. Try a smaller area.".into());
    }
    Ok(lines
        .into_iter()
        .zip(translated)
        .map(|(line, text)| Translation {
            text: text.trim().to_string(),
            ..line
        })
        .collect())
}

fn translate_text(text: &str, language: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t",
        crate::output::url_encode(language)
    );
    // The text goes through the pipe: command lines have a length limit and
    // are visible to other programs.
    let mut child = crate::update::curl()
        .args(["--max-time", "20", "--data-binary", "@-", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Translation needs curl: {e}"))?;
    let body = format!("q={}", crate::output::url_encode(text));
    let sent = child
        .stdin
        .take()
        .ok_or("Could not talk to curl")?
        .write_all(body.as_bytes());
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() || sent.is_err() {
        return Err("Could not reach Google Translate".into());
    }
    parse_translation(&out.stdout)
}

/// The answer is nested lists; the first holds [translated, original, ...]
/// pieces that only need joining.
fn parse_translation(answer: &[u8]) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_slice(answer).map_err(|_| "Google Translate gave no usable answer")?;
    let text: String = value[0]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part[0].as_str())
        .collect();
    if text.is_empty() {
        return Err("Google Translate returned no text".into());
    }
    Ok(text)
}

/// OCR engines do much better on large glyphs; screen text is small.
#[cfg_attr(not(windows), allow(dead_code))]
fn upscale_factor(w: u32, h: u32, max_dim: u32) -> u32 {
    let longest = w.max(h).max(1);
    if longest * 3 <= max_dim && longest < 900 {
        3
    } else if longest * 2 <= max_dim && longest < 2600 {
        2
    } else {
        1
    }
}

/// Recognize the text in `img`, line by line, with word positions.
#[cfg(windows)]
pub fn recognize(img: &Image) -> Result<Vec<Line>, String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::DataWriter;

    let run = || -> windows::core::Result<Vec<Line>> {
        let max_dim = OcrEngine::MaxImageDimension()?;
        let k = upscale_factor(img.w, img.h, max_dim);
        let (w, h) = (img.w * k, img.h * k);
        if w > max_dim || h > max_dim {
            return Ok(Vec::new());
        }
        // BGRA, flattened on white, nearest-neighbour upscaled.
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let row = ((y / k) * img.w) as usize;
            for x in 0..w {
                let i = (row + (x / k) as usize) * 4;
                let p = &img.rgba[i..i + 4];
                let a = p[3] as u32;
                let f = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
                bgra.extend_from_slice(&[f(p[2]), f(p[1]), f(p[0]), 255]);
            }
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bgra)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            w as i32,
            h as i32,
        )?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let result = engine.RecognizeAsync(&bitmap)?.get()?;
        let kf = k as f32;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            let mut words = Vec::new();
            for word in line.Words()? {
                let r = word.BoundingRect()?;
                words.push(Word {
                    text: word.Text()?.to_string(),
                    rect: RectF::new(r.X / kf, r.Y / kf, r.Width / kf, r.Height / kf),
                });
            }
            lines.push(words);
        }
        Ok(lines)
    };
    run().map_err(|e| format!("Text recognition failed: {}", e.message()))
}

/// Recognize the text in `img`, line by line, with word positions.
#[cfg(not(windows))]
pub fn recognize(img: &Image) -> Result<Vec<Line>, String> {
    use std::process::{Command, Stdio};
    let path = std::env::temp_dir().join(format!("krab-ocr-{}.png", std::process::id()));
    img.save(&path, 100)?;
    let out = Command::new("tesseract")
        .arg(&path)
        .arg("stdout")
        .arg("tsv")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let _ = std::fs::remove_file(&path);
    match out {
        Ok(o) if o.status.success() => Ok(parse_tsv(&String::from_utf8_lossy(&o.stdout))),
        Ok(_) => Err("tesseract could not read this image".into()),
        Err(_) => {
            Err("Text recognition needs the `tesseract` command (install tesseract-ocr)".into())
        }
    }
}

/// Words from tesseract's TSV output, grouped into lines.
#[cfg_attr(windows, allow(dead_code))]
fn parse_tsv(tsv: &str) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut current: Option<(u32, u32, u32)> = None;
    for row in tsv.lines().skip(1) {
        let f: Vec<&str> = row.split('\t').collect();
        if f.len() < 12 || f[0] != "5" {
            continue;
        }
        let text = f[11].trim();
        if text.is_empty() {
            continue;
        }
        let num = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
        let key = (num(2) as u32, num(3) as u32, num(4) as u32);
        if current != Some(key) {
            lines.push(Vec::new());
            current = Some(key);
        }
        if let Some(line) = lines.last_mut() {
            line.push(Word {
                text: text.to_string(),
                rect: RectF::new(num(6), num(7), num(8), num(9)),
            });
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translations_are_joined_from_their_pieces() {
        let answer = r#"[[["Hallo\n","Hello\n",null],["Welt","World",null]],null,"en"]"#;
        assert_eq!(parse_translation(answer.as_bytes()).unwrap(), "Hallo\nWelt");
        assert!(parse_translation(b"<html>").is_err());
        assert!(parse_translation(b"[[]]").is_err());
    }

    #[test]
    fn tesseract_tsv_becomes_lines_of_words() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                   4\t1\t1\t1\t1\t0\t10\t10\t200\t20\t-1\t\n\
                   5\t1\t1\t1\t1\t1\t10\t10\t50\t20\t96\tHello\n\
                   5\t1\t1\t1\t1\t2\t70\t10\t60\t20\t95\tKrab\n\
                   5\t1\t1\t1\t2\t1\t10\t40\t80\t20\t91\tsecond\n";
        let lines = parse_tsv(tsv);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0][1].text, "Krab");
        assert_eq!(lines[0][1].rect, RectF::new(70.0, 10.0, 60.0, 20.0));
        assert_eq!(lines_to_text(&lines), "Hello Krab\nsecond");
    }

    #[test]
    fn upscale_respects_engine_limit() {
        assert_eq!(upscale_factor(300, 100, 10_000), 3);
        assert_eq!(upscale_factor(1920, 1080, 10_000), 2);
        assert_eq!(upscale_factor(4000, 2000, 10_000), 1);
        assert_eq!(upscale_factor(800, 600, 1000), 1);
    }

    #[test]
    fn blank_image_has_no_qr_codes() {
        let img = Image {
            w: 64,
            h: 64,
            rgba: vec![255; 64 * 64 * 4],
        };
        assert!(read_qr_codes(&img).is_empty());
    }
}
