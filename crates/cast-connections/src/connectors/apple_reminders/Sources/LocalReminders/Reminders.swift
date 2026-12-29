import EventKit
import Foundation

public struct ListKey: Codable, Hashable, Sendable {
    public let sourceID: String
    public let listID: String
}

public struct ReminderList: Sendable {
    public let key: ListKey
    public let source: String
    public let title: String
}

public struct DueReminder: Equatable, Sendable {
    public let title: String
    public let due: Date
    public let allDay: Bool
}

public enum ReminderError: Error {
    case permissionDenied, reselectList, unavailable
}

private extension EKCalendar {
    var key: ListKey? {
        guard let source, !source.sourceIdentifier.isEmpty, !calendarIdentifier.isEmpty else {
            return nil
        }
        return ListKey(sourceID: source.sourceIdentifier, listID: calendarIdentifier)
    }
}

public enum RemindersOnThisMac {
    /// Call only from an explicit user grant action.
    public static func requestAccess() async throws {
        try Task.checkCancellation()
        let granted: Bool
        do {
            granted = try await EKEventStore().requestFullAccessToReminders()
        } catch {
            throw ReminderError.unavailable
        }
        try checkAccess()
        guard granted else { throw ReminderError.permissionDenied }
    }

    private static func checkAccess() throws {
        try Task.checkCancellation()
        guard EKEventStore.authorizationStatus(for: .reminder) == .fullAccess else {
            throw ReminderError.permissionDenied
        }
    }

    public static func discover() async throws -> [ReminderList] {
        try checkAccess()
        let store = EKEventStore()
        let choices = store.calendars(for: .reminder).compactMap { list -> ReminderList? in
            guard let key = list.key, let source = list.source else { return nil }
            return ReminderList(key: key, source: source.title, title: list.title)
        }
        try checkAccess()
        return choices
    }

    /// One saved list per call. Never substitute the default list.
    public static func fetch(selected: ListKey, now: Date, remaining: Int) async throws -> [DueReminder] {
        try checkAccess()
        guard remaining > 0 else { return [] }
        let store = EKEventStore()
        guard let list = store.calendars(for: .reminder).first(where: { $0.key == selected }) else {
            throw ReminderError.reselectList
        }
        let window = try DueWindow(now: now, zone: .current, remaining: remaining)
        let predicate = store.predicateForIncompleteReminders(
            withDueDateStarting: window.start, ending: window.end, calendars: [list]
        )
        try checkAccess()
        // EventKit suppresses completion on cancellation. A stream also wakes
        // the waiting task when cancelled, without a second manual resume.
        let result = AsyncThrowingStream<[DueReminder], Error> { continuation in
            let request = store.fetchReminders(matching: predicate) { reminders in
                guard let reminders else {
                    continuation.finish(throwing: ReminderError.unavailable)
                    return
                }
                var rows = window
                for reminder in reminders {
                    guard let key = reminder.calendar?.key else { continue }
                    rows.include(key: key, selected: selected, completed: reminder.isCompleted,
                                 components: reminder.dueDateComponents, title: reminder.title)
                }
                continuation.yield(rows.items)
                continuation.finish()
            }
            continuation.onTermination = { reason in
                if case .cancelled = reason { store.cancelFetchRequest(request) }
            }
        }
        for try await rows in result {
            try checkAccess()
            return rows
        }
        try checkAccess()
        throw ReminderError.unavailable
    }
}

struct DueWindow {
    private let calendar: Calendar
    private let limit: Int
    let start: Date
    let end: Date
    private(set) var items: [DueReminder] = []

    init(now: Date, zone: TimeZone, remaining: Int) throws {
        var local = Calendar(identifier: .gregorian)
        local.timeZone = zone
        calendar = local
        limit = min(50, max(0, remaining))
        start = local.startOfDay(for: now)
        guard let until = local.date(byAdding: .day, value: 7, to: start) else {
            throw ReminderError.unavailable
        }
        end = until
    }

    mutating func include(key: ListKey, selected: ListKey, completed: Bool,
                          components: DateComponents?, title: @autoclosure () -> String?) {
        guard limit > 0, key == selected, !completed, var parts = components,
              parts.year != nil, parts.month != nil, parts.day != nil else { return }
        let allDay = parts.hour == nil && parts.minute == nil && parts.second == nil
        if allDay || parts.timeZone == nil { parts.timeZone = calendar.timeZone }
        guard parts.isValidDate(in: calendar), let due = calendar.date(from: parts),
              start <= due, due < end,
              let text = title()?.trimmingCharacters(in: .whitespacesAndNewlines),
              !text.isEmpty else { return }

        // EventKit returns one unsorted batch. Retain only the earliest rows.
        let row = DueReminder(title: String(text.prefix(256)), due: due, allDay: allDay)
        let index = items.firstIndex { ($0.due, $0.title) > (due, row.title) } ?? items.count
        guard index < limit else { return }
        items.insert(row, at: index)
        if items.count > limit { items.removeLast() }
    }
}
