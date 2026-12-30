use crate::{
    local::{self, Fonts, Metadata, Stamp, State},
    package::{self, Relation},
    reference::{self, Target},
    work::Monitor,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const FILE_LIMIT: usize = 30_000;
const FINDING_LIMIT: usize = 25_000;
const DOC_LIMIT: usize = 512;
const TEXT_LIMIT: u64 = 2 * 1024 * 1024;

pub fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Office,
    Project,
    Legacy,
    Image,
    Audio,
    Video,
    Document,
}

pub fn kind(path: &Path) -> Option<Kind> {
    Some(match ext(path).as_str() {
        "pptx" | "pptm" | "potx" | "potm" | "ppsx" | "ppsm" | "docx" | "docm" | "dotx" | "dotm"
        | "xlsx" | "xlsm" | "xltx" | "xltm" => Kind::Office,
        "md" | "markdown" | "html" | "htm" => Kind::Project,
        "ppt" | "pps" | "pot" | "doc" | "xls" | "odp" | "odt" | "ods" | "key" => Kind::Legacy,
        "png" | "jpg" | "jpeg" | "bmp" | "gif" | "ico" | "webp" | "tif" | "tiff" | "svg"
        | "emf" | "wmf" | "heic" | "avif" => Kind::Image,
        "mp3" | "m4a" | "wav" | "wma" | "flac" | "aac" | "ogg" | "aif" | "aiff" => Kind::Audio,
        "mp4" | "m4v" | "wmv" | "mov" | "avi" | "mpeg" | "mpg" | "webm" | "mkv" => Kind::Video,
        "pdf" | "txt" | "csv" | "rtf" | "vtt" | "srt" => Kind::Document,
        _ => return None,
    })
}

fn restricted(relative: &str) -> bool {
    relative
        .split('\\')
        .any(|p| p.starts_with('.') || p.starts_with("~$"))
}

#[derive(Clone)]
pub struct Asset {
    pub path: PathBuf,
    pub relative: String,
    pub stamp: Stamp,
    pub required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Severity {
    Blocker,
    Review,
    Ready,
}

impl Severity {
    pub fn text(self) -> &'static str {
        match self {
            Self::Blocker => "Blocker",
            Self::Review => "Review",
            Self::Ready => "Ready",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Repair {
    Redirect {
        part: String,
        id: String,
        kind: String,
    },
    Embed(String),
    Place(String),
}

#[derive(Serialize)]
pub struct Finding {
    pub severity: Severity,
    pub category: &'static str,
    pub source: String,
    pub location: String,
    pub target: String,
    pub advice: String,
    #[serde(skip)]
    pub repair: Option<Repair>,
    pub suggestion: Option<String>,
}

impl Finding {
    fn new(
        severity: Severity,
        category: &'static str,
        source: &str,
        location: &str,
        target: &str,
        advice: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            category,
            source: source.into(),
            location: location.into(),
            target: target.into(),
            advice: advice.into(),
            repair: None,
            suggestion: None,
        }
    }

    pub fn accepts(&self, path: &Path) -> bool {
        let Some(role) = kind(path) else {
            return false;
        };
        match &self.repair {
            Some(Repair::Redirect { kind, .. }) => match kind.as_str() {
                "image" => role == Kind::Image,
                "audio" => role == Kind::Audio,
                "video" => role == Kind::Video,
                "media" => matches!(role, Kind::Audio | Kind::Video),
                "hyperlink" | "externalLinkPath" => {
                    !matches!(role, Kind::Project | Kind::Legacy) && !ext(path).ends_with('m')
                }
                _ => false,
            },
            Some(Repair::Place(part) | Repair::Embed(part)) => ext(path) == ext(Path::new(part)),
            None => false,
        }
    }
    pub fn details(&self) -> String {
        format!(
            "{} · {}\n{}\n{}\n{}\n{}",
            self.severity.text(),
            self.category,
            self.source,
            self.location,
            self.target,
            self.advice
        )
    }
}

#[derive(Serialize)]
pub struct Document {
    pub source: String,
    pub links: usize,
    pub fonts: usize,
    pub media: usize,
    pub inspected: bool,
}

#[derive(Serialize)]
pub struct Report {
    #[serde(skip)]
    pub input: PathBuf,
    #[serde(skip)]
    pub root: PathBuf,
    pub title: String,
    pub folder: bool,
    pub entries: usize,
    pub excluded: usize,
    pub documents: Vec<Document>,
    pub findings: Vec<Finding>,
    #[serde(skip)]
    pub assets: BTreeMap<String, Asset>,
    #[serde(skip)]
    evidence_bytes: usize,
}

impl Report {
    pub fn count(&self, level: Severity) -> usize {
        self.findings.iter().filter(|i| i.severity == level).count()
    }

    pub fn text(&self) -> String {
        let mut out = format!(
            "Preflight · {}\r\n{} entries · {} documents · {} blockers · {} to review · {} ready checks\r\n{} hidden, temporary or unsupported entries excluded.\r\n\r\n",
            self.title,
            self.entries,
            self.documents.len(),
            self.count(Severity::Blocker),
            self.count(Severity::Review),
            self.count(Severity::Ready),
            self.excluded
        );
        out.push_str("Static checks only. No online requests, font redistribution, Office execution or media playback. Test on the destination PC.\r\n");
        for doc in &self.documents {
            out.push_str(&format!(
                "\r\n{}  ·  {}  ·  {} links, {} font families, {} embedded media",
                doc.source,
                if doc.inspected {
                    "inspected"
                } else {
                    "manual check"
                },
                doc.links,
                doc.fonts,
                doc.media
            ));
        }
        for f in &self.findings {
            out.push_str("\r\n\r\n");
            out.push_str(&f.details().replace('\n', "\r\n"));
            if let Some(path) = &f.suggestion {
                out.push_str(&format!("\r\nPossible local match: {path}"));
            }
        }
        out
    }

    fn add(&mut self, finding: Finding) -> Result<()> {
        self.evidence_bytes += finding.source.len()
            + finding.target.len()
            + finding.location.len()
            + finding.advice.len();
        ensure!(
            self.findings.len() < FINDING_LIMIT && self.evidence_bytes <= 24 * 1024 * 1024,
            "Too many findings. Scan a smaller project"
        );
        self.findings.push(finding);
        Ok(())
    }

    fn unavailable(&mut self, path: &str, meta: Metadata) -> Result<()> {
        let category = if meta.state == State::Placeholder {
            "Cloud placeholder"
        } else {
            "Reparse point"
        };
        let why = if meta.state == State::Placeholder {
            "Skipped without reading contents. Use the sync provider to keep a local copy, or copy to a normal local folder, then rescan."
        } else {
            "Links and junctions are not followed. Bring a real copy into the project before rescanning."
        };
        self.add(Finding::new(
            Severity::Blocker,
            category,
            path,
            if meta.dir {
                "Folder · subtree not inspected"
            } else {
                "File not opened"
            },
            &format!(
                "Attributes 0x{:08X}  ·  reparse tag 0x{:08X}",
                meta.attributes, meta.tag
            ),
            why,
        ))
    }

    fn inspect_folder(&mut self, dir: &Path, depth: usize, m: &Monitor) -> Result<()> {
        ensure!(
            depth < 64,
            "Folder nesting exceeds 64 levels; scan a smaller project"
        );
        let _guard = local::pin(dir)?;
        let children = fs::read_dir(dir)?;
        for child in children {
            m.check()?;
            self.entries += 1;
            ensure!(
                self.entries <= FILE_LIMIT,
                "Project exceeds 30,000 entries; scan a smaller folder"
            );
            let path = child?.path();
            let relative = path
                .strip_prefix(&self.root)?
                .to_str()
                .context("Non-Unicode project path")?
                .to_string();
            local::relative(&relative)?;
            m.at(&relative, self.entries, 0)?;
            let meta = match local::probe(&path) {
                Ok(Some(metadata)) => metadata,
                _ => {
                    self.add(Finding::new(
                        Severity::Blocker,
                        "Cannot inspect",
                        &relative,
                        "Folder listing",
                        "File disappeared or access is denied",
                        "Check permissions and scan again.",
                    ))?;
                    continue;
                }
            };
            if meta.state != State::Resident {
                self.unavailable(&relative, meta)?;
            } else if meta.hidden || restricted(&relative) {
                self.excluded += 1;
            } else if meta.dir {
                self.inspect_folder(&path, depth + 1, m)
                    .with_context(|| format!("Reading {relative}"))?;
            } else if let Some(role) = kind(&path) {
                let required = matches!(role, Kind::Office | Kind::Legacy | Kind::Project);
                self.insert(Asset {
                    path,
                    relative,
                    stamp: meta.stamp,
                    required,
                })?;
            } else {
                self.excluded += 1;
            }
        }
        Ok(())
    }

    fn insert(&mut self, item: Asset) -> Result<()> {
        let key = item.relative.to_uppercase();
        if let Some(existing) = self.assets.get_mut(&key) {
            ensure!(
                existing.stamp == item.stamp,
                "Conflicting project filenames; rescan the project"
            );
            existing.required |= item.required;
        } else {
            ensure!(self.assets.len() < FILE_LIMIT, "Too many project assets");
            self.assets.insert(key, item);
        }
        Ok(())
    }

    fn link(
        &mut self,
        source: &str,
        place: &str,
        raw: &str,
        relation: &str,
        patch: Option<Repair>,
    ) -> Result<()> {
        use Severity::*;
        let likely_media = matches!(relation, "image" | "video" | "audio" | "media" | "resource");
        let mut issue = match reference::resolve(&self.root, source, raw) {
            Target::Bookmark => return Ok(()),
            Target::Action(label) => Finding::new(
                Review,
                "External action",
                source,
                place,
                &label,
                "Needs a handler outside the document. Open and test manually on the destination PC.",
            ),
            Target::Invalid => Finding::new(
                Blocker,
                "Invalid link",
                source,
                place,
                "Unsupported or unsafe target",
                "Reinsert the linked item using a local file.",
            ),
            Target::Online(label) => Finding::new(
                if likely_media { Blocker } else { Review },
                "Network required",
                source,
                place,
                &label,
                "Not contacted. Bring an authorized local copy or plan for internet access. Test hyperlinks separately.",
            ),
            Target::Outside(target) => Finding::new(
                Blocker,
                "Outside project",
                source,
                place,
                &target,
                "Not accessed. Choose a replacement or move the file inside the project and relink it.",
            ),
            Target::Local { relative, absolute } => {
                let path = self.root.join(&relative);
                if restricted(&relative) || kind(&path).is_none() {
                    Finding::new(
                        Review,
                        "Manual link",
                        source,
                        place,
                        &relative,
                        "This file type or hidden path is outside portable collection. Check it manually.",
                    )
                } else {
                    match linked(&self.root, &relative) {
                        Ok(Linked::Found(item)) if item.stamp.bytes == 0 => Finding::new(
                            Blocker,
                            "Empty dependency",
                            source,
                            place,
                            &relative,
                            "The linked file contains no data. Restore a complete local version or choose another file.",
                        ),
                        Ok(Linked::Found(item)) => {
                            self.insert(item)?;
                            if absolute {
                                let mut f = Finding::new(
                                    Blocker,
                                    "PC-specific path",
                                    source,
                                    place,
                                    &relative,
                                    "Absolute links may break on another PC. Use the local match to create a relative link in the copy.",
                                );
                                if patch.is_some() {
                                    f.suggestion = Some(relative);
                                }
                                f
                            } else {
                                Finding::new(
                                    Ready,
                                    "Local link",
                                    source,
                                    place,
                                    &relative,
                                    "File is present inside the project. Its relative location will be preserved.",
                                )
                            }
                        }
                        Ok(Linked::Missing) => {
                            let mut f = Finding::new(
                                Blocker,
                                "Missing file",
                                source,
                                place,
                                &relative,
                                "Locate the file and choose a replacement, or correct the link in the original application and rescan.",
                            );
                            if patch.is_none()
                                && !absolute
                                && matches!(
                                    kind(&path),
                                    Some(Kind::Image | Kind::Video | Kind::Audio | Kind::Document)
                                )
                                && matches!(kind(Path::new(source)), Some(Kind::Project))
                            {
                                f.repair = Some(Repair::Place(relative));
                            }
                            f
                        }
                        Ok(Linked::Blocked(state)) => Finding::new(
                            Blocker,
                            if state == State::Placeholder {
                                "Cloud dependency"
                            } else {
                                "Unavailable dependency"
                            },
                            source,
                            place,
                            &relative,
                            "Not opened. Replace it with a regular local file or make the original available, then rescan.",
                        ),
                        Err(_) => Finding::new(
                            Blocker,
                            "Cannot inspect link",
                            source,
                            place,
                            &relative,
                            "Check the file and folder permissions. Contents were not read.",
                        ),
                    }
                }
            }
        };
        if issue.severity != Ready
            && patch.is_some()
            && !matches!(issue.category, "External action" | "Manual link")
        {
            issue.repair = patch;
        }
        self.add(issue)
    }

    fn office(&mut self, source: &str, pkg: package::Package, fonts: &Fonts) -> Result<Document> {
        let editable = !pkg.macros && !pkg.signed;
        if !editable {
            self.add(Finding::new(Severity::Review, "Protected content", source, "Office package", if pkg.signed { "Digital signature" } else { "Macro content" },
                "No automatic edits are made to signed or macro-bearing packages. Inspect in Office before sharing. Macros are never run."))?;
        }
        let mut links = 0;
        for (part, id) in &pkg.dangling {
            self.add(Finding::new(Severity::Blocker, "Missing relationship", source, part, id,
                "The document uses this relationship ID, but its target is not defined. Reinsert the object in Office."))?;
        }
        for path in &pkg.empty_media {
            self.add(Finding::new(
                Severity::Blocker,
                "Empty media part",
                source,
                "Office package",
                path,
                "This media part contains no data. Replace it in the authoring application.",
            ))?;
        }
        for link in &pkg.links {
            if link.external {
                links += 1;
                let patch = (editable
                    && matches!(
                        link.kind.as_str(),
                        "hyperlink" | "image" | "video" | "audio" | "media" | "externalLinkPath"
                    ))
                .then(|| Repair::Redirect {
                    part: link.part.clone(),
                    id: link.id.clone(),
                    kind: link.kind.clone(),
                });
                self.link(source, &link.location(), &link.target, &link.kind, patch)?;
            } else if link.missing {
                self.broken(source, link, editable, &pkg)?;
            }
        }
        for (name, part) in &pkg.faces {
            let key = name.to_lowercase();
            let (level, category, hint) = if pkg.embedded.contains(&key) {
                (
                    Severity::Ready,
                    "Embedded font",
                    "A font part is present. Confirm all weights and embedding rights in Office.",
                )
            } else if fonts.0.contains(&key) {
                (
                    Severity::Ready,
                    "Local font",
                    "Installed on this PC only. Verify the family on the presentation PC.",
                )
            } else if fonts.0.is_empty() {
                (
                    Severity::Review,
                    "Font check unavailable",
                    "Windows font enumeration was unavailable. Verify this family manually.",
                )
            } else {
                (
                    Severity::Review,
                    "Missing font",
                    "Not detected locally or embedded. Replace the font, embed it with permission, or export a PDF. Check the destination PC.",
                )
            };
            self.add(Finding::new(level, category, source, part, name, hint))?;
        }
        Ok(Document {
            source: source.into(),
            links,
            fonts: pkg.faces.len(),
            media: pkg.media,
            inspected: true,
        })
    }

    fn broken(
        &mut self,
        source: &str,
        link: &Relation,
        editable: bool,
        pkg: &package::Package,
    ) -> Result<()> {
        let path = Path::new(&link.target);
        let fixable = editable
            && matches!(link.kind.as_str(), "image" | "audio" | "video" | "media")
            && ["ppt/media/", "word/media/", "xl/media/"]
                .iter()
                .any(|prefix| link.target.starts_with(prefix))
            && matches!(kind(path), Some(Kind::Image | Kind::Audio | Kind::Video))
            && pkg.types.contains(&ext(path));
        let mut finding = Finding::new(
            Severity::Blocker,
            "Missing package part",
            source,
            &link.location(),
            &link.target,
            if fixable {
                "Choose a local replacement with the same extension. It will be embedded into a new copy."
            } else {
                "An internal part is missing. Reinsert it in Office or recover an intact version of the document."
            },
        );
        if fixable {
            finding.repair = Some(Repair::Embed(link.target.clone()));
        }
        self.add(finding)
    }

    fn document(
        &mut self,
        item: &Asset,
        fonts: &Fonts,
        budget: &mut u64,
        m: &Monitor,
    ) -> Result<Document> {
        let name = &item.relative;
        let _guards = local::parents(&item.path)?;
        let mut file = local::open(&item.path, item.stamp)?;
        if kind(&item.path) == Some(Kind::Office) {
            let package = package::inspect(&mut file, budget, m)?;
            return self.office(name, package, fonts);
        }
        ensure!(
            item.stamp.bytes <= TEXT_LIMIT && item.stamp.bytes <= *budget,
            "Project document exceeds the 2 MiB text limit or project budget"
        );
        *budget -= item.stamp.bytes;
        let mut text = String::new();
        file.take(TEXT_LIMIT + 1)
            .read_to_string(&mut text)
            .context("Expected UTF-8 project text")?;
        let links =
            reference::project_links(&text, matches!(ext(&item.path).as_str(), "html" | "htm"))?;
        for link in &links {
            self.link(name, &link.place, &link.raw, &link.kind, None)?;
        }
        Ok(Document {
            source: name.clone(),
            links: links.len(),
            fonts: 0,
            media: 0,
            inspected: true,
        })
    }

    fn suggestions(&mut self) {
        let mut by_name = HashMap::new();
        for asset in self.assets.values() {
            let name = asset
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase();
            by_name
                .entry(name)
                .and_modify(|a| *a = None)
                .or_insert(Some(asset));
        }
        for issue in &mut self.findings {
            if issue.repair.is_none() || issue.suggestion.is_some() {
                continue;
            }
            let name = issue
                .target
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_uppercase();
            if let Some(Some(asset)) = by_name.get(&name)
                && asset.stamp.bytes > 0
                && issue.accepts(&asset.path)
            {
                issue.suggestion = Some(asset.relative.clone());
            }
        }
    }
}

enum Linked {
    Found(Asset),
    Missing,
    Blocked(State),
}

fn linked(root: &Path, relative: &str) -> Result<Linked> {
    local::relative(relative)?;
    let mut guards = local::tree(root)?;
    let mut path = root.to_owned();
    let mut parts = relative.split('\\').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let Some(meta) = local::probe(&path)? else {
            return Ok(Linked::Missing);
        };
        if meta.state != State::Resident || meta.hidden {
            return Ok(Linked::Blocked(meta.state));
        }
        if parts.peek().is_some() {
            guards.push(local::pin(&path)?);
        } else {
            ensure!(!meta.dir, "Expected a linked file");
            return Ok(Linked::Found(Asset {
                path,
                relative: relative.into(),
                stamp: meta.stamp,
                required: true,
            }));
        }
    }
    Ok(Linked::Missing)
}

pub fn replacement(report: &Report, index: usize, path: PathBuf) -> Result<Asset> {
    let f = report
        .findings
        .get(index)
        .context("Rescan the project first")?;
    ensure!(
        f.accepts(&path),
        "Choose a local file of the matching media or document type"
    );
    let _guards = local::parents(&path)?;
    let meta = local::probe(&path)?.context("File not found")?;
    ensure!(
        meta.state == State::Resident && !meta.dir && !meta.hidden && meta.stamp.bytes > 0,
        "Choose a non-empty, resident local file, not a placeholder or link"
    );
    let relative = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    Ok(Asset {
        path,
        relative,
        stamp: meta.stamp,
        required: true,
    })
}

pub fn scan(path: PathBuf, fonts: &Fonts, m: &Monitor) -> Result<Report> {
    m.check()?;
    local::local(&path)?;
    let _pins = local::parents(&path)?;
    let meta =
        local::probe(&path)?.context("Project not found. Choose the file or folder again")?;
    let root = if meta.dir {
        path.clone()
    } else {
        path.parent().unwrap().to_owned()
    };
    let title = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut report = Report {
        input: path.clone(),
        root,
        title: title.clone(),
        folder: meta.dir,
        entries: 0,
        excluded: 0,
        documents: vec![],
        findings: vec![],
        assets: BTreeMap::new(),
        evidence_bytes: 0,
    };
    if meta.state != State::Resident {
        report.unavailable(&title, meta)?;
        return Ok(report);
    }
    if meta.dir {
        report.inspect_folder(&path, 0, m)?;
    } else {
        ensure!(
            matches!(
                kind(&path),
                Some(Kind::Office | Kind::Legacy | Kind::Project)
            ),
            "Choose an Office, HTML or Markdown document, or a project folder"
        );
        report.entries = 1;
        report.insert(Asset {
            path,
            relative: title,
            stamp: meta.stamp,
            required: true,
        })?;
    }
    let docs: Vec<_> = report
        .assets
        .values()
        .filter(|a| a.required)
        .cloned()
        .collect();
    ensure!(
        docs.len() <= DOC_LIMIT,
        "More than 512 documents. Select a smaller project folder"
    );
    let mut budget = package::PROJECT_XML;
    for (i, item) in docs.iter().enumerate() {
        m.at(&item.relative, i, docs.len())?;
        let legacy = kind(&item.path) == Some(Kind::Legacy);
        let result = if legacy {
            Err(anyhow::anyhow!(
                "Convert this document to modern Office XML to inspect links and fonts"
            ))
        } else {
            report.document(item, fonts, &mut budget, m)
        };
        let doc = match result {
            Ok(doc) => doc,
            Err(e) => {
                m.check()?;
                report.add(Finding::new(Severity::Blocker, if legacy { "Older or unsupported format" } else { "Inspection incomplete" },
                    &item.relative, "Document", &format!("{e:#}"), "Open a trusted copy in the authoring app, save a fresh supported version and rescan. No repair will be attempted on unreadable data."))?;
                Document {
                    source: item.relative.clone(),
                    inspected: false,
                    links: 0,
                    fonts: 0,
                    media: 0,
                }
            }
        };
        report.documents.push(doc);
    }
    if report.documents.is_empty() {
        report.add(Finding::new(
            Severity::Review,
            "No inspectable documents",
            &report.title.clone(),
            "Project",
            "Only folder availability was checked",
            "Choose an Office, Markdown or HTML document to inspect its links and fonts.",
        ))?;
    }
    report.suggestions();
    report.findings.sort_by_key(|i| i.severity);
    Ok(report)
}
