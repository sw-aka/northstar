import AppKit
import SwiftUI
import NorthstarCore

/// The quiet reminder above the account in the sidebar.
struct UpdateReminder: View {
    @ObservedObject var updates: UpdateModel
    var body: some View {
        if let release = updates.offered {
            Button { updates.open() } label: {
                HStack(spacing: 10) {
                    Image(systemName: "arrow.down.circle.fill").font(.system(size: 18)).foregroundStyle(StudioTheme.accent)
                        .frame(width: 20)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(title).font(.callout).lineLimit(1)
                        if case .downloading(let fraction) = updates.phase {
                            ProgressView(value: fraction).controlSize(.small)
                        } else {
                            Text("Northstar \(release.version.description)").font(.caption2).foregroundStyle(StudioTheme.secondary).lineLimit(1)
                        }
                    }
                    Spacer(minLength: 0)
                }.padding(.horizontal, 10).padding(.vertical, 9)
                    // Tinted, so it does not look like a second selected page.
                    .background(StudioTheme.accent.opacity(0.16), in: RoundedRectangle(cornerRadius: 12))
                    .contentShape(RoundedRectangle(cornerRadius: 12))
            }.buttonStyle(.plain).padding(.horizontal, -8)
                .accessibilityIdentifier("sidebar-update")
        }
    }
    private var title: String {
        switch updates.phase {
        case .downloading: "Downloading…"
        case .ready: "Ready to install"
        case .installing: "Installing…"
        default: "Update available"
        }
    }
}

/// Everything about one update, wherever it was opened from.
struct UpdateSheet: View {
    @ObservedObject var model: AppModel
    @ObservedObject var updates: UpdateModel

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 14) {
                NorthstarMark().fill(StudioTheme.accent).frame(width: 34, height: 34).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(title).font(.title2).fontWeight(.semibold).accessibilityAddTraits(.isHeader)
                    Text(subtitle).foregroundStyle(StudioTheme.secondary)
                }
            }
            if let release = updates.release {
                notes(release)
                activity(release)
            } else if case .failed(let message) = updates.phase {
                problem(message)
            }
            buttons
        }
        .padding(24).frame(width: 500)
        .background(StudioTheme.background).foregroundStyle(StudioTheme.text).tint(StudioTheme.accent)
        .buttonStyle(.bordered)
        .interactiveDismissDisabled(updates.phase == .installing)
        .background(AllowsQuit())
    }

    private var title: String {
        if let release = updates.release { return "Northstar \(release.version) is available" }
        switch updates.phase {
        case .upToDate: return "Northstar is up to date"
        case .failed: return "Could not check for updates"
        default: return "Checking for updates…"
        }
    }
    private var subtitle: String {
        updates.phase == .upToDate ? "Version \(updates.installedVersion) is the latest public release." : "You have version \(updates.installedVersion)."
    }

    private func notes(_ release: AppRelease) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                if let text = release.notes {
                    ForEach(Array(ReleaseNotesBlock.parse(text).enumerated()), id: \.offset) { _, block in
                        switch block {
                        case .heading(let text): Text(inline(text)).font(.headline).padding(.top, 4).accessibilityAddTraits(.isHeader)
                        case .paragraph(let text): Text(inline(text))
                        case .bullet(let text):
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text("•").foregroundStyle(StudioTheme.secondary).accessibilityHidden(true)
                                Text(inline(text))
                            }
                        }
                    }
                }
                Link("Release notes on GitHub", destination: release.page)
            }
            .font(.callout).fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading).padding(16)
        }
        .frame(height: release.notes == nil ? 52 : 240)
        .background(StudioTheme.surface, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(StudioTheme.border, lineWidth: 1))
    }
    private func inline(_ text: String) -> AttributedString {
        (try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(text)
    }

    @ViewBuilder private func activity(_ release: AppRelease) -> some View {
        switch updates.phase {
        case .downloading(let fraction):
            ProgressView(value: fraction) { Text("Downloading… \(Int(fraction * 100))%").font(.callout).monospacedDigit() }
        case .installing:
            HStack(spacing: 10) {
                ProgressView().controlSize(.small)
                Text("Installing. Northstar reopens when it is done.").font(.callout)
            }.accessibilityElement(children: .combine)
        case .failed(let message): problem(message)
        default:
            Text(updates.canInstall ? effects : "This copy is not in the Applications folder, so it cannot update itself. Download the release from GitHub.")
                .font(.callout).foregroundStyle(StudioTheme.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }
    private func problem(_ message: String) -> some View {
        Label(message, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(StudioTheme.warning)
            .fixedSize(horizontal: false, vertical: true)
    }
    /// What installing does to the connections in use right now.
    private var effects: String {
        var text = ["macOS asks for an administrator password, then Northstar reopens."]
        let vpn = model.quitStopsVPN && model.status?.vpn != "paused" || model.meshRouteRequested
        if vpn || model.quitStopsMeshnet {
            text.append("\(vpn && model.quitStopsMeshnet ? "The VPN and Meshnet disconnect" : vpn ? "The VPN disconnects" : "Meshnet disconnects") briefly and then reconnect\(vpn && model.quitStopsMeshnet ? "" : "s").")
        }
        if vpn {
            text.append(model.status?.firewall?.active == true
                ? "The kill switch blocks the internet until then." : "Until then your internet traffic does not use the VPN.")
        }
        if model.transfers.transfers.contains(where: { !$0.isFinished }) { text.append("File transfers in progress are canceled.") }
        return text.joined(separator: " ")
    }

    private var buttons: some View {
        HStack(spacing: 10) {
            switch updates.phase {
            case .downloading:
                Button("Cancel Download") { updates.cancelDownload() }
                Spacer()
                Button("Hide") { updates.sheetShown = false }.keyboardShortcut(.cancelAction)
            case .installing:
                EmptyView()
            default:
                if updates.release != nil {
                    Button("Skip This Version") { updates.skip() }
                    Spacer()
                    Button("Not Now") { updates.sheetShown = false }.keyboardShortcut(.cancelAction)
                    if updates.canInstall {
                        Button(isFailed ? "Try Again" : "Install Update") { updates.install() }
                            .primaryAction().keyboardShortcut(.defaultAction).disabled(model.showsBusy)
                            .accessibilityIdentifier("install-update")
                    } else if let page = updates.release?.page {
                        Button("Open Release Page") { NSWorkspace.shared.open(page) }
                            .primaryAction().keyboardShortcut(.defaultAction)
                    }
                } else {
                    Spacer()
                    if isFailed { Button("Try Again") { updates.check() } }
                    Button(updates.phase == .checking ? "Cancel" : "Done") { updates.sheetShown = false }
                        .primaryAction().keyboardShortcut(.defaultAction)
                }
            }
        }.controlSize(.large)
    }
    private var isFailed: Bool { if case .failed = updates.phase { true } else { false } }
}

/// macOS refuses to quit or log out while a sheet is open. The app delegate
/// decides that instead.
private struct AllowsQuit: NSViewRepresentable {
    final class Marker: NSView {
        override func viewDidMoveToWindow() { window?.preventsApplicationTerminationWhenModal = false }
    }
    func makeNSView(context: Context) -> Marker { Marker() }
    func updateNSView(_ view: Marker, context: Context) {}
}

/// Presents the sheet without redrawing the whole window for its progress.
struct UpdateSheetPresenter: ViewModifier {
    let model: AppModel
    @ObservedObject var updates: UpdateModel
    func body(content: Content) -> some View {
        content.sheet(isPresented: $updates.sheetShown) { UpdateSheet(model: model, updates: updates) }
    }
}

struct UpdateSettings: View {
    @ObservedObject var updates: UpdateModel
    var body: some View {
        if updates.supported { section }
    }
    private var section: some View {
        Section {
            Toggle(isOn: $updates.checksAutomatically) {
                SettingsLabel("Check for updates automatically", detail: "Looks for a new public release on GitHub once a day.")
            }
            .accessibilityLabel("Check for updates automatically").accessibilityHint("Looks for a new public release on GitHub once a day.")
            .accessibilityIdentifier("check-for-updates")
            LabeledContent {
                Button(updates.release == nil ? "Check Now" : "View Update…") { updates.open() }
                    .accessibilityIdentifier("check-now")
            } label: {
                SettingsLabel("Northstar \(updates.installedVersion)", detail: detail)
            }
        } header: { Text("Updates") } footer: {
            Text("Northstar never installs an update without asking.")
        }
    }
    private var detail: String {
        if let release = updates.release { return "Version \(release.version) is available." }
        guard let checked = updates.lastChecked else { return "Not checked yet." }
        return "Up to date. Last checked \(checked.formatted(date: .abbreviated, time: .shortened))."
    }
}
