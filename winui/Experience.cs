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
    private readonly List<(Grid Bar, TextBlock Status)> inspectionBars = [];
    private bool inspecting;

    private static StackPanel Actions(params UIElement[] children)
    {
        var panel = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        foreach (var child in children) panel.Children.Add(child);
        return panel;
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

    private Grid InspectionPage(FrameworkElement body)
    {
        var message = Caption("");
        message.VerticalAlignment = VerticalAlignment.Center;
        var cancel = ActionButton("Cancel", async () => await CallAsync(new { op = "cancel" }));
        var bar = Row(new ProgressRing { Width = 25, Height = 25, IsActive = true }, message, cancel);
        bar.Visibility = Visibility.Collapsed;
        inspectionBars.Add((bar, message));
        var page = new Grid { RowSpacing = 8 };
        page.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        page.RowDefinitions.Add(new RowDefinition());
        var scroll = new ScrollViewer { Content = body, Padding = new(0, 0, 10, 0) };
        Grid.SetRow(scroll, 1);
        page.Children.Add(bar);
        page.Children.Add(scroll);
        return page;
    }

    private async Task<JsonElement> Inspect(object request, string title)
    {
        if (inspecting) throw new InvalidOperationException("Wait for the active task or cancel it first.");
        inspecting = true;
        try
        {
            await CallAsync(request);
            foreach (var (bar, text) in inspectionBars)
            {
                text.Text = title;
                bar.Visibility = Visibility.Visible;
            }
            while (true)
            {
                await Task.Delay(165);
                var status = await CallAsync(new { op = "poll" });
                if (!status.GetProperty("busy").GetBoolean()) return status;
                string count = $"{status.GetProperty("done")}";
                if (status.GetProperty("total").GetInt32() > 0) count += $" / {status.GetProperty("total")}";
                foreach (var (_, text) in inspectionBars)
                    text.Text = $"{title}  ·  {count}  ·  {Bytes(status.GetProperty("bytes"))} processed  ·  {status.GetProperty("path")}";
            }
        }
        finally
        {
            inspecting = false;
            foreach (var (bar, _) in inspectionBars) bar.Visibility = Visibility.Collapsed;
        }
    }

    private StackPanel Pages(int page, bool more, Func<int, Task> load)
    {
        var buttons = Actions();
        if (page > 0) buttons.Children.Add(ActionButton("Previous", () => load(page - 1)));
        if (more) buttons.Children.Add(ActionButton("Next", () => load(page + 1)));
        return buttons;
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
        var output = new StackPanel { Spacing = 8 };
        var report = new StackPanel { Spacing = 10 };
        var docs = new StackPanel { Spacing = 8 };
        var saved = new StackPanel { Spacing = 6 };
        var name = new TextBox { Header = "New report name without extension", Text = "Preflight report", MaxLength = 100 };
        var query = new TextBox { PlaceholderText = "Document, link, part or advice", MaxLength = 512 };
        var severity = new ComboBox { ItemsSource = new[] { "All", "Blocker", "Review", "Ready" }, SelectedIndex = 0, Width = 142 };
        var repairKinds = new ComboBox { ItemsSource = new[] { "Repairable", "Matches", "Queued" }, SelectedIndex = 0, Width = 142 };
        var repairQuery = new TextBox { PlaceholderText = "Filter replacements", MaxLength = 512 };
        var fileQuery = new TextBox { PlaceholderText = "Filter source and destination paths", MaxLength = 512 };
        var docQuery = new TextBox { PlaceholderText = "Search document paths", MaxLength = 512 };
        var include = new CheckBox { Content = "Include unlinked supported media and documents" };
        var accepted = new CheckBox { Content = "I reviewed the files and replacements and will test the copy." };
        var findingStatus = Detail("");
        var repairStatus = Detail("");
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
            string Comparison(string field) => $"{original.GetProperty(field)} → {after.GetProperty(field)}";
            var body = new StackPanel { Spacing = 8, Children = {
                Heading("Last verified collection"),
                Detail(last.GetProperty("folder").GetString()!),
                Label($"{last.GetProperty("files")} files  ·  {last.GetProperty("repairs")} replacements"),
                Detail($"Original → copy: {Comparison("blockers")} blockers, {Comparison("review")} to review, {Comparison("ready")} ready checks, {Comparison("excluded")} excluded."),
                Detail("This is the rescan at collection time. Skipped items can disappear from the copy. Read Original findings.txt and Portable findings.txt before sharing."),
                Actions(ActionButton("Original findings", () => ShowFindings(false)), ActionButton("Copy findings", () => ShowFindings(true)), ActionButton("Show folder", ShowFolder)),
                ActionButton("Inspect copied Project as a new source…", async () =>
                {
                    if (await ConfirmAsync("Work on the copy?", "Replace the current inspection with a fresh scan of the copied Project folder? Neither project will be changed.", "Inspect copy"))
                        await InspectInputs([after.GetProperty("input").GetString()!]);
                })
            }};
            return Card(body);
        }

        Task Overview()
        {
            overview.Children.Clear();
            overview.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
                Heading("Prepare for offline use"),
                Detail("Drop one Office, Markdown or HTML file or local project folder here. Check links, cloud placeholders, media and installed fonts. No macros run and links are never contacted.")
            }}));
            if (source is not JsonElement data)
            {
                overview.Children.Add(Heading("No inspection yet"));
                overview.Children.Add(Detail("Open a file to check its direct dependencies. For suggestions and subfolders, choose a project folder rather than a drive."));
                return Task.CompletedTask;
            }
            overview.Children.Add(Detail(data.GetProperty("input").GetString()!));
            overview.Children.Add(Label($"{data.GetProperty("entries")} entries  ·  {data.GetProperty("documents").GetArrayLength()} documents  ·  {data.GetProperty("excluded")} excluded"));
            overview.Children.Add(Actions(
                ActionButton($"{data.GetProperty("blockers")} blockers", () => ShowFindings(false, 1), true),
                ActionButton($"{data.GetProperty("review")} to review", () => ShowFindings(false, 2)),
                ActionButton($"{data.GetProperty("ready")} ready checks", () => ShowFindings(false, 3))));
            overview.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
                Heading("Portable copy"),
                Detail($"{data.GetProperty("required")} required local files  ·  {data.GetProperty("assets")} available assets  ·  {queued} replacements queued"),
                Actions(ActionButton("Review repairs", () => ShowRepairs()), ActionButton("Plan collection", () => { GoTo(3); return Task.CompletedTask; }))
            }}));
            overview.Children.Add(ActionButton("Rescan original", () => Scan(false, true)));
            if (receipt is JsonElement last) overview.Children.Add(CollectionSummary(last));
            overview.Children.Add(Detail("A ready check is evidence for one dependency, not a playback guarantee. Rehearse on the destination PC."));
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
                target.Text = "Finish an inspection to see its findings.";
                return;
            }
            var result = await CallAsync(new { op = "findings", copy = useCopy, page, level, query = filter.Text });
            if (view != searchVersion) return;
            ulong version = result.GetProperty("revision").GetUInt64();
            page = result.GetProperty("page").GetInt32();
            var data = useCopy ? Viewed() : source.Value;
            target.Text = $"{(useCopy ? "Verified copy" : "Original")}  ·  {data.GetProperty("title")}  ·  {result.GetProperty("count")} matches  ·  Page {page + 1}";
            if (useCopy) shown.Children.Add(ActionButton("Return to original findings", () => ShowFindings(false)));
            else if (queued != 0)
                shown.Children.Add(Actions(ActionButton($"View {queued} queued", () => ShowRepairs(2)),
                    ActionButton("Clear queue", async () =>
                    {
                        if (await ConfirmAsync("Clear all replacements?", "No files will be changed.", "Clear queue"))
                            await Change(new { op = "remove", revision = version }, 0, repairing);
                    })));
            var items = result.GetProperty("rows").EnumerateArray().ToArray();
            if (items.Length == 0) shown.Children.Add(Caption(repairing ? "No matching replacements. Review manual steps in Findings." : "No findings match this filter."));
            foreach (var row in items)
            {
                int index = row.GetProperty("index").GetInt32();
                var finding = row.GetProperty("finding");
                var content = new StackPanel { Spacing = 6 };
                content.Children.Add(Label($"{finding.GetProperty("severity")}  ·  {finding.GetProperty("category")}"));
                content.Children.Add(Detail($"{finding.GetProperty("source")}  ·  {finding.GetProperty("location")}\n{finding.GetProperty("target")}"));
                content.Children.Add(Detail(finding.GetProperty("advice").GetString()!));
                content.Children.Add(ActionButton("Copy details", () =>
                {
                    var package = new DataPackage();
                    package.SetText(row.GetProperty("details").GetString()!);
                    Clipboard.SetContent(package);
                    Notify("Finding copied to the clipboard.");
                    return Task.CompletedTask;
                }));
                var repair = row.GetProperty("repair").GetString()!;
                if (repair.Length != 0)
                {
                    content.Children.Add(Caption(repair switch
                    {
                        "Relink a local copy" => "The new package will link to a relative file beside the copied document.",
                        "Embed replacement" => "Choose the same extension. Codec support is not verified.",
                        _ => "The missing relative path will be supplied in the copy. The document is unchanged."
                    }));
                    var buttons = Actions(ActionButton(repair + "…", async () =>
                    {
                        if (await OpenFileAsync() is string path)
                            await Change(new { op = "queue", revision = version, index, path }, page, repairing);
                    }));
                    if (row.GetProperty("queued").GetString() is string replacement)
                    {
                        content.Children.Add(Detail($"Queued: {replacement}"));
                        buttons.Children.Add(ActionButton("Remove", () => Change(new { op = "remove", revision = version, index }, page, repairing)));
                    }
                    else if (row.GetProperty("hint").GetString() is string hint)
                    {
                        content.Children.Add(Detail($"Possible match: {hint}"));
                        buttons.Children.Add(ActionButton("Use match", async () =>
                        {
                            if (await ConfirmAsync("Queue this match?", $"{hint}\n\nFor: {finding.GetProperty("target")}\nNames alone don’t guarantee a match. Only a new copy is affected.", "Queue"))
                                await Change(new { op = "queue", revision = version, index }, page, repairing);
                        }));
                    }
                    content.Children.Add(buttons);
                }
                shown.Children.Add(Card(content));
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
            shown.Children.Add(Pages(page, result.GetProperty("more").GetBoolean(), index => LoadFindings(index, repairing)));
        }

        async Task Plan(int page)
        {
            int view = ++planVersion;
            output.Children.Clear();
            if (source == null || inspecting) { output.Children.Add(Detail("Inspect a project before planning a collection.")); return; }
            include.Visibility = ShowIf(source.Value.GetProperty("folder").GetBoolean());
            bool all = include.IsChecked == true;
            var data = await CallAsync(new { op = "plan", page, all, query = fileQuery.Text });
            if (view != planVersion) return;
            page = data.GetProperty("page").GetInt32();
            string totals = $"{data.GetProperty("count")} files  ·  {Bytes(data.GetProperty("bytes"))} input  ·  {data.GetProperty("repairs")} replacements";
            ulong version = data.GetProperty("revision").GetUInt64();
            output.Children.Add(Heading(totals));
            output.Children.Add(Detail($"{data.GetProperty("pending")} blockers without queued replacements  ·  {data.GetProperty("excluded")} excluded entries. Font files and online content are not downloaded."));
            output.Children.Add(accepted);
            output.Children.Add(ActionButton("Choose destination…", async () =>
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
            }, true));
            output.Children.Add(Caption($"Showing {data.GetProperty("matches")} matching files  ·  Page {page + 1}. Search does not change the collection."));
            foreach (var entry in data.GetProperty("files").EnumerateArray())
            {
                var panel = new StackPanel { Spacing = 5 };
                panel.Children.Add(Detail(entry.GetProperty("target").GetString()!));
                panel.Children.Add(Caption($"{Bytes(entry.GetProperty("bytes"))}  ·  {entry.GetProperty("links")} relinks  ·  {entry.GetProperty("embedded")} embedded replacements"));
                panel.Children.Add(Detail($"From: {entry.GetProperty("source")}"));
                output.Children.Add(Card(panel));
            }
            output.Children.Add(Pages(page, data.GetProperty("more").GetBoolean(), Plan));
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
            docs.Children.Clear();
            if (source == null) { docs.Children.Add(Detail("Inspect a project to view document totals.")); return Task.CompletedTask; }
            var data = Viewed();
            docs.Children.Add(Heading($"{(copy ? "Verified copy" : "Original")}  ·  {data.GetProperty("title")}"));
            if (receipt.HasValue) docs.Children.Add(ActionButton(copy ? "View original report" : "View copy report", () => { copy = !copy; return Documents(0); }));
            var all = data.GetProperty("documents").EnumerateArray().ToArray();
            int Total(string field) => all.Sum(item => item.GetProperty(field).GetInt32());
            docs.Children.Add(Detail($"{Total("links")} external references  ·  {Total("fonts")} font references  ·  {Total("media")} embedded media"));
            var entries = all.Where(d => d.GetProperty("source").GetString()!.Contains(docQuery.Text.Trim(), StringComparison.OrdinalIgnoreCase)).ToArray();
            docs.Children.Add(Caption($"{entries.Length} of {all.Length} documents  ·  Exports include every finding, not just matching documents."));
            foreach (var item in entries.Skip(page * 32).Take(32))
            {
                string file = item.GetProperty("source").GetString()!;
                bool inspected = item.GetProperty("inspected").GetBoolean();
                docs.Children.Add(Card(new StackPanel { Spacing = 6, Children = {
                    Detail(file),
                    Caption($"{(inspected ? "Inspected" : "Manual check")}  ·  {item.GetProperty("links")} links  ·  {item.GetProperty("fonts")} fonts  ·  {item.GetProperty("media")} embedded media"),
                    ActionButton("Show findings", () => ShowFindings(copy, 0, file))
                }}));
            }
            docs.Children.Add(Pages(page, (page + 1) * 32 < entries.Length, Documents));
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
        findings.Children.Add(matches);
        repairs.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
            Heading("Repair queue"),
            Detail("Check each document and target. File names are only hints. Selecting a file changes the plan, never the original."),
            Actions(ActionButton("Review matches", () => ShowRepairs(1)), ActionButton("Queued files", () => ShowRepairs(2)))
        }}));
        repairs.Children.Add(Row(repairKinds, repairQuery, ActionButton("Search", () => LoadFindings(0, true))));
        repairs.Children.Add(repairStatus);
        repairs.Children.Add(replacements);
        include.Click += async (_, _) => { accepted.IsChecked = false; await GuardAsync(() => Plan(0)); };
        collection.Children.Add(Card(new StackPanel { Spacing = 6, Children = {
            Heading("Review a separate travel folder"),
            Detail("The new Project folder will include resident documents, available dependencies and queued replacements. Review the before and after reports and test offline before sharing."),
            include, ActionButton("Inspect queued repairs", () => ShowRepairs(2)),
            Row(new FontIcon { Glyph = "\uE721" }, fileQuery, ActionButton("Filter", () => Plan(0)))
        }}));
        collection.Children.Add(output);
        report.Children.Add(Card(new StackPanel { Spacing = 8, Children = {
            name, Actions(ActionButton("Save text", () => Export(false), true), ActionButton("Save JSON", () => Export(true))), saved
        }}));
        report.Children.Add(Row(new FontIcon { Glyph = "\uE721" }, docQuery, ActionButton("Search", () => Documents(0))));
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
            Actions(ActionButton("Open file", () => Scan(false), true), ActionButton("Project folder", () => Scan(true))));
        AddPage("Findings", "\uE9D5", InspectionPage(findings), () => LoadFindings(0));
        AddPage("Repairs", "\uE90F", InspectionPage(repairs), () => { copy = false; return LoadFindings(0, true); },
            ActionButton("Plan collection", () => { GoTo(3); return Task.CompletedTask; }, true));
        AddPage("Collect", "\uE8B7", InspectionPage(collection), () => { copy = false; return Plan(0); });
        AddPage("Report", "\uE9F9", InspectionPage(report), () => Documents(0));
    }
}
