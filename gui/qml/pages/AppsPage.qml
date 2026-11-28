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

    signal showLogs(string appId)

    function refresh() {
        Backend.call(["list", "--json"], (code, out, err) => {
            if (code === 0)
                page.apps = JSON.parse(out)
            else
                page.message = err
        })
        Backend.call(["runtimes", "--json"], (code, out) => {
            if (code === 0)
                page.runtimeIds = JSON.parse(out).map(r => r.id)
        })
    }
    function report(code, err, okText) {
        page.message = code === 0 ? okText : err.trim()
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
            Layout.fillWidth: true
            Layout.fillHeight: true
            model: page.apps
            spacing: 4
            delegate: AppDelegate {
                onRunRequested: {
                    if (Backend.launch(["run", "--app", app.id]))
                        page.message = qsTr("Started %1").arg(app.name)
                    refreshTimer.restart()
                }
                onStopRequested: Backend.call(["stop", app.id], (code, out, err) => page.report(code, err, out.trim()))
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
        onApplyRequested: args => Backend.call(args, (code, out, err) => page.report(code, err, qsTr("Settings saved")))
        onRedistRequested: appId => {
            page.message = qsTr("Downloading and verifying the Visual C++ runtime…")
            Backend.call(["redist", "install", appId, "vcrun-x64", "vcrun-x86"],
                         (code, out, err) => page.report(code, err, out.trim()))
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
                                 (code, out, err) => page.report(code, err, qsTr("Removed")))
    }

    FileDialog {
        id: installDialog
        title: qsTr("Choose an installer")
        nameFilters: [qsTr("Windows installers (*.exe *.msi *.EXE *.MSI)"), qsTr("All files (*)")]
        onAccepted: {
            page.message = qsTr("Installing… the installer window will open")
            Backend.call(["install", Backend.localPath(selectedFile)],
                         (code, out, err) => page.report(code, err, out.trim()))
        }
    }

    FileDialog {
        id: runDialog
        title: qsTr("Choose a Windows program")
        nameFilters: [qsTr("Windows programs (*.exe *.msi *.EXE *.MSI)"), qsTr("All files (*)")]
        onAccepted: {
            if (Backend.launch(["run", Backend.localPath(selectedFile)]))
                page.message = qsTr("Started %1").arg(Backend.localPath(selectedFile))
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
        interval: 4000
        repeat: true
        running: page.visible
        onTriggered: page.refresh()
    }
}
