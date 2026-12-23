import AppKit
import Combine
import SwiftUI
import NorthstarCore

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate, NSMenuDelegate, NSMenuItemValidation {
    let model = AppModel()
    var window: NSWindow!
    var item: NSStatusItem!
    private var icon = MenuBarIcon()
    var pollTask: Task<Void, Never>?
    var terminationTask: Task<Void, Never>?
    private var serviceStartupFinished = false
    private var statusMenuIsOpen = false
    private var waitingFilesObservation: AnyCancellable?
    private var waitingFiles = 0
    enum StatusMenuEntry: Int {
        case vpnStatus = 100, routeStatus, stopRouting, resume, quickConnect
        case disconnect, recentCountries, meshnet, files, account, pause, problem, update
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.accessory)
        if CommandLine.arguments.contains("--settings") { model.page = .settings }
        if CommandLine.arguments.contains("--account") { model.page = .account }
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.image = icon.image
        updateIcon()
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
        model.onShowWindow = { [weak self] in self?.showWindow() }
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
            .sink { [weak self] count in
                guard let self else { return }
                if count > waitingFiles { model.notifyWaitingFiles() }
                waitingFiles = count
                if statusMenuIsOpen { refreshMenuState() }
            }
        if !CommandLine.arguments.contains("--background") { showWindow() }
        Task { [weak self] in
            guard let self else { return }
            await model.startService()
            serviceStartupFinished = true
            startPolling()
            model.updates.start()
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
        // The page color continues behind the toolbar instead of a separate strip.
        window.titlebarAppearsTransparent = true; window.titlebarSeparatorStyle = .none
        window.backgroundColor = NSColor(StudioTheme.background)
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
        // The new version is installed and its service already runs: only the app ends.
        if model.updates.relaunching { return .terminateNow }
        guard terminationTask == nil else { return .terminateLater }
        // The installer finishes or rolls back without the app, so a logout need not wait.
        if model.updates.phase == .installing { return systemIsEndingSession ? .terminateNow : .terminateCancel }
        var unblock = false
        if !systemIsEndingSession {
            if model.staysBlockedAfterQuit {
                switch askAboutBlockedInternet() {
                case .alertFirstButtonReturn: break
                case .alertSecondButtonReturn: unblock = true
                default: return .terminateCancel
                }
            } else if model.quitStopsVPN || model.quitStopsMeshnet || model.meshRouteRequested {
                guard askAboutOpenConnections() == .alertFirstButtonReturn else { return .terminateCancel }
            }
        }
        pollTask?.cancel()
        terminationTask = Task { [weak self, unblock] in
            guard let self else { return }
            do {
                try await model.stopService(unblock: unblock)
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
    /// What closes on Quit, or nil when neither the VPN nor Meshnet is in use.
    private var connectionsQuitCloses: String? {
        let meshnet = model.quitStopsMeshnet || model.meshRouteRequested
        if model.quitStopsVPN && meshnet { return "the VPN and Meshnet" }
        return model.quitStopsVPN ? "the VPN" : meshnet ? "Meshnet" : nil
    }
    private var filesStillTransferring: Bool { model.transfers.transfers.contains { !$0.isFinished } }
    private func askAboutOpenConnections() -> NSApplication.ModalResponse {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Quitting will disconnect \(connectionsQuitCloses ?? "Northstar")"
        var effects: [String] = []
        if model.quitStopsVPN { effects.append("Your internet traffic will stop using the VPN.") }
        if model.meshRouteRequested { effects.append("Your internet traffic will stop going through your Meshnet device.") }
        if model.quitStopsMeshnet { effects.append("This Mac and your Meshnet devices will not be able to reach each other.") }
        if filesStillTransferring { effects.append("File transfers in progress will be canceled.") }
        alert.informativeText = effects.joined(separator: " ") + "\n\nTo stay connected, cancel and close the window instead. Northstar keeps running in the menu bar."
        alert.addButton(withTitle: "Quit and Disconnect")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        return alert.runModal()
    }
    private func askAboutBlockedInternet() -> NSApplication.ModalResponse {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Your internet will stay blocked after you quit"
        let closing = connectionsQuitCloses.map { "Quitting will also disconnect \($0). " } ?? ""
        alert.informativeText = closing + "The kill switch is set to Keep blocked. Internet access stays off until you open Northstar again and connect, or turn the kill switch off.\n\nIf you unblock it this time, it is blocked again when you next open Northstar or restart this Mac."
        alert.addButton(withTitle: "Quit and Keep Blocked")
        alert.addButton(withTitle: "Quit and Unblock This Time")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        return alert.runModal()
    }
    /// A question must not hold up a logout, restart or shutdown.
    private var systemIsEndingSession: Bool {
        guard let event = NSAppleEventManager.shared().currentAppleEvent else { return false }
        let reason = AEKeyword(kAEQuitReason)
        return event.attributeDescriptor(forKeyword: reason) != nil || event.paramDescriptor(forKeyword: reason) != nil
    }
    func buildMainMenu() {
        let main = NSMenu()
        let appEntry = NSMenuItem(title: "Northstar", action: nil, keyEquivalent: ""); main.addItem(appEntry)
        let appMenu = NSMenu(title: "Northstar"); appEntry.submenu = appMenu
        let about = NSMenuItem(title: "About Northstar", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        about.target = NSApp; appMenu.addItem(about)
        let update = NSMenuItem(title: "Check for Updates…", action: #selector(showUpdate), keyEquivalent: "")
        update.target = self; appMenu.addItem(update); appMenu.addItem(.separator())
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
        addViewMenu(to: main)
        addConnectionMenu(to: main)
        let windowEntry = NSMenuItem(title: "Window", action: nil, keyEquivalent: ""); main.addItem(windowEntry)
        let windows = NSMenu(title: "Window"); windowEntry.submenu = windows
        windows.addItem(NSMenuItem(title: "Close", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w"))
        windows.addItem(NSMenuItem(title: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m"))
        windows.addItem(NSMenuItem(title: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: ""))
        // macOS adds its menu search field to the Help menu.
        let helpEntry = NSMenuItem(title: "Help", action: nil, keyEquivalent: ""); main.addItem(helpEntry)
        let help = NSMenu(title: "Help"); helpEntry.submenu = help
        NSApp.mainMenu = main; NSApp.windowsMenu = windows; NSApp.helpMenu = help
    }
    private func addViewMenu(to main: NSMenu) {
        let entry = NSMenuItem(title: "View", action: nil, keyEquivalent: ""); main.addItem(entry)
        let menu = NSMenu(title: "View"); entry.submenu = menu
        for (index, page) in [AppPage.vpn, .locations, .meshnet, .files, .account].enumerated() {
            let row = NSMenuItem(title: page.rawValue, action: #selector(showPage), keyEquivalent: "\(index + 1)")
            row.target = self; row.representedObject = page.rawValue; menu.addItem(row)
        }
        menu.addItem(.separator())
        let sidebar = NSMenuItem(title: "Hide Sidebar", action: #selector(toggleSidebar), keyEquivalent: "s")
        sidebar.keyEquivalentModifierMask = [.command, .control]; sidebar.target = self; menu.addItem(sidebar)
    }
    private func addConnectionMenu(to main: NSMenu) {
        let entry = NSMenuItem(title: "Connection", action: nil, keyEquivalent: ""); main.addItem(entry)
        let menu = NSMenu(title: "Connection"); entry.submenu = menu
        let toggle = NSMenuItem(title: "Quick Connect", action: #selector(toggleConnection), keyEquivalent: "k")
        toggle.target = self; menu.addItem(toggle)
        let pause = NSMenuItem(title: "Pause VPN", action: nil, keyEquivalent: "")
        pause.submenu = pauseMenu(); menu.addItem(pause)
        menu.addItem(.separator())
        let meshnet = NSMenuItem(title: "Turn Meshnet On", action: #selector(toggleMeshFromMenu), keyEquivalent: "")
        meshnet.target = self; menu.addItem(meshnet)
    }
    private func pauseMenu() -> NSMenu {
        let menu = NSMenu(title: "Pause VPN")
        for minutes in [5, 15, 60] {
            let row = NSMenuItem(title: "For \(minutes) minutes", action: #selector(pauseVPN), keyEquivalent: "")
            row.target = self; row.tag = minutes; menu.addItem(row)
        }
        return menu
    }
    /// Titles and availability of the main menu. The status menu sets its own.
    func validateMenuItem(_ item: NSMenuItem) -> Bool {
        let pageCanChange = window?.attachedSheet == nil && !model.stopping
        let canConnect = !model.showsBusy && !model.stopping && model.serviceAvailable && model.status?.loggedIn == true
        switch item.action {
        case #selector(showPage):
            item.state = item.representedObject as? String == model.page.rawValue ? .on : .off
            return pageCanChange
        case #selector(settings): return pageCanChange
        case #selector(showUpdate): return pageCanChange && model.updates.supported
        case #selector(toggleSidebar):
            item.title = model.sidebarVisibility == .detailOnly ? "Show Sidebar" : "Hide Sidebar"
            return pageCanChange
        case #selector(toggleConnection):
            item.title = model.connectionActionTitle
            return canConnect && window?.attachedSheet == nil
        case #selector(pauseVPN): return canConnect && model.confirmedVPNConnected
        case #selector(toggleMeshFromMenu):
            item.title = model.status?.meshRequested == true ? "Turn Meshnet Off" : "Turn Meshnet On"
            return canConnect && window?.attachedSheet == nil
        default: return true
        }
    }
    @objc func showPage(_ sender: NSMenuItem) {
        if let name = sender.representedObject as? String, let page = AppPage(rawValue: name) { model.page = page }
    }
    @objc func toggleSidebar() { model.sidebarVisibility = model.sidebarVisibility == .detailOnly ? .all : .detailOnly }
    @objc func toggleConnection() { model.toggleConnection() }
    @objc func toggleMeshFromMenu() { toggleMesh() }
    @objc func pauseVPN(_ sender: NSMenuItem) {
        guard model.confirmedVPNConnected else { return }
        model.perform(ServiceRequest("pause", seconds: UInt64(sender.tag * 60)))
    }
    func canReleaseVPNContent(_ sender: NSWindow) -> Bool {
        model.page == .vpn && !model.busy && !model.transfers.busy &&
        !model.stopping &&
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
    @objc func showUpdate() { model.showUpdate() }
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
        add("Open Northstar", #selector(showWindow), key: "o")
        add("", #selector(showWindow), tag: .problem)
        add("", #selector(showUpdate), tag: .update)
        menu.addItem(.separator())
        add("", nil, enabled: false, tag: .vpnStatus)
        // Keep item identities stable while a native menu is tracking. Fresh
        // status can change labels/availability without rebuilding under the pointer.
        add("", nil, enabled: false, tag: .routeStatus)
        add("", #selector(account), tag: .account)
        add("Stop Routing", #selector(stopRouting), tag: .stopRouting)
        add("Resume VPN", #selector(resumeVPN), tag: .resume)
        add("Quick Connect", #selector(quickConnect), tag: .quickConnect)
        add("Disconnect", #selector(disconnect), tag: .disconnect)
        let pause = pauseMenu(); pause.autoenablesItems = false
        add("Pause VPN", nil, tag: .pause).submenu = pause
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
        menu.addItem(.separator())
        add("", #selector(toggleMesh), tag: .meshnet)
        add("Files…", #selector(files), tag: .files)
        menu.addItem(.separator())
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
        let problem = model.visibleError?.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
        update(.problem, title: "⚠︎ " + (problem.count > 70 ? problem.prefix(70) + "…" : problem), hidden: problem.isEmpty)
        update(.update, title: "Update to Northstar \(model.updates.offered?.version.description ?? "")…",
               enabled: !model.stopping, hidden: model.updates.offered == nil)
        update(.vpnStatus, title: "VPN: \(state)", enabled: false)
        update(.routeStatus, title: model.meshRouteDisplayLabel, enabled: false, hidden: !model.meshRouteRequested)
        update(.stopRouting, enabled: canConnect && model.meshRouteRequested, hidden: !model.meshRouteRequested)
        update(.resume, enabled: canConnect && model.status?.vpn == "paused", hidden: model.status?.vpn != "paused")
        update(.quickConnect, enabled: canConnect)
        update(.disconnect, enabled: canConnect && model.vpnActive, hidden: !model.vpnActive && model.status?.vpn != "paused")
        update(.pause, enabled: canConnect && model.confirmedVPNConnected, hidden: model.status?.vpnConnected != true)
        if let recent = menu.item(withTag: StatusMenuEntry.recentCountries.rawValue)?.submenu {
            for entry in recent.items where entry.isEnabled != canConnect { entry.isEnabled = canConnect }
        }
        update(.meshnet, title: model.status?.meshRequested == true ? "Turn Meshnet off" : "Turn Meshnet on", enabled: canConnect)
        let waitingFiles = model.transfers.transfers.filter { $0.direction == "download" && $0.state == "waiting" }.count
        update(.files, title: waitingFiles > 0 ? "Files… (\(waitingFiles) waiting)" : "Files…", hidden: waitingFiles == 0)
        update(.account, title: accountMenuTitle, enabled: accountMenuTitle != nil, hidden: accountMenuTitle == nil)
    }
    /// Nil when the account needs nothing, or while its state is unknown.
    var accountMenuTitle: String? {
        if model.authenticationRequired { return "Sign In Again…" }
        guard !model.starting && !model.statusPending else { return nil }
        return model.serviceAvailable && model.status?.loggedIn == true ? nil : "Set Up Northstar…"
    }
    func updateIcon() {
        let current = MenuBarIcon(vpnOn: model.confirmedVPNConnected, meshnetOn: model.confirmedMeshEnabled)
        if current != icon {
            icon = current
            item.button?.image = current.image
        }
        let routing = model.meshRouteRequested ? ", \(model.meshRouteDisplayLabel)" : ""
        let tooltip = "Northstar, VPN: \(model.vpnDisplayLabel)\(routing), \(model.meshDisplayLabel)"
        guard item.button?.toolTip != tooltip else { return }
        item.button?.toolTip = tooltip
    }
}
let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.run()
