use crate::{
    collect::{self, Choices},
    local::Fonts,
    package,
    project::{self, Repair, Severity},
    work::Monitor,
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zip::{ZipWriter, write::SimpleFileOptions};

struct Fixture {
    _root: tempfile::TempDir,
    source: PathBuf,
    destination: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("preflight-test-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let source = dir.path().join("show");
        let destination = dir.path().join("out");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&destination).unwrap();
        Self {
            _root: dir,
            source,
            destination,
        }
    }
}

const LINKS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Id="r1" Target="videos/trailer.mp4" Type="office/video" TargetMode="External"/>
 <Relationship Id="r2" Target="../media/diagram.png" Type="office/image"/>
 <Relationship Id="r3" Target="../media/existing.png" Type="office/image"/>
 <Relationship Id="r4" TargetMode="External" Type="office/hyperlink" Target="notes%20one.pdf"/>
 <Relationship Id="r5" Target="https://example.test/sheet?key=private" Type="office/hyperlink" TargetMode="External"></Relationship>
</Relationships>"#;

fn presentation(path: &Path, relationships: &str, extra: Option<(&str, &str)>) {
    let mut writer = ZipWriter::new(File::create_new(path).unwrap());
    let mut entries = vec![
        (
            "[Content_Types].xml",
            r#"<Types><Default Extension="png" ContentType="image/png"/><Default Extension="xml" ContentType="application/xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships><Relationship Id="r1" Type="office/officeDocument" Target="ppt/presentation.xml"/></Relationships>"#,
        ),
        (
            "ppt/presentation.xml",
            r#"<p:presentation xmlns:p="p" xmlns:r="r"><p:embeddedFont><p:font typeface="Packed Font"/><p:regular r:id="f1"/></p:embeddedFont></p:presentation>"#,
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            r#"<Relationships><Relationship Id="slide" Type="office/slide" Target="slides/slide1.xml"/><Relationship Id="f1" Type="office/font" Target="fonts/font1.fntdata"/></Relationships>"#,
        ),
        ("ppt/fonts/font1.fntdata", "fixture"),
        (
            "ppt/slides/slide1.xml",
            r#"<p:sld xmlns:p="p" xmlns:a="a"><a:latin typeface="Missing Font"/><a:latin typeface="Locally Installed"/><a:latin typeface="Packed Font"/><a:latin typeface="+mn-lt"/></p:sld>"#,
        ),
        ("ppt/slides/_rels/slide1.xml.rels", relationships),
        ("ppt/media/existing.png", "original bytes"),
    ];
    if let Some(item) = extra {
        entries.push(item);
    }
    for (name, content) in entries {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
}

fn fonts() -> Fonts {
    Fonts(["locally installed".to_string()].into())
}

#[test]
fn inspects_real_zip_relationships_fonts_and_evidence_offline() {
    let tmp = Fixture::new();
    let deck = tmp.source.join("talk.pptx");
    presentation(&deck, LINKS, None);
    fs::write(tmp.source.join("notes one.pdf"), b"notes").unwrap();
    let report = project::scan(deck, &fonts(), &Monitor::default()).unwrap();
    assert_eq!(report.count(Severity::Blocker), 2);
    assert_eq!(report.documents[0].links, 3);
    assert_eq!(report.documents[0].fonts, 3);
    assert_eq!(report.documents[0].media, 1);
    for expected in [
        "Local link",
        "Network required",
        "Embedded font",
        "Missing font",
        "Local font",
        "Missing package part",
        "Missing file",
    ] {
        assert!(
            report.findings.iter().any(|f| f.category == expected),
            "{expected}"
        );
    }
    assert!(report.text().contains("ppt/slides/slide1.xml  ·  r1"));
    let out = tmp.destination.join("report.json");
    collect::export(&report, &out).unwrap();
    assert!(collect::export(&report, &out).is_err());
    let json = fs::read_to_string(out).unwrap();
    assert!(!json.contains("private") && !json.contains("preflight-test-"));
}

#[test]
fn repairs_external_and_embedded_media_in_portable_copy_and_rescans_it() {
    let tmp = Fixture::new();
    let deck = tmp.source.join("talk.pptx");
    presentation(&deck, LINKS, None);
    let original = fs::read(&deck).unwrap();
    fs::write(tmp.source.join("trailer.mp4"), b"movie").unwrap();
    fs::write(tmp.source.join("diagram.png"), b"picture").unwrap();
    fs::write(tmp.source.join("notes one.pdf"), b"notes").unwrap();
    fs::write(tmp.source.join("unlinked.png"), b"not part of collection").unwrap();
    let m = Monitor::default();
    let report = project::scan(tmp.source.clone(), &fonts(), &m).unwrap();
    let mut choices = Choices::new();
    for (i, issue) in report.findings.iter().enumerate() {
        if let Some(candidate) = &issue.suggestion {
            let replacement = project::replacement(&report, i, tmp.source.join(candidate)).unwrap();
            choices.insert(i, replacement);
        }
    }
    assert_eq!(choices.len(), 2);
    let receipt =
        collect::collect(&report, &choices, false, &tmp.destination, &fonts(), &m).unwrap();
    assert_eq!(receipt.after.count(Severity::Blocker), 0);
    let folder = receipt.folder.join("Project");
    assert!(!folder.join("unlinked.png").exists());
    assert_eq!(fs::read(folder.join("notes one.pdf")).unwrap(), b"notes");
    assert_eq!(fs::read(deck).unwrap(), original);
    let mut copy = File::open(folder.join("talk.pptx")).unwrap();
    let mut budget = package::PROJECT_XML;
    let inspected = package::inspect(&mut copy, &mut budget, &m).unwrap();
    let rel = inspected
        .links
        .iter()
        .find(|r| r.external && r.id == "r1")
        .unwrap();
    assert_eq!(
        fs::read(folder.join(rel.target.replace('/', "\\"))).unwrap(),
        b"movie"
    );
    let mut zip = package::archive(&mut copy).unwrap();
    for (part, expected) in [
        ("ppt/media/diagram.png", "picture"),
        ("ppt/media/existing.png", "original bytes"),
    ] {
        let mut data = String::new();
        zip.by_name(part)
            .unwrap()
            .read_to_string(&mut data)
            .unwrap();
        assert_eq!(data, expected);
    }
}

#[test]
fn changed_sources_and_cancelled_collection_leave_no_published_result() {
    let tmp = Fixture::new();
    let md = tmp.source.join("show.md");
    fs::write(&md, "![title](images/cover.png)").unwrap();
    let replacement = tmp.source.join("cover.png");
    fs::write(&replacement, b"first").unwrap();
    let m = Monitor::default();
    let report = project::scan(tmp.source.clone(), &fonts(), &m).unwrap();
    assert!(matches!(report.findings[0].repair, Some(Repair::Place(_))));
    let choices = Choices::from([(
        0,
        project::replacement(&report, 0, replacement.clone()).unwrap(),
    )]);
    fs::write(&replacement, b"changed later").unwrap();
    assert!(collect::collect(&report, &choices, false, &tmp.destination, &fonts(), &m).is_err());
    assert_eq!(fs::read_dir(&tmp.destination).unwrap().count(), 0);
    assert!(!tmp.source.join("images").exists());
    let choices = Choices::from([(0, project::replacement(&report, 0, replacement).unwrap())]);
    let receipt =
        collect::collect(&report, &choices, false, &tmp.destination, &fonts(), &m).unwrap();
    assert_eq!(
        fs::read(receipt.folder.join("Project\\images\\cover.png")).unwrap(),
        b"changed later"
    );
    assert_eq!(receipt.after.count(Severity::Blocker), 0);
    m.stop();
    assert!(collect::collect(&report, &choices, false, &tmp.destination, &fonts(), &m).is_err());
    assert_eq!(fs::read_dir(&tmp.destination).unwrap().count(), 1);
}

#[test]
fn identifies_missing_relationship_definitions_and_zero_byte_dependencies() {
    let tmp = Fixture::new();
    let deck = tmp.source.join("reference.pptx");
    presentation(
        &deck,
        LINKS,
        Some((
            "ppt/slides/slide2.xml",
            r#"<p:sld xmlns:p="p" xmlns:r="r"><p:media r:embed="rId8"/></p:sld>"#,
        )),
    );
    fs::write(tmp.source.join("notes one.pdf"), []).unwrap();
    let report = project::scan(deck, &fonts(), &Monitor::default()).unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.category == "Missing relationship" && f.target == "rId8")
    );
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.category == "Empty dependency" && f.severity == Severity::Blocker)
    );
}

#[test]
fn refuses_invalid_xml_and_unbounded_or_ambiguous_packages() {
    let tmp = Fixture::new();
    let m = Monitor::default();
    let signed = tmp.source.join("protected.pptx");
    presentation(&signed, LINKS, Some(("_xmlsignatures/sig1.xml", "<x/>")));
    let report = project::scan(signed.clone(), &fonts(), &m).unwrap();
    assert!(report.findings.iter().all(|f| f.repair.is_none()));
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.category == "Protected content")
    );
    let mut tiny_budget = 1;
    assert!(package::inspect(&mut File::open(signed).unwrap(), &mut tiny_budget, &m).is_err());
    for (i, (rels, extra)) in [
        ("<!DOCTYPE r><Relationships/>", None),
        ("<Relationships>", None),
        (LINKS, Some(("../bad.png", "ignored"))),
        (LINKS, Some(("ppt/media/EXISTING.png", "ignored"))),
    ]
    .into_iter()
    .enumerate()
    {
        let path = tmp.source.join(format!("bad{i}.pptx"));
        presentation(&path, rels, extra);
        let report = project::scan(path, &fonts(), &m).unwrap();
        assert!(!report.documents[0].inspected);
        assert_eq!(report.findings[0].severity, Severity::Blocker);
    }
}
