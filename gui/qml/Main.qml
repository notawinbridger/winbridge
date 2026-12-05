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

        // Pages are built the first time they are shown, then kept: each one loads its data from the
        // CLI when it is created, and most sessions open only a few of them.
        StackLayout {
            objectName: "pages"
            Layout.fillWidth: true
            Layout.fillHeight: true
            currentIndex: sidebar.currentIndex

            LazyPage {
                sourceComponent: AppsPage {
                    onShowLogs: appId => {
                        logsLoader.active = true
                        logsLoader.item.openApp(appId)
                        sidebar.currentIndex = 4
                    }
                }
            }
            LazyPage { sourceComponent: InspectPage {} }
            LazyPage { sourceComponent: RuntimesPage {} }
            LazyPage { sourceComponent: ProfilesPage {} }
            LazyPage { id: logsLoader; sourceComponent: LogsPage {} }
            LazyPage { sourceComponent: SystemPage {} }
            LazyPage { sourceComponent: SettingsPage {} }
        }
    }

    component LazyPage: Loader {
        // The assignment replaces the binding, so a page stays loaded once it has been shown.
        active: StackLayout.isCurrentItem
        StackLayout.onIsCurrentItemChanged: if (StackLayout.isCurrentItem) active = true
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
