use crate::{local, work::Monitor};
use anyhow::{Context, Result, bail, ensure};
use percent_encoding::percent_decode_str;
use quick_xml::{
    Reader, Writer,
    encoding::Decoder,
    events::{BytesStart, Event},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
};
use zip::ZipArchive;

const MAX_ENTRIES: usize = 16_384;
const MAX_CENTRAL: usize = 8 * 1024 * 1024;
const MAX_XML: u64 = 6 * 1024 * 1024;
const XML_PER_DOC: u64 = 48 * 1024 * 1024;
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
pub const PROJECT_XML: u64 = 256 * 1024 * 1024;
const MAX_LINKS: usize = 12_000;
const MAX_EVENTS: usize = 500_000;

#[derive(Clone, Debug)]
pub struct Relation {
    pub part: String,
    pub id: String,
    pub kind: String,
    pub target: String,
    pub external: bool,
    pub missing: bool,
}

impl Relation {
    pub fn location(&self) -> String {
        format!(
            "{}  ·  {}  ·  {}",
            owner(&self.part).unwrap_or_default(),
            self.id,
            self.kind
        )
    }
}

#[derive(Default)]
pub struct Package {
    pub links: Vec<Relation>,
    pub dangling: BTreeSet<(String, String)>,
    pub empty_media: BTreeSet<String>,
    pub faces: BTreeMap<String, String>,
    pub embedded: BTreeSet<String>,
    pub signed: bool,
    pub macros: bool,
    pub media: usize,
    pub types: BTreeSet<String>,
    pub parts: BTreeSet<String>,
}

fn word(bytes: &[u8], offset: usize) -> usize {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]]) as usize
}

fn dword(bytes: &[u8], offset: usize) -> u64 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as u64
}

fn part_name(name: &str) -> bool {
    name.len() <= 768
        && name.split('/').count() <= 64
        && name
            .strip_suffix('/')
            .unwrap_or(name)
            .split('/')
            .all(local::component)
}

// Bound the central directory *before* handing a package to the ZIP decoder.
// Reject ZIP64, multi-volume, overlapping names and inconsistent entry counts.
fn precheck(file: &mut File) -> Result<usize> {
    let size = file.metadata()?.len();
    ensure!(
        (22..=MAX_BYTES).contains(&size),
        "Expected an Office package no larger than 1 GiB"
    );
    let end_len = size.min(65_557) as usize;
    file.seek(SeekFrom::End(-(end_len as i64)))?;
    let mut tail = vec![0; end_len];
    file.read_exact(&mut tail)?;
    let i = (0..=end_len - 22)
        .rev()
        .find(|&i| &tail[i..i + 4] == b"PK\x05\x06" && i + 22 + word(&tail, i + 20) == end_len)
        .context(
            "No ZIP directory. The document may be encrypted, truncated or an older Office format",
        )?;
    let end = &tail[i..];
    let count = word(end, 10);
    let bytes = dword(end, 12) as usize;
    let offset = dword(end, 16);
    ensure!(
        dword(end, 4) == 0
            && count == word(end, 8)
            && (1..=MAX_ENTRIES).contains(&count)
            && bytes <= MAX_CENTRAL
            && offset + bytes as u64 == size - (end_len - i) as u64,
        "Unsupported ZIP64, split or oversized directory"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut directory = vec![0; bytes];
    file.read_exact(&mut directory)?;
    let mut at = 0usize;
    let mut total = 0;
    let mut names = HashSet::new();
    for _ in 0..count {
        ensure!(
            at + 46 <= bytes && &directory[at..at + 4] == b"PK\x01\x02",
            "Malformed ZIP directory"
        );
        let entry = &directory[at..];
        let n = word(entry, 28);
        let compressed = dword(entry, 20);
        let uncompressed = dword(entry, 24);
        let start = dword(entry, 42);
        ensure!(
            word(entry, 8) & 1 == 0
                && matches!(word(entry, 10), 0 | 8)
                && start + compressed <= offset
                && compressed <= MAX_BYTES
                && uncompressed <= MAX_BYTES,
            "Encrypted or unsupported ZIP member"
        );
        total += uncompressed;
        ensure!(
            total <= 3 * MAX_BYTES,
            "Declared package contents exceed 3 GiB"
        );
        at += 46 + n + word(entry, 30) + word(entry, 32);
        ensure!(at <= bytes, "ZIP directory entry is truncated");
        let name = std::str::from_utf8(&entry[46..46 + n])?;
        ensure!(
            part_name(name) && names.insert(name.to_lowercase()),
            "Ambiguous or unsafe ZIP member name"
        );
    }
    ensure!(at == bytes, "ZIP directory count mismatch");
    file.rewind()?;
    Ok(count)
}

pub fn archive(file: &mut File) -> Result<ZipArchive<&mut File>> {
    let count = precheck(file)?;
    let zip = ZipArchive::new(file)?;
    ensure!(zip.len() == count, "Inconsistent package index");
    Ok(zip)
}

pub fn part_bytes(mut file: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    (&mut file).take(MAX_XML + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_XML, "XML part exceeds 6 MiB");
    Ok(bytes)
}

pub fn owner(part: &str) -> Result<String> {
    if part == "_rels/.rels" {
        return Ok("Package".into());
    }
    let tail = part
        .strip_suffix(".rels")
        .context("Invalid relationship part")?;
    if let Some((dir, name)) = tail.rsplit_once("/_rels/") {
        ensure!(!name.contains('/'), "Invalid relationship owner");
        return Ok(format!("{dir}/{name}"));
    }
    Ok(tail
        .strip_prefix("_rels/")
        .context("Missing relationship owner")?
        .to_owned())
}

fn internal(base: &str, raw: &str) -> Result<String> {
    let target = raw.split(['#', '?']).next().unwrap_or_default();
    if target.is_empty() && raw.starts_with('#') {
        return Ok(base.to_owned());
    }
    let decoded = percent_decode_str(target)
        .decode_utf8()
        .context("Invalid package URI")?;
    let mut pieces = vec![];
    if !decoded.starts_with('/')
        && let Some((parent, _)) = base.rsplit_once('/')
    {
        pieces.extend(parent.split('/'));
    }
    for part in decoded.trim_start_matches('/').split('/') {
        match part {
            "." => {}
            ".." => {
                ensure!(
                    pieces.pop().is_some(),
                    "Package reference escapes the archive"
                );
            }
            name => {
                ensure!(
                    local::component(name),
                    "Invalid package relationship target"
                );
                pieces.push(name);
            }
        }
    }
    let result = pieces.join("/");
    ensure!(part_name(&result), "Invalid package part");
    Ok(result)
}

fn attributes(element: &BytesStart<'_>, decoder: Decoder) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (n, attr) in element.attributes().enumerate() {
        ensure!(n < 128, "Excessive XML attributes");
        let a = attr?;
        let key = std::str::from_utf8(a.key.as_ref())?.to_owned();
        ensure!(
            key.len() <= 200 && a.value.len() <= 8192,
            "XML attribute too large"
        );
        out.insert(key, a.decode_and_unescape_value(decoder)?.into_owned());
    }
    Ok(out)
}

fn attr<'a>(attrs: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.rsplit(':').next() == Some(key))
        .map(|(_, v)| v.as_str())
}

#[derive(Default)]
struct Parser {
    pkg: Package,
    embed_ids: Vec<(String, String, String)>,
    ids: BTreeSet<(String, String)>,
    events: usize,
}

impl Parser {
    fn relation(&mut self, part: &str, attrs: &BTreeMap<String, String>) -> Result<()> {
        let id = attrs.get("Id").context("Missing relationship ID")?;
        let raw = attrs.get("Target").context("Missing relationship target")?;
        let kind = attrs
            .get("Type")
            .and_then(|s| s.rsplit('/').next())
            .context("Missing relationship type")?;
        ensure!(
            !id.is_empty()
                && id.len() <= 180
                && !raw.is_empty()
                && raw.len() <= 2048
                && kind.len() <= 100
                && !id.chars().any(char::is_control)
                && !kind.chars().any(char::is_control),
            "Invalid or oversized Office relationship"
        );
        ensure!(
            self.ids.len() < MAX_LINKS && self.ids.insert((owner(part)?, id.clone())),
            "Duplicate or excessive relationships"
        );
        let external = attrs
            .get("TargetMode")
            .is_some_and(|s| s.eq_ignore_ascii_case("External"));
        let target = if external {
            raw.clone()
        } else {
            internal(&owner(part)?, raw)?
        };
        let missing = !external && !self.pkg.parts.contains(&target);
        self.pkg.links.push(Relation {
            part: part.to_owned(),
            id: id.clone(),
            kind: kind.to_owned(),
            target,
            external,
            missing,
        });
        Ok(())
    }

    fn face(&mut self, name: &str, part: &str) -> Result<()> {
        let name = name.trim().trim_start_matches('@');
        if name.is_empty() || name.starts_with('+') {
            return Ok(());
        }
        ensure!(
            name.len() <= 180 && !name.chars().any(char::is_control),
            "Invalid font reference"
        );
        self.pkg
            .faces
            .entry(name.into())
            .or_insert_with(|| part.into());
        ensure!(self.pkg.faces.len() <= 2048, "Excessive font references");
        Ok(())
    }

    fn xml(&mut self, part: &str, data: &[u8], m: &Monitor) -> Result<()> {
        let input = std::str::from_utf8(data).context("Only UTF-8 Office XML is supported")?;
        let mut reader = Reader::from_str(input.strip_prefix('\u{feff}').unwrap_or(input));
        let mut depth = 0u32;
        let mut root = false;
        let mut embedding = false;
        let mut embedded_name = None::<String>;
        let rels = part.ends_with(".rels");
        let content = part == "[Content_Types].xml";
        loop {
            self.events += 1;
            ensure!(
                self.events <= MAX_EVENTS,
                "Too many XML events in one package"
            );
            if self.events.is_multiple_of(2048) {
                m.check()?;
            }
            let event = reader.read_event()?;
            match &event {
                Event::Start(e) | Event::Empty(e) => {
                    let local = e.local_name();
                    let name = std::str::from_utf8(local.as_ref())?;
                    if depth == 0 {
                        ensure!(
                            !root
                                && (!rels || name == "Relationships")
                                && (!content || name == "Types"),
                            "Unexpected XML document root"
                        );
                        root = true;
                    }
                    if matches!(event, Event::Start(_)) {
                        depth += 1;
                        ensure!(depth <= 128, "XML nesting limit exceeded");
                    }
                    if !rels && !content && e.attributes_raw().windows(2).any(|p| p == b"r:") {
                        for (n, attribute) in e.attributes().enumerate() {
                            ensure!(n < 128, "Excessive attributes on a relationship reference");
                            let a = attribute?;
                            if matches!(a.key.as_ref(), b"r:embed" | b"r:link" | b"r:id") {
                                let id = a.decode_and_unescape_value(reader.decoder())?;
                                if id.is_empty() {
                                    continue;
                                }
                                ensure!(
                                    id.len() <= 180 && !id.chars().any(char::is_control),
                                    "Invalid relationship reference"
                                );
                                self.pkg.dangling.insert((part.into(), id.into_owned()));
                                ensure!(
                                    self.pkg.dangling.len() <= MAX_LINKS,
                                    "Excessive relationship references"
                                );
                            }
                        }
                    }
                    if rels {
                        if name == "Relationship" {
                            self.relation(part, &attributes(e, reader.decoder())?)?;
                        }
                    } else if content {
                        if name == "Default" {
                            let a = attributes(e, reader.decoder())?;
                            if let Some(ext) = attr(&a, "Extension")
                                && ext.len() <= 16
                            {
                                self.pkg.types.insert(ext.to_ascii_lowercase());
                            }
                        }
                    } else if name == "embeddedFont" && part == "ppt/presentation.xml" {
                        embedding = true;
                    } else if name == "font" && (embedding || part == "word/fontTable.xml") {
                        let a = attributes(e, reader.decoder())?;
                        embedded_name = attr(&a, if embedding { "typeface" } else { "name" })
                            .map(str::to_string);
                    } else if matches!(
                        name,
                        "regular"
                            | "bold"
                            | "italic"
                            | "boldItalic"
                            | "embedRegular"
                            | "embedBold"
                            | "embedItalic"
                            | "embedBoldItalic"
                    ) && embedded_name.is_some()
                    {
                        let a = attributes(e, reader.decoder())?;
                        if let Some(id) = attr(&a, "id")
                            && let Some(face) = &embedded_name
                        {
                            ensure!(
                                face.len() <= 180 && id.len() <= 180 && self.embed_ids.len() < 4096,
                                "Excessive font embeds"
                            );
                            self.embed_ids
                                .push((part.into(), id.into(), face.to_lowercase()));
                        }
                    } else if matches!(name, "latin" | "ea" | "cs" | "sym") {
                        let a = attributes(e, reader.decoder())?;
                        if let Some(face) = attr(&a, "typeface") {
                            self.face(face, part)?;
                        }
                    } else if name == "rFonts" {
                        let a = attributes(e, reader.decoder())?;
                        for key in ["ascii", "hAnsi", "cs", "eastAsia"] {
                            if let Some(face) = attr(&a, key) {
                                self.face(face, part)?;
                            }
                        }
                    } else if name == "name" && part == "xl/styles.xml" {
                        let a = attributes(e, reader.decoder())?;
                        if let Some(face) = attr(&a, "val") {
                            self.face(face, part)?;
                        }
                    }
                }
                Event::End(e) => {
                    depth = depth.checked_sub(1).context("Unexpected XML closing tag")?;
                    if e.local_name().as_ref() == b"embeddedFont" {
                        embedding = false;
                        embedded_name = None;
                    } else if part == "word/fontTable.xml" && e.local_name().as_ref() == b"font" {
                        embedded_name = None;
                    }
                }
                Event::DocType(_) => bail!("DTD declarations are not processed"),
                Event::Eof => break,
                _ => {}
            }
        }
        ensure!(root && depth == 0, "Incomplete XML document");
        Ok(())
    }
}

pub fn inspect(file: &mut File, budget: &mut u64, m: &Monitor) -> Result<Package> {
    let mut zip = archive(file)?;
    let mut parser = Parser::default();
    let mut inspect = vec![];
    for index in 0..zip.len() {
        m.check()?;
        let member = zip.by_index_raw(index)?;
        let name = member.name();
        ensure!(part_name(name), "Unsupported Office part path");
        let lower = name.to_ascii_lowercase();
        parser.pkg.macros |= lower.ends_with("vbaproject.bin") || lower.ends_with("vbadata.xml");
        parser.pkg.signed |= lower.starts_with("_xmlsignatures/");
        if lower.contains("/media/") && !lower.ends_with('/') {
            parser.pkg.media += 1;
            if member.size() == 0 {
                parser.pkg.empty_media.insert(name.into());
            }
        }
        if name == "[Content_Types].xml"
            || name.ends_with(".rels")
            || (name.ends_with(".xml")
                && (name.starts_with("ppt/")
                    || name.starts_with("word/")
                    || name.starts_with("xl/theme/")
                    || name == "xl/styles.xml"
                    || name == "xl/workbook.xml"))
        {
            inspect.push(name.to_owned());
        }
        if !name.ends_with('/') {
            parser.pkg.parts.insert(name.to_owned());
        }
    }
    ensure!(
        parser.pkg.parts.contains("[Content_Types].xml")
            && parser.pkg.parts.contains("_rels/.rels")
            && [
                "ppt/presentation.xml",
                "word/document.xml",
                "xl/workbook.xml"
            ]
            .iter()
            .any(|p| parser.pkg.parts.contains(*p)),
        "Not a complete PowerPoint, Word or Excel OOXML package"
    );
    let mut remaining = XML_PER_DOC;
    for part in inspect {
        m.check()?;
        let file = zip.by_name(&part)?;
        ensure!(
            file.size() <= MAX_XML && file.size() <= remaining && file.size() <= *budget,
            "XML inspection limit reached at {part}"
        );
        let bytes = part_bytes(file)?;
        let size = bytes.len() as u64;
        remaining = remaining
            .checked_sub(size)
            .context("Document XML budget exceeded")?;
        *budget = budget
            .checked_sub(size)
            .context("Project XML budget exceeded")?;
        parser
            .xml(&part, &bytes, m)
            .with_context(|| format!("Reading {part}"))?;
    }
    parser
        .pkg
        .dangling
        .retain(|pair| !parser.ids.contains(pair));
    let mut fonts = BTreeSet::new();
    for link in &parser.pkg.links {
        if !link.external && !link.missing && link.kind.eq_ignore_ascii_case("font") {
            fonts.insert((owner(&link.part)?, link.id.clone()));
        }
    }
    for (part, id, name) in parser.embed_ids {
        if fonts.contains(&(part, id)) {
            parser.pkg.embedded.insert(name);
        }
    }
    Ok(parser.pkg)
}

pub fn rewrite(data: &[u8], changes: &BTreeMap<String, String>) -> Result<Vec<u8>> {
    let mut reader = Reader::from_reader(data);
    let mut writer = Writer::new(Vec::new());
    let mut updated = BTreeSet::new();
    loop {
        let event = reader.read_event()?;
        match event {
            Event::Eof => break,
            Event::DocType(_) => bail!("Cannot modify XML containing a DTD"),
            Event::Empty(ref original) | Event::Start(ref original)
                if original.local_name().as_ref() == b"Relationship" =>
            {
                let attrs = attributes(original, reader.decoder())?;
                let id = attrs.get("Id").context("Missing relationship ID")?;
                if let Some(new) = changes.get(id) {
                    ensure!(
                        attrs
                            .get("TargetMode")
                            .is_some_and(|v| v.eq_ignore_ascii_case("External"))
                            && attrs.contains_key("Target")
                            && updated.insert(id.clone()),
                        "Relationship changed; rescan the original"
                    );
                    let mut element = original.to_owned();
                    element.clear_attributes();
                    for attribute in original.attributes() {
                        let a = attribute?;
                        if a.key.as_ref() == b"Target" {
                            element.push_attribute(("Target", new.as_str()));
                        } else {
                            element.push_attribute(a);
                        }
                    }
                    writer.write_event(if matches!(event, Event::Empty(_)) {
                        Event::Empty(element)
                    } else {
                        Event::Start(element)
                    })?;
                } else {
                    writer.write_event(event)?;
                }
            }
            _ => writer.write_event(event)?,
        }
    }
    ensure!(
        updated.len() == changes.len(),
        "Some relationship IDs disappeared"
    );
    let bytes = writer.into_inner();
    ensure!(
        bytes.len() as u64 <= MAX_XML,
        "Updated relationship part is too large"
    );
    Ok(bytes)
}
