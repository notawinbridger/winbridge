import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import WinBridge
import "components"
import "pages"

ApplicationWindow {
    id: window

    width: 1100
    height: 720
    minimumWidth: 820
    minimumHeight: 520
    visible: true
    title: qsTr("WinBridge")

    RowLayout {
        anchors.fill: parent
        spacing: 0

        Sidebar {
            id: sidebar
            objectName: "sidebar"
            Layout.fillHeight: true
            Layout.preferredWidth: 200
        }

        StackLayout {
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: sidebar.currentIndex

            AppsPage {
                onShowLogs: appId => {
                    logsPage.openApp(appId)
                    sidebar.currentIndex = 4
                }
            }
            InspectPage {}
            RuntimesPage {}
            ProfilesPage {}
            LogsPage { id: logsPage }
            SystemPage {}
            SettingsPage {}
        }
    }

    footer: ToolBar {
        RowLayout {
            anchors.fill: parent
            anchors.leftMargin: 12
            anchors.rightMargin: 12

            BusyIndicator {
                Layout.preferredHeight: 24
                Layout.preferredWidth: 24
                running: Backend.busy > 0
                visible: running
            }
            Label {
                Layout.fillWidth: true
                text: Backend.executable.length > 0
                      ? qsTr("Backend: %1").arg(Backend.executable)
                      : qsTr("winbridge executable not found: install it or set WINBRIDGE_BIN")
                color: Backend.executable.length > 0 ? palette.placeholderText : "#c0392b"
                elide: Text.ElideMiddle
            }
        }
    }
}
