import AppKit
import NorthstarCore

/// Looks for public releases and installs one when asked. A found update never
/// opens a window: it appears in the sidebar, the menu bar menu and Settings.
@MainActor
final class UpdateModel: ObservableObject {
    enum Phase: Equatable {
        case idle, checking, upToDate, available, downloading(Double), ready, installing, failed(String)
    }
    @Published private(set) var phase = Phase.idle
    /// The newest release, when it is newer than this app.
    @Published private(set) var release: AppRelease?
    @Published private(set) var lastChecked: Date?
    @Published private(set) var skippedVersion = UserDefaults.standard.string(forKey: "updateSkippedVersion")
    @Published var checksAutomatically = UserDefaults.standard.object(forKey: "updateChecks") as? Bool ?? true {
        didSet {
            UserDefaults.standard.set(checksAutomatically, forKey: "updateChecks")
            if checksAutomatically { checkIfDue() }
        }
    }
    @Published var sheetShown = false
    private(set) var relaunching = false
    /// Set by AppModel, whose service and transfers an installation replaces.
    weak var app: AppModel?
    private let client = UpdateClient()
    private var downloaded: URL?
    private var download: Task<Void, Never>?
    private var schedule: Task<Void, Never>?

    var installedVersion: String { client.installedVersion }
    var canInstall: Bool { client.canInstall }
    var supported: Bool { client.repository != nil }
    /// Development builds have no release number, so they are not checked unasked.
    private var isRelease: Bool { ReleaseVersion(installedVersion) != nil }
    /// The update to point out, unless the user skipped it.
    var offered: AppRelease? {
        guard let release, release.version.description != skippedVersion else { return nil }
        return release
    }
    private var working: Bool {
        switch phase {
        case .checking, .downloading, .installing: true
        default: false
        }
    }

    func start() {
        guard schedule == nil else { return }
        schedule = Task { [weak self] in
            // Let the connections come up first: they may be the way to GitHub.
            try? await Task.sleep(for: .seconds(15))
            while !Task.isCancelled {
                self?.checkIfDue()
                try? await Task.sleep(for: .seconds(3600))
            }
        }
    }
    /// Once a day. A failed check says nothing and is repeated an hour later.
    private func checkIfDue() {
        guard supported, checksAutomatically, isRelease, !working, lastChecked.map({ Date().timeIntervalSince($0) > 86_000 }) ?? true else { return }
        Task {
            guard let found = try? await client.latest(), !working else { return }
            await show(found)
            guard let offered, !working else { return }
            app?.notifyUpdate(offered)
        }
    }
    /// Opens the update sheet and looks for a release. One that is already known
    /// stays visible meanwhile.
    func open() {
        guard supported else { return }
        sheetShown = true
        guard release != nil else { check(); return }
        if case .failed = phase { phase = .available }
        guard phase == .available else { return }
        Task {
            guard let found = try? await client.latest(), phase == .available else { return }
            await show(found)
        }
    }
    func check() {
        guard !working else { return }
        phase = .checking
        Task {
            do { let found = try await client.latest(); phase = .idle; await show(found) }
            catch { phase = .failed(error.localizedDescription) }
        }
    }
    private func show(_ found: AppRelease) async {
        lastChecked = Date()
        if let current = ReleaseVersion(installedVersion), found.version <= current {
            release = nil; downloaded = nil; phase = .upToDate
            return
        }
        if release?.version != found.version { downloaded = nil; release = found }
        phase = downloaded == nil ? .available : .ready
        if release?.notes == nil {
            let notes = await client.notes(for: found)
            if release?.version == found.version { release?.notes = notes }
        }
    }
    func skip() {
        skippedVersion = release?.version.description
        UserDefaults.standard.set(skippedVersion, forKey: "updateSkippedVersion")
        sheetShown = false
    }

    /// Downloads when needed, then installs. If the sheet was closed meanwhile,
    /// installing waits, so a password prompt never appears unexpectedly.
    func install() {
        guard let release, canInstall else { return }
        switch phase {
        case .available, .ready, .failed: break
        default: return
        }
        if let downloaded { install(downloaded, release); return }
        phase = .downloading(0)
        download = Task {
            do {
                let file = try await client.download(release) { [weak self] fraction in
                    Task { @MainActor in
                        guard let self, case .downloading(let shown) = self.phase, fraction - shown >= 0.01 else { return }
                        self.phase = .downloading(fraction)
                    }
                }
                try Task.checkCancellation()
                downloaded = file; phase = .ready
                if sheetShown && app?.windowVisible == true && NSApp.modalWindow == nil { install(file, release) }
            } catch {
                phase = Task.isCancelled ? .available : .failed(error.localizedDescription)
            }
        }
    }
    func cancelDownload() { download?.cancel() }
    private func install(_ file: URL, _ release: AppRelease) {
        guard let app, !app.busy, !app.stopping else {
            phase = .failed("Northstar is still finishing another change. Try again in a moment.")
            return
        }
        app.busy = true; phase = .installing
        Task {
            do {
                try await client.install(file, release)
                // The update is installed now, even if reopening fails.
                try? client.reopenAfterExit()
                // The service already stopped its transfers; this ends the helper.
                try? await app.transfers.shutdown()
                relaunching = true
                // macOS does not end an app while it shows a sheet.
                sheetShown = false
                try? await Task.sleep(for: .milliseconds(500))
                NSApp.terminate(nil)
            } catch is CancellationError {
                app.busy = false; phase = .ready
            } catch {
                downloaded = nil
                app.busy = false; phase = .failed(error.localizedDescription)
            }
        }
    }
}
