import QtQuick
import QtQuick.Controls
import QtTest
import WinBridge

// GUI tests. They run against the real `winbridge` CLI ($WINBRIDGE_BIN) in a
// throwaway $WINBRIDGE_HOME prepared by tests/run.sh: one app "Fixture" and
// one profile "Fixture profile".
Item {
    id: root
    width: 1000
    height: 700

    Component {
        id: dialogComp
        AppSettingsDialog {}
    }
    Component {
        id: appsComp
        AppsPage {
            width: 900
            height: 600
        }
    }
    Component {
        id: settingsComp
        SettingsPage {
            width: 900
            height: 600
        }
    }
    Component {
        id: profilesComp
        ProfilesPage {
            width: 900
            height: 600
        }
    }
    Component {
        id: sidebarComp
        Sidebar {
            width: 200
            height: 400
        }
    }
    Component {
        id: spyComp
        SignalSpy {}
    }
    Component {
        id: logsComp
        LogsPage {
            width: 620
            height: 480
        }
    }
    Component {
        id: systemComp
        SystemPage {
            width: 620
            height: 480
        }
    }
    Component {
        id: runtimesComp
        RuntimesPage {
            width: 620
            height: 480
        }
    }
    Component {
        id: smallBoxComp
        Item {
            width: 620
            height: 400
        }
    }
    Component {
        id: buttonComp
        Button {
            text: "x"
        }
    }

    TestCase {
        name: "WinBridgeGui"
        when: windowShown

        function test_backend_found() {
            verify(Backend.executable.length > 0, "WINBRIDGE_BIN must point to winbridge")
        }

        // The settings dialog turns edits into exactly the `configure` arguments the CLI expects.
        function test_settings_dialog_builds_configure_args() {
            const dlg = createTemporaryObject(dialogComp, root, {
                runtimeIds: ["wine-system", "wine-11-22"],
                apps: [{ id: "other-1", name: "Other", prefix: "/p/other" }],
                app: {
                    id: "game-1", name: "Game", prefix: "/p/game",
                    settings: { runtime: null, sandbox: null, isolation: null, network: null,
                                env: { A: "1", B: "2" }, dll_overrides: { d3d9: "n" }, args: ["-old"] }
                }
            })
            const spy = createTemporaryObject(spyComp, root, { target: dlg, signalName: "applyRequested" })
            dlg.open()
            tryCompare(dlg, "opened", true)
            findChild(dlg.contentItem, "envArea").text = "A=1\nC=3"
            findChild(dlg.contentItem, "dllArea").text = ""
            findChild(dlg.contentItem, "argsField").text = "-windowed -fps"
            findChild(dlg.contentItem, "runtimeBox").currentIndex = 2      // wine-11-22
            findChild(dlg.contentItem, "isolationBox").currentIndex = 2    // bwrap
            findChild(dlg.contentItem, "networkBox").currentIndex = 2      // off
            findChild(dlg.contentItem, "shareBox").currentIndex = 1        // share with Other
            dlg.accept()
            compare(spy.count, 1)
            const args = spy.signalArguments[0][0]
            const has = (...seq) => {
                for (let i = 0; i + seq.length <= args.length; ++i)
                    if (seq.every((v, j) => args[i + j] === v))
                        return true
                return false
            }
            verify(has("configure", "game-1"), args)
            verify(has("--runtime", "wine-11-22"), args)
            verify(has("--unset-env", "B"), args)
            verify(has("--remove-dll", "d3d9"), args)
            verify(has("--env", "C=3"), args)
            verify(has("--clear-args"), args)
            verify(has("--arg=-windowed") && has("--arg=-fps"), args)
            verify(has("--isolation", "bwrap"), args)
            verify(has("--network", "off"), args)
            verify(has("--share-prefix-with", "other-1"), args)
            verify(!has("--env", "B=2"), "removed variable must not be re-added")
        }

        function test_settings_dialog_redist_button() {
            const dlg = createTemporaryObject(dialogComp, root, {
                app: { id: "game-1", name: "Game", prefix: "/p", settings: { env: {}, dll_overrides: {}, args: [] } }
            })
            const spy = createTemporaryObject(spyComp, root, { target: dlg, signalName: "redistRequested" })
            dlg.open()
            tryCompare(dlg, "opened", true)
            mouseClick(findChild(dlg.contentItem, "redistButton"))
            compare(spy.count, 1)
            compare(spy.signalArguments[0][0], "game-1")
            tryCompare(dlg, "visible", false)
        }

        // The dialog's arguments are accepted by the real CLI.
        function test_dialog_args_accepted_by_cli() {
            let result = null
            Backend.call(["list", "--json"], (code, out) => result = JSON.parse(out))
            tryVerify(() => result !== null, 10000)
            const app = result[0]
            const dlg = createTemporaryObject(dialogComp, root, { runtimeIds: ["wine-system"], apps: result, app: app })
            const spy = createTemporaryObject(spyComp, root, { target: dlg, signalName: "applyRequested" })
            dlg.open()
            tryCompare(dlg, "opened", true)
            findChild(dlg.contentItem, "envArea").text = "GUI_TEST=1"
            dlg.accept()
            let code = -2
            let saved = null
            Backend.call(spy.signalArguments[0][0], (c, out) => { code = c; saved = JSON.parse(out) })
            tryVerify(() => code !== -2, 10000)
            compare(code, 0)
            compare(saved.settings.env.GUI_TEST, "1")
        }

        function test_apps_page_lists_backend_apps() {
            const page = createTemporaryObject(appsComp, root)
            tryVerify(() => page.apps.length === 1, 10000)
            compare(page.apps[0].name, "Fixture")
            compare(page.apps[0].running, false)
        }

        function test_settings_page_round_trip() {
            const page = createTemporaryObject(settingsComp, root)
            tryVerify(() => page.config !== null, 10000)
            compare(page.config.sandbox, true)
            page.set(["--sandbox", "off"])
            tryVerify(() => page.config.sandbox === false, 10000)
            page.set(["--sandbox", "on"])
            tryVerify(() => page.config.sandbox === true, 10000)
        }

        function test_profiles_page_lists_backend_profiles() {
            const page = createTemporaryObject(profilesComp, root)
            tryVerify(() => page.profiles.length === 1, 10000)
            compare(page.profiles[0].profile.name, "Fixture profile")
        }

        function waitIdle() {
            tryVerify(() => Backend.busy === 0, 15000)
        }
        // Temporary pages are destroyed after cleanup(); let their CLI calls finish first.
        function cleanup() {
            waitIdle()
        }

        // Names are free text: one starting with "-" must not be read as an option.
        function test_dialog_name_with_leading_dash() {
            let result = null
            Backend.call(["list", "--json"], (code, out) => result = JSON.parse(out))
            tryVerify(() => result !== null, 10000)
            const dlg = createTemporaryObject(dialogComp, root, { runtimeIds: ["wine-system"], apps: result, app: result[0] })
            const spy = createTemporaryObject(spyComp, root, { target: dlg, signalName: "applyRequested" })
            dlg.open()
            tryCompare(dlg, "opened", true)
            findChild(dlg.contentItem, "nameField").text = "-Dash"
            dlg.accept()
            let code = -2
            let saved = null
            Backend.call(spy.signalArguments[0][0], (c, out) => { code = c; saved = c === 0 ? JSON.parse(out) : null })
            tryVerify(() => code !== -2, 10000)
            compare(code, 0)
            compare(saved.name, "-Dash")
            code = -2
            Backend.call(["configure", result[0].id, "--name=" + result[0].name], c => code = c)
            tryVerify(() => code !== -2, 10000)
        }

        // At the minimum window size the dialog's OK/Cancel buttons stay reachable.
        function test_dialog_fits_small_window() {
            const box = createTemporaryObject(smallBoxComp, root)
            const dlg = createTemporaryObject(dialogComp, box, {
                app: { id: "game-1", name: "Game", prefix: "/p", settings: { env: {}, dll_overrides: {}, args: [] } }
            })
            dlg.open()
            tryCompare(dlg, "opened", true)
            const top = dlg.contentItem.mapToItem(box, 0, 0).y - dlg.topPadding - (dlg.header ? dlg.header.height : 0)
            const foot = dlg.footer.mapToItem(box, 0, 0)
            verify(top >= 0, "dialog top outside the window: " + top)
            verify(foot.y + dlg.footer.height <= box.height, "OK/Cancel below the window: " + (foot.y + dlg.footer.height))
        }

        function test_sidebar_reachable_with_tab() {
            const bar = createTemporaryObject(sidebarComp, root)
            const btn = createTemporaryObject(buttonComp, root, { x: 300 })
            btn.forceActiveFocus()
            keyClick(Qt.Key_Tab)
            verify(findChild(bar, "pageList").activeFocus, "Tab must reach the page list")
        }

        // A refused change must not leave the control showing a value that was not saved.
        function test_settings_page_reverts_failed_change() {
            const page = createTemporaryObject(settingsComp, root)
            tryVerify(() => page.config !== null, 10000)
            waitIdle()
            // A runtime that vanished after the list was loaded: the CLI refuses it.
            page.runtimeIds = ["ghost"]
            const box = findChild(page, "runtimeBox")
            box.forceActiveFocus()
            keyClick(Qt.Key_Down)
            compare(box.currentText, "ghost")
            tryVerify(() => page.message.indexOf("not found") >= 0, 10000)
            waitIdle()
            tryCompare(box, "currentText", "auto")
        }

        // `redist install` reports per-package failures on stdout with exit 1 and no stderr.
        function test_apps_page_reports_stdout_on_failure() {
            const page = createTemporaryObject(appsComp, root)
            waitIdle()
            page.report(1, "vcrun-x64: exit code 1603: fatal error\n", "")
            verify(page.message.indexOf("1603") >= 0, "message: '" + page.message + "'")
        }

        // An unchanged list must not reset the view (scroll position, focus) every 4 s.
        function test_apps_page_keeps_model_when_unchanged() {
            const page = createTemporaryObject(appsComp, root)
            tryVerify(() => page.apps.length === 1, 10000)
            waitIdle()
            const before = page.apps
            const ids = page.runtimeIds
            page.refresh()
            waitIdle()
            verify(page.apps === before, "apps model replaced although nothing changed")
            verify(page.runtimeIds === ids, "runtime list replaced although nothing changed")
        }

        // Exceptions in a result callback (for example invalid JSON) must not vanish silently.
        function test_callback_errors_are_reported() {
            ignoreWarning(new RegExp("JSON"))
            let done = false
            Backend.call(["list", "--json"], (code, out) => { done = true; JSON.parse("not json") })
            tryVerify(() => done, 10000)
            waitIdle()
        }

        // A second click must not start a concurrent download into the same files.
        function test_runtimes_page_one_action_at_a_time() {
            const page = createTemporaryObject(runtimesComp, root)
            waitIdle()
            const ge = findChild(page, "geButton")
            verify(ge.enabled)
            page.run(["runtimes", "--json"], "test")
            verify(!ge.enabled, "actions must be disabled while one runs")
            tryVerify(() => ge.enabled, 10000)
            waitIdle()
        }

        function test_system_page_shows_kmod_status() {
            const page = createTemporaryObject(systemComp, root)
            tryVerify(() => page.kmod !== null, 15000)
            verify(typeof page.kmod.loaded === "boolean")
            verify(findChild(page, "kmodLabel").text !== "unknown")
            waitIdle()
        }

        // Controls whose label is a separate Label need an accessible name of their own.
        function test_controls_have_accessible_names() {
            const unnamed = []
            const walk = (item, where) => {
                if (/^(Switch|ComboBox|TextField|TextArea)_QMLTYPE/.test(item.toString())) {
                    if (item.visible && !item.Accessible.name)
                        unnamed.push(where + ":" + item.toString())
                    return
                }
                for (const c of item.children)
                    walk(c, where)
            }
            const settings = createTemporaryObject(settingsComp, root)
            tryVerify(() => settings.config !== null, 10000)
            walk(settings, "settings")
            const dlg = createTemporaryObject(dialogComp, root, {
                app: { id: "game-1", name: "Game", prefix: "/p", settings: { env: {}, dll_overrides: {}, args: [] } }
            })
            dlg.open()
            tryCompare(dlg, "opened", true)
            walk(dlg.contentItem, "dialog")
            const sys = createTemporaryObject(systemComp, root)
            tryVerify(() => sys.integration !== null, 15000)
            walk(sys, "system")
            waitIdle()
            compare(unnamed.join(", "), "")
        }

        function test_logs_outcome() {
            const page = createTemporaryObject(logsComp, root)
            compare(page.outcome({ stopped: false, error: "wine not found", exit_code: null, signal: null }), "error: wine not found")
            compare(page.outcome({ stopped: false, error: null, exit_code: null, signal: null }), "?")
        }

        function test_sidebar_keyboard_navigation() {
            const bar = createTemporaryObject(sidebarComp, root)
            compare(bar.currentIndex, 0)
            const list = findChild(bar, "pageList")
            list.forceActiveFocus()
            keyClick(Qt.Key_Down)
            keyClick(Qt.Key_Down)
            compare(bar.currentIndex, 2)
        }
    }
}
