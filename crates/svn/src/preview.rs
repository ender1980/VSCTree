//! Read-only fallback for C# sources rejected by SVN or the UTF-8 diff parser.
//! This decoder is never used to write files, change properties or resolve conflicts.
use crate::{
    Diff, Error, ErrorKind, LogPath, Result, Status, Svn, WorkingCopy,
    process::{PREVIEW, checked, peg, string},
};
use encoding_rs::{Encoding, GBK, UTF_16BE, UTF_16LE};
use similar::TextDiff;
use std::{borrow::Cow, fs::File, io::Read, path::Path, time::Duration};

pub(crate) const MAX_LINES: usize = 20_000;

fn is_csharp(path: &Path) -> bool {
    path.extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("cs"))
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((PREVIEW + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > PREVIEW {
        return Err(Error::too_large());
    }
    Ok(bytes)
}

fn printable(text: &str) -> bool {
    text.chars()
        .all(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r' | '\x0c'))
}

// Require regular zero padding on only one side of ASCII code units before
// attempting UTF-16 without a BOM. A stray NUL in a binary file isn't enough.
pub(crate) fn unmarked_utf16(bytes: &[u8]) -> Option<&'static Encoding> {
    if bytes.len() < 8 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut zeros = [0, 0];
    for pair in bytes.as_chunks::<2>().0 {
        zeros[0] += usize::from(pair[0] == 0);
        zeros[1] += usize::from(pair[1] == 0);
    }
    let strong = |a, b| a >= bytes.len() / 4 && a > 8 * b;
    match zeros {
        [a, b] if strong(a, b) => Some(UTF_16BE),
        [a, b] if strong(b, a) => Some(UTF_16LE),
        _ => None,
    }
}

struct Source<'a> {
    text: Cow<'a, str>,
    encoding: &'static str,
}

fn source(bytes: &[u8]) -> Option<Source<'_>> {
    let (text, encoding) = if let Some((enc, skip)) = Encoding::for_bom(bytes) {
        let label = if enc == encoding_rs::UTF_8 {
            "UTF-8 BOM"
        } else {
            enc.name()
        };
        (
            enc.decode_without_bom_handling_and_without_replacement(&bytes[skip..])?,
            label,
        )
    } else if !bytes.contains(&0)
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        (Cow::Borrowed(s), "UTF-8")
    } else {
        let enc = if bytes.contains(&0) {
            unmarked_utf16(bytes)?
        } else {
            GBK
        };
        let s = enc.decode_without_bom_handling_and_without_replacement(bytes)?;
        // Legacy encodings can also decode arbitrary byte sequences. Require
        // evidence of source text before accepting an unmarked encoding.
        if !s.contains(['{', '}', ';', '#', '(', ')']) && !s.contains("//") && !s.contains("/*") {
            return None;
        }
        (s, enc.name())
    };
    printable(&text).then_some(Source { text, encoding })
}

pub(crate) fn unversioned_text<'a>(path: &Path, bytes: &'a [u8]) -> Option<Cow<'a, str>> {
    if is_csharp(path) {
        Some(source(bytes)?.text)
    } else {
        let text = std::str::from_utf8(bytes).ok()?;
        (!text.contains('\0')).then_some(Cow::Borrowed(text))
    }
}

// Preserve SVN's regular text diff when only a property has non-text bytes.
// Show the property name and escape unreadable data instead of losing bytes.
pub(crate) fn property_text(bytes: &[u8]) -> String {
    let mut out = String::new();
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        if let Ok(s) = std::str::from_utf8(line)
            && printable(s)
        {
            out.push_str(s);
        } else {
            for &b in line {
                match b {
                    b'\\' => out.push_str("\\\\"),
                    b'\n' | b'\r' | b'\t' | b' '..=b'~' => out.push(b as char),
                    _ => out.extend(std::ascii::escape_default(b).map(char::from)),
                }
            }
        }
    }
    out
}

impl Diff {
    // SVN may return just an Index header for a zero-byte add or delete.
    pub(crate) fn no_text_hunks(&self) -> bool {
        self.unified
            .lines()
            .all(|s| s.starts_with("Index: ") || s.starts_with("===="))
    }

    pub(crate) fn fits_with(&self, text: &str) -> bool {
        self.unified.len() + self.properties.len() + text.len() <= PREVIEW
            && self.unified.lines().count() + self.properties.lines().count() + text.lines().count()
                <= MAX_LINES
    }

    pub(crate) fn recover_source(
        &mut self,
        path: &Path,
        expanded: bool,
        load: impl FnOnce() -> Result<(Vec<u8>, Vec<u8>)>,
    ) -> Result<()> {
        if !self.binary || !is_csharp(path) {
            return Ok(());
        }
        let (before, after) = match load() {
            Ok(pair) => pair,
            Err(e) if e.kind == ErrorKind::TooLarge => {
                self.binary = false;
                self.truncated = true;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let (Some(old), Some(new)) = (source(&before), source(&after)) else {
            self.old_size = Some(before.len() as u64);
            self.new_size = Some(after.len() as u64);
            return Ok(());
        };
        self.binary = false;
        for text in [&old.text, &new.text] {
            if text.len() > PREVIEW || text.lines().count() > MAX_LINES {
                self.truncated = true;
                return Ok(());
            }
        }
        let name = string(path)?;
        let mut patch = TextDiff::configure()
            .timeout(Duration::from_millis(200))
            .diff_lines(old.text.as_ref(), new.text.as_ref())
            .unified_diff()
            .context_radius(if expanded { MAX_LINES } else { 3 })
            .header(name, name)
            .to_string();
        if old.text == new.text && before != after {
            patch = format!("Encoding: {} → {}\n", old.encoding, new.encoding);
        }
        if self.fits_with(&patch) {
            self.unified = patch;
        } else {
            self.truncated = true;
        }
        Ok(())
    }
}

impl Svn {
    fn preview_cat(&self, wc: &WorkingCopy, target: &str, revision: &str) -> Result<Vec<u8>> {
        self.run(
            &wc.root,
            "cat",
            &["-r", revision, "--", target],
            Some(&wc.url),
            PREVIEW,
        )?
        .require()
    }

    pub(crate) fn local_sources(
        &self,
        wc: &WorkingCopy,
        path: &Path,
        entry: Option<&crate::Entry>,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let abs = checked(&wc.root, path)?;
        let new = if entry.is_some_and(|e| e.status == Status::Deleted) {
            vec![]
        } else {
            read_file(&abs)?
        };
        let old = if entry.is_some_and(|e| e.status == Status::Added && !e.copied) {
            vec![]
        } else {
            self.preview_cat(wc, &peg(path)?, "BASE")?
        };
        Ok((old, new))
    }

    pub(crate) fn revision_sources(
        &self,
        wc: &WorkingCopy,
        target: &str,
        revision: u64,
        path: &LogPath,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        // Keep the peg from svn diff. SVN traces a copied file back to its
        // source, even after a rename or deletion in a later revision.
        let old = if path.action == "A" && path.copy_from.is_none() {
            vec![]
        } else {
            let previous = path.copy_revision.unwrap_or(revision - 1);
            self.preview_cat(wc, target, &previous.to_string())?
        };
        let new = if path.action == "D" {
            vec![]
        } else {
            self.preview_cat(wc, target, &revision.to_string())?
        };
        Ok((old, new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_csharp_decoding_preserves_unicode_and_rejects_arbitrary_bytes() {
        let code = "// 中文 🎮\nclass C {}\n";
        for enc in [UTF_16LE, UTF_16BE] {
            let mut bytes: Vec<_> = code
                .encode_utf16()
                .flat_map(|u| {
                    if enc == UTF_16LE {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                })
                .collect();
            assert_eq!(source(&bytes).unwrap().text, code);
            bytes.pop();
            assert!(source(&bytes).is_none());
            assert!(unversioned_text(Path::new("data.bin"), &bytes).is_none());
        }
        for bytes in [
            &b"\xff\xfeA\0B"[..],
            b"\xfe\xff\xd8\x00",
            b"\xef\xbb\xbf// \xff",
            b"\x89PNG\r\n\x1a\n",
            b"PK\x03\x04\0\0zip",
            b"// comment\0class C {}",
            b"\x81\x82\x83\x84",
        ] {
            assert!(source(bytes).is_none(), "{bytes:?}");
        }
        assert_eq!(
            source(b"\xef\xbb\xbfclass X {}").unwrap().text,
            "class X {}"
        );
    }

    #[test]
    fn csharp_encoding_only_change_does_not_report_unchanged() {
        let mut d = Diff {
            binary: true,
            ..Default::default()
        };
        d.recover_source(Path::new("X.cs"), false, || {
            Ok((b"// X".to_vec(), b"\xff\xfe/\0/\0 \0X\0".to_vec()))
        })
        .unwrap();
        assert!(!d.binary && d.unified.contains("UTF-8 → UTF-16LE"));
    }
}
