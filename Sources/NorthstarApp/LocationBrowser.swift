import SwiftUI
import NorthstarCore

struct LocationBrowser: View {
    @ObservedObject var model: AppModel
    let country: ServerCountry
    @Environment(\.dismiss) private var dismiss
    @State private var cities: [ServerCity] = []
    @State private var citiesLoaded = false
    @State private var servers: [VPNServer] = []
    @State private var selectedCity: UInt64?
    @State private var search = ""
    @State private var loading = false
    @State private var error: String?
    @FocusState private var focusedServer: String?
    private var visibleServers: [VPNServer] {
        servers.filter { search.isEmpty || $0.hostname.localizedCaseInsensitiveContains(search) || $0.cityName?.localizedCaseInsensitiveContains(search) == true }
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("\(country.flag)  \(country.name)").font(.title2.weight(.semibold))
                Spacer()
                Button("Done") { dismiss() }.buttonStyle(.bordered).keyboardShortcut(.cancelAction)
            }.padding(20)
            HStack(spacing: 16) {
                HStack(alignment: .center, spacing: 12) {
                    Text("City")
                    Spacer(minLength: 0)
                    ChoiceMenu("City", value: cities.first { $0.id == selectedCity }?.name ?? "All cities", selection: $selectedCity,
                               options: [MenuChoice<UInt64?>(title: "All cities", value: nil)] + cities.map { MenuChoice(title: $0.name, value: Optional($0.id)) })
                        .disabled(loading).accessibilityIdentifier("server-city")
                }
                Button("Connect to best available") {
                    model.perform(ServiceRequest("connect", country: country.code, city: selectedCity)); dismiss()
                }.prominentAction().disabled(!canConnect || loading)
            }.padding(.horizontal, 20).padding(.bottom, 16)
            HStack {
                TextField("Search server or city", text: $search)
                    .textFieldStyle(.roundedBorder).accessibilityLabel("Search server or city")
            }.padding(.horizontal, 20).padding(.bottom, 12)
            if let error {
                HStack {
                    Label(error, systemImage: "exclamationmark.circle").foregroundStyle(.red)
                    Spacer()
                    Button("Retry") { Task { await load() } }.buttonStyle(.bordered)
                }.padding(.horizontal, 20).padding(.bottom, 12)
            }
            if loading {
                ProgressView("Loading servers…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollViewReader { proxy in
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(visibleServers) { server in
                                HStack(spacing: 12) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(server.hostname).font(.body.monospaced())
                                        if let city = server.cityName {
                                            Text(city).font(.subheadline).foregroundStyle(StudioTheme.secondary)
                                        }
                                    }
                                    Spacer()
                                    Text("\(server.load)% load").font(.subheadline).foregroundStyle(StudioTheme.secondary)
                                    Button("Connect") {
                                        model.perform(ServiceRequest("connect", country: country.code, server: server.hostname)); dismiss()
                                    }.buttonStyle(.bordered).disabled(!canConnect)
                                        .accessibilityLabel("Connect to \(server.hostname), \(server.load) percent load")
                                        .focused($focusedServer, equals: server.id)
                                }.padding(.vertical, 8)
                                    .accessibilityElement(children: .contain)
                                    .id(server.id)
                                Divider()
                            }
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                    }.focusSection()
                        .onChange(of: focusedServer) { _, server in
                            if let server { proxy.scrollTo(server) }
                        }
                        .overlay {
                            if visibleServers.isEmpty {
                                if error != nil {
                                    ContentUnavailableView("Servers unavailable", systemImage: "network.slash",
                                                           description: Text("Retry to load servers for this location."))
                                } else if search.isEmpty {
                                    ContentUnavailableView("No servers available", systemImage: "server.rack",
                                                           description: Text("Try another city or country."))
                                } else {
                                    ContentUnavailableView.search(text: search)
                                }
                            }
                        }
                }
            }
        }.frame(width: 640, height: 560)
            .task { await load() }
            .onChange(of: selectedCity) { _, _ in Task { await load() } }
    }
    private var canConnect: Bool {
        !model.showsBusy && !model.stopping && model.serviceAvailable && model.status?.loggedIn == true
    }
    @MainActor private func load() async {
        guard !loading && !model.stopping && !Task.isCancelled else { return }
        loading = true; error = nil
        // Old results belong to the previous city. Never make them actionable
        // under a new selection when the replacement request fails.
        servers = []
        defer { loading = false }
        let client = model.client, code = country.code, city = selectedCity
        do {
            let response = try await Task.detached { try client.send(ServiceRequest("servers", country: code, city: city)) }.value
            guard !Task.isCancelled && !model.stopping else { return }
            servers = response.servers ?? []
            if !citiesLoaded {
                let response = try await Task.detached { try client.send(ServiceRequest("cities", country: code)) }.value
                if !Task.isCancelled && !model.stopping {
                    cities = response.cities ?? []
                    citiesLoaded = true
                }
            }
        } catch {
            if !Task.isCancelled && !model.stopping {
                servers = []
                self.error = error.localizedDescription
            }
        }
    }
}
