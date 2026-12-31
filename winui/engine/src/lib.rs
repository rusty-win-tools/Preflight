#[path = r"..\..\..\src\local.rs"]
pub mod local;
#[path = r"..\..\..\src\package.rs"]
mod package;
pub mod project {
    include!(r"..\..\..\src\project.rs");

    pub fn inspect_selected(
        paths: Vec<PathBuf>,
        fonts: impl FnOnce() -> Fonts,
        m: &Monitor,
    ) -> Result<Report> {
        let [path]: [PathBuf; 1] = paths
            .try_into()
            .map_err(|_| anyhow::anyhow!("Choose one document or project folder at a time."))?;
        local::local(&path)?;
        let _parents = local::parents(&path)?;
        let item = local::probe(&path)?.context("The selected item is missing.")?;
        ensure!(
            item.state == State::Resident
                && !item.hidden
                && !restricted(&path.file_name().unwrap_or_default().to_string_lossy()),
            "Choose a fully local file or folder, not a hidden item, placeholder or link."
        );
        if item.dir {
            let _folder = local::pin(&path)?;
            return scan(path, &fonts(), m);
        }
        let kind = kind(&path);
        match kind {
            Some(Kind::Project) => ensure!(
                item.stamp.bytes <= TEXT_LIMIT,
                "Choose a Markdown or HTML file up to 2 MiB."
            ),
            Some(Kind::Office | Kind::Legacy) => ensure!(
                item.stamp.bytes <= package::MAX_BYTES,
                "Choose a document up to 1 GiB."
            ),
            _ => anyhow::bail!("Choose an Office, HTML or Markdown file, or a project folder."),
        }
        let _input = local::open(&path, item.stamp)?;
        let report = scan(path, &fonts(), m)?;
        if kind != Some(Kind::Legacy) && !report.documents.first().is_some_and(|d| d.inspected) {
            let detail = report
                .findings
                .iter()
                .find(|f| f.category == "Inspection incomplete")
                .map_or("The document is not a supported readable format.", |f| {
                    f.target.as_str()
                });
            anyhow::bail!("Document inspection failed. {detail}");
        }
        Ok(report)
    }
}
#[path = r"..\..\..\src\reference.rs"]
mod reference;
pub mod work;

pub mod collect {
    include!(r"..\..\..\src\collect.rs");

    // Show the actual collector's path and collision decisions before copying.
    pub fn preview(
        report: &Report,
        choices: &Choices,
        all: bool,
        page: usize,
        query: &str,
    ) -> Result<serde_json::Value> {
        use serde_json::json;
        const PAGE: usize = 32;
        let plan = Plan::build(report, choices, all)?;
        let query = query.trim().to_lowercase();
        let matches: Vec<_> = plan
            .copies
            .iter()
            .filter(|(_, (target, input))| {
                query.is_empty()
                    || target.to_lowercase().contains(&query)
                    || input.path.to_string_lossy().to_lowercase().contains(&query)
            })
            .collect();
        let page = page.min(matches.len().saturating_sub(1) / PAGE);
        let files: Vec<_> = matches
            .iter()
            .copied()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|(key, (target, input))| {
                let edits = plan.edits.get(key);
                json!({"target":target,"source":input.path,"bytes":input.stamp.bytes,
                "links":edits.map_or(0, |e| e.redirects.values().map(BTreeMap::len).sum::<usize>()),
                "embedded":edits.map_or(0, |e| e.additions.len())})
            })
            .collect();
        let pending = report
            .findings
            .iter()
            .enumerate()
            .filter(|(i, finding)| {
                finding.severity == project::Severity::Blocker && !choices.contains_key(i)
            })
            .count();
        Ok(
            json!({"page":page,"more":(page+1)*PAGE < matches.len(),"files":files,
            "count":plan.copies.len(),"matches":matches.len(),"bytes":plan.bytes,"repairs":choices.len(),
            "pending":pending,"excluded":report.excluded}),
        )
    }
}

#[cfg(test)]
#[path = r"..\..\..\src\tests.rs"]
mod tests;
