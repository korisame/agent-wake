import AppKit

// One layout for the table's visual headings and rows, including the narrow
// window size. Each row has a complete, independent accessibility label.
struct Columns {
    let title, state, time: NSRect
    init(_ size: NSSize) {
        let statusX = (size.width - 281).rounded()
        title = NSRect(x:10, y:0, width:statusX - 24, height:size.height)
        state = NSRect(x:statusX, y:0, width:136, height:size.height)
        time = NSRect(x:statusX+136,y:0,width:115,height:size.height)
    }
}

final class Headings: Canvas {
    var page = Page.active { didSet { needsDisplay = true } }
    override func draw(_ dirtyRect: NSRect) {
        let columns = Columns(bounds.size)
        let font = NSFont.systemFont(ofSize:10.5,weight:.semibold)
        Ink.text(L("ATTESA","WATCH"), columns.title, font:font, color:Ink.muted, spacing:0.6)
        Ink.text(L("STATO","STATUS"),columns.state,font:font,color:Ink.muted,spacing:0.6)
        let label: String
        switch page {
        case .active: label = L("SCADENZA","DEADLINE")
        case .history: label = L("DATA","WHEN")
        case .attention: label = L("AGGIORNATA","UPDATED")
        }
        Ink.text(label,columns.time,font:font,color:Ink.muted,align:.right,spacing:0.6)
        Ink.line.setFill()
        NSRect(x:0,y:bounds.height-1,width:bounds.width,height:1).fill()
    }
}

final class WatchTable: NSTableView {
    var openSelection: (() -> Void)?
    override func keyDown(with event: NSEvent) {
        if [36, 49, 76].contains(event.keyCode) && selectedRow >= 0 {
            openSelection?()
        } else {
            super.keyDown(with:event)
        }
    }
}

final class WatchRow: NSTableRowView {
    private var tracking: NSTrackingArea?
    private var over = false
    override var isSelected: Bool { didSet { needsDisplay = true } }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect:.zero,options:[.mouseEnteredAndExited,.activeInKeyWindow,.inVisibleRect],
                                  owner:self, userInfo:nil)
        addTrackingArea(area)
        tracking = area
    }
    override func mouseEntered(with event: NSEvent) { over = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { over = false; needsDisplay = true }
    override func drawBackground(in dirtyRect: NSRect) {
        if isSelected || over {
            Ink.round(bounds.insetBy(dx:0,dy:2),isSelected ? Ink.selection.withAlphaComponent(0.65) : Ink.hover,9)
        }
    }
    override func drawSelection(in dirtyRect: NSRect) {}
}

final class WatchCell: NSTableCellView {
    static let reuseID = NSUserInterfaceItemIdentifier("watch")
    private var title = ""
    private var subtitle = ""
    private var shortRoute = ""
    private var status: (text:String, tone:Tone) = ("",.gray)
    private var timeLabel = ""
    private var source = SourceGroup.other
    private var hasDeadline = false
    var open: (() -> Void)?
    override var isFlipped: Bool { true }
    override func viewDidChangeEffectiveAppearance() { super.viewDidChangeEffectiveAppearance(); needsDisplay = true }

    func configure(_ watch: Watch, page: Page, now: Int64) {
        title = watch.title
        subtitle = watch.subtitle
        shortRoute = watch.route
        status = watch.status(now)
        source = watch.group
        hasDeadline = page != .active || watch.until != nil
        switch page {
        case .history: timeLabel = CalendarText.format(watch.at)
        case .attention: timeLabel = CalendarText.format(watch.changed)
        case .active:
            timeLabel = watch.until == nil ? L("Senza limite","No deadline") : CalendarText.format(watch.until)
        }
        let line = [title, subtitle, status.text, timeLabel].joined(separator:", ")
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
        setAccessibilityLabel(line)
        toolTip = line
        needsDisplay = true
    }
    override func accessibilityPerformPress() -> Bool {
        guard let open else { return false }
        open()
        return true
    }

    override func draw(_ dirtyRect: NSRect) {
        let columns = Columns(bounds.size)
        let y = floor(bounds.midY)
        let tile = NSRect(x:10,y:y-18,width:36,height:36)
        let color = Ink.source(source)
        Ink.round(tile, color.withAlphaComponent(0.1),11)
        Ink.draw(Ink.symbol(source.symbol,size:16,color:color),in:tile.insetBy(dx:7.5,dy:7.5))
        let width = columns.title.width - 49
        Ink.text(title,NSRect(x:59,y:y-19,width:width,height:20),
                 font:.systemFont(ofSize:14,weight:.semibold),color:Ink.ink)
        let font = NSFont.systemFont(ofSize:12)
        let fits = (subtitle as NSString).size(withAttributes:[.font:font]).width < width - 2
        Ink.text(fits ? subtitle : shortRoute,NSRect(x:59,y:y+2,width:width,height:17),
                 font:font,color:Ink.secondary)
        Ink.pill(status.text,tone:status.tone,in:columns.state)
        Ink.text(timeLabel,columns.time,font:.monospacedDigitSystemFont(ofSize:12,weight:.regular),
                 color:hasDeadline ? Ink.ink : Ink.muted,align:.right)
        Ink.draw(Ink.symbol("chevron.right",size:11,color:Ink.muted,weight:.semibold),
                 in:NSRect(x:bounds.maxX-18,y:y-6,width:8,height:12))
        Ink.line.setFill()
        NSRect(x:10,y:bounds.maxY-1,width:bounds.width-20,height:1).fill()
    }
}

final class Detail: Canvas {
    private let id: String
    private let status: (text:String,tone:Tone)
    private let group: SourceGroup
    private let shortID: String
    private var copyButton: NSButton!
    var onStop: (() -> Void)?
    var onCheckIn: (() -> Void)?

    init(_ watch: Watch, now: Int64, allowStop: Bool = true) {
        id = watch.id
        shortID = watch.shortID
        group = watch.group
        status = watch.status(now)
        super.init(frame:NSRect(x:0,y:0,width:356,height:340))
        let title = label(watch.title,size:16,weight:.semibold)
        title.frame = NSRect(x:61,y:18,width:276,height:22)
        title.toolTip = watch.title
        let route = label(watch.route,size:12,color:Ink.secondary)
        route.frame = NSRect(x:61,y:40,width:276,height:17)

        var y: CGFloat = 106
        func field(_ key: String, _ value: String) {
            let name = label(key,size:12,color:Ink.secondary)
            name.frame = NSRect(x:20,y:y,width:126,height:18)
            let data = label(value,size:12.5,weight:.medium,alignment:.right)
            data.frame = NSRect(x:142,y:y,width:194,height:18)
            data.toolTip = value
            y += 25
        }
        field(L("Ciclo","Cycle"),watch.cycle)
        if watch.since > 0 {
            field(L("Osserva dal","Watching since"),CalendarText.format(watch.since,full:true))
        }
        field(L("Aggiornata","Updated"),CalendarText.format(watch.changed,full:true))
        if watch.action != nil {
            field(L("Registrata","Recorded"),CalendarText.format(watch.at,full:true))
        }
        if watch.until != nil || watch.live {
            field(L("Scadenza","Deadline"),watch.until == nil ? L("Senza limite","None") : CalendarText.format(watch.until,full:true))
        }
        if watch.skipped > 0 {
            field(L("Eventi filtrati","Filtered events"),String(watch.skipped))
        }
        if let note = watch.note(now) {
            let info = NSTextField(wrappingLabelWithString: note)
            info.font = .systemFont(ofSize:12)
            info.textColor = Ink.secondary
            info.preferredMaxLayoutWidth = 316
            let height = ceil(info.cell?.cellSize(forBounds:NSRect(x:0,y:0,width:316,height:200)).height ?? 40)
            info.frame = NSRect(x:20,y:y+8,width:316,height:height+1)
            addSubview(info)
            y += height + 16
        }

        if allowStop && watch.allowsCheckIn(now) {
            let button = NSButton(title:L("Chiedi una verifica…","Request a recheck…"),
                                  target:self,action:#selector(checkIn))
            button.bezelStyle = .rounded
            button.frame = NSRect(x:16,y:y,width:324,height:32)
            addSubview(button)
            y += 40
        }
        let identifier = label("ID  \(shortID)",size:12,color:Ink.secondary)
        identifier.font = .monospacedSystemFont(ofSize:12,weight:.medium)
        identifier.frame = NSRect(x:20,y:y+22,width:97,height:18)
        identifier.toolTip = watch.id
        if allowStop && watch.stoppable {
            let stop = NSButton(title:L("Ferma…","Stop…"),target:self,action:#selector(stopPending))
            stop.bezelStyle = .rounded
            stop.frame = NSRect(x:122,y:y+14,width:103,height:32)
            addSubview(stop)
        }
        copyButton = NSButton(title:L("Copia ID","Copy ID"),target:self,action:#selector(copyID))
        copyButton.bezelStyle = .rounded
        copyButton.frame = NSRect(x:227,y:y+14,width:112,height:32)
        addSubview(copyButton)
        frame.size.height = y + 60
    }
    required init?(coder:NSCoder) { nil }

    override func draw(_ dirtyRect: NSRect) {
        Ink.paper.setFill()
        bounds.fill()
        let color = Ink.source(group)
        Ink.round(NSRect(x:20,y:22,width:34,height:34),color.withAlphaComponent(0.10),9)
        Ink.draw(Ink.symbol(group.symbol,size:16,color:color),in:NSRect(x:27,y:29,width:20,height:20))
        Ink.pill(status.text,tone:status.tone,in:NSRect(x:20,y:67,width:165,height:24))
        Ink.line.setFill()
        NSRect(x:20,y:bounds.height-56,width:316,height:1).fill()
    }

    @objc private func stopPending() { onStop?() }
    @objc private func checkIn() { onCheckIn?() }

    @objc private func copyID() {
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        let ok = pasteboard.setString(id,forType:.string)
        copyButton.title = ok ? L("Copiato","Copied") : L("Riprova","Retry")
    }
}
