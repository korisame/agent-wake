// Separate executable. The shipping bundle has no fixture, output or test flags.
import AppKit

@main
enum DashboardTests {
    private static func require(_ ok: @autoclosure () -> Bool, _ message: String) {
        if !ok() {
            FileHandle.standardError.write(Data((message+"\n").utf8))
            exit(EXIT_FAILURE)
        }
    }

    static func sample(checkIn: Bool = false, stalled: Bool = false, inboxes: Bool = false) throws -> Snapshot {
        let now = CalendarText.now
        func row(_ n: Int, _ source: String, _ phase: String, _ name: String?,
                 target: String = "codex", issue: String? = nil, deadline: Int64? = nil,
                 action: String? = nil, age: Int64 = 240) -> [String:Any] {
            var entry: [String:Any] = [
                "id":String(format:"%08x-034a-43a3-a492-000000000001",n*25316231),
                "generation":n % 3+1,"source":source,"target":target,
                "phase":phase,"since":now-1200,"changed":now-age,"at":now-age,
                "skipped":n == 2 ? 4 : 0
            ]
            entry["name"] = name
            entry["issue"] = issue
            entry["until"] = deadline
            entry["action"] = action
            entry["can_stop"] = action == nil && ["armed","needs_host"].contains(phase)
            if source == "turn" { entry["harness"] = "claude" }
            if source == "artifact" { entry["stop_after"] = 3 }
            if source == "check_in" {
                entry["can_check_in"] = true
                entry["stop_after"] = 1
            }
            return entry
        }
        var active = [
            row(1,"whatsapp","armed","project-feedback",deadline:now+6000),
            row(2,"mail_set","armed","registration-confirmation",target:"hermes"),
            row(3,"turn","armed","review",target:"agy",deadline:now+32000),
            row(4,"artifact","armed","final-export",target:"wait"),
            row(5,"mail","needs_host","travel-updates",issue:"mail_access"),
            row(6,checkIn ? "check_in" : "handoff","armed","login",deadline:now+(checkIn ? 1800 : 72000)),
            row(7,"web_badge","armed","support-inbox"),
            row(8,"signal","armed","nightly-build",target:"wait")
        ]
        if inboxes {
            let states = ["login_required","waiting_for_inbox","inbox_returned","source_lost"]
            active = states.enumerated().map { index, access in
                let phase = access == "waiting_for_inbox" ? "armed" : "dispatching"
                var inbox = row(index+1,"web_badge",phase,"inbox-\(index+1)",age:1)
                inbox["access"] = access
                return inbox
            }
        }
        let recent = [
            row(9,"signal","matched",nil,target:"wait",action:"finished"),
            stalled ? row(10,"web_badge","matched",nil,target:"wait",issue:"counter_stalled")
                    : row(10,"telegram_alert","queued","support-review",age:300),
            row(11,"turn","failed",nil,target:"agy",age:900),
            row(12,"mail","expired",nil,age:1050),
            row(13,"mail_set","resumed",nil,action:"rearmed",age:1800),
            row(14,"artifact","armed",nil,target:"wait",action:"stopped",age:84000)
        ]
        let root: [String:Any] = ["active":active, "recent":recent,"schema":1,"version":"test",
                                  "listener":true,"history":"enabled","capacity":100,"quarantined":0]
        return try Snapshot.decode(JSONSerialization.data(withJSONObject:root))
    }

    // Compare the installed binary tables with the actual English literals.
    // Missing strings must fail the build before the fallback can hide them.
    private static func languages(_ path: String) throws {
        guard let app = Bundle(path:path), let resources = app.resourceURL else {
            fatalError("missing dashboard resources")
        }
        let expected = Set(["en", "it", "es", "fr", "de", "pt-BR", "tr", "ja", "zh-Hans", "zh-Hant", "ko"])
        require(Set(app.localizations) == expected, "unexpected dashboard languages")
        require(app.developmentLocalization == "en", "English fallback")
        let source = URL(fileURLWithPath:"dashboard", isDirectory:true)
        let files = try FileManager.default.contentsOfDirectory(at:source,includingPropertiesForKeys:nil)
        let declared = files.filter { $0.pathExtension == "strings" }.map { $0.deletingPathExtension().lastPathComponent }
        require(Set(declared) == expected, "language table missing from package or test")
        let literal = try NSRegularExpression(pattern:#"\bL\("([^"]+)""#)
        var keys = Set<String>()
        for url in files where url.pathExtension == "swift" {
            let text = try String(contentsOf:url,encoding:.utf8) as NSString
            for match in literal.matches(in:text as String,range:NSRange(location:0,length:text.length)) {
                keys.insert(text.substring(with:match.range(at:1)))
            }
        }
        require(keys.contains("Active watches") && keys.contains("Stop watch"), "dashboard keys missing")
        let token = try NSRegularExpression(pattern:#"\{[0-9]+\}|[{}]|⌘[A-Z]|agent-wake doctor|Agent Wake Mail Reader"#)
        func placeholders(_ text: String) -> [String] {
            let input = text as NSString
            return token.matches(in:text,range:NSRange(location:0,length:input.length))
                .map { input.substring(with:$0.range) }.sorted()
        }
        for tag in expected {
            let table = resources.appendingPathComponent(tag + ".lproj/Localizable.strings")
            let data = try Data(contentsOf:table)
            guard let strings = try PropertyListSerialization.propertyList(from:data,format:nil) as? [String:String] else {
                fatalError("invalid dashboard table \(tag)")
            }
            let raw = try String(contentsOf:source.appendingPathComponent(tag+".strings"),encoding:.utf8)
            let lines = raw.split(separator:"\n").filter { $0.hasPrefix("\"") }
            require(lines.count == strings.count,"duplicate key in \(tag)")
            require(Set(strings.keys) == keys, "missing or stale keys in \(tag): \(keys.symmetricDifference(strings.keys))")
            for (key, value) in strings {
                require(!value.isEmpty && value == value.trimmingCharacters(in:.whitespacesAndNewlines), "blank \(tag) \(key)")
                require(placeholders(key) == placeholders(value), "translation lost an argument in \(tag) \(key)")
                if tag == "en" { require(value == key, "inconsistent English fallback") }
            }
            require(strings["Start watch"] != strings["Stop watch"], "ambiguous action in \(tag)")
            require(strings["Listening"] != strings["Queued"], "ambiguous status in \(tag)")
            let font = NSFont.systemFont(ofSize:12,weight:.medium)
            for key in ["Sign-in required","Window lost","Waiting for sign-in","Inbox available"] {
                let width = (strings[key]! as NSString).size(withAttributes:[.font:font]).width
                require(ceil(width) <= Columns(Dashboard.minimumSize).state.width-27, "truncated access state in \(tag)")
            }
        }
        require(DashboardText.fill("{1} · {0}", ["50%", "{0}"]) == "{0} · 50%", "literal and reordered arguments")
        require(DashboardText.fill("", []) == "", "empty display")
        print("Verified \(keys.count) strings in \(expected.count) dashboard localizations")
    }

    private static func model() throws {
        for saved in [false,true] {
            let normal = DashboardLaunch(arguments:["Agent Wake"],savedIcon:saved)
            require(!normal.menuOnly && normal.showIcon == saved,"normal launch respects icon setting")
            let accessory = DashboardLaunch(arguments:["Agent Wake","--menu-bar"],savedIcon:saved)
            require(accessory.menuOnly && accessory.showIcon,"menu-only launch stays reachable")
        }
        require(!DashboardLaunch(arguments:["--menu-bar","--menu-bar=0"],savedIcon:false).showIcon,
                "use an exact launch flag")
        let snapshot = try sample()
        let now = CalendarText.now
        let active = snapshot.watches(.active,now:now)
        require(active.count == 8 && active.first?.issue == "mail_access","priority")
        require(active.allSatisfy(\.stoppable) && !snapshot.recent.contains(where:\.stoppable),"stop scope")
        require(!active.contains { $0.allowsCheckIn(now) }, "no manual override for other sources")
        let manual = try sample(checkIn:true).active.filter { $0.allowsCheckIn(now) }
        require(manual.count == 1 && manual[0].source == "check_in", "only check-ins")
        require(!manual[0].allowsCheckIn(now+8000), "check-in expired")
        require(!NamePrivacy.visible(hidden:nil,window:true),"private by default")
        require(!NamePrivacy.visible(hidden:false,window:false),"anonymous menu bar")
        require(NamePrivacy.visible(hidden:false,window:true),"explicit case labels")
        require(active[1].matches("project feedback") && active[1].matches("PROJECT-FEEDBACK"),"search")
        require(active[2].origin == "Claude Code" && active[2].destination == "Antigravity","route")
        require(snapshot.watches(.attention,now:now).count == 2,"review")
        let stuck = try sample(stalled:true).watches(.attention,now:now).filter { $0.issue == "counter_stalled" }
        require(stuck.count == 1 && stuck[0].status(now).tone == .orange && stuck[0].note(now) != nil,
                "a frozen title must not look like a new message")
        require(snapshot.watches(.attention,now:now+602).count == 3,"unconfirmed delivery")
        require(snapshot.watches(.attention,now:now+6001).count == 4,"deadline")
        require(snapshot.saved == 3 && snapshot.nextChange(after:now) != nil,"history")
        let codexMatchedData = try JSONSerialization.data(withJSONObject: [
            "id": "11111111-034a-43a3-a492-000000000001", "generation": 1,
            "source": "signal", "target": "codex", "phase": "matched",
            "since": now - 1200, "changed": now - 300, "at": now - 300, "skipped": 0
        ] as [String:Any])
        let waitMatchedData = try JSONSerialization.data(withJSONObject: [
            "id": "22222222-034a-43a3-a492-000000000001", "generation": 1,
            "source": "signal", "target": "wait", "phase": "matched",
            "since": now - 1200, "changed": now - 300, "at": now - 300, "skipped": 0
        ] as [String:Any])
        let closedCodexData = try JSONSerialization.data(withJSONObject: [
            "id": "33333333-034a-43a3-a492-000000000001", "generation": 1,
            "source": "signal", "target": "codex", "phase": "matched", "action": "finished",
            "since": now - 1200, "changed": now - 300, "at": now - 300, "skipped": 0
        ] as [String:Any])
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let codexMatched = try decoder.decode(Watch.self, from: codexMatchedData)
        let agyAppMatchedData = try JSONSerialization.data(withJSONObject: [
            "id": "44444444-034a-43a3-a492-000000000001", "generation": 1,
            "source": "signal", "target": "agy_app", "phase": "matched",
            "since": now - 1200, "changed": now - 300, "at": now - 300, "skipped": 0
        ] as [String:Any])
        let agyAppMatched = try decoder.decode(Watch.self, from: agyAppMatchedData)
        require(agyAppMatched.destination == "Antigravity App" && agyAppMatched.needsReview(now+901),
                "agy_app matched target label and review threshold")
        func inbox(_ access: String, issue: String? = nil) throws -> Watch {
            var row: [String:Any] = [
                "id":"11111111-034a-43a3-a492-000000000001", "generation":2,
                "source":"web_badge", "target":"codex", "access":access,
                "phase":access == "waiting_for_inbox" ? "armed" : "matched",
                "since":now-60, "changed":now-10, "at":now-10, "skipped":0
            ]
            row["issue"] = issue
            return try decoder.decode(Watch.self, from: JSONSerialization.data(withJSONObject:row))
        }
        let waiting = try inbox("waiting_for_inbox")
        let login = try inbox("login_required")
        let lost = try inbox("source_lost")
        let back = try inbox("inbox_returned")
        let offline = try inbox("waiting_for_inbox",issue:"listener")
        require(waiting.live && !waiting.needsReview(now) && waiting.status(now).tone == .blue,
                "listening for sign-in is a healthy wait")
        require(login.needsReview(now) && lost.needsReview(now) && login.status(now).text != lost.status(now).text,
                "a lost window requires a different action")
        require(!back.needsReview(now) && back.status(now).tone == .green && back.needsReview(now+901),
                "an inbox return still requires delivery review when stale")
        require(offline.needsReview(now) && offline.status(now).tone == .orange && offline.note(now) != waiting.note(now),
                "sign-in cannot mask a listener problem")
        require([waiting,login,lost,back].allSatisfy { $0.note(now) != nil }, "inbox access guidance")
        let waitMatched = try decoder.decode(Watch.self, from: waitMatchedData)
        let closedCodex = try decoder.decode(Watch.self, from: closedCodexData)
        require(codexMatched.reviewAt == codexMatched.changed + 901, "codex matched review threshold")
        require(!codexMatched.needsReview(codexMatched.changed + 900), "codex matched fresh")
        require(codexMatched.needsReview(codexMatched.changed + 901), "codex matched unattended")
        require(codexMatched.status(codexMatched.changed + 901).tone == .orange, "codex matched tone")
        require(waitMatched.reviewAt == nil && !waitMatched.needsReview(now + 10000), "local wait matched has no review timeout")
        require(closedCodex.reviewAt == nil && !closedCodex.needsReview(now + 10000), "closed codex matched has no review timeout")
        let anon = snapshot.anonymous()
        require((anon.active+anon.recent).allSatisfy { $0.name == nil && !$0.matches("feedback") },"privacy")
        require(CalendarText.format(0) == "—","no epoch display")
        require((try? Snapshot.decode(Data("{}".utf8))) == nil,"closed schema")
        print("Dashboard model passed")
    }

    // Model a permission decision without opening any protected directory.
    // The main queue must remain able to hide names or close the window.
    private static func delayedOpen(home: URL) {
        let entered = DispatchSemaphore(value: 0)
        let release = DispatchSemaphore(value: 0)
        let finished = DispatchSemaphore(value: 0)
        var published = false
        let blocked = Monitor(home:home, openFolder: { _ in
            require(!Thread.isMainThread, "directory open blocked the UI")
            entered.signal()
            require(release.wait(timeout:.now()+7) == .success, "main queue unable to close")
            finished.signal()
            return -1
        }) { _ in published = true }
        blocked.refresh(names:true)
        require(entered.wait(timeout:.now()+7) == .success, "reader never started")
        blocked.refresh(names:false)
        blocked.stop()
        release.signal()
        require(finished.wait(timeout:.now()+7) == .success, "reader never returned")
        RunLoop.current.run(until:Date().addingTimeInterval(0.25))
        require(!published, "late read published after closure")
        print("Slow directory and close while pending passed")
    }

    private static func monitor(home: URL) throws {
        delayedOpen(home:home)
        let cli = DashboardCLI(home:home)
        let initial = try cli.load(names:false)
        require(initial.history == "enabled","temporary installation required")
        var seen: [String] = []
        let monitor = Monitor(home:home) { result in
            switch result {
            case let .success(snapshot): seen.append(snapshot.history)
            case .failure: seen.append("error")
            }
        }
        defer { monitor.stop() }
        func waitUntil(_ value: String) {
            let end = Date().addingTimeInterval(7)
            while seen.last != value && Date() < end {
                RunLoop.current.run(until:Date().addingTimeInterval(0.04))
            }
            require(seen.last == value,"missing directory event")
        }
        monitor.refresh(names:true)
        waitUntil("enabled")
        try cli.change(.pause)
        waitUntil("paused")
        try cli.change(.enable)
        waitUntil("enabled")
        for _ in 0..<25 { monitor.refresh(names:false) }
        RunLoop.current.run(until:Date().addingTimeInterval(1.3))
        require(seen.count < 10 && !seen.contains("error"),"unbounded refresh loop")
        let count = seen.count
        RunLoop.current.run(until:Date().addingTimeInterval(0.7))
        require(seen.count == count,"unexpected idle work")
        monitor.stop()
        try cli.change(.pause)
        RunLoop.current.run(until:Date().addingTimeInterval(0.4))
        require(seen.count == count,"event after closure")
        try cli.change(.enable)
        print("Live snapshot, directory updates, coalescing, idle and stop passed")
        try safeStop(home:home)
    }

    private static func safeStop(home:URL) throws {
        let cli = DashboardCLI(home:home)
        let id = UUID().uuidString.lowercased()
        let file = cli.root.appendingPathComponent("pending").appendingPathComponent(id)
        let record:[String:Any] = ["id":id,"target":"wait","session":"","cwd":home.path,
           "source":["kind":"signal","name":"test"],"cursor":["position":0,"binding":"","stamp":""] as [String:Any],
           "since":1,"changed":1,"generation":3,"phase":"needs_host","emitted":false,
           "worker":1,"attempts":1,"retry":0]
        try JSONSerialization.data(withJSONObject:record).write(to:file,options:.withoutOverwriting)
        try FileManager.default.setAttributes([.posixPermissions:0o600],ofItemAtPath:file.path)
        let watch = try cli.load(names:false).active.first { $0.id == id }
        guard let watch, watch.stoppable else { throw DashboardError.failed }
        try cli.stopPending(watch)
        let after = try cli.load(names:false)
        require(after.active.isEmpty && after.recent.first?.action == "stopped","guarded stop")
        require(after.recent.first?.stoppable == false,"no action on history")
        print("Generation-bound stop and confirmation passed")
    }

    private static func files(home: URL) throws {
        let cli = DashboardCLI(home:home)
        let before = try cli.load(names:false)
        let folder = home.appendingPathComponent("Local drop 📁",isDirectory:true)
        try FileManager.default.createDirectory(at:folder,withIntermediateDirectories:false)
        for kind in [".", "part", "icloud", "x/y", "$HOME", "too-long-extension", "csv pdf", "İ", "✨"] {
            require(FolderRequest(folder:folder,kind:kind,seconds:60) == nil,"unsafe extension")
        }
        require(FolderRequest(folder:folder,kind:"pdf",seconds:86401) == nil,"unbounded wait")
        let request = FolderRequest(folder:folder,kind:" .PDF ",seconds:12)!
        require(request.kind == "pdf","case insensitive extension")
        let previous = folder.appendingPathComponent("Previous.pdf")
        try Data("old".utf8).write(to:previous)
        var events: [FolderWait.Result] = []
        func expect(_ result: FolderWait.Result, count: Int, line: Int = #line) throws {
            let limit = Date().addingTimeInterval(8)
            while events.count < count && limit.timeIntervalSinceNow > 0 {
                RunLoop.current.run(until:Date().addingTimeInterval(0.025))
            }
            let matches: Bool
            if case .ready(let expected) = result, case .ready(let file)? = events.last {
                // Compare names as Unicode, not as a percent-encoded string.
                matches = file.path == expected.path && FileManager.default.fileExists(atPath:file.path)
            } else {
                matches = events.last == result
            }
            guard events.count == count, matches else {
                FileHandle.standardError.write(Data("File wait at line \(line) received \(events.count) of \(count) updates.\n".utf8))
                throw DashboardError.failed
            }
        }
        let reader = FolderWait(cli:cli,request:request)
        defer { reader.cancel() }
        reader.start { events.append($0) }
        reader.start { _ in fatalError("duplicate reader") }
        try expect(.listening,count:1)
        let partial = folder.appendingPathComponent("Data.pdf.download")
        try Data("new".utf8).write(to:partial)
        try Data("ignore".utf8).write(to:folder.appendingPathComponent("Data.csv"))
        RunLoop.current.run(until:Date().addingTimeInterval(1.6))
        require(events == [.listening],"temporary file or wrong format matched")
        let final = folder.appendingPathComponent("Résumé.Pdf")
        let start = Date()
        try FileManager.default.moveItem(at:partial,to:final)
        try expect(.ready(folder.resolvingSymlinksInPath().appendingPathComponent(final.lastPathComponent,isDirectory:false)),count:2)
        require(Date().timeIntervalSince(start) > 1.4,"file readiness was premature")
        events.removeAll()
        let stop = FolderWait(cli:cli,request:request)
        stop.start { events.append($0) }
        try expect(.listening,count:1)
        stop.cancel()
        stop.cancel()
        try expect(.stopped,count:2)
        events.removeAll()
        let early = FolderWait(cli:cli,request:request)
        early.start { events.append($0) }
        early.cancel()
        try expect(.stopped,count:1)
        events.removeAll()
        let limit = FolderWait(cli:cli,request:FolderRequest(folder:folder,kind:"pdf",seconds:1)!)
        limit.start { events.append($0) }
        try expect(.listening,count:1)
        try expect(.timeout,count:2)
        events.removeAll()
        let missing = FolderRequest(folder:folder.appendingPathComponent("missing"),kind:"pdf",seconds:3)!
        let denied = FolderWait(cli:cli,request:missing)
        denied.start { events.append($0) }
        try expect(.failed,count:1)
        let after = try cli.load(names:false)
        require(before == after,"temporary file watches must leave saved watches and history intact")
        print("Local file arrival, cancellation, timeout and privacy passed")
    }

    private static func bitmap(_ view: NSView, _ name: String, _ dir: URL) throws {
        view.layoutSubtreeIfNeeded()
        view.displayIfNeeded()
        guard let rep = view.bitmapImageRepForCachingDisplay(in:view.bounds) else { fatalError("bitmap") }
        view.cacheDisplay(in:view.bounds,to:rep)
        let data = rep.representation(using:.png,properties:[:])!
        require(data.count > 3200,"empty bitmap")
        try data.write(to:dir.appendingPathComponent(name+".png"))
    }

    private static func views(dir: URL, icon: URL) throws {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        let state = try sample()
        let board = Dashboard(icon:NSImage(contentsOf:icon))
        let window = NSWindow(contentRect:board.bounds,styleMask:[.borderless],backing:.buffered,defer:false)
        window.isReleasedWhenClosed = false
        window.contentView = board
        window.appearance = NSAppearance(named:.aqua)
        board.apply(state,failed:false,names:true,menu:false,updated:CalendarText.now)
        require(board.visible.count == 8,"active rows")
        try bitmap(board,"active",dir)
        let options = FolderOptions()
        let filePanel = NSWindow(contentRect:options.bounds,styleMask:[.borderless],backing:.buffered,defer:false)
        filePanel.isReleasedWhenClosed = false
        filePanel.contentView = options
        filePanel.appearance = NSAppearance(named:.aqua)
        require(options.request(dir)?.seconds == 3600 && options.request(dir)?.kind == "pdf","folder defaults")
        try bitmap(options,"chooser",dir)
        filePanel.close()
        board.showFileWait(FolderStatus(kind:"pdf",phase:.listening,until:CalendarText.now+3600))
        try bitmap(board,"file",dir)
        require(board.activeCount == 9 && board.visible.count == 8,"count the temporary wait once, separately from saved rows")
        board.showFileWait(nil)
        require(board.activeCount == 8,"remove the temporary count")
        let detail = Detail(board.visible[0],now:CalendarText.now)
        let sheet = NSWindow(contentRect:detail.bounds,styleMask:[.borderless],backing:.buffered,defer:false)
        sheet.isReleasedWhenClosed = false
        sheet.contentView = detail
        sheet.appearance = window.appearance
        try bitmap(detail,"detail",dir)
        var requested = false
        detail.onStop = { requested = true }
        let stop = detail.subviews.compactMap { $0 as? NSButton }.first { $0.title.hasSuffix("…") }
        stop?.performClick(nil)
        require(requested,"request stop confirmation")
        let manual = try sample(checkIn:true).active.first { $0.source == "check_in" }!
        let recheck = Detail(manual,now:CalendarText.now)
        var asked = false
        recheck.onCheckIn = { asked = true }
        sheet.setContentSize(recheck.frame.size)
        sheet.contentView = recheck
        try bitmap(recheck,"check-in",dir)
        let selector = NSSelectorFromString("checkIn")
        recheck.subviews.compactMap { $0 as? NSButton }.first { $0.action == selector }?.performClick(nil)
        require(asked,"request check-in confirmation")
        let stale = Detail(manual,now:CalendarText.now,allowStop:false)
        require(!stale.subviews.compactMap { $0 as? NSButton }.contains { $0.action == selector },"no stale recheck")
        let resultDetail = Detail(state.recent[0],now:CalendarText.now)
        require(!resultDetail.subviews.compactMap { $0 as? NSButton }.contains { $0.title.hasSuffix("…") },
                "no result stop button")
        board.choose(.attention)
        require(board.visible.count == 2,"review rows")
        try bitmap(board,"attention",dir)
        board.choose(.history)
        window.appearance = NSAppearance(named:.darkAqua)
        board.apply(state,failed:false,names:false,menu:true,updated:CalendarText.now)
        require(board.visible.count == 6 && board.visible.allSatisfy { $0.name == nil },"history and privacy")
        try bitmap(board,"history",dir)
        window.setContentSize(Dashboard.minimumSize)
        board.choose(.active)
        try bitmap(board,"private",dir)
        board.showFileWait(FolderStatus(kind:"xlsx",phase:.ready))
        try bitmap(board,"file-ready",dir)
        board.showFileWait(FolderStatus(kind:"csv",phase:.failed))
        try bitmap(board,"file-error",dir)
        board.showFileWait(nil)
        let empty = Snapshot(schema:1,capacity:100,quarantined:0,version:state.version,history:"enabled",
                             listener:false,listenerPid:nil,active:[],recent:[])
        board.apply(empty,failed:false,names:false,menu:false,updated:CalendarText.now)
        try bitmap(board,"welcome",dir)
        let startFile = board.subviews.compactMap { $0 as? NSButton }.first { !$0.isHidden && $0.title == L("Wait for a file…") }
        var fileRequested = false
        board.onNewFile = { fileRequested = true }
        startFile?.performClick(nil)
        require(fileRequested,"wait from empty dashboard")
        for (phase,filename) in [(FolderStatus.Phase.listening,"one-file"),(.ready,"one-ready"),(.timeout,"one-timeout")] {
            let pending = phase == .listening
            board.showFileWait(FolderStatus(kind:"csv",phase:phase,until:pending ? CalendarText.now+900 : nil))
            require(board.activeCount == (pending ? 1 : 0) && startFile?.isHidden == true,"temporary wait states")
            require(board.subviews.compactMap { $0 as? NSImageView }.contains { !$0.isHidden && $0.image != nil },
                    "empty state must display a file status symbol")
            require(!board.subviews.compactMap { $0 as? NSTextField }.contains {
                !$0.isHidden && $0.stringValue == L("No active watches")
            },"stale empty state")
            try bitmap(board,filename,dir)
        }
        board.showFileWait(nil)
        board.apply(nil,failed:true,names:false,menu:false,updated:nil)
        try bitmap(board,"offline",dir)
        let inboxes = try sample(inboxes:true)
        for dark in [false,true] {
            let theme = dark ? "dark" : "light"
            window.appearance = NSAppearance(named:dark ? .darkAqua : .aqua)
            for small in [false,true] {
                window.setContentSize(small ? Dashboard.minimumSize : Dashboard.initialSize)
                board.apply(inboxes,failed:false,names:true,menu:false,updated:CalendarText.now)
                require(board.visible.count == 4,"inbox status rows")
                try bitmap(board,"inbox-\(theme)-\(small ? "minimum" : "normal")",dir)
            }
        }
        for inbox in inboxes.active {
            let panel = Detail(inbox,now:CalendarText.now)
            sheet.setContentSize(panel.bounds.size)
            sheet.contentView = panel
            try bitmap(panel,"access-\(inbox.access!)",dir)
        }
        sheet.close()
        window.close()
        print("AppKit views passed")
    }

    static func main() throws {
        try model()
        let env = ProcessInfo.processInfo.environment
        if let path = env["AW_TEST_BUNDLE"] { try languages(path) }
        if let path = env["AW_TEST_HOME"] {
            let home = URL(fileURLWithPath:path, isDirectory:true)
            require(FileManager.default.fileExists(atPath:home.appendingPathComponent(".dashboard-fixture").path),
                    "isolated fixture missing")
            try monitor(home:home)
            try files(home:home)
        }
        if let dir = env["AW_RENDER_DIR"], let icon = env["AW_TEST_ICON"] {
            try views(dir: URL(fileURLWithPath:dir),icon:URL(fileURLWithPath:icon))
        }
    }
}
