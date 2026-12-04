import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var checks: []
    property var integration: null
    property var kmod: null
    property var backups: []
    property string recovery: ""
    property string message: ""

    function refresh() {
        Backend.call(["doctor", "--json"], (code, out) => {
            if (out.length > 0)
                page.checks = JSON.parse(out)
        })
        Backend.call(["integrate", "--json"], (code, out) => {
            if (code === 0)
                page.integration = JSON.parse(out)
        })
        Backend.call(["kmod", "status", "--json"], (code, out) => {
            if (code === 0)
                page.kmod = JSON.parse(out)
        })
        Backend.call(["backup", "--list", "--json"], (code, out) => {
            if (code === 0)
                page.backups = JSON.parse(out)
        })
        Backend.call(["recovery", "--path"], (code, out) => page.recovery = out.trim())
    }

    padding: 16
    Component.onCompleted: refresh()

    header: PageHeader {
        title: qsTr("System")
        Button {
            text: qsTr("Open recovery guide")
            onClicked: Backend.call(["recovery", "--path"], (code, out) => {
                const line = out.split("\n").find(l => l.startsWith("guide:"))
                const path = line ? line.slice(6).trim() : ""
                if (path.startsWith("/"))
                    Backend.openPath(path)
                else
                    page.message = qsTr("No machine-specific recovery guide yet. Run `winbridge recovery` for the template and save it as /etc/winbridge/RECOVERY.md.")
            })
        }
        Button {
            text: qsTr("Refresh")
            onClicked: page.refresh()
        }
    }

    ScrollView {
        anchors.fill: parent
        contentWidth: availableWidth

        ColumnLayout {
            width: parent.width
            spacing: 14

            Label {
                text: qsTr("Kernel integration")
                font.bold: true
                font.pixelSize: 15
            }
            GridLayout {
                columns: 2
                columnSpacing: 16
                visible: page.integration !== null
                Label { text: qsTr("Running kernel") }
                Label { text: page.integration ? page.integration.running_kernel : "" }
                Label { text: qsTr("Installed kernels") }
                Label { text: page.integration ? page.integration.kernels.map(k => k[0] + " " + k[1]).join(", ") : "" }
                Label { text: qsTr("./program.exe handler") }
                StatusBadge { level: page.integration && page.integration.binfmt_registered ? "ok" : "warn" }
                Label { text: qsTr("Loaded at boot") }
                StatusBadge { level: page.integration && page.integration.binfmt_persistent ? "ok" : "warn" }
                Label { text: qsTr("Kernel module") }
                Label {
                    objectName: "kmodLabel"
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: !page.kmod ? qsTr("unknown")
                          : page.kmod.loaded ? qsTr("%1 %2 loaded").arg(page.kmod.module).arg(page.kmod.version)
                          : page.kmod.dkms_installed ? qsTr("%1 installed, not loaded").arg(page.kmod.module)
                          : qsTr("not installed (optional; the binfmt rule handles .exe files)")
                }
                Label { text: qsTr("Kernel tainted") }
                Label {
                    Layout.fillWidth: true
                    wrapMode: Text.Wrap
                    text: !page.kmod || page.kmod.tainted === null ? qsTr("unknown")
                          : page.kmod.tainted === 0 ? qsTr("no")
                          : qsTr("%1 [%2]").arg(page.kmod.tainted).arg(page.kmod.taint_flags)
                }
                Label { text: qsTr("binfmt rule") }
                Label { text: page.integration ? page.integration.rule : ""; font.family: "monospace" }
                Label { text: qsTr("Double-click .exe/.msi") }
                Switch {
                    Accessible.name: qsTr("Double-click .exe/.msi")
                    checked: page.integration ? page.integration.desktop_file : false
                    onToggled: Backend.call(["integrate", "--desktop", checked ? "on" : "off"], (code, out, err) => {
                        page.message = code === 0 ? qsTr("Desktop association updated") : err.trim()
                        page.refresh()
                    })
                }
            }
            Label {
                text: qsTr("Enabling or disabling the binfmt handler needs root: sudo winbridge integrate --enable / --disable")
                color: palette.placeholderText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Label {
                visible: page.message.length > 0
                text: page.message
            }

            Label {
                text: qsTr("Backups and recovery")
                font.bold: true
                font.pixelSize: 15
            }
            Repeater {
                model: page.backups
                Label {
                    required property var modelData
                    text: qsTr("%1  (%2 MiB)").arg(modelData.path).arg((modelData.size / 1048576).toFixed(0))
                    font.family: "monospace"
                }
            }
            Label {
                visible: page.backups.length === 0
                text: qsTr("No kernel backup found. Create one with: sudo winbridge backup")
                color: "#c0392b"
            }
            Label {
                text: page.recovery
                font.family: "monospace"
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }
            Label {
                text: qsTr("Verify a backup: sudo winbridge backup --verify · Restore preview: winbridge restore --scope all")
                color: palette.placeholderText
                wrapMode: Text.Wrap
                Layout.fillWidth: true
            }

            Label {
                text: qsTr("Diagnostics")
                font.bold: true
                font.pixelSize: 15
            }
            Repeater {
                model: page.checks
                RowLayout {
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 10
                    StatusBadge {
                        level: modelData.level
                        Layout.preferredWidth: 56
                    }
                    Label {
                        text: modelData.name
                        font.bold: true
                        Layout.preferredWidth: 130
                    }
                    Label {
                        text: modelData.detail
                        wrapMode: Text.Wrap
                        Layout.fillWidth: true
                    }
                }
            }
        }
    }
}
