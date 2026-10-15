// Card E4.3 analytics smoke driver (`--analyticssmoke`): the offscreen
// pipeline smoke against the IN-MEMORY canned usage fixture (no sockets, no
// stores). The REAL AnalyticsScreen page is instantiated after the fixture
// arms, so its bindings, chips and chart delegates actually run. The driver
// checks bridge projections, the page's view, and the Alt+1/2/3 key path
// through the shell registry. The verdict rides
// analytics.finishAnalyticssmoke → analyticssmokeFinish → Qt.quit(), and
// main.rs consumes the ANALYTICSSMOKE_* statics. This root is loaded INSTEAD
// of main.qml.
import QtQuick
import QtQuick.Controls

import com.m57.rustyhermes 1.0

ApplicationWindow {
    id: root
    width: 960
    height: 640
    visible: false
    color: Theme.colorBackground

    Shell {
        id: shell
    }

    Analytics {
        id: analytics
    }

    property var report: []
    property int failures: 0
    // The last window the shell asked for (the Alt+N registry path).
    property int lastRange: -1

    function check(cond, name, detail) {
        const ok = !!cond
        if (!ok)
            failures++
        report.push((ok ? "ok  " : "FAIL ") + name + (detail ? " — " + detail : ""))
        return ok
    }

    Connections {
        target: shell
        function onAnalyticsRangeRequested(days) {
            root.lastRange = days
        }
    }

    Component {
        id: pageComponent
        AnalyticsScreen {}
    }

    // Active from the start; the page component is assigned only after the
    // fixture arms (Component.onCompleted), so it instantiates on the armed
    // canned view.
    Loader {
        id: pageLoader
        anchors.fill: parent
        active: true
    }

    // The verdict arrives as a signal; quitting the loop lets main.rs read
    // the ANALYTICSSMOKE_* statics (the other smoke drivers do the same).
    Connections {
        target: analytics
        function onAnalyticssmokeFinish() {
            Qt.quit()
        }
    }

    Component.onCompleted: {
        report.push("analyticssmoke: canned usage fixture + page, in-memory")

        // ── bridge projections (the fixture is applied synchronously) ──
        analytics.startAnalyticssmoke()
        check(analytics.analyticssmoke, "smoke mode is armed")
        check(analytics.days === 30, "default window is 30 days", "days=" + analytics.days)
        check(analytics.dayOptions.length === 3
              && analytics.dayOptions[0] === "7"
              && analytics.dayOptions[2] === "90",
              "day selector offers 7 / 30 / 90")
        check(!analytics.loading, "fixture is not loading")

        const v = JSON.parse(analytics.viewJson)
        check(v.total_input === "180000", "totals: input from the usage response",
              "got " + v.total_input)
        check(v.total_estimated_cost === "0.7500"
              && v.total_actual_cost === "0.6500",
              "totals: estimated / actual cost carry the server unit")
        check(v.cost_per_mtok_in === "4.17" && v.cost_per_mtok_out === "18.75",
              "normalised: cost per 1M input / output tokens")
        check(v.tokens_per_session === "73333", "normalised: tokens per session")
        check(v.insights_days === "30" && v.insights_sessions === "3"
              && v.insights_messages === "42",
              "insights header: days / sessions / messages")
        check(v.daily.length === 2 && v.daily[0].day === "2026-10-13",
              "chart: daily rows arrive in server order")
        check(v.error === "" && v.insights_error === "",
              "no error copy on a healthy fixture")

        // ── tools + skills breakdown (E4.5) ──
        check(v.usage_loaded === true, "breakdown: usage response is loaded")
        check(v.tools.length === 2 && v.tools[0].tool === "terminal"
              && v.tools[0].count === "42" && v.tools[0].share === "60.0%",
              "breakdown: top tool carries count and the server share")
        check(v.skill_loads === "6" && v.skill_edits === "3"
              && v.skill_actions === "9" && v.distinct_skills === "2",
              "breakdown: skill summary counts")
        check(v.top_skills.length === 2 && v.top_skills[0].skill === "github-pr-workflow"
              && v.top_skills[0].views === "4" && v.top_skills[0].manages === "1"
              && v.top_skills[0].total === "5" && v.top_skills[0].share === "55.6%",
              "breakdown: top skill view / manage / total and share")
        check(v.top_skills[0].last_used === "2026-10-14 17:46 UTC",
              "breakdown: last used is formatted UTC",
              "got " + v.top_skills[0].last_used)
        check(v.top_skills[1].last_used === "never",
              "breakdown: null last_used reads never")

        // ── keys: the Alt+1/2/3 registry path into the shell signal ──
        check(shell.navTo(7) && shell.currentScreen === "analytics",
              "nav: Ctrl+8 seat moves the shell to analytics")
        check(shell.debugMatchAction(Qt.Key_2, Qt.AltModifier, "2") === "analytics.range_30",
              "keys: Alt+2 resolves to analytics.range_30 on the analytics screen")
        check(shell.debugMatchAction(Qt.Key_1, Qt.ControlModifier, "1") === "nav.chat",
              "keys: Ctrl+1 stays the chat seat")
        check(shell.handleKey(Qt.Key_2, Qt.AltModifier, "2") && root.lastRange === 30,
              "keys: Alt+2 consumed and selects 30 days", "lastRange=" + root.lastRange)
        check(shell.handleKey(Qt.Key_3, Qt.AltModifier, "3") && root.lastRange === 90,
              "keys: Alt+3 selects 90 days", "lastRange=" + root.lastRange)
        check(shell.navTo(0) && !shell.handleKey(Qt.Key_2, Qt.AltModifier, "2"),
              "keys: Alt+2 is unbound off the analytics screen")

        // ── the real page renders the same view ──
        shell.navTo(7)
        pageLoader.sourceComponent = pageComponent
        const page = pageLoader.item
        check(page !== null, "page: AnalyticsScreen instantiated")
        if (page !== null) {
            check(page.v.total_input === "180000", "page: totals bound to the bridge view")
            check(page.rows.length === 2, "page: daily chart has one column per day")
            // Day 1 is the largest: 120000 + 30000 + 80000 + 5000 tokens.
            check(page.maxTokens === 235000,
                  "page: chart scale is the largest day's stacked total",
                  "got " + page.maxTokens)
        }

        // Verdict: the first finish wins; the watchdog in main.rs covers a hang.
        const verdict = failures > 0
        report.push(verdict
                    ? "analyticssmoke FAILED: " + failures + " check(s) failed"
                    : "analyticssmoke: all checks passed")
        analytics.finishAnalyticssmoke(verdict, report.join("\n"))
    }
}
