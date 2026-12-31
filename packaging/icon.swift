// Reproduce the blue branch mark from the prototype at macOS icon scales.
import AppKit

let folder = URL(fileURLWithPath: CommandLine.arguments[1])
for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = points * scale
        let pixels = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
                                      bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                      isPlanar: false, colorSpaceName: .deviceRGB,
                                      bytesPerRow: 0, bitsPerPixel: 0)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: pixels)
        let context = NSGraphicsContext.current!.cgContext
        context.scaleBy(x: CGFloat(size) / 1024, y: CGFloat(size) / 1024)
        let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824),
                                xRadius: 188, yRadius: 188)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -12), blur: 23,
                          color: NSColor(white: 0, alpha: 0.27).cgColor)
        NSColor.systemBlue.setFill()
        tile.fill()
        context.restoreGState()
        NSGradient(starting: NSColor(srgbRed: 0.19, green: 0.59, blue: 1, alpha: 1),
                   ending: NSColor(srgbRed: 0.04, green: 0.25, blue: 0.7, alpha: 1))!
            .draw(in: tile, angle: -90)
        let branch = NSBezierPath()
        branch.move(to: NSPoint(x: 351, y: 312))
        branch.line(to: NSPoint(x: 351, y: 701))
        branch.move(to: NSPoint(x: 351, y: 354))
        branch.curve(to: NSPoint(x: 678, y: 688), controlPoint1: NSPoint(x: 351, y: 595),
                     controlPoint2: NSPoint(x: 678, y: 433))
        NSColor.white.setStroke()
        branch.lineWidth = size > 32 ? 72 : 88
        branch.stroke()
        for (x, y) in [(351, 691), (351, 316), (678, 691)] {
            NSColor.white.setFill()
            NSBezierPath(ovalIn: NSRect(x: x - 104, y: y - 104, width: 208, height: 208)).fill()
            NSColor(srgbRed: 0.08, green: 0.39, blue: 0.84, alpha: 1).setFill()
            NSBezierPath(ovalIn: NSRect(x: x - 41, y: y - 41, width: 82, height: 82)).fill()
        }
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 2 ? "@2x" : ""
        let output = folder.appendingPathComponent("icon_\(points)x\(points)\(suffix).png")
        try pixels.representation(using: .png, properties: [:])!.write(to: output)
    }
}
