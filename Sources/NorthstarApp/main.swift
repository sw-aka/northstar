import AppKit
import Combine
import SwiftUI
import NorthstarCore

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate, NSMenuDelegate {
    let model = AppModel()
    var window: NSWindow!
    var item: NSStatusItem!
    var pollTask: Task<Void, Never>?
    var terminationTask: Task<Void, Never>?
    private var serviceStartupFinished = false
    private var statusMenuIsOpen = false
    private var waitingFilesObservation: AnyCancellable?
    enum StatusMenuEntry: Int {
        case vpnStatus = 100, routeStatus, stopRouting, resume, quickConnect
        case disconnect, recentCountries, meshnet, files, account
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        if CommandLine.arguments.contains("--settings") { model.page = .settings }
        if CommandLine.arguments.contains("--account") { model.page = .account }
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.image = NSImage(systemSymbolName: "shield", accessibilityDescription: "Northstar")
        item.button?.toolTip = "Northstar - VPN disconnected"
        let menu = NSMenu(); menu.delegate = self; item.menu = menu
        rebuildMenu()
        // Keep the session marker through Quit, so a delayed RunAtLoad helper
        // cannot reopen this app after it exits. A new login has a new identity.
        do { try LoginSession.markHandled() }
        catch { model.error = error.localizedDescription }
        model.refreshLoginSetting()
        model.repairLoginStartup()
        Task { await model.transfers.discoverRunningHelper() }
        buildMainMenu()
        model.onStatusChange = { [weak self] in
            guard let self else { return }
            updateIcon()
            if statusMenuIsOpen { refreshMenuState() }
        }
        waitingFilesObservation = model.transfers.$transfers
            .map { $0.lazy.filter { $0.direction == "download" && $0.state == "waiting" }.count }
            .removeDuplicates()
            // Published delivers before its stored value changes. Dispatch the
            // refresh after assignment, including while a native menu tracks.
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self, statusMenuIsOpen else { return }
                refreshMenuState()
            }
        if !CommandLine.arguments.contains("--background") { showWindow() }
        Task { [weak self] in
            guard let self else { return }
            await model.startService()
            serviceStartupFinished = true
            startPolling()
            #if NORTHSTAR_TEST_HOOKS
            await runLifecycleTestHooks()
            #endif
        }
    }
    private func createWindowIfNeeded() {
        guard window == nil else { return }
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1136, height: 740),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView], backing: .buffered, defer: false)
        window.title = "Northstar"
        window.toolbarStyle = .unified
        window.isReleasedWhenClosed = false
        window.minSize = NSSize(width: 900, height: 640)
        installWindowContent()
        window.delegate = self; window.center()
    }
    private func installWindowContent() {
        let frame = window.frame
        let controller = NSHostingController(rootView: ContentView(model: model))
        // AppKit owns the user's window geometry. Recreating a released SwiftUI
        // graph must not resize the window to its new intrinsic content size.
        controller.sizingOptions = []
        if let hostingView = controller.view as? NSHostingView<ContentView> {
            hostingView.sizingOptions = []
        }
        window.contentViewController = controller
        window.setFrame(frame, display: false)
        window.minSize = NSSize(width: 900, height: 640)
    }
    func applicationDidBecomeActive(_ notification: Notification) {
        model.refreshLoginSetting()
        guard serviceStartupFinished else { return }
        startPolling()
    }
    func applicationDidHide(_ notification: Notification) { model.windowVisible = false; startPolling() }
    func applicationDidUnhide(_ notification: Notification) {
        model.windowVisible = window?.isVisible == true && window?.isMiniaturized == false
        startPolling()
    }
    func windowDidMiniaturize(_ notification: Notification) { model.windowVisible = false; startPolling() }
    func windowDidDeminiaturize(_ notification: Notification) { model.windowVisible = true; startPolling() }
    func windowWillResize(_ sender: NSWindow, to frameSize: NSSize) -> NSSize {
        // SwiftUI can reset NSWindow.minSize while updating its host. Keep the
        // user's resize constraint independent of those content-size updates.
        NSSize(width: max(900, frameSize.width), height: max(640, frameSize.height))
    }
    func startPolling() {
        guard serviceStartupFinished && !model.stopping else { return }
        pollTask?.cancel()
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                await model.refresh()
                try? await Task.sleep(for: model.pollInterval)
            }
        }
    }
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard terminationTask == nil else { return .terminateLater }
        pollTask?.cancel()
        terminationTask = Task { [weak self] in
            guard let self else { return }
            do {
                try await model.stopService()
                sender.reply(toApplicationShouldTerminate: true)
            } catch {
                model.stopping = false
                model.resumeLoginStartupAfterFailedQuit()
                model.transfers.resumeAfterFailedQuit()
                model.error = "Could not stop all networking: \(error.localizedDescription)"
                terminationTask = nil
                showWindow()
                sender.reply(toApplicationShouldTerminate: false)
                startPolling()
            }
        }
        return .terminateLater
    }
    func buildMainMenu() {
        let main = NSMenu()
        let appEntry = NSMenuItem(title: "Northstar", action: nil, keyEquivalent: ""); main.addItem(appEntry)
        let appMenu = NSMenu(title: "Northstar"); appEntry.submenu = appMenu
        let about = NSMenuItem(title: "About Northstar", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        about.target = NSApp; appMenu.addItem(about); appMenu.addItem(.separator())
        let settings = NSMenuItem(title: "Settings…", action: #selector(settings), keyEquivalent: ",")
        settings.target = self; appMenu.addItem(settings); appMenu.addItem(.separator())
        let servicesEntry = NSMenuItem(title: "Services", action: nil, keyEquivalent: "")
        let services = NSMenu(title: "Services"); servicesEntry.submenu = services
        appMenu.addItem(servicesEntry); NSApp.servicesMenu = services; appMenu.addItem(.separator())
        let hide = NSMenuItem(title: "Hide Northstar", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h")
        hide.target = NSApp; appMenu.addItem(hide)
        let hideOthers = NSMenuItem(title: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
        hideOthers.keyEquivalentModifierMask = [.command, .option]; hideOthers.target = NSApp; appMenu.addItem(hideOthers)
        let showAll = NSMenuItem(title: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: "")
        showAll.target = NSApp; appMenu.addItem(showAll); appMenu.addItem(.separator())
        let quit = NSMenuItem(title: "Quit Northstar", action: #selector(quit), keyEquivalent: "q")
        quit.target = self; appMenu.addItem(quit)
        let editEntry = NSMenuItem(title: "Edit", action: nil, keyEquivalent: ""); main.addItem(editEntry)
        let edit = NSMenu(title: "Edit"); editEntry.submenu = edit
        edit.addItem(NSMenuItem(title: "Undo", action: Selector(("undo:")), keyEquivalent: "z"))
        let redo = NSMenuItem(title: "Redo", action: Selector(("redo:")), keyEquivalent: "z")
        redo.keyEquivalentModifierMask = [.command, .shift]; edit.addItem(redo); edit.addItem(.separator())
        for (title, action, key) in [("Cut", #selector(NSText.cut(_:)), "x"), ("Copy", #selector(NSText.copy(_:)), "c"),
                                     ("Paste", #selector(NSText.paste(_:)), "v"), ("Select All", #selector(NSText.selectAll(_:)), "a")] {
            edit.addItem(NSMenuItem(title: title, action: action, keyEquivalent: key))
        }
        let windowEntry = NSMenuItem(title: "Window", action: nil, keyEquivalent: ""); main.addItem(windowEntry)
        let windows = NSMenu(title: "Window"); windowEntry.submenu = windows
        windows.addItem(NSMenuItem(title: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w"))
        windows.addItem(NSMenuItem(title: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m"))
        windows.addItem(NSMenuItem(title: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: ""))
        NSApp.mainMenu = main; NSApp.windowsMenu = windows
    }
    func canReleaseVPNContent(_ sender: NSWindow) -> Bool {
        model.page == .vpn && !model.busy && !model.transfers.busy &&
        !model.browserSigningIn && !model.stopping &&
        sender.attachedSheet == nil && NSApp.modalWindow == nil
    }
    func windowShouldClose(_ sender: NSWindow) -> Bool {
        sender.orderOut(nil)
        model.windowVisible = false
        // Keep the window/frame and application models, but release the hidden
        // view graph. Other pages can contain unfinished edits or dialogs.
        if canReleaseVPNContent(sender) {
            let frame = sender.frame
            sender.contentViewController = nil
            sender.contentView = nil
            sender.setFrame(frame, display: false)
        }
        startPolling()
        NSApp.setActivationPolicy(.accessory)
        return false
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool { showWindow(); return true }
    @objc func showWindow() {
        createWindowIfNeeded()
        if window.contentView == nil {
            installWindowContent()
        }
        model.windowVisible = true
        NSApp.setActivationPolicy(.regular)
        if window.isMiniaturized { window.deminiaturize(nil) }
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
    @objc func quickConnect() { model.connect() }
    @objc func connectRecent(_ sender: NSMenuItem) {
        if let code = sender.representedObject as? String { model.connect(code) }
    }
    @objc func resumeVPN() {
        guard model.status?.vpn == "paused" else { return }
        model.perform(ServiceRequest("resume"))
    }
    @objc func stopRouting() {
        guard model.meshRouteRequested else { return }
        model.perform(ServiceRequest("mesh_route"))
    }
    @objc func disconnect() { model.perform(ServiceRequest("disconnect")) }
    @objc func toggleMesh() { model.perform(ServiceRequest("meshnet", enabled: model.status?.meshRequested != true)) }
    @objc func files() { model.page = .files; showWindow() }
    @objc func settings() { model.page = .settings; showWindow() }
    @objc func account() { model.page = .account; showWindow() }
    @objc func quit() { NSApp.terminate(nil) }
    func menuNeedsUpdate(_ menu: NSMenu) {
        if statusMenuIsOpen { refreshMenuState() }
        else { rebuildMenu() }
        Task { await model.refresh() }
    }
    func menuWillOpen(_ menu: NSMenu) {
        refreshMenuState()
        statusMenuIsOpen = true
    }
    func menuDidClose(_ menu: NSMenu) { statusMenuIsOpen = false }
    func rebuildMenu() {
        guard let menu = item.menu else { return }
        menu.removeAllItems()
        @discardableResult
        func add(_ title: String, _ action: Selector?, key: String = "", enabled: Bool = true, tag: StatusMenuEntry? = nil) -> NSMenuItem {
            let entry = NSMenuItem(title: title, action: action, keyEquivalent: key)
            entry.target = self; entry.isEnabled = enabled
            if let tag { entry.tag = tag.rawValue }
            menu.addItem(entry)
            return entry
        }
        menu.autoenablesItems = false
        add("Show Northstar", #selector(showWindow), key: "o")
        menu.addItem(.separator())
        add("", nil, enabled: false, tag: .vpnStatus)
        // Keep item identities stable while a native menu is tracking. Fresh
        // status can change labels/availability without rebuilding under the pointer.
        add("", nil, enabled: false, tag: .routeStatus)
        add("Stop Meshnet internet routing", #selector(stopRouting), tag: .stopRouting)
        add("Resume VPN", #selector(resumeVPN), tag: .resume)
        add("Quick connect", #selector(quickConnect), tag: .quickConnect)
        add("Disconnect VPN", #selector(disconnect), tag: .disconnect)
        if let recent = model.status?.recentCountries, !recent.isEmpty {
            let entry = NSMenuItem(title: "Recent countries", action: nil, keyEquivalent: "")
            let submenu = NSMenu(title: "Recent countries"); submenu.autoenablesItems = false
            for country in recent {
                let row = NSMenuItem(title: "\(country.flag)  \(country.name)", action: #selector(connectRecent), keyEquivalent: "")
                row.target = self; row.representedObject = country.code; row.isEnabled = !model.busy && !model.stopping && model.status?.loggedIn == true
                submenu.addItem(row)
            }
            entry.tag = StatusMenuEntry.recentCountries.rawValue
            entry.submenu = submenu; menu.addItem(entry)
        }
        add("", #selector(toggleMesh), tag: .meshnet)
        menu.addItem(.separator())
        add("Files…", #selector(files), tag: .files)
        add("Settings…", #selector(settings))
        add("Account & setup…", #selector(account), tag: .account)
        add("Quit Northstar", #selector(quit), key: "q")
        refreshMenuState()
    }
    private func refreshMenuState() {
        guard let menu = item?.menu else { return }
        func update(_ tag: StatusMenuEntry, title: String? = nil, enabled: Bool = true, hidden: Bool = false) {
            guard let entry = menu.item(withTag: tag.rawValue) else { return }
            if let title, entry.title != title { entry.title = title }
            if entry.isEnabled != enabled { entry.isEnabled = enabled }
            // Keep rows under a stationary pointer in the same slots. Newly
            // applicable rows appear on the next opening; obsolete ones disable.
            if !statusMenuIsOpen && entry.isHidden != hidden { entry.isHidden = hidden }
        }
        let canConnect = !model.busy && !model.stopping && model.serviceAvailable && model.status?.loggedIn == true
        let state = model.confirmedVPNConnected ? "Connected · \(model.status?.country ?? "VPN")" : model.vpnDisplayLabel
        update(.vpnStatus, title: "VPN: \(state)", enabled: false)
        update(.routeStatus, title: model.meshRouteDisplayLabel, enabled: false, hidden: !model.meshRouteRequested)
        update(.stopRouting, enabled: canConnect && model.meshRouteRequested, hidden: !model.meshRouteRequested)
        update(.resume, enabled: canConnect && model.status?.vpn == "paused", hidden: model.status?.vpn != "paused")
        update(.quickConnect, enabled: canConnect)
        update(.disconnect, enabled: canConnect && model.vpnActive)
        if let recent = menu.item(withTag: StatusMenuEntry.recentCountries.rawValue)?.submenu {
            for entry in recent.items where entry.isEnabled != canConnect { entry.isEnabled = canConnect }
        }
        update(.meshnet, title: model.status?.meshRequested == true ? "Turn Meshnet off" : "Turn Meshnet on", enabled: canConnect)
        let waitingFiles = model.transfers.transfers.filter { $0.direction == "download" && $0.state == "waiting" }.count
        update(.files, title: waitingFiles > 0 ? "Files… (\(waitingFiles) waiting)" : "Files…")
        update(.account, title: model.authenticationRequired ? "Sign In Again…" : "Account & setup…")
    }
    func updateIcon() {
        let connected = model.confirmedVPNConnected
        let symbol = connected ? "shield.lefthalf.filled" : model.confirmedMeshRouting ? "arrow.triangle.branch" : model.confirmedMeshEnabled ? "point.3.connected.trianglepath.dotted" : "shield"
        let routing = model.meshRouteRequested ? ", \(model.meshRouteDisplayLabel)" : ""
        let tooltip = "Northstar — VPN: \(model.vpnDisplayLabel)\(routing), \(model.meshDisplayLabel)"
        guard item.button?.toolTip != tooltip else { return }
        item.button?.image = NSImage(systemSymbolName: symbol, accessibilityDescription: "Northstar")
        item.button?.toolTip = tooltip
    }
}
let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.run()
