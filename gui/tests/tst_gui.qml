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
        id: mainComp
        Main {}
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
        id: inspectComp
        InspectPage {
            width: 620
            height: 480
        }
    }
    Component {
        id: appListComp
        ListView {
            width: 620
            height: 100
            delegate: AppDelegate {}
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

        function test_settings_page_theme_round_trip() {
            const page = createTemporaryObject(settingsComp, root)
            tryVerify(() => page.config !== null, 10000)
            waitIdle()
            const box = findChild(page, "themeBox")
            compare(page.config.theme, "windows11")
            compare(box.currentIndex, 0)
            // Chosen in the combo, as a user does: the CLI must save the matching value.
            box.forceActiveFocus()
            keyClick(Qt.Key_Down)
            tryVerify(() => page.config.theme === "wine", 10000)
            compare(box.currentIndex, 1)
            waitIdle()
            keyClick(Qt.Key_Up)
            tryVerify(() => page.config.theme === "windows11", 10000)
            compare(box.currentIndex, 0)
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

        function test_app_row_shows_memory_of_running_app() {
            const page = createTemporaryObject(appsComp, root)
            tryVerify(() => page.apps.length === 1, 10000)
            waitIdle()
            const badge = () => findChild(page, "runningBadge")
            tryVerify(() => badge() !== null, 5000)
            compare(badge().level, "running")
            const before = page.apps
            const m = {}
            m[page.apps[0].id] = 95 * 1024 + 1
            page.memory = m
            compare(badge().level, "running · 96 MB")
            verify(page.apps === before, "a memory update must not rebuild the list")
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

        function dialogApp(settings) {
            return { id: "game-1", name: "Game", prefix: "/p/game",
                     settings: Object.assign({ runtime: null, sandbox: null, isolation: null, network: null,
                                               env: {}, dll_overrides: {}, args: [] }, settings) }
        }
        function acceptArgs(dlg) {
            const spy = createTemporaryObject(spyComp, root, { target: dlg, signalName: "applyRequested" })
            dlg.accept()
            compare(spy.count, 1)
            return spy.signalArguments[0][0]
        }

        // OK without touching the arguments must not re-split an argument that contains a space.
        function test_dialog_keeps_untouched_args() {
            const dlg = createTemporaryObject(dialogComp, root, { app: dialogApp({ args: ["C:\\Program Files\\x.ini", "-y"] }) })
            dlg.open()
            tryCompare(dlg, "opened", true)
            const args = acceptArgs(dlg)
            verify(args.indexOf("--clear-args") < 0, args)
            verify(!args.some(a => a.startsWith("--arg")), args)
        }

        // A runtime missing from the list (removed, or the list not loaded yet) is shown and not reset to auto.
        function test_dialog_keeps_unlisted_runtime() {
            const dlg = createTemporaryObject(dialogComp, root, { runtimeIds: ["wine-system"], app: dialogApp({ runtime: "ge-proton-9" }) })
            dlg.open()
            tryCompare(dlg, "opened", true)
            compare(findChild(dlg.contentItem, "runtimeBox").currentText, "ge-proton-9")
            const args = acceptArgs(dlg)
            verify(args.indexOf("auto") < 0, "runtime silently reset: " + args)
        }

        // The apps page polls every 4 s; a new list must not reset choices made in the open dialog.
        function test_dialog_choices_survive_list_refresh() {
            const others = [{ id: "other-1", name: "Other", prefix: "/p/other" }]
            const dlg = createTemporaryObject(dialogComp, root, { runtimeIds: ["wine-system", "wine-11"], apps: others, app: dialogApp({}) })
            dlg.open()
            tryCompare(dlg, "opened", true)
            findChild(dlg.contentItem, "runtimeBox").currentIndex = 2
            findChild(dlg.contentItem, "shareBox").currentIndex = 1
            dlg.apps = others.concat([{ id: "new-1", name: "New", prefix: "/p/new" }])
            dlg.runtimeIds = ["wine-system", "wine-11", "wine-12"]
            const args = acceptArgs(dlg)
            const at = args.indexOf("--runtime")
            compare(args[at + 1], "wine-11")
            const share = args.indexOf("--share-prefix-with")
            verify(share >= 0, args)
            compare(args[share + 1], "other-1")
        }

        // Views do not clip by default: scrolled rows would be drawn over the controls around them.
        function test_list_views_clip() {
            const unclipped = []
            const walk = (item, where) => {
                if (/^QQuickListView/.test(item.toString()) && !item.clip)
                    unclipped.push(where)
                for (const c of item.children)
                    walk(c, where)
            }
            for (const [comp, where] of [[appsComp, "apps"], [profilesComp, "profiles"], [logsComp, "logs"],
                                         [runtimesComp, "runtimes"], [inspectComp, "inspect"]])
                walk(createTemporaryObject(comp, root), where)
            waitIdle()
            compare(unclipped.join(", "), "")
        }

        function test_settings_page_shows_unlisted_default_runtime() {
            const page = createTemporaryObject(settingsComp, root)
            tryVerify(() => page.config !== null, 10000)
            waitIdle()
            page.config = Object.assign({}, page.config, { default_runtime: "ge-proton-9" })
            compare(findChild(page, "runtimeBox").currentText, "ge-proton-9")
        }

        // A long name or id must not push the row's buttons out of a minimum-size window.
        function test_app_row_buttons_fit() {
            const long = "a-very-long-application-name-for-testing-x-8c49d1b1"
            const view = createTemporaryObject(appListComp, root, {
                model: [{ id: long, name: long, arch: "x86-64", kind: "application", exe: "/x/" + long + ".exe",
                          running: false, settings: { isolation: null }, shared_with: [] }]
            })
            tryVerify(() => view.itemAtIndex(0) !== null)
            const row = view.itemAtIndex(0).contentItem
            const last = row.children[row.children.length - 1]
            const right = last.mapToItem(view, last.width, 0).x
            verify(right <= view.width, "Remove button ends at " + right + " of " + view.width)
        }

        // A slow CLI must not make the 4 s poll start more and more processes.
        function test_apps_page_poll_does_not_pile_up() {
            const page = createTemporaryObject(appsComp, root)
            verify(Backend.busy > 0)
            const busy = Backend.busy
            findChild(page, "pollTimer").triggered()
            compare(Backend.busy, busy)
            waitIdle()
            compare(page.pending, 0)
            findChild(page, "pollTimer").triggered()
            compare(Backend.busy, 2)
        }

        // Leaving the WINEDEBUG field without editing it must not rewrite the configuration.
        function test_settings_page_no_write_when_unchanged() {
            const page = createTemporaryObject(settingsComp, root)
            tryVerify(() => page.config !== null, 10000)
            waitIdle()
            const field = findChild(page, "wineDebugField")
            field.forceActiveFocus()
            findChild(page, "runtimeBox").forceActiveFocus()
            compare(Backend.busy, 0)
            compare(page.message, "")
        }

        function test_pages_load_when_first_shown() {
            const win = createTemporaryObject(mainComp, root)
            const pages = findChild(win.contentItem, "pages")
            const loaded = () => Array.from({ length: pages.count }, (_, i) => pages.children[i].item !== null)
            compare(loaded(), [true, false, false, false, false, false, false])
            findChild(win.contentItem, "sidebar").currentIndex = 6
            compare(loaded(), [true, false, false, false, false, false, true])
            findChild(win.contentItem, "sidebar").currentIndex = 0
            compare(loaded(), [true, false, false, false, false, false, true], "a shown page stays loaded")
            // Apps > Logs for one app opens the Logs page, building it first.
            pages.children[0].item.showLogs("fixture")
            compare(findChild(win.contentItem, "sidebar").currentIndex, 4)
            verify(pages.children[4].item !== null)
            waitIdle()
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
