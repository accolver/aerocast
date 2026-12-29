import XCTest
@testable import LocalReminders

final class DueWindowTests: XCTestCase {
    private let list = ListKey(sourceID: "one", listID: "tasks")
    private let today = DateComponents(year: 2026, month: 3, day: 8)

    private func window(_ remaining: Int = 50) throws -> DueWindow {
        let zone = try XCTUnwrap(TimeZone(identifier: "America/New_York"))
        let now = try XCTUnwrap(ISO8601DateFormatter().date(from: "2026-03-08T15:00:00Z"))
        return try DueWindow(now: now, zone: zone, remaining: remaining)
    }

    func testRejectsForeignCompletedUndatedAndInvalidRows() throws {
        var rows = try window()
        for key in [ListKey(sourceID: "two", listID: "tasks"),
                    ListKey(sourceID: "one", listID: "other")] {
            rows.include(key: key, selected: list, completed: false, components: today, title: "Private")
        }
        rows.include(key: list, selected: list, completed: true, components: today, title: "Done")
        rows.include(key: list, selected: list, completed: false, components: nil, title: "Undated")
        rows.include(key: list, selected: list, completed: false, components: today, title: "  ")
        for day in [7, 15, 32] {
            var date = today
            date.day = day
            rows.include(key: list, selected: list, completed: false, components: date, title: "Outside")
        }
        XCTAssertTrue(rows.items.isEmpty)
    }

    func testLocalDaysAcrossDSTAndEarliestFirst() throws {
        var rows = try window(2)
        XCTAssertEqual(rows.end.timeIntervalSince(rows.start), 167 * 3600)
        var timed = today
        timed.hour = 12
        rows.include(key: list, selected: list, completed: false, components: timed, title: "Noon")
        timed.timeZone = TimeZone(secondsFromGMT: 0)
        rows.include(key: list, selected: list, completed: false, components: timed, title: "UTC")
        rows.include(key: list, selected: list, completed: false, components: today, title: "file:///x")
        XCTAssertEqual(rows.items, [
            DueReminder(title: "file:///x", due: rows.start, allDay: true),
            DueReminder(title: "UTC", due: rows.start.addingTimeInterval(7 * 3600), allDay: false),
        ])
    }

    func testBudget() throws {
        for budget in [0, 100] {
            var rows = try window(budget)
            for n in 0..<60 {
                rows.include(key: list, selected: list, completed: false, components: today, title: "\(n)")
            }
            XCTAssertEqual(rows.items.count, min(budget, 50))
        }
    }
}
