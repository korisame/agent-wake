import AppKit

@main
final class AgentWake: NSObject, NSApplicationDelegate, NSWindowDelegate, NSMenuDelegate, NSMenuItemValidation {
    private static let showMenu = "showInMenuBar"
    private let preferences = UserDefaults.standard
    private lazy var launch = DashboardLaunch(arguments:CommandLine.arguments,
                                              savedIcon:preferences.bool(forKey:Self.showMenu))
    private var window: NSWindow?
    private var panel: Dashboard?
    private var status: NSStatusItem?
    private var snapshot: Snapshot?
    private var failed = false
    private var updated: Int64?
    private var changing = false
    private var fileWait: FolderWait?
    private var fileStatus: FolderStatus?
    private var detectedFile: URL?
    private var review: Timer?
    private var showNames: Bool {
        NamePrivacy.visible(hidden:preferences.object(forKey:NamePrivacy.key) as? Bool, window:panel != nil)
    }

    private lazy var monitor = Monitor(home:FileManager.default.homeDirectoryForCurrentUser) { [weak self] result in
        self?.receive(result)
    }

    static func main() {
        let app = NSApplication.shared
        let delegate = AgentWake()
        app.delegate = delegate
        app.setActivationPolicy(delegate.launch.menuOnly ? .accessory : .regular)
        withExtendedLifetime(delegate) { app.run() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = mainMenu()
        if launch.showIcon { setMenu(true,save:false) }
        if launch.menuOnly { refresh() } else { present() }
        NSWorkspace.shared.notificationCenter.addObserver(self,selector:#selector(refresh),
            name:NSWorkspace.didWakeNotification,object:nil)
        for name: Notification.Name in [.NSCalendarDayChanged, .NSSystemTimeZoneDidChange, .NSSystemClockDidChange] {
            NotificationCenter.default.addObserver(self,selector:#selector(updateClock),name:name,object:nil)
        }
    }

    func applicationDidBecomeActive(_ notification: Notification) {
        if panel != nil && (snapshot != nil || failed) { refresh() }
    }
    func applicationShouldHandleReopen(_ sender: NSApplication,hasVisibleWindows flag: Bool) -> Bool {
        present()
        return false
    }
    func applicationWillTerminate(_ notification: Notification) {
        fileWait?.cancel()
        review?.invalidate()
        monitor.stop()
        NotificationCenter.default.removeObserver(self)
        NSWorkspace.shared.notificationCenter.removeObserver(self)
        if let status { NSStatusBar.system.removeStatusItem(status) }
    }

    private func present(_ page: Page? = nil) {
        if window == nil {
            NSApp.setActivationPolicy(.regular)
            let window = NSWindow(contentRect:NSRect(origin:.zero,size:Dashboard.initialSize),
                styleMask:[.titled,.resizable,.closable,.miniaturizable,.fullSizeContentView],
                backing:.buffered,defer:false)
            window.title = "Agent Wake"
            window.titlebarAppearsTransparent = true
            window.titleVisibility = .hidden
            window.isMovableByWindowBackground = true
            window.isReleasedWhenClosed = false
            window.isRestorable = false
            window.tabbingMode = .disallowed
            window.contentMinSize = Dashboard.minimumSize
            window.delegate = self
            let panel = Dashboard(icon:NSImage(named:"AgentWake") ?? NSApp.applicationIconImage)
            window.contentView = panel
            window.center()
            window.setFrameAutosaveName("AgentWakeDashboard")
            panel.onRefresh = { [weak self] in self?.refresh() }
            panel.onPrivacy = { [weak self] in self?.privacy() }
            panel.onMenuBar = { [weak self] enabled in self?.setMenu(enabled) }
            panel.onSettings = { [weak self] button in self?.settings(button) }
            panel.onStop = { [weak self] watch in self?.confirmStop(watch) }
            panel.onCheckIn = { [weak self] watch in self?.confirmCheckIn(watch) }
            panel.onNewFile = { [weak self] in self?.chooseFolder() }
            panel.fileBanner.onAction = { [weak self] in self?.stopOrDismiss() }
            panel.fileBanner.onReveal = { [weak self] in
                if let file = self?.detectedFile { NSWorkspace.shared.activateFileViewerSelecting([file]) }
            }
            panel.showFileWait(fileStatus)
            self.panel = panel
            self.window = window
            render()
        }
        if let page { panel?.choose(page) }
        window?.makeKeyAndOrderFront(nil)
        refresh()
    }

    func windowWillClose(_ notification: Notification) {
        guard (notification.object as? NSWindow) === window else { return }
        panel?.dismissDetail()
        window?.delegate = nil
        window = nil
        panel = nil
        if status == nil {
            NSApp.terminate(nil)
        } else {
            snapshot = snapshot?.anonymous()
            NSApp.setActivationPolicy(.accessory)
            refresh()
        }
    }

    @objc private func refresh() { monitor.refresh(names:showNames) }

    private func receive(_ result: Result<Snapshot,Error>) {
        switch result {
        case let .success(data):
            failed = false
            updated = CalendarText.now
            snapshot = showNames ? data : data.anonymous()
        case .failure:
            failed = true
        }
        updateClock()
    }

    @objc private func updateClock() {
        review?.invalidate()
        review = nil
        if let when = snapshot?.nextChange(after:CalendarText.now), when < 253402300800 {
            // Only reevaluate status at a known deadline. This never queries
            // a source, invokes the CLI or creates an agent turn.
            let timer = Timer(fire:Date(timeIntervalSince1970:TimeInterval(when)+0.1),interval:0,repeats:false) { [weak self] _ in
                self?.updateClock()
            }
            review = timer
            RunLoop.main.add(timer,forMode:.common)
        }
        render()
    }

    private func render() {
        panel?.apply(snapshot,failed:failed,names:showNames,menu:status != nil,updated:updated)
        guard let button = status?.button else { return }
        let attention = snapshot?.watches(.attention,now:CalendarText.now).count ?? 0
        let warning = failed || attention > 0 || (snapshot?.quarantined ?? 0) > 0 || snapshot?.history == "unavailable"
            || fileStatus?.tone == .orange
        let count = (snapshot?.active.count ?? 0) + (fileStatus?.pending == true ? 1 : 0)
        var summary = failed ? L("Stato non verificato","Status unavailable") :
            snapshot == nil ? L("Caricamento…","Loading…") :
            L("\(count) attive · \(attention) da verificare",
              "\(count) active · \(attention) need review")
        if let fileStatus { summary += "  ·  \(fileStatus.label)" }
        let symbol = fileStatus?.phase == .ready ? "checkmark.circle.fill" : "waveform.path.ecg"
        let image = NSImage(systemSymbolName:warning ? "exclamationmark.circle" : symbol,
                            accessibilityDescription:"Agent Wake")
        image?.isTemplate = true
        button.image = image
        button.toolTip = "Agent Wake  ·  \(summary)"
        button.setAccessibilityLabel("Agent Wake")
        button.setAccessibilityValue(summary)
    }

    private func privacy() {
        let hide = showNames
        preferences.set(hide,forKey:NamePrivacy.key)
        if hide { snapshot = snapshot?.anonymous() }
        render()
        refresh()
    }

    private func setMenu(_ enabled: Bool, save: Bool = true) {
        if save { preferences.set(enabled,forKey:Self.showMenu) }
        if enabled && status == nil {
            let item = NSStatusBar.system.statusItem(withLength:NSStatusItem.squareLength)
            let menu = NSMenu(title:"Agent Wake")
            menu.delegate = self
            item.menu = menu
            status = item
        } else if !enabled, let status {
            NSStatusBar.system.removeStatusItem(status)
            self.status = nil
        }
        render()
    }

    private func item(_ title:String, _ action: Selector?, _ key:String = "", tag:Int = 0) -> NSMenuItem {
        let entry = NSMenuItem(title:title,action:action,keyEquivalent:key)
        entry.tag = tag
        if action != nil { entry.target = self }
        return entry
    }
    private func pageItem(_ page:Page, title:String? = nil, shortcut:Bool = false) -> NSMenuItem {
        let entry = item(title ?? page.title,#selector(openPage(_:)),shortcut ? String(page.rawValue + 1) : "",tag:page.rawValue)
        entry.image = NSImage(systemSymbolName:page.symbol,accessibilityDescription:nil)
        return entry
    }
    private var quitItem: NSMenuItem { item(L("Esci dalla dashboard","Quit dashboard"),#selector(quit),"q") }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard menu === status?.menu else { return }
        menu.removeAllItems()
        menu.addItem(item("Agent Wake",nil))
        if failed || snapshot == nil {
            menu.addItem(item(failed ? L("Stato non verificato","Status unavailable") : L("Caricamento…","Loading…"),nil))
        } else if let snapshot {
            for page in Page.allCases {
                let count = snapshot.watches(page,now:CalendarText.now).count +
                    (page == .active && fileStatus?.pending == true ? 1 : 0)
                menu.addItem(pageItem(page,title:"\(page.title)    \(count)"))
            }
        }
        menu.addItem(.separator())
        if let fileStatus {
            menu.addItem(pageItem(.active,title:"\(L("File","File"))  ·  \(fileStatus.label)"))
        } else {
            menu.addItem(item(L("Attendi un file…","Wait for a file…"),#selector(chooseFolder)))
        }
        menu.addItem(pageItem(.active,title:L("Apri Agent Wake","Open Agent Wake")))
        menu.addItem(item(L("Nascondi icona e apri finestra","Hide icon and show window"),#selector(hideMenu)))
        menu.addItem(quitItem)
    }

    @objc private func openPage(_ sender: NSMenuItem) {
        present(Page(rawValue:sender.tag))
        NSApp.activate()
    }
    @objc private func hideMenu() { present(); setMenu(false); NSApp.activate() }
    @objc private func find() { panel?.focusSearch() }
    @objc private func quit() { NSApp.terminate(nil) }

    func validateMenuItem(_ menuItem:NSMenuItem) -> Bool {
        menuItem.action != #selector(chooseFolder) || (fileStatus == nil && window?.attachedSheet == nil)
    }

    @objc private func chooseFolder() {
        if window == nil { present(); NSApp.activate() }
        guard let window, window.attachedSheet == nil, fileStatus == nil else { return }
        let chooser = NSOpenPanel()
        let options = FolderOptions()
        chooser.canChooseDirectories = true
        chooser.canChooseFiles = false
        chooser.allowsMultipleSelection = false
        chooser.canCreateDirectories = false
        chooser.resolvesAliases = false
        chooser.accessoryView = options
        chooser.isAccessoryViewDisclosed = true
        chooser.prompt = L("Avvia attesa","Start watch")
        chooser.message = L("Scegli la cartella del prossimo file. Prima di scaricarlo, aspetta «In ascolto». Uscire dalla dashboard ferma questa attesa.",
            "Choose a folder for the next file. Wait for “Listening” before downloading. Quitting the dashboard stops this watch.")
        chooser.beginSheetModal(for:window) { [weak self] reply in
            guard let self, reply == .OK, let url = chooser.url else { return }
            guard let request = options.request(url) else {
                let alert = NSAlert()
                alert.messageText = L("Scegli una cartella e un’estensione valida","Choose a folder and a valid extension")
                alert.informativeText = L("Usa l’estensione finale, ad esempio pdf o csv.","Use the final file extension, such as pdf or csv.")
                alert.beginSheetModal(for:window)
                return
            }
            self.watchFile(request)
        }
    }

    private func watchFile(_ request: FolderRequest) {
        guard fileStatus == nil else { return }
        let wait = FolderWait(cli:DashboardCLI(home:FileManager.default.homeDirectoryForCurrentUser),request:request)
        fileWait = wait
        let kind = request.kind
        let seconds = Int64(request.seconds)
        fileChanged(FolderStatus(kind:kind,phase:.starting))
        wait.start { [weak self,weak wait] update in
            guard let self, let wait, self.fileWait === wait else { return }
            if case .listening = update {
                self.fileChanged(FolderStatus(kind:kind,phase:.listening,until:CalendarText.now+seconds))
                return
            }
            self.fileWait = nil
            switch update {
            case .ready(let url):
                self.detectedFile = url
                self.fileChanged(FolderStatus(kind:kind,phase:.ready))
            case .failed: self.fileChanged(FolderStatus(kind:kind,phase:.failed))
            case .timeout: self.fileChanged(FolderStatus(kind:kind,phase:.timeout))
            case .stopped: self.fileChanged(nil)
            case .listening: break
            }
        }
    }

    private func fileChanged(_ value: FolderStatus?) {
        if value == nil { detectedFile = nil }
        fileStatus = value
        panel?.dismissDetail()
        panel?.showFileWait(value)
        let complete = value?.phase == .ready
        NSApp.dockTile.badgeLabel = complete ? "✓" : nil
        if complete && !NSApp.isActive { NSApp.requestUserAttention(.informationalRequest) }
        render()
    }

    private func stopOrDismiss() {
        guard let state = fileStatus else { return }
        if let fileWait {
            fileChanged(FolderStatus(kind:state.kind,phase:.stopping))
            fileWait.cancel()
        } else { fileChanged(nil) }
    }

    private func settings(_ sender: NSButton) {
        let menu = NSMenu()
        menu.addItem(item(L("Cronologia locale","Local history"),nil))
        if let snapshot, !failed && snapshot.history != "unavailable" && !changing {
            let enabled = snapshot.history == "enabled"
            let title = enabled ? L("Metti in pausa l’archivio","Pause recording") : L("Attiva l’archivio","Enable recording")
            menu.addItem(item(title,#selector(toggleRecording)))
            menu.addItem(item(L("Svuota archivio…","Clear archive…"),snapshot.saved > 0 ? #selector(clearHistory) : nil))
        } else {
            menu.addItem(item(L("Archivio non disponibile","History unavailable"),nil))
        }
        menu.addItem(.separator())
        menu.addItem(item(L("Informazioni su Agent Wake","About Agent Wake"),#selector(about)))
        menu.popUp(positioning:nil,at:NSPoint(x:0,y:sender.isFlipped ? sender.bounds.maxY+4 : -4),in:sender)
    }
    @objc private func toggleRecording() {
        guard let snapshot else { return }
        change(.archive(snapshot.history == "enabled" ? .pause : .enable))
    }
    @objc private func clearHistory() {
        guard let window else { return }
        let alert = NSAlert()
        alert.messageText = L("Svuotare l’archivio locale?", "Clear local history?")
        alert.informativeText = L("Le registrazioni di chiusura e riarmo verranno eliminate. Attese e risultati ancora in gestione restano disponibili.",
            "Saved closures and rearms will be erased. Watches and outstanding results remain available.")
        alert.addButton(withTitle:L("Annulla","Cancel"))
        alert.addButton(withTitle:L("Svuota archivio","Clear archive")).hasDestructiveAction = true
        alert.beginSheetModal(for:window) { [weak self] choice in
            if choice == .alertSecondButtonReturn { self?.change(.archive(.clear)) }
        }
    }
    private func confirmCheckIn(_ watch:Watch) {
        guard let window, !changing, !failed,
              snapshot?.active.contains(where: { $0.key == watch.key && $0.allowsCheckIn(CalendarText.now) }) == true
        else { refresh(); return }
        let alert = NSAlert()
        alert.messageText = L("Chiedere una nuova verifica?", "Request a recheck?")
        alert.informativeText = watch.route + "  ·  " + watch.shortID + "\n\n" +
            L("Il segnale può riattivare la sessione indicata. Non concede permessi e non conferma l’esito.",
              "This signal may resume the selected session. It grants no permission and confirms no outcome.")
        alert.addButton(withTitle:L("Annulla","Cancel"))
        alert.addButton(withTitle:L("Chiedi verifica","Request recheck"))
        alert.beginSheetModal(for:window) { [weak self] choice in
            if choice == .alertSecondButtonReturn { self?.change(.checkIn(watch)) }
        }
    }
    private func confirmStop(_ watch:Watch) {
        guard let window, !changing, !failed, watch.stoppable,
              snapshot?.active.contains(where: { $0.key == watch.key && $0.stoppable }) == true
        else { refresh(); return }
        let alert = NSAlert()
        alert.messageText = L("Fermare questa attesa?", "Stop this watch?")
        alert.informativeText = watch.route + "  ·  " + watch.shortID + "  ·  " + L("Ciclo","Cycle") + " " + watch.cycle + "\n\n" +
            L("Si interrompe solo il monitoraggio. Il lavoro in corso continua. Gli esiti già registrati restano disponibili.",
              "Only monitoring will stop. The underlying task keeps running. Any result already recorded stays available.")
        alert.addButton(withTitle:L("Annulla","Cancel"))
        alert.addButton(withTitle:L("Ferma attesa","Stop watch")).hasDestructiveAction = true
        alert.beginSheetModal(for:window) { [weak self] choice in
            if choice == .alertSecondButtonReturn { self?.change(.stop(watch)) }
        }
    }
    private func change(_ option: Monitor.Change) {
        guard !changing && !failed else { return }
        changing = true
        monitor.change(option) { [weak self] ok in
            self?.changing = false
            guard !ok, let window = self?.window else { return }
            let alert = NSAlert()
            alert.messageText = L("Modifica non confermata","Change unconfirmed")
            switch option {
            case .archive:
                alert.informativeText = L("Verifica l’archivio locale prima di riprovare.", "Check local history before retrying.")
            case .stop, .checkIn:
                alert.informativeText = L("L’attesa potrebbe essere cambiata. Aggiorna e controlla il risultato.",
                                          "The watch may have changed. Refresh and check the result.")
            }
            alert.beginSheetModal(for:window)
        }
    }
    @objc private func about() { NSApp.orderFrontStandardAboutPanel(nil) }

    private func mainMenu() -> NSMenu {
        let root = NSMenu()
        func group(_ name: String) -> NSMenu {
            let group = NSMenu(title:name)
            root.addItem(withTitle:name,action:nil,keyEquivalent:"").submenu = group
            return group
        }
        let app = group("Agent Wake")
        app.addItem(item(L("Informazioni su Agent Wake","About Agent Wake"),#selector(about)))
        app.addItem(.separator())
        app.addItem(withTitle:L("Nascondi Agent Wake","Hide Agent Wake"),action:#selector(NSApplication.hide(_:)),keyEquivalent:"h")
        app.addItem(quitItem)
        let files = group(L("File","File"))
        files.addItem(item(L("Attendi un file…","Wait for a file…"),#selector(chooseFolder),"n"))
        let edit = group(L("Modifica","Edit"))
        for (name,selector,key) in [(L("Taglia","Cut"),#selector(NSText.cut(_:)),"x"),
            (L("Copia","Copy"),#selector(NSText.copy(_:)),"c"),
            (L("Incolla","Paste"),#selector(NSText.paste(_:)),"v"),
            (L("Seleziona tutto","Select All"),#selector(NSText.selectAll(_:)),"a")] {
            edit.addItem(withTitle:name,action:selector,keyEquivalent:key)
        }
        edit.addItem(.separator())
        edit.addItem(item(L("Cerca","Find"),#selector(find),"f"))
        let view = group(L("Vista","View"))
        for page in Page.allCases { view.addItem(pageItem(page,shortcut:true)) }
        view.addItem(.separator())
        view.addItem(item(L("Aggiorna","Refresh"),#selector(refresh),"r"))
        let windowMenu = group(L("Finestra","Window"))
        windowMenu.addItem(withTitle:L("Contrai","Minimize"),action:#selector(NSWindow.performMiniaturize(_:)),keyEquivalent:"m")
        windowMenu.addItem(withTitle:L("Chiudi","Close"),action:#selector(NSWindow.performClose(_:)),keyEquivalent:"w")
        NSApp.windowsMenu = windowMenu
        return root
    }
}
