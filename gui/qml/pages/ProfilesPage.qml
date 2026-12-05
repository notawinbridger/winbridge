import QtQuick
import QtQuick.Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var profiles: []
    property string message: ""

    function refresh() {
        Backend.call(["profiles", "list", "--json"], (code, out, err) => {
            if (code === 0)
                page.profiles = JSON.parse(out)
            else
                page.message = err.trim()
        })
    }
    function report(code, out, err) {
        page.message = code === 0 ? out.trim() : (err.trim() || out.trim() || qsTr("Failed (exit %1)").arg(code))
        refresh()
    }

    padding: 16
    Component.onCompleted: refresh()

    header: PageHeader {
        title: qsTr("Compatibility profiles")
        Button {
            text: qsTr("Add from file…")
            onClicked: addDialog.open()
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
            wrapMode: Text.Wrap
            color: palette.placeholderText
            text: qsTr("Profiles apply settings to programs by file name or SHA-256. Downloads need verification: winbridge profiles import URL --sha256 HASH, or --sig URL --keyring FILE.")
        }
        Label {
            visible: page.message.length > 0
            text: page.message
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }
        Label {
            visible: page.profiles.length === 0
            text: qsTr("No profiles installed.")
        }
        ListView {
            clip: true
            Layout.fillWidth: true
            Layout.fillHeight: true
            model: page.profiles
            spacing: 4
            delegate: ItemDelegate {
                id: row
                required property var modelData
                readonly property var prof: modelData.profile
                width: ListView.view.width
                contentItem: RowLayout {
                    ColumnLayout {
                        Layout.fillWidth: true
                        spacing: 2
                        Label {
                            text: row.prof.name
                            font.bold: true
                            elide: Text.ElideRight
                            Layout.fillWidth: true
                        }
                        Label {
                            text: qsTr("matches %1").arg(row.prof.exe_name || row.prof.sha256)
                            color: palette.placeholderText
                            font.pixelSize: 12
                            elide: Text.ElideRight
                            Layout.fillWidth: true
                        }
                        Label {
                            text: JSON.stringify(row.prof.settings)
                            font.family: "monospace"
                            font.pixelSize: 11
                            elide: Text.ElideRight
                            Layout.fillWidth: true
                        }
                    }
                    Button {
                        text: qsTr("Remove")
                        onClicked: Backend.call(["profiles", "remove", "--", row.prof.name], (code, out, err) => page.report(code, out, err))
                    }
                }
            }
        }
    }

    FileDialog {
        id: addDialog
        title: qsTr("Choose a profile file")
        nameFilters: [qsTr("Profiles (*.json)")]
        onAccepted: Backend.call(["profiles", "add", Backend.localPath(selectedFile)], (code, out, err) => page.report(code, out, err))
    }
}
