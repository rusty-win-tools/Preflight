use crate::{
    local::{self, Fonts},
    package,
    project::{self, Asset, Repair, Report, ext},
    work::Monitor,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

pub type Choices = BTreeMap<usize, Asset>;
type Redirects = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Default)]
struct Update {
    redirects: Redirects,
    additions: BTreeMap<String, Asset>,
}

#[derive(Default)]
struct Plan {
    copies: BTreeMap<String, (String, Asset)>,
    edits: BTreeMap<String, Update>,
    bytes: u64,
}

impl Plan {
    fn include(&mut self, output: String, source: Asset) -> Result<()> {
        local::relative(&output)?;
        let key = output.to_uppercase();
        if let Some((_, existing)) = self.copies.get(&key) {
            ensure!(
                existing.path == source.path,
                "Two different files would be named {output}. Revise the replacements"
            );
        } else {
            self.bytes = self.bytes.saturating_add(source.stamp.bytes);
            self.copies.insert(key, (output, source));
        }
        Ok(())
    }

    fn build(report: &Report, choices: &Choices, all: bool) -> Result<Self> {
        let mut plan = Self::default();
        for file in report.assets.values().filter(|asset| all || asset.required) {
            plan.include(file.relative.clone(), file.clone())?;
        }
        for (&i, file) in choices {
            let item = report
                .findings
                .get(i)
                .context("Invalid replacement. Scan again")?;
            ensure!(
                item.accepts(&file.path),
                "Wrong replacement type for {}",
                item.target
            );
            let doc = item.source.to_uppercase();
            ensure!(plan.copies.contains_key(&doc), "Source document is missing");
            match item
                .repair
                .as_ref()
                .context("This item needs manual review")?
            {
                Repair::Redirect { part, id, .. } => {
                    let uri = format!("Preflight-links/item-{:05}.{}", i + 1, ext(&file.path));
                    let output = Path::new(&item.source)
                        .parent()
                        .unwrap_or(Path::new(""))
                        .join(uri.replace('/', "\\"))
                        .to_string_lossy()
                        .into_owned();
                    plan.include(output, file.clone())?;
                    plan.edits
                        .entry(doc)
                        .or_default()
                        .redirects
                        .entry(part.clone())
                        .or_default()
                        .insert(id.clone(), uri);
                }
                Repair::Place(name) => plan.include(name.clone(), file.clone())?,
                Repair::Embed(part) => {
                    let additions = &mut plan.edits.entry(doc).or_default().additions;
                    if let Some(existing) = additions.get(part) {
                        ensure!(
                            existing.path == file.path,
                            "Conflicting replacements for {part}. Choose one file per missing part"
                        );
                    } else {
                        plan.bytes = plan.bytes.saturating_add(file.stamp.bytes);
                        additions.insert(part.clone(), file.clone());
                    }
                }
            }
        }
        ensure!(
            !plan.copies.is_empty(),
            "No resident files selected. Choose a different project or include unlinked assets"
        );
        ensure!(
            plan.bytes <= 64 * 1024 * 1024 * 1024 && plan.copies.len() <= 30_000,
            "Collection exceeds 64 GiB or 30,000 files. Choose a smaller project"
        );
        Ok(plan)
    }
}

fn transfer(
    mut input: impl Read,
    mut output: impl Write,
    expected: u64,
    m: &Monitor,
) -> Result<[u8; 32]> {
    let mut buf = vec![0; 256 * 1024];
    let mut digest = Sha256::new();
    let mut total = 0;
    loop {
        m.check()?;
        let count = input.read(&mut buf)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        ensure!(
            total <= expected,
            "File grew during collection. Rescan first"
        );
        output.write_all(&buf[..count])?;
        digest.update(&buf[..count]);
        m.add(count as u64);
    }
    ensure!(total == expected, "File was truncated during collection");
    Ok(digest.finalize().into())
}

struct Bounded<'a> {
    output: File,
    monitor: &'a Monitor,
}

impl Write for Bounded<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.monitor.stopped() {
            return Err(io::Error::other("Cancelled"));
        }
        if self
            .output
            .stream_position()?
            .saturating_add(buf.len() as u64)
            > package::MAX_BYTES
        {
            return Err(io::Error::other("Repaired document exceeds 1 GiB"));
        }
        let n = self.output.write(buf)?;
        self.monitor.add(n as u64);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

impl Seek for Bounded<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.output.seek(pos)
    }
}

fn readback(path: &Path) -> Result<File> {
    let meta = local::probe(path)?.context("Output disappeared")?;
    local::open(path, meta.stamp)
}

fn modify(input: &mut File, path: &Path, update: &Update, m: &Monitor) -> Result<()> {
    let mut budget = package::PROJECT_XML;
    let original = package::inspect(input, &mut budget, m)?;
    ensure!(
        !original.macros && !original.signed,
        "Refusing to modify signed or macro-bearing content"
    );
    let mut zip = package::archive(input)?;
    let out = Bounded {
        output: File::create_new(path)?,
        monitor: m,
    };
    let mut writer = ZipWriter::new(out);
    let mut changed = 0;
    for i in 0..zip.len() {
        m.check()?;
        let file = zip.by_index(i)?;
        if let Some(links) = update.redirects.get(file.name()) {
            let name = file.name().to_owned();
            let data = package::part_bytes(file)?;
            let edited = package::rewrite(&data, links)?;
            writer.start_file(
                &name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )?;
            writer.write_all(&edited)?;
            changed += 1;
        } else {
            writer.raw_copy_file(file)?;
        }
    }
    ensure!(
        changed == update.redirects.len(),
        "Relationship parts changed. Scan again"
    );
    let mut embedded = BTreeMap::new();
    for (part, file) in &update.additions {
        ensure!(
            !original.parts.contains(part)
                && original
                    .links
                    .iter()
                    .any(|r| r.missing && !r.external && r.target == *part),
            "Embedded part changed. Scan again"
        );
        let _pin = local::parents(&file.path)?;
        let content = local::open(&file.path, file.stamp)?;
        writer.start_file(
            part,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        let hash = transfer(content, &mut writer, file.stamp.bytes, m)?;
        embedded.insert(part.clone(), (file.stamp.bytes, hash));
    }
    writer.finish()?.output.sync_all()?;
    let mut output = readback(path)?;
    let after = package::inspect(&mut output, &mut budget, m)?;
    ensure!(
        original.parts.is_subset(&after.parts),
        "Repair lost a document part"
    );
    for (part, ids) in &update.redirects {
        for (id, target) in ids {
            ensure!(
                after
                    .links
                    .iter()
                    .any(|r| r.part == *part && r.external && &r.id == id && &r.target == target),
                "The repaired relationship did not verify"
            );
        }
    }
    let mut copied = package::archive(&mut output)?;
    for (name, (bytes, digest)) in embedded {
        ensure!(
            transfer(copied.by_name(&name)?, io::sink(), bytes, m)? == digest,
            "Embedded media verification failed"
        );
    }
    Ok(())
}

pub struct Receipt {
    pub folder: PathBuf,
    pub files: usize,
    pub repairs: usize,
    pub after: Arc<Report>,
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = File::create_new(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

pub fn collect(
    report: &Report,
    choices: &Choices,
    include_all: bool,
    parent: &Path,
    fonts: &Fonts,
    m: &Monitor,
) -> Result<Receipt> {
    let plan = Plan::build(report, choices, include_all)?;
    let _guards = local::tree(parent)?;
    if report.folder {
        let _source = local::tree(&report.root)?;
        ensure!(
            !local::inside(&fs::canonicalize(parent)?, &fs::canonicalize(&report.root)?),
            "Choose a destination outside the source project"
        );
    }
    let staging = tempfile::Builder::new()
        .prefix("Preflight - ")
        .tempdir_in(parent)?;
    let project = staging.path().join("Project");
    let after = {
        let _stage = local::pin(staging.path())?;
        fs::create_dir(&project)?;
        let _project = local::pin(&project)?;
        for (i, (key, (name, asset))) in plan.copies.iter().enumerate() {
            m.at(name, i, plan.copies.len())?;
            let (dest, _parents) = local::destination(&project, name)?;
            let _source = local::parents(&asset.path)?;
            let mut src =
                local::open(&asset.path, asset.stamp).with_context(|| format!("Reading {name}"))?;
            if let Some(edits) = plan.edits.get(key) {
                modify(&mut src, &dest, edits, m).with_context(|| format!("Repairing {name}"))?;
            } else {
                let mut output = File::create_new(&dest)?;
                let digest = transfer(&mut src, &mut output, asset.stamp.bytes, m)?;
                output.sync_all()?;
                drop(output);
                ensure!(
                    transfer(readback(&dest)?, io::sink(), asset.stamp.bytes, m)? == digest,
                    "Verification failed: {name}"
                );
            }
        }
        m.at("Rechecking the portable project", 0, 0)?;
        let after = project::scan(project.clone(), fonts, m)?;
        write(
            &staging.path().join("Original findings.txt"),
            report.text().as_bytes(),
        )?;
        let note = format!(
            "{} files collected · {} replacements requested. Review Original findings for skipped or unavailable files. Test offline before sharing.\r\n\r\n{}",
            plan.copies.len(),
            choices.len(),
            after.text()
        );
        write(
            &staging.path().join("Portable findings.txt"),
            note.as_bytes(),
        )?;
        after
    };
    m.check()?;
    Ok(Receipt {
        folder: staging.keep(),
        files: plan.copies.len(),
        repairs: choices.len(),
        after: Arc::new(after),
    })
}

pub fn export(report: &Report, path: &Path) -> Result<()> {
    let _parents = local::parents(path)?;
    let bytes = match ext(path).as_str() {
        "txt" => report.text().into_bytes(),
        "json" => serde_json::to_vec_pretty(report)?,
        _ => anyhow::bail!("Select a new .txt or .json report"),
    };
    ensure!(
        local::probe(path)?.is_none(),
        "Choose a new filename; existing files are not overwritten"
    );
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}
