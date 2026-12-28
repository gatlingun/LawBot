//! Turns an uploaded file into pages of text.
const TEXT_PAGE: usize = 3000;

pub fn pages(name: &str, bytes: Vec<u8>) -> Result<Vec<String>, String> {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_lowercase())
        .unwrap_or_default();
    let pages = match ext.as_str() {
        "pdf" => pdf(bytes)?,
        "txt" | "md" => {
            text(&String::from_utf8(bytes).map_err(|_| "That file isn't plain UTF-8 text.")?)
        }
        _ => return Err("Only PDF, TXT and MD files work for now.".into()),
    };
    if pages.iter().all(|p| p.trim().is_empty()) {
        return Err(if ext == "pdf" {
            "No text in that PDF. It's probably a scan, and scans aren't supported yet.".into()
        } else {
            "That file is empty.".into()
        });
    }
    Ok(pages)
}

fn pdf(bytes: Vec<u8>) -> Result<Vec<String>, String> {
    // The PDF library can panic on malformed files. That must not take the app down.
    let out = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(&bytes));
    match out {
        Ok(Ok(pages)) => Ok(pages.iter().map(|p| tidy(p)).collect()),
        Ok(Err(pdf_extract::OutputError::PdfError(e)))
            if e.to_string().to_lowercase().contains("crypt") =>
        {
            Err("That PDF is locked. Remove the password and try again.".into())
        }
        _ => Err("Couldn't read that PDF. Try saving it again from a PDF viewer.".into()),
    }
}

/// Joins wrapped lines and keeps paragraph breaks.
fn tidy(page: &str) -> String {
    let mut out = String::new();
    let mut blank = 0;
    for line in page.lines().map(str::trim) {
        if line.is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push(if blank > 0 { '\n' } else { ' ' });
            if blank > 0 {
                out.push('\n');
            }
        }
        out.push_str(line);
        blank = 0;
    }
    out
}

/// Text files have no pages, so split at form feeds, or at paragraphs once a
/// page is full.
fn text(s: &str) -> Vec<String> {
    let s = s.replace("\r\n", "\n");
    if s.contains('\u{0C}') {
        return s.split('\u{0C}').map(|p| p.trim().to_string()).collect();
    }
    let mut pages = vec![String::new()];
    for para in s.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        let page = pages.last_mut().unwrap();
        if page.is_empty() {
            page.push_str(para);
        } else if page.len() + para.len() > TEXT_PAGE {
            pages.push(para.to_string());
        } else {
            page.push_str("\n\n");
            page.push_str(para);
        }
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_text_and_rejects_bad_files() {
        assert_eq!(
            pages("a.txt", b"one\x0Ctwo".to_vec()).unwrap(),
            ["one", "two"]
        );
        assert_eq!(
            pages("a.md", "word word\n\n".repeat(600).into_bytes())
                .unwrap()
                .len(),
            3
        );
        assert!(pages("a.pdf", b"%PDF-1.4 junk".to_vec()).is_err());
        assert!(pages("a.exe", vec![1]).is_err());
        assert!(pages("a.txt", b"  ".to_vec()).is_err());
    }
}
