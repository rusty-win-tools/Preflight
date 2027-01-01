<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Preflight: Check presentations and folders before going offline"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Preflight</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Preflight/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Preflight/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Preflight/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Preflight/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#inspect-a-presentation-or-project">How to use it</a> &middot; <a href="#shortcuts">Shortcuts</a> &middot; <a href="#privacy-and-limitations">Privacy</a> &middot; <a href="#build">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Preflight/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Preflight checks Windows presentations and project folders before you go offline. Inspect broken links, cloud-only items and font references, then gather a portable copy with selected repairs. The originals are never edited.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Preflight/releases/latest/download/Preflight-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Preflight/releases/latest/download/Preflight-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Preflight/releases/latest/download/Preflight-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Preflight/releases/latest/download/Preflight-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Preflight** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Preflight.exe`. Keep `rusty-preflight-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Preflight.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Preflight-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Preflight/releases/latest/download/SHA256SUMS.txt) from the same release.

## Inspect a presentation or project

Drop a document or a local folder onto **Overview**, or choose **Open file** or **Project folder**. A single-file inspection checks direct links within the file's directory tree. A folder inspection also walks subfolders, checks supported documents and looks for possible replacement files. Choose a project folder rather than an entire drive.

**Blockers** include missing files, unsafe or unavailable dependencies, missing Office package parts and incomplete scans. **Review** includes network hyperlinks, potentially missing fonts and manual checks. **Ready** is evidence for a specific check, not a promise that the whole presentation will work. Open a finding for the document path, Office part and relationship ID or project line, target and suggested action. Search any of these fields. **Report** shows individual document totals.

## Resolve offline barriers

- **Cloud or reparse point:** Preflight checks Windows attributes and reparse tags before opening files. Placeholders, unpinned entries, junctions and other reparse points are skipped, including their subtrees. Make a fully resident copy in a normal local folder and rescan. Preflight does not request hydration.
- **Linked file:** choose a matching local replacement. A supported external Office relationship can be redirected to a relative file in the portable copy. Missing internal audio, video and image parts with known content types can be supplied with the same extension. A missing relative HTML or Markdown asset can be supplied at its expected path.
- **Suggested match:** a unique matching filename is only a hint. Review its path and content before queuing it. Check every related finding; a slide can have multiple relationships to the same video.
- **Font:** inspect the referenced family on the presentation PC. Substitute the font in the authoring app, embed it if permitted or bring a PDF. Preflight compares family names with Windows and checks Office font relationships; it never copies font files.
- **Network or protected content:** online links are not contacted. Obtain an authorized offline file or plan for connectivity. Signed and macro-bearing packages are not rewritten. Use the authoring application for repairs that need manual review.

## Collect and verify

Under **Collect**, review included files and optionally include unlinked supported media and documents from a folder scan. Choose an existing destination outside the source project and confirm. Preflight creates a unique folder containing `Project`, `Original findings.txt` and `Portable findings.txt`. Replacements apply only to the new copy. Normal copies and supplied embedded media are verified with SHA-256. Modified Office packages are reopened and checked for the edited relationships and retained parts. The Project folder is scanned again.

Use **View copy findings** to inspect the rescan. Always compare the two reports: missing, online-only or excluded source items may not be present in the result. Check for remaining links, sign-in requirements, macro content and private material before sharing. Rehearse from the copied folder with networking off on the actual destination PC.

## Export findings

Use **Report → Text report** for a handoff checklist or **JSON** for structured findings. Choose a new filename; existing files are not replaced. The reports describe the inspection, not unsaved repair selections. An individual finding can also be copied to the clipboard.

## Privacy and limitations

Checks run locally without Office automation, web requests, macro execution or media playback. The app reads selected local files and enumerates installed font families during inspection. It doesn't retain scan history. Appearance and session data live under `%LOCALAPPDATA%\Rusty\Preflight.WinUI`. Reports and collections are unencrypted and can expose filenames, document paths and link information. Copied documents may still contain active content, embedded private information or credentials in their original links.

Preflight inspects UTF-8 parts in modern PowerPoint, Word and Excel XML packages, including relationship files, slide and theme font references and selected style metadata. It also checks standard Markdown links/images and common static HTML `src`, `href` and `poster` attributes. Dynamic resources, CSS references, scripts, browser base URLs, nested embedded documents, codecs, font weights, licensing, substitutions, older binary Office files and encrypted content need manual testing. Font references can include themes or unused styles. A present part is not proof of valid media. Network drives and out-of-project targets are not probed. Hidden, system, temporary and unsupported entries are excluded.

Safety limits include 30,000 project entries, 64 folder levels, 512 documents, 25,000 findings, 2 MiB per HTML or Markdown source and 64 GiB per collection. Office inspection accepts ordinary stored or deflated ZIP packages up to 1 GiB, 16,384 members and 8 MiB of directory metadata. ZIP64, split archives, duplicate part names and DTDs are unsupported. XML is capped at 6 MiB per part, 48 MiB per document and a combined 256 MiB project inspection budget. Oversized or incomplete inspections require manual review.

## Shortcuts

**Ctrl+O** open file · **Ctrl+Shift+O** open folder · **F5** rescan · **Ctrl+F** focus the visible search · **Ctrl+E** export text report · **Alt+1–5** navigate · **Esc** dismiss a dialog or cancel active work · **Ctrl+B** toggle sidebar.

## Troubleshooting

- If inspection is incomplete, close applications holding the file, check local permissions and save a fresh supported copy. Split oversized projects into smaller folders.
- If collection stops, verify available disk space, rescan changed sources and check for conflicting replacements. Choose a separate local destination. Revisit any remaining findings before presenting.
- If a link still fails in Office, use its relationship ID and source part to locate the item. Reinsert it through the authoring application. Verify actual playback on the target PC.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

From Hub or a shortcut, `Preflight.exe --handoff "C:\Example\Slides.pptx"` uses the same import flow as a drop. Inspect one document or project folder. No files are collected or repaired on opening.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Preflight.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyPreflight.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Preflight.exe` in the build output. Keep `rusty-preflight-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust MSVC, Visual Studio C++ build tools and the Windows SDK. From this directory run `cargo test --locked` and `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64`. Install the corresponding Rust target and MSVC libraries for cross-builds. Native artifacts are written to `dist`.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
