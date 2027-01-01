using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using System.Text.Json;
using Windows.ApplicationModel.DataTransfer;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly List<(Grid Bar, TextBlock Status, ProgressBar Progress)> inspectionBars = [];
    private bool inspecting;

    private static TextBlock Hint(string text)
    {
        var hint = Caption(text);
        hint.TextWrapping = TextWrapping.Wrap;
        hint.TextTrimming = TextTrimming.None;
        return hint;
    }

    private static TextBlock Section(string text)
    {
        var title = Heading(text);
        title.TextWrapping = TextWrapping.Wrap;
        title.TextTrimming = TextTrimming.None;
        return title;
    }

    private static CheckBox Option(string text)
    {
        var option = new CheckBox { Content = new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap } };
        AutomationProperties.SetName(option, text);
        return option;
    }

    private static TextBlock Detail(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, IsTextSelectionEnabled = true };

    private static string Bytes(JsonElement size)
    {
        string[] units = ["B", "KiB", "MiB", "GiB", "TiB"];
        int i = 0;
        double value = size.GetDouble();
        while (value >= 1024 && i < units.Length - 1) { value /= 1024; i++; }
        return $"{value:N1} {units[i]}";
    }

    private Grid InspectionPage(FrameworkElement body, FrameworkElement? tools = null, FrameworkElement? footer = null)
    {
        var message = RustyUi.Cell("", muted: true);
        var progress = new ProgressBar();
        AutomationProperties.SetName(progress, "Inspection or collection progress");
        var cancel = ActionButton("Cancel (Esc)", async () => await CallAsync(new { op = "cancel" }));
        var bar = Row(new ProgressRing { Width = 25, Height = 25, IsActive = true },
            new StackPanel { Spacing = 5, VerticalAlignment = VerticalAlignment.Center, Children = { message, progress } }, cancel);
        bar.Visibility = Visibility.Collapsed;
        bar.Margin = new(0, 0, 10, 10);
        inspectionBars.Add((bar, message, progress));
        var page = new Grid();
        page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        if (tools != null)
        {
            tools.Margin = new Thickness(0, 0, 10, 10);
            page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            Grid.SetRow(tools, 1);
            page.Children.Add(tools);
        }
        page.RowDefinitions.Add(new RowDefinition());
        var scroll = new ScrollViewer { Content = body, Padding = new(0, 0, 10, 0) };
        Grid.SetRow(scroll, page.RowDefinitions.Count - 1);
        page.Children.Add(bar);
        page.Children.Add(scroll);
        if (footer != null)
        {
            footer.Margin = new Thickness(0, 10, 10, 0);
            Grid.SetRow(footer, page.RowDefinitions.Count);
            page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            page.Children.Add(footer);
        }
        return page;
    }

    private async Task<JsonElement> Inspect(object request, string title)
    {
        if (inspecting) throw new InvalidOperationException("Wait for the active task or cancel it first.");
        inspecting = true;
        try
        {
            await CallAsync(request);
            foreach (var (bar, text, progress) in inspectionBars)
            {
                text.Text = title;
                progress.Visibility = Visibility.Collapsed;
                bar.Visibility = Visibility.Visible;
            }
            while (true)
            {
                await Task.Delay(165);
                var status = await CallAsync(new { op = "poll" });
                if (!status.GetProperty("busy").GetBoolean()) return status;
                int done = status.GetProperty("done").GetInt32(), total = status.GetProperty("total").GetInt32();
                string count = total == 0 ? $"{done:N0}" : $"{done:N0} / {total:N0}";
                foreach (var (_, text, progress) in inspectionBars)
                {
                    text.Text = $"{title}  ·  {count}  ·  {Bytes(status.GetProperty("bytes"))} processed  ·  {status.GetProperty("path")}";
                    progress.Visibility = ShowIf(total > 0);
                    if (total > 0) progress.Value = Math.Clamp(100d * done / total, 0, 100);
                }
            }
        }
        finally
        {
            inspecting = false;
            foreach (var (bar, _, _) in inspectionBars) bar.Visibility = Visibility.Collapsed;
        }
    }

    private FrameworkElement Pages(int page, int count, int pageSize, bool more, Func<int, Task> load)
    {
        var previous = ActionButton("Previous", () => load(page - 1));
        var next = ActionButton("Next", () => load(page + 1));
        previous.IsEnabled = page > 0;
        next.IsEnabled = more;
        var range = Caption($"Page {page + 1:N0} of {(count + pageSize - 1) / pageSize:N0}");
        range.Margin = new(4, 8, 4, 0);
        return RustyUi.Toolbar(previous, range, next);
    }

    private static Grid Totals(string label, int count) =>
        RustyUi.Cells((Hint(label), 2.5), (RustyUi.Cell($"{count:N0}", true), 1));

    private static Grid DocumentLine(FrameworkElement name, string links, string fonts, string media,
        FrameworkElement action, bool header = false)
    {
        var values = RustyUi.Cells((RustyUi.Cell(links, true, header), 1),
            (RustyUi.Cell(fonts, true, header), 1), (RustyUi.Cell(media, true, header), 1), (action, 1.95));
        var row = RustyUi.Pair(name, values, 556, .92);
        row.Padding = new Thickness(8, 6, 8, 6);
        return row;
    }

    private static Grid CollectionLine(FrameworkElement path, string size, string links, string embedded, bool header = false)
    {
        var values = RustyUi.Cells((RustyUi.Cell(size, true, header), 1.5),
            (RustyUi.Cell(links, true, header), 1), (RustyUi.Cell(embedded, true, header), 1.25));
        var row = RustyUi.Pair(path, values, 550, 1.2);
        row.Padding = new Thickness(8, 7, 8, 7);
        return row;
    }

    private static Border TableHeader(Grid row)
    {
        var header = RustyUi.Inset(row);
        header.Padding = new Thickness(0);
        return header;
    }

    private void BuildPages()
    {
        JsonElement? source = null, receipt = null;
        ulong revision = 0;
        int queued = 0, searchVersion = 0, planVersion = 0;
        bool copy = false, exporting = false, edited = false, queuing = false;
        var overview = new StackPanel { Spacing = 12 };
        var findings = new StackPanel { Spacing = 10 };
        var matches = new StackPanel { Spacing = 8 };
        var repairs = new StackPanel { Spacing = 10 };
        var replacements = new StackPanel { Spacing = 8 };
        var collection = new StackPanel { Spacing = 10 };
        var collectionTools = new StackPanel();
        var planSummary = new StackPanel { Spacing = 6 };
        var chooseDestination = new ContentControl { IsEnabled = false, VerticalAlignment = VerticalAlignment.Center };
        var output = new StackPanel { Spacing = 8 };
        var report = new StackPanel { Spacing = 10 };
        var reportTools = new StackPanel();
        var reportSummary = new StackPanel { Spacing = 6 };
        var docs = new StackPanel { Spacing = 8 };
        var saved = new StackPanel { Spacing = 6 };
        var name = new TextBox { Header = "Report name (without extension)", Text = "Preflight report", MaxLength = 100 };
        var query = new TextBox { PlaceholderText = "Document, link, part or advice", MaxLength = 512 };
        var severity = new ComboBox { ItemsSource = new[] { "All", "Blocker", "Review", "Ready" }, SelectedIndex = 0, Width = 142 };
        var repairKinds = new ComboBox { ItemsSource = new[] { "Repairable", "Matches", "Queued" }, SelectedIndex = 0, Width = 142 };
        var repairQuery = new TextBox { PlaceholderText = "Filter replacements", MaxLength = 512 };
        var fileQuery = new TextBox { PlaceholderText = "Filter source and destination paths", MaxLength = 512 };
        var docQuery = new TextBox { PlaceholderText = "Search document paths", MaxLength = 512 };
        var include = Option("Include unlinked supported media and documents");
        var accepted = Option("I reviewed the files and replacements and will test the copy.");
        var scope = Card(RustyUi.Pair(planSummary, new StackPanel { Spacing = 7, Children = {
            Section("Portable project"),
            Hint("Copy resident documents, available dependencies and queued replacements into a new Project folder. No files are changed in the original."),
            include, ActionButton("Inspect queued repairs", () => ShowRepairs(2))
        }}, 650));
        var approval = RustyUi.Inset(RustyUi.Pair(accepted, chooseDestination, 554, 1.9));
        var saveReport = Card(RustyUi.Pair(reportSummary, new StackPanel { Spacing = 8, Children = {
            name, RustyUi.Toolbar(ActionButton("Save text", () => Export(false), true),
                ActionButton("Save JSON", () => Export(true))),
            Hint("Exports include every finding, not just the documents matching your search."), saved
        }}, 652));
        var findingStatus = RustyUi.Cell("", muted: true);
        var repairStatus = RustyUi.Cell("", muted: true);
        foreach (var status in new[] { findingStatus, repairStatus })
        {
            status.IsTextSelectionEnabled = true;
            AutomationProperties.SetLiveSetting(status, Microsoft.UI.Xaml.Automation.Peers.AutomationLiveSetting.Polite);
        }
        AutomationProperties.SetName(query, "Search findings");
        AutomationProperties.SetName(severity, "Finding severity");
        AutomationProperties.SetName(repairQuery, "Search replacements");
        AutomationProperties.SetName(repairKinds, "Repair status");
        AutomationProperties.SetName(fileQuery, "Search included files");
        AutomationProperties.SetName(docQuery, "Search document paths");
        bool Active() => inspecting || exporting || queuing;
        CanClosePreviewAsync = async () =>
        {
            if (Active()) { Notify("Wait for the current task before closing."); return false; }
            return !edited || await ConfirmAsync("Discard the repair queue?", "Uncollected replacements will be lost. Originals stay unchanged.", "Discard");
        };

        JsonElement Viewed() => copy && receipt.HasValue ? receipt.Value.GetProperty("copy")
            : source ?? throw new InvalidOperationException("Inspect a file or project first.");

        Task ShowFindings(bool useCopy, int level = 0, string search = "")
        {
            copy = useCopy;
            query.Text = search;
            severity.SelectedIndex = level;
            GoTo(1);
            return Task.CompletedTask;
        }

        Task ShowRepairs(int level = 0)
        {
            repairQuery.Text = "";
            repairKinds.SelectedIndex = level;
            GoTo(2);
            return Task.CompletedTask;
        }

        async Task Scan(bool folder, bool rescan = false)
        {
            if (Active()) return;
            string? path = rescan ? source?.GetProperty("input").GetString() : folder ? await OpenFolderAsync()
                : await OpenFileAsync(".pptx", ".pptm", ".potx", ".potm", ".ppsx", ".ppsm", ".docx", ".docm", ".dotx", ".dotm",
                    ".xlsx", ".xlsm", ".xltx", ".xltm", ".html", ".htm", ".md", ".markdown", ".ppt", ".doc", ".xls", ".pps", ".pot", ".odp", ".odt", ".ods", ".key");
            if (path != null) await InspectInputs([path]);
        }

        async Task InspectInputs(string[] paths)
        {
            if (Active()) throw new InvalidOperationException("Finish the current task before changing projects.");
            if (paths.Length != 1) throw new InvalidOperationException("Choose one document or project folder at a time.");
            ulong version = revision;
            bool discard = queued > 0;
            if (discard && !await ConfirmAsync("Replace this inspection?", $"Scanning {paths[0]} will clear {queued} queued replacements if successful. Existing files stay intact.", "Inspect")) return;
            var result = await Inspect(new { op = "scan", paths, revision = version, discard }, "Inspecting");
            searchVersion++;
            planVersion++;
            source = result.GetProperty("source");
            receipt = null;
            revision = result.GetProperty("revision").GetUInt64();
            queued = 0;
            edited = copy = false;
            accepted.IsChecked = include.IsChecked = false;
            severity.SelectedIndex = repairKinds.SelectedIndex = 0;
            query.Text = repairQuery.Text = fileQuery.Text = docQuery.Text = "";
            GoTo(0);
        }

        ReceivePathsAsync = InspectInputs;

        async Task ShowFolder()
        {
            var result = await CallAsync(new { op = "reveal", revision });
            if (!await Launcher.LaunchFolderPathAsync(result.GetProperty("path").GetString()!))
                throw new InvalidOperationException("File Explorer did not open the collection.");
        }

        Border CollectionSummary(JsonElement last)
        {
            var after = last.GetProperty("copy");
            var original = source ?? throw new InvalidOperationException("Inspect the original first.");
            Grid Comparison(string label, string field) => RustyUi.Cells((Hint(label), 1.55),
                (RustyUi.Cell($"{original.GetProperty(field).GetInt32():N0}", true), 1),
                (RustyUi.Cell($"{after.GetProperty(field).GetInt32():N0}", true), 1));
            var summary = new StackPanel { Spacing = 8, Children = {
                Heading("Last verified collection"),
                Detail(last.GetProperty("folder").GetString()!),
                Hint($"{last.GetProperty("files")} files  ·  {last.GetProperty("repairs")} replacements"),
                RustyUi.Toolbar(ActionButton("Show folder", ShowFolder), ActionButton("Inspect copy as new source…", async () =>
                {
                    if (await ConfirmAsync("Work on the copy?", "Replace the current inspection with a fresh scan of the copied Project folder? Neither project will be changed.", "Inspect copy"))
                        await InspectInputs([after.GetProperty("input").GetString()!]);
                }))
            }};
            var totals = new StackPanel { Spacing = 6, Children = {
                RustyUi.Cells((Caption("Checks"), 1.55), (RustyUi.Cell("Original", true, true), 1), (RustyUi.Cell("Copy", true, true), 1)),
                Comparison("Blockers", "blockers"), Comparison("To review", "review"),
                Comparison("Ready checks", "ready"), Comparison("Excluded", "excluded"),
                RustyUi.Toolbar(ActionButton("Original findings", () => ShowFindings(false)), ActionButton("Copy findings", () => ShowFindings(true)))
            }};
            return Card(new StackPanel { Spacing = 10, Children = {
                RustyUi.Pair(summary, totals, 716, 1.1),
                Hint("This rescan reflects collection time. Skipped items may be absent from the copy. Read Original findings.txt and Portable findings.txt before sharing.")
            }});
        }

        Task Overview()
        {
            overview.Children.Clear();
            if (source is not JsonElement data)
            {
                overview.Children.Add(RustyUi.Empty("\uE8B7", "Drop a document or local project folder here",
                    "Check Office, Markdown or HTML content for broken links, cloud placeholders, media and missing fonts. No macros run and links are never contacted."));
                overview.Children.Add(RustyUi.Pair(
                    new StackPanel { Spacing = 5, Children = { Heading("One file · Ctrl+O"), Hint("Check direct dependencies within the document’s folder tree.") } },
                    new StackPanel { Spacing = 5, Children = { Heading("Project folder · Ctrl+Shift+O"), Hint("Scan subfolders for supported documents and possible replacements. Choose a project rather than an entire drive.") } }, 625));
                return Task.CompletedTask;
            }
            Button CheckLink(string label, string key, int level)
            {
                int count = data.GetProperty(key).GetInt32();
                var button = ActionButton(label, () => ShowFindings(false, level), level == 1 && count > 0);
                button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
                button.Content = Row(new FontIcon { FontSize = 15, Glyph = level switch
                    { 1 => "\uEA39", 2 => "\uE7BA", _ => "\uE73E" } },
                    RustyUi.Cells((RustyUi.Cell(label), 2), (RustyUi.Cell($"{count:N0}", true), 1)),
                    new FontIcon { Glyph = "\uE76C", FontSize = 11 });
                AutomationProperties.SetName(button, $"View {count:N0} {label.ToLowerInvariant()}");
                return button;
            }
            var original = Card(new StackPanel { Spacing = 7, Children = {
                Heading(data.GetProperty("folder").GetBoolean() ? "Original project" : "Original document"),
                Detail(data.GetProperty("input").GetString()!),
                Totals("Entries", data.GetProperty("entries").GetInt32()),
                Totals("Documents", data.GetProperty("documents").GetArrayLength()),
                Totals("Excluded", data.GetProperty("excluded").GetInt32()),
                RustyUi.Toolbar(ActionButton("Rescan original", () => Scan(false, true)),
                    ActionButton("View report", () => { copy = false; GoTo(4); return Task.CompletedTask; }))
            }});
            var checks = Card(new StackPanel { Spacing = 7, Children = {
                Heading("Dependency checks"),
                CheckLink("Blockers", "blockers", 1), CheckLink("To review", "review", 2), CheckLink("Ready checks", "ready", 3),
                Hint("A ready check applies to one dependency, not the entire project. Rehearse on the destination PC.")
            }});
            if (receipt is JsonElement last) overview.Children.Add(CollectionSummary(last));
            overview.Children.Add(RustyUi.Pair(original, checks, 690, 1.14));
            var collectionCounts = new StackPanel { Spacing = 5, Children = {
                Totals("Required local files", data.GetProperty("required").GetInt32()),
                Totals("Available assets", data.GetProperty("assets").GetInt32()),
                Totals("Queued replacements", queued)
            }};
            var prepare = new StackPanel { Spacing = 8, Children = {
                Heading("Portable copy"),
                RustyUi.Toolbar(ActionButton("Review repairs", () => ShowRepairs()),
                    ActionButton("Plan collection", () => { GoTo(3); return Task.CompletedTask; }, true))
            }};
            overview.Children.Add(Card(RustyUi.Pair(prepare, collectionCounts, 660, 1.14)));
            return Task.CompletedTask;
        }

        async Task Change(object request, int page, bool repairing)
        {
            if (Active()) throw new InvalidOperationException("Wait for the current task.");
            queuing = true;
            try
            {
                var result = await CallAsync(request);
                queued = result.GetProperty("queued").GetInt32();
                revision = result.GetProperty("revision").GetUInt64();
                edited = queued != 0;
                accepted.IsChecked = false;
                planVersion++;
            }
            finally { queuing = false; }
            if (hostIndex == 0) await Overview();
            else if (hostIndex == 3) await Plan(0);
            else if (hostIndex is 1 or 2) await LoadFindings(repairing == (hostIndex == 2) ? page : 0, hostIndex == 2);
        }

        void BeforeInspection(StackPanel panel, string next)
        {
            panel.Children.Add(RustyUi.Empty("\uE9D5", inspecting ? "Inspection in progress" : "Inspect a document or project first", next));
            panel.Children.Add(ActionButton("Go to overview", () => { GoTo(0); return Task.CompletedTask; }));
        }

        async Task LoadFindings(int page, bool repairing = false)
        {
            int view = ++searchVersion;
            var target = repairing ? repairStatus : findingStatus;
            var shown = repairing ? replacements : matches;
            var mode = repairing ? repairKinds : severity;
            string level = mode.SelectedItem as string ?? "All";
            bool useCopy = !repairing && copy;
            var filter = repairing ? repairQuery : query;
            shown.Children.Clear();
            if (source == null || inspecting)
            {
                target.Text = "";
                BeforeInspection(shown, repairing ? "Review suggested replacements and queue changes for a new copy."
                    : "Findings include each dependency’s source, location, target and suggested action.");
                return;
            }
            var result = await CallAsync(new { op = "findings", copy = useCopy, page, level, query = filter.Text });
            if (view != searchVersion) return;
            ulong version = result.GetProperty("revision").GetUInt64();
            page = result.GetProperty("page").GetInt32();
            var data = useCopy ? Viewed() : source.Value;
            int count = result.GetProperty("count").GetInt32();
            target.Text = $"{(useCopy ? "Verified copy" : "Original")}  ·  {count:N0} matches  ·  {data.GetProperty("title")}";
            if (useCopy) shown.Children.Add(ActionButton("Return to original findings", () => ShowFindings(false)));
            else if (repairing || queued > 0)
            {
                var controls = RustyUi.Toolbar();
                if (repairing && level != "Matches") controls.Children.Add(ActionButton("Review matches", () => ShowRepairs(1)));
                if (level != "Queued") controls.Children.Add(ActionButton($"View {queued:N0} queued", () => ShowRepairs(2)));
                if (queued > 0)
                    controls.Children.Add(ActionButton("Clear queue", async () =>
                    {
                        if (await ConfirmAsync("Clear all replacements?", "No files will be changed.", "Clear queue"))
                            await Change(new { op = "remove", revision = version }, 0, repairing);
                    }));
                shown.Children.Add(controls);
            }
            var items = result.GetProperty("rows").EnumerateArray().ToArray();
            if (items.Length == 0)
            {
                shown.Children.Add(RustyUi.Empty(repairing ? "\uE90F" : "\uE721",
                    repairing ? "No matching replacements" : "No matching findings", repairing
                        ? "Change the repair filter or review manual steps in Findings."
                        : "Try a shorter search or select All to include every severity."));
                if (repairing) shown.Children.Add(ActionButton("View original findings", () => ShowFindings(false)));
                else if (level != "All" || query.Text.Length > 0)
                    shown.Children.Add(ActionButton("Reset filters", () => ShowFindings(useCopy)));
                return;
            }
            FrameworkElement Pager() => Pages(page, count, 25, result.GetProperty("more").GetBoolean(), index => LoadFindings(index, repairing));
            if (count > 25) shown.Children.Add(Pager());
            foreach (var row in items)
            {
                int index = row.GetProperty("index").GetInt32();
                var finding = row.GetProperty("finding");
                var copyDetails = ActionButton("Copy details", () =>
                {
                    var package = new DataPackage();
                    package.SetText(row.GetProperty("details").GetString()!);
                    Clipboard.SetContent(package);
                    Notify("Finding copied to the clipboard.");
                    return Task.CompletedTask;
                });
                AutomationProperties.SetName(copyDetails, $"Copy {finding.GetProperty("category")} details for {finding.GetProperty("source")}");
                var heading = Row(RustyUi.Badge(finding.GetProperty("severity").ToString()),
                    Section(finding.GetProperty("category").ToString()), copyDetails);
                var evidence = new StackPanel { Spacing = 4, Children = { Detail(finding.GetProperty("source").ToString()) } };
                if (finding.GetProperty("location").GetString() is { Length: > 0 } location)
                {
                    var origin = Hint(location);
                    origin.IsTextSelectionEnabled = true;
                    evidence.Children.Add(origin);
                }
                if (finding.GetProperty("target").GetString() is { Length: > 0 } resource)
                    evidence.Children.Add(Detail($"Target: {resource}"));
                var resolution = new StackPanel { Spacing = 7, Children = { Detail(finding.GetProperty("advice").GetString()!) } };
                var repair = row.GetProperty("repair").GetString()!;
                if (repair.Length != 0)
                {
                    resolution.Children.Add(Hint(repair switch
                    {
                        "Relink a local copy" => "The new package will link to a relative file beside the copied document.",
                        "Embed replacement" => "Choose the same extension. Codec support is not verified.",
                        _ => "The missing relative path will be supplied in the copy. The document is unchanged."
                    }));
                    var choose = ActionButton(repair + "…", async () =>
                    {
                        if (await OpenFileAsync() is string path)
                            await Change(new { op = "queue", revision = version, index, path }, page, repairing);
                    });
                    AutomationProperties.SetName(choose, $"{repair} for {finding.GetProperty("target")}");
                    var buttons = RustyUi.Toolbar(choose);
                    if (row.GetProperty("queued").GetString() is string replacement)
                    {
                        resolution.Children.Add(RustyUi.Inset(Detail($"Queued: {replacement}")));
                        buttons.Children.Add(ActionButton("Remove from queue", () => Change(new { op = "remove", revision = version, index }, page, repairing)));
                    }
                    else if (row.GetProperty("hint").GetString() is string hint)
                    {
                        resolution.Children.Add(RustyUi.Inset(Detail($"Possible match: {hint}")));
                        buttons.Children.Add(ActionButton("Use match", async () =>
                        {
                            if (await ConfirmAsync("Queue this match?", $"{hint}\n\nFor: {finding.GetProperty("target")}\nNames alone don’t guarantee a match. Only a new copy is affected.", "Queue"))
                                await Change(new { op = "queue", revision = version, index }, page, repairing);
                        }));
                    }
                    resolution.Children.Add(buttons);
                }
                shown.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
                    heading, RustyUi.Pair(evidence, resolution, 740, .9)
                }}));
            }
            if (repairing && level == "Matches" && items.Length != 0)
            {
                int[] indices = items.Select(row => row.GetProperty("index").GetInt32()).ToArray();
                shown.Children.Add(ActionButton($"Queue {indices.Length} matches on this page…", async () =>
                {
                    if (!await ConfirmAsync("Queue the reviewed matches?", $"Use the {indices.Length} suggested paths above in a new copy? Matching names do not guarantee the right content. Existing choices stay unchanged.", "Queue this page")) return;
                    if (view != searchVersion) throw new InvalidOperationException("The list changed. Review the matches again.");
                    await Change(new { op = "queue_matches", revision = version, indices, reviewed = true }, page, true);
                }, true));
            }
            if (count > 25) shown.Children.Add(Pager());
        }

        async Task Plan(int page)
        {
            int view = ++planVersion;
            planSummary.Children.Clear();
            chooseDestination.Content = null;
            approval.Visibility = Visibility.Collapsed;
            scope.Visibility = collectionTools.Visibility = ShowIf(source != null && !inspecting);
            output.Children.Clear();
            if (source == null || inspecting)
            {
                BeforeInspection(output, "Review the paths and queued replacements before creating a separate portable folder.");
                return;
            }
            include.Visibility = ShowIf(source.Value.GetProperty("folder").GetBoolean());
            bool all = include.IsChecked == true;
            var status = Hint("Checking file paths and replacements…");
            planSummary.Children.Add(status);
            JsonElement data;
            try { data = await CallAsync(new { op = "plan", page, all, query = fileQuery.Text }); }
            catch
            {
                status.Text = "The collection could not be prepared. Check the queue and try again.";
                throw;
            }
            if (view != planVersion) return;
            page = data.GetProperty("page").GetInt32();
            int count = data.GetProperty("count").GetInt32();
            int matching = data.GetProperty("matches").GetInt32();
            int repairs = data.GetProperty("repairs").GetInt32();
            string volume = Bytes(data.GetProperty("bytes"));
            string totals = $"{count:N0} files  ·  {volume} input  ·  {repairs:N0} replacements";
            ulong version = data.GetProperty("revision").GetUInt64();
            planSummary.Children.Clear();
            planSummary.Children.Add(Section($"{count:N0} files  ·  {volume} input"));
            planSummary.Children.Add(Totals("Queued replacements", repairs));
            planSummary.Children.Add(Totals("Blockers without replacements", data.GetProperty("pending").GetInt32()));
            planSummary.Children.Add(Totals("Excluded entries", data.GetProperty("excluded").GetInt32()));
            planSummary.Children.Add(Hint("Font files and online content are not downloaded. Review both reports and test offline before sharing."));
            chooseDestination.Content = ActionButton("Choose destination…", async () =>
            {
                if (Active() || accepted.IsChecked != true || all != (include.IsChecked == true) || revision != version || view != planVersion)
                    throw new InvalidOperationException("Review and acknowledge the current plan first.");
                if (await OpenFolderAsync() is not string destination) return;
                if (!await ConfirmAsync("Create and verify a portable copy?",
                    $"{totals}\n\nNew folder in:\n{destination}\n\nReports and documents may contain private paths, macros or unresolved links. Unavailable files are omitted. Originals stay intact.", "Create and verify")) return;
                if (Active() || view != planVersion || accepted.IsChecked != true)
                    throw new InvalidOperationException("Review the plan again before collecting.");
                accepted.IsChecked = false;
                JsonElement result;
                try { result = await Inspect(new { op = "collect", all, destination, revision = version, reviewed = true }, "Collecting and verifying"); }
                catch
                {
                    if (hostIndex == 3) await Plan(page);
                    throw;
                }
                revision = result.GetProperty("revision").GetUInt64();
                receipt = result.GetProperty("receipt");
                edited = false;
                GoTo(0);
            }, true);
            chooseDestination.IsEnabled = accepted.IsChecked == true;
            approval.Visibility = Visibility.Visible;
            output.Children.Add(Hint($"{matching:N0} of {count:N0} files  ·  Search does not change the collection."));
            if (matching == 0)
            {
                output.Children.Add(RustyUi.Empty("\uE721", "No matching files",
                    "Try another source or destination path. Only the list is filtered, not the collection."));
                if (fileQuery.Text.Length > 0)
                    output.Children.Add(ActionButton("Clear filter", () => { fileQuery.Text = ""; return Plan(0); }));
                return;
            }
            FrameworkElement Pager() => Pages(page, matching, 32, data.GetProperty("more").GetBoolean(), Plan);
            if (matching > 32) output.Children.Add(Pager());
            var files = new StackPanel { Spacing = 4, Children = {
                TableHeader(CollectionLine(Caption("Destination and source"), "Input size", "Relinks", "Embedded", true))
            }};
            foreach (var entry in data.GetProperty("files").EnumerateArray())
            {
                var path = Hint($"From: {entry.GetProperty("source")}");
                path.IsTextSelectionEnabled = true;
                var paths = new StackPanel { Spacing = 3, Children = { Detail(entry.GetProperty("target").GetString()!), path } };
                files.Children.Add(CollectionLine(paths, Bytes(entry.GetProperty("bytes")),
                    $"{entry.GetProperty("links").GetInt32():N0}", $"{entry.GetProperty("embedded").GetInt32():N0}"));
            }
            output.Children.Add(Card(files));
            if (matching > 32) output.Children.Add(Pager());
        }

        async Task Export(bool json)
        {
            if (Active()) return;
            var data = Viewed();
            ulong version = revision;
            bool useCopy = copy;
            string title = name.Text.Trim();
            if (await OpenFolderAsync() is not string folder) return;
            if (!await ConfirmAsync("Save unencrypted findings?", $"{data.GetProperty("input")}\n\nReports can expose names and links. The new file {folder}\\{title}.{(json ? "json" : "txt")} describes the inspection, not pending changes.", "Save report")) return;
            exporting = true;
            try
            {
                var result = await CallAsync(new { op = "export", revision = version, copy = useCopy, folder, name = title, json });
                string path = result.GetProperty("path").GetString()!;
                saved.Children.Clear();
                saved.Children.Add(Detail($"Last saved report: {path}"));
                saved.Children.Add(ActionButton("Show file in Explorer", async () =>
                {
                    var checkedReport = await CallAsync(new { op = "reveal_export" });
                    if (path != checkedReport.GetProperty("path").GetString()) throw new InvalidOperationException("Select the latest report.");
                    var directory = await StorageFolder.GetFolderFromPathAsync(Path.GetDirectoryName(path)!);
                    var options = new FolderLauncherOptions();
                    options.ItemsToSelect.Add(await directory.GetFileAsync(Path.GetFileName(path)));
                    if (!await Launcher.LaunchFolderAsync(directory, options))
                        throw new InvalidOperationException("File Explorer did not open the report folder.");
                }));
                GoTo(4);
                Notify($"Saved {path}", InfoBarSeverity.Success);
            }
            finally { exporting = false; }
        }

        Task Documents(int page)
        {
            reportSummary.Children.Clear();
            docs.Children.Clear();
            saveReport.Visibility = reportTools.Visibility = ShowIf(source != null);
            if (source == null)
            {
                BeforeInspection(docs, "Explore document totals and save findings as a text or JSON report.");
                return Task.CompletedTask;
            }
            var data = Viewed();
            reportSummary.Children.Add(Section($"{(copy ? "Verified copy" : "Original")}  ·  {data.GetProperty("title")}"));
            var address = Hint(data.GetProperty("input").GetString()!);
            address.IsTextSelectionEnabled = true;
            reportSummary.Children.Add(address);
            var all = data.GetProperty("documents").EnumerateArray().ToArray();
            int Total(string field) => all.Sum(item => item.GetProperty(field).GetInt32());
            reportSummary.Children.Add(Totals("External references", Total("links")));
            reportSummary.Children.Add(Totals("Font references", Total("fonts")));
            reportSummary.Children.Add(Totals("Embedded media", Total("media")));
            if (receipt.HasValue)
                reportSummary.Children.Add(ActionButton(copy ? "View original report" : "View copy report", () => { copy = !copy; return Documents(0); }));
            var entries = all.Where(d => d.GetProperty("source").GetString()!.Contains(docQuery.Text.Trim(), StringComparison.OrdinalIgnoreCase)).ToArray();
            if (entries.Length == 0)
            {
                docs.Children.Add(RustyUi.Empty("\uE8A5", all.Length == 0 ? "No documents listed" : "No matching documents",
                    all.Length == 0 ? "View the findings for the full inspection." : "Try part of a document path or clear the search."));
                docs.Children.Add(all.Length == 0
                    ? ActionButton("View findings", () => ShowFindings(copy))
                    : ActionButton("Clear search", () => { docQuery.Text = ""; return Documents(0); }));
                return Task.CompletedTask;
            }
            page = Math.Clamp(page, 0, (entries.Length - 1) / 32);
            FrameworkElement Pager() => Pages(page, entries.Length, 32, (page + 1) * 32 < entries.Length, Documents);
            docs.Children.Add(Caption($"{entries.Length:N0} of {all.Length:N0} documents"));
            if (entries.Length > 32) docs.Children.Add(Pager());
            var table = new StackPanel { Spacing = 4, Children = {
                TableHeader(DocumentLine(Caption("Document"), "Links", "Fonts", "Media", Caption("Details"), true))
            }};
            foreach (var item in entries.Skip(page * 32).Take(32))
            {
                string file = item.GetProperty("source").GetString()!;
                bool inspected = item.GetProperty("inspected").GetBoolean();
                var document = new StackPanel { Spacing = 3, Children = { Detail(file),
                    inspected ? Caption("Inspected") : RustyUi.Badge("Manual check")
                }};
                var view = ActionButton("Findings", () => ShowFindings(copy, 0, file));
                AutomationProperties.SetName(view, $"Show findings for {file}");
                table.Children.Add(DocumentLine(document, $"{item.GetProperty("links").GetInt32():N0}",
                    $"{item.GetProperty("fonts").GetInt32():N0}", $"{item.GetProperty("media").GetInt32():N0}", view));
            }
            docs.Children.Add(Card(table));
            if (entries.Length > 32) docs.Children.Add(Pager());
            return Task.CompletedTask;
        }

        void SearchOnEnter(TextBox field, Func<Task> search)
        {
            field.KeyDown += async (_, e) =>
            {
                if (e.Key != VirtualKey.Enter) return;
                e.Handled = true;
                await GuardAsync(search);
            };
        }
        SearchOnEnter(query, () => LoadFindings(0));
        SearchOnEnter(repairQuery, () => LoadFindings(0, true));
        SearchOnEnter(fileQuery, () => Plan(0));
        SearchOnEnter(docQuery, () => Documents(0));
        severity.SelectionChanged += async (_, _) =>
        {
            if (hostIndex == 1) await GuardAsync(() => LoadFindings(0));
        };
        repairKinds.SelectionChanged += async (_, _) =>
        {
            if (hostIndex == 2) await GuardAsync(() => LoadFindings(0, true));
        };
        findings.Children.Add(Row(severity, query, ActionButton("Search", () => LoadFindings(0))));
        findings.Children.Add(findingStatus);
        repairs.Children.Add(Row(repairKinds, repairQuery, ActionButton("Search", () => LoadFindings(0, true))));
        repairs.Children.Add(repairStatus);
        repairs.Children.Add(Hint("Check each document and target. Names are only hints. Queued files affect the portable copy, not the original."));
        include.Click += async (_, _) => { accepted.IsChecked = false; await GuardAsync(() => Plan(0)); };
        accepted.Checked += (_, _) => chooseDestination.IsEnabled = true;
        accepted.Unchecked += (_, _) => chooseDestination.IsEnabled = false;
        collectionTools.Children.Add(Row(new FontIcon { Glyph = "\uE721" }, fileQuery, ActionButton("Filter", () => Plan(0))));
        collection.Children.Add(scope);
        collection.Children.Add(output);
        reportTools.Children.Add(Row(new FontIcon { Glyph = "\uE721" }, docQuery, ActionButton("Search", () => Documents(0))));
        report.Children.Add(saveReport);
        report.Children.Add(docs);
        var home = InspectionPage(overview);
        home.AllowDrop = true;
        home.DragOver += (_, e) =>
        {
            e.AcceptedOperation = !Active() && e.DataView.Contains(StandardDataFormats.StorageItems)
                ? DataPackageOperation.Copy : DataPackageOperation.None;
        };
        home.Drop += async (_, e) =>
        {
            if (Active() || !e.DataView.Contains(StandardDataFormats.StorageItems)) return;
            e.Handled = true;
            var deferral = e.GetDeferral();
            string? path = null;
            try
            {
                await GuardAsync(async () =>
                {
                    var items = await e.DataView.GetStorageItemsAsync();
                    if (items.Count != 1) throw new InvalidOperationException("Drop one project folder or document at a time.");
                    path = items[0].Path;
                });
            }
            finally { deferral.Complete(); }
            if (path != null) await GuardAsync(async () => await ReviewInputsAsync([path]));
        };
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control, async () => await GuardAsync(() => Scan(false)));
        AddAccelerator(VirtualKey.O, VirtualKeyModifiers.Control | VirtualKeyModifiers.Shift, async () => await GuardAsync(() => Scan(true)));
        AddAccelerator(VirtualKey.F5, VirtualKeyModifiers.None, async () => await GuardAsync(() => Scan(false, true)));
        AddAccelerator(VirtualKey.E, VirtualKeyModifiers.Control, async () => await GuardAsync(() => Export(false)));
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (inspecting) await GuardAsync(async () => await CallAsync(new { op = "cancel" }));
        });
        AddAccelerator(VirtualKey.F, VirtualKeyModifiers.Control, () =>
        {
            if (hostIndex == 0) GoTo(1);
            var field = hostIndex switch { 2 => repairQuery, 3 => fileQuery, 4 => docQuery, _ => query };
            field.Focus(FocusState.Keyboard);
            field.SelectAll();
        });
        for (int i = 0; i < 5; i++)
        {
            int index = i;
            AddAccelerator(VirtualKey.Number1 + i, VirtualKeyModifiers.Menu, () => GoTo(index));
        }
        AddPage("Overview", "\uE80F", home, Overview,
            RustyUi.Toolbar(ActionButton("Open file", () => Scan(false), true), ActionButton("Project folder", () => Scan(true))));
        AddPage("Findings", "\uE9D5", InspectionPage(matches, findings), () => LoadFindings(0));
        AddPage("Repairs", "\uE90F", InspectionPage(replacements, repairs), () => { copy = false; return LoadFindings(0, true); },
            ActionButton("Plan collection", () => { GoTo(3); return Task.CompletedTask; }, true));
        AddPage("Collect", "\uE8B7", InspectionPage(collection, collectionTools, approval), () => { copy = false; return Plan(0); });
        AddPage("Report", "\uE9F9", InspectionPage(report, reportTools), () => Documents(0));
    }
}
