// The dashboard understands only the CLI's small projection. No message model,
// raw watch file, session, command line or free-form error crosses this boundary.
import Foundation

private let italian = Locale.preferredLanguages.first?.hasPrefix("it") == true
func L(_ it: String, _ en: String) -> String { italian ? it : en }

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
        case .active: return L("Attive", "Active")
        case .attention: return L("Da verificare", "Needs review")
        case .history: return L("Cronologia", "History")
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
    case "wait": return L("Locale", "Local")
    default: return L("Altro", "Other")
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
        case .alerts: return L("Notifiche","Notifications")
        case .files: return L("File", "Files")
        case .agents: return L("Agenti", "Agents")
        case .web: return "Web"
        case .handoff: return L("Interventi", "Manual steps")
        case .process: return L("Processi", "Processes")
        case .signal: return L("Segnali", "Signals")
        case .usage: return L("Quote", "Usage")
        case .other: return L("Altro", "Other")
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
    let ending, action, issue: String?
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
        case "turn": return .agents
        case "signal": return .signal
        case "codex_usage", "agy_usage": return .usage
        default: return .other
        }
    }
    var origin: String {
        switch source {
        case "mail_set": return L("Gruppo Mail", "Mail set")
        case "app_alert": return L("Notifica app", "App notification")
        case _ where source.hasSuffix("_alert"): return L("Notifica ", "") + group.label + L("", " alert")
        case "codex_usage": return L("Quota Codex", "Codex usage")
        case "agy_usage": return L("Quota Antigravity", "Antigravity usage")
        case "beeper_requests": return L("Richieste Beeper", "Beeper requests")
        case "artifact": return L("File pronto", "File ready")
        case "log_line": return "Log"
        case "arrival": return L("Nuovo file", "New file")
        case "process": return L("Processo", "Process")
        case "turn": return agent(harness ?? "")
        case "signal": return L("Segnale", "Signal")
        case "handoff": return L("Passaggio manuale", "Manual step")
        case "check_in": return L("Rientro manuale", "Check-in")
        case "web_badge": return L("Contatore web","Web counter")
        case "window_badge": return L("Contatore app","App counter")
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
        "\(route)   ·   \(L("Ciclo", "Cycle")) \(cycle)"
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
        case "dispatching": return min(until ?? .max, min(changed, Int64.max - 951) + 951)
        default: return live ? until : nil
        }
    }
    func needsReview(_ now: Int64) -> Bool {
        guard action == nil else { return false }
        return issue != nil || ["retrying", "needs_host", "failed", "uncertain"].contains(phase)
            || ending == "failed" || ending == "interrupted" || (reviewAt.map { $0 <= now } ?? false)
    }

    func status(_ now: Int64) -> (text: String, tone: Tone) {
        if ending == "failed" { return (L("Errore origine","Source failed"), .red) }
        if ending == "interrupted" { return (L("Interrotta","Interrupted"), .orange) }
        if let action {
            switch action {
            case "stopped": return (L("Fermata", "Stopped"), .gray)
            case "rearmed": return (L("Riarmata", "Rearmed"), .blue)
            default: return (L("Chiusa", "Closed"), .gray)
            }
        }
        if let issue {
            switch issue {
            case "mail_access": return (L("Accesso Mail", "Mail access"), .orange)
            case "mail_reader": return (L("Lettore Mail", "Mail reader"), .orange)
            case "client_closed": return (L("App chiusa", "App closed"), .orange)
            case "unfiltered": return (L("Senza filtro", "Unfiltered"), .orange)
            case "page": return (L("Pagina in pausa","Page paused"), .orange)
            case "counter_stalled": return (L("Contatore fermo","Counter stalled"), .orange)
            case "session": return (L("Sessione", "Session"), .orange)
            case "listener": return (L("Servizio fermo", "Service offline"), .orange)
            default: return (L("Da verificare", "Needs review"), .orange)
            }
        }
        if let reviewAt, reviewAt <= now { return (L("Da verificare","Needs review"), .orange) }
        if allowsCheckIn(now) { return (L("Tocca a te", "Your turn"), .blue) }
        switch phase {
        case "armed": return (L("In ascolto", "Listening"), .green)
        case "starting": return (L("Avvio", "Starting"), .blue)
        case "retrying": return (L("Nuovo tentativo", "Retrying"), .orange)
        case "dispatching": return (L("In consegna", "Dispatching"), .blue)
        case "matched": return (L("Rilevata", "Matched"), .green)
        case "resumed": return (L("Ripresa", "Resumed"), .blue)
        case "queued": return (L("In coda", "Queued"), .blue)
        case "expired": return (L("Scaduta", "Expired"), .gray)
        case "failed": return (L("Errore", "Failed"), .red)
        default: return (L("Da verificare", "Needs review"), .orange)
        }
    }

    func note(_ now: Int64) -> String? {
        if let action {
            switch action {
            case "rearmed": return L("L’attesa è ripartita con un nuovo ciclo.", "The watch was rearmed for another cycle.")
            case "stopped": return L("Il monitoraggio è stato fermato.", "Monitoring was stopped.")
            default: return L("Ciclo chiuso. L’esito del lavoro va verificato alla fonte.", "Cycle closed. Check the actual outcome at the source.")
            }
        }
        switch issue {
        case "mail_access": return L("Verifica l’accesso completo al disco di Agent Wake Mail Reader.", "Check Full Disk Access for Agent Wake Mail Reader.")
        case "mail_reader": return L("Verifica la versione e l’accesso di Agent Wake Mail Reader.", "Check the version and access of Agent Wake Mail Reader.")
        case "client_closed": return L("Riapri l’app di origine e verifica la ripresa dell’attesa.", "Reopen the source app and check that the watch resumes.")
        case "listener": return L("Verifica il servizio con agent-wake doctor.", "Check the service with agent-wake doctor.")
        case "page": return L("Riapri la scheda originale e verifica il contatore.", "Return to the original tab and check its counter.")
        case "counter_stalled": return L("Il titolo ha smesso di scorrere. Verifica la casella e la sincronizzazione prima di riattivare l’attesa.",
                                         "The title stopped scrolling. Check the inbox and sync status before rearming.")
        case "unfiltered": return L("Il lettore attuale non può filtrare gli eventi di routine.", "This reader cannot filter routine events.")
        case "session": return L("Verifica la sessione di destinazione prima di riprovare.", "Verify the destination session before retrying.")
        default: break
        }
        if needsReview(now) {
            return L("Verifica la fonte e la sessione prima di riprovare.", "Check the source and session before retrying.")
        }
        if allowsCheckIn(now) {
            return L("Quando hai finito il passaggio manuale, chiedi di ricontrollare la fonte.",
                     "After the manual step, ask the waiting task to check the source again.")
        }
        if source.hasSuffix("_alert") {
            return L("Segnale di macOS per l’intera app. Controlla il profilo e il messaggio alla fonte.", "App-wide macOS alert. Verify the account and message at the source.")
        }
        switch phase {
        case "queued", "resumed": return L("La ripresa va confermata nella sessione di destinazione.", "Check the destination session to confirm the handoff.")
        case "matched": return L("Evento registrato. Il risultato resta disponibile per chi lo attende.", "Event recorded. The result is still available to its consumer.")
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
        if calendar.isDateInToday(date) { return "\(L("Oggi", "Today")) \(time)" }
        if calendar.isDateInTomorrow(date) { return "\(L("Domani", "Tomorrow")) \(time)" }
        if calendar.isDateInYesterday(date) { return "\(L("Ieri", "Yesterday")) \(time)" }
        if !calendar.isDate(date, equalTo: Date(), toGranularity: .year) {
            return date.formatted(date: .numeric, time: .omitted)
        }
        return "\(date.formatted(.dateTime.day().month(.abbreviated)))  \(time)"
    }
}
