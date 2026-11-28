import SwiftUI
import NorthstarCore

struct OverviewView: View {
    @ObservedObject var model: AppModel
    @State private var showingDetails = false
    private var recent: [RecentCountry] { Array((model.status?.recentCountries ?? []).prefix(3)) }

    var body: some View {
        GeometryReader { geometry in
            // Leave room for both action labels after card and page padding,
            // even when macOS restores a wider sidebar.
            let stackedCards = geometry.size.width < 680
            let cardLayout = stackedCards
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 16))
                : AnyLayout(HStackLayout(alignment: .top, spacing: 16))
            ScrollView {
                VStack(alignment: .leading, spacing: 30) {
                    header
                    cardLayout {
                        vpnCard(compact: geometry.size.width < 820).frame(maxWidth: .infinity)
                        meshCard(compact: geometry.size.width < 820)
                            .frame(width: stackedCards ? nil : max(260, min(352, (geometry.size.width - 72) * 0.40)))
                            .frame(maxWidth: stackedCards ? .infinity : nil)
                    }
                    recentLocations
                    footer
                }
                .padding(.horizontal, 30).padding(.top, 20).padding(.bottom, 28)
                .frame(maxWidth: 1050).frame(maxWidth: .infinity)
            }
        }
        .foregroundStyle(StudioTheme.text)
        .sheet(isPresented: $showingDetails) { connectionDetails }
    }

    private var header: some View {
        HStack(alignment: .center) {
            VStack(alignment: .leading, spacing: 8) {
                Text("Your connections").font(.system(size: 31, weight: .regular)).tracking(-0.6)
                Text("VPN and Meshnet, in one place.").font(.callout).foregroundStyle(StudioTheme.secondary)
            }
            Spacer(minLength: 16)
            Button { model.page = .locations } label: {
                Label("Find a location", systemImage: "magnifyingglass").font(.callout)
            }.secondaryAction().controlSize(.large)
                .accessibilityIdentifier("overview-find-location")
        }
    }

    private func vpnCard(compact: Bool) -> some View {
        StudioCard {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text(model.meshRouteRequested ? "Internet routing" : "VPN").font(.headline)
                        .foregroundStyle(StudioTheme.secondary)
                    Spacer(minLength: 12)
                    Label(model.updatingStatus ? "Updating" : model.connectionDisplayLabel, systemImage: model.confirmedVPNConnected || model.confirmedMeshRouting ? "circle.fill" : "circle")
                        .font(.caption).foregroundStyle(model.confirmedVPNConnected || model.confirmedMeshRouting ? Color.green : StudioTheme.secondary)
                        .lineLimit(2).multilineTextAlignment(.trailing)
                }
                ZStack(alignment: .bottomTrailing) {
                    destinationArtwork
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 8) {
                            if showsDestination, let country = model.countries.first(where: { $0.code == model.status?.countryCode }) {
                                Text(country.flag).font(.title3).accessibilityHidden(true)
                            }
                            Text(destinationSubtitle).font(.callout).foregroundStyle(StudioTheme.secondary)
                                .lineLimit(2)
                        }
                        Text(destinationTitle).font(.system(size: 39, weight: .regular)).tracking(-0.7)
                            .lineLimit(2).minimumScaleFactor(0.75)
                        connectionSummaryLabel.font(.caption).foregroundStyle(StudioTheme.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(minHeight: 157).padding(.top, 28).padding(.bottom, 15)
                Divider().overlay(StudioTheme.border)
                Group {
                    if compact {
                        VStack(alignment: .leading, spacing: 12) {
                            HStack(spacing: 10) { connectionActions }
                            detailsButton
                        }
                    } else {
                        HStack(spacing: 10) { connectionActions; Spacer(minLength: 6); detailsButton }
                    }
                }.padding(.top, 22)
                if model.status?.firewall?.mode == "strict" {
                    Text("Pausing leaves internet access blocked.").font(.caption).foregroundStyle(StudioTheme.secondary).padding(.top, 10)
                }
            }.frame(height: (compact ? 350 : 280) + (model.status?.firewall?.mode == "strict" ? 24 : 0), alignment: .top)
        }.accessibilityIdentifier("overview-vpn-card")
    }

    @ViewBuilder private var destinationArtwork: some View {
        if showsDestination && model.status?.city?.localizedCaseInsensitiveCompare("London") == .orderedSame {
            LondonArchitecture().stroke(StudioTheme.illustration, style: StrokeStyle(lineWidth: 1.5, lineCap: .round))
                .frame(width: 174, height: 133).opacity(0.8).accessibilityHidden(true)
        } else {
            Image(systemName: model.meshRouteRequested ? "point.3.connected.trianglepath.dotted" : "globe.europe.africa")
                .font(.system(size: 110, weight: .ultraLight)).foregroundStyle(StudioTheme.illustration)
                .opacity(0.7).accessibilityHidden(true)
        }
    }

    // A destination identifies the current/last endpoint, not its protection
    // state. Keep it steady during commands; the badge remains unconfirmed.
    private var showsDestination: Bool {
        !model.meshRouteRequested && model.status?.country != nil &&
        (model.confirmedVPNConnected || model.updatingStatus || model.status?.vpn == "paused")
    }
    private var destinationTitle: String {
        if showsDestination { return model.status?.city ?? model.status?.country ?? "VPN" }
        if model.meshRouteRequested && model.updatingStatus { return model.status?.meshRouting?.exitName ?? "Meshnet device" }
        if model.statusPending { return "Checking connection" }
        if model.meshRouteRequested { return model.status?.meshRouting?.exitName ?? "Meshnet device" }
        if model.confirmedVPNConnected { return model.status?.city ?? model.status?.country ?? "Connected" }
        if !model.serviceAvailable { return "Welcome to Northstar" }
        if model.authenticationRequired { return "Sign in again" }
        if model.status?.loggedIn != true { return "Let’s get connected" }
        if model.status?.vpn == "paused" { return "VPN paused" }
        if model.vpnActive { return model.status?.country ?? "Connecting" }
        return "Ready when you are"
    }
    private var destinationSubtitle: String {
        if showsDestination { return model.status?.country ?? "VPN" }
        if model.meshRouteRequested && model.updatingStatus { return "Through your Meshnet device" }
        if model.statusPending { return "Waiting for the service" }
        if model.meshRouteRequested { return "Through your Meshnet device" }
        if model.confirmedVPNConnected { return model.status?.country ?? "VPN" }
        return model.status?.preferences?.quickConnectLocation?.label ?? "Quick connect"
    }
    @ViewBuilder private var connectionSummaryLabel: some View {
        // Only this label needs time-driven updates. Hidden windows have no
        // active timeline, and elapsed minutes do not invalidate the page.
        if model.windowVisible && model.confirmedVPNConnected && !model.updatingStatus {
            TimelineView(.everyMinute) { context in
                Text(connectionSummary(at: context.date))
            }
        } else {
            Text(connectionSummary(at: Date()))
        }
    }
    private func connectionSummary(at date: Date) -> String {
        if model.updatingStatus { return "Updating connection status…" }
        guard model.confirmedVPNConnected else { return model.connectionDetail }
        if let since = model.status?.connectedSince {
            let minutes = max(0, Int(date.timeIntervalSince1970 - Double(since)) / 60)
            let duration = minutes == 0 ? "Just connected" : minutes < 60 ? "\(minutes) min connected" : "\(minutes / 60) hr \(minutes % 60) min connected"
            return "\(model.protocolLabel) · \(duration)"
        }
        return model.protocolLabel
    }

    @ViewBuilder private var connectionActions: some View {
        if !model.statusPending && (!model.serviceAvailable || model.status?.loggedIn != true) {
            Button(model.authenticationRequired ? "Sign In Again…" : model.serviceAvailable ? "Sign In…" : "Set Up Northstar…") { model.page = .account }
                .primaryAction().controlSize(.large)
        } else {
            Button {
                if model.meshRouteRequested { model.perform(ServiceRequest("mesh_route")) }
                else { model.toggleVPN() }
            } label: {
                Label(model.meshRouteRequested ? "Stop Routing" : model.status?.vpn == "paused" ? "Resume VPN" : model.vpnActive ? "Disconnect" : "Quick Connect",
                      systemImage: model.meshRouteRequested || model.vpnActive ? "power" : "bolt.fill")
                    .padding(.horizontal, 6)
            }.primaryAction().controlSize(.large)
                .disabled(model.busy || !model.serviceAvailable || model.status?.loggedIn != true)
                .keyboardShortcut("k", modifiers: [.command]).accessibilityIdentifier("vpn-connect-toggle")
            if model.status?.loggedIn == true {
                ActionMenu("Pause", systemImage: "pause.fill", accessibilityLabel: "Pause VPN", actions:
                    [5, 15, 60].map { minutes in
                        MenuAction("pause-\(minutes)", title: "Pause for \(minutes) minutes") {
                            model.perform(ServiceRequest("pause", seconds: UInt64(minutes * 60)))
                        }
                    })
                    .disabled(model.busy || !model.confirmedVPNConnected)
                    .accessibilityLabel("Pause VPN")
            }
        }
    }
    private var detailsButton: some View {
        Button { showingDetails = true } label: { HStack(spacing: 4) { Text("Details"); Image(systemName: "chevron.right").font(.caption) } }
            .buttonStyle(.borderless).font(.callout).foregroundStyle(StudioTheme.secondary)
            .accessibilityIdentifier("overview-connection-details")
    }

    private func meshCard(compact: Bool) -> some View {
        StudioCard {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Label("Meshnet", systemImage: "point.3.connected.trianglepath.dotted").font(.headline).foregroundStyle(StudioTheme.secondary)
                    Spacer()
                    Toggle("Meshnet", isOn: Binding(get: { model.status?.meshRequested == true }, set: { model.perform(ServiceRequest("meshnet", enabled: $0)) }))
                        .labelsHidden().toggleStyle(.switch).tint(.green)
                        .disabled(model.busy || model.status?.loggedIn != true || !model.serviceAvailable)
                        .accessibilityLabel("Enable Meshnet").accessibilityIdentifier("overview-meshnet-toggle")
                }
                Text(meshSummary).font(.caption).foregroundStyle(StudioTheme.secondary).padding(.top, 14).padding(.bottom, 12)
                if let peers = model.status?.peers, !peers.isEmpty {
                    VStack(spacing: 12) {
                        ForEach(Array(peers.prefix(3))) { peer in
                            HStack(spacing: 12) {
                                Image(systemName: meshDeviceSymbol(os: peer.os))
                                    .foregroundStyle(StudioTheme.secondary).frame(width: 34, height: 34)
                                    .background(StudioTheme.subtle, in: RoundedRectangle(cornerRadius: 10))
                                    .accessibilityHidden(true)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(peer.name).font(.callout).lineLimit(1).truncationMode(.middle).help(peer.name)
                                    Text(model.updatingStatus ? "Updating…" : model.statusPending ? "Status unavailable" : model.confirmedMeshEnabled ? peer.connectionLabel : "Meshnet unavailable")
                                        .font(.caption2).foregroundStyle(StudioTheme.secondary).lineLimit(1)
                                }
                                Spacer(minLength: 0)
                                Circle().fill(model.confirmedMeshEnabled && peer.state == "connected" ? Color.green : StudioTheme.secondary)
                                    .frame(width: 6, height: 6).accessibilityHidden(true)
                            }.frame(height: 40)
                        }
                    }
                } else {
                    VStack(alignment: .leading, spacing: 8) {
                        Image(systemName: "desktopcomputer.and.macbook").font(.system(size: 30, weight: .light)).foregroundStyle(StudioTheme.illustration)
                        Text(model.authenticationRequired ? "Your devices are saved. Sign in again to reconnect." : model.status?.meshRequested == true ? "Your linked devices will appear here." : "Turn on Meshnet to reach your devices.")
                            .font(.callout).foregroundStyle(StudioTheme.secondary).fixedSize(horizontal: false, vertical: true)
                    }.padding(.vertical, 15)
                }
                Spacer(minLength: 18)
                Divider().overlay(StudioTheme.border)
                Button { model.page = .meshnet } label: {
                    HStack { Text("Manage devices & permissions"); Spacer(minLength: 4); Image(systemName: "chevron.right").font(.caption) }
                        .font(.callout).padding(.top, 18)
                }.buttonStyle(.borderless).accessibilityIdentifier("overview-manage-devices")
            }.frame(height: (compact ? 350 : 280) + (model.status?.firewall?.mode == "strict" ? 24 : 0), alignment: .top)
        }
    }
    private var meshSummary: String {
        if model.updatingStatus { return "Updating devices…" }
        guard !model.statusPending else { return "Status unavailable" }
        guard model.confirmedMeshEnabled else { return model.meshDisplayLabel }
        let count = model.status?.peers.filter { $0.state == "connected" }.count ?? 0
        let total = model.status?.peers.count ?? 0
        if count != total || total > 3 { return "\(count) of \(total) devices connected" }
        return "\(count) \(count == 1 ? "device" : "devices") connected"
    }

    private var recentLocations: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack {
                Text("Pick up where you left off").font(.title3).fontWeight(.medium)
                Spacer()
                Button { model.page = .locations } label: { HStack(spacing: 6) { Text("All locations"); Image(systemName: "arrow.right") } }
                    .buttonStyle(.borderless).font(.callout).accessibilityIdentifier("overview-all-locations")
            }
            if recent.isEmpty {
                HStack(spacing: 14) {
                    Image(systemName: "globe").font(.title2).foregroundStyle(StudioTheme.secondary)
                    Text("Your recent countries will appear here after you connect.").font(.callout).foregroundStyle(StudioTheme.secondary)
                    Spacer()
                }.padding(20).frame(maxWidth: .infinity, alignment: .leading)
                    .background(StudioTheme.surface, in: RoundedRectangle(cornerRadius: 17))
            } else {
                HStack(spacing: 16) {
                    ForEach(recent) { country in
                        Button { model.connect(country.code) } label: {
                            VStack(alignment: .leading, spacing: 9) {
                                HStack {
                                    Text(country.flag).font(.title3).accessibilityHidden(true)
                                    Spacer()
                                    Image(systemName: "chevron.right").font(.caption).foregroundStyle(StudioTheme.secondary)
                                }
                                Text(country.name).font(.callout).fontWeight(.medium).lineLimit(1).minimumScaleFactor(0.8)
                                Text(model.confirmedVPNConnected && model.status?.countryCode == country.code ? "Connected" : "Connect again")
                                    .font(.caption2).foregroundStyle(StudioTheme.secondary)
                            }.padding(18).frame(maxWidth: .infinity, alignment: .leading)
                                .background(StudioTheme.surface, in: RoundedRectangle(cornerRadius: 17))
                                .overlay(RoundedRectangle(cornerRadius: 17).strokeBorder(StudioTheme.border))
                                .contentShape(RoundedRectangle(cornerRadius: 17))
                        }.buttonStyle(.plain).help("Connect to \(country.name)")
                            .disabled(model.busy || !model.serviceAvailable || model.status?.loggedIn != true)
                            .accessibilityLabel("Connect to \(country.name)").accessibilityIdentifier("overview-recent-\(country.code)")
                    }
                }
            }
        }
    }

    private var footer: some View {
        HStack(alignment: .top, spacing: 20) {
            Label(model.status?.preferences?.autoConnectVpn == true ? "Auto-connect · \(model.status?.preferences?.autoConnectLocation?.label ?? "Last selected country")" : "Auto-connect off", systemImage: "power")
                .font(.caption).foregroundStyle(StudioTheme.secondary)
            Spacer()
            ProtectionStatusView(model: model)
        }
    }

    private var connectionDetails: some View {
        VStack(spacing: 0) {
            HStack { Text("Connection Details").font(.title2).fontWeight(.semibold); Spacer(); Button("Done") { showingDetails = false }.keyboardShortcut(.cancelAction) }.padding(24)
            Form {
                Section("Connection") {
                    LabeledContent("Status", value: model.connectionDisplayLabel)
                    LabeledContent("Location", value: model.confirmedMeshRouting ? "Meshnet" : model.status?.country ?? "Not connected")
                    if let city = model.status?.city { LabeledContent("City", value: city) }
                    if let server = model.status?.server { LabeledContent("Server") { Text(server).textSelection(.enabled) } }
                    LabeledContent("Protocol", value: model.protocolLabel)
                    if let stats = model.status?.statistics, model.confirmedVPNConnected {
                        LabeledContent("Downloaded", value: ByteCountFormatter.string(fromByteCount: Int64(clamping: stats.sessionReceivedBytes), countStyle: .file))
                        LabeledContent("Uploaded", value: ByteCountFormatter.string(fromByteCount: Int64(clamping: stats.sessionSentBytes), countStyle: .file))
                    }
                }
                Section("Protection") {
                    ProtectionStatusView(model: model)
                    Button("Open Settings…") { showingDetails = false; model.page = .settings }
                }
            }.formStyle(.grouped)
        }.frame(width: 520, height: 450)
    }
}
