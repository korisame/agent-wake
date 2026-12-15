// Only the installed CLI understands or locks the store. AppKit receives its
// data on the main queue after a bounded query on a serial worker.
import Darwin
import Foundation

enum ArchiveChange: String { case enable, pause, clear }
enum DashboardError: Error { case unsafeInstall, failed, tooMuchData }

struct DashboardCLI {
    let home: URL
    var root: URL { home.appendingPathComponent("Library/Application Support/Agent Wake") }
    var executable: URL { home.appendingPathComponent(".local/bin/agent-wake") }

    private func check(_ url: URL, file: Bool = false, privateMode: Bool = false) throws {
        var info = stat()
        guard lstat(url.path, &info) == 0, info.st_uid == geteuid(),
              info.st_mode & S_IFMT == (file ? S_IFREG : S_IFDIR),
              info.st_mode & (privateMode ? 0o077 : 0o022) == 0,
              !file || (info.st_nlink == 1 && info.st_mode & 0o100 != 0)
        else { throw DashboardError.unsafeInstall }
    }

    func directories() throws -> [URL] {
        try check(home)
        for path in ["Library", "Library/Application Support"] {
            try check(home.appendingPathComponent(path))
        }
        let folders = [root] + ["pending", "results", "quarantine"].map { root.appendingPathComponent($0) }
        for folder in folders { try check(folder, privateMode: true) }
        return folders
    }

    func command(_ arguments: [String]) throws -> Process {
        _ = try directories()
        try check(home.appendingPathComponent(".local"))
        try check(home.appendingPathComponent(".local/bin"))
        try check(executable, file: true)
        let process = Process()
        process.executableURL = executable
        process.currentDirectoryURL = home
        process.arguments = arguments
        process.environment = ["HOME": home.path, "PATH": "/usr/bin:/bin"]
        process.standardInput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        return process
    }

    private func run(_ arguments: [String]) throws -> Data {
        let process = try command(arguments)
        let pipe = Pipe()
        process.standardOutput = pipe
        try process.run()
        let timeout = DispatchWorkItem { [weak process] in
            if let process, process.isRunning { process.terminate() }
        }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 6, execute: timeout)
        defer {
            timeout.cancel()
            if process.isRunning { process.terminate() }
            process.waitUntilExit()
        }
        var result = Data()
        while let chunk = try pipe.fileHandleForReading.read(upToCount: 65536), !chunk.isEmpty {
            guard result.count + chunk.count <= 8 * 1024 * 1024 else { throw DashboardError.tooMuchData }
            result.append(chunk)
        }
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw DashboardError.failed }
        return result
    }

    func load(names: Bool) throws -> Snapshot {
        let state = try Snapshot.decode(run(names ? ["dashboard","--names"] : ["dashboard"]))
        return names ? state : state.anonymous()
    }

    func change(_ option: ArchiveChange) throws {
        struct Receipt: Decodable { let updated: Bool }
        let data = try run(["dashboard","--history", option.rawValue])
        guard try JSONDecoder().decode(Receipt.self, from: data).updated else { throw DashboardError.failed }
    }

    func checkIn(_ watch: Watch) throws {
        struct Receipt: Decodable { let id: String; let generation: UInt32; let recorded: Bool }
        guard watch.allowsCheckIn(CalendarText.now), UUID(uuidString:watch.id) != nil
        else { throw DashboardError.failed }
        let data = try run(["check-in",watch.id,"--generation",String(watch.generation)])
        let result = try JSONDecoder().decode(Receipt.self,from:data)
        guard result.id == watch.id, result.generation == watch.generation, result.recorded
        else { throw DashboardError.failed }
    }

    func stopPending(_ watch: Watch) throws {
        struct Receipt: Decodable { let id, state: String; let generation: UInt32 }
        guard watch.stoppable, UUID(uuidString:watch.id) != nil, watch.generation > 0
        else { throw DashboardError.failed }
        let data = try run(["stop",watch.id,"--generation",String(watch.generation),"--pending-only"])
        let result = try JSONDecoder().decode(Receipt.self,from:data)
        guard result.id == watch.id, result.generation == watch.generation,
              result.state == "stopped" || result.state == "absent" else { throw DashboardError.failed }
        let current = try load(names:false)
        guard !(current.active + current.recent).contains(where: { $0.id == watch.id && $0.action == nil })
        else { throw DashboardError.failed }
    }
}

// Only the serial reader touches this table. On a redirected or protected
// home, even opening a directory for notifications may wait for macOS.
private final class DirectorySubscriptions {
    private var sources: [URL: DispatchSourceFileSystemObject] = [:]
    private let openFolder: (URL) -> Int32

    init(openFolder: @escaping (URL) -> Int32) { self.openFolder = openFolder }

    func connect(_ paths: [URL], on queue: DispatchQueue, changed: @escaping () -> Void) throws {
        dispatchPrecondition(condition: .onQueue(queue))
        for path in paths where sources[path] == nil {
            let fd = openFolder(path)
            guard fd >= 0 else { throw DashboardError.failed }
            let invalid: DispatchSource.FileSystemEvent = [.delete, .rename, .revoke]
            let source = DispatchSource.makeFileSystemObjectSource(fileDescriptor: fd,
                eventMask: invalid.union([.write, .attrib]), queue: queue)
            source.setCancelHandler { close(fd) }
            source.setEventHandler { [weak self] in
                guard let self, let current = self.sources[path], current.handle == fd else { return }
                if !current.data.intersection(invalid).isEmpty {
                    self.sources.removeValue(forKey: path)?.cancel()
                }
                changed()
            }
            sources[path] = source
            source.resume()
        }
    }

    func cancel() {
        for source in sources.values { source.cancel() }
        sources.removeAll()
    }
}

// This object lives on the main queue. A burst produces one read, plus one
// trailing read if the store changed during that read. No periodic timers.
final class Monitor {
    private let cli: DashboardCLI
    private let worker = DispatchQueue(label: "local.agent-wake.dashboard.read", qos: .userInitiated)
    private let publish: (Result<Snapshot, Error>) -> Void
    private let subscriptions: DirectorySubscriptions
    private var listener: DispatchSourceProcess?
    private var listenerPID: Int32?
    private var scheduled: DispatchWorkItem?
    private var busy = false
    private var again = false
    private var stopped = false
    private var names = false
    private var privacyEpoch = 0

    init(home: URL, openFolder: @escaping (URL) -> Int32 = {
        open($0.path, O_EVTONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
    }, publish: @escaping (Result<Snapshot, Error>) -> Void) {
        cli = DashboardCLI(home: home)
        subscriptions = DirectorySubscriptions(openFolder: openFolder)
        self.publish = publish
    }

    func stop() {
        guard !stopped else { return }
        stopped = true
        scheduled?.cancel()
        scheduled = nil
        worker.async { [subscriptions] in subscriptions.cancel() }
        listener?.cancel()
        listener = nil
    }

    deinit { stop() }

    private func observeListener(_ pid: Int32?) {
        guard listenerPID != pid else { return }
        listener?.cancel()
        listener = nil
        listenerPID = pid
        guard let pid, pid > 1 else { return }
        let source = DispatchSource.makeProcessSource(identifier: pid, eventMask: .exit, queue: .main)
        source.setEventHandler { [weak self] in self?.schedule() }
        listener = source
        source.resume()
    }

    private func schedule() {
        guard !stopped && scheduled == nil else { return }
        let task = DispatchWorkItem { [weak self] in self?.refresh() }
        scheduled = task
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(180), execute: task)
    }

    func refresh(names: Bool? = nil) {
        guard !stopped else { return }
        if let names, names != self.names {
            self.names = names
            privacyEpoch &+= 1
        }
        scheduled?.cancel()
        scheduled = nil
        guard !busy else { again = true; return }
        busy = true
        let changed = { [weak self] in
            DispatchQueue.main.async { [weak self] in self?.schedule() }
        }
        worker.async { [weak self, cli, subscriptions, worker, names = self.names, privacyEpoch] in
            let result = Result {
                try subscriptions.connect(cli.directories(), on: worker, changed: changed)
                return try cli.load(names: names)
            }
            DispatchQueue.main.async { [weak self] in
                guard let self, !self.stopped else { return }
                self.busy = false
                if self.privacyEpoch == privacyEpoch {
                    if case let .success(state) = result { self.observeListener(state.listenerPid) }
                    self.publish(result)
                }
                if self.again { self.again = false; self.schedule() }
            }
        }
    }

    enum Change {
        case archive(ArchiveChange)
        case stop(Watch)
        case checkIn(Watch)
    }
    func change(_ option: Change, then: @escaping (Bool) -> Void) {
        worker.async { [weak self, cli] in
            let ok: Bool
            switch option {
            case let .archive(change): ok = (try? cli.change(change)) != nil
            case let .stop(watch): ok = (try? cli.stopPending(watch)) != nil
            case let .checkIn(watch): ok = (try? cli.checkIn(watch)) != nil
            }
            DispatchQueue.main.async { [weak self] in
                guard let self, !self.stopped else { return }
                self.refresh()
                then(ok)
            }
        }
    }
}
