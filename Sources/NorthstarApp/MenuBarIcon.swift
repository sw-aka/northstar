import AppKit

/// The north star in the menu bar. It is filled while the VPN is on and an
/// outline while it is off. Four dots around it show that Meshnet is on.
struct MenuBarIcon: Equatable {
    var vpnOn = false
    var meshnetOn = false

    var accessibilityDescription: String {
        "Northstar, VPN \(vpnOn ? "on" : "off"), Meshnet \(meshnetOn ? "on" : "off")"
    }

    /// A template image, so macOS colors it for light, dark and selected menu bars.
    var image: NSImage {
        let icon = self
        let image = NSImage(size: NSSize(width: 18, height: 18), flipped: false) { _ in
            NSColor.black.set()
            icon.draw()
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = accessibilityDescription
        return image
    }

    private func draw() {
        if vpnOn {
            let star = Self.star(radius: 7.7)
            star.fill()
            // Rounds the points like those of the outline.
            star.strokeWithWidth(0.8)
        } else {
            Self.star(radius: 7.4).strokeWithWidth(1.4)
        }
        if meshnetOn { Self.dots.fill() }
    }

    private static let center = NSPoint(x: 9, y: 9)

    private static func star(radius: CGFloat) -> NSBezierPath {
        let path = NSBezierPath()
        for index in 0..<8 {
            // The inner corners sit on the diagonals, 0.28 of the radius out on each axis.
            let distance = index.isMultiple(of: 2) ? radius : radius * 0.28 * 2.squareRoot()
            let angle = CGFloat(index) * .pi / 4
            let point = NSPoint(x: center.x + distance * sin(angle), y: center.y + distance * cos(angle))
            if index == 0 { path.move(to: point) } else { path.line(to: point) }
        }
        path.close()
        return path
    }

    /// One dot between each pair of points.
    private static var dots: NSBezierPath {
        let path = NSBezierPath()
        let radius: CGFloat = 1.25
        for x in [3.3, 14.7] {
            for y in [3.3, 14.7] {
                path.appendOval(in: NSRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2))
            }
        }
        return path
    }
}

private extension NSBezierPath {
    func strokeWithWidth(_ width: CGFloat) {
        lineWidth = width
        lineJoinStyle = .round
        stroke()
    }
}
