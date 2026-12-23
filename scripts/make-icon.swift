import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = points * scale
        let context = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.scaleBy(x: CGFloat(size) / 1024, y: CGFloat(size) / 1024)
        context.addPath(CGPath(roundedRect: CGRect(x: 75, y: 75, width: 874, height: 874), cornerWidth: 190, cornerHeight: 190, transform: nil))
        context.clip()
        // The app's purple with the north star from the menu bar.
        let colors = [CGColor(red: 0.58, green: 0.51, blue: 0.78, alpha: 1), CGColor(red: 0.27, green: 0.22, blue: 0.43, alpha: 1)] as CFArray
        let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1])!
        context.drawLinearGradient(gradient, start: CGPoint(x: 512, y: 949), end: CGPoint(x: 512, y: 75), options: [])
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        for index in 0..<8 {
            let distance = index.isMultiple(of: 2) ? 330.0 : 330 * 0.28 * 2.0.squareRoot()
            let angle = Double(index) * .pi / 4
            let point = CGPoint(x: 512 + distance * sin(angle), y: 512 + distance * cos(angle))
            if index == 0 { context.move(to: point) } else { context.addLine(to: point) }
        }
        context.closePath()
        context.fillPath()
        let name = "icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"
        let destination = CGImageDestinationCreateWithURL(directory.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString, 1, nil)!
        CGImageDestinationAddImage(destination, context.makeImage()!, nil)
        guard CGImageDestinationFinalize(destination) else { fatalError("Icon write failed") }
    }
}
