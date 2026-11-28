import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var config: null
    property var runtimeIds: []
    property string message: ""

    function refresh() {
        Backend.call(["configure", "--global"], (code, out, err) => {
            if (code === 0)
                page.config = JSON.parse(out)
            else
                page.message = err.trim()
        })
        Backend.call(["runtimes", "--json"], (code, out) => {
            if (code === 0)
                page.runtimeIds = JSON.parse(out).map(r => r.id)
        })
    }
    function set(args) {
        Backend.call(["configure", "--global"].concat(args), (code, out, err) => {
            page.message = code === 0 ? qsTr("Saved") : err.trim()
            if (code === 0)
                page.config = JSON.parse(out)
        })
    }

    padding: 16
    Component.onCompleted: refresh()

    header: PageHeader {
        title: qsTr("Global settings")
    }

    GridLayout {
        visible: page.config !== null
        anchors.left: parent.left
        anchors.right: parent.right
        columns: 2
        columnSpacing: 16
        rowSpacing: 10

        Label { text: qsTr("Default runtime") }
        ComboBox {
            readonly property var choices: ["auto"].concat(page.runtimeIds)
            model: choices
            currentIndex: page.config ? Math.max(0, choices.indexOf(page.config.default_runtime || "auto")) : 0
            onActivated: page.set(["--runtime", currentText])
        }

        Label { text: qsTr("Sandbox new runs\n(no Z: drive, no home folders)") }
        Switch {
            checked: page.config ? page.config.sandbox : true
            onToggled: page.set(["--sandbox", checked ? "on" : "off"])
        }

        Label { text: qsTr("Prefer Proton for Direct3D programs") }
        Switch {
            checked: page.config ? page.config.prefer_proton_for_games : true
            onToggled: page.set(["--prefer-proton", checked ? "on" : "off"])
        }

        Label { text: qsTr("Wait for all prefix processes after a run") }
        Switch {
            checked: page.config ? page.config.wait_for_prefix : true
            onToggled: page.set(["--wait", checked ? "on" : "off"])
        }

        Label { text: qsTr("Isolation for programs without their own setting") }
        ComboBox {
            readonly property var choices: ["none", "bwrap"]
            model: [qsTr("None"), qsTr("bubblewrap")]
            currentIndex: page.config ? Math.max(0, choices.indexOf(page.config.isolation)) : 0
            onActivated: index => page.set(["--isolation", choices[index]])
        }

        Label { text: qsTr("Network access (enforced under bubblewrap)") }
        Switch {
            checked: page.config ? page.config.network : true
            onToggled: page.set(["--network", checked ? "on" : "off"])
        }

        Label { text: qsTr("WINEDEBUG") }
        TextField {
            text: page.config ? page.config.wine_debug : ""
            placeholderText: "-all"
            onEditingFinished: page.set(["--wine-debug=" + text])
        }

        Label {
            Layout.columnSpan: 2
            visible: page.message.length > 0
            text: page.message
        }
    }
}
