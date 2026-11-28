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
