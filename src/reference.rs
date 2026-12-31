use crate::local;
use anyhow::{Result, ensure};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Parser, Tag};
use quick_xml::{Reader, events::Event as Xml};
use std::path::{Path, PathBuf};
use url::Url;

pub enum Target {
    Local { relative: String, absolute: bool },
    Outside(String),
    Online(String),
    Action(String),
    Invalid,
    Bookmark,
}

fn scope(root: &Path, path: &Path) -> Target {
    if !local::inside(path, root) {
        return Target::Outside(path.display().to_string());
    }
    let rel: PathBuf = path.components().skip(root.components().count()).collect();
    let Some(rel) = rel.to_str() else {
        return Target::Invalid;
    };
    if local::relative(rel).is_ok() {
        Target::Local {
            relative: rel.into(),
            absolute: true,
        }
    } else {
        Target::Invalid
    }
}

pub fn resolve(root: &Path, source: &str, raw: &str) -> Target {
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('#') {
        return Target::Bookmark;
    }
    if raw.len() > 2048 || raw.chars().any(char::is_control) {
        return Target::Invalid;
    }
    let raw = raw.split(['?', '#']).next().unwrap_or_default();
    let normalized = raw.replace('\\', "/");
    let drive = normalized.as_bytes().get(1) == Some(&b':')
        && normalized.as_bytes()[0].is_ascii_alphabetic();
    if normalized.starts_with("//") {
        let file = normalized.rsplit('/').next().unwrap_or_default();
        return Target::Online(format!("Network location / {file}"));
    }
    if !drive && normalized.contains(':') {
        let Ok(url) = Url::parse(&normalized) else {
            return Target::Invalid;
        };
        return match url.scheme() {
            "file"
                if url
                    .host_str()
                    .is_none_or(|h| h.eq_ignore_ascii_case("localhost")) =>
            {
                url.to_file_path()
                    .map_or(Target::Invalid, |path| scope(root, &path))
            }
            "file" => Target::Online("Network file share".into()),
            "http" | "https" | "ftp" | "smb" => {
                let host = url.host_str().unwrap_or("remote host");
                let file = url
                    .path_segments()
                    .and_then(|mut p| p.next_back())
                    .unwrap_or("");
                Target::Online(format!("{}://{host}/…/{file}", url.scheme()))
            }
            scheme => Target::Action(format!("{scheme}: (external action)")),
        };
    }
    let Ok(decoded) = percent_decode_str(&normalized).decode_utf8() else {
        return Target::Invalid;
    };
    let target = decoded.replace('/', "\\");
    if target.chars().any(char::is_control) {
        return Target::Invalid;
    }
    if drive {
        if !target[2..].starts_with('\\') {
            return Target::Invalid;
        }
        return scope(root, Path::new(&target));
    }
    if target.starts_with('\\') {
        return Target::Outside(target);
    }
    let mut rel = Path::new(source)
        .parent()
        .unwrap_or(Path::new(""))
        .to_owned();
    for part in target.split('\\') {
        match part {
            "." | "" => {}
            ".." => {
                if !rel.pop() {
                    return Target::Outside(target);
                }
            }
            _ if local::component(part) => rel.push(part),
            _ => return Target::Invalid,
        }
    }
    let relative = rel.to_string_lossy().into_owned();
    if local::relative(&relative).is_err() {
        return Target::Invalid;
    }
    Target::Local {
        relative,
        absolute: false,
    }
}

pub struct Link {
    pub place: String,
    pub raw: String,
    pub kind: String,
}

pub fn project_links(source: &str, html: bool) -> Result<Vec<Link>> {
    let mut links = Vec::new();
    let lines: Vec<_> = source
        .match_indices('\n')
        .map(|(offset, _)| offset)
        .collect();
    let mut add = |at: usize, kind: &str, raw: &str| -> Result<()> {
        ensure!(
            raw.len() <= 2048 && links.len() < 5000,
            "Excessive project references"
        );
        links.push(Link {
            place: format!("Line {}  ·  {kind}", 1 + lines.partition_point(|&p| p < at)),
            raw: raw.to_string(),
            kind: kind.into(),
        });
        Ok(())
    };
    if !html {
        for (event, range) in Parser::new(source).into_offset_iter() {
            match event {
                Event::Start(Tag::Link { dest_url, .. }) => {
                    add(range.start, "hyperlink", &dest_url)?
                }
                Event::Start(Tag::Image { dest_url, .. }) => add(range.start, "image", &dest_url)?,
                _ => {}
            }
        }
    } else {
        let mut reader = Reader::from_str(source);
        reader.config_mut().check_end_names = false;
        reader.config_mut().allow_unmatched_ends = true;
        loop {
            let offset = reader.buffer_position() as usize;
            match reader.read_event()? {
                Xml::Start(e) | Xml::Empty(e) => {
                    let name = std::str::from_utf8(e.local_name().as_ref())?.to_lowercase();
                    let kind = match name.as_str() {
                        "a" => "hyperlink",
                        "img" => "image",
                        "video" | "source" | "audio" | "track" => "media",
                        "iframe" | "link" | "script" => "resource",
                        "base" => anyhow::bail!("HTML base URLs require manual review"),
                        _ => continue,
                    };
                    for attr in e.html_attributes() {
                        let attr = attr?;
                        let key = std::str::from_utf8(attr.key.as_ref())?.to_ascii_lowercase();
                        if matches!(key.as_str(), "src" | "href" | "poster") {
                            let value = attr.decode_and_unescape_value(reader.decoder())?;
                            add(offset, if key == "poster" { "image" } else { kind }, &value)?;
                        }
                    }
                }
                Xml::Eof => break,
                _ => {}
            }
        }
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_only_in_scope_paths_and_omits_url_credentials() {
        let root = Path::new(r"C:\show");
        let doc = r"decks\keynote.pptx";
        assert!(
            matches!(resolve(root, doc, "../sound%20file.mp3"), Target::Local { relative, absolute: false } if relative == "sound file.mp3")
        );
        assert!(
            matches!(resolve(root, doc, "file:///C:/show/trailer.mp4"), Target::Local { relative, absolute: true } if relative == "trailer.mp4")
        );
        assert!(matches!(
            resolve(root, doc, "%2e%2e/%2E%2E/secret.mp3"),
            Target::Outside(_)
        ));
        assert!(matches!(
            resolve(root, doc, r"\\server\share\photo.png"),
            Target::Online(_)
        ));
        let Target::Online(clean) = resolve(
            root,
            doc,
            "https://name:private@example.test/media/clip.mp4?token=private",
        ) else {
            panic!()
        };
        assert!(!clean.contains("private") && clean.contains("example.test"));
        assert!(matches!(
            resolve(root, doc, r"other.mp3:stream"),
            Target::Action(_) | Target::Invalid
        ));
    }

    #[test]
    fn project_documents_provide_lines_without_executing_code() {
        let links = project_links(
            "`[x](ignored)`\n\n![intro](clip.png)\n[notes](notes.pdf)",
            false,
        )
        .unwrap();
        assert_eq!(links.len(), 2);
        assert!(links[0].place.starts_with("Line 3"));
        let html = project_links(
            r#"<html><video src="clip.mp4" poster="pic.jpg"><a href='offline.pdf'>link</a></html>"#,
            true,
        )
        .unwrap();
        assert_eq!(html.len(), 3);
    }
}
