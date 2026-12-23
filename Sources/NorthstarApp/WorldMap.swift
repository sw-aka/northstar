import SwiftUI
import NorthstarCore

struct WorldMap: View, Equatable {
    private let model: AppModel
    private let countryCode: String?
    private let countries: [ServerCountry]
    private let disabled: Bool
    private let connected: Bool
    init(model: AppModel) {
        self.model = model
        countryCode = model.status?.vpn != "disconnected" ? model.status?.countryCode : nil
        countries = model.countries
        disabled = model.showsBusy || model.statusPending || model.status?.loggedIn != true
        connected = model.confirmedVPNConnected
    }
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.countryCode == rhs.countryCode && lhs.countries == rhs.countries && lhs.disabled == rhs.disabled && lhs.connected == rhs.connected
    }
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private static let land: [Path] = {
        guard let url = Bundle.module.url(forResource: "world", withExtension: "json"), let data = try? Data(contentsOf: url) else { return [] }
        let polygons = (try? JSONDecoder().decode([[[Double]]].self, from: data)) ?? []
        return polygons.map { polygon in
            Path { path in
                for (index, coordinate) in polygon.enumerated() where coordinate.count >= 2 {
                    let point = CGPoint(x: (coordinate[0] + 180) / 360, y: (85 - coordinate[1]) / 150)
                    if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
                }
                path.closeSubpath()
            }
        }
    }()
    private let pins: [(String, Double, Double)] = [("US",-98,39),("CA",-106,56),("BR",-51,-14),("GB",-2,54),("DE",10,51),("FR",2,46),("ES",-4,40),("SE",15,62),("JP",138,37),("SG",104,1),("AU",134,-25)]
    private func point(_ longitude: Double, _ latitude: Double, in size: CGSize) -> CGPoint {
        CGPoint(x: (longitude + 180) / 360 * size.width, y: (85 - latitude) / 150 * size.height)
    }
    var body: some View {
        GeometryReader { geometry in
            let mapSize = CGSize(width: geometry.size.width * 1.6, height: geometry.size.height * 0.72)
            let offset = CGPoint(x: -mapSize.width * 0.16, y: geometry.size.height * 0.34)
            ZStack(alignment: .topLeading) {
                pale
                Canvas { context, _ in
                    let transform = CGAffineTransform(a: mapSize.width, b: 0, c: 0, d: mapSize.height, tx: offset.x, ty: offset.y)
                    let fill = colorScheme == .dark ? Color(white: 0.20) : Color(red: 0.85, green: 0.89, blue: 0.94)
                    for polygon in Self.land {
                        let path = polygon.applying(transform)
                        context.fill(path, with: .color(fill))
                        context.stroke(path, with: .color(surface.opacity(0.65)), lineWidth: 0.8)
                    }
                }.accessibilityHidden(true)
                ForEach(pins, id: \.0) { pin in
                    let location = point(pin.1, pin.2, in: mapSize)
                    let country = countries.first { $0.code == pin.0 }
                    let selected = countryCode == pin.0
                    Button { model.connect(pin.0) } label: {
                        ZStack {
                            Circle().fill(blue.opacity(selected ? 0.17 : 0.08)).frame(width: selected ? 37 : 23, height: selected ? 37 : 23)
                            Circle().fill(selected && connected ? Color.green : blue).frame(width: selected ? 12 : 8, height: selected ? 12 : 8)
                                .overlay(Circle().stroke(.white, lineWidth: 2))
                        }.frame(width: 40, height: 40)
                    }.buttonStyle(.plain).position(x: location.x + offset.x, y: location.y + offset.y)
                        .disabled(disabled || country == nil)
                        .help("Connect to \(country?.name ?? pin.0)").accessibilityLabel("Connect to \(country?.name ?? pin.0)")
                        .animation(reduceMotion ? nil : .easeInOut(duration: 0.18), value: selected)
                }
            }.clipped()
        }
    }
}
