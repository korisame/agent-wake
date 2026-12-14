// Vector artwork for the optional dashboard. Render each icon size at its
// target resolution so the ring and the pulse remain legible in small lists.
import AppKit

let folder = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
for base in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = base * scale
        let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: bitmap)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        let unit = CGFloat(size) / 1024
        context.cgContext.scaleBy(x: unit, y: unit)
        let tile = NSBezierPath(roundedRect: NSRect(x: 70, y: 70, width: 884, height: 884),
            xRadius: 208, yRadius: 208)
        // One solid scan line per pixel avoids noisy, very large dithered
        // gradients in the icon archive without adding an image dependency.
        let cg = context.cgContext
        cg.saveGState()
        tile.addClip()
        cg.setShouldAntialias(false)
        for row in 0..<size {
            let t = CGFloat(row) / CGFloat(size - 1)
            cg.setFillColor(red: 0.014 + 0.046 * t * t, green: 0.15 + 0.45 * t,
                blue: 0.17 + 0.33 * t, alpha: 1)
            cg.fill(CGRect(x: 0, y: CGFloat(row) / unit, width: 1024, height: 1 / unit))
        }
        cg.restoreGState()
        NSColor.white.withAlphaComponent(0.19).setStroke()
        tile.lineWidth = 3
        tile.stroke()

        let small = size <= 32
        let radius: CGFloat = 285
        let middle = NSPoint(x: 512, y: 512)
        NSColor(srgbRed: 0.93, green: 1, blue: 0.96, alpha: 1).setStroke()
        for (start, end) in [(small ? 30.0 : 25, small ? 150.0 : 155), (small ? 210.0 : 205, small ? 330.0 : 335)] {
            let ring = NSBezierPath()
            ring.appendArc(withCenter: middle,radius: radius,startAngle: start,endAngle: end)
            ring.lineWidth = small ? 84 : 68
            ring.lineCapStyle = .round
            ring.stroke()
        }
        let bolt = NSBezierPath()
        bolt.move(to: NSPoint(x: 190, y: 512))
        for (x, y) in [(360,512),(452,653),(567,355),(662,512),(834,512)] {
            bolt.line(to: NSPoint(x:x,y:y))
        }
        bolt.lineWidth = small ? 80 : 65
        bolt.lineCapStyle = .round
        bolt.lineJoinStyle = .round
        NSColor(srgbRed: 0.79, green: 0.99, blue: 0.54, alpha: 1).setStroke()
        bolt.stroke()
        NSGraphicsContext.restoreGraphicsState()
        let name = "icon_\(base)x\(base)" + (scale == 2 ? "@2x" : "") + ".png"
        try bitmap.representation(using: .png, properties: [:])!.write(to: folder.appendingPathComponent(name))
    }
}
