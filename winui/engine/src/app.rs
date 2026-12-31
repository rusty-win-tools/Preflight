use anyhow::{Context, Result, ensure};
use rusty_preflight_engine::{
    collect::{self, Choices, Receipt},
    local::{self, Fonts},
    project::{self, Asset, Repair, Report, Severity},
    work::Monitor,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    thread::{self, JoinHandle},
};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Scan {
        paths: Vec<PathBuf>,
        revision: u64,
        discard: bool,
    },
    Findings {
        copy: bool,
        page: usize,
        level: String,
        query: String,
    },
    Queue {
        revision: u64,
        index: usize,
        path: Option<PathBuf>,
    },
    QueueMatches {
        revision: u64,
        indices: Vec<usize>,
        reviewed: bool,
    },
    Remove {
        revision: u64,
        index: Option<usize>,
    },
    Plan {
        all: bool,
        page: usize,
        #[serde(default)]
        query: String,
    },
    Collect {
        revision: u64,
        all: bool,
        destination: PathBuf,
        reviewed: bool,
    },
    Export {
        revision: u64,
        copy: bool,
        folder: PathBuf,
        name: String,
        json: bool,
    },
    Reveal {
        revision: u64,
    },
    RevealExport,
    Poll,
    Cancel,
}

enum Outcome {
    Scanned(Arc<Report>),
    Collected(Receipt),
}

#[derive(Default)]
pub struct Engine {
    report: Option<Arc<Report>>,
    choices: Choices,
    receipt: Option<Receipt>,
    last_export: Option<PathBuf>,
    revision: u64,
    plan: Option<(u64, bool)>,
    worker: Option<(Arc<Monitor>, JoinHandle<Result<Outcome>>)>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some((monitor, worker)) = self.worker.take() {
            monitor.stop();
            let _ = worker.join();
        }
    }
}

fn summary(report: &Report) -> Value {
    json!({"input":report.input,"title":report.title,"folder":report.folder,
        "entries":report.entries,"excluded":report.excluded,"documents":report.documents,
        "blockers":report.count(Severity::Blocker),"review":report.count(Severity::Review),
        "ready":report.count(Severity::Ready),"assets":report.assets.len(),
        "required":report.assets.values().filter(|a|a.required).count()})
}

fn suggested(report: &Report, index: usize) -> Result<&Asset> {
    let relative = report
        .findings
        .get(index)
        .and_then(|f| f.suggestion.as_deref())
        .context("Choose a replacement file.")?;
    report
        .assets
        .get(&relative.to_uppercase())
        .context("The suggested file is no longer in this project.")
}

fn checked_match(report: &Report, index: usize) -> Result<Asset> {
    let previous = suggested(report, index)?;
    let fresh = project::replacement(report, index, previous.path.clone())?;
    ensure!(
        fresh.stamp == previous.stamp,
        "A suggested file changed. Rescan and review it again."
    );
    Ok(fresh)
}

impl Engine {
    fn start(
        &mut self,
        work: impl FnOnce(&Monitor) -> Result<Outcome> + Send + 'static,
    ) -> Result<Value> {
        let monitor = Arc::<Monitor>::default();
        let progress = monitor.clone();
        let worker = thread::Builder::new().spawn(move || work(&progress))?;
        self.worker = Some((monitor, worker));
        Ok(json!({}))
    }

    fn poll(&mut self) -> Result<Value> {
        let (m, job) = self.worker.as_ref().context("No active inspection.")?;
        if !job.is_finished() {
            let (path, done, total) = m.status.lock().unwrap().clone();
            return Ok(
                json!({"busy":true, "path":path,"done":done,"total":total,"bytes":m.processed()}),
            );
        }
        let (monitor, job) = self.worker.take().unwrap();
        match job
            .join()
            .map_err(|_| anyhow::anyhow!("Inspection stopped unexpectedly."))??
        {
            Outcome::Scanned(report) => {
                monitor.check()?;
                self.revision += 1;
                self.choices.clear();
                self.plan = None;
                self.receipt = None;
                self.report = Some(report);
            }
            Outcome::Collected(receipt) => {
                self.revision += 1;
                self.receipt = Some(receipt);
            }
        }
        Ok(
            json!({"busy":false,"revision":self.revision,"source":summary(self.source(false)?),
            "receipt":self.receipt.as_ref().map(|r|json!({"folder":r.folder,"files":r.files,
                "repairs":r.repairs,"copy":summary(&r.after)}))}),
        )
    }

    fn source(&self, copy: bool) -> Result<&Report> {
        if copy {
            Ok(&self
                .receipt
                .as_ref()
                .context("Create the portable copy first.")?
                .after)
        } else {
            self.report
                .as_deref()
                .context("Inspect a document or project first.")
        }
    }

    fn findings(&self, copy: bool, page: usize, level: &str, query: &str) -> Result<Value> {
        const PAGE: usize = 25;
        let report = self.source(copy)?;
        let query = query.trim().to_lowercase();
        let matches: Vec<_> = report
            .findings
            .iter()
            .enumerate()
            .filter(|(i, f)| {
                let included = match level {
                    "All" => true,
                    "Repairable" => f.repair.is_some() && !copy,
                    "Queued" => !copy && self.choices.contains_key(i),
                    "Matches" => {
                        !copy
                            && f.repair.is_some()
                            && f.suggestion.is_some()
                            && !self.choices.contains_key(i)
                    }
                    _ => f.severity.text() == level,
                };
                included
                    && (query.is_empty()
                        || [&f.source, &f.location, &f.target, &f.advice]
                            .iter()
                            .any(|field| field.to_lowercase().contains(&query))
                        || f.category.to_lowercase().contains(&query)
                        || f.suggestion
                            .as_ref()
                            .is_some_and(|p| p.to_lowercase().contains(&query))
                        || (!copy
                            && self.choices.get(i).is_some_and(|a| {
                                a.path.to_string_lossy().to_lowercase().contains(&query)
                            })))
            })
            .collect();
        let page = page.min(matches.len().saturating_sub(1) / PAGE);
        let rows: Vec<_> = matches
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|(index, f)| {
                let repair = match &f.repair {
                    Some(Repair::Redirect { .. }) => "Relink a local copy",
                    Some(Repair::Embed(_)) => "Embed replacement",
                    Some(Repair::Place(_)) => "Supply missing file",
                    None => "",
                };
                json!({"index":index, "finding":f, "details":f.details(), "repair":if copy {""} else {repair},
                "hint":suggested(report, *index).ok().filter(|_| !copy).map(|a|&a.path),
                "queued":self.choices.get(index).filter(|_| !copy).map(|a|&a.path)})
            })
            .collect();
        Ok(
            json!({"page":page,"more":(page+1)*PAGE < matches.len(),"rows":rows,
            "count":matches.len(),"revision":self.revision}),
        )
    }

    fn guard(&self, revision: u64) -> Result<()> {
        ensure!(
            self.report.is_some() && revision == self.revision,
            "Inspection or queue changed. Review it again."
        );
        Ok(())
    }

    fn changed(&mut self) -> Value {
        self.plan = None;
        self.revision += 1;
        json!({"revision":self.revision,"queued":self.choices.len()})
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        use Request::*;
        let command: Request = serde_json::from_value(request.clone())?;
        match command {
            Poll => return self.poll(),
            Cancel => {
                if let Some((m, _)) = &self.worker {
                    m.stop();
                }
                return Ok(json!({}));
            }
            _ => ensure!(
                self.worker.is_none(),
                "Finish or cancel the active task first."
            ),
        }
        match command {
            Scan {
                paths,
                revision,
                discard,
            } => {
                ensure!(
                    revision == self.revision && (discard || self.choices.is_empty()),
                    "Review queued replacements before scanning."
                );
                self.start(move |m| {
                    Ok(Outcome::Scanned(Arc::new(project::inspect_selected(
                        paths,
                        Fonts::installed,
                        m,
                    )?)))
                })
            }
            Findings {
                copy,
                page,
                level,
                query,
            } => self.findings(copy, page, &level, &query),
            Queue {
                revision,
                index,
                path,
            } => {
                self.guard(revision)?;
                let report = self.source(false)?;
                let asset = match path {
                    Some(path) => project::replacement(report, index, path)?,
                    None => checked_match(report, index)?,
                };
                self.choices.insert(index, asset);
                Ok(self.changed())
            }
            QueueMatches {
                revision,
                indices,
                reviewed,
            } => {
                self.guard(revision)?;
                ensure!(
                    reviewed && (1..=25).contains(&indices.len()),
                    "Review one page of matches before queuing it."
                );
                let report = self.source(false)?;
                let mut next = self.choices.clone();
                for index in indices {
                    ensure!(
                        !next.contains_key(&index),
                        "A selected item is already queued."
                    );
                    next.insert(index, checked_match(report, index)?);
                }
                collect::preview(report, &next, false, 0, "")?;
                self.choices = next;
                Ok(self.changed())
            }
            Remove { revision, index } => {
                self.guard(revision)?;
                if let Some(index) = index {
                    self.choices.remove(&index);
                } else {
                    self.choices.clear();
                }
                Ok(self.changed())
            }
            Plan { all, page, query } => {
                let report = self.source(false)?;
                ensure!(
                    !all || report.folder,
                    "Extra files are available only with a folder inspection."
                );
                let mut data = collect::preview(report, &self.choices, all, page, &query)?;
                data["revision"] = json!(self.revision);
                self.plan = Some((self.revision, all));
                Ok(data)
            }
            Collect {
                revision,
                all,
                destination,
                reviewed,
            } => {
                self.guard(revision)?;
                ensure!(
                    self.plan.take() == Some((revision, all)) && reviewed,
                    "Review the selection before collecting."
                );
                let report = self.report.clone().unwrap();
                let choices = self.choices.clone();
                self.start(move |m| {
                    let _source = local::tree(&report.root)?;
                    let _destination = local::tree(&destination)?;
                    ensure!(
                        !local::inside(&destination.canonicalize()?, &report.root.canonicalize()?),
                        "Choose a destination outside the source project."
                    );
                    Ok(Outcome::Collected(collect::collect(
                        &report,
                        &choices,
                        all,
                        &destination,
                        &Fonts::installed(),
                        m,
                    )?))
                })
            }
            Export {
                revision,
                copy,
                folder,
                name,
                json,
            } => {
                let name = name.trim();
                ensure!(
                    local::component(name) && name.len() <= 100,
                    "Choose a short plain file name."
                );
                self.guard(revision)?;
                let extension = if json { "json" } else { "txt" };
                let path = folder.join(format!("{name}.{extension}"));
                collect::export(self.source(copy)?, &path)?;
                self.last_export = Some(path);
                Ok(json!({"path":self.last_export}))
            }
            RevealExport => {
                let path = self
                    .last_export
                    .as_deref()
                    .context("Export a report first.")?;
                let _pins = local::parents(path)?;
                let metadata = local::probe(path)?.context("Report no longer available.")?;
                ensure!(
                    !metadata.dir && metadata.state == local::State::Resident,
                    "The saved report was replaced or moved."
                );
                Ok(json!({"path":path}))
            }
            Reveal { revision } => {
                self.guard(revision)?;
                let receipt = self
                    .receipt
                    .as_ref()
                    .context("Create and verify a copy first.")?;
                let _pins = local::tree(&receipt.folder)?;
                Ok(json!({"path":receipt.folder}))
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_match_changes_only_the_plan_and_invalidates_old_review() {
        let dir = tempfile::Builder::new()
            .prefix("preflight-winui-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        std::fs::write(dir.path().join("notes.md"), "![demo](pictures/cover.png)").unwrap();
        std::fs::write(dir.path().join("cover.png"), b"test").unwrap();
        let report =
            project::scan(dir.path().into(), &Fonts::default(), &Monitor::default()).unwrap();
        let mut engine = Engine::default();
        engine.report = Some(Arc::new(report));
        let matches = engine.findings(false, 0, "Repairable", "COVER").unwrap();
        assert_eq!(matches["count"], 1);
        let index = &matches["rows"][0]["index"];
        let changed = engine
            .handle(&json!({"op":"queue","revision":0,"index":index}))
            .unwrap();
        assert_eq!(changed["queued"], 1);
        assert_eq!(engine.findings(false, 0, "Queued", "").unwrap()["count"], 1);
        let plan = engine
            .handle(&json!({"op":"plan","all":false,"page":0}))
            .unwrap();
        assert_eq!(plan["count"], 2);
        assert!(!dir.path().join("pictures").exists());
        assert!(engine.handle(&json!({"op":"collect","all":false,"destination":dir.path(),"revision":0,"reviewed":true})).is_err());
        assert!(engine.handle(&json!({"op":"collect","all":false,"destination":dir.path(),"revision":1,"reviewed":false})).is_err());
    }

    #[test]
    fn export_cannot_escape_a_chosen_folder() {
        for name in [r"..\outside", "CON", "report:stream"] {
            let err = Engine::default()
                .handle(
                    &json!({"op":"export","revision":0,"folder":"fixture","name":name,"json":true,"copy":false}),
                )
                .unwrap_err();
            assert!(err.to_string().contains("file name"));
        }
    }

    #[test]
    fn last_saved_report_survives_rejected_exports_and_is_checked_before_reveal() {
        let dir = tempfile::Builder::new()
            .prefix("preflight-report-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let doc = dir.path().join("example.md");
        std::fs::write(&doc, "Offline notes").unwrap();
        let mut engine = Engine::default();
        engine.report = Some(Arc::new(
            project::scan(doc, &Fonts::default(), &Monitor::default()).unwrap(),
        ));
        let save = json!({"op":"export","revision":0,"copy":false,"folder":dir.path(),"name":"Notes","json":true});
        let reveal = json!({"op":"reveal_export"});
        assert!(engine.handle(&reveal).is_err());
        let result = engine.handle(&save).unwrap();
        assert!(engine.handle(&save).is_err());
        assert_eq!(engine.handle(&reveal).unwrap(), result);
        std::fs::rename(dir.path().join("Notes.json"), dir.path().join("moved.json")).unwrap();
        assert!(engine.handle(&reveal).is_err());
    }

    #[test]
    fn handoff_validates_one_supported_resident_input_and_cancel_keeps_previous_work() {
        let dir = tempfile::Builder::new()
            .prefix("preflight-handoff-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let doc = dir.path().join("notes.md");
        let wrong = dir.path().join("other.txt");
        let oversized = dir.path().join("big.md");
        let invalid = dir.path().join("invalid.docx");
        std::fs::write(&doc, "![demo](assets/banner.png)").unwrap();
        std::fs::write(dir.path().join("banner.png"), b"fixture").unwrap();
        std::fs::write(&wrong, b"not a supported format").unwrap();
        std::fs::write(&invalid, b"not a package").unwrap();
        std::fs::File::create_new(&oversized)
            .unwrap()
            .set_len(2 * 1024 * 1024 + 1)
            .unwrap();
        let read = |inputs| project::inspect_selected(inputs, Fonts::default, &Monitor::default());
        for inputs in [
            vec![],
            vec![doc.clone(), wrong.clone()],
            vec![wrong],
            vec![oversized],
            vec![invalid],
        ] {
            assert!(read(inputs).is_err());
        }
        let first = read(vec![dir.path().into()]).unwrap();
        let next = read(vec![doc]).unwrap();
        assert_eq!(next.documents.len(), 1);
        let mut engine = Engine::default();
        engine.report = Some(Arc::new(first));
        let index = engine.findings(false, 0, "Matches", "").unwrap()["rows"][0]["index"].clone();
        engine
            .handle(&json!({"op":"queue","revision":0,"index":index}))
            .unwrap();
        let monitor = Arc::<Monitor>::default();
        monitor.stop();
        engine.worker = Some((
            monitor,
            thread::spawn(move || Ok(Outcome::Scanned(Arc::new(next)))),
        ));
        while !engine.worker.as_ref().unwrap().1.is_finished() {
            thread::yield_now();
        }
        assert!(engine.poll().is_err());
        assert_eq!(engine.choices.len(), 1);
        assert!(engine.source(false).unwrap().folder);
    }

    #[test]
    fn match_batch_is_atomic_rechecks_sources_and_binds_collection_options() {
        let dir = tempfile::Builder::new()
            .prefix("preflight-matches-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        std::fs::write(
            dir.path().join("notes.md"),
            "![a](images/a.png)\n![b](images/b.png)",
        )
        .unwrap();
        std::fs::write(dir.path().join("a.png"), b"first").unwrap();
        std::fs::write(dir.path().join("b.png"), b"second").unwrap();
        let read = || {
            project::inspect_selected(vec![dir.path().into()], Fonts::default, &Monitor::default())
                .unwrap()
        };
        let mut engine = Engine::default();
        engine.report = Some(Arc::new(read()));
        let matches = engine.findings(false, 0, "Matches", "").unwrap();
        assert_eq!(matches["count"], 2);
        let indices: Vec<_> = matches["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["index"].clone())
            .collect();
        let queue = json!({"op":"queue_matches","indices":indices,"revision":0,"reviewed":true});
        let mut denied = queue.clone();
        denied["reviewed"] = json!(false);
        assert!(engine.handle(&denied).is_err());
        std::fs::write(dir.path().join("b.png"), b"changed size").unwrap();
        assert!(engine.handle(&queue).is_err());
        assert!(engine.choices.is_empty());
        engine.report = Some(Arc::new(read()));
        assert_eq!(engine.handle(&queue).unwrap()["queued"], 2);
        assert!(engine.handle(&queue).is_err());
        assert_eq!(
            engine.findings(false, 0, "Matches", "").unwrap()["count"],
            0
        );
        let plan = engine
            .handle(&json!({"op":"plan","page":0,"all":false,"query":"A.PNG"}))
            .unwrap();
        assert_eq!(plan["count"], 3);
        assert_eq!(plan["matches"], 1);
        assert_eq!(plan["pending"], 0);
        let mut collect = json!({"op":"collect","all":true,"destination":dir.path(),"revision":1,"reviewed":true});
        assert!(engine.handle(&collect).is_err());
        collect["all"] = json!(false);
        assert!(engine.handle(&collect).is_err());
        assert!(!dir.path().join("images").exists());
    }
}
