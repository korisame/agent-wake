import AppKit

final class Dashboard: Canvas, NSTableViewDataSource, NSTableViewDelegate, NSSearchFieldDelegate {
    static let initialSize = NSSize(width: 968, height: 664)
    static let minimumSize = NSSize(width: 800, height: 506)
    private static let rail: CGFloat = 205

    var onRefresh: (() -> Void)?
    var onPrivacy: (() -> Void)?
    var onMenuBar: ((Bool) -> Void)?
    var onSettings: ((NSButton) -> Void)?
    var onStop: ((Watch) -> Void)?
    var onCheckIn: ((Watch) -> Void)?
    private var namesVisible = false

    private let icon: NSImage?
    private let heading = Headings()
    private let filters = Canvas()
    private let filterScroll = NSScrollView()
    private let scroll = NSScrollView()
    private let table = WatchTable()
    private let search = NSSearchField()
    private let menuBar = NSSwitch()
    private let detail = NSPopover()
    private var nav: [NavigationButton] = []
    private var sourceButtons: [NavigationButton] = []
    private var sources: [SourceGroup?] = []
    private var filter: SourceGroup?
    private var now = CalendarText.now
    private var state: Snapshot?
    private var failed = false
    private var lastUpdate: Int64?
    private var serviceTone = Tone.gray
    private(set) var page = Page.active
    private(set) var visible: [Watch] = []

    private lazy var brand = label("Agent Wake", size:16,weight:.bold)
    private lazy var sourceTitle = label(L("FONTI","SOURCES"),size:10.5,weight:.semibold,color:Ink.muted)
    private lazy var switchLabel = label(L("Barra dei menu","Menu bar icon"),size:13,weight:.medium)
    private lazy var service = label("",size:12,color:Ink.secondary)
    private lazy var title = label("",size:26,weight:.bold)
    private lazy var info = label("", size:13, color:Ink.secondary)
    private lazy var emptyTitle = label("",size:17,weight:.semibold,alignment:.center)
    private lazy var emptyNote = label("",size:13,color:Ink.secondary,alignment:.center)
    private let emptyIcon = NSImageView()
    private lazy var privacy = ToolButton("eye","",target:self,action:#selector(togglePrivacy))
    private lazy var refresh = ToolButton("arrow.clockwise",L("Aggiorna (⌘R)","Refresh (⌘R)"),target:self,action:#selector(reload))
    private lazy var settings = ToolButton("ellipsis.circle", L("Opzioni","Options"),target:self,action:#selector(openOptions))

    init(icon: NSImage?) {
        self.icon = icon
        super.init(frame:NSRect(origin:.zero,size:Self.initialSize))
        autoresizingMask = [.width,.height]
        for item in Page.allCases {
            let button = NavigationButton(item.title,symbol:item.symbol,target:self,action:#selector(changePage))
            button.tag = item.rawValue
            button.toolTip = "\(item.title) (⌘\(item.rawValue+1))"
            nav.append(button)
            addSubview(button)
        }
        for view in [filterScroll,scroll] {
            view.hasVerticalScroller = true
            view.autohidesScrollers = true
            view.drawsBackground = false
            view.automaticallyAdjustsContentInsets = false
            view.borderType = .noBorder
            addSubview(view)
        }
        filterScroll.documentView = filters
        table.style = .plain
        table.headerView = nil
        table.backgroundColor = .clear
        table.selectionHighlightStyle = .none
        table.intercellSpacing = .zero
        table.rowHeight = 64
        table.columnAutoresizingStyle = .lastColumnOnlyAutoresizingStyle
        table.focusRingType = .none
        table.addTableColumn(NSTableColumn(identifier:.init("watch")))
        table.delegate = self
        table.dataSource = self
        table.target = self
        table.action = #selector(openClickedRow)
        table.openSelection = { [weak self] in
            guard let self else { return }
            self.inspect(self.table.selectedRow)
        }
        scroll.documentView = table
        search.delegate = self
        search.placeholderString = L("Cerca un’attesa", "Search watches")
        search.sendsSearchStringImmediately = true
        search.sendsWholeSearchString = false
        search.maximumRecents = 0
        search.setAccessibilityLabel(search.placeholderString)
        menuBar.controlSize = .small
        menuBar.target = self
        menuBar.action = #selector(changeMenuBar)
        menuBar.setAccessibilityLabel(switchLabel.stringValue)
        menuBar.toolTip = L("Mantieni l’icona dopo la chiusura della finestra", "Keep the icon when you close the window")
        detail.behavior = .transient
        detail.animates = false
        for view in [heading,search,menuBar,privacy,refresh,settings,emptyIcon] as [NSView] {
            addSubview(view)
        }
        apply(nil, failed:false, names:false, menu:false, updated:nil)
    }
    required init?(coder:NSCoder) { nil }

    override func layout() {
        super.layout()
        let width = Self.rail, height = bounds.height
        brand.frame = NSRect(x:66,y:41,width:134,height:23)
        for (idx, button) in nav.enumerated() {
            button.frame = NSRect(x:12,y:87+CGFloat(idx*38),width:width-24,height:35)
        }
        sourceTitle.frame = NSRect(x:24,y:226,width:width-44,height:17)
        filterScroll.frame = NSRect(x:0,y:251,width:width-1,height:height-346)
        filters.frame = NSRect(x:0,y:0,width:filterScroll.contentSize.width,height:CGFloat(sources.count*35))
        for (idx, button) in sourceButtons.enumerated() {
            button.frame = NSRect(x:12,y:CGFloat(idx*35),width:min(width-24,filters.frame.width-13),height:33)
        }
        switchLabel.frame = NSRect(x:22,y:height-69,width:125,height:20)
        menuBar.frame = NSRect(x:width-55,y:height-72,width:34,height:25)
        service.frame = NSRect(x:38,y:height-36,width:width-47,height:19)

        let left = width+20, right = bounds.width-20, span = right-left
        let searchWidth = min(215, max(144,span-390))
        let first = right-103-searchWidth
        title.frame = NSRect(x:left+8,y:32,width:first-left-16,height:38)
        search.frame = NSRect(x:first,y:39,width:searchWidth,height:25)
        for (i, button) in [privacy,refresh,settings].enumerated() {
            button.frame = NSRect(x:right-95+CGFloat(32*i),y:36,width:30,height:30)
        }
        info.frame = NSRect(x:left+9,y:74,width:span-19,height:20)
        heading.frame = NSRect(x:left,y:103,width:span,height:32)
        scroll.frame = NSRect(x:left,y:135,width:span,height:height-144)
        let w = scroll.contentSize.width
        if let column = table.tableColumns.first, column.width != w { column.width = w }
        heading.frame.size.width = w
        let middle = scroll.frame.midY-16
        emptyIcon.frame = NSRect(x:scroll.frame.midX-20,y:middle-45,width:40,height:40)
        emptyTitle.frame = NSRect(x:left+5,y:middle+10,width:span-10,height:25)
        emptyNote.frame = NSRect(x:left+5,y:middle+40,width:span-10,height:22)
    }

    override func draw(_ dirtyRect: NSRect) {
        let width = Self.rail, height = bounds.height
        Ink.paper.setFill()
        bounds.fill()
        Ink.sidebar.setFill()
        NSRect(x:0,y:0,width:width,height:height).fill()
        Ink.line.setFill()
        NSRect(x:width-1,y:0,width:1,height:height).fill()
        for y in [211.0, height-87] {
            NSRect(x:20,y:y,width:width-40,height:1).fill()
        }
        Ink.draw(icon,in:NSRect(x:18,y:32,width:42,height:42))
        Ink.dot(24,height-30,Ink.tone(serviceTone))
    }

    func apply(_ snapshot: Snapshot?, failed: Bool, names: Bool, menu: Bool, updated: Int64?) {
        if namesVisible && !names {
            search.stringValue = ""
            search.currentEditor()?.string = ""
            search.currentEditor()?.undoManager?.removeAllActions()
        }
        namesVisible = names
        let previous = state
        state = names ? snapshot : snapshot?.anonymous()
        if failed || state != previous { dismissDetail() }
        self.failed = failed
        lastUpdate = updated
        menuBar.state = menu ? .on : .off
        privacy.configure(names ? "eye" : "eye.slash",
            names ? L("Nascondi i nomi","Hide names") : L("Mostra i nomi","Show names"))
        update()
    }

    func choose(_ section: Page) {
        dismissDetail()
        page = section
        search.stringValue = ""
        filter = nil
        update(reset:true)
    }
    func focusSearch() { window?.makeFirstResponder(search); search.selectText(nil) }
    func dismissDetail() { detail.close(); detail.contentViewController = nil }
    @objc private func changePage(_ sender: NSButton) { if let next = Page(rawValue:sender.tag) { choose(next) } }
    @objc private func changeSource(_ sender: NSButton) {
        if sources.indices.contains(sender.tag) {
            filter = sources[sender.tag]
            dismissDetail()
            update(reset:true)
        }
    }
    @objc private func openOptions() { onSettings?(settings) }
    @objc private func changeMenuBar() { onMenuBar?(menuBar.state == .on) }
    @objc private func togglePrivacy() {
        dismissDetail()
        search.stringValue = ""
        onPrivacy?()
    }
    @objc private func reload() { onRefresh?() }
    func controlTextDidChange(_ obj: Notification) {
        dismissDetail()
        update(reset:true)
    }

    private func update(reset: Bool = false) {
        now = CalendarText.now
        let review = state?.watches(.attention,now:now)
        let counts = [state?.active.count, review?.count, state?.recent.count]
        for button in nav {
            button.marked = button.tag == page.rawValue
            button.count = counts[button.tag]
        }
        title.stringValue = page == .active ? L("Attese attive","Active watches") : page.title
        heading.page = page
        table.setAccessibilityLabel(title.stringValue)
        let rows = state?.watches(page,now:now) ?? []
        let groups = Dictionary(grouping:rows,by:\.group)
        let options: [SourceGroup?] = [nil] + SourceGroup.allCases.filter { groups[$0] != nil }
        if !options.contains(filter) { filter = nil }
        if options != sources {
            for button in sourceButtons { button.removeFromSuperview() }
            sources = options
            sourceButtons = sources.enumerated().map { idx, source in
                let button = NavigationButton(source?.label ?? L("Tutte le fonti","All sources"),
                    symbol:source?.symbol ?? "square.grid.2x2",target:self,action:#selector(changeSource))
                button.tag = idx
                filters.addSubview(button)
                return button
            }
            needsLayout = true
        }
        for (index,button) in sourceButtons.enumerated() {
            let source = sources[index]
            button.marked = source == filter
            button.count = source.flatMap { groups[$0]?.count }
        }

        let selected = visible.indices.contains(table.selectedRow) ? visible[table.selectedRow].key : nil
        visible = rows.filter { (filter == nil || $0.group == filter) && $0.matches(search.stringValue) }
        table.reloadData()
        if !reset, let key = selected, let index = visible.firstIndex(where:{ $0.key == key }) {
            table.selectRowIndexes(IndexSet(integer:index),byExtendingSelection:false)
        } else {
            table.deselectAll(nil)
            if reset { scroll.contentView.scroll(to:.zero) }
        }
        setSummary(rows:rows)
        setEmpty()
        needsDisplay = true
    }

    private func setSummary(rows: [Watch]) {
        info.textColor = Ink.secondary
        serviceTone = .gray
        service.stringValue = L("Connessione…","Connecting…")
        info.stringValue = ""
        defer { info.toolTip = info.stringValue }
        if failed {
            serviceTone = .orange
            service.stringValue = L("Stato non verificato","State unavailable")
            info.textColor = Ink.tone(.orange)
            if let lastUpdate {
                info.stringValue = L("Dati non aggiornati. Ultima lettura ", "Stale data. Last checked ") + CalendarText.format(lastUpdate,full:true)
            } else {
                info.stringValue = L("Verifica l’installazione della CLI e riprova.", "Check the CLI installation and try again.")
            }
            return
        }
        guard let state else { return }
        if state.listener {
            serviceTone = .green
            service.stringValue = L("Servizio attivo","Service running")
        } else if state.active.isEmpty {
            service.stringValue = L("Servizio a riposo","Service idle")
        } else {
            serviceTone = .orange
            service.stringValue = L("Servizio da verificare","Check service")
        }
        if state.quarantined > 0 {
            info.textColor = Ink.tone(.orange)
            info.stringValue = L("Elementi isolati", "Quarantined items") + " · \(state.quarantined)    " +
                L("Verifica con agent-wake doctor.", "Check with agent-wake doctor.")
        } else if state.history == "unavailable" {
            info.textColor = Ink.tone(.orange)
            info.stringValue = L("Archivio locale non disponibile. Le attese restano indipendenti.", "History unavailable. Watches operate independently.")
        } else if visible.count != rows.count || !search.stringValue.isEmpty || filter != nil {
            info.stringValue = L("\(visible.count) di \(rows.count) attese", "\(visible.count) of \(rows.count) watches")
        } else {
            switch page {
            case .active:
                let listening = rows.filter { $0.phase == "armed" && !$0.needsReview(now) }.count
                let timed = rows.filter { $0.until != nil }.count
                var parts = [L("\(listening) in ascolto", "\(listening) listening"), L("\(timed) con scadenza", "\(timed) with a deadline")]
                let skipped = rows.reduce(UInt64(0)) { $0 + min($1.skipped, UInt64.max - $0) }
                if skipped == 1 { parts.append(L("1 evento filtrato", "1 filtered event")) }
                if skipped > 1 { parts.append(L("\(skipped) eventi filtrati", "\(skipped) filtered events")) }
                info.stringValue = parts.joined(separator:"    ·    ")
            case .attention:
                info.stringValue = L("Attese e risultati che richiedono una verifica.", "Watches and results that may need attention.")
            case .history:
                let saved = L("\(state.saved) di \(state.capacity) registrazioni", "\(state.saved) of \(state.capacity) records")
                let setting = state.history == "enabled" ? L("Archivio attivo","Recording") :
                    state.history == "paused" ? L("Archivio in pausa","Recording paused") : L("Archivio disattivato","Recording off")
                let other = L("Risultati locali", "Local results") + " · \(state.recent.count-state.saved)"
                info.stringValue = [setting,saved,other].joined(separator:"   ·   ")
            }
        }
    }

    private func setEmpty() {
        heading.isHidden = visible.isEmpty
        scroll.isHidden = visible.isEmpty
        for view in [emptyTitle,emptyNote,emptyIcon] { view.isHidden = !visible.isEmpty }
        guard visible.isEmpty else { return }
        let message: (String,String,String)
        if failed {
            message = ("exclamationmark.circle", L("Lettura non riuscita","Unable to read status"), L("Usa ⌘R per riprovare.", "Press ⌘R to try again."))
        } else if state == nil {
            message = ("waveform.path.ecg", L("Lettura in corso…","Loading…"),"")
        } else if !search.stringValue.isEmpty {
            message = ("magnifyingglass", L("Nessuna corrispondenza","No matches"), L("Prova con un altro nome, fonte o ID.", "Try another name, source or ID."))
        } else if page == .history {
            message = ("clock.arrow.circlepath",L("Nessun evento recente","No recent events"),L("Qui vedrai i risultati e i cicli registrati.", "Results and recorded cycles appear here."))
        } else if page == .attention {
            if (state?.quarantined ?? 0) > 0 {
                message = ("exclamationmark.circle",L("Elementi da controllare","Review quarantined items"),"agent-wake doctor")
            } else {
                message = ("checkmark.circle",L("Nessuna attesa da verificare","No watches need review"),L("Qui vedrai le attese che richiedono attenzione.", "Watches that need attention will appear here."))
            }
        } else {
            message = ("waveform.path.ecg", L("Nessuna attesa attiva","No active watches"), L("Le nuove attese di Agent Wake appariranno qui.", "Your new Agent Wake watches will appear here."))
        }
        emptyIcon.image = Ink.symbol(message.0,size:32,color:Ink.accent)
        emptyIcon.imageScaling = .scaleProportionallyUpOrDown
        emptyTitle.stringValue = message.1
        emptyNote.stringValue = message.2
    }

    func numberOfRows(in tableView:NSTableView) -> Int { visible.count }
    func tableView(_ tableView:NSTableView,rowViewForRow row:Int) -> NSTableRowView? { WatchRow() }

    func tableView(_ tableView:NSTableView,viewFor tableColumn:NSTableColumn?, row:Int) -> NSView? {
        guard visible.indices.contains(row) else { return nil }
        let cell = tableView.makeView(withIdentifier:WatchCell.reuseID,owner:self) as? WatchCell ?? WatchCell()
        cell.identifier = WatchCell.reuseID
        cell.configure(visible[row],page:page,now:now)
        cell.open = { [weak self] in self?.inspect(row) }
        return cell
    }

    @objc private func openClickedRow() { inspect(table.clickedRow) }
    private func inspect(_ index:Int) {
        guard visible.indices.contains(index) else { return }
        dismissDetail()
        table.scrollRowToVisible(index)
        let vc = NSViewController()
        let watch = visible[index]
        let content = Detail(watch,now:now,allowStop:!failed)
        content.onStop = { [weak self] in
            self?.dismissDetail()
            self?.onStop?(watch)
        }
        content.onCheckIn = { [weak self] in
            self?.dismissDetail()
            self?.onCheckIn?(watch)
        }
        vc.view = content
        detail.contentViewController = vc
        detail.contentSize = vc.view.frame.size
        let row = table.rect(ofRow:index)
        detail.show(relativeTo:NSRect(x:row.maxX-12,y:row.midY,width:1,height:1),of:table,preferredEdge:.minX)
    }
}
