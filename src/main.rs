#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod collect;
mod local;
mod package;
mod project;
mod reference;
mod work;

#[cfg(test)]
mod tests;

use collect::{Choices, Receipt};
use project::{Finding, Repair, Report, Severity};
use pulse_ui::{self as kit, Shell, eframe, egui::*};
use std::{path::PathBuf, sync::Arc, time::Duration};
use work::{Done, Job, Task};

fn main() {
    kit::run("Preflight", |_, shell| App::new(shell));
}

enum Dialog {
    Replace(PathBuf),
    Detail(usize),
    Matches(Vec<usize>),
    Collect(PathBuf, bool),
    Switch,
    Clear,
}

struct App {
    shell: Shell,
    page: usize,
    report: Option<Arc<Report>>,
    choices: Choices,
    include_all: bool,
    filter: String,
    level: usize,
    repair_filter: String,
    doc_filter: String,
    asset_filter: String,
    show_assets: bool,
    job: Option<Job>,
    task: Option<Task>,
    dialog: Option<Dialog>,
    error: Option<String>,
    saved: Option<PathBuf>,
    receipt: Option<Receipt>,
    closing: bool,
}

fn fix_kind(item: &Finding) -> &'static str {
    match item.repair {
        Some(Repair::Redirect { .. }) => "Relink a local copy",
        Some(Repair::Embed(_)) => "Embed replacement",
        Some(Repair::Place(_)) => "Supply missing file",
        None => "Manual review",
    }
}

fn level_color(t: kit::Palette, level: Severity) -> Color32 {
    match level {
        Severity::Blocker => t.danger,
        Severity::Review => t.warning,
        Severity::Ready => t.series[0],
    }
}

fn search(filter: &mut kit::TextFilter, item: &Finding) -> bool {
    filter.matches(&item.source)
        || filter.matches(item.category)
        || filter.matches(&item.target)
        || filter.matches(&item.location)
}

fn stats(ui: &mut Ui, t: kit::Palette, r: &Report) -> Option<usize> {
    let mut clicked = None;
    kit::card_row(ui, t, 3, |cols| {
        for (i, level) in [Severity::Blocker, Severity::Review, Severity::Ready]
            .into_iter()
            .enumerate()
        {
            let count = r.count(level);
            cols[i].scope(|ui| {
                ui.label(
                    RichText::new(count.to_string())
                        .font(kit::bold(27.))
                        .color(level_color(t, level)),
                );
                if ui
                    .button(["Blockers", "Review", "Ready checks"][i])
                    .clicked()
                {
                    clicked = Some(i + 1);
                }
            });
        }
    });
    clicked
}

impl App {
    fn new(shell: Shell) -> Self {
        Self {
            shell,
            page: 0,
            report: None,
            choices: Choices::new(),
            include_all: false,
            filter: String::new(),
            level: 0,
            repair_filter: String::new(),
            doc_filter: String::new(),
            asset_filter: String::new(),
            show_assets: false,
            job: None,
            task: None,
            dialog: None,
            error: None,
            saved: None,
            receipt: None,
            closing: false,
        }
    }

    fn scanned(&mut self, report: Arc<Report>) {
        self.report = Some(report);
        self.page = 0;
        self.filter.clear();
        self.level = 0;
        self.repair_filter.clear();
        self.doc_filter.clear();
        self.asset_filter.clear();
        self.include_all = false;
        self.show_assets = false;
        self.choices.clear();
        self.receipt = None;
        self.saved = None;
    }

    fn complete(&mut self, result: anyhow::Result<Done>) {
        match result {
            Err(e) => self.error = Some(format!("{e:#}")),
            Ok(Done::Scan(report)) => self.scanned(report),
            Ok(Done::Choose(index, item)) => {
                self.choices.insert(index, item);
                self.shell
                    .notice("Replacement queued for the portable copy only");
            }
            Ok(Done::Collect(receipt)) => {
                self.receipt = Some(receipt);
                self.page = 3;
            }
            Ok(Done::Export(file)) => self.saved = Some(file),
        }
    }

    fn scan(&mut self, path: PathBuf) {
        if self.choices.is_empty() {
            self.job = Some(Job::Scan(path));
        } else {
            self.dialog = Some(Dialog::Replace(path));
        }
    }

    fn pick(&mut self, folder: bool) {
        let chosen = if folder {
            rfd::FileDialog::new()
                .set_title("Choose a local project folder")
                .pick_folder()
        } else {
            rfd::FileDialog::new()
                .set_title("Choose a presentation or document")
                .add_filter(
                    "Presentations, documents and project files",
                    &[
                        "pptx", "pptm", "ppsx", "ppsm", "potx", "potm", "docx", "docm", "xlsx",
                        "xlsm", "xltx", "xltm", "dotx", "dotm", "ppt", "doc", "xls", "odp", "md",
                        "markdown", "htm", "html",
                    ],
                )
                .add_filter("All files", &["*"])
                .pick_file()
        };
        if let Some(path) = chosen {
            self.scan(path);
        }
    }

    fn export(&mut self, json: bool) {
        let Some(report) = &self.report else {
            self.shell.notice("Inspect a document first");
            return;
        };
        let ext = if json { "json" } else { "txt" };
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("Preflight report.{ext}"))
            .add_filter("Findings", &[ext])
            .save_file()
        {
            self.job = Some(Job::Export(report.clone(), path));
        }
    }

    fn finding_page(&mut self, level: usize, filter: String) {
        self.filter = filter;
        self.level = level;
        self.page = 1;
    }

    fn choose(&mut self, index: usize, path: Option<PathBuf>) {
        if let Some(report) = &self.report
            && let Some(path) = path.or_else(|| {
                rfd::FileDialog::new()
                    .set_title("Choose a fully local replacement")
                    .pick_file()
            })
        {
            self.job = Some(Job::Choose(report.clone(), index, path));
        }
    }

    fn overview(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, "Offline preflight", |ui| {
            if ui
                .button("Project folder…")
                .on_hover_text("Ctrl+Shift+O")
                .clicked()
            {
                self.pick(true);
            }
            if kit::primary(ui, t, "Open file…")
                .on_hover_text("Ctrl+O")
                .clicked()
            {
                self.pick(false);
            }
        });
        let Some(report) = self.report.clone() else {
            kit::empty(
                ui,
                t,
                "\u{e8a5}",
                "Will it work without Wi-Fi?",
                "Drop a presentation or project folder here. Check file links, cloud availability and font references before you travel.",
            );
            kit::panel(ui, t, |ui| {
                ui.label(kit::section("Check the original. Repair a copy."));
                for (i, tip) in [
                    "Inspect PowerPoint, Word and Excel XML packages plus HTML and Markdown project links.",
                    "Review exact parts, relationship IDs and paths. Preflight never follows network links or opens placeholder content.",
                    "Choose replacement media and collect a verified portable folder. Originals stay where they are.",
                ].into_iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        kit::badge(ui, t, &(i+1).to_string());
                        ui.add(Label::new(tip).wrap());
                    });
                }
            });
            ui.label(kit::small(t, "No Office installation required. Local static checks cannot guarantee playback or appearance on another PC."));
            return;
        };
        kit::panel(ui, t, |ui| {
            ui.add(Label::new(kit::section(&report.title)).truncate())
                .on_hover_text(report.input.display().to_string());
            ui.label(format!(
                "{} entries  ·  {} documents  ·  {} resident project files  ·  {} excluded",
                report.entries,
                report.documents.len(),
                report.assets.len(),
                report.excluded
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.button("Scan again").on_hover_text("F5").clicked() {
                    self.scan(report.input.clone());
                }
                if ui.button("Document report").clicked() {
                    self.page = 4;
                }
                if ui.button("Export…").clicked() {
                    self.export(false);
                }
            });
        });
        if let Some(level) = stats(ui, t, &report) {
            self.finding_page(level, String::new());
        }
        let fixes = report
            .findings
            .iter()
            .filter(|item| item.repair.is_some())
            .count();
        kit::panel(ui, t, |ui| {
            ui.label(kit::section(if report.count(Severity::Blocker) > 0 {
                "Resolve offline blockers first"
            } else if report.count(Severity::Review) > 0 {
                "Manual checks remain"
            } else {
                "No barriers found in checked items"
            }));
            ui.label(format!("{fixes} items support a replacement in the portable copy. Test on the destination PC before presenting."));
            ui.horizontal_wrapped(|ui| {
                if kit::primary(ui, t, "See findings").clicked() {
                    self.finding_page(0, String::new());
                }
                if ui
                    .add_enabled(fixes != 0, Button::new("Plan repairs"))
                    .clicked()
                {
                    self.page = 2;
                }
                if ui.button("Collect files").clicked() {
                    self.page = 3;
                }
            });
        });
        if report.findings.iter().any(|f| f.category.contains("Cloud")) {
            ui.colored_label(t.warning, "Cloud items were skipped. Make a resident copy outside the sync folder, then scan again.");
        }
    }

    fn findings(&mut self, ui: &mut Ui, report: &Report) {
        let t = self.shell.t;
        kit::header(ui, "Findings", |ui| {
            if ui.button("Export all…").clicked() {
                self.export(false);
            }
        });
        kit::filter_bar(
            ui,
            t,
            &mut self.filter,
            "Filter by source, part, target or category",
            &format!("{} checks", report.findings.len()),
        );
        ui.horizontal_wrapped(|ui| {
            for (i, name) in ["All", "Blockers", "Review", "Ready", "Replaceable"]
                .into_iter()
                .enumerate()
            {
                ui.selectable_value(&mut self.level, i, name);
            }
        });
        let mut filter = kit::TextFilter::new(&self.filter);
        let shown: Vec<_> = report
            .findings
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let visible = match self.level {
                    1 => f.severity == Severity::Blocker,
                    2 => f.severity == Severity::Review,
                    3 => f.severity == Severity::Ready,
                    4 => f.repair.is_some(),
                    _ => true,
                };
                (visible && search(&mut filter, f)).then_some(i)
            })
            .collect();
        ui.label(kit::small(
            t,
            format!(
                "{} shown   ·   Open a row for evidence and repair options",
                shown.len()
            ),
        ));
        if shown.is_empty() {
            kit::empty(
                ui,
                t,
                "\u{e721}",
                "No matching findings",
                "Check another category, clear the filter or see the report for inspected documents.",
            );
        }
        ScrollArea::vertical()
            .id_salt(("issues", self.level))
            .max_height(ui.available_height().clamp(210., 730.))
            .show_rows(ui, 64., shown.len(), |ui, range| {
                for idx in range {
                    let i = shown[idx];
                    let f = &report.findings[i];
                    let selected = self.choices.contains_key(&i);
                    let label = if selected {
                        "Queued"
                    } else {
                        f.severity.text()
                    };
                    let title = format!("{label}   ·   {}   ·   {}", f.category, f.target);
                    let detail = format!("{}   ·   {}", f.source, f.location);
                    if kit::item(ui, t, &title, &detail, selected)
                        .on_hover_text(f.details())
                        .clicked()
                    {
                        self.dialog = Some(Dialog::Detail(i));
                    }
                }
            });
    }

    fn repairs(&mut self, ui: &mut Ui, report: &Report) {
        let t = self.shell.t;
        kit::header(ui, "Repair queue", |ui| {
            if kit::primary(ui, t, "Collect files").clicked() {
                self.page = 3;
            }
        });
        let fixes: Vec<_> = report
            .findings
            .iter()
            .enumerate()
            .filter(|(_, f)| f.repair.is_some())
            .collect();
        if fixes.is_empty() {
            kit::empty(
                ui,
                t,
                "\u{e73e}",
                "No file replacements available",
                "Use Findings for manual steps. Fonts, protected packages and cloud files must be handled outside Preflight.",
            );
            if ui.button("Review findings").clicked() {
                self.finding_page(0, String::new());
            }
            return;
        }
        ui.label("Choose a local replacement per item. Only new copies are edited. Filename matches are suggestions, not proof of the correct media.");
        let suggestions: Vec<_> = fixes
            .iter()
            .filter_map(|(i, f)| {
                (f.suggestion.is_some() && !self.choices.contains_key(i)).then_some(*i)
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !suggestions.is_empty(),
                    Button::new(format!("Review {} matches…", suggestions.len())),
                )
                .clicked()
            {
                self.dialog = Some(Dialog::Matches(suggestions));
            }
            if ui
                .add_enabled(!self.choices.is_empty(), Button::new("Clear queue…"))
                .clicked()
            {
                self.dialog = Some(Dialog::Clear);
            }
        });
        kit::filter_bar(
            ui,
            t,
            &mut self.repair_filter,
            "Search replacement targets",
            &format!("{} queued", self.choices.len()),
        );
        let mut filter = kit::TextFilter::new(&self.repair_filter);
        let rows: Vec<_> = fixes
            .into_iter()
            .filter(|(_, item)| search(&mut filter, item))
            .collect();
        if rows.is_empty() {
            ui.label("No matching targets. Clear the filter to see all repairs.");
        }
        ScrollArea::vertical()
            .id_salt("repairs")
            .max_height(ui.available_height().clamp(210., 730.))
            .show_rows(ui, 64., rows.len(), |ui, range| {
                for idx in range {
                    let (i, item) = rows[idx];
                    let choice = self.choices.get(&i);
                    let title = format!("{}   ·   {}", fix_kind(item), item.target);
                    let detail = if let Some(file) = choice {
                        format!("Queued   ·   {}", file.path.display())
                    } else if let Some(name) = &item.suggestion {
                        format!("Suggested   ·   {name}")
                    } else {
                        format!("Choose file   ·   {}", item.source)
                    };
                    if kit::item(ui, t, &title, &detail, choice.is_some())
                        .on_hover_text(item.details())
                        .clicked()
                    {
                        self.dialog = Some(Dialog::Detail(i));
                    }
                }
            });
    }

    fn collection(&mut self, ui: &mut Ui, report: &Report) {
        let t = self.shell.t;
        kit::header(ui, "Portable collection", |ui| {
            if ui.button("Review repairs").clicked() {
                self.page = 2;
            }
        });
        if let Some(receipt) = &self.receipt {
            kit::panel(ui, t, |ui| {
                ui.label(kit::section("Last collection verified"));
                ui.add(Label::new(receipt.folder.display().to_string()).wrap());
                ui.label(format!(
                    "{} files   ·   {} replacements   ·   {} blockers in the copy",
                    receipt.files,
                    receipt.repairs,
                    receipt.after.count(Severity::Blocker)
                ));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Show folder").clicked()
                        && let Err(e) = kit::native::reveal(&receipt.folder)
                    {
                        self.error = Some(e.to_string());
                    }
                    if ui.button("View copy findings…").clicked() {
                        self.dialog = Some(Dialog::Switch);
                    }
                });
            });
        }
        kit::panel(ui, t, |ui| {
            ui.label(kit::section("Create a separate travel folder"));
            ui.label("Includes inspected project documents, available linked files, queued replacements and before/after reports. Existing names and relative folders are preserved.");
            if report.folder {
                ui.checkbox(
                    &mut self.include_all,
                    "Also include unlinked supported media and documents",
                );
            }
            let assets: Vec<_> = report
                .assets
                .values()
                .filter(|a| self.include_all || a.required)
                .collect();
            let bytes = assets
                .iter()
                .map(|a| a.stamp.bytes)
                .chain(self.choices.values().map(|a| a.stamp.bytes))
                .fold(0u64, u64::saturating_add);
            ui.label(format!(
                "{} source files   ·   {} replacements   ·   approximately {}",
                assets.len(),
                self.choices.len(),
                kit::bytes(bytes)
            ));
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!assets.is_empty(), |ui| {
                    if kit::primary(ui, t, "Choose destination…").clicked()
                        && let Some(parent) = rfd::FileDialog::new()
                            .set_title("Select a folder outside the project")
                            .pick_folder()
                    {
                        self.dialog = Some(Dialog::Collect(parent, false));
                    }
                });
                ui.toggle_value(&mut self.show_assets, "Review file list");
            });
            if self.show_assets {
                kit::filter_bar(
                    ui,
                    t,
                    &mut self.asset_filter,
                    "Filter included files",
                    &format!("{} files", assets.len()),
                );
                let mut filter = kit::TextFilter::new(&self.asset_filter);
                let list: Vec<_> = assets
                    .into_iter()
                    .filter(|a| filter.matches(&a.relative))
                    .collect();
                ScrollArea::vertical()
                    .id_salt("asset-list")
                    .max_height(290.)
                    .show_rows(ui, kit::ROW, list.len(), |ui, range| {
                        for i in range {
                            let f = list[i];
                            kit::row(
                                ui,
                                t,
                                &[
                                    (&f.relative, 0.75, Align::Min),
                                    (&kit::bytes(f.stamp.bytes), 0.25, Align::Max),
                                ],
                                false,
                                false,
                            )
                            .on_hover_text(f.path.display().to_string());
                        }
                    });
            }
        });
        let pending = report
            .findings
            .iter()
            .enumerate()
            .filter(|(i, f)| f.severity == Severity::Blocker && !self.choices.contains_key(i))
            .count();
        if pending > 0 || report.excluded > 0 {
            ui.colored_label(t.warning, format!("{pending} unaddressed blockers   ·   {} hidden, temporary or unsupported entries excluded", report.excluded));
        }
        ui.label(kit::small(t, "No online downloads or font copying. The copy may still contain macros or unresolved links. Read both reports and test the Project folder on the destination PC."));
    }

    fn documents(&mut self, ui: &mut Ui, report: &Report) {
        let t = self.shell.t;
        kit::header(ui, "Document report", |ui| {
            if ui.button("JSON…").clicked() {
                self.export(true);
            }
            if kit::primary(ui, t, "Text report…")
                .on_hover_text("Ctrl+E")
                .clicked()
            {
                self.export(false);
            }
        });
        ui.label("Reports include all findings and relative paths, not document contents or the repair queue. Keep private file names and link evidence secure.");
        let links: usize = report.documents.iter().map(|d| d.links).sum();
        let media: usize = report.documents.iter().map(|d| d.media).sum();
        ui.label(kit::small(t, format!("{links} external references   ·   {media} embedded media parts   ·   Open a document row to filter findings")));
        kit::filter_bar(
            ui,
            t,
            &mut self.doc_filter,
            "Search document paths",
            &format!("{} documents", report.documents.len()),
        );
        let mut filter = kit::TextFilter::new(&self.doc_filter);
        let docs: Vec<_> = report
            .documents
            .iter()
            .filter(|d| filter.matches(&d.source))
            .collect();
        if docs.is_empty() {
            ui.label(
                "No matching documents. Export still includes folder and availability checks.",
            );
        }
        ScrollArea::vertical()
            .id_salt("documents")
            .max_height(ui.available_height().clamp(220., 740.))
            .show_rows(ui, 64., docs.len(), |ui, range| {
                for i in range {
                    let d = docs[i];
                    let detail = if d.inspected {
                        format!(
                            "{} links  ·  {} font families  ·  {} embedded media parts",
                            d.links, d.fonts, d.media
                        )
                    } else {
                        "Manual check needed".to_owned()
                    };
                    if kit::item(ui, t, &d.source, &detail, false)
                        .on_hover_text(&d.source)
                        .clicked()
                    {
                        self.finding_page(0, d.source.clone());
                    }
                }
            });
    }

    fn detail(&mut self, ui: &mut Ui, r: &Arc<Report>, index: usize, height: f32) -> bool {
        let t = self.shell.t;
        let item = &r.findings[index];
        ui.colored_label(
            level_color(t, item.severity),
            format!("{}   ·   {}", item.severity.text(), item.category),
        );
        ScrollArea::vertical().id_salt(("evidence", index)).max_height(height).show(ui, |ui| {
            for (label, value) in [("Source", &item.source), ("Location", &item.location), ("Evidence", &item.target)] {
                ui.label(kit::small(t, label));
                ui.add(Label::new(value).wrap().selectable(true));
            }
            ui.separator();
            ui.label(&item.advice);
            if let Some(repair) = &item.repair {
                ui.label(kit::section(fix_kind(item)));
                match repair {
                    Repair::Redirect { .. } => ui.label("A selected file will be copied beside the document and the link changed to a relative path in the new package."),
                    Repair::Embed(_) => ui.label("Use the same file extension. Preflight cannot confirm that Office supports the codec."),
                    Repair::Place(_) => ui.label("The replacement will be copied to the missing relative path. The project document will not be edited."),
                };
                if let Some(choice) = self.choices.get(&index) {
                    ui.add(Label::new(format!("Queued: {}", choice.path.display())).wrap());
                } else if let Some(name) = &item.suggestion {
                    ui.add(Label::new(format!("Suggested: {name}")).wrap());
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Close").clicked() {
                return true;
            }
            if ui.button("Copy details").clicked() {
                ui.ctx().copy_text(item.details());
                self.shell.notice("Finding copied");
            }
            if item.repair.is_some() {
                if self.choices.contains_key(&index) {
                    if ui.button("Remove").clicked() {
                        self.choices.remove(&index);
                        return true;
                    }
                } else if let Some(name) = &item.suggestion
                    && ui.button("Use match").clicked()
                {
                    self.choose(index, Some(r.root.join(name)));
                    return true;
                }
                if kit::primary(ui, t, "Choose file…").clicked() {
                    self.choose(index, None);
                    return true;
                }
            }
            false
        })
        .inner
    }

    fn confirm(&mut self, ctx: &Context) {
        let (Some(mut dialog), Some(report)) = (self.dialog.take(), self.report.clone()) else {
            return;
        };
        let t = self.shell.t;
        let title = match &dialog {
            Dialog::Replace(_) => "Replace current inspection?",
            Dialog::Detail(_) => "Finding details",
            Dialog::Matches(_) => "Review suggested matches",
            Dialog::Collect(..) => "Create portable collection?",
            Dialog::Switch => "View the portable copy?",
            Dialog::Clear => "Clear planned replacements?",
        };
        let close = kit::dialog(ctx, t, title, |ui| {
            let mut enabled = true;
            let height = (ctx.content_rect().height() - 245.).clamp(150., 460.);
            let action = match &mut dialog {
                Dialog::Detail(index) => return self.detail(ui, &report, *index, height),
                Dialog::Replace(path) => {
                    ui.add(Label::new(path.display().to_string()).truncate());
                    ui.label("A successful scan clears the current replacement queue. Existing collections and originals are unaffected.");
                    "Scan now"
                }
                Dialog::Switch => {
                    ui.label("Replace this view with the automatic rescan of the portable Project folder? Your current replacement queue will clear.");
                    "View copy"
                }
                Dialog::Clear => {
                    ui.label("Remove every queued replacement? This does not change any files.");
                    "Clear queue"
                }
                Dialog::Matches(indices) => {
                    ui.label("Check these names carefully. Each replacement applies to a new copy, not the original.");
                    ScrollArea::vertical()
                        .id_salt("suggested")
                        .max_height(height - 40.)
                        .show_rows(ui, 64., indices.len(), |ui, range| {
                            for i in range {
                                let f = &report.findings[indices[i]];
                                let detail = f.suggestion.as_deref().unwrap_or_default();
                                kit::item(ui, t, &f.target, detail, false)
                                    .on_hover_text(format!("{}\n{detail}", f.source));
                            }
                        });
                    "Queue matches"
                }
                Dialog::Collect(parent, accepted) => {
                    ui.label(
                        "Create a new folder with a Project subfolder and two text reports under:",
                    );
                    ui.add(Label::new(parent.display().to_string()).truncate())
                        .on_hover_text(parent.display().to_string());
                    ui.label(format!("{} replacements. Unavailable files are omitted. Unresolved links, private paths and active content may remain. Only share reviewed files.", self.choices.len()));
                    ui.checkbox(accepted, "I reviewed the selection and will test the copy");
                    enabled = *accepted;
                    "Create & verify"
                }
            };
            ui.horizontal_wrapped(|ui| {
                if ui.button("Cancel").clicked() {
                    return true;
                }
                if !ui
                    .add_enabled_ui(enabled, |ui| kit::primary(ui, t, action))
                    .inner
                    .clicked()
                {
                    return false;
                }
                match &dialog {
                    Dialog::Replace(path) => self.job = Some(Job::Scan(path.clone())),
                    Dialog::Collect(path, _) => {
                        self.job = Some(Job::Collect(
                            report.clone(),
                            self.choices.clone(),
                            self.include_all,
                            path.clone(),
                        ))
                    }
                    Dialog::Clear => self.choices.clear(),
                    Dialog::Switch => {
                        if let Some(receipt) = &self.receipt {
                            self.scanned(receipt.after.clone());
                        }
                    }
                    Dialog::Matches(indices) => {
                        for &i in indices {
                            if let Some(s) = &report.findings[i].suggestion
                                && let Some(asset) = report.assets.get(&s.to_uppercase())
                                && report.findings[i].accepts(&asset.path)
                                && asset.stamp.bytes > 0
                            {
                                self.choices.insert(i, asset.clone());
                            }
                        }
                        self.shell.notice(
                            "Matches queued. Review the portable file list before collecting.",
                        );
                    }
                    Dialog::Detail(_) => {}
                }
                true
            })
            .inner
        });
        if !close {
            self.dialog = Some(dialog);
        }
    }

    fn status(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if let Some(task) = &self.task {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
            let (path, done, total) = task.monitor.status.lock().unwrap().clone();
            kit::panel(ui, t, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(task.label);
                    ui.label(kit::small(
                        t,
                        if total > 0 {
                            format!("{} of {total}", done + 1)
                        } else {
                            format!("{done} entries")
                        },
                    ));
                    let bytes = task.monitor.processed();
                    if bytes > 0 {
                        ui.label(kit::small(t, format!("{} processed", kit::bytes(bytes))));
                    }
                    if task.monitor.stopped() {
                        ui.label("Stopping…");
                    } else if ui.button("Cancel").clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        task.monitor.stop();
                    }
                });
                if total > 0 {
                    kit::meter(ui, t, done as f32 / total as f32, t.accent);
                }
                ui.add(Label::new(kit::small(t, path)).truncate());
            });
        } else if let Some(e) = self.error.clone() {
            kit::panel(ui, t, |ui| {
                ScrollArea::vertical()
                    .id_salt("notice-error")
                    .max_height(110.)
                    .show(ui, |ui| {
                        ui.colored_label(t.danger, e);
                    });
                if ui.button("Dismiss").clicked() {
                    self.error = None;
                }
            });
        } else if let Some(path) = self.saved.clone() {
            kit::panel(ui, t, |ui| {
                ui.add(Label::new(format!("Report saved: {}", path.display())).truncate());
                ui.horizontal(|ui| {
                    if ui.button("Show file").clicked()
                        && let Err(e) = kit::native::reveal(&path)
                    {
                        self.error = Some(e.to_string());
                    }
                    if ui.button("Dismiss").clicked() {
                        self.saved = None;
                    }
                });
            });
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if let Some(result) = self.task.as_ref().and_then(Task::poll) {
            self.task = None;
            self.complete(result);
            if self.closing {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
        }
        if let Some(task) = &self.task
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            task.monitor.stop();
            self.closing = true;
        }
        if self.task.is_none() && self.dialog.is_none() {
            let dropped = kit::dropped(ctx);
            if dropped.len() == 1 {
                self.scan(dropped[0].clone());
            } else if !dropped.is_empty() {
                self.shell
                    .notice("Drop one project folder or document at a time");
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::O)) {
                self.pick(true);
            } else if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
                self.pick(false);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::E)) {
                self.export(false);
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F5))
                && let Some(r) = &self.report
            {
                self.scan(r.input.clone());
            }
            for (page, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5]
                .into_iter()
                .enumerate()
            {
                if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, key)) {
                    self.page = page;
                }
            }
        }
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                ("\u{e9d5}", "Overview"),
                ("\u{e7ba}", "Findings"),
                ("\u{e90f}", "Repairs"),
                ("\u{e8b7}", "Collect"),
                ("\u{e8a5}", "Report"),
            ],
            "Ctrl+O   Open file\nF5   Scan again",
        );
        let t = self.shell.t;
        kit::body(t).show(ctx, |ui| {
            self.status(ui);
            ui.add_enabled_ui(self.task.is_none(), |ui| {
                ScrollArea::vertical().id_salt(("page", self.page)).auto_shrink([false, false]).show(ui, |ui| {
                    if self.page == 0 { self.overview(ui); }
                    else if let Some(report) = self.report.clone() {
                        match self.page {
                            1 => self.findings(ui, &report),
                            2 => self.repairs(ui, &report),
                            3 => self.collection(ui, &report),
                            _ => self.documents(ui, &report),
                        }
                    } else {
                        kit::empty(ui, t, "\u{e721}", "Start with an inspection", "Choose a document or project folder to review findings, plan repairs and create a portable collection.");
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Open file…").clicked() { self.pick(false); }
                            if ui.button("Project folder…").clicked() { self.pick(true); }
                        });
                    }
                });
            });
        });
        self.confirm(ctx);
        if let Some(job) = self.job.take() {
            self.saved = None;
            self.error = None;
            match Task::spawn(ctx.clone(), job) {
                Ok(task) => {
                    self.task = Some(task);
                    ctx.request_repaint();
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        self.shell.finish(ctx);
    }
}
