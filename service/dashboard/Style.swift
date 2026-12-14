import AppKit

enum Ink {
    static func pair(_ light: Int, _ dark: Int) -> NSColor {
        NSColor(name: nil) { appearance in
            let rgb = appearance.bestMatch(from: [.aqua,.darkAqua]) == .darkAqua ? dark : light
            return NSColor(srgbRed: CGFloat(rgb >> 16) / 255, green: CGFloat(rgb >> 8 & 255) / 255,
                blue: CGFloat(rgb & 255) / 255, alpha: 1)
        }
    }

    static let paper = pair(0xFFFFFF,0x1E2021)
    static let sidebar = pair(0xF4F6F6,0x191B1C)
    static let ink = pair(0x1B2628,0xF1F4F4)
    static let secondary = pair(0x5C696E,0xAFB9BC)
    static let muted = pair(0x657276,0xA7B1B6)
    static let line = pair(0xE3E9E9,0x34393B)
    static let selection = pair(0xD9EDE8,0x203E37)
    static let accent = pair(0x006756,0x82E5C5)
    static let hover = pair(0xECF1F0,0x282E2F)
    static let violet = pair(0x6553C9,0xB6AEFF)

    static func tone(_ tone: Tone) -> NSColor {
        switch tone {
        case .green: return pair(0x007452,0x75E2B5)
        case .orange: return pair(0x995307,0xFFC070)
        case .blue: return pair(0x175FA8,0x85C0FF)
        case .red: return pair(0xB03238,0xFF9599)
        case .gray: return secondary
        }
    }

    static func source(_ group: SourceGroup) -> NSColor {
        switch group {
        case .mail, .outlook, .telegram: return pair(0x1A68B4,0x88BEFF)
        case .instagram: return pair(0xAD3577,0xFFA6D4)
        case .beeper: return violet
        case .whatsapp: return tone(.green)
        case .process, .agents: return accent
        case .signal, .handoff: return pair(0xA0442C,0xFFA98E)
        case .files: return tone(.orange)
        default: return secondary
        }
    }

    static func round(_ rect: NSRect, _ color: NSColor, _ radius: CGFloat) {
        color.setFill()
        NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
    }

    static func dot(_ x: CGFloat, _ y: CGFloat, _ color: NSColor, _ size: CGFloat = 7) {
        color.setFill()
        NSBezierPath(ovalIn: NSRect(x:x, y:y, width:size, height:size)).fill()
    }

    static func symbol(_ name: String, size: CGFloat, color: NSColor, weight: NSFont.Weight = .medium) -> NSImage? {
        let config = NSImage.SymbolConfiguration(pointSize: size, weight: weight)
            .applying(.init(paletteColors: [color]))
        return NSImage(systemSymbolName:name, accessibilityDescription:nil)?.withSymbolConfiguration(config)
    }

    static func draw(_ image: NSImage?, in rect: NSRect) {
        guard let image, image.size.width > 0, image.size.height > 0 else { return }
        let scale = min(rect.width/image.size.width, rect.height/image.size.height)
        let width = (image.size.width*scale).rounded()
        let height = (image.size.height*scale).rounded()
        let origin = NSPoint(x: (rect.midX-width/2).rounded(), y: (rect.midY-height/2).rounded())
        image.draw(in: NSRect(origin: origin, size: NSSize(width: width, height: height)),
            from:.zero, operation:.sourceOver, fraction:1, respectFlipped:true, hints:nil)
    }

    static func text(_ value: String, _ rect: NSRect, font: NSFont, color: NSColor,
                     align: NSTextAlignment = .left, spacing: CGFloat = 0) {
        let style = NSMutableParagraphStyle()
        style.alignment = align
        style.lineBreakMode = .byTruncatingTail
        let height = ceil(font.ascender - font.descender + font.leading)
        let target = NSRect(x:rect.minX, y:floor(rect.midY-height/2), width:max(0,rect.width), height:height+1)
        (value as NSString).draw(in:target,withAttributes:[
            .font: font,.foregroundColor:color,.paragraphStyle:style,.kern:spacing
        ])
    }

    static func pill(_ text: String, tone: Tone, in box: NSRect) {
        let font = NSFont.systemFont(ofSize:12, weight:.medium)
        let width = min(box.width, ceil((text as NSString).size(withAttributes:[.font:font]).width) + 30)
        let badge = NSRect(x:box.minX, y:floor(box.midY)-12, width:width, height:24)
        let color = Ink.tone(tone)
        round(badge, color.withAlphaComponent(0.095),12)
        dot(box.minX+9, floor(box.midY)-3, color, 6)
        Ink.text(text, NSRect(x:box.minX+20, y:badge.minY, width:width-27, height:24),font:font,color:color)
    }
}

class Canvas: NSView {
    override var isFlipped: Bool { true }
    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        needsDisplay = true
    }
}

extension NSView {
    func label(_ value: String, size: CGFloat, weight: NSFont.Weight = .regular,
               color: NSColor = Ink.ink, alignment: NSTextAlignment = .left) -> NSTextField {
        let label = NSTextField(labelWithString: value)
        label.font = .systemFont(ofSize:size,weight:weight)
        label.textColor = color
        label.alignment = alignment
        label.lineBreakMode = .byTruncatingTail
        label.maximumNumberOfLines = 1
        addSubview(label)
        return label
    }
}

// Native buttons keep keyboard navigation, focus rings and VoiceOver actions.
final class NavigationButton: NSButton {
    let symbol: String
    let caption: String
    var marked = false { didSet { needsDisplay = true } }
    var count: Int? {
        didSet {
            setAccessibilityValue(count.map { String($0) } ?? "")
            needsDisplay = true
        }
    }
    private var hover = false
    private var tracking: NSTrackingArea?
    override var isFlipped: Bool { true }

    init(_ caption: String, symbol: String, target: AnyObject, action: Selector) {
        self.caption = caption
        self.symbol = symbol
        super.init(frame: .zero)
        title = ""
        isBordered = false
        self.target = target
        self.action = action
        setAccessibilityLabel(caption)
        focusRingType = .exterior
    }
    required init?(coder: NSCoder) { nil }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect:.zero,options:[.mouseEnteredAndExited,.activeInKeyWindow,.inVisibleRect],
                                  owner:self, userInfo:nil)
        addTrackingArea(area)
        tracking = area
    }
    override func mouseEntered(with event: NSEvent) { hover = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hover = false; needsDisplay = true }
    override func viewDidChangeEffectiveAppearance() { super.viewDidChangeEffectiveAppearance(); needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        let strong = marked || isHighlighted
        if strong || hover { Ink.round(bounds, strong ? Ink.selection : Ink.hover,9) }
        let color = strong ? Ink.accent : Ink.ink
        Ink.draw(Ink.symbol(symbol,size:15,color:strong ? Ink.accent : Ink.secondary),
                 in:NSRect(x:12,y:bounds.midY-9,width:18,height:18))
        let inset: CGFloat = count == nil ? 8 : 41
        let textRect = NSRect(x:40,y:0,width:bounds.width-40-inset,height:bounds.height)
        Ink.text(caption,textRect,font:.systemFont(ofSize:13,weight:strong ? .semibold : .medium),color:color)
        if let count {
            let badge = NSRect(x:bounds.maxX-41,y:bounds.midY-10,width:32,height:20)
            Ink.text(String(count),badge,font:.monospacedDigitSystemFont(ofSize:12,weight:.medium),
                     color:strong ? Ink.accent : Ink.secondary, align:.center)
        }
    }
}

final class ToolButton: NSButton {
    init(_ name: String, _ help: String, target: AnyObject, action: Selector) {
        super.init(frame:.zero)
        imagePosition = .imageOnly
        title = ""
        bezelStyle = .accessoryBarAction
        isBordered = true
        showsBorderOnlyWhileMouseInside = true
        self.target = target
        self.action = action
        configure(name, help)
    }
    required init?(coder: NSCoder) { nil }
    func configure(_ name: String, _ help: String) {
        image = NSImage(systemSymbolName:name,accessibilityDescription:help)?
            .withSymbolConfiguration(.init(pointSize:15, weight:.regular))
        contentTintColor = Ink.secondary
        setAccessibilityLabel(help)
        toolTip = help
    }
}
