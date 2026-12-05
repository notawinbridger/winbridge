import QtQuick
import QtQuick.Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var apps: []
    property var runtimeIds: []
    property string message: ""
    property var pendingRemove: null
    property string listJson: ""
    // id -> memory (KiB) of running apps; kept apart from `apps`, which changes far less often
    property var memory: ({})
    // CLI calls of refresh() still running; the poll timer skips a tick instead of piling up processes.
    property int pending: 0

    signal showLogs(string appId)

    function refresh() {
        // Reassigning an unchanged model would rebuild the list (scroll position, focus) on every poll.
        page.pending += 2
        Backend.call(["list", "--json"], (code, out, err) => {
            page.pending--
            if (code !== 0) {
                page.message = err.trim()
            } else {
                const apps = JSON.parse(out)
                const memory = {}
                for (const a of apps) {
                    if (a.memory_kb !== undefined)
                        memory[a.id] = a.memory_kb
                    delete a.memory_kb
                    delete a.processes
                }
                const key = JSON.stringify(apps)
                if (key !== page.listJson) {
                    page.apps = apps
                    page.listJson = key
                }
                page.memory = memory
            }
        })
        Backend.call(["runtimes", "--json"], (code, out) => {
            page.pending--
            if (code !== 0)
                return
            const ids = JSON.parse(out).map(r => r.id)
            if (ids.join("\n") !== page.runtimeIds.join("\n"))
                page.runtimeIds = ids
        })
    }
    // Some failures (e.g. `redist install`) are reported on stdout with an empty stderr.
    function report(code, out, err, okText) {
        page.message = code === 0 ? (okText || out.trim())
                                  : (err.trim() || out.trim() || qsTr("Failed (exit %1)").arg(code))
        refresh()
    }

    padding: 16
    Component.onCompleted: refresh()

    header: PageHeader {
        title: qsTr("Applications")
        Button {
            text: qsTr("Install…")
            onClicked: installDialog.open()
        }
        Button {
            text: qsTr("Run file…")
            onClicked: runDialog.open()
        }
        Button {
            text: qsTr("Refresh")
            onClicked: page.refresh()
        }
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 8

        Label {
            Layout.fillWidth: true
            visible: page.message.length > 0
            text: page.message
            wrapMode: Text.Wrap
        }

        Label {
            visible: page.apps.length === 0
            text: qsTr("No applications yet. Install a setup program or run an .exe file.")
            color: palette.placeholderText
        }

        ListView {
            clip: true
            Layout.fillWidth: true
            Layout.fillHeight: true
            model: page.apps
            spacing: 4
            delegate: AppDelegate {
                memoryKb: page.memory[app.id] ?? -1
                onRunRequested: {
                    page.message = Backend.launch(["run", "--app", app.id])
                                   ? qsTr("Started %1").arg(app.name) : qsTr("Could not start winbridge")
                    refreshTimer.restart()
                }
                onStopRequested: Backend.call(["stop", app.id], (code, out, err) => page.report(code, out, err))
                onSettingsRequested: {
                    settingsDialog.app = app
                    settingsDialog.open()
                }
                onLogsRequested: page.showLogs(app.id)
                onRemoveRequested: {
                    page.pendingRemove = app
                    removeDialog.open()
                }
            }
        }
    }

    AppSettingsDialog {
        id: settingsDialog
        runtimeIds: page.runtimeIds
        apps: page.apps
        onApplyRequested: args => Backend.call(args, (code, out, err) => page.report(code, out, err, qsTr("Settings saved")))
        onRedistRequested: appId => {
            page.message = qsTr("Downloading and verifying the Visual C++ runtime…")
            Backend.call(["redist", "install", appId, "vcrun-x64", "vcrun-x86"],
                         (code, out, err) => page.report(code, out, err))
        }
    }

    Dialog {
        id: removeDialog
        anchors.centerIn: parent
        modal: true
        title: qsTr("Remove application")
        standardButtons: Dialog.Yes | Dialog.No
        Label {
            text: page.pendingRemove
                  ? qsTr("Delete %1 and its prefix, including everything installed in it?").arg(page.pendingRemove.name)
                  : ""
            wrapMode: Text.Wrap
        }
        onAccepted: Backend.call(["remove", page.pendingRemove.id, "--yes"],
                                 (code, out, err) => page.report(code, out, err, qsTr("Removed")))
    }

    FileDialog {
        id: installDialog
        title: qsTr("Choose an installer")
        nameFilters: [qsTr("Windows installers (*.exe *.msi *.EXE *.MSI)"), qsTr("All files (*)")]
        onAccepted: {
            page.message = qsTr("Installing… the installer window will open")
            Backend.call(["install", Backend.localPath(selectedFile)],
                         (code, out, err) => page.report(code, out, err))
        }
    }

    FileDialog {
        id: runDialog
        title: qsTr("Choose a Windows program")
        nameFilters: [qsTr("Windows programs (*.exe *.msi *.EXE *.MSI)"), qsTr("All files (*)")]
        onAccepted: {
            page.message = Backend.launch(["run", Backend.localPath(selectedFile)])
                           ? qsTr("Started %1").arg(Backend.localPath(selectedFile)) : qsTr("Could not start winbridge")
            refreshTimer.start()
        }
    }

    // A program started from "Run file…" registers itself; show it shortly after.
    Timer {
        id: refreshTimer
        interval: 3000
        onTriggered: page.refresh()
    }

    // Keep running/stopped state current while the page is shown.
    Timer {
        objectName: "pollTimer"
        interval: 4000
        repeat: true
        running: page.visible
        onTriggered: if (page.pending === 0) page.refresh()
    }
}
