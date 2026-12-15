// One temporary file wait. The subprocess owns the filesystem subscription.
// Only a verified match can offer a user-initiated reveal in Finder.
import AppKit

struct FolderRequest {
    let folder: URL
    let kind: String
    let seconds: Int

    init?(folder: URL, kind: String, seconds: Int) {
        let value = kind.trimmingCharacters(in:.whitespacesAndNewlines)
        let suffix = value.hasPrefix(".") ? String(value.dropFirst()) : value
        guard folder.isFileURL, !folder.path.isEmpty, folder.path != "/",
              (1...86400).contains(seconds), (1...16).contains(suffix.utf8.count),
              suffix.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) }),
              !["part","partial","download","crdownload","opdownload","filepart","icloud","tmp","temp","swp"].contains(suffix.lowercased())
        else { return nil }
        self.folder = folder
        self.kind = suffix.lowercased()
        self.seconds = seconds
    }
}

struct FolderStatus: Equatable {
    enum Phase { case starting, listening, stopping, ready, timeout, failed }
    let kind: String
    let phase: Phase
    var until: Int64?

    var pending: Bool { phase == .starting || phase == .listening || phase == .stopping }
    var label: String {
        switch phase {
        case .starting: return L("Preparazione…","Starting…")
        case .listening: return L("In ascolto","Listening")
        case .stopping: return L("Arresto…","Stopping…")
        case .ready: return L("Nuovo file rilevato","New file detected")
        case .timeout: return L("Tempo scaduto","Timed out")
        case .failed: return L("Verifica la cartella e i permessi","Check folder and access")
        }
    }

    var tone: Tone {
        switch phase {
        case .ready: return .green
        case .timeout, .failed: return .orange
        default: return .blue
        }
    }
}

final class FolderWait {
    // The main queue owns the process handle and the cancellation flag.
    // Wait for pipe data on a separate queue so a long wait cannot delay
    // a refresh, stop request, permission prompt or other dashboard command.
    private let cli: DashboardCLI
    private let request: FolderRequest
    private var process: Process?
    private var cancelled = false
    private var started = false

    enum Result: Equatable { case listening, ready(URL), timeout, failed, stopped }

    init(cli: DashboardCLI, request: FolderRequest) {
        self.cli = cli
        self.request = request
    }

    func cancel() {
        dispatchPrecondition(condition:.onQueue(.main))
        cancelled = true
        if let process, process.isRunning { process.terminate() }
    }

    func start(_ receive: @escaping (Result) -> Void) {
        dispatchPrecondition(condition:.onQueue(.main))
        guard !started else { return }
        started = true
        if cancelled { receive(.stopped); return }
        DispatchQueue(label:"local.agent-wake.dashboard.file",qos:.utility).async {
            let end = (try? self.listen(receive)) ?? .failed
            DispatchQueue.main.async {
                self.process = nil
                if case .ready = end { receive(end) }
                else { receive(self.cancelled ? .stopped : end) }
            }
        }
    }

    private struct Receipt: Decodable {
        let source, state: String
        let path: String?
    }

    private func listen(_ receive: @escaping (Result) -> Void) throws -> Result {
        // macOS can spell the same directory /var/... or /private/var/...
        // Capture its identity before launch and compare both ends on return.
        var folder = stat()
        guard lstat(request.folder.path,&folder) == 0, folder.st_mode & S_IFMT == S_IFDIR else { return .failed }
        let child = try cli.command(["listen", "--ready", "--include-path",
            "--parent-pid", String(ProcessInfo.processInfo.processIdentifier),
            "--timeout", String(request.seconds), "arrival", request.folder.path,
            "--extension", request.kind, "--quiet-ms", "1500"])
        let pipe = Pipe()
        child.standardOutput = pipe
        try child.run()
        defer {
            if child.isRunning { child.terminate() }
            child.waitUntilExit()
        }
        DispatchQueue.main.async {
            self.process = child
            if self.cancelled { self.cancel() }
        }
        var buffer = Data()
        var listening = false
        var final: Receipt?
        // A short read is intentional. Foundation can wait for all 8192 bytes
        // or EOF, which would hide the first receipt until the job had ended.
        var bytes = [UInt8](repeating:0,count:4096)
        while true {
            let count = bytes.withUnsafeMutableBytes { raw in
                Darwin.read(pipe.fileHandleForReading.fileDescriptor,raw.baseAddress,raw.count)
            }
            if count < 0 && errno == EINTR { continue }
            guard count >= 0 else { throw DashboardError.failed }
            if count == 0 { break }
            buffer.append(contentsOf:bytes.prefix(count))
            guard buffer.count <= 8192 else { throw DashboardError.tooMuchData }
            while let newline = buffer.firstIndex(of:10) {
                let row = try JSONDecoder().decode(Receipt.self,from:buffer[..<newline])
                buffer.removeSubrange(...newline)
                guard row.source == "arrival", final == nil else { throw DashboardError.failed }
                if row.state == "listening" && !listening && row.path == nil {
                    listening = true
                    DispatchQueue.main.async { if !self.cancelled { receive(.listening) } }
                } else if row.state == "matched" || row.state == "timeout" {
                    final = row
                } else { throw DashboardError.failed }
            }
        }
        child.waitUntilExit()
        guard buffer.isEmpty, let final, child.terminationReason == .exit else { return .failed }
        if final.state == "timeout" && child.terminationStatus == 124 && final.path == nil { return .timeout }
        guard child.terminationStatus == 0, final.state == "matched", let path = final.path, path.hasPrefix("/")
        else { return .failed }
        let url = URL(fileURLWithPath:path,isDirectory:false)
        var parent = stat(), current = stat(), file = stat()
        guard lstat(url.deletingLastPathComponent().path,&parent) == 0,
              lstat(request.folder.path,&current) == 0,
              [parent,current].allSatisfy({ $0.st_mode & S_IFMT == S_IFDIR &&
                  $0.st_dev == folder.st_dev && $0.st_ino == folder.st_ino }),
              lstat(url.path,&file) == 0, file.st_mode & S_IFMT == S_IFREG, file.st_nlink == 1,
              url.pathExtension.lowercased() == request.kind, !url.lastPathComponent.hasPrefix("."),
              !url.lastPathComponent.hasPrefix("~$"), !url.lastPathComponent.unicodeScalars.contains(where:CharacterSet.controlCharacters.contains)
        else { return .failed }
        return .ready(url.deletingLastPathComponent().resolvingSymlinksInPath()
            .appendingPathComponent(url.lastPathComponent,isDirectory:false))
    }
}

// The chooser never stores a recent extension list, folder path or receipt.
final class FolderOptions: Canvas {
    let format = NSComboBox()
    let duration = NSSegmentedControl()
    private let times = [900, 3600, 21600, 86400]

    init() {
        super.init(frame:NSRect(x:0,y:0,width:452,height:77))
        let extensionLabel = label(L("Estensione","Extension"),size:13,alignment:.right)
        let timeoutLabel = label(L("Durata massima","Time limit"),size:13,alignment:.right)
        extensionLabel.frame = NSRect(x:0,y:8,width:163,height:22)
        timeoutLabel.frame = NSRect(x:0,y:41,width:163,height:22)
        format.addItems(withObjectValues:["pdf","csv","xlsx","docx","zip","jpg","png","mp4","mov","dmg","json"])
        format.stringValue = "pdf"
        format.frame = NSRect(x:175,y:6,width:249,height:26)
        format.setAccessibilityLabel(extensionLabel.stringValue)
        duration.segmentCount = times.count
        duration.segmentStyle = .rounded
        duration.trackingMode = .selectOne
        for (index,seconds) in times.enumerated() {
            let suffix = seconds >= 3600 ? "h" : "min"
            duration.setLabel("\(seconds >= 3600 ? seconds/3600 : seconds/60) \(suffix)",forSegment:index)
        }
        duration.selectedSegment = 1
        duration.frame = NSRect(x:172,y:36,width:256,height:29)
        duration.setAccessibilityLabel(timeoutLabel.stringValue)
        addSubview(format)
        addSubview(duration)
    }
    required init?(coder:NSCoder) { nil }

    func request(_ folder: URL) -> FolderRequest? {
        let idx = duration.selectedSegment
        guard times.indices.contains(idx) else { return nil }
        return FolderRequest(folder:folder,kind:format.stringValue,seconds:times[idx])
    }
}

final class FolderBanner: Canvas {
    var onAction: (() -> Void)?
    var onReveal: (() -> Void)?
    private let glyph = NSImageView()
    private let reveal = NSButton()
    private let action = NSButton()
    private lazy var text = label("",size:13,weight:.semibold)
    private lazy var time = label("",size:12,color:Ink.secondary)
    private var tone = Tone.blue

    init() {
        super.init(frame:.zero)
        for button in [reveal,action] {
            button.target = self
            button.bezelStyle = .rounded
            button.controlSize = .small
            addSubview(button)
        }
        action.action = #selector(act)
        reveal.action = #selector(showFile)
        reveal.title = L("Mostra nel Finder","Show in Finder")
        addSubview(glyph)
    }
    required init?(coder:NSCoder) { nil }
    @objc private func act() { onAction?() }
    @objc private func showFile() { onReveal?() }

    func show(_ state: FolderStatus) {
        tone = state.tone
        let ready = state.phase == .ready
        let symbol = ready ? "checkmark.circle" : state.pending ? "clock" : "exclamationmark.circle"
        glyph.image = Ink.symbol(symbol,size:17,color:Ink.tone(tone))
        text.stringValue = "\(state.kind.uppercased())  ·  \(state.label)"
        time.stringValue = state.until.map { CalendarText.format($0) } ?? ""
        text.toolTip = text.stringValue
        reveal.isHidden = !ready
        action.isEnabled = state.phase != .stopping
        action.title = state.pending ? L("Ferma","Stop") : L("Chiudi","Dismiss")
        needsLayout = true
        needsDisplay = true
    }

    override func layout() {
        super.layout()
        glyph.frame = NSRect(x:13,y:11,width:22,height:22)
        let end = bounds.width-10
        let w = max(66,action.fittingSize.width)
        action.frame = NSRect(x:end-w,y:10,width:w,height:25)
        var edge = action.frame.minX-5
        if !reveal.isHidden {
            let width = reveal.fittingSize.width
            reveal.frame = NSRect(x:edge-width,y:10,width:width,height:25)
            edge -= width+7
        }
        let stamp = time.stringValue.isEmpty ? 0 : min(164,time.fittingSize.width+10)
        time.frame = NSRect(x:edge-stamp,y:13,width:stamp,height:19)
        text.frame = NSRect(x:44,y:12,width:max(0,edge-stamp-50),height:21)
    }

    override func draw(_ dirtyRect:NSRect) {
        Ink.round(bounds,Ink.tone(tone).withAlphaComponent(0.09),10)
    }
}
