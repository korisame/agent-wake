// Build the report's pulse mark over the standard outline of an envelope.
// AppKit produces each target size directly, including both Retina variants.
import AppKit
let directory = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
for base in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let w = base * scale
        let image = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: w, pixelsHigh: w, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let context = NSGraphicsContext(bitmapImageRep: image)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = context
        context.cgContext.scaleBy(x: CGFloat(w)/1024, y: CGFloat(w)/1024)
        let squircle = NSBezierPath(roundedRect: NSRect(x: 70, y: 70, width: 884, height: 884), xRadius: 222, yRadius: 222)
        NSGradient(starting: NSColor(srgbRed: 0.02, green: 0.49, blue: 0.41, alpha: 1), ending: NSColor(srgbRed: 0.035, green: 0.18, blue: 0.18, alpha: 1))!.draw(in: squircle, angle: -72)
        NSColor(srgbRed: 0.94, green: 1, blue: 0.92, alpha: 1).setStroke()
        let box = NSBezierPath(roundedRect: NSRect(x: 222,y: 324,width: 580,height: 376), xRadius: 64,yRadius: 64)
        box.lineWidth = w <= 32 ? 57 : 43
        box.stroke()
        func path(_ coords: [(Int, Int)], width: CGFloat) {
            let line = NSBezierPath()
            for (idx, pair) in coords.enumerated() {
                let p = NSPoint(x:pair.0,y:pair.1)
                if idx == 0 {line.move(to:p)} else {line.line(to:p)}
            }
            line.lineWidth = width
            line.lineCapStyle = .round
            line.lineJoinStyle = .round
            line.stroke()
        }
        path([(248,659),(512,489),(776,659)],width:box.lineWidth)
        if w >= 32 {
            let pulse = [(378,324),(450,324),(493,412),(548,236),(591,324),(662,324)]
            NSColor(srgbRed:0.04, green:0.28, blue:0.25, alpha:1).setStroke()
            path(pulse,width:88)
            NSColor(srgbRed:0.79, green:0.99, blue:0.54, alpha:1).setStroke()
            path(pulse,width:44)
        }
        NSGraphicsContext.restoreGraphicsState()
        let name = "icon_\(base)x\(base)" + (scale == 2 ? "@2x" : "") + ".png"
        try image.representation(using: .png, properties: [:])!.write(to: directory.appendingPathComponent(name))
    }
}
