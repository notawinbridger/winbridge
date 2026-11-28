import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import WinBridge
import "../components"

Page {
    id: page

    property var sessions: []

    function refresh() {
        Backend.call(["logs", "--json"], (code, out, err) => {
            if (code === 0)
                page.sessions = JSON.parse(out)
        })
    }
    function openApp(appId) {
        refresh()
        Backend.call(["logs", appId, "-n", "500"], (code, out, err) => viewer.text = code === 0 ? out : err)
    }
    function outcome(s) {
        if (s.stopped)
            return qsTr("stopped by user")
        if (s.error)
            return qsTr("error")
        if (s.exit_code !== null)
            return qsTr("exit %1").arg(s.exit_code)
        return qsTr("signal %1").arg(s.signal)
    }

    padding: 16
    Component.onCompleted: refresh()

    header: PageHeader {
        title: qsTr("Logs")
        Button {
            text: qsTr("Refresh")
            onClicked: page.refresh()
        }
    }

    SplitView {
        anchors.fill: parent
        orientation: Qt.Vertical

        ListView {
            SplitView.preferredHeight: 220
            model: page.sessions
            delegate: ItemDelegate {
                required property var modelData
                width: ListView.view.width
                text: qsTr("%1   %2   %3   %4").arg(new Date(modelData.started * 1000).toLocaleString())
                      .arg(modelData.app).arg(modelData.runtime).arg(page.outcome(modelData))
                onClicked: viewer.text = Backend.readTail(modelData.log, 1000)
            }
        }
        OutputView {
            id: viewer
            SplitView.fillHeight: true
        }
    }
}
