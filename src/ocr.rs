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
    ("en", "English"),
    ("de", "German"),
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
        .map_or("English", |(_, name)| name)
}

/// The canonical flag emoji for a language code, useful to consumers that
/// render text with an emoji-capable font.
pub fn language_flag(code: &str) -> &'static str {
    match code {
        "en" => "🇬🇧",
        "de" => "🇩🇪",
        "fr" => "🇫🇷",
        "es" => "🇪🇸",
        "it" => "🇮🇹",
        "pt" => "🇵🇹",
        "ja" => "🇯🇵",
        "ko" => "🇰🇷",
        "zh-CN" => "🇨🇳",
        "zh-TW" => "🇹🇼",
        "nl" => "🇳🇱",
        "pl" => "🇵🇱",
        "ru" => "🇷🇺",
        "tr" => "🇹🇷",
        "ar" => "🇸🇦",
        "hi" => "🇮🇳",
        "sv" => "🇸🇪",
        "da" => "🇩🇰",
        "no" => "🇳🇴",
        "fi" => "🇫🇮",
        "el" => "🇬🇷",
        "he" => "🇮🇱",
        "id" => "🇮🇩",
        "af" => "🇿🇦",
        "cs" => "🇨🇿",
        "sk" => "🇸🇰",
        "uk" => "🇺🇦",
        "ro" => "🇷🇴",
        "hu" => "🇭🇺",
        "bg" => "🇧🇬",
        "ca" => "🏴󠁥󠁳󠁣󠁴󠁿",
        "vi" => "🇻🇳",
        "th" => "🇹🇭",
        _ => "🌐",
    }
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

/// Translate the lines of text in `img`, keeping where each line is so the
/// translation can be put in its place.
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
    let source: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let translated = translate_batch(&source, language)?;
    Ok(lines
        .into_iter()
        .zip(translated)
        .map(|(line, text)| Translation {
            text: text.trim().to_string(),
            ..line
        })
        .collect())
}

/// Try Mozhi (Yandex neural MT, no API key), then Google Translate, then
/// MyMemory as a last resort.
fn translate_batch(lines: &[&str], language: &str) -> Result<Vec<String>, String> {
    let joined = lines.join("\n");

    for base in MOZHI_INSTANCES {
        if let Ok(answer) = translate_mozhi(base, &joined, language) {
            if let Some(translated) = split_matching_lines(&answer, lines.len()) {
                return Ok(translated);
            }
        }
    }

    let google_err = match translate_google(&joined, language) {
        Ok(answer) => {
            if let Some(translated) = split_matching_lines(&answer, lines.len()) {
                return Ok(translated);
            }
            "Google Translate mixed up the lines. Try a smaller area.".to_string()
        }
        Err(e) => e,
    };

    translate_mymemory_lines(lines, language).map_err(|fallback_err| {
        if google_err.contains("rate-limited") {
            format!("Translation services are unavailable ({fallback_err})")
        } else {
            google_err
        }
    })
}

fn split_matching_lines(answer: &str, expected: usize) -> Option<Vec<String>> {
    let translated: Vec<String> = answer
        .trim_end()
        .split('\n')
        .map(|s| s.to_string())
        .collect();
    (translated.len() == expected).then_some(translated)
}

const MOZHI_INSTANCES: [&str; 2] = [
    "https://mozhi.adminforge.de/api/translate",
    "https://mozhi.aryak.me/api/translate",
];

fn mozhi_language(code: &str) -> &str {
    match code {
        "zh-CN" | "zh-TW" => "zh",
        other => other,
    }
}

fn translate_mozhi(endpoint: &str, text: &str, language: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = crate::update::curl()
        .args([
            "--connect-timeout",
            "8",
            "--max-time",
            "12",
            "--get",
            "--data-binary",
            "@-",
            endpoint,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Translation needs curl: {e}"))?;
    let body = format!(
        "engine=yandex&from=auto&to={}&text={}",
        crate::output::url_encode(mozhi_language(language)),
        crate::output::url_encode(text)
    );
    let sent = child
        .stdin
        .take()
        .ok_or("Could not talk to curl")?
        .write_all(body.as_bytes());
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() || sent.is_err() {
        return Err("Could not reach translation service".into());
    }
    parse_mozhi(&out.stdout)
}

fn parse_mozhi(answer: &[u8]) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_slice(answer).map_err(|_| "Translation service gave no usable answer")?;
    let text = value["translated-text"].as_str().unwrap_or("").to_string();
    if text.is_empty() {
        return Err("Translation service returned no text".into());
    }
    Ok(text)
}

fn translate_google(text: &str, language: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t",
        crate::output::url_encode(language)
    );
    // The text goes through the pipe: command lines have a length limit and
    // are visible to other programs.
    let mut child = crate::update::curl()
        .args(["--max-time", "15", "--data-binary", "@-", &url])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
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
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("429") {
            return Err("Google Translate rate-limited this request".into());
        }
        return Err("Could not reach Google Translate".into());
    }
    parse_translation(&out.stdout)
}

/// MyMemory caps each query at 500 characters, so lines are grouped into
/// smaller batches.
const MYMEMORY_MAX_CHARS: usize = 450;

fn chunk_lines<'a>(lines: &[&'a str], max_chars: usize) -> Vec<Vec<&'a str>> {
    let mut chunks: Vec<Vec<&'a str>> = Vec::new();
    let mut current: Vec<&'a str> = Vec::new();
    let mut current_len = 0usize;
    for &line in lines {
        let line_len = line.chars().count();
        let added = if current.is_empty() {
            line_len
        } else {
            line_len + 1
        };
        if !current.is_empty() && current_len + added > max_chars {
            chunks.push(current);
            current = vec![line];
            current_len = line_len;
        } else {
            current.push(line);
            current_len += added;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[derive(Debug, PartialEq, Eq)]
enum MyMemoryReply {
    Translated(String),
    /// MyMemory returns 403 "PLEASE SELECT TWO DISTINCT LANGUAGES" when
    /// autodetect finds the text is already in the target language.
    SameLanguage,
}

fn translate_mymemory_lines(lines: &[&str], language: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::with_capacity(lines.len());
    for chunk in chunk_lines(lines, MYMEMORY_MAX_CHARS) {
        match translate_mymemory_text(&chunk.join("\n"), language)? {
            MyMemoryReply::Translated(answer) => {
                let translated: Vec<String> = answer
                    .trim_end()
                    .split('\n')
                    .map(|s| s.to_string())
                    .collect();
                if translated.len() == chunk.len() {
                    result.extend(translated);
                } else if chunk.len() > 1 {
                    for &line in &chunk {
                        result.push(translate_mymemory_single_line(line, language)?);
                    }
                } else {
                    result.push(answer.replace('\n', " "));
                }
            }
            MyMemoryReply::SameLanguage => {
                if chunk.len() > 1 {
                    for &line in &chunk {
                        result.push(translate_mymemory_single_line(line, language)?);
                    }
                } else {
                    result.push(chunk[0].to_string());
                }
            }
        }
    }
    Ok(result)
}

fn translate_mymemory_single_line(line: &str, language: &str) -> Result<String, String> {
    match translate_mymemory_text(line, language)? {
        MyMemoryReply::Translated(answer) => Ok(answer.replace('\n', " ")),
        MyMemoryReply::SameLanguage => Ok(line.to_string()),
    }
}

fn translate_mymemory_text(text: &str, language: &str) -> Result<MyMemoryReply, String> {
    if text.chars().count() <= MYMEMORY_MAX_CHARS {
        return translate_mymemory_request(text, language);
    }
    // Split an unusually long single line on whitespace so it fits MyMemory's
    // 500-character query limit.
    let mut parts = Vec::new();
    let mut piece = String::new();
    for word in text.split_whitespace() {
        let next_len = if piece.is_empty() {
            word.chars().count()
        } else {
            piece.chars().count() + 1 + word.chars().count()
        };
        if !piece.is_empty() && next_len > MYMEMORY_MAX_CHARS {
            parts.push(match translate_mymemory_request(&piece, language)? {
                MyMemoryReply::Translated(t) => t,
                MyMemoryReply::SameLanguage => piece.clone(),
            });
            piece.clear();
        }
        if !piece.is_empty() {
            piece.push(' ');
        }
        piece.push_str(word);
    }
    if !piece.is_empty() {
        parts.push(match translate_mymemory_request(&piece, language)? {
            MyMemoryReply::Translated(t) => t,
            MyMemoryReply::SameLanguage => piece,
        });
    }
    Ok(MyMemoryReply::Translated(parts.join(" ")))
}

fn translate_mymemory_request(text: &str, language: &str) -> Result<MyMemoryReply, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = crate::update::curl()
        .args([
            "--max-time",
            "15",
            "--get",
            "--data-binary",
            "@-",
            "https://api.mymemory.translated.net/get",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Translation needs curl: {e}"))?;
    let body = format!(
        "q={}&langpair=Autodetect%7C{}",
        crate::output::url_encode(text),
        crate::output::url_encode(language)
    );
    let sent = child
        .stdin
        .take()
        .ok_or("Could not talk to curl")?
        .write_all(body.as_bytes());
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() || sent.is_err() {
        return Err("Could not reach MyMemory".into());
    }
    parse_mymemory(&out.stdout)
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

fn parse_mymemory(answer: &[u8]) -> Result<MyMemoryReply, String> {
    let value: serde_json::Value =
        serde_json::from_slice(answer).map_err(|_| "MyMemory gave no usable answer")?;
    if value["quotaFinished"].as_bool() == Some(true) {
        return Err("MyMemory daily translation limit reached".into());
    }
    let status_ok = value["responseStatus"].as_u64() == Some(200)
        || value["responseStatus"].as_str() == Some("200");
    if !status_ok {
        let details = value["responseDetails"].as_str().unwrap_or("").trim();
        let translated = value["responseData"]["translatedText"]
            .as_str()
            .unwrap_or("");
        if details
            .to_ascii_uppercase()
            .contains("TWO DISTINCT LANGUAGES")
            || translated
                .to_ascii_uppercase()
                .contains("TWO DISTINCT LANGUAGES")
        {
            return Ok(MyMemoryReply::SameLanguage);
        }
        return Err(if details.is_empty() {
            "MyMemory rejected the translation request".into()
        } else {
            format!("MyMemory error: {details}")
        });
    }
    let text = value["responseData"]["translatedText"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if text.is_empty() {
        return Err("MyMemory returned no text".into());
    }
    Ok(MyMemoryReply::Translated(text))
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
    fn mozhi_responses_are_parsed_and_chinese_codes_mapped() {
        let ok =
            r#"{"engine":"yandex","detected":"de","translated-text":"Hello World\nGood morning"}"#;
        assert_eq!(
            parse_mozhi(ok.as_bytes()).unwrap(),
            "Hello World\nGood morning"
        );
        assert!(parse_mozhi(br#"{"translated-text":""}"#).is_err());
        assert!(parse_mozhi(b"request failed with status code: 429").is_err());
        assert_eq!(mozhi_language("zh-CN"), "zh");
        assert_eq!(mozhi_language("zh-TW"), "zh");
        assert_eq!(mozhi_language("en"), "en");
    }

    #[test]
    fn mymemory_responses_are_parsed_and_errors_rejected() {
        let ok = r#"{"responseData":{"translatedText":"Hallo Welt"},"quotaFinished":false,"responseStatus":200}"#;
        assert_eq!(
            parse_mymemory(ok.as_bytes()).unwrap(),
            MyMemoryReply::Translated("Hallo Welt".into())
        );

        let same_lang = r#"{"responseData":{"translatedText":"PLEASE SELECT TWO DISTINCT LANGUAGES"},"responseDetails":"PLEASE SELECT TWO DISTINCT LANGUAGES","responseStatus":"403"}"#;
        assert_eq!(
            parse_mymemory(same_lang.as_bytes()).unwrap(),
            MyMemoryReply::SameLanguage
        );

        let quota = r#"{"responseData":{"translatedText":"MYMEMORY WARNING"},"quotaFinished":true,"responseStatus":429}"#;
        assert!(parse_mymemory(quota.as_bytes()).is_err());

        let too_long = r#"{"responseData":{"translatedText":"QUERY LENGTH LIMIT EXCEEDED"},"responseDetails":"MAX ALLOWED QUERY : 500 CHARS","responseStatus":"403"}"#;
        assert!(parse_mymemory(too_long.as_bytes()).is_err());

        assert!(parse_mymemory(b"<html>").is_err());
    }

    #[test]
    fn lines_are_chunked_within_character_limit() {
        let chunks = chunk_lines(&["hello", "world", "good morning", "bye"], 12);
        assert_eq!(
            chunks,
            vec![vec!["hello", "world"], vec!["good morning"], vec!["bye"]]
        );

        let single_long = chunk_lines(&["a very long single line"], 5);
        assert_eq!(single_long, vec![vec!["a very long single line"]]);
    }

    #[test]
    #[ignore]
    fn live_translate_falls_back_when_needed() {
        let out = translate_batch(&["Hello world", "Good morning"], "de").unwrap();
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|s| !s.trim().is_empty()));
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
