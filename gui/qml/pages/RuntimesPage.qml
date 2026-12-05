import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var runtimes: []
    property var wineVersions: []
    // One download/removal at a time: concurrent runs would share the same download and staging files.
    property bool working: false

    function run(args, intro) {
        page.working = true
        output.text = intro + "\n"
        Backend.call(args, (code, out, err) => {
            page.working = false
            output.append(out + (code === 0 ? "" : qsTr("\nFailed (exit %1)").arg(code)))
            page.refresh()
        }, chunk => output.append(chunk))
    }

    function refresh() {
        Backend.call(["runtimes", "--json"], (code, out, err) => {
            if (code === 0)
                page.runtimes = JSON.parse(out)
            else
                output.text = err
        })
    }

    padding: 16
    Component.onCompleted: refresh()

    header: PageHeader {
        title: qsTr("Runtimes")
        Button {
            text: qsTr("Check for updates")
            enabled: !page.working
            onClicked: page.run(["update"], qsTr("Checking…"))
        }
        Button {
            text: qsTr("Clean up unused")
            enabled: !page.working
            onClicked: page.run(["runtimes", "--gc", "--yes"], qsTr("Removing WinBridge runtimes nothing uses…"))
        }
        Button {
            objectName: "geButton"
            text: qsTr("Install latest GE-Proton")
            enabled: !page.working
            onClicked: page.run(["update", "--proton-ge"], qsTr("Downloading GE-Proton (about 600 MB); the checksum is verified before unpacking."))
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
            visible: page.runtimes.length === 0
            text: qsTr("No runtime found. Install Wine (sudo pacman -S wine) or GE-Proton.")
        }

        ListView {
            clip: true
            Layout.fillWidth: true
            Layout.preferredHeight: Math.min(contentHeight, 320)
            model: page.runtimes
            delegate: ItemDelegate {
                id: row
                required property var modelData
                width: ListView.view.width
                contentItem: RowLayout {
                    Label {
                        Layout.fillWidth: true
                        text: qsTr("%1   %2 %3   [%4]   %5   (%6)").arg(row.modelData.id).arg(row.modelData.kind).arg(row.modelData.version)
                              .arg(row.modelData.arches.join("+")).arg(row.modelData.root).arg(row.modelData.source)
                        elide: Text.ElideMiddle
                    }
                    Button {
                        visible: row.modelData.source === "winbridge"
                        enabled: !page.working
                        text: qsTr("Remove")
                        onClicked: page.run(["runtimes", "--remove", row.modelData.id, "--yes"], qsTr("Removing %1…").arg(row.modelData.id))
                    }
                }
            }
        }

        RowLayout {
            Label { text: qsTr("Wine from the Arch Linux Archive:") }
            ComboBox {
                id: wineBox
                Layout.preferredWidth: 160
                model: page.wineVersions.slice().reverse()
            }
            Button {
                text: qsTr("Load versions")
                onClicked: Backend.call(["update", "--list-wine"], (code, out, err) => {
                    if (code === 0)
                        page.wineVersions = out.trim().split("\n")
                    else
                        output.text = err
                })
            }
            Button {
                text: qsTr("Install")
                enabled: wineBox.currentText.length > 0 && !page.working
                onClicked: page.run(["update", "--wine", wineBox.currentText],
                                    qsTr("Downloading wine %1; the package signature is checked against pacman's keyring.").arg(wineBox.currentText))
            }
        }

        OutputView {
            id: output
            Layout.fillWidth: true
            Layout.fillHeight: true
        }
    }
}
