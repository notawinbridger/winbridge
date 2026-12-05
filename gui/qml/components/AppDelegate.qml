import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

ItemDelegate {
    id: root

    required property var modelData
    readonly property var app: modelData
    // Memory of the running app's prefix in KiB; -1 when unknown.
    property real memoryKb: -1

    signal runRequested
    signal stopRequested
    signal settingsRequested
    signal logsRequested
    signal removeRequested

    width: ListView.view.width
    contentItem: RowLayout {
        spacing: 10

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 2

            RowLayout {
                Layout.fillWidth: true
                Label {
                    text: root.app.name
                    font.bold: true
                    elide: Text.ElideRight
                    Layout.fillWidth: true
                }
                StatusBadge {
                    objectName: "runningBadge"
                    visible: root.app.running
                    level: root.memoryKb >= 0 ? qsTr("running · %1 MB").arg(Math.ceil(root.memoryKb / 1024)) : "running"
                    tone: "#2e86c1"
                }
                StatusBadge {
                    visible: root.app.settings.isolation === "bwrap"
                    level: "confined"
                    tone: "#7d3c98"
                }
                StatusBadge {
                    visible: root.app.shared_with.length > 0
                    level: "shared prefix"
                }
            }
            Label {
                text: qsTr("%1 · %2 · %3").arg(root.app.arch).arg(root.app.kind).arg(root.app.id)
                color: palette.placeholderText
                font.pixelSize: 12
                // Without fillWidth the layout keeps this label at full width and pushes the buttons out.
                elide: Text.ElideRight
                Layout.fillWidth: true
            }
            Label {
                text: root.app.exe
                color: palette.placeholderText
                font.pixelSize: 11
                elide: Text.ElideMiddle
                Layout.fillWidth: true
            }
        }
        Button {
            text: root.app.running ? qsTr("Stop") : qsTr("Run")
            highlighted: !root.app.running
            onClicked: root.app.running ? root.stopRequested() : root.runRequested()
        }
        Button {
            text: qsTr("Settings")
            onClicked: root.settingsRequested()
        }
        Button {
            text: qsTr("Logs")
            onClicked: root.logsRequested()
        }
        Button {
            text: qsTr("Remove")
            onClicked: root.removeRequested()
        }
    }
}
