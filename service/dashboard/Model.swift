// The dashboard understands only the CLI's small projection. No message model,
// raw watch file, session, command line or free-form error crosses this boundary.
import Foundation

struct DashboardLaunch {
    let menuOnly: Bool
    let showIcon: Bool

    init(arguments: [String], savedIcon: Bool) {
        menuOnly = arguments.dropFirst().contains("--menu-bar")
        showIcon = menuOnly || savedIcon
    }
}

enum NamePrivacy {
    static let key = "hideCaseNames"
    // Only an explicit opt-in permits a named snapshot of the open window.
    static func visible(hidden: Bool?, window: Bool) -> Bool {
        window && hidden == false
    }
}

enum Page: Int, CaseIterable {
    case active, attention, history

    var title: String {
        switch self {
        case .active: return L("Active")
        case .attention: return L("Needs review")
        case .history: return L("History")
        }
    }
    var symbol: String {
        switch self {
        case .active: return "waveform.path.ecg"
        case .attention: return "exclamationmark.circle"
        case .history: return "clock.arrow.circlepath"
        }
    }
}

// Preserve distinctions between the observed source and the destination.
private func agent(_ key: String) -> String {
    switch key {
    case "codex": return "Codex"
    case "agy": return "Antigravity"
    case "agy_app": return "Antigravity App"
    case "agy_ide": return "Antigravity IDE"
    case "hermes": return "Hermes"
    case "claude": return "Claude Code"
    case "grok": return "Grok Build"
    case "opencode": return "OpenCode"
    case "wait": return L("Local")
    default: return L("Other")
    }
}

enum SourceGroup: CaseIterable {
    case mail, outlook, beeper, whatsapp, telegram, instagram, alerts, files, agents, handoff, web, process, signal, usage, other
    var label: String {
        switch self {
        case .mail: return "Mail"
        case .beeper: return "Beeper"
        case .whatsapp: return "WhatsApp"
        case .outlook: return "Outlook"
        case .telegram: return "Telegram"
        case .instagram: return "Instagram"
        case .alerts: return L("Notifications")
        case .files: return L("Files")
        case .agents: return L("Agents")
        case .web: return L("Web")
        case .handoff: return L("Manual steps")
        case .process: return L("Processes")
        case .signal: return L("Signals")
        case .usage: return L("Usage")
        case .other: return L("Other")
        }
    }
    var symbol: String {
        switch self {
        case .mail: return "envelope"
        case .beeper: return "bubble.left.and.bubble.right"
        case .whatsapp: return "message"
        case .outlook: return "envelope.badge"
        case .telegram: return "paperplane"
        case .instagram: return "camera"
        case .alerts: return "bell"
        case .files: return "doc"
        case .agents: return "cpu"
        case .web: return "globe"
        case .handoff: return "hand.tap"
        case .process: return "terminal"
        case .signal: return "antenna.radiowaves.left.and.right"
        case .usage: return "chart.bar"
        case .other: return "circle.dashed"
        }
    }
}

enum Tone { case green, orange, red, blue, gray }

struct Watch: Decodable, Equatable {
    let id: String
    let generation: UInt32
    let source, target: String
    let harness: String?
    let phase: String
    let since, changed, at: Int64
    let until: Int64?
    let stopAfter: UInt32?
    let skipped: UInt64
    let ending, action, issue, access: String?
    let canStop, canCheckIn: Bool?
    var name: String?

    var key: String { "\(id).\(generation)" }
    var group: SourceGroup {
        switch source {
        case "mail", "mail_set": return .mail
        case "beeper", "beeper_requests": return .beeper
        case "whatsapp", "whatsapp_alert": return .whatsapp
        case "outlook_alert": return .outlook
        case "telegram_alert": return .telegram
        case "instagram_alert": return .instagram
        case "app_alert", "window_badge": return .alerts
        case "file", "artifact", "arrival", "log_line": return .files
        case "process": return .process
        case "handoff", "check_in": return .handoff
        case "web_badge": return .web
        case "http_json": return .web
        case "turn": return .agents
        case "signal": return .signal
        case "codex_usage", "agy_usage": return .usage
        default: return .other
        }
    }
    var origin: String {
        switch source {
        case "mail_set": return L("Mail set")
        case "app_alert": return L("App notification")
        case _ where source.hasSuffix("_alert"): return L("{0} alert", group.label)
        case "codex_usage": return L("Codex usage")
        case "agy_usage": return L("Antigravity usage")
        case "beeper_requests": return L("Beeper requests")
        case "artifact": return L("File ready")
        case "log_line": return L("Log")
        case "arrival": return L("New file")
        case "process": return L("Process")
        case "turn": return agent(harness ?? "")
        case "signal": return L("Signal")
        case "handoff": return L("Manual step")
        case "check_in": return L("Check-in")
        case "web_badge": return L("Web counter")
        case "http_json": return L("HTTP JSON")
        case "window_badge": return L("App counter")
        default: return group.label
        }
    }
    var destination: String { agent(target) }
    var shortID: String { String(id.prefix(8)).uppercased() }
    var title: String {
        guard let name, !name.isEmpty else { return "\(origin) · \(shortID)" }
        let clean = name.split(whereSeparator: { $0 == "-" || $0 == "_" }).joined(separator: " ")
        guard let first = clean.first else { return "\(origin) · \(shortID)" }
        return first.uppercased() + clean.dropFirst()
    }
    var cycle: String {
        if let stopAfter { return "\(generation) / \(stopAfter)" }
        return String(generation)
    }
    var route: String { "\(origin)  →  \(destination)" }
    var subtitle: String {
        "\(route)   ·   \(L("Cycle")) \(cycle)"
    }
    var live: Bool {
        action == nil && ["starting","armed","retrying","needs_host","dispatching"].contains(phase)
    }
    var stoppable: Bool { live && phase != "dispatching" && canStop == true }

    func allowsCheckIn(_ now: Int64) -> Bool {
        source == "check_in" && canCheckIn == true && stoppable && phase == "armed"
            && generation == 1 && stopAfter == 1 && (until ?? 0) > now && issue == nil
    }

    // The two age thresholds mirror doctor. A single deadline may update the
    // screen even when a stuck listener emits no more filesystem events.
    var reviewAt: Int64? {
        guard action == nil else { return nil }
        switch phase {
        case "queued", "resumed": return changed > 0 ? min(changed, Int64.max - 901) + 901 : nil
        case "matched" where target == "codex" || target == "agy_app":
            return changed > 0 ? min(changed, Int64.max - 901) + 901 : nil
        case "dispatching": return min(until ?? .max, min(changed, Int64.max - 951) + 951)
        default: return live ? until : nil
        }
    }
    func needsReview(_ now: Int64) -> Bool {
        guard action == nil else { return false }
        return issue != nil || access == "login_required" || access == "source_lost"
            || ["retrying", "needs_host", "failed", "uncertain"].contains(phase)
            || ending == "failed" || ending == "interrupted" || (reviewAt.map { $0 <= now } ?? false)
    }

    func status(_ now: Int64) -> (text: String, tone: Tone) {
        if ending == "failed" { return (L("Source failed"), .red) }
        if ending == "interrupted" { return (L("Interrupted"), .orange) }
        if let action {
            switch action {
            case "stopped": return (L("Stopped"), .gray)
            case "rearmed": return (L("Rearmed"), .blue)
            default: return (L("Closed"), .gray)
            }
        }
        if let issue {
            switch issue {
            case "mail_access": return (L("Mail access"), .orange)
            case "mail_reader": return (L("Mail reader"), .orange)
            case "client_closed": return (L("App closed"), .orange)
            case "unfiltered": return (L("Unfiltered"), .orange)
            case "page": return (L("Page paused"), .orange)
            case "counter_stalled": return (L("Counter stalled"), .orange)
            case "session": return (L("Session"), .orange)
            case "listener": return (L("Service offline"), .orange)
            default: return (L("Needs review"), .orange)
            }
        }
        if access == "login_required" { return (L("Sign-in required"), .orange) }
        if access == "source_lost" { return (L("Window lost"), .orange) }
        if let reviewAt, reviewAt <= now { return (L("Needs review"), .orange) }
        if access == "waiting_for_inbox" { return (L("Waiting for sign-in"), .blue) }
        if access == "inbox_returned" { return (L("Inbox available"), .green) }
        if allowsCheckIn(now) { return (L("Your turn"), .blue) }
        switch phase {
        case "armed": return (L("Listening"), .green)
        case "starting": return (L("Starting"), .blue)
        case "retrying": return (L("Retrying"), .orange)
        case "dispatching": return (L("Dispatching"), .blue)
        case "matched": return (L("Matched"), .green)
        case "resumed": return (L("Resumed"), .blue)
        case "queued": return (L("Queued"), .blue)
        case "expired": return (L("Expired"), .gray)
        case "failed": return (L("Failed"), .red)
        default: return (L("Needs review"), .orange)
        }
    }

    func note(_ now: Int64) -> String? {
        if let action {
            switch action {
            case "rearmed": return L("The watch was rearmed for another cycle.")
            case "stopped": return L("Monitoring was stopped.")
            default: return L("Cycle closed. Check the actual outcome at the source.")
            }
        }
        switch issue {
        case "mail_access": return L("Check Full Disk Access for Agent Wake Mail Reader.")
        case "mail_reader": return L("Check the version and access of Agent Wake Mail Reader.")
        case "client_closed": return L("Reopen the source app and check that the watch resumes.")
        case "listener": return L("Check the service with agent-wake doctor.")
        case "page": return L("Return to the original tab and check its counter.")
        case "counter_stalled": return L("The title stopped scrolling. Check the inbox and sync status before rearming.")
        case "unfiltered": return L("This reader cannot filter routine events.")
        case "session": return L("Verify the destination session before retrying.")
        default: break
        }
        if issue == nil {
            switch access {
            case "login_required", "waiting_for_inbox":
                return L("Use the same window to sign in and leave the inbox open.")
            case "source_lost":
                return L("Check the original browser window before starting a new watch.")
            default: break
            }
        }
        if needsReview(now) {
            return L("Check the source and session before retrying.")
        }
        if access == "inbox_returned" {
            return L("The inbox is visible again. The unread count may be unchanged.")
        }
        if allowsCheckIn(now) {
            return L("After the manual step, ask the waiting task to check the source again.")
        }
        if source.hasSuffix("_alert") {
            return L("App-wide macOS alert. Verify the account and message at the source.")
        }
        switch phase {
        case "queued", "resumed": return L("Check the destination session to confirm the handoff.")
        case "matched": return L("Event recorded. The result is still available to its consumer.")
        default: return nil
        }
    }

    func matches(_ query: String) -> Bool {
        let text = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty || [title, name ?? "", route, id, group.label].contains { $0.localizedCaseInsensitiveContains(text) }
    }
}

struct Snapshot: Decodable, Equatable {
    let schema, capacity, quarantined: Int
    let version, history: String
    let listener: Bool
    let listenerPid: Int32?
    var active, recent: [Watch]

    static func decode(_ data: Data) throws -> Self {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let state = try decoder.decode(Self.self, from: data)
        guard state.schema == 1, state.capacity > 0,
              state.active.allSatisfy(\.live), !state.recent.contains(where: \.live),
              (state.active + state.recent).allSatisfy({ UUID(uuidString: $0.id) != nil && $0.generation > 0 })
        else { throw CocoaError(.coderReadCorrupt) }
        return state
    }

    func anonymous() -> Self {
        var copy = self
        for i in copy.active.indices { copy.active[i].name = nil }
        for i in copy.recent.indices { copy.recent[i].name = nil }
        return copy
    }

    func watches(_ page: Page, now: Int64) -> [Watch] {
        switch page {
        case .history: return recent
        case .attention: return (active + recent).filter { $0.needsReview(now) }
        case .active:
            return active.sorted {
                let lhs = $0.needsReview(now), rhs = $1.needsReview(now)
                if lhs != rhs { return lhs }
                if $0.until != $1.until { return ($0.until ?? .max) < ($1.until ?? .max) }
                if $0.changed != $1.changed { return $0.changed > $1.changed }
                return $0.id < $1.id
            }
        }
    }

    var saved: Int { recent.filter { $0.action != nil }.count }

    func nextChange(after now: Int64) -> Int64? {
        (active + recent).compactMap(\.reviewAt).filter { $0 > now }.min()
    }
}

enum CalendarText {
    static var now: Int64 { Int64(Date().timeIntervalSince1970) }

    static func format(_ stamp: Int64?, full: Bool = false) -> String {
        guard let stamp, stamp > 0 && stamp < 253402300800 else { return "—" }
        let date = Date(timeIntervalSince1970: TimeInterval(stamp))
        let calendar = Calendar.autoupdatingCurrent
        if full { return date.formatted(date: .abbreviated, time: .standard) }
        let time = date.formatted(date: .omitted, time: .shortened)
        if calendar.isDateInToday(date) { return L("Today {0}", time) }
        if calendar.isDateInTomorrow(date) { return L("Tomorrow {0}", time) }
        if calendar.isDateInYesterday(date) { return L("Yesterday {0}", time) }
        if !calendar.isDate(date, equalTo: Date(), toGranularity: .year) {
            return date.formatted(date: .numeric, time: .omitted)
        }
        return "\(date.formatted(.dateTime.day().month(.abbreviated)))  \(time)"
    }
}
