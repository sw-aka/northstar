import AppKit
import SwiftUI
import NorthstarCore

struct FilesView: View {
    @ObservedObject var model: AppModel
    @ObservedObject var transfers: TransfersModel
    @State private var selectedPeer = ""
    @State private var confirmingDisable = false
    @State private var automaticFolder: URL?
    @State private var confirmingAutomatic = false
    /// Dropped files wait here until the user confirms the device and sends them.
    @State private var dropped: [URL] = []
    @State private var dropTargeted = false
    private var peers: [MeshPeer] { model.status?.peers.filter { !$0.addresses.isEmpty } ?? [] }
    private var selectedRecipient: MeshPeer? { peers.first { $0.addresses.first == selectedPeer } }
    var body: some View {
        VStack(spacing: 0) {
            PageHeader("Files", subtitle: "Send files to your Meshnet devices, and receive them here.").formPageHeader()
            page
        }
        .dropDestination(for: URL.self) { urls, _ in
            let files = urls.filter(\.isFileURL)
            guard !files.isEmpty && !peers.isEmpty else { return false }
            dropped = files
            return true
        } isTargeted: { dropTargeted = $0 && !peers.isEmpty }
        .overlay {
            if dropTargeted {
                RoundedRectangle(cornerRadius: 17).strokeBorder(StudioTheme.accent, lineWidth: 2)
                    .padding(8).allowsHitTesting(false).accessibilityHidden(true)
            }
        }
    }
    private var page: some View {
        Form {
            if let error = transfers.error {
                HStack(alignment: .top) {
                    Label(error, systemImage: "exclamationmark.circle").font(.callout).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    Button { transfers.error = nil } label: { Image(systemName: "xmark") }.buttonStyle(.plain).accessibilityLabel("Dismiss file transfer message")
                }.padding(16).background(Color.orange.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
            }
            if !transfers.meshAvailable {
                HStack {
                    Label(model.authenticationRequired ? "Sign in again to resume file transfers." : model.statusPending ? "Meshnet status is unavailable." : model.status?.meshRequested == true ? "Waiting for Meshnet to reconnect." : "Meshnet must be on to transfer files.", systemImage: "point.3.connected.trianglepath.dotted")
                    Spacer()
                    if model.authenticationRequired {
                        Button("Open Account") { model.page = .account }
                    } else if model.statusPending || model.status?.meshRequested == true {
                        Button("Open Devices") { model.page = .meshnet }
                    } else {
                        Button("Turn On Meshnet") { model.perform(ServiceRequest("meshnet", enabled: true)) }.disabled(model.showsBusy || model.status?.loggedIn != true)
                    }
                }.font(.callout)
            }
            Section {
                if peers.isEmpty {
                    Text(model.authenticationRequired ? "Your linked devices will return after you sign in." : "Link a device in Devices to send it files.").foregroundStyle(StudioTheme.secondary)
                } else {
                    HStack(alignment: .center) {
                        Text("Send to")
                        Spacer()
                        ChoiceMenu("Send to", value: selectedRecipient?.name ?? "Choose a device", selection: $selectedPeer,
                                   options: [MenuChoice(title: "Choose a device", value: "")] + peers.map { MenuChoice(title: $0.name, value: $0.addresses[0]) })
                            .accessibilityIdentifier("file-recipient")
                    }
                    HStack {
                        Label(dropped.isEmpty ? "Choose files, or drop them here" : droppedSummary, systemImage: "doc.on.doc")
                            .foregroundStyle(dropped.isEmpty ? StudioTheme.secondary : StudioTheme.text).lineLimit(2).truncationMode(.middle)
                        Spacer()
                        if dropped.isEmpty {
                            Button("Choose Files…") { chooseFiles() }.primaryAction()
                                .disabled(!canSend).accessibilityIdentifier("send-files")
                        } else {
                            Button("Clear") { dropped = [] }.accessibilityIdentifier("clear-dropped-files")
                            Button(selectedRecipient.map { "Send to \($0.name)" } ?? "Send") {
                                guard let address = selectedRecipient?.addresses.first else { return }
                                transfers.send(peer: address, paths: dropped.map(\.path)); dropped = []
                            }.primaryAction().lineLimit(1).disabled(!canSend).accessibilityIdentifier("send-dropped-files")
                        }
                    }
                }
            } header: { Text("Send Files") } footer: {
                Text("The receiving device must allow files from this Mac. Files stay on the devices taking part in the transfer.")
            }
            Section {
                if transfers.transfers.isEmpty {
                    VStack(spacing: 10) {
                        Image(systemName: "tray").font(.system(size: 32, weight: .light)).foregroundStyle(StudioTheme.secondary).accessibilityHidden(true)
                        Text("No transfers yet").font(.headline)
                        Text("Send a file, or turn on receiving below.").font(.callout).foregroundStyle(StudioTheme.secondary)
                    }.frame(maxWidth: .infinity).padding(.vertical, 28)
                } else {
                    ForEach(transfers.transfers.reversed()) { transfer in transferRow(transfer) }
                }
            } header: {
                HStack {
                    Text("Transfers")
                    Spacer()
                    if transfers.busy { ProgressView().controlSize(.small).accessibilityLabel("Updating transfers") }
                }
            }
            Section {
                Toggle(isOn: Binding(get: { transfers.receivingEnabled }, set: { enabled in
                    if !enabled && transfers.transfers.contains(where: { $0.direction == "download" && !$0.isFinished }) { confirmingDisable = true }
                    else { transfers.setReceiving(enabled) }
                })) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Receive files")
                        Label(receivingStatus, systemImage: !model.statusPending && transfers.meshAvailable && transfers.receivingEnabled && transfers.running ? "checkmark.circle.fill" : "circle")
                            .font(.callout).foregroundStyle(!model.statusPending && transfers.meshAvailable && transfers.receivingEnabled && transfers.running ? StudioTheme.success : StudioTheme.secondary)
                    }
                }.toggleStyle(.switch).disabled(transfers.busy || (!transfers.meshAvailable && !transfers.receivingEnabled))
                    .accessibilityLabel("Receive files").accessibilityHint(receivingStatus)
                    .accessibilityIdentifier("receive-files")
            } header: { Text("Receiving") } footer: {
                Text("Incoming transfers ask where to save. The file service runs until you turn receiving off or quit Northstar.")
            }
            Section {
                HStack {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Save incoming files to a folder")
                        if transfers.autoAcceptFolder == nil {
                            Text(!transfers.running ? "Turn on receiving to view settings." : transfers.receivingEnabled ? "Off. Choose a folder to enable." : "Off. Turn on receiving to choose a folder.")
                                .font(.callout).foregroundStyle(StudioTheme.secondary)
                        }
                    }
                    Spacer()
                    if let folder = transfers.autoAcceptFolder {
                        Button("Open Folder") { NSWorkspace.shared.open(URL(fileURLWithPath: folder, isDirectory: true)) }
                        Button("Turn Off") { transfers.setAutoAcceptFolder(nil) }
                            .disabled(transfers.busy || !transfers.meshAvailable)
                            .accessibilityIdentifier("disable-automatic-file-saving")
                    }
                    Button(transfers.autoAcceptFolder == nil ? "Choose Folder…" : "Change Folder…") { chooseAutomaticFolder() }
                        .disabled(transfers.busy || !transfers.receivingEnabled || !transfers.meshAvailable)
                        .accessibilityIdentifier("automatic-file-folder")
                }
                if let folder = transfers.autoAcceptFolder {
                    VStack(alignment: .leading, spacing: 4) {
                        SelectableValue(folder, font: .monospacedSystemFont(ofSize: NSFont.preferredFont(forTextStyle: .callout).pointSize, weight: .regular))
                        Text(model.statusPending ? "Meshnet status unavailable" : transfers.autoAcceptActive && transfers.running && transfers.meshAvailable ? "Ready for permitted devices" : transfers.receivingEnabled && transfers.running && transfers.meshAvailable ? "The saving folder needs attention" : "Paused until receiving and Meshnet are ready")
                            .font(.callout).foregroundStyle(StudioTheme.secondary)
                    }
                }
                if let warning = transfers.autoAcceptError {
                    Label(warning, systemImage: "exclamationmark.triangle").font(.callout).foregroundStyle(StudioTheme.warning).fixedSize(horizontal: false, vertical: true)
                }
            } header: { Text("Automatic Saving") } footer: {
                Text("Only devices with “Accept files without asking” permission can save here automatically. Each transfer gets its own folder. Downloaded files are never opened automatically.")
            }
            .confirmationDialog("Save files automatically?", isPresented: $confirmingAutomatic, titleVisibility: .visible) {
                Button("Use this folder") { if let folder = automaticFolder { transfers.setAutoAcceptFolder(folder) }; automaticFolder = nil }
                Button("Cancel", role: .cancel) { automaticFolder = nil }
            } message: {
                Text("Devices you permit in Meshnet can save files to \(automaticFolder?.path ?? "this folder") without asking while receiving is on. Files will not be opened. You can turn this off at any time.")
            }
        }.settingsForm()
            .buttonStyle(.bordered)
            .onAppear { transfers.pageVisible = model.windowVisible }
            .onDisappear { transfers.pageVisible = false }
            .onChange(of: peers) { _, _ in
                if selectedRecipient == nil { selectedPeer = "" }
            }
            .confirmationDialog("Turn off receiving?", isPresented: $confirmingDisable, titleVisibility: .visible) {
                Button("Turn off and cancel downloads", role: .destructive) { transfers.setReceiving(false) }
            } message: { Text("Incoming transfers in progress will be canceled. Outgoing transfers will continue.") }
    }
    private var canSend: Bool { selectedRecipient != nil && transfers.meshAvailable && !transfers.busy }
    private var droppedSummary: String {
        dropped.count == 1 ? dropped[0].lastPathComponent : "\(dropped[0].lastPathComponent) and \(dropped.count - 1) more"
    }
    private var receivingStatus: String {
        if model.authenticationRequired { return "Sign in again to receive files" }
        if model.statusPending { return "Meshnet status unavailable" }
        if transfers.receivingEnabled { return transfers.running && transfers.meshAvailable ? "Ready to receive" : transfers.meshAvailable ? "Starting file service…" : "Waiting for Meshnet" }
        return transfers.running ? "Receiving is off · outgoing transfers can continue" : "File service is stopped"
    }
    private func transferRow(_ transfer: FileTransfer) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: transfer.direction == "upload" ? "arrow.up.circle" : "arrow.down.circle").font(.system(size: 25)).foregroundStyle(blue)
                VStack(alignment: .leading, spacing: 5) {
                    Text(transfer.files.count == 1 ? transfer.files[0].name : "\(transfer.files.count) files").font(.headline).lineLimit(2)
                    Text("\(transfer.direction == "upload" ? "To" : "From") \(peers.first { $0.addresses.contains(transfer.peer) }?.name ?? transfer.peer)")
                        .font(.callout).foregroundStyle(muted)
                }
                Spacer()
                Text(stateLabel(transfer.state)).font(.callout).foregroundStyle(transfer.state == "failed" || transfer.state == "protection_failed" ? Color.red : muted)
            }
            if transfer.state == "transferring" || transfer.state == "queued" || transfer.state == "paused" || transfer.state == "waiting_for_device" {
                ProgressView(value: min(Double(transfer.completedBytes), Double(transfer.totalBytes)), total: max(1, Double(transfer.totalBytes)))
                    .accessibilityLabel("Transfer progress")
            }
            HStack {
                Text("\(bytes(transfer.completedBytes)) of \(bytes(transfer.totalBytes))").font(.caption.monospaced()).foregroundStyle(muted)
                Spacer()
                if transfer.direction == "download" && transfer.state == "waiting" {
                    Button("Decline") { transfers.reject(transfer) }
                        .revealOnKeyboardFocus()
                    Button("Save…") { chooseDestination(transfer) }.prominentAction()
                        .revealOnKeyboardFocus()
                } else if !transfer.isFinished {
                    Button("Cancel") { transfers.cancel(transfer) }.revealOnKeyboardFocus()
                } else if transfer.state == "finished", let folder = transfers.savedFolders[transfer.identifier] {
                    Button("Open Folder") { NSWorkspace.shared.open(folder) }.revealOnKeyboardFocus()
                }
            }.disabled(transfers.busy)
            if transfer.state == "protection_failed" {
                Text("Do not open the downloaded files until you have checked them. Northstar could not apply macOS quarantine metadata.")
                    .font(.callout).foregroundStyle(Color.red)
            }
            if transfer.files.count > 1 {
                Text(transfer.files.prefix(3).map(\.name).joined(separator: " · ") + (transfer.files.count > 3 ? " · +\(transfer.files.count - 3) more" : ""))
                    .font(.caption).foregroundStyle(muted).lineLimit(2)
            }
        }.padding(.vertical, 8)
    }
    private func chooseFiles() {
        guard let recipient = selectedRecipient, let address = recipient.addresses.first,
              transfers.meshAvailable, !transfers.busy else { return }
        let panel = NSOpenPanel(); panel.canChooseFiles = true; panel.canChooseDirectories = true; panel.allowsMultipleSelection = true
        panel.prompt = "Send"; panel.message = "Choose files or folders to send through Meshnet."
        panel.begin { result in
            guard result == .OK else { return }
            guard transfers.meshAvailable, peers.contains(where: { $0.id == recipient.id && $0.addresses.first == address }) else {
                transfers.error = "The selected device is no longer available. Choose a device and try again."
                return
            }
            transfers.send(peer: address, paths: panel.urls.map(\.path))
        }
    }
    private func chooseAutomaticFolder() {
        let panel = NSOpenPanel(); panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.allowsMultipleSelection = false; panel.canCreateDirectories = true
        panel.prompt = "Choose folder"; panel.message = "Choose where permitted Meshnet devices can save files automatically."
        panel.begin { result in
            if result == .OK, let url = panel.url { automaticFolder = url; confirmingAutomatic = true }
        }
    }
    private func chooseDestination(_ transfer: FileTransfer) {
        let panel = NSOpenPanel(); panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.allowsMultipleSelection = false; panel.canCreateDirectories = true
        panel.prompt = "Save here"; panel.message = "Northstar creates a new folder here for this transfer."
        panel.begin { result in if result == .OK, let url = panel.url { transfers.accept(transfer, destination: url) } }
    }
    private func stateLabel(_ value: String) -> String {
        switch value {
        case "waiting": "Waiting for approval"
        case "waiting_for_device": "Waiting for device"
        case "protection_failed": "Downloaded; macOS protection could not be applied"
        default: value.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
    private func bytes(_ value: UInt64) -> String { ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .file) }
}
