import EventKit
import Foundation

public struct CalendarKey: Hashable, Codable, Sendable {
    public let source: String
    public let calendar: String
}

public struct CalendarChoice: Sendable {
    public let key: CalendarKey
    public let sourceTitle: String
    public let title: String
}

public struct Occurrence: Sendable {
    public let key: CalendarKey
    public let title: String
    public let start: Date
    public let end: Date
    public let allDay: Bool
}

public enum CalendarFailure: Error {
    case accessRequired, unavailable, invalidSelection, invalidWindow
}

protocol CalendarReader {
    func hasAccess() -> Bool
    func choices() -> [CalendarChoice]
    func enumerate(_ key: CalendarKey, from: Date, until: Date,
                   visit: @escaping (Occurrence) -> Bool) throws
}

public struct CalendarsOnThisMac {
    private let reader: any CalendarReader

    public init() { reader = MacReader() }
    init(reader: any CalendarReader) { self.reader = reader }

    // Only call after the user explicitly accepts the full-access disclosure.
    public static func requestAccess() async throws {
        try Task.checkCancellation()
        let granted: Bool
        do {
            granted = try await EKEventStore().requestFullAccessToEvents()
        } catch {
            try Task.checkCancellation()
            throw CalendarFailure.unavailable
        }
        try Task.checkCancellation()
        guard granted else { throw CalendarFailure.accessRequired }
    }

    private func check() throws {
        try Task.checkCancellation()
        guard reader.hasAccess() else { throw CalendarFailure.accessRequired }
    }

    public func discover() throws -> [CalendarChoice] {
        try check()
        let choices = reader.choices()
        try check()
        return choices
    }

    // The host supplies only saved selections, never launcher text or calendar names.
    public func fetch(selected: Set<CalendarKey>, now: Date, remaining: Int) throws -> [Occurrence] {
        try check()
        guard selected.count <= 32 else { throw CalendarFailure.invalidSelection }
        guard !selected.isEmpty, remaining > 0 else { return [] }
        let until = now.addingTimeInterval(7 * 86_400)
        guard now.timeIntervalSince1970.isFinite, until > now else {
            throw CalendarFailure.invalidWindow
        }
        let choices = try discover().filter { selected.contains($0.key) }
        guard choices.count == selected.count, Set(choices.map(\.key)) == selected else {
            throw CalendarFailure.invalidSelection
        }

        var rows: [Occurrence] = []
        for choice in choices {
            try check()
            var scanned = 0
            try reader.enumerate(choice.key, from: now, until: until) { event in
                guard !Task.isCancelled, scanned < 50 else { return false }
                scanned += 1
                if event.key == choice.key, event.start < until, event.end > now,
                   event.end >= event.start {
                    rows.append(event)
                }
                return scanned < 50
            }
        }
        try check()
        rows.sort { $0.start < $1.start }
        return Array(rows.prefix(remaining))
    }
}

private struct MacReader: CalendarReader {
    func hasAccess() -> Bool {
        EKEventStore.authorizationStatus(for: .event) == .fullAccess
    }

    private func key(_ calendar: EKCalendar) -> CalendarKey? {
        guard let source = calendar.source, !source.sourceIdentifier.isEmpty,
              !calendar.calendarIdentifier.isEmpty else { return nil }
        return CalendarKey(source: source.sourceIdentifier, calendar: calendar.calendarIdentifier)
    }

    func choices() -> [CalendarChoice] {
        let store = EKEventStore()
        return store.calendars(for: .event).compactMap { calendar in
            guard let id = key(calendar), let source = calendar.source else { return nil }
            return CalendarChoice(key: id, sourceTitle: source.title, title: calendar.title)
        }
    }

    func enumerate(_ id: CalendarKey, from: Date, until: Date,
                   visit: @escaping (Occurrence) -> Bool) throws {
        let store = EKEventStore()
        guard let calendar = store.calendar(withIdentifier: id.calendar),
              key(calendar) == id, calendar.allowedEntityTypes.contains(.event) else {
            throw CalendarFailure.invalidSelection
        }
        // A nil calendar list would search every calendar.
        let predicate = store.predicateForEvents(withStart: from, end: until, calendars: [calendar])
        store.enumerateEvents(matching: predicate) { event, stop in
            if Task.isCancelled {
                stop.pointee = true
                return
            }
            guard event.status != .canceled, let owner = event.calendar, self.key(owner) == id,
                  let start = event.startDate, let end = event.endDate else { return }
            let row = Occurrence(key: id, title: event.title ?? "", start: start,
                                 end: end, allDay: event.isAllDay)
            if !visit(row) { stop.pointee = true }
        }
    }
}
