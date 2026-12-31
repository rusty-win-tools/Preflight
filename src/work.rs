use crate::{
    collect::{self, Choices, Receipt},
    local::Fonts,
    project::{self, Asset, Report},
};
use anyhow::{Context, Result, ensure};
use pulse_ui::egui;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Default)]
pub struct Monitor {
    cancelled: AtomicBool,
    bytes: AtomicU64,
    pub status: Mutex<(String, usize, usize)>,
}

impl Monitor {
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
    pub fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.stopped(), "Cancelled. No collection published");
        Ok(())
    }
    pub fn at(&self, name: &str, done: usize, total: usize) -> Result<()> {
        self.check()?;
        *self.status.lock().unwrap() = (name.to_owned(), done, total);
        Ok(())
    }
    pub fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
    pub fn processed(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
}

pub enum Job {
    Scan(PathBuf),
    Choose(Arc<Report>, usize, PathBuf),
    Collect(Arc<Report>, Choices, bool, PathBuf),
    Export(Arc<Report>, PathBuf),
}

pub enum Done {
    Scan(Arc<Report>),
    Choose(usize, Asset),
    Collect(Receipt),
    Export(PathBuf),
}

impl Job {
    fn run(self, m: &Monitor) -> Result<Done> {
        Ok(match self {
            Self::Scan(path) => Done::Scan(Arc::new(project::scan(path, &Fonts::installed(), m)?)),
            Self::Choose(report, index, path) => {
                Done::Choose(index, project::replacement(&report, index, path)?)
            }
            Self::Collect(report, choices, all, parent) => Done::Collect(collect::collect(
                &report,
                &choices,
                all,
                &parent,
                &Fonts::installed(),
                m,
            )?),
            Self::Export(report, path) => {
                collect::export(&report, &path)?;
                Done::Export(path)
            }
        })
    }
}

pub struct Task {
    pub label: &'static str,
    pub monitor: Arc<Monitor>,
    rx: mpsc::Receiver<Result<Done>>,
    join: Option<thread::JoinHandle<()>>,
}

impl Task {
    pub fn spawn(ctx: egui::Context, job: Job) -> Result<Self> {
        let monitor = Arc::new(Monitor::default());
        let m = monitor.clone();
        let label = match &job {
            Job::Scan(_) => "Inspecting project",
            Job::Choose(..) => "Checking replacement",
            Job::Collect(..) => "Collecting & verifying",
            Job::Export(..) => "Writing report",
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("Preflight inspection".into())
            .spawn(move || {
                let _ = tx.send(job.run(&m));
                ctx.request_repaint();
            })
            .context("Cannot start worker")?;
        Ok(Self {
            monitor,
            label,
            rx,
            join: Some(join),
        })
    }

    pub fn poll(&self) -> Option<Result<Done>> {
        match self.rx.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!(
                "Inspection stopped unexpectedly. Try scanning a smaller folder"
            ))),
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.monitor.stop();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
