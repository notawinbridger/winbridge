import QtQuick
import QtQuick.Controls
import QtQuick.Dialogs
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var report: null
    property string error: ""
    readonly property var pe: report && report.kind.type === "pe" ? report.kind : null
    readonly property var facts: {
        if (!report)
            return []
        const k = report.kind
        const rows = [[qsTr("File"), report.file]]
        if (k.type === "msi")
            rows.push([qsTr("Type"), qsTr("Windows Installer package")])
        else if (k.type === "dos")
            rows.push([qsTr("Type"), qsTr("16-bit DOS program (use DOSBox)")])
        else if (k.type === "other")
            rows.push([qsTr("Type"), qsTr("Not a Windows program")])
        else {
            rows.push([qsTr("Type"), (k.bits === 64 ? "PE32+ " : "PE32 ") + (k.is_dll ? qsTr("DLL") : qsTr("executable"))])
            rows.push([qsTr("Architecture"), k.arch])
            rows.push([qsTr("Subsystem"), k.subsystem])
            rows.push([qsTr(".NET"), k.is_dotnet ? qsTr("yes") : qsTr("no")])
            rows.push([qsTr("Installer"), k.installer ? k.installer : (report.installer ? qsTr("probably (file name)") : qsTr("no"))])
            rows.push([qsTr("Requests admin"), k.requires_admin ? qsTr("yes") : qsTr("no")])
        }
        if (report.runtime)
            rows.push([qsTr("Runtime"), report.runtime.error ? report.runtime.error : report.runtime.runtime + " (" + report.runtime.reason + ")"])
        if (report.registered_app)
            rows.push([qsTr("Registered as"), report.registered_app])
        return rows
    }

    function inspect(path) {
        Backend.call(["inspect", path, "--json"], (code, out, err) => {
            page.error = code === 0 ? "" : err.trim()
            page.report = code === 0 ? JSON.parse(out) : null
        })
    }

    padding: 16

    header: PageHeader {
        title: qsTr("Inspect a Windows file")
        Button {
            text: qsTr("Choose file…")
            onClicked: fileDialog.open()
        }
    }

    ColumnLayout {
        anchors.fill: parent
        spacing: 12

        Label {
            visible: !page.report && page.error.length === 0
            text: qsTr("Pick an .exe, .dll or .msi to see its architecture, type and whether its DLLs are available.")
            color: palette.placeholderText
        }
        Label {
            visible: page.error.length > 0
            text: page.error
            color: "#c0392b"
            wrapMode: Text.Wrap
            Layout.fillWidth: true
        }

        GridLayout {
            columns: 2
            columnSpacing: 16
            Repeater {
                model: page.facts.length * 2
                Label {
                    required property int index
                    readonly property var row: page.facts[Math.floor(index / 2)]
                    text: index % 2 === 0 ? row[0] : row[1]
                    font.bold: index % 2 === 0
                    wrapMode: Text.Wrap
                    Layout.fillWidth: index % 2 === 1
                }
            }
        }

        Label {
            visible: page.report !== null && page.report.dependencies.length > 0
            text: qsTr("Dependencies (%1)").arg(page.report ? page.report.dependencies.length : 0)
            font.bold: true
        }

        ListView {
            clip: true
            Layout.fillWidth: true
            Layout.fillHeight: true
            model: page.report ? page.report.dependencies : []
            delegate: RowLayout {
                required property var modelData
                width: ListView.view.width
                spacing: 10
                StatusBadge {
                    level: modelData.status
                    Layout.preferredWidth: 72
                }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Label {
                        text: modelData.name
                        Layout.fillWidth: true
                    }
                    Label {
                        visible: !!modelData.hint
                        text: modelData.hint || ""
                        color: palette.placeholderText
                        font.pixelSize: 11
                        wrapMode: Text.Wrap
                        Layout.fillWidth: true
                    }
                }
            }
        }
    }

    FileDialog {
        id: fileDialog
        title: qsTr("Choose a Windows file")
        nameFilters: [qsTr("Windows files (*.exe *.dll *.msi *.EXE *.DLL *.MSI)"), qsTr("All files (*)")]
        onAccepted: page.inspect(Backend.localPath(selectedFile))
    }
}
