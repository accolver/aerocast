import Foundation
import XCTest
@testable import LocalCalendar

private final class Fixture: CalendarReader {
    let work = CalendarKey(source: "work", calendar: "one")
    let home = CalendarKey(source: "home", calendar: "two")
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    var access = true
    var revokeDuringRead = false
    var calls: [CalendarKey] = []
    var events: [Occurrence] = []
    var visited = 0

    func hasAccess() -> Bool { access }
    func choices() -> [CalendarChoice] {
        [work, home].map { CalendarChoice(key: $0, sourceTitle: $0.source, title: "Same name") }
    }

    func row(_ key: CalendarKey, _ start: TimeInterval, _ end: TimeInterval) -> Occurrence {
        Occurrence(key: key, title: "https://evil.invalid/", start: now.addingTimeInterval(start),
                   end: now.addingTimeInterval(end), allDay: true)
    }

    func enumerate(_ key: CalendarKey, from: Date, until: Date,
                   visit: @escaping (Occurrence) -> Bool) throws {
        XCTAssertEqual(from, now)
        XCTAssertEqual(until.timeIntervalSince(from), 604_800)
        calls.append(key)
        for event in events {
            visited += 1
            if !visit(event) { break }
        }
        if revokeDuringRead { access = false }
    }
}

final class CalendarTests: XCTestCase {
    func testDiscoveryAndSelectionFailClosed() throws {
        let f = Fixture()
        let adapter = CalendarsOnThisMac(reader: f)
        XCTAssertEqual(try adapter.discover().map(\.key), [f.work, f.home])
        XCTAssertTrue(try adapter.fetch(selected: [], now: f.now, remaining: 50).isEmpty)
        let moved = CalendarKey(source: f.home.source, calendar: f.work.calendar)
        XCTAssertThrowsError(try adapter.fetch(selected: [moved], now: f.now, remaining: 50))
        f.access = false
        XCTAssertThrowsError(try adapter.discover())
        XCTAssertThrowsError(try adapter.fetch(selected: [f.work], now: f.now, remaining: 50))
        XCTAssertTrue(f.calls.isEmpty)
    }

    func testOnlySelectedOverlappingOccurrencesAndLiteralTitles() throws {
        let f = Fixture()
        f.events = [f.row(f.home, 1, 2), f.row(f.work, -10, 0), f.row(f.work, 604_800, 604_801),
                    f.row(f.work, 10, 5), f.row(f.work, 10, 20), f.row(f.work, -5, 5)]
        let adapter = CalendarsOnThisMac(reader: f)
        let rows = try adapter.fetch(selected: [f.work], now: f.now, remaining: 50)
        XCTAssertEqual(f.calls, [f.work])
        XCTAssertEqual(rows.map(\.key), [f.work, f.work])
        XCTAssertEqual(try adapter.fetch(selected: [f.work], now: f.now, remaining: 1).count, 1)
        XCTAssertEqual(rows.first?.start, f.now.addingTimeInterval(-5))
        XCTAssertEqual(rows.first?.title, "https://evil.invalid/")
        XCTAssertEqual(rows.first?.allDay, true)
    }

    func testBoundedEnumerationAndRevocation() throws {
        let f = Fixture()
        let adapter = CalendarsOnThisMac(reader: f)
        f.events = Array(repeating: f.row(f.work, 1, 2), count: 100)
        XCTAssertEqual(try adapter.fetch(selected: [f.work], now: f.now, remaining: 80).count, 50)
        XCTAssertEqual(f.visited, 50)
        f.revokeDuringRead = true
        XCTAssertThrowsError(try adapter.fetch(selected: [f.work], now: f.now, remaining: 50))
    }
}
