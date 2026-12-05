import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

// Edits one application's settings; emits the `winbridge configure` arguments.
Dialog {
    id: root

    property var app: null
    property var runtimeIds: []
    property var apps: []
    // Snapshots taken in load(): the apps page polls, and a new list would reset the combo boxes while open.
    property var otherApps: []
    property var runtimeChoices: ["auto"]
    property string loadedArgs: ""

    signal applyRequested(var args)
    signal redistRequested(string appId)

    function mapToText(m) {
        return Object.keys(m || {}).map(k => k + "=" + m[k]).join("\n")
    }
    function textToMap(t) {
        const m = {}
        t.split("\n").map(l => l.trim()).filter(l => l.length > 0).forEach(l => {
            const i = l.indexOf("=")
            if (i > 0)
                m[l.slice(0, i).trim()] = l.slice(i + 1).trim()
        })
        return m
    }
    function load() {
        const s = app.settings
        otherApps = apps.filter(a => a.id !== app.id && a.prefix !== app.prefix)
        // A runtime missing from the list (removed, or not loaded yet) is still shown, not replaced by "auto".
        const ids = ["auto"].concat(runtimeIds)
        if (s.runtime && ids.indexOf(s.runtime) < 0)
            ids.push(s.runtime)
        runtimeChoices = ids
        nameField.text = app.name
        runtimeBox.currentIndex = Math.max(0, ids.indexOf(s.runtime || "auto"))
        sandboxBox.currentIndex = s.sandbox === null || s.sandbox === undefined ? 0 : (s.sandbox ? 1 : 2)
        envArea.text = mapToText(s.env)
        dllArea.text = mapToText(s.dll_overrides)
        loadedArgs = (s.args || []).join(" ")
        argsField.text = loadedArgs
        isolationBox.currentIndex = s.isolation === "none" ? 1 : s.isolation === "bwrap" ? 2 : 0
        networkBox.currentIndex = s.network === null || s.network === undefined ? 0 : (s.network ? 1 : 2)
        shareBox.currentIndex = 0
    }

    title: app ? qsTr("Settings: %1").arg(app.name) : ""
    modal: true
    standardButtons: Dialog.Ok | Dialog.Cancel
    width: Math.min(560, parent ? parent.width - 40 : 560)
    height: Math.min(implicitHeight, parent ? parent.height - 40 : implicitHeight)
    anchors.centerIn: parent
    onAboutToShow: load()

    onAccepted: {
        const s = app.settings
        const args = ["configure", app.id, "--json", "--name=" + nameField.text,
                      "--sandbox", ["default", "on", "off"][sandboxBox.currentIndex]]
        // Unchanged: not sent, so the CLI keeps the stored value (it refuses runtimes that are not installed).
        if (runtimeBox.currentText !== (s.runtime || "auto"))
            args.push("--runtime", runtimeBox.currentText)
        const env = textToMap(envArea.text)
        const dll = textToMap(dllArea.text)
        Object.keys(s.env || {}).filter(k => !(k in env)).forEach(k => args.push("--unset-env", k))
        Object.keys(s.dll_overrides || {}).filter(k => !(k in dll)).forEach(k => args.push("--remove-dll", k))
        Object.keys(env).forEach(k => args.push("--env", k + "=" + env[k]))
        Object.keys(dll).forEach(k => args.push("--dll", k + "=" + dll[k]))
        // shortcut: arguments split on spaces; quoted arguments need the CLI (`--arg` per argument).
        // Only rewritten when edited, so arguments containing spaces set with the CLI survive.
        if (argsField.text !== loadedArgs) {
            args.push("--clear-args")
            argsField.text.split(" ").filter(a => a.length > 0).forEach(a => args.push("--arg=" + a))
        }
        args.push("--isolation", ["default", "none", "bwrap"][isolationBox.currentIndex])
        args.push("--network", ["default", "on", "off"][networkBox.currentIndex])
        if (shareBox.currentIndex > 0)
            args.push("--share-prefix-with", otherApps[shareBox.currentIndex - 1].id)
        applyRequested(args)
    }

    // Scrolls when the window is too low for all fields (OK/Cancel stay visible).
    ScrollView {
        anchors.fill: parent
        contentWidth: availableWidth

        GridLayout {
            width: parent.width
            columns: 2
            columnSpacing: 12
            rowSpacing: 8

            Label { text: qsTr("Name") }
            TextField { id: nameField; objectName: "nameField"; Layout.fillWidth: true; Accessible.name: qsTr("Name") }

            Label { text: qsTr("Runtime") }
            ComboBox {
                id: runtimeBox
                objectName: "runtimeBox"
                Accessible.name: qsTr("Runtime")
                Layout.fillWidth: true
                model: root.runtimeChoices
            }

            Label { text: qsTr("Sandbox") }
            ComboBox {
                id: sandboxBox
                objectName: "sandboxBox"
                Accessible.name: qsTr("Sandbox")
                Layout.fillWidth: true
                model: [qsTr("Global default"), qsTr("On (no Z: drive, no home folders)"), qsTr("Off")]
            }

            Label { text: qsTr("Isolation") }
            ComboBox {
                id: isolationBox
                objectName: "isolationBox"
                Accessible.name: qsTr("Isolation")
                Layout.fillWidth: true
                model: [qsTr("Global default"), qsTr("None"), qsTr("bubblewrap (no access to home, own processes)")]
            }

            Label { text: qsTr("Network") }
            ComboBox {
                id: networkBox
                objectName: "networkBox"
                Accessible.name: qsTr("Network")
                Layout.fillWidth: true
                enabled: isolationBox.currentIndex !== 1
                model: [qsTr("Global default"), qsTr("Allowed"), qsTr("Blocked (bubblewrap only)")]
            }

            Label { text: qsTr("Prefix") }
            ComboBox {
                id: shareBox
                objectName: "shareBox"
                Accessible.name: qsTr("Prefix")
                Layout.fillWidth: true
                model: [qsTr("Keep its own prefix")].concat(root.otherApps.map(a => qsTr("Share with %1").arg(a.name)))
            }

            Label { text: qsTr("Environment\n(KEY=VALUE per line)") }
            TextArea {
                id: envArea
                objectName: "envArea"
                Accessible.name: qsTr("Environment")
                Layout.fillWidth: true
                Layout.preferredHeight: 70
                font.family: "monospace"
                placeholderText: "DXVK_HUD=fps"
            }

            Label { text: qsTr("DLL overrides\n(name=n|b|n,b|b,n|empty)") }
            TextArea {
                id: dllArea
                objectName: "dllArea"
                Accessible.name: qsTr("DLL overrides")
                Layout.fillWidth: true
                Layout.preferredHeight: 70
                font.family: "monospace"
                placeholderText: "d3dx9_43=n,b"
            }

            Label { text: qsTr("Redistributables") }
            Button {
                objectName: "redistButton"
                text: qsTr("Install Visual C++ runtime (x64 + x86)")
                ToolTip.visible: hovered
                ToolTip.text: qsTr("Downloads Microsoft's installers, verifies their Authenticode signature, and installs them into this app's prefix")
                onClicked: {
                    root.redistRequested(root.app.id)
                    root.close()
                }
            }

            Label { text: qsTr("Arguments") }
            TextField {
                id: argsField
                objectName: "argsField"
                Accessible.name: qsTr("Arguments")
                Layout.fillWidth: true
                placeholderText: "-windowed"
            }
        }
    }
}
